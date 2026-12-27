//! Answers for a person to read.

use jiff::{Timestamp, tz::TimeZone};
use serde_json::Value;
use std::fmt::Write;

/// The text with everything written out that would otherwise not be seen,
/// or would change the order the rest is read in.
pub fn visible(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut before = None;
    for one in text.chars() {
        // An emoji and the mark that colours it belong together.
        let colours = one == '\u{FE0F}' && before.is_some_and(|before: char| !hidden(before));
        if hidden(one) && !colours {
            let _ = write!(shown, "⟨U+{:04X}⟩", u32::from(one));
        } else {
            shown.push(one);
        }
        before = Some(one);
    }
    shown
}

fn hidden(one: char) -> bool {
    match one {
        '\n' | '\t' => false,
        one if one.is_control() => true,
        _ => matches!(u32::from(one),
            // Formatting marks, joiners, direction and invisible operators.
            0x00AD | 0x034F | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891
            | 0x08E2 | 0x180B..=0x180F | 0x200B..=0x200F | 0x2028..=0x202E
            | 0x2060..=0x206F | 0xFE00..=0xFE0F | 0xFEFF | 0xFFF0..=0xFFFB | 0x110BD | 0x110CD
            | 0x13430..=0x1345F | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF
            // Letters and patterns that are blank.
            | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x2800 | 0x3164 | 0xFFA0
            // Spaces that only look like one.
            | 0x00A0 | 0x1680 | 0x2000..=0x200A | 0x202F | 0x205F
            // No agreed meaning, so no telling what is seen.
            | 0xE000..=0xF8FF | 0xF0000..=0x10FFFF),
    }
}

/// An answer in lines instead of JSON.
pub fn render(answer: &Value) -> String {
    let mut out = String::new();
    if let Some(requests) = answer["requests"].as_array() {
        for request in requests {
            summary(&mut out, request);
        }
        if requests.is_empty() {
            out += "no requests\n";
        }
    } else if answer["judge"].is_array() {
        for (list, title) in [("judge", "for the model"), ("waiting", "for you")] {
            let _ = writeln!(out, "{title}:");
            for request in answer[list].as_array().into_iter().flatten() {
                summary(&mut out, request);
            }
        }
    } else if let Some(policy) = answer["policy"].as_str() {
        for line in policy.lines() {
            let _ = writeln!(out, "{}", visible(line));
        }
    } else if answer["request"].is_object() {
        let request = &answer["request"];
        summary(&mut out, request);
        details(&mut out, request);
        match answer["content"].as_str() {
            Some(content) => framed(&mut out, "what is sent, whole", content),
            None if !answer["content"].is_null() || answer["record"].is_array() => {
                out += "  its text was removed\n";
            }
            None => {}
        }
        if let Some(reason) = request["reason"].as_str() {
            framed(&mut out, "why, in the words of the secretary", reason);
        }
        for words in answer["words"].as_array().into_iter().flatten() {
            let text = words["text"].as_str().unwrap_or_default();
            framed(&mut out, &format!("you said {}", time(&words["at"])), text);
        }
        if let Some(why) = request["judged"]["why"].as_str() {
            let title = format!("the model says {}", word(&request["judged"]["verdict"]));
            framed(&mut out, &title, why);
        }
        entries(&mut out, &answer["record"]);
    } else if answer["record"].is_array() {
        entries(&mut out, &answer["record"]);
    } else if let Some(rules) = answer["rules"].as_array() {
        for rule in rules {
            let _ = writeln!(
                out,
                "{}  {}",
                rule["number"],
                visible(rule["rule"].as_str().unwrap_or_default())
            );
        }
        if rules.is_empty() {
            out += "no rules\n";
        }
        let _ = writeln!(out, "in {}", answer["file"].as_str().unwrap_or_default());
    } else {
        tree(&mut out, answer, 0);
    }
    if answer["more"] == true {
        out += "(there are more; see --limit)\n";
    }
    out.trim_end().to_owned()
}

fn word(value: &Value) -> String {
    visible(value.as_str().unwrap_or_default()).replace('\n', " ")
}

fn summary(out: &mut String, request: &Value) {
    let _ = writeln!(
        out,
        "{}  [{}] {} to {} on {}",
        word(&request["ref"]),
        word(&request["state"]),
        word(&request["summary"]),
        word(&request["target"]["name"]),
        word(&request["account"])
    );
}

fn details(out: &mut String, request: &Value) {
    let whose = match request["as"].as_str() {
        Some("person") => "done by you",
        Some("app") => "done by the assistant",
        _ => "not known",
    };
    let _ = writeln!(out, "  appears as: {whose}");
    if request["reach"]["public"] == true {
        let _ = writeln!(out, "  reaches: {}", word(&request["reach"]["kind"]));
    } else if let Some(reach) = request["reach"].as_object() {
        let _ = writeln!(
            out,
            "  reaches: {}, {} people, {} from outside, {} apps",
            word(&reach["kind"]),
            reach["people"],
            reach["outside"],
            reach["apps"]
        );
    }
    if request["reach"].is_null() && request["class"] == "reaching" {
        *out += "  reaches: Gate could not find out who can see it\n";
    }
    if let Some(earlier) = request["earlier"].as_i64() {
        let _ = writeln!(
            out,
            "  it may be there already: request {earlier} was the same, and its outcome is unknown"
        );
    }
    for told in request["notifies"].as_array().into_iter().flatten() {
        let _ = writeln!(out, "  notifies: {}", word(told));
    }
    let _ = writeln!(
        out,
        "  for {}, asked {}, expires {}",
        word(&request["subject"]),
        time(&request["created"]),
        time(&request["expires"])
    );
    if let Some(link) = request["reference"]["link"].as_str() {
        let _ = writeln!(out, "  {}", visible(link));
    }
}

/// Every line is marked, so that a text cannot pass for what stands around it.
fn framed(out: &mut String, title: &str, text: &str) {
    let _ = writeln!(out, "  {title} ({} characters):", text.chars().count());
    for line in text.split('\n') {
        let _ = writeln!(out, "  | {}", visible(line));
    }
}

fn entries(out: &mut String, entries: &Value) {
    for entry in entries.as_array().into_iter().flatten() {
        let _ = write!(out, "{}  {}", time(&entry["at"]), word(&entry["event"]));
        for (name, value) in entry.as_object().into_iter().flatten() {
            if !["at", "event", "n"].contains(&name.as_str()) && !value.is_null() {
                let value = match value {
                    Value::String(_) => word(value),
                    value => visible(&value.to_string()),
                };
                let _ = write!(out, "  {name}={value}");
            }
        }
        out.push('\n');
    }
}

fn time(value: &Value) -> String {
    value
        .as_str()
        .and_then(|text| text.parse::<Timestamp>().ok())
        .map(|at| {
            at.to_zoned_datetime(TimeZone::system())
                .strftime("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

fn tree(out: &mut String, value: &Value, depth: usize) {
    let fields: Vec<(String, &Value)> = match value {
        Value::Object(fields) => fields
            .iter()
            .map(|(name, one)| (name.clone(), one))
            .collect(),
        Value::Array(items) => items.iter().map(|one| ("-".into(), one)).collect(),
        _ => return,
    };
    for (name, one) in fields {
        let indent = "  ".repeat(depth);
        match one {
            Value::Object(_) | Value::Array(_) => {
                let _ = writeln!(out, "{indent}{name}");
                tree(out, one, depth + 1);
            }
            Value::String(text) => {
                let _ = writeln!(out, "{indent}{name}: {}", visible(text));
            }
            Value::Null => {}
            other => {
                let _ = writeln!(out, "{indent}{name}: {other}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nothing_in_a_text_stays_unseen_or_turns_the_reading_around() {
        assert_eq!(visible("a\u{202E}b\u{200B}c"), "a⟨U+202E⟩b⟨U+200B⟩c");
        assert_eq!(visible("x\u{E0041}\u{3164}"), "x⟨U+E0041⟩⟨U+3164⟩");
        assert_eq!(visible("\u{1b}[2J\r"), "⟨U+001B⟩[2J⟨U+000D⟩");
        assert_eq!(visible("\u{FE0F}\u{FE0F}"), "⟨U+FE0F⟩⟨U+FE0F⟩");
    }

    #[test]
    fn ordinary_writing_stays_as_it_is() {
        for text in ["校正刷り　二枚\n\tです。", "שלום", "❤\u{FE0F} café", "👍🏽"]
        {
            assert_eq!(visible(text), text);
        }
    }

    #[test]
    fn whoever_decides_is_told_in_whose_name_it_appears() {
        let shown = |acts_as: Value| {
            let mut out = String::new();
            details(&mut out, &json!({ "as": acts_as }));
            out
        };
        assert!(shown("person".into()).contains("appears as: done by you"));
        assert!(shown("app".into()).contains("appears as: done by the assistant"));
        assert!(shown(Value::Null).contains("appears as: not known"));
    }

    #[test]
    fn where_anybody_can_see_it_nobody_is_counted() {
        let shown = |public: bool| {
            let mut out = String::new();
            let reach = json!({ "kind": "public repository", "public": public,
                                "people": 0, "outside": 0, "apps": 0 });
            details(&mut out, &json!({ "reach": reach }));
            out.contains("0 people")
        };
        assert_eq!((shown(true), shown(false)), (false, true));
    }

    #[test]
    fn a_text_cannot_pass_for_the_lines_around_it() {
        let shown = render(&json!({
            "request": { "ref": "3@1", "state": "waiting", "summary": "Post a message",
                         "target": { "name": "#proofs" }, "account": "studio" },
            "content": "Hello\n4@1  [done] Post a message to #proofs on studio",
            "record": [],
        }));
        assert_eq!(shown.lines().filter(|line| line.contains("4@1")).count(), 1);
        assert!(shown.contains("  | 4@1"));
    }
}
