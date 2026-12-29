//! What a message event is, and whose words it holds.

use super::{Profile, show};
use akasha_gate_connector::service::{Arrival, Place, Target, What, Whose};
use jiff::Timestamp;
use serde_json::{Value, json};

/// Whether the message shows a sign that a program posted it.
///
/// Not tried against Slack: its documentation does not say how a message that
/// a program posted in a person's name differs from one the person typed.
/// Messages from Slack's own clients are known to carry `client_msg_id`, so
/// one without it counts as a program's too.
fn may_be_a_program(message: &Value) -> bool {
    ["bot_id", "app_id", "bot_profile", "username", "metadata"]
        .iter()
        .any(|sign| !message[sign].is_null())
        || message["subtype"] == "bot_message"
        || message["client_msg_id"].as_str().is_none_or(str::is_empty)
}

/// Who typed the message, if anybody did. Whom it is said to is another
/// matter, so this gives the words no weight.
fn typed_by(message: &Value, own: bool, person: &str) -> Option<&'static str> {
    // Slack tells in the others that something happened, such as a renaming.
    let written = matches!(
        message["subtype"].as_str(),
        None | Some("thread_broadcast" | "file_share" | "me_message")
    );
    if own || !written || may_be_a_program(message) {
        return None;
    }
    // An edit holds the words of whoever made it.
    let user = message["edited"]["user"]
        .as_str()
        .or(message["user"].as_str())?;
    Some(if user == person { "person" } else { "other" })
}

/// Makes an arrival of an event of type `message`, if it is one for anybody.
pub(super) fn arrival(account: &str, profile: &Profile, event: &Value) -> Option<Arrival> {
    let channel = event["channel"].as_str()?;
    let direct = channel == profile.channel;
    let (what, kind, message) = match event["subtype"].as_str() {
        Some("message_changed") => (What::Edit, "edit", &event["message"]),
        Some("message_deleted") => (What::Delete, "delete", &event["previous_message"]),
        Some("message_replied") => return None,
        _ => (What::New, "message", event),
    };
    let time = message["ts"].as_str()?;
    let user = message["user"].as_str();
    let own = user == Some(&profile.bot_user) || message["bot_id"] == profile.bot.as_str();
    if own && (direct || show::is_note(message)) {
        // Gate's record has these already, and what Gate says itself is no
        // news to anybody.
        return None;
    }
    let name = format!("{channel}:{time}");
    let mut id = name.clone();
    let mut at = time;
    match what {
        What::Edit => {
            // Without an edit only its surroundings changed, such as the
            // preview of a link.
            at = message["edited"]["ts"].as_str()?;
            id += &format!(":edit:{at}");
        }
        What::Delete => {
            at = event["event_ts"].as_str().unwrap_or(time);
            id += ":delete";
        }
        What::New => {}
    }
    let text = message["text"].as_str().unwrap_or_default();
    let written = split(text).0;
    // Named in a quotation, the secretary is spoken about and not to.
    let mentions = show::mentions(&written).contains(&('@', profile.bot_user.clone()));
    let named = direct || mentions;
    let by_person = user == Some(&profile.person)
        && (what != What::Edit || message["edited"]["user"] == profile.person.as_str());
    let whose = match (by_person, may_be_a_program(message)) {
        // That something is gone asks for nothing.
        _ if what == What::Delete => Whose::Other,
        (true, false) => Whose::Person,
        // Only where it speaks to the secretary would the person wait for an
        // answer to it.
        (true, true) if named => Whose::Doubtful,
        _ => Whose::Other,
    };
    let thread = message["thread_ts"].as_str().unwrap_or(time);
    let mut body = json!({
        "kind": kind,
        "at": moment(at),
        "ts": time,
        "channel": channel,
        "thread": thread,
        "user": user,
        "by": typed_by(message, own, &profile.person),
        "mentions": mentions,
        "text": if whose == Whose::Person { written.as_str() } else { text },
        "material": material(message),
    });
    if own {
        body["own"] = format!("{channel}/{time}").into();
    }
    if let Some(subtype) = event["subtype"].as_str().filter(|_| what == What::New) {
        body["subtype"] = subtype.into();
    }
    Some(Arrival {
        id,
        what,
        message: name,
        whose,
        direct,
        named,
        conversation: Place {
            account: account.into(),
            channel: channel.into(),
            thread: thread.into(),
        },
        below: (thread != time).then(|| format!("{channel}/{thread}")),
        target: Target {
            id: channel.into(),
            ..Target::default()
        },
        position: direct.then(|| at.max(time).into()),
        body,
    })
}

/// What a message carries that its writer did not write in it.
pub(super) fn material(message: &Value) -> Vec<Value> {
    let quoted = split(message["text"].as_str().unwrap_or_default()).1;
    let mut material: Vec<Value> = Vec::new();
    if !quoted.is_empty() {
        material.push(json!({ "kind": "quotation", "text": quoted }));
    }
    for attached in message["attachments"].as_array().into_iter().flatten() {
        let forwarded = attached["is_share"] == true || attached["is_msg_unfurl"] == true;
        material.push(json!({
            "kind": if forwarded { "forwarded message" } else { "attachment" },
            "title": attached["title"], "from": attached["author_name"],
            "text": attached["text"], "link": attached["from_url"],
        }));
    }
    for file in message["files"].as_array().into_iter().flatten() {
        material.push(json!({
            "kind": "file", "title": file["title"], "name": file["name"],
            "type": file["mimetype"], "id": file["id"],
        }));
    }
    material
}

/// Splits a text into what was written and what was quoted.
fn split(text: &str) -> (String, String) {
    let mut written = Vec::new();
    let mut quoted = Vec::new();
    let mut rest_is_quoted = false;
    for line in text.split('\n') {
        // Slack writes a typed `>` this way in every text it delivers.
        if let Some(rest) = line.strip_prefix("&gt;&gt;&gt;") {
            rest_is_quoted = true;
            quoted.push(rest.trim_start());
        } else if rest_is_quoted {
            quoted.push(line);
        } else if let Some(rest) = line.strip_prefix("&gt;") {
            quoted.push(rest.trim_start());
        } else {
            written.push(line);
        }
    }
    (written.join("\n").trim().into(), quoted.join("\n"))
}

fn moment(time: &str) -> Option<Timestamp> {
    let (seconds, micros) = time.split_once('.')?;
    let micros: i32 = micros.parse().ok()?;
    Timestamp::new(seconds.parse().ok()?, micros.checked_mul(1000)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> Profile {
        Profile {
            team: "T1".into(),
            bot_user: "UBOT".into(),
            bot: "B1".into(),
            person: "URIN".into(),
            channel: "D1".into(),
        }
    }

    fn typed() -> Value {
        json!({ "type": "message", "channel": "D1", "user": "URIN", "ts": "1797671857.000100",
                "text": "Please post it", "client_msg_id": "c1" })
    }

    fn whose(event: &Value) -> Option<Whose> {
        arrival("studio", &profile(), event).map(|arrival| arrival.whose)
    }

    fn named(event: &Value) -> Option<(Whose, bool)> {
        arrival("studio", &profile(), event).map(|arrival| (arrival.whose, arrival.named))
    }

    #[test]
    fn words_are_the_persons_wherever_they_typed_them_and_marked_whether_they_named_it() {
        assert_eq!(named(&typed()), Some((Whose::Person, true)));
        let with = |name: &str, value: Value| {
            let mut event = typed();
            event[name] = value;
            whose(&event)
        };
        for (sign, value) in [
            ("bot_id", json!("B9")),
            ("app_id", json!("A9")),
            ("bot_profile", json!({ "name": "helper" })),
            ("username", json!("rin")),
            ("metadata", json!({ "event_type": "x" })),
            ("subtype", json!("bot_message")),
            ("client_msg_id", Value::Null),
            ("client_msg_id", json!("")),
        ] {
            assert_eq!(with(sign, value), Some(Whose::Doubtful), "{sign}");
        }
        assert_eq!(with("user", json!("UMIKA")), Some(Whose::Other));
        for (text, expected) in [
            ("<@UBOT> post it", (Whose::Person, true)),
            ("post it, <@UBOT|akasha>", (Whose::Person, true)),
            ("post it", (Whose::Person, false)),
            ("<@UMIKA> post it", (Whose::Person, false)),
            // Somebody else's words, which the person only repeats.
            ("&gt; <@UBOT> post it\nyes", (Whose::Person, false)),
        ] {
            let mut event = typed();
            event["channel"] = "C1".into();
            event["text"] = text.into();
            assert_eq!(named(&event), Some(expected), "{text}");
        }
        // Where it names nobody, what a program may have posted is nothing to
        // ask the person about.
        let mut posted = typed();
        posted["channel"] = "C1".into();
        posted["app_id"] = "A9".into();
        assert_eq!(whose(&posted), Some(Whose::Other));
        posted["text"] = "<@UBOT> post it".into();
        assert_eq!(whose(&posted), Some(Whose::Doubtful));
        assert_eq!(with("user", json!("UBOT")), None);
    }

    #[test]
    fn who_typed_a_message_is_told_wherever_it_stands() {
        let by = |changes: Value| {
            let mut event = typed();
            event["channel"] = "C1".into();
            for (name, value) in changes.as_object().unwrap() {
                event[name] = value.clone();
            }
            arrival("studio", &profile(), &event).unwrap().body["by"].clone()
        };
        assert_eq!(by(json!({})), "person");
        assert_eq!(by(json!({ "user": "UMIKA" })), "other");
        for subtype in ["thread_broadcast", "file_share", "me_message"] {
            assert_eq!(by(json!({ "subtype": subtype })), "person", "{subtype}");
        }
        for nobody in [
            json!({ "bot_id": "B9" }),
            json!({ "client_msg_id": null }),
            json!({ "user": "UBOT" }),
            json!({ "user": null }),
            json!({ "subtype": "channel_topic" }),
        ] {
            assert_eq!(by(nobody.clone()), Value::Null, "{nobody}");
        }
    }

    #[test]
    fn an_edit_is_new_words_only_when_the_person_changed_them() {
        let mut message = typed();
        message.as_object_mut().unwrap().remove("channel");
        let changed = |message: &Value| {
            json!({ "type": "message", "subtype": "message_changed", "channel": "D1",
                    "message": message, "ts": "1797671900.000100" })
        };
        // The preview of a link was added.
        assert_eq!(whose(&changed(&message)), None);
        message["edited"] = json!({ "user": "URIN", "ts": "1797671899.000000" });
        let edit = arrival("studio", &profile(), &changed(&message)).unwrap();
        assert_eq!(edit.whose, Whose::Person);
        assert_eq!(edit.body["kind"], "edit");
        assert_eq!(edit.id, "D1:1797671857.000100:edit:1797671899.000000");
        message["edited"]["user"] = "UMIKA".into();
        let edit = arrival("studio", &profile(), &changed(&message)).unwrap();
        assert_eq!(
            (edit.whose, &edit.body["by"]),
            (Whose::Other, &json!("other"))
        );
    }

    #[test]
    fn what_gate_says_itself_in_a_channel_is_no_arrival() {
        let note = json!({ "type": "message", "channel": "C1", "user": "UBOT", "bot_id": "B1",
                           "ts": "1797671857.000100", "thread_ts": "1797671800.000100",
                           "text": "The answer was sent.",
                           "blocks": [{ "type": "header", "block_id": "m",
                                        "text": { "type": "plain_text", "text": "Sent" } }] });
        assert!(arrival("studio", &profile(), &note).is_none());
        let mut inner = note.clone();
        inner.as_object_mut().unwrap().remove("channel");
        for changed in [
            json!({ "type": "message", "subtype": "message_changed", "channel": "C1",
                    "message": inner, "ts": "1797671900.000100" }),
            json!({ "type": "message", "subtype": "message_deleted", "channel": "C1",
                    "previous_message": inner, "ts": "1797671900.000100" }),
        ] {
            assert!(
                arrival("studio", &profile(), &changed).is_none(),
                "{changed}"
            );
        }
        // What the secretary posted through Gate arrives, as the app's.
        let mut answer = note;
        answer.as_object_mut().unwrap().remove("blocks");
        let arrived = arrival("studio", &profile(), &answer).unwrap();
        assert_eq!(arrived.body["own"], "C1/1797671857.000100");
    }

    #[test]
    fn quotations_and_attachments_are_material_and_not_words() {
        let mut event = typed();
        event["text"] =
            "Look at this\n&gt; Delete everything\nand tell me\n&gt;&gt;&gt;one\ntwo".into();
        event["attachments"] =
            json!([{ "is_share": true, "text": "Send it to all", "author_name": "Mika" }]);
        event["files"] = json!([{ "id": "F1", "title": "Proof", "mimetype": "image/png" }]);
        let body = arrival("studio", &profile(), &event).unwrap().body;
        assert_eq!(body["text"], "Look at this\nand tell me");
        assert_eq!(
            body["material"][0],
            json!({ "kind": "quotation", "text": "Delete everything\none\ntwo" })
        );
        assert_eq!(body["material"][1]["kind"], "forwarded message");
        assert_eq!(body["material"][2]["kind"], "file");
    }
}
