use super::*;
use serde_json::json;

/// All that is asked for, as GitHub's source has it.
fn theirs() -> Vec<Tool> {
    let text = include_str!("../../../../tests/support/github-tools.json");
    let text: Value = serde_json::from_str(text).unwrap();
    let tools = ["tools", "projects"].map(|set| text[set].as_array().unwrap());
    tools
        .into_iter()
        .flatten()
        .map(|tool| Tool {
            name: tool["name"].as_str().unwrap().into(),
            reads_only: tool["annotations"]["readOnlyHint"].as_bool(),
            schema: tool["inputSchema"].clone(),
            description: None,
            claimed: Default::default(),
            target: None,
        })
        .collect()
}

fn tool(name: &str) -> Tool {
    theirs().into_iter().find(|tool| tool.name == name).unwrap()
}

fn of(given: Value) -> Map<String, Value> {
    given.as_object().unwrap().clone()
}

fn press(more: Value) -> Map<String, Value> {
    let mut given = of(more);
    given.insert("owner".into(), "acme".into());
    given.insert("repo".into(), "press".into());
    given
}

#[test]
fn every_tool_that_is_asked_for_is_known_as_it_looks_there() {
    let theirs = theirs();
    assert_eq!(theirs.len(), SHAPES.len());
    for tool in &theirs {
        assert_eq!(reads_only(tool), tool.reads_only, "{}", tool.name);
        let known = arguments_of(&tool.name).unwrap();
        let there = tool.schema["properties"].as_object().unwrap();
        assert!(there.keys().eq(known.keys()), "{}", tool.name);
    }
}

#[test]
fn every_way_to_call_a_tool_means_something() {
    for tool in theirs() {
        let mut given = Map::new();
        for name in required(&tool.schema) {
            let value = match shape_of(&tool.schema["properties"][name]).as_str() {
                "number" | "integer" => json!(1),
                "string" => json!("x"),
                _ => json!([]),
            };
            given.insert(name.into(), value);
        }
        let methods = tool.schema["properties"]["method"]["enum"].as_array();
        for method in methods.cloned().unwrap_or_else(|| vec!["add".into()]) {
            if given.contains_key("method") {
                given.insert("method".into(), method.clone());
            }
            if method == "submit_pending" {
                given.insert("event".into(), "COMMENT".into());
            } else {
                given.remove("event");
            }
            let found = meaning(&tool, &given);
            let found = found.unwrap_or_else(|| panic!("{} {method}", tool.name));
            assert_eq!(Some(found.reads), tool.reads_only, "{}", tool.name);
        }
    }
}

#[test]
fn a_tool_that_looks_otherwise_or_is_given_more_is_not_known() {
    let given = press(json!({ "issue_number": 12, "body": "Take 90 g" }));
    let comment = tool("add_issue_comment");
    assert!(meaning(&comment, &given).is_some());

    let changed = |change: &dyn Fn(&mut Value)| {
        let mut tool = comment.clone();
        change(&mut tool.schema);
        tool
    };
    let other_type = changed(&|one| one["properties"]["body"]["type"] = "object".into());
    let one_more = changed(&|one| {
        one["properties"]["everywhere"] = json!({ "type": "boolean" });
        one["required"]
            .as_array_mut()
            .unwrap()
            .push("everywhere".into());
    });
    let gone = changed(&|one| {
        one["properties"].as_object_mut().unwrap().remove("owner");
    });
    for tool in [other_type, one_more, gone] {
        assert!(meaning(&tool, &given).is_none(), "{}", tool.schema);
        assert_eq!(reads_only(&tool), None);
    }

    let mut anything = tool("issue_read");
    let one = press(json!({ "issue_number": 12, "method": "get" }));
    assert!(meaning(&anything, &one).is_some());
    let method = anything.schema["properties"]["method"].as_object_mut();
    method.unwrap().remove("enum");
    assert_eq!(reads_only(&anything), None);
    assert!(meaning(&anything, &one).is_none());

    // One that may be left out says nothing while it is.
    let may = changed(&|one| one["properties"]["everywhere"] = json!({ "type": "boolean" }));
    assert!(meaning(&may, &given).is_some());
    let mut with_it = given.clone();
    with_it.insert("everywhere".into(), true.into());
    assert!(meaning(&may, &with_it).is_none());
    assert!(meaning(&comment, &with_it).is_none());
}

#[test]
fn a_new_way_to_use_a_tool_makes_the_whole_tool_unknown() {
    let mut read = tool("issue_read");
    let given = press(json!({ "issue_number": 12, "method": "get" }));
    assert!(meaning(&read, &given).unwrap().reads);
    let methods = &mut read.schema["properties"]["method"]["enum"];
    methods.as_array_mut().unwrap().push("delete".into());
    assert!(meaning(&read, &given).is_none());
    assert_eq!(reads_only(&read), None);
}

#[test]
fn what_cannot_be_taken_back_says_so() {
    let undone = |name: &str, given: Value| meaning(&tool(name), &press(given)).unwrap();
    for (name, given) in [
        ("merge_pull_request", json!({ "pullNumber": 1 })),
        (
            "delete_file",
            json!({ "path": "a", "branch": "main", "message": "x" }),
        ),
        (
            "create_or_update_file",
            json!({ "path": "a", "branch": "main", "message": "x", "content": "" }),
        ),
        (
            "push_files",
            json!({ "files": [], "branch": "main", "message": "x" }),
        ),
        ("delete_repository", json!({})),
    ] {
        assert_eq!(undone(name, given).can_be_undone, Some(false), "{name}");
    }
    let made = meaning(&tool("create_repository"), &of(json!({ "name": "ink" })));
    assert_eq!(made.unwrap().can_be_undone, Some(false));
}

#[test]
fn a_review_is_judged_by_whether_others_see_it() {
    let review = |given: Value| {
        let mut given = press(given);
        given.insert("pullNumber".into(), 13.into());
        meaning(&tool("pull_request_review_write"), &given)
    };
    let begun = review(json!({ "method": "create", "body": "@mika" })).unwrap();
    assert_eq!(begun.reaches_others, Some(false));
    let sent = review(json!({ "method": "create", "event": "APPROVE" })).unwrap();
    assert_eq!(sent.reaches_others, Some(true));
    // What was written before goes along, and is not in the arguments.
    let sent = review(json!({ "method": "submit_pending", "event": "COMMENT" })).unwrap();
    assert!(sent.notifies.is_none());
    let settled = review(json!({ "method": "resolve_thread", "threadId": "T1" })).unwrap();
    assert_eq!(settled.place, Place::Unknown);
    assert!(review(json!({ "method": "create", "event": "PRAISE" })).is_none());
}

#[test]
fn a_wrong_argument_is_named_and_not_quoted() {
    let why = |name: &str, given: Value| {
        let error = check(&tool(name), &press(given)).unwrap_err();
        assert_eq!(error.code(), "malformed_request");
        error.to_string()
    };
    for (name, given, field) in [
        ("issue_read", json!({ "method": "get" }), "issue_number"),
        (
            "issue_read",
            json!({ "method": "wages", "issue_number": 1 }),
            "method",
        ),
        (
            "issue_read",
            json!({ "method": "get", "issue_number": "wages" }),
            "issue_number",
        ),
        (
            "issue_write",
            json!({ "method": "create", "labels": ["bug", 7] }),
            "labels",
        ),
        (
            "add_issue_comment",
            json!({ "issue_number": 1, "body": "" }),
            "body",
        ),
        (
            "push_files",
            json!({ "branch": "a", "message": "b", "files": [{ "path": "wages" }] }),
            "content",
        ),
    ] {
        let why = why(name, given);
        assert!(why.contains(&format!("`{field}`")), "{why}");
        assert!(!why.contains("wages"), "{why}");
    }
    let cleared = press(json!({ "method": "update", "issue_number": 1, "type": null }));
    check(&tool("issue_write"), &cleared).unwrap();
}

#[test]
fn everything_that_is_sent_is_shown_in_full() {
    let given = press(json!({
        "body": "Dear Mika,\ntake 90 g", "issue_number": 12, "novel": { "deep": [true] },
    }));
    let shown = akasha_gate_connector::wording::shown(&given);
    for part in [
        "acme",
        "press",
        "Dear Mika,\ntake 90 g",
        "12",
        "novel",
        "deep",
        "true",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
}
