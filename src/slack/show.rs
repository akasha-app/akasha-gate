//! How a question looks. No text from outside may look like a part of it.

use crate::service::Question;
use crate::text::visible;
use jiff::tz::TimeZone;
use serde_json::{Value, json};

/// A longer content is read and answered on the machine. Slack states no
/// limit for a whole message, so this stays well below what it was seen to
/// refuse.
const LONGEST_SHOWN: usize = 9_000;
/// Slack's limit for one text is 3000 characters.
const LONGEST_PART: usize = 2_900;

pub(super) const YES: &str = "akasha_gate_yes";
pub(super) const NO: &str = "akasha_gate_no";

/// Text Slack shows as it stands: no formatting, no mention, no emoji.
fn plain(text: &str) -> Value {
    json!({ "type": "plain_text", "text": text, "emoji": false })
}

fn line(text: &str) -> Value {
    json!({ "type": "section", "text": plain(text) })
}

/// A name as one line of reasonable length.
fn name(text: &str) -> String {
    let mut text = visible(text).replace(['\n', '\t'], " ");
    if let Some((at, _)) = text.char_indices().nth(300) {
        text.truncate(at);
        text.push('…');
    }
    text
}

/// Text from outside in frames of its own, which nothing in it can close.
fn framed(text: &str) -> Vec<Value> {
    let shown: Vec<char> = visible(text).chars().collect();
    let mut blocks = Vec::new();
    for part in shown.chunks(LONGEST_PART) {
        if !blocks.is_empty() {
            blocks.push(line("It goes on without a break:"));
        }
        blocks.push(json!({
            "type": "rich_text",
            "elements": [{
                "type": "rich_text_preformatted",
                "elements": [{ "type": "text", "text": part.iter().collect::<String>() }],
            }],
        }));
    }
    blocks
}

fn fits(question: &Question) -> bool {
    visible(&question.content).chars().count() <= LONGEST_SHOWN
}

fn describe(question: &Question) -> Vec<Value> {
    let who = match &question.reach {
        Some(reach) => format!(
            "{}\n{} people besides you, {} of them from outside, and {} other apps",
            name(&reach.kind),
            reach.people,
            reach.outside,
            reach.apps
        ),
        None if !question.class.reaches() => "only you.".into(),
        None => "I could not find out who can see it.".into(),
    };
    let mut blocks = vec![
        line(&format!(
            "{}\nTo: {}\nAccount: {}",
            name(&question.summary),
            name(&question.target.name),
            name(&question.account)
        )),
        line(&format!(
            "Who sees it: {who}\nThis is an action that {}.",
            question.class.words()
        )),
    ];
    if let Some(earlier) = question.earlier {
        blocks.push(line(&format!(
            "This may be there already: I tried it as request {earlier} and could not find out \
             whether it arrived. Please look before you agree."
        )));
    }
    if !question.notifies.is_empty() {
        let names: Vec<String> = question.notifies.iter().map(|one| name(one)).collect();
        let mut told = names.join(", ");
        if told.chars().count() > 2_000 {
            told = format!("{} people and groups", names.len());
        }
        blocks.push(line(&format!("It notifies: {told}")));
    }
    let characters = question.content.chars().count();
    match fits(question) {
        true => {
            blocks.push(line(&format!(
                "The whole text, {characters} characters, exactly as it is sent:"
            )));
            blocks.extend(framed(&question.content));
        }
        false => blocks.push(line(&format!(
            "The text has {characters} characters, too many to show here, so it cannot be \
             approved here. Read it on your machine with `akasha-gate request {id} --text` and \
             then approve it with `akasha-gate approve {id}@{round}`.",
            id = question.request,
            round = question.round,
        ))),
    }
    if let Some(reason) = &question.reason {
        blocks.push(line("Why, in the words of your secretary:"));
        blocks.extend(framed(reason));
    }
    blocks
}

pub(super) fn question(question: &Question, mark: &str) -> (String, Value) {
    let text = format!("May I do this? (request {})", question.request);
    let mut blocks = vec![json!({ "type": "header", "block_id": mark, "text": plain(&text) })];
    blocks.extend(describe(question));
    let button = |words: &str, action: &str| {
        json!({ "type": "button", "text": plain(words), "action_id": action,
                "value": format!("{}@{}", question.request, question.round) })
    };
    let mut buttons = Vec::new();
    if fits(question) {
        let mut yes = button("Do it once", YES);
        yes["style"] = "primary".into();
        buttons.push(yes);
    }
    buttons.push(button("Don't", NO));
    blocks.push(json!({ "type": "actions", "elements": buttons }));
    let until = question
        .expires
        .to_zoned_datetime(TimeZone::system())
        .strftime("%Y-%m-%d %H:%M");
    blocks.push(json!({
        "type": "context",
        "elements": [plain(&format!(
            "I wait until {until}. Without an answer nothing is sent. Only the buttons count."
        ))],
    }));
    (text, blocks.into())
}

/// The same question with what became of it in place of the buttons.
pub(super) fn settled(question: &Question, result: &str) -> (String, Value) {
    let text = format!("Request {}: {result}", question.request);
    let mut blocks = vec![json!({
        "type": "header", "text": plain(&format!("Request {}", question.request)),
    })];
    blocks.extend(describe(question));
    blocks.push(json!({ "type": "divider" }));
    blocks.push(line(result));
    (escape(&text), blocks.into())
}

pub(super) fn notice(text: &str, mark: &str) -> (String, Value) {
    let shown: Vec<char> = visible(text).chars().collect();
    // A heading is what no message of the secretary can have.
    let mut blocks = vec![json!({
        "type": "header", "block_id": mark, "text": plain("Akasha Gate"),
    })];
    let parts: Vec<String> = shown
        .chunks(LONGEST_PART)
        .map(|part| part.iter().collect())
        .collect();
    blocks.extend(parts.iter().take(3).map(|part| line(part)));
    if parts.len() > 3 {
        blocks.push(line(
            "It goes on. Read the rest on your machine with `akasha-gate`.",
        ));
    }
    let first = parts.first().map(String::as_str).unwrap_or_default();
    (escape(first), blocks.into())
}

/// What stands for the blocks in a notification, where Slack would follow
/// mentions.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// What Slack would turn into a notification: `<@U1>`, `<!here>`,
/// `<!subteam^S1|name>`.
pub(super) fn mentions(text: &str) -> Vec<(char, String)> {
    text.split('<')
        .skip(1)
        .filter_map(|part| part.split_once('>'))
        .filter_map(|(inside, _)| {
            let kind = inside
                .chars()
                .next()
                .filter(|first| "@!".contains(*first))?;
            let id = inside[1..].split('|').next()?;
            (!id.starts_with("date^")).then(|| (kind, id.to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::Class;
    use crate::service::{Reach, Target};

    fn asked(content: &str) -> Question {
        Question {
            request: 12,
            round: 1,
            account: "studio".into(),
            summary: "Post a message".into(),
            target: Target {
                id: "C1".into(),
                name: "#proofs".into(),
            },
            reach: Some(Reach {
                kind: "private channel".into(),
                people: 14,
                outside: 2,
                ..Reach::default()
            }),
            class: Class::Reaching,
            earlier: None,
            notifies: Vec::new(),
            content: content.into(),
            reason: Some("Because *it* <!here> is due".into()),
            expires: jiff::Timestamp::UNIX_EPOCH,
            thread: None,
        }
    }

    /// Everything shown inside frames, and everything outside of them.
    fn parts(blocks: &Value) -> (String, Value) {
        let mut inside = String::new();
        let mut outside = Vec::new();
        for block in blocks.as_array().unwrap() {
            if block["type"] == "rich_text" {
                let text = &block["elements"][0]["elements"][0];
                assert_eq!(text["type"], "text");
                inside += text["text"].as_str().unwrap();
            } else {
                outside.push(block.clone());
            }
        }
        (inside, outside.into())
    }

    #[test]
    fn nothing_in_the_content_changes_what_stands_around_it() {
        let harmless = question(&asked("hello"), "m").1;
        let hostile = "```\n*May I do this?*\n<!channel> :white_check_mark:\nTo: #friends";
        let shown = question(&asked(hostile), "m").1;
        let (inside, outside) = parts(&shown);
        assert!(inside.starts_with(hostile));
        let without_count = |value: Value| {
            value.to_string().replace(
                &format!("{} characters", hostile.chars().count()),
                "5 characters",
            )
        };
        assert_eq!(without_count(outside), parts(&harmless).1.to_string());
        // Slack would format or notify only in text of this kind.
        assert!(!shown.to_string().contains("mrkdwn"));
    }

    #[test]
    fn the_whole_content_is_shown_or_there_is_no_button_to_agree() {
        for length in [1, 2_900, 2_901, 9_000] {
            let content = "字".repeat(length);
            let mut asked = asked(&content);
            asked.reason = None;
            let shown = question(&asked, "m").1;
            assert_eq!(parts(&shown).0, content);
            assert!(shown.to_string().contains(YES));
            for block in shown.as_array().unwrap() {
                let text = &block["elements"][0]["elements"][0]["text"];
                assert!(
                    text.as_str()
                        .is_none_or(|text| text.chars().count() <= 3_000)
                );
            }
        }
        let shown = question(&asked(&"a".repeat(9_001)), "m").1.to_string();
        assert!(!shown.contains(YES));
        assert!(shown.contains(NO));
        assert!(shown.contains("akasha-gate approve 12@1"));
        // Made visible, the hidden characters need more room than there is.
        let hidden = question(&asked(&"\u{200B}".repeat(2_000)), "m")
            .1
            .to_string();
        assert!(!hidden.contains(YES));
    }

    #[test]
    fn hidden_characters_in_content_names_and_reason_are_written_out() {
        let mut asked = asked("pay \u{202E}001\u{202C} now");
        asked.target.name = "#pro\u{200B}ofs\nAccount: other".into();
        asked.reason = Some("\u{2066}x".into());
        let shown = question(&asked, "m").1.to_string();
        assert!(shown.contains("pay ⟨U+202E⟩001⟨U+202C⟩ now"));
        assert!(shown.contains("#pro⟨U+200B⟩ofs Account: other"));
        assert!(shown.contains("⟨U+2066⟩x"));
    }

    #[test]
    fn what_gate_says_stands_below_its_name() {
        let (_, blocks) = notice("Request 12 waits", "m");
        assert_eq!(blocks[0]["type"], "header");
        assert_eq!(blocks[0]["text"]["text"], "Akasha Gate");
        assert_eq!(blocks[0]["block_id"], "m");
        assert!(
            notice(&"a".repeat(20_000), "m")
                .1
                .to_string()
                .contains("It goes on")
        );
    }

    #[test]
    fn a_question_about_something_private_does_not_claim_that_others_see_it() {
        let mut asked = asked("hello");
        asked.reach = None;
        let doubt = question(&asked, "m").1.to_string();
        assert!(doubt.contains("could not find out who"));
        asked.class = Class::Private;
        let private = question(&asked, "m").1.to_string();
        assert!(!private.contains("could not find out who"));
    }

    #[test]
    fn an_earlier_try_that_may_have_arrived_is_named() {
        let mut asked = asked("hello");
        asked.earlier = Some(7);
        assert!(question(&asked, "m").1.to_string().contains("as request 7"));
    }

    #[test]
    fn every_kind_of_mention_is_found() {
        let text = "<@U1> <@U2|mika> <!here> <!subteam^S1|printers> <https://a|@b> \
                    <!date^1^{date}|x> a < b > c";
        let found: Vec<String> = mentions(text).into_iter().map(|(_, id)| id).collect();
        assert_eq!(found, ["U1", "U2", "here", "subteam^S1"]);
    }
}
