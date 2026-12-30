//! The boards of GitHub, against a stand-in.

mod support;

use akasha_gate_connector::service::{Connector, Keys};
use akasha_gate_core::{Asked, Gate};
use serde_json::{Value, json};
use std::sync::Arc;
use support::github::{Fault, Hub, MIKA, RIN, TOKEN, ago, now};
use support::github_boards::Content;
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

async fn lacks(gate: &Gate, what: &[&str]) {
    eventually("what the account lacks", async || {
        (gate.accounts()[0].lacks == what).then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_hook_learns_which_board_a_change_is_on() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let (call, put) = begun(&gate, &judge, "projects_write", add_12()).await;
    let found = known(&put);
    let board = json!({ "id": "project:77", "name": "Errands", "within": ["owner:7"] });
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
        ("users/rin/projects/4", Some("project:77")),
        ("orgs/acme/projects/1", Some("project:79")),
        ("users/rin/projects/9", None),
        ("users/nobody/projects/4", None),
        ("users/rin/projects/x", None),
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
    assert_eq!(found["targets"][0]["id"], "project:78");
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
            "project:77",
            json!(true),
        ),
        (
            "delete_project_item",
            json!({ "item_id": item }),
            "project:77",
            json!(false),
        ),
        (
            "create_project_status_update",
            json!({ "body": "Going well", "status": "ON_TRACK" }),
            "project:77",
            Value::Null,
        ),
        (
            "create_project_view",
            json!({ "name": "Mine", "layout": "board" }),
            "project:77",
            json!(true),
        ),
        (
            "update_project_view",
            json!({ "view_id": "PVTV_1", "name": "Mine" }),
            "project:77",
            Value::Null,
        ),
        (
            "delete_project_view",
            json!({ "view_id": "PVTV_1" }),
            "project:77",
            json!(false),
        ),
        (
            "create_iteration_field",
            json!({ "field_name": "Week", "iteration_duration": 7, "start_date": "2027-01-04" }),
            "project:77",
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
async fn an_item_is_found_wherever_it_is_on_the_board() {
    let (hub, _desk, gate) = hub().await;
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    for count in 0..120 {
        hub.draft(ERRANDS, &format!("Errand {count}"));
    }
    let item = hub.put(ERRANDS, Content::Issue(issue), RIN);
    let asked = on_errands("get_project_item", json!({ "item_id": item }));
    read(&gate, "projects_get", asked).await.unwrap();
    done(&gate, "projects_write", set(item, "Status", json!("Done"))).await;
    assert_eq!(hub.value(ERRANDS, item, "Status"), "Done");
}

#[tokio::test]
async fn what_somebody_changed_on_a_board_meanwhile_is_not_written_over() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    let item = hub.draft(ERRANDS, "Ink");
    let status = |value: &str| set(item, "Status", json!(value));
    let batch = on_errands(
        "update_project_items",
        json!({ "items": [{ "node_id": format!("PVTI_{item}") }],
                "updated_field": { "name": "Status", "value": "Done" } }),
    );
    for (input, meanwhile) in [(status("Done"), "In Progress"), (batch, "Todo")] {
        let (call, put) = begun(&gate, &judge, "projects_write", input).await;
        hub.set(ERRANDS, item, "Status", json!(meanwhile));
        put.pass();
        let failed = until_state(&gate, &call, "failed").await;
        assert_eq!(failed["code"], "changed_meanwhile");
        assert_eq!(hub.value(ERRANDS, item, "Status"), meanwhile);
    }
    // One of the issue, too, which the board only shows.
    let severe = set(item, "Severity", json!("Done"));
    let (call, put) = begun(&gate, &judge, "projects_write", severe).await;
    hub.set(ERRANDS, item, "Severity", json!("Todo"));
    put.pass();
    let failed = until_state(&gate, &call, "failed").await;
    assert_eq!(failed["code"], "changed_meanwhile");

    let clear = set(item, "Tags", Value::Null);
    let (call, put) = begun(&gate, &judge, "projects_write", clear).await;
    hub.set(ERRANDS, item, "Tags", json!([{ "id": "o1" }]));
    put.pass();
    let failed = until_state(&gate, &call, "failed").await;
    assert_eq!(failed["code"], "changed_meanwhile");

    // Another field is another matter.
    let (call, put) = begun(&gate, &judge, "projects_write", status("Done")).await;
    hub.set(ERRANDS, item, "Note", json!("at the corner"));
    put.pass();
    until_state(&gate, &call, "done").await;

    let (call, put) = begun(&gate, &judge, "projects_write", status("Todo")).await;
    hub.room.lock().unwrap().board(ERRANDS).items.clear();
    put.pass();
    let failed = until_state(&gate, &call, "failed").await;
    assert_eq!(failed["code"], "target_gone");
}

#[tokio::test]
async fn what_cannot_be_done_on_a_board_is_refused_before_a_hook_is_asked() {
    let (hub, _desk, gate) = hub().await;
    hub.issue("acme/press", 12, MIKA, "Paper", ago(90));
    let item = hub.draft(ERRANDS, "Ink");
    let other = hub.draft(OPEN_ERRANDS, "Paper");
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
        (set(item, "Status", json!("Wages")), malformed),
        (set(item, "Due", json!("next week")), malformed),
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
        (set(other, "Note", json!("x")), "unknown_target"),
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
async fn a_change_stays_with_its_field_when_another_takes_the_name() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    let item = hub.draft(ERRANDS, "Ink");
    let input = set(item, "Status", json!("done"));
    let (call, put) = begun(&gate, &judge, "projects_write", input).await;
    assert_eq!(known(&put)["targets"][0]["id"], "project:77");
    for field in &mut hub.room.lock().unwrap().board(ERRANDS).fields {
        field.name = match field.name.as_str() {
            "Status" => "Stand".into(),
            "Severity" => "Status".into(),
            _ => continue,
        };
    }
    put.pass();
    until_state(&gate, &call, "done").await;
    assert_eq!(hub.value(ERRANDS, item, "Status"), Value::Null);
    assert_eq!(hub.value(ERRANDS, item, "Stand"), "Done");

    // One of the issue can only be named by its name.
    let input = set(item, "Status", json!("Done"));
    let (call, put) = begun(&gate, &judge, "projects_write", input).await;
    assert_eq!(known(&put)["targets"], Value::Null);
    for field in &mut hub.room.lock().unwrap().board(ERRANDS).fields {
        field.name = match field.name.as_str() {
            "Status" => "Severity".into(),
            "Stand" => "Status".into(),
            _ => continue,
        };
    }
    put.pass();
    let failed = until_state(&gate, &call, "failed").await;
    assert_eq!(failed["code"], "changed_meanwhile");
}

#[tokio::test]
async fn nothing_is_changed_unseen_on_a_board_too_large_to_look_through() {
    let (judge, hub, _desk, gate) = judged_hub().await;
    for count in 0..1000 {
        hub.draft(ERRANDS, &format!("Errand {count}"));
    }
    let item = hub.draft(ERRANDS, "Ink");
    let of = |board: u64, node: u64| {
        let mut input = on_errands(
            "update_project_items",
            json!({ "items": [{ "node_id": format!("PVTI_{node}") }],
                    "updated_field": { "name": "Status", "value": "Done" } }),
        );
        input["project_number"] = (board - 73).into();
        input
    };
    let input = set(item, "Status", json!("Done"));
    assert_eq!(
        why(&gate, "projects_write", input).await,
        "malformed_request"
    );
    let other = hub.draft(OPEN_ERRANDS, "Paper");
    let input = of(ERRANDS, other);
    assert_eq!(why(&gate, "projects_write", input).await, "unknown_target");

    let input = of(ERRANDS, item);
    let (call, put) = begun(&gate, &judge, "projects_write", input).await;
    hub.set(ERRANDS, item, "Status", json!("Todo"));
    put.pass();
    let failed = until_state(&gate, &call, "failed").await;
    assert_eq!(failed["code"], "changed_meanwhile");
}

#[tokio::test]
async fn several_changes_are_not_done_while_one_may_or_may_not_be() {
    let (hub, _desk, gate) = hub().await;
    let [ink, glue] = ["Ink", "Glue"].map(|title| hub.draft(ERRANDS, title));
    hub.room.lock().unwrap().unclear = Some(glue);
    let input = on_errands(
        "update_project_items",
        json!({ "items": [{ "item_id": ink }, { "item_id": glue }],
                "updated_field": { "name": "Status", "value": "Done" } }),
    );
    let call = begin(
        &gate,
        &run_for_task(&gate, "t1"),
        to_do("projects_write", input),
    )
    .await;
    not_found(&gate, &call).await;
}

#[tokio::test]
async fn a_new_board_is_named_in_the_ledger() {
    let (hub, _desk, gate) = hub().await;
    let input = json!({ "method": "create_project", "owner": "rin", "owner_type": "user",
                        "title": "Fair" });
    done(&gate, "projects_write", input).await;
    let number = hub.room.lock().unwrap().boards.last().unwrap().number;
    let link = format!("https://github.example/rin/projects/{number}");
    assert_eq!(link_in_the_ledger(&gate), link);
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
        assert_eq!(account.lacks, ["project"]);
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
        assert_eq!(gate.accounts()[0].lacks, [""; 0]);
        done(&gate, "projects_write", add_12()).await;
    }
}

#[tokio::test]
async fn a_token_that_only_reads_boards_reads_them() {
    let (hub, _desk, gate) = hub().await;
    hub.room.lock().unwrap().scopes = Some("repo, read:project");
    lacks(&gate, &["project"]).await;
    let input = on_errands("get_project", json!({}));
    read(&gate, "projects_get", input).await.unwrap();
    assert_eq!(
        why(&gate, "projects_write", add_12()).await,
        "missing_permission"
    );
}

#[tokio::test]
async fn an_account_of_an_earlier_version_learns_what_it_lacks() {
    let hub = Hub::open().await;
    hub.room.lock().unwrap().scopes = Some("repo");
    let keys = Keys([("token".to_owned(), TOKEN.to_owned())].into());
    let profile = json!({ "user": 7, "login": RIN });
    let opened = hub
        .connector()
        .open("hub", &profile, keys, Arc::new(Nothing));
    let service = opened.unwrap();
    // It has asked nobody yet, and says no more than it knows.
    assert_eq!(service.lacks(), [""; 0]);
    let caller = akasha_gate_connector::service::Caller::Akasha;
    let plan = service.plan("projects_write", &json!({}), &caller).await;
    assert_eq!(code(plan), "missing_permission");
    assert_eq!(service.lacks(), ["project"]);
}
