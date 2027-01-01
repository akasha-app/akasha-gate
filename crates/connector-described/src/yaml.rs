//! An answer that is a text in YAML and not in JSON.

use saphyr_parser::{Event, Parser, ScalarStyle};
use serde_json::{Map, Value};

const LARGEST: usize = 1024 * 1024;
const DEEPEST: usize = 32;

/// Nothing where anything in it is in doubt: where a name comes twice, where one
/// part refers to another, or where a part says of what type it is. What a word
/// means is not guessed, so that `no` and `1.0` stay the texts they are.
pub fn read(text: &str) -> Option<Value> {
    if text.len() > LARGEST {
        return None;
    }
    let mut reading = Reading(Parser::new_from_str(text));
    reading.meets(|event| matches!(event, Event::StreamStart))?;
    reading.meets(|event| matches!(event, Event::DocumentStart(_)))?;
    let first = reading.next()?;
    let value = reading.value(first, DEEPEST)?;
    reading.meets(|event| matches!(event, Event::DocumentEnd))?;
    reading.meets(|event| matches!(event, Event::StreamEnd))?;
    Some(value)
}

struct Reading<'a>(Parser<'a, saphyr_parser::StrInput<'a>>);

impl<'a> Reading<'a> {
    fn next(&mut self) -> Option<Event<'a>> {
        Some(self.0.next_event()?.ok()?.0)
    }

    fn meets(&mut self, expected: impl Fn(&Event) -> bool) -> Option<()> {
        expected(&self.next()?).then_some(())
    }

    fn value(&mut self, event: Event<'a>, depth: usize) -> Option<Value> {
        let deeper = depth.checked_sub(1)?;
        // 0 stands for no anchor.
        match event {
            Event::Scalar(text, ScalarStyle::Plain, 0, None)
                if matches!(&*text, "" | "~" | "null") =>
            {
                Some(Value::Null)
            }
            Event::Scalar(text, _, 0, None) => Some(text.into_owned().into()),
            Event::SequenceStart(0, None) => {
                let mut list = Vec::new();
                loop {
                    match self.next()? {
                        Event::SequenceEnd => return Some(list.into()),
                        event => list.push(self.value(event, deeper)?),
                    }
                }
            }
            Event::MappingStart(0, None) => {
                let mut fields = Map::new();
                loop {
                    let name = match self.next()? {
                        Event::MappingEnd => return Some(fields.into()),
                        Event::Scalar(name, _, 0, None) => name.into_owned(),
                        _ => return None,
                    };
                    let event = self.next()?;
                    let value = self.value(event, deeper)?;
                    if fields.insert(name, value).is_some() {
                        return None;
                    }
                }
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_text_is_read_without_guessing_what_its_words_mean() {
        let text = "page:\n count: 2\n more: false\nnotes:\n -\n  id: 007\n  at: 2027-01-08T03:00:00.000Z\n  \
                    link: https://wall.example/7\n  by: null\n -\n  id: no\n  text: |\n   -\n    id: 8\nempty: []\n";
        assert_eq!(
            read(text).unwrap(),
            json!({
                "page": { "count": "2", "more": "false" },
                "notes": [
                    { "id": "007", "at": "2027-01-08T03:00:00.000Z",
                      "link": "https://wall.example/7", "by": null },
                    { "id": "no", "text": "-\n id: 8\n" },
                ],
                "empty": [],
            })
        );
    }

    #[test]
    fn what_can_be_read_in_two_ways_is_not_read() {
        for text in [
            "a: 1\na: 2",
            "a: {b: 1, b: 2}",
            "a: &x 1\nb: *x",
            "a: &x 1",
            "a: !!str 1",
            "a: !other {}",
            "a: The kiln: it is dry",
            "a: 1\n---\nb: 2",
            "a: [1",
            // The first line of what somebody wrote is indented, and the next is not.
            "notes:\n -\n  id: 1\n  text: |\n       It is dry.\n   -\n    id: 2",
            "? [a]\n: 1",
            "",
        ] {
            assert_eq!(read(text), None, "{text:?}");
        }
    }

    #[test]
    fn what_is_too_deep_or_too_large_is_not_read() {
        let nested = |deep: usize| format!("{}{}", "[".repeat(deep), "]".repeat(deep));
        assert!(read(&nested(DEEPEST)).is_some());
        assert_eq!(read(&nested(DEEPEST + 1)), None);
        assert_eq!(read(&"[".repeat(LARGEST)), None);
        let long = |length: usize| format!("a: {}", "b".repeat(length - 3));
        assert!(read(&long(LARGEST)).is_some());
        assert_eq!(read(&long(LARGEST + 1)), None);
    }
}
