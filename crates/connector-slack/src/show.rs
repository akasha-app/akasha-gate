//! How what Gate says itself looks. No text from outside may look like a part
//! of it.

use akasha_gate_connector::service::Note;
use akasha_gate_connector::text::visible;
use serde_json::{Value, json};

/// Slack's limit for one text is 3000 characters.
const LONGEST_PART: usize = 2_900;

/// Text Slack shows as it stands: no formatting, no mention, no emoji.
fn plain(text: &str) -> Value {
    json!({ "type": "plain_text", "text": text, "emoji": false })
}

fn line(text: &str) -> Value {
    json!({ "type": "section", "text": plain(text) })
}

pub(super) fn note(note: &Note, mark: &str) -> (String, Value) {
    let shown: Vec<char> = visible(&note.text).chars().collect();
    // A heading is what no message of the secretary can have.
    let heading = note.heading.unwrap_or("Akasha Gate");
    let mut blocks = vec![json!({
        "type": "header", "block_id": mark, "text": plain(heading),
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
    if let Some(link) = &note.link {
        blocks.push(json!({
            "type": "rich_text",
            "elements": [{
                "type": "rich_text_section",
                "elements": [{ "type": "link", "url": link }],
            }],
        }));
    }
    let first = parts.first().map(String::as_str).unwrap_or_default();
    (escape(first), blocks.into())
}

/// Whether a message of the app's is one Gate said itself.
pub(super) fn is_note(message: &Value) -> bool {
    message["blocks"][0]["type"] == "header"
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

    #[test]
    fn what_gate_says_stands_below_its_name() {
        let (_, blocks) = note(&"Request 12 waits".into(), "m");
        assert_eq!(blocks[0]["type"], "header");
        assert_eq!(blocks[0]["text"]["text"], "Akasha Gate");
        assert_eq!(blocks[0]["block_id"], "m");
        let long = "a".repeat(20_000);
        assert!(
            note(&long.as_str().into(), "m")
                .1
                .to_string()
                .contains("It goes on")
        );
    }

    #[test]
    fn a_word_for_how_a_request_stands_takes_the_place_of_the_name() {
        let said = Note {
            heading: Some("Sent"),
            .."A message to #proofs was sent.".into()
        };
        let (_, blocks) = note(&said, "m");
        assert_eq!(blocks[0]["text"]["text"], "Sent");
        assert!(!blocks.to_string().contains("Akasha Gate"));
        assert!(is_note(&json!({ "blocks": blocks })));
        assert!(!is_note(&json!({ "text": "It came today." })));
    }

    #[test]
    fn a_name_in_what_gate_says_neither_hides_nor_notifies() {
        let (text, blocks) = note(&"pin to #pro\u{200B}ofs <!here>".into(), "m");
        assert_eq!(text, "pin to #pro⟨U+200B⟩ofs &lt;!here&gt;");
        // Slack would format or notify only in text of this kind.
        assert!(!blocks.to_string().contains("mrkdwn"));
        assert!(blocks.to_string().contains("#pro⟨U+200B⟩ofs"));
    }

    #[test]
    fn every_kind_of_mention_is_found() {
        let text = "<@U1> <@U2|mika> <!here> <!subteam^S1|printers> <https://a|@b> \
                    <!date^1^{date}|x> a < b > c";
        let found: Vec<String> = mentions(text).into_iter().map(|(_, id)| id).collect();
        assert_eq!(found, ["U1", "U2", "here", "subteam^S1"]);
    }
}
