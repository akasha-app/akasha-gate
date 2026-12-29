//! The blocks of a note in SliteML, and what an edit does to them.
//!
//! What cannot be told for certain is never taken for a block: an edit that
//! names it is refused.

use crate::error::{GateError, Result};
use crate::wording::{check_length, fingerprint};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::ops::Range;

/// Tags within a line of text.
const WITHIN_TEXT: &[&str] = &[
    "a",
    "colored",
    "comment",
    "mark",
    "mention",
    "note-link",
    "sub",
    "sup",
    "u",
];

/// What lies in these is no text with blocks of its own.
const WHOLE: &[&str] = &["code-block", "database", "diagram", "formula", "table"];

const MANY: usize = 50;

struct Tag<'a> {
    name: &'a str,
    /// The value of `id`, and where the whole attribute stands.
    id: Option<(&'a str, Range<usize>)>,
    span: Range<usize>,
    is_closed: bool,
}

/// The opening tag right at this place.
fn tag_at(text: &str, at: usize) -> Option<Tag<'_>> {
    let rest = text[at..].strip_prefix('<')?;
    let length = rest
        .find(|one: char| !one.is_ascii_alphanumeric() && one != '-')
        .unwrap_or(rest.len());
    let name = &rest[..length];
    if !name.starts_with(|one: char| one.is_ascii_alphabetic()) {
        return None;
    }
    let mut quoted = None;
    let end = rest.char_indices().skip(length).find_map(|(at, one)| {
        match quoted {
            Some(quote) if one == quote => quoted = None,
            Some(_) => {}
            None if one == '"' || one == '\'' => quoted = Some(one),
            None if one == '>' => return Some(at),
            None => {}
        }
        None
    })?;
    let attributes = &rest[length..end];
    let id = attributes.find(" id=\"").and_then(|from| {
        let value = &attributes[from + 5..];
        let value = &value[..value.find('"')?];
        let from = at + 1 + length + from;
        Some((value, from..from + 6 + value.len()))
    });
    Some(Tag {
        name,
        id,
        span: at..at + 1 + end + 1,
        is_closed: attributes.ends_with('/'),
    })
}

fn tags(text: &str) -> impl Iterator<Item = Tag<'_>> {
    text.match_indices('<')
        .filter_map(|(at, _)| tag_at(text, at))
}

/// Where the element ends that this tag opens, and what lies in it.
fn element(text: &str, code: &[Range<usize>], tag: &Tag<'_>) -> Option<(usize, Range<usize>)> {
    let within = tag.span.end;
    if tag.is_closed {
        return Some((within, within..within));
    }
    let closing = format!("</{}>", tag.name);
    let mut open = 1;
    for (at, _) in text[within..].match_indices('<') {
        let at = within + at;
        if lies_in(code, at) {
            continue;
        }
        if text[at..].starts_with(&closing) {
            open -= 1;
            if open == 0 {
                return Some((at + closing.len(), within..at));
            }
        } else if tag_at(text, at).is_some_and(|one| one.name == tag.name && !one.is_closed) {
            open += 1;
        }
    }
    None
}

/// What a line ends with that names a block, and where that begins.
fn mark_of(line: &str) -> Option<(usize, &str)> {
    let line = line.trim_end();
    let from = line.rfind("{/* #")?;
    let id = line[from..].strip_prefix("{/* #")?.strip_suffix(" */}")?;
    is_plain(id).then_some((from, id))
}

/// Where a text is code, in which nothing is a tag or a name.
fn code_in(text: &str) -> Vec<Range<usize>> {
    let mut code = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let end = text[at..].find('\n').map_or(text.len(), |end| at + end);
        let line = &text[at..end];
        let fence = fence_of(line);
        let inner = match fence {
            Some((begins, length)) => {
                let closes = |(from, line): &(usize, &str)| {
                    *from > end - at
                        && fence_of(line).is_some_and(|(begins, long)| {
                            let rest = &line[begins + long..];
                            let named = mark_of(rest).map_or(rest.len(), |(at, _)| at);
                            long >= length && rest[..named].trim().is_empty()
                        })
                };
                let closing = lines_in(&text[at..]).find(closes);
                let to = closing.map_or(text.len(), |(from, _)| at + from);
                Some(at + begins + length..to)
            }
            None => {
                let quoted = quoted_in(line);
                tags(line)
                    .find(|tag| tag.name == "code-block" && !lies_in(&quoted, tag.span.start))
                    .and_then(|tag| tag_at(text, at + tag.span.start))
                    .filter(|tag| !tag.is_closed)
                    .map(|tag| {
                        let from = tag.span.end;
                        let length = text[from..].find("</code-block>");
                        from..length.map_or(text.len(), |length| from + length)
                    })
            }
        };
        let last = inner.as_ref().map_or(at, |inner| inner.end);
        let is_element = fence.is_none() && inner.is_some();
        code.extend(inner);
        if is_element {
            // Another one can follow in the same line.
            at = last;
            continue;
        }
        at = text[last..]
            .find('\n')
            .map_or(text.len(), |end| last + end + 1);
    }
    code
}

/// Where the backticks begin that make a line a fence, and how many they are.
fn fence_of(line: &str) -> Option<(usize, usize)> {
    let begins = line.len() - line.trim_start().len();
    let rest = line[begins..].trim_start_matches('`');
    let length = line.len() - begins - rest.len();
    (length >= 3 && !rest.contains('`')).then_some((begins, length))
}

/// Where a line quotes code.
fn quoted_in(line: &str) -> Vec<Range<usize>> {
    let mut runs: Vec<Range<usize>> = Vec::new();
    for (at, _) in line.match_indices('`') {
        match runs.last_mut() {
            Some(run) if run.end == at => run.end += 1,
            _ => runs.push(at..at + 1),
        }
    }
    let mut quoted = Vec::new();
    let mut next = 0;
    while let Some(run) = runs.get(next) {
        let closing = runs[next + 1..]
            .iter()
            .position(|one| one.len() == run.len());
        next += 1;
        if let Some(closing) = closing.filter(|_| !line[..run.start].ends_with('\\')) {
            quoted.push(run.end..runs[next + closing].start);
            next += closing + 1;
        }
    }
    quoted
}

/// Where a text quotes code within a line or over several lines of a block.
fn quotes_in(text: &str, code: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut quotes = Vec::new();
    let mut block = 0..0;
    let mut take = |within: Range<usize>| {
        let quoted = quoted_in(&text[within.clone()]).into_iter();
        quotes.extend(quoted.map(|one| within.start + one.start..within.start + one.end));
    };
    for (at, line) in lines_in(text) {
        let end = at + line.len();
        if line.trim().is_empty() || lies_in(code, at) {
            take(block);
            block = end..end;
            continue;
        }
        take(at..end);
        block.end = end;
        if mark_of(line).is_some() {
            take(block);
            block = end..end;
        }
    }
    take(block);
    quotes
}

fn lies_in(ranges: &[Range<usize>], at: usize) -> bool {
    ranges.iter().any(|range| range.contains(&at))
}

/// Every line, with where it begins.
fn lines_in(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.split('\n').scan(0, |next, line| {
        let at = *next;
        *next += line.len() + 1;
        Some((at, line))
    })
}

struct Line {
    at: usize,
    /// What it names, if it does.
    id: Option<String>,
    /// Without the names.
    text: String,
    is_code: bool,
}

impl Line {
    fn is_blank(&self) -> bool {
        !self.is_code && self.text.trim().is_empty()
    }
}

fn read_lines(text: &str) -> Vec<Line> {
    let code = code_in(text);
    let quotes = quotes_in(text, &code);
    let read = |(at, line): (usize, &str)| {
        let mark = mark_of(line).filter(|(from, _)| !lies_in(&code, at + from));
        let mut id = mark.map(|(_, id)| id.to_owned());
        let whole = &line[..mark.map_or(line.len(), |(from, _)| from)];
        let mut plain = String::with_capacity(whole.len());
        let mut from = 0;
        for tag in tags(whole).filter(|tag| {
            let begins = tag.span.start;
            tag.name != "comment" && !lies_in(&quotes, at + begins) && !lies_in(&code, at + begins)
        }) {
            if let Some((named, place)) = tag.id
                && place.start >= from
            {
                plain.push_str(&whole[from..place.start]);
                from = place.end;
                if id.is_none() && !WITHIN_TEXT.contains(&tag.name) {
                    id = Some(named.to_owned());
                }
            }
        }
        plain.push_str(&whole[from..]);
        if !lies_in(&code, at + line.len()) {
            plain.truncate(plain.trim_end().len());
        }
        Line {
            at,
            id,
            text: plain,
            is_code: lies_in(&code, at),
        }
    };
    lines_in(text).map(read).collect()
}

fn is_plain(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

/// A text without the names of its blocks, as the person reads it.
pub(super) fn without_names(text: &str) -> String {
    let lines = read_lines(text).into_iter().map(|line| line.text);
    let mut plain = lines.collect::<Vec<_>>().join("\n");
    plain.truncate(plain.trim_end().len());
    plain
}

/// The same with nothing that Slite may set another way when it keeps a text.
pub(super) fn normal(text: &str) -> String {
    let lines = read_lines(text).into_iter();
    let lines = lines.filter(|line| !line.is_blank()).map(|line| line.text);
    lines.collect::<Vec<_>>().join("\n")
}

/// The lines by which a place in a note is known.
fn landmarks(text: &str) -> Vec<Line> {
    let mut lines = read_lines(text);
    lines.retain(|line| !line.is_blank() || line.id.is_some());
    lines
}

/// What a note shows once a new text stands at this place: the text, and all
/// around it up to the next blocks that are known by their names. Beyond the
/// first and the last line is null.
fn proof_of(wanted: &str, lines: &[Line], place: &Range<usize>) -> Value {
    let begins = place.start == 0 || wanted[..place.start].ends_with('\n');
    let ends = place.end == wanted.len() || wanted[place.end..].starts_with('\n');
    if !begins || !ends {
        return Value::Null;
    }
    let first = lines.partition_point(|line| line.at < place.start);
    let after = lines.partition_point(|line| line.at < place.end);
    let sign = |line: &Line| match &line.id {
        Some(id) => json!({ "id": id }),
        None => json!(line.text),
    };
    let above = lines[..first].iter().rposition(|line| line.id.is_some());
    let below = lines[after..].iter().position(|line| line.id.is_some());
    let mut proof = Vec::new();
    if above.is_none() {
        proof.push(Value::Null);
    }
    proof.extend(lines[above.unwrap_or(0)..first].iter().map(sign));
    proof.extend(lines[first..after].iter().map(|line| json!(line.text)));
    let to = below.map_or(lines.len(), |below| after + below + 1);
    proof.extend(lines[after..to].iter().map(sign));
    if below.is_none() {
        proof.push(Value::Null);
    }
    proof.into()
}

fn is_shown(lines: &[Line], proof: &Value) -> bool {
    let Some(proof) = proof.as_array() else {
        return false;
    };
    let mut there = vec![None];
    there.extend(lines.iter().map(Some));
    there.push(None);
    there.windows(proof.len().max(1)).any(|there| {
        there.iter().zip(proof).all(|(line, sign)| match line {
            None => sign.is_null(),
            Some(line) if sign.is_object() => sign["id"].as_str() == line.id.as_deref(),
            Some(line) => *sign == line.text,
        })
    })
}

struct Block {
    id: String,
    span: Range<usize>,
    /// What it lies in, and its number there.
    place: (Option<usize>, usize),
}

struct Blocks<'a> {
    text: &'a str,
    code: Vec<Range<usize>>,
    all: Vec<Block>,
}

impl<'a> Blocks<'a> {
    fn of(text: &'a str) -> Option<Self> {
        let mut blocks = Self {
            text,
            code: code_in(text),
            all: Vec::new(),
        };
        blocks.take(0..text.len(), None)?;
        let ids: BTreeSet<&str> = blocks.all.iter().map(|one| one.id.as_str()).collect();
        (ids.len() == blocks.all.len()).then_some(blocks)
    }

    fn take(&mut self, within: Range<usize>, parent: Option<usize>) -> Option<()> {
        let mut number = 0;
        let mut begun: Option<usize> = None;
        let mut at = within.start;
        while at < within.end {
            let end = self.text[at..within.end]
                .find('\n')
                .map_or(within.end, |length| at + length);
            let line = &self.text[at..end];
            let first = at + (line.len() - line.trim_start().len());
            if begun.is_none()
                && let Some(tag) = tag_at(self.text, first)
                && tag.name != "comment"
                && (tag.id.is_some() || self.stands_alone(&tag, within.end))
            {
                let (end, inner) = element(self.text, &self.code, &tag)?;
                if end > within.end {
                    return None;
                }
                let line_end = self.text[end..within.end]
                    .find('\n')
                    .map_or(within.end, |length| end + length);
                let rest = &self.text[end..line_end];
                let mark = mark_of(rest).filter(|(at, _)| rest[..*at].trim().is_empty());
                if mark.is_none() && !rest.trim().is_empty() {
                    return None;
                }
                let id = tag.id.map(|(id, _)| id).or(mark.map(|(_, id)| id));
                let me = self.push(id, at..line_end, (parent, number));
                number += 1;
                if !WHOLE.contains(&tag.name) {
                    self.take(inner, me.or(parent))?;
                }
                at = line_end + 1;
                continue;
            }
            let is_empty = line.trim().is_empty() && !lies_in(&self.code, at);
            if begun.is_none() && !is_empty {
                begun = Some(at);
            }
            let mark = mark_of(line).filter(|(from, _)| !lies_in(&self.code, at + from));
            if let Some(from) = begun.filter(|_| mark.is_some() || is_empty) {
                self.push(mark.map(|(_, id)| id), from..end, (parent, number));
                number += 1;
                begun = None;
            }
            at = end + 1;
        }
        Some(())
    }

    /// Whether an element without an id is no part of a line of text.
    fn stands_alone(&self, tag: &Tag<'_>, end: usize) -> bool {
        !WITHIN_TEXT.contains(&tag.name)
            && element(self.text, &self.code, tag).is_some_and(|(at, _)| {
                let rest = self.text.get(at..end).unwrap_or_default();
                let rest = rest.lines().next().unwrap_or_default();
                let mark = mark_of(rest).map_or(rest.len(), |(at, _)| at);
                rest[..mark].trim().is_empty()
            })
    }

    fn push(
        &mut self,
        id: Option<&str>,
        span: Range<usize>,
        place: (Option<usize>, usize),
    ) -> Option<usize> {
        let id = id.filter(|id| is_plain(id))?.to_owned();
        self.all.push(Block { id, span, place });
        Some(self.all.len() - 1)
    }

    fn find(&self, id: &str) -> Result<&Block> {
        let found = self.all.iter().find(|one| one.id == id);
        found.ok_or_else(|| {
            GateError::malformed(
                "a block that `edits` names is not in the note as it stands; read it again",
            )
        })
    }

    /// Blocks that follow each other, from the first to the last.
    fn run(&self, ids: &[String]) -> Result<Range<usize>> {
        let mut found: Vec<&Block> = ids.iter().map(|id| self.find(id)).collect::<Result<_>>()?;
        found.sort_by_key(|one| one.span.start);
        let follow = |pair: &[&Block]| {
            let ((lies, number), (also, next)) = (pair[0].place, pair[1].place);
            lies == also && number + 1 == next
        };
        match found.windows(2).all(follow) {
            true => Ok(found[0].span.start..found[found.len() - 1].span.end),
            false => Err(GateError::malformed(
                "`change` must name every block it replaces, and they must follow each other",
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Side {
    Before,
    After,
}

enum Edit {
    Change(Vec<String>, String),
    /// Beside a block, or at the end of the note.
    Insert(Option<(Side, String)>, String),
    Remove(Vec<String>),
}

/// What is done to a note at once.
pub(super) struct Edits(Vec<Edit>);

impl Edits {
    /// Takes a list, or the JSON of one.
    pub fn parse(given: &Value) -> Result<Self> {
        let read: Value;
        let given = match given.as_str() {
            Some(text) => {
                read = serde_json::from_str(text).unwrap_or_default();
                &read
            }
            None => given,
        };
        let edits = given
            .as_array()
            .filter(|edits| (1..=MANY).contains(&edits.len()))
            .ok_or_else(|| GateError::malformed(format!("edits must be 1 to {MANY} edits")))?;
        let edits = Self(edits.iter().map(edit_of).collect::<Result<_>>()?);
        let mut named = BTreeSet::new();
        let touched = edits.0.iter().flat_map(|edit| match edit {
            Edit::Change(ids, _) | Edit::Remove(ids) => ids.as_slice(),
            Edit::Insert(..) => &[],
        });
        let is_once = touched.into_iter().all(|id| named.insert(id));
        let is_apart = edits.0.iter().all(
            |edit| !matches!(edit, Edit::Insert(Some((_, beside)), _) if named.contains(beside)),
        );
        if !is_once || !is_apart {
            return Err(GateError::malformed(
                "no edit may name a block that another one changes or removes",
            ));
        }
        // Slite does not say which of them comes first.
        let mut places = edits.0.iter().filter_map(|edit| match edit {
            Edit::Insert(place, _) => Some(place),
            _ => None,
        });
        let mut taken = BTreeSet::new();
        match places.all(|place| taken.insert(place)) {
            true => Ok(edits),
            false => Err(GateError::malformed(
                "only one edit may add at the same place; give it all of the text",
            )),
        }
    }

    /// What they do to a note that holds this.
    pub fn on(&self, content: &str) -> Result<Edited> {
        let blocks = Blocks::of(content).ok_or_else(|| {
            GateError::malformed("Gate cannot make out the blocks of this note, so it edits none")
        })?;
        let mut touched = Vec::new();
        let mut shows = Vec::new();
        let mut send = Vec::new();
        let mut places: Vec<(Range<usize>, &str, usize)> = Vec::new();
        for (number, edit) in self.0.iter().enumerate() {
            match edit {
                Edit::Change(ids, text) => {
                    let span = blocks.run(ids)?;
                    let old = &content[span.clone()];
                    check_kept(old, text)?;
                    let named = |id: &str| blocks.find(id).map(|one| one.span.start);
                    let mut ids = ids.clone();
                    ids.sort_by_key(|id| named(id).unwrap_or_default());
                    shows.push(format!("Change\n{}{}", quoted("-", old), quoted("+", text)));
                    send.push(json!({
                        "op": "modifyRange", "startBlockId": ids[0],
                        "endBlockId": ids[ids.len() - 1], "sliteml": text,
                    }));
                    touched.push(old);
                    places.push((span, text, number));
                }
                Edit::Insert(beside, text) => {
                    check_kept("", text)?;
                    let new = quoted("+", text);
                    let mut one = json!({ "op": "insert", "sliteml": text });
                    let Some((side, id)) = beside else {
                        shows.push(format!("Add at the end\n{new}"));
                        send.push(one);
                        // Behind what is added below the last block.
                        let end = content.len() + 1;
                        places.push((end..end, text, number));
                        continue;
                    };
                    let span = blocks.find(id)?.span.clone();
                    let old = &content[span.clone()];
                    let there = quoted(" ", old);
                    touched.push(old);
                    if *side == Side::After {
                        one["afterBlockId"] = id.as_str().into();
                        shows.push(format!("Add below\n{there}{new}"));
                        places.push((span.end..span.end, text, number));
                    } else {
                        one["beforeBlockId"] = id.as_str().into();
                        shows.push(format!("Add above\n{new}{there}"));
                        places.push((span.start..span.start, text, number));
                    }
                    send.push(one);
                }
                Edit::Remove(ids) => {
                    for id in ids {
                        let span = blocks.find(id)?.span.clone();
                        let old = &content[span.clone()];
                        let with = match tags(old).any(|tag| tag.name == "comment") {
                            true => "Remove, with what others commented there",
                            false => "Remove",
                        };
                        shows.push(format!("{with}\n{}", quoted("-", old)));
                        touched.push(old);
                        places.push((span, "", number));
                    }
                    send.push(json!({ "op": "remove", "blockIds": ids }));
                }
            }
        }
        places.sort_by_key(|(span, ..)| (span.start, span.end));
        let mut wanted = String::new();
        let mut from = 0;
        let mut new = vec![None; self.0.len()];
        for (span, text, number) in places {
            let is_above = matches!(self.0[number], Edit::Insert(Some((Side::Before, _)), _));
            let is_below = matches!(self.0[number], Edit::Insert(..)) && !is_above;
            let span = span.start.min(content.len())..span.end.min(content.len());
            // One of them lies in another.
            if span.start < from {
                return Err(GateError::malformed(
                    "no edit may name a block that lies in what another one changes or removes",
                ));
            }
            wanted.push_str(&content[from..span.start]);
            if is_below {
                wanted.push('\n');
            }
            new[number] = Some(wanted.len()..wanted.len() + text.len());
            wanted.push_str(text);
            if is_above {
                wanted.push('\n');
            }
            from = span.end;
        }
        wanted.push_str(&content[from..]);
        if normal(&wanted) == normal(content) {
            return Err(GateError::malformed("these edits change nothing"));
        }
        let (now, then) = (landmarks(content), landmarks(&wanted));
        let proofs = self.0.iter().zip(new).map(|(edit, place)| {
            let proof = place
                .filter(|_| !matches!(edit, Edit::Remove(_)))
                .map(|place| proof_of(&wanted, &then, &place));
            // What the note showed before proves nothing.
            proof.filter(|proof| !is_shown(&now, proof))
        });
        let proofs = proofs.collect();
        Ok(Edited {
            proofs,
            touched: fingerprint(&[&json!(touched)]),
            shows: shows.join("\n"),
            send: send.into(),
            wanted,
        })
    }

    /// Whether a note shows that they were made. Somebody else can have
    /// changed other places in it.
    pub fn were_made(&self, content: &str, proofs: &Value) -> bool {
        let Some(blocks) = Blocks::of(content) else {
            return false;
        };
        let lines = landmarks(content);
        self.0.iter().enumerate().all(|(at, edit)| match edit {
            Edit::Remove(ids) => ids.iter().all(|id| blocks.find(id).is_err()),
            _ => is_shown(&lines, &proofs[at]),
        })
    }
}

pub(super) struct Edited {
    /// Tells whether what they touch still is what the person saw.
    pub touched: String,
    pub shows: String,
    /// The same for Slite.
    pub send: Value,
    /// What the note holds then.
    pub wanted: String,
    /// What the note shows then for each of them, where that tells.
    pub proofs: Value,
}

fn edit_of(given: &Value) -> Result<Edit> {
    let strange = || {
        GateError::malformed(
            "an edit is one of: change (blocks) with text; text, alone or with after or before \
             (a block); remove (blocks)",
        )
    };
    let fields = given.as_object().ok_or_else(strange)?;
    let id = |value: &Value| {
        let id = value.as_str().unwrap_or_default().trim_start_matches('#');
        is_plain(id).then(|| id.to_owned()).ok_or_else(strange)
    };
    let ids = |value: &Value| match value.as_array() {
        Some(ids) if !ids.is_empty() => ids.iter().map(id).collect(),
        Some(_) => Err(strange()),
        None => Ok(vec![id(value)?]),
    };
    let text = || {
        let text = given["text"].as_str().unwrap_or_default();
        if text.trim().is_empty() {
            return Err(strange());
        }
        check_text(text)?;
        Ok(text.trim_end().to_owned())
    };
    let mut names: Vec<&str> = fields.keys().map(String::as_str).collect();
    names.sort_unstable();
    Ok(match names[..] {
        ["change", "text"] => Edit::Change(ids(&given["change"])?, text()?),
        ["text"] => Edit::Insert(None, text()?),
        ["after", "text"] => Edit::Insert(Some((Side::After, id(&given["after"])?)), text()?),
        ["before", "text"] => Edit::Insert(Some((Side::Before, id(&given["before"])?)), text()?),
        ["remove"] => Edit::Remove(ids(&given["remove"])?),
        _ => return Err(strange()),
    })
}

/// Refuses what Slite would take for something else than a text of blocks.
pub(super) fn check_text(text: &str) -> Result<()> {
    check_length(text)?;
    let code = code_in(text);
    match tags(text).any(|tag| tag.name == "document" && !lies_in(&code, tag.span.start)) {
        true => Err(GateError::malformed(
            "text must hold blocks alone, without a document around them",
        )),
        false => Ok(()),
    }
}

/// The elements with an id that Slite cannot take for text. A comment has to
/// stand around something.
fn elements_for_certain(text: &str) -> BTreeSet<(String, String)> {
    let mut hidden = code_in(text);
    hidden.extend(quotes_in(text, &hidden));
    for (opening, closing) in [("{/*", "*/}"), ("<!--", "-->")] {
        hidden.extend(text.match_indices(opening).map(|(from, _)| {
            let length = text[from..].find(closing);
            from..length.map_or(text.len(), |length| from + length)
        }));
    }
    let mut found = BTreeSet::new();
    let mut from = 0;
    for tag in tags(text) {
        let at = tag.span.start;
        if at < from || lies_in(&hidden, at) || text[..at].ends_with('\\') {
            continue;
        }
        from = tag.span.end;
        let is_empty =
            || element(text, &hidden, &tag).is_none_or(|(_, inner)| text[inner].trim().is_empty());
        if let Some((id, _)) = &tag.id
            && (tag.name != "comment" || !is_empty())
        {
            found.insert((tag.name.to_owned(), (*id).to_owned()));
        }
    }
    found
}

/// Refuses a new text that loses what cannot be written again, or that names
/// blocks which are not its own.
fn check_kept(old: &str, new: &str) -> Result<()> {
    let elements = |text: &str| -> BTreeSet<(String, String)> {
        let code = code_in(text);
        let named = |tag: Tag<'_>| Some((tag.name.to_owned(), tag.id?.0.to_owned()));
        tags(text)
            .filter(|tag| tag.name == "comment" || !lies_in(&code, tag.span.start))
            .filter_map(named)
            .collect()
    };
    let (there, kept) = (elements(old), elements_for_certain(new));
    if !there.is_subset(&kept) {
        return Err(GateError::malformed(
            "the new text drops a comment, a table or the like: keep its tag with its id, or \
             remove the block",
        ));
    }
    let marks = |text: &str| -> BTreeSet<String> {
        let code = code_in(text);
        lines_in(text)
            .filter_map(|(at, line)| mark_of(line).map(|(from, id)| (at + from, id)))
            .filter(|(at, _)| !lies_in(&code, *at))
            .map(|(_, id)| id.to_owned())
            .collect()
    };
    match kept.is_subset(&there) && marks(new).is_subset(&marks(old)) {
        true => Ok(()),
        false => Err(GateError::malformed(
            "the new text names a block or a comment that is not in what it replaces; leave \
             the ids of new blocks out",
        )),
    }
}

/// Every line with a sign before it, so that no text passes for more than one.
fn quoted(sign: &str, text: &str) -> String {
    let lines = without_names(text);
    lines
        .split('\n')
        .map(|line| format!("{sign} {line}").trim_end().to_owned() + "\n")
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: &str = "\
# Paper {/* #head */}

We use <comment id=\"t1\">90 g</comment>. {/* #weight */}
- one {/* #one */}
  - two {/* #two */}
<callout id=\"call\" type=\"note\">
Mind the damp {/* #damp */}
Still {/* #still */}
</callout>
<database id=\"db\" version=\"2\" title=\"a > b\">
<records><record id=\"r1\">x {/* #no */}</record></records>
</database>
Two lines
of text {/* #lines */}
No name

Last {/* #last */}";

    fn on(edits: Value) -> Result<Edited> {
        Edits::parse(&edits)?.on(NOTE)
    }

    #[test]
    fn blocks_are_known_by_the_ids_they_carry_and_by_where_they_lie() {
        let blocks = Blocks::of(NOTE).unwrap();
        let ids: Vec<&str> = blocks.all.iter().map(|one| one.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "head", "weight", "one", "two", "call", "damp", "still", "db", "lines", "last"
            ]
        );
        let lines = blocks.find("lines").unwrap().span.clone();
        assert_eq!(&NOTE[lines], "Two lines\nof text {/* #lines */}");
        let inline = Blocks::of("<img src=\"x\"> and text {/* #x */}\n<br> {/* #y */}");
        assert_eq!(inline.unwrap().all.len(), 2);
        for strange in [
            "a {/* #x */}\nb {/* #x */}",
            "<callout id=\"x\">\nnever ends",
        ] {
            assert!(Blocks::of(strange).is_none(), "{strange}");
        }
    }

    #[test]
    fn only_what_is_named_changes_and_the_rest_stays_to_the_letter() {
        let edited = on(json!([
            { "change": ["two", "one"], "text": "- three" },
            { "after": "#head", "text": "Below" },
            { "before": "last", "text": "Above" },
            { "remove": "damp" },
            { "text": "End" },
        ]))
        .unwrap();
        let wanted = NOTE
            .replace("- one {/* #one */}\n  - two {/* #two */}", "- three")
            .replace("#head */}", "#head */}\nBelow")
            .replace("Last", "Above\nLast")
            .replace("Mind the damp {/* #damp */}", "")
            + "\nEnd";
        assert_eq!(edited.wanted, wanted);
        assert_eq!(
            edited.send,
            json!([
                { "op": "modifyRange", "startBlockId": "one", "endBlockId": "two",
                  "sliteml": "- three" },
                { "op": "insert", "afterBlockId": "head", "sliteml": "Below" },
                { "op": "insert", "beforeBlockId": "last", "sliteml": "Above" },
                { "op": "remove", "blockIds": ["damp"] },
                { "op": "insert", "sliteml": "End" },
            ])
        );
        let first = "Change\n- - one\n-   - two\n+ - three\n\nAdd below\n  # Paper\n+ Below\n";
        assert!(edited.shows.starts_with(first), "{}", edited.shows);
        assert!(!edited.shows.contains("Two lines"));
    }

    #[test]
    fn an_edit_that_loses_more_than_it_says_is_refused() {
        for edits in [
            json!([{ "change": "weight", "text": "We use 80 g." }]),
            json!([{ "change": "db", "text": "A list" }]),
            json!([{ "change": "call", "text": "<callout id=\"other\">x</callout>" }]),
            json!([{ "change": ["one", "call"], "text": "x" }]),
            json!([{ "change": ["lines", "last"], "text": "x" }]),
            json!([{ "change": ["damp", "db"], "text": "x" }]),
            json!([{ "change": "gone", "text": "x" }]),
            json!([{ "change": "one", "text": "x {/* #two */}" }]),
            json!([{ "text": "<document>x</document>" }]),
            json!([{ "remove": "call" }, { "change": "damp", "text": "x" }]),
            json!([{ "remove": "one" }, { "after": "one", "text": "x" }]),
            json!([{ "remove": "one" }, { "change": "one", "text": "x" }]),
            json!([{ "change": "one" }]),
            json!([{ "change": "one", "text": " " }]),
            json!([{ "remove": [] }]),
            json!([]),
            json!("text"),
        ] {
            assert!(on(edits.clone()).is_err(), "{edits}");
        }
        let kept = json!([{ "change": "weight", "text": "<comment id=\"t1\">80 g</comment>" }]);
        assert!(on(kept.clone()).is_ok());
        assert!(on(kept.to_string().into()).is_ok());
        let said = on(json!([{ "remove": "weight" }])).unwrap();
        assert!(said.shows.contains("others commented"));
    }

    #[test]
    fn a_text_never_passes_for_what_an_edit_does_to_it() {
        let edits = json!([{ "change": "a", "text": "y" }]);
        let note = "x\n+ harmless\n\nChange {/* #a */}";
        assert!(
            Edits::parse(&edits)
                .unwrap()
                .on(note)
                .unwrap()
                .shows
                .lines()
                .skip(1)
                .all(|line| line.starts_with(['-', '+']) || line.is_empty())
        );
    }

    #[test]
    fn what_was_made_is_told_from_what_was_there() {
        let edits = json!([
            { "after": "head", "text": "Last" }, { "remove": "one" },
            { "change": "lines", "text": "New" }, { "text": "End" },
        ]);
        let edits = Edits::parse(&edits).unwrap();
        let edited = edits.on(NOTE).unwrap();
        let were_made = |content: &str| edits.were_made(content, &edited.proofs);
        assert!(!were_made(NOTE));
        assert!(were_made(&edited.wanted));
        let named = edited.wanted.replace("New", "New {/* #new */}");
        let beside = named.replace("90 g</comment>", "80 g</comment>");
        assert!(were_made(
            &beside.replace("Last {/* #last */}", "Least {/* #last */}")
        ));
        for (from, to) in [
            ("- two", "- one {/* #one */}\n  - two"),
            ("New", "Two lines\nof text"),
            ("New", "New\nTwo lines\nof text"),
            ("\nEnd", ""),
        ] {
            assert!(!were_made(&edited.wanted.replace(from, to)), "{to}");
        }
        let elsewhere = NOTE.replace("Still", "New {/* #x */}\nEnd {/* #y */}\nLast");
        assert!(!were_made(&elsewhere.replace("- one {/* #one */}\n", "")));
    }

    #[test]
    fn code_is_shown_and_compared_to_the_letter() {
        let note = "```xml\n<x id=\"one\"/>\n\n<x id=\"two\"/> {/* #no */}\n``` {/* #code */}\n\
                    Say `<x id=\"three\"/>` {/* #say */}\n\
                    <code-block id=\"more\">\n<y id=\"four\"/>\n\n</code-block>";
        let blocks = Blocks::of(note).unwrap();
        let ids: Vec<&str> = blocks.all.iter().map(|one| one.id.as_str()).collect();
        assert_eq!(ids, ["code", "say", "more"]);
        let swapped = "````xml\n```\n<x id=\"two\"/>\n<document id=\"new\">\n````";
        let edits = json!([{ "change": "code", "text": swapped }]);
        let shows = Edits::parse(&edits).unwrap().on(note).unwrap().shows;
        for line in [
            "- <x id=\"one\"/>",
            "+ <x id=\"two\"/>",
            "+ <document id=\"new\">",
        ] {
            assert!(shows.lines().any(|shown| shown == line), "{line}: {shows}");
        }
        let over_lines = "a `b\n<x id=\"five\"/>\nc` {/* #d */}\n<x id=\"six\"/>";
        assert_eq!(
            without_names(over_lines),
            "a `b\n<x id=\"five\"/>\nc`\n<x/>"
        );
        assert!(without_names(note).contains("three") && without_names(note).contains("four"));
        assert!(!without_names(note).contains("more"));
        assert_ne!(normal(note), normal(&note.replace("\n\n", "\n")));
        assert_eq!(normal("a\n\n```\nx\n```"), normal("a\n```\nx\n```"));
        let inside = "<callout id=\"out\">\n<code-block id=\"in\">\n</callout>\n</code-block>\n\
                      </callout>\nText {/* #text */}";
        assert_eq!(Blocks::of(inside).unwrap().all.len(), 3);
        let early = "<callout id=\"out\">\n`</callout>`\n<code-block id=\"in\">\nx\n</code-block>";
        assert!(Blocks::of(early).is_none());
    }

    #[test]
    fn what_is_only_quoted_was_not_kept() {
        let comment = "<comment id=\"t1\">90 g</comment>";
        for (block, kept) in [
            ("weight", comment),
            (
                "db",
                "<database id=\"db\"><record id=\"r1\">x</record></database>",
            ),
        ] {
            let refused = |text: String| on(json!([{ "change": block, "text": text }])).is_err();
            assert!(!refused(format!("New `x` {kept} `y`")), "{block}");
            for (before, after) in [
                ("`", "`"),
                ("`x\n", "\ny`"),
                ("```\n", "\n```"),
                ("<code-block>\n", "\n</code-block>"),
                ("<code-block>x</code-block><code-block>", "</code-block>"),
                ("{/* ", " */}"),
                ("<!-- ", " -->"),
                ("\\", ""),
                ("<a title='", "'>x</a>"),
            ] {
                assert!(refused(format!("{before}{kept}{after}")), "{before}");
            }
        }
        let empty = json!([{ "change": "weight", "text": "New <comment id=\"t1\"></comment>" }]);
        assert!(on(empty).is_err());
    }

    #[test]
    fn the_order_in_which_edits_are_given_does_not_matter() {
        for twice in [
            json!([{ "text": "x" }, { "text": "y" }]),
            json!([{ "after": "one", "text": "x" }, { "after": "one", "text": "y" }]),
        ] {
            assert!(on(twice).is_err());
        }
        let edited = on(json!([{ "text": "End" }, { "after": "last", "text": "Below" }]));
        assert!(edited.unwrap().wanted.ends_with("#last */}\nBelow\nEnd"));
        assert!(on(json!([{ "change": "one", "text": "- one" }])).is_err());
    }
}
