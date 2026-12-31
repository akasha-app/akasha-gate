//! The boards of GitHub, against a stand-in.

mod support;

use akasha_gate_connector::service::{Connector, Keys};
use akasha_gate_core::{Asked, Gate};
use serde_json::{Value, json};
use std::sync::Arc;
use support::github::{Fault, Hub, MIKA, RIN, TOKEN, ago, now};
use support::hub::*;
use support::*;

const ERRANDS: u64 = 77;
const OPEN_ERRANDS: u64 = 78;

/// An operation on the board of the person's errands.
fn on_errands(method: &str, more: Value) -> Value {
    let mut input = json!({ "method": method, "owner": "rin", "project_number": 4 });
    for (name, value) in more.as_object().unwrap() {
        input[name] = value.clone();
    }
    input
}

fn add_12() -> Value {
    on_errands(
        "add_project_item",
        json!({ "item_type": "issue", "item_owner": "acme", "item_repo": "press",
                "issue_number": 12 }),
    )
}

fn set(item: u64, field: &str, value: Value) -> Value {
    on_errands(
        "update_project_item",
        json!({ "item_id": item, "updated_field": { "name": field, "value": value } }),
    )
}

async fn why(gate: &Gate, tool: &str, input: Value) -> &'static str {
    refused(gate, &run_for_task(gate, "t1"), to_do(tool, input)).await
}

#[tokio::test]
async fn a_hook_learns_which_board_a_change_is_on() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let (call, put) = begun(&gate, &judge, "projects_write", add_12()).await;
    let found = known(&put);
    let board = json!({ "id": "project:PVT_77", "name": "Errands", "within": ["owner:7"] });
    for (field, value) in board.as_object().unwrap() {
        assert_eq!(found["targets"][0][field], *value);
    }
    assert_eq!(found["targets"].as_array().unwrap().len(), 1);
    assert_eq!(found["reads_only"], false);
    assert_eq!(found["undo"], true);
    // GitHub tells nobody who else sees a private board.
    assert_eq!(found["reach"], Value::Null);
    assert_eq!(found["reaches_others"], Value::Null);
    assert_eq!(found["notifies"], json!([]));
    let Asked::Out(asked) = &put.question.about else {
        unreachable!()
    };
    assert!(json!(asked).to_string().contains("Now called: Paper"));
    put.pass();
    let done = until_state(&gate, &call, "done").await;
    let item = hub.room.lock().unwrap().board(ERRANDS).items[0].id;
    assert_eq!(done["result"]["answer"]["item_id"], item);

    let id = gate.accounts().remove(0).id;
    for (name, found) in [
        ("users/rin/projects/4", Some("project:PVT_77")),
        ("orgs/acme/projects/1", Some("project:PVT_79")),
        ("users/rin/projects/9", None),
        ("users/nobody/projects/4", None),
        ("users/rin/projects/x", None),
        // What a rule names it by, whoever wrote that.
        ("project:PVT_77", Some("project:PVT_77")),
        ("project:PVT_79", Some("project:PVT_79")),
        ("project:PVT_80", None),
        ("project:PVTI_1", None),
        ("project:", None),
    ] {
        let target = gate.target(&id, name).await.unwrap();
        assert_eq!(target.as_ref().map(|one| one.id.as_str()), found, "{name}");
    }
}

#[tokio::test]
async fn a_public_board_is_open_to_everyone() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    let item = hub.draft(OPEN_ERRANDS, "Paper");
    let mut input = set(item, "Status", json!("Done"));
    input["project_number"] = 5.into();
    let (_, put) = begun(&gate, &judge, "projects_write", input).await;
    let found = known(&put);
    assert_eq!(found["targets"][0]["id"], "project:PVT_78");
    assert_eq!(found["reach"]["public"], true);
    assert_eq!(found["reaches_others"], true);
}

#[tokio::test]
async fn each_change_says_whether_it_can_be_undone() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let item = hub.draft(ERRANDS, "Ink");
    let field = json!({ "name": "Note", "value": "x" });
    for (method, more, place, undo) in [
        (
            "update_project_items",
            json!({ "items": [{ "item_id": item }], "updated_field": field }),
            "project:PVT_77",
            json!(true),
        ),
        (
            "delete_project_item",
            json!({ "item_id": item }),
            "project:PVT_77",
            json!(false),
        ),
        (
            "create_project_status_update",
            json!({ "body": "Going well", "status": "ON_TRACK" }),
            "project:PVT_77",
            Value::Null,
        ),
        (
            "create_project_view",
            json!({ "name": "Mine", "layout": "board" }),
            "project:PVT_77",
            json!(true),
        ),
        (
            "update_project_view",
            json!({ "view_id": "PVTV_1", "name": "Mine" }),
            "project:PVT_77",
            Value::Null,
        ),
        (
            "delete_project_view",
            json!({ "view_id": "PVTV_1" }),
            "project:PVT_77",
            json!(false),
        ),
        (
            "create_iteration_field",
            json!({ "field_name": "Week", "iteration_duration": 7, "start_date": "2027-01-04" }),
            "project:PVT_77",
            json!(true),
        ),
        (
            "create_project",
            json!({ "title": "Fair", "owner_type": "user" }),
            "owner:7",
            json!(true),
        ),
    ] {
        let input = on_errands(method, more);
        let (_, put) = begun(&gate, &judge, "projects_write", input).await;
        let found = known(&put);
        assert_eq!(found["targets"][0]["id"], place, "{method}");
        assert_eq!(found["undo"], undo, "{method}");
        put.pass();
    }
}

#[tokio::test]
async fn a_field_of_the_issue_itself_is_no_change_of_the_board_alone() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    let item = hub.draft(ERRANDS, "Ink");
    let input = set(item, "Severity", json!("Done"));
    let (_, put) = begun(&gate, &judge, "projects_write", input).await;
    let found = known(&put);
    assert_eq!(found["targets"], Value::Null);
    assert_eq!(found["reads_only"], false);
}

#[tokio::test]
async fn an_item_is_changed_and_taken_away() {
    let (hub, _desk, gate) = hub().await;
    let item = hub.draft(ERRANDS, "Ink");
    for (field, value) in [
        ("status", json!("In Progress")),
        ("Due", json!("2027-01-08")),
        ("Note", json!("at the corner")),
    ] {
        done(&gate, "projects_write", set(item, field, value.clone())).await;
        let field = field.replace("status", "Status");
        assert_eq!(hub.value(ERRANDS, item, &field), value);
    }
    done(&gate, "projects_write", set(item, "Due", Value::Null)).await;
    assert_eq!(hub.value(ERRANDS, item, "Due"), Value::Null);
    let input = on_errands("delete_project_item", json!({ "item_id": item }));
    done(&gate, "projects_write", input).await;
    assert!(hub.room.lock().unwrap().board(ERRANDS).items.is_empty());
}

#[tokio::test]
async fn what_cannot_be_done_on_a_board_is_refused_before_a_hook_is_asked() {
    let (hub, _desk, gate) = hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let item = hub.draft(ERRANDS, "Ink");
    let without = |mut input: Value, field: &str| {
        input.as_object_mut().unwrap().remove(field);
        input
    };
    let mut as_pull = add_12();
    as_pull["item_type"] = "pull_request".into();
    as_pull["pull_request_number"] = 12.into();
    let malformed = "malformed_request";
    for (input, code) in [
        (set(item, "Wages", json!("x")), malformed),
        (without(set(item, "Note", json!("x")), "item_id"), malformed),
        (
            without(set(item, "Note", json!("x")), "project_number"),
            malformed,
        ),
        (without(add_12(), "issue_number"), malformed),
        (without(add_12(), "item_type"), malformed),
        (as_pull, malformed),
        (
            on_errands("create_project", json!({ "title": "Fair" })),
            malformed,
        ),
        (
            on_errands(
                "update_project_items",
                json!({ "items": [], "updated_field": { "name": "Note", "value": "x" } }),
            ),
            malformed,
        ),
        (
            on_errands(
                "create_project_status_update",
                json!({ "start_date": "Wages" }),
            ),
            malformed,
        ),
        (
            on_errands(
                "create_project_status_update",
                json!({ "project_number": 9 }),
            ),
            "unknown_target",
        ),
    ] {
        let asked = to_do("projects_write", input.clone());
        let run = run_for_task(&gate, "t1");
        let answer = gate.call(&run, asked, std::time::Duration::from_secs(10));
        let error = answer.await.unwrap_err();
        assert_eq!(error.code(), code, "{input}");
        assert!(!error.to_string().contains("Wages"), "{error}");
    }
    assert_eq!(hub.room.lock().unwrap().called, []);
}

#[tokio::test]
async fn what_github_refused_on_a_board_is_known_not_to_be_done() {
    let (hub, _desk, gate) = hub().await;
    let item = hub.draft(ERRANDS, "Ink");
    hub.room.lock().unwrap().fault = Some(Fault::Refuses(422));
    let run = run_for_task(&gate, "t1");
    let input = set(item, "Status", json!("Done"));
    let call = act(&gate, &run, to_do("projects_write", input.clone())).await;
    assert_eq!(
        (&call["state"], &call["code"]),
        (&json!("failed"), &json!("invalid"))
    );

    // The server found no such field, before it sent anything.
    let judge = Judge::open("judge", &[akasha_gate_core::About::Out]);
    let (hub, _desk, gate) = hub_with(|desk| desk.with(&judge)).await;
    let item = hub.draft(ERRANDS, "Ink");
    for method in ["update_project_item", "update_project_items"] {
        let input = on_errands(
            method,
            json!({ "item_id": item, "items": [{ "item_id": item }],
                    "updated_field": { "name": "Note", "value": "x" } }),
        );
        let (call, put) = begun(&gate, &judge, "projects_write", input).await;
        let fields = hub.room.lock().unwrap().board(ERRANDS).fields.clone();
        {
            let mut room = hub.room.lock().unwrap();
            let fields = &mut room.board(ERRANDS).fields;
            fields.retain(|one| one.name != "Note");
        }
        put.pass();
        let failed = until_state(&gate, &call, "failed").await;
        assert_eq!(failed["code"], "invalid", "{method}");
        hub.room.lock().unwrap().board(ERRANDS).fields = fields;
    }
}

#[tokio::test]
async fn several_changes_are_not_done_while_one_may_or_may_not_be() {
    // The server repeats what it was given, which is no word of its own.
    let reads_as_refused = json!({ "item_owner": "POST https://github.example: 422 no",
                                   "item_repo": "press", "issue_number": 12 });
    for other in [None, Some(reads_as_refused)] {
        let (hub, _desk, gate) = hub().await;
        let [ink, glue] = ["Ink", "Glue"].map(|title| hub.draft(ERRANDS, title));
        hub.room.lock().unwrap().unclear = Some(glue);
        let other = other.unwrap_or(json!({ "item_id": ink }));
        let input = on_errands(
            "update_project_items",
            json!({ "items": [{ "item_id": glue }, other],
                    "updated_field": { "name": "Status", "value": "Done" } }),
        );
        let run = run_for_task(&gate, "t1");
        let call = begin(&gate, &run, to_do("projects_write", input)).await;
        not_found(&gate, &call).await;
    }
}

#[tokio::test]
async fn boards_are_read_where_they_are() {
    let (_hub, _desk, gate) = hub().await;
    let input = on_errands("list_project_items", json!({}));
    read(&gate, "projects_list", input).await.unwrap();
    let input = json!({ "method": "list_projects", "owner": "rin" });
    let run = run_for_task(&gate, "t1");
    let listed = act(&gate, &run, to_do("projects_list", input)).await;
    assert_eq!(listed["known"]["targets"][0]["id"], "owner:7", "{listed}");
    // It is named by an id alone, which can be one of any board.
    let input = json!({ "method": "get_project_view", "view_id": "PVTV_1", "owner": "rin",
                        "project_number": 4 });
    let shown = act(&gate, &run, to_do("projects_get", input)).await;
    assert_eq!(shown["known"]["targets"][0]["id"], "", "{shown}");
}

/// Signed in to before Gate asked for boards.
#[tokio::test]
async fn an_account_that_may_not_see_boards_goes_on_with_all_else() {
    for (token, listed) in [(TOKEN, 48), ("gho_test", 51)] {
        let hub = Hub::open().await;
        {
            let mut room = hub.room.lock().unwrap();
            room.scopes = Some("repo, read:org");
            room.tokens = vec![token.into()];
        }
        let desk = Desk::new(vec![hub.connector()]);
        let gate = desk.gate().await;
        connect(&gate, "hub", "github", token).await.unwrap();
        let account = gate.accounts().remove(0);
        assert_eq!(account.trouble, None);
        assert_eq!(gate.tools(&account.id).unwrap().len(), listed);
        listens(&gate).await;

        let list = json!({ "method": "list_projects", "owner": "rin" });
        assert_eq!(
            why(&gate, "projects_list", list).await,
            "missing_permission"
        );
        assert_eq!(
            why(&gate, "projects_write", add_12()).await,
            "missing_permission"
        );
        assert_eq!(hub.room.lock().unwrap().called, []);

        let issue = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
        hub.notify(issue, "subscribed", now());
        arrival(&gate, |_| true).await;
        let input = json!({ "owner": "acme", "repo": "press", "issue_number": 12, "body": "Yes" });
        done(&gate, "add_issue_comment", input).await;
        assert_eq!(gate.accounts()[0].trouble, None);

        // The person signs in again.
        {
            let mut room = hub.room.lock().unwrap();
            room.scopes = Some("repo, project");
            room.tokens = vec!["gho_test2".into()];
        }
        let rekey = json!({ "op": "rekey", "account": "hub", "keys": { "token": "gho_test2" } });
        person(&gate, rekey).await.unwrap();
        assert_eq!(gate.accounts()[0].id, account.id);
        done(&gate, "projects_write", add_12()).await;
    }
}

#[tokio::test]
async fn a_token_that_only_reads_boards_reads_them() {
    let (hub, _desk, gate) = hub().await;
    hub.room.lock().unwrap().scopes = Some("repo, read:project");
    eventually("what the token may do", async || {
        let refused = why(&gate, "projects_write", add_12()).await;
        (refused == "missing_permission").then_some(())
    })
    .await;
    let input = on_errands("get_project", json!({}));
    read(&gate, "projects_get", input).await.unwrap();
    assert_eq!(
        why(&gate, "projects_write", add_12()).await,
        "missing_permission"
    );
}

#[tokio::test]
async fn an_account_of_an_earlier_version_learns_that_it_may_not_see_boards() {
    let hub = Hub::open().await;
    hub.room.lock().unwrap().scopes = Some("repo");
    let keys = Keys([("token".to_owned(), TOKEN.to_owned())].into());
    let profile = json!({ "user": 7, "login": RIN });
    let opened = hub
        .connector()
        .open("hub", &profile, keys, Arc::new(Nothing));
    let service = opened.unwrap();
    let caller = akasha_gate_connector::service::Caller::Akasha;
    let plan = service.plan("projects_write", &json!({}), &caller).await;
    assert_eq!(code(plan), "missing_permission");
}
