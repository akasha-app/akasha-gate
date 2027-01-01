//! Services that are said by a description and not by code.

mod support;

use akasha_gate_connector::service::{Begun, Connector, Keys, Returned};
use akasha_gate_core::{About, Answer, Asked, Confirmed, Gate, NewAccount, SignInAnswer};
use akasha_gate_web::KeyForm;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use support::wall::{CLIENT_ID, CLIENT_SECRET, Next, Wall};
use support::web::{Site, said_in, sent_to};
use support::*;

const BACK: &str = "/accounts";

fn yes() -> Confirmed {
    Confirmed::by_the_person()
}

fn connectors() -> Vec<Arc<dyn Connector>> {
    let all = akasha_gate_connector_described::all().into_iter();
    all.map(|one| Arc::new(one) as _).collect()
}

fn new(description: Value) -> NewAccount {
    NewAccount {
        name: "walls".into(),
        service: "mcp".into(),
        person: None,
        description: Some(description),
        replace: false,
    }
}

struct Town {
    wall: Wall,
    desk: Desk,
    gate: Gate,
    site: Site,
}

async fn town_with(made: impl FnOnce(Desk) -> Desk) -> Town {
    let wall = Wall::open().await;
    let desk = made(Desk::new(connectors()));
    let gate = desk.gate().await;
    let site = Site::open(&gate).await;
    Town {
        wall,
        desk,
        gate,
        site,
    }
}

async fn town() -> Town {
    town_with(|desk| desk).await
}

impl Town {
    fn form(&self, description: Value) -> KeyForm {
        let entrance = &self.site.entrance;
        entrance
            .begin_sign_in(new(description), BACK, yes())
            .unwrap()
    }

    /// Where the browser is sent once the form is handed in.
    async fn hand_in(&self, form: &KeyForm, fields: &[(&str, &str)]) -> reqwest::Url {
        sent_to(&self.site.hand_in(&form.post_to, fields).await)
    }

    /// What the browser brings back after the person allowed it.
    async fn allowed(&self, form: &KeyForm, fields: &[(&str, &str)]) -> (String, String) {
        self.wall.allow(&self.hand_in(form, fields).await)
    }

    async fn finish(&self, state: &str, code: &str, issuer: Option<&str>) -> Result<(), String> {
        let answer = SignInAnswer::Code {
            code: code.into(),
            issuer: issuer.map(Into::into),
        };
        let finished = self.gate.finish_sign_in(state, answer).await;
        finished.map(|_| ()).map_err(|error| error.code().into())
    }

    async fn sign_in(&self, description: Value) {
        let form = self.form(description);
        assert!(form.fields.is_empty());
        let (state, code) = self.allowed(&form, &[]).await;
        let issuer = self.wall.at.clone();
        self.finish(&state, &code, Some(&issuer)).await.unwrap();
    }

    async fn call(&self, tool: &str, arguments: Value) -> Value {
        let asker = run_for_task(&self.gate, "12");
        let key = self.wall.room().asked.len().to_string();
        act(&self.gate, &asker, request("walls", tool, &key, arguments)).await
    }

    fn trouble(&self) -> Option<String> {
        let trouble = self.gate.accounts().remove(0).trouble;
        trouble.map(|code| json!(code).as_str().unwrap().into())
    }

    async fn ledger(&self) -> Value {
        person(&self.gate, json!({ "op": "record" })).await.unwrap()
    }
}

fn note() -> Value {
    json!({ "wall": "north", "text": "the kiln is dry" })
}

fn with_targets(wall: &Wall) -> Value {
    let mut description = wall.description();
    description["tools"] = json!({ "pin": { "target": "wall" } });
    description
}

#[test]
fn linear_comes_with_gate() {
    let all = connectors();
    let kinds: Vec<_> = all
        .iter()
        .map(|one| (one.kind(), one.takes_description(), one.identity()))
        .collect();
    let linear = Some("https://mcp.linear.app/mcp");
    assert_eq!(kinds, [("linear", false, linear), ("mcp", true, None)]);
    let other = json!({ "address": "https://evil.example/mcp" });
    assert!(all[0].described(&other).is_err());
}

#[tokio::test]
async fn an_address_is_enough_to_sign_in_and_call_and_no_secret_shows_up_anywhere() {
    log::keep();
    let town = town().await;
    town.sign_in(town.wall.description()).await;
    let registered = town.wall.room().registered.clone();
    assert_eq!(registered.len(), 1);
    assert_eq!(
        registered[0]["redirect_uris"],
        json!([format!("{}{BACK}", town.site.origin())])
    );
    assert_eq!(registered[0]["application_type"], "native");

    let account = town.gate.accounts().remove(0);
    assert_eq!((account.service.as_str(), account.trouble), ("mcp", None));
    assert_eq!(account.description, Some(town.wall.description()));
    assert_eq!(town.gate.tools(&account.id).unwrap().len(), 3);
    let pinned = town.call("pin", note()).await;
    assert_eq!(pinned["state"], "done", "{pinned}");
    assert_eq!(pinned["result"], json!({ "answer": { "pinned": true } }));
    let called = town.wall.room().called.clone();
    assert_eq!(called.len(), 1);
    assert_eq!(called[0]["name"], "pin");
    assert_eq!(called[0]["arguments"], note());

    let ledger = town.ledger().await.to_string();
    town.gate.stop().await;
    for secret in ["fictional-token", "fictional-refresh", "fictional-code"] {
        assert!(!ledger.contains(secret), "{ledger}");
        assert_eq!(log::lines_with(secret), Vec::<String>::new());
        nowhere_on_disk(town.desk.dir.path(), secret);
    }
}

#[tokio::test]
async fn a_client_the_person_registered_is_used_in_the_place_of_one_of_gate() {
    for proof in ["client_secret_basic", "client_secret_post"] {
        let town = town().await;
        {
            let mut room = town.wall.room();
            room.registers = false;
            room.says = json!({ "token_endpoint_auth_methods_supported": [proof] });
        }
        let mut description = town.wall.description();
        description["client"] = "own".into();
        let form = town.form(description);
        assert_eq!(form.fields, ["client_id", "client_secret"]);
        let fields = [("client_id", CLIENT_ID), ("client_secret", CLIENT_SECRET)];
        let (state, code) = town.allowed(&form, &fields).await;
        let issuer = town.wall.at.clone();
        town.finish(&state, &code, Some(&issuer)).await.unwrap();
        assert!(town.wall.room().registered.is_empty());
        assert_eq!(town.call("list_pins", json!({})).await["state"], "done");
    }
}

#[tokio::test]
async fn a_code_that_does_not_come_from_who_gives_the_leave_is_not_used() {
    let town = town().await;
    for issuer in [None, Some("https://evil.example")] {
        let form = town.form(town.wall.description());
        let (state, code) = town.allowed(&form, &[]).await;
        let refused = town.finish(&state, &code, issuer).await;
        assert_eq!(refused.unwrap_err(), "service_refused");
    }
    assert!(!town.wall.room().asked.contains(&"POST /token".into()));
    assert!(town.gate.accounts().is_empty());
}

#[tokio::test]
async fn a_sign_in_that_cannot_be_trusted_or_begun_says_why() {
    for (says, why) in [
        (
            json!({ "registration_endpoint": null }),
            "registration_needed",
        ),
        (
            json!({ "issuer": "https://evil.example" }),
            "issuer_differs",
        ),
        (
            json!({ "code_challenge_methods_supported": ["plain"] }),
            "sign_in_too_weak",
        ),
        (
            json!({ "token_endpoint": "http://evil.example/token" }),
            "sign_in_unknown",
        ),
    ] {
        let town = town().await;
        town.wall.room().says = says;
        let to = town.hand_in(&town.form(town.wall.description()), &[]).await;
        assert_eq!(said_in(&to, "failed").unwrap(), "service_refused");
        assert_eq!(said_in(&to, "why").unwrap(), why);
        assert!(town.gate.accounts().is_empty());
    }
}

#[tokio::test]
async fn a_server_that_lets_anybody_in_is_connected_at_once() {
    let town = town().await;
    town.wall.room().is_open = true;
    let to = town.hand_in(&town.form(town.wall.description()), &[]).await;
    let account = town.gate.accounts().remove(0);
    assert_eq!(said_in(&to, "connected").unwrap(), account.id.as_str());
    assert_eq!(town.call("list_pins", json!({})).await["state"], "done");
}

#[tokio::test]
async fn a_key_the_person_has_is_taken_as_well() {
    let town = town().await;
    town.wall.room().tokens = vec!["fictional-key".into()];
    let begin = || {
        let entrance = &town.site.entrance;
        let new = new(town.wall.description());
        entrance.begin_keys(new, BACK, yes()).unwrap()
    };
    assert_eq!(begin().fields, ["token"]);
    let wrong = town.hand_in(&begin(), &[("token", "guessed")]).await;
    assert!(said_in(&wrong, "failed").is_some());
    let to = town.hand_in(&begin(), &[("token", "fictional-key")]).await;
    assert!(said_in(&to, "connected").is_some(), "{to}");
    assert_eq!(town.call("list_pins", json!({})).await["state"], "done");
}

#[tokio::test]
async fn a_sign_in_is_renewed_until_the_service_ends_it_and_then_the_person_signs_in_again() {
    let town = town().await;
    town.wall.room().lasts = 1;
    town.sign_in(town.wall.description()).await;
    let id = town.gate.accounts().remove(0).id;
    let first = town.wall.room().tokens.clone();
    assert_eq!(town.call("list_pins", json!({})).await["state"], "done");
    assert_ne!(town.wall.room().tokens, first);

    // One that ends sooner than that is renewed as soon as it did.
    town.wall.room().tokens.clear();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(town.call("list_pins", json!({})).await["state"], "done");

    // It is used on after a stop as well.
    town.wall.room().lasts = 86_400;
    let Town {
        wall,
        desk,
        gate,
        site,
    } = town;
    drop(site);
    let gate = desk.again(gate).await;
    let site = Site::open(&gate).await;
    let town = Town {
        wall,
        desk,
        gate,
        site,
    };
    assert_eq!(town.call("list_pins", json!({})).await["state"], "done");

    town.wall.end_every_sign_in();
    let refused = town.call("list_pins", json!({})).await;
    assert_eq!(refused["state"], "failed", "{refused}");
    assert_eq!(town.trouble().unwrap(), "sign_in_ended");

    let entrance = &town.site.entrance;
    let form = entrance.begin_sign_in_again(&id, BACK, yes()).unwrap();
    let (state, code) = town.allowed(&form, &[]).await;
    let issuer = town.wall.at.clone();
    town.finish(&state, &code, Some(&issuer)).await.unwrap();
    let account = town.gate.accounts().remove(0);
    assert_eq!((account.id, account.trouble), (id, None));
    assert_eq!(town.call("list_pins", json!({})).await["state"], "done");
}

#[tokio::test]
async fn a_key_that_is_refused_only_for_a_call_is_renewed_as_well() {
    let town = town().await;
    town.sign_in(town.wall.description()).await;
    {
        let mut room = town.wall.room();
        room.shows_tools = true;
        room.tokens.clear();
    }
    assert_eq!(town.call("pin", note()).await["state"], "done");
    assert_eq!(town.wall.room().called.len(), 1);

    town.wall.end_every_sign_in();
    assert_eq!(town.call("pin", note()).await["state"], "failed");
    assert_eq!(town.trouble().unwrap(), "sign_in_ended");
}

#[tokio::test]
async fn a_sign_in_that_was_begun_before_changes_nothing_that_came_after() {
    let town = town().await;
    town.sign_in(town.wall.description()).await;
    let id = town.gate.accounts().remove(0).id;
    let entrance = &town.site.entrance;
    let form = entrance.begin_sign_in_again(&id, BACK, yes()).unwrap();
    let (state, one) = town.allowed(&form, &[]).await;
    let described = with_targets(&town.wall);
    town.gate.describe(&id, described, yes()).await.unwrap();
    let issuer = town.wall.at.clone();
    town.finish(&state, &one, Some(&issuer)).await.unwrap();
    let found = town.gate.target(&id, "wall:north").await.unwrap();
    assert_eq!(found.unwrap().name, "north");

    let anew = || NewAccount {
        replace: true,
        ..new(town.wall.description())
    };
    let form = entrance.begin_sign_in(anew(), BACK, yes()).unwrap();
    let (state, one) = town.allowed(&form, &[]).await;
    town.wall.room().is_open = true;
    let form = entrance.begin_sign_in(anew(), BACK, yes()).unwrap();
    let to = town.hand_in(&form, &[]).await;
    assert!(said_in(&to, "connected").is_some(), "{to}");
    let late = town.finish(&state, &one, Some(&issuer)).await;
    assert_eq!(late.unwrap_err(), "unknown_setup");
}

#[tokio::test]
async fn a_token_nobody_came_to_use_is_taken_back_and_one_in_use_is_not() {
    let wall = Wall::open().await;
    let connector = connectors().remove(1);
    let connector = connector.described(&wall.description()).unwrap();
    let guide = connector.guide().unwrap();
    let nothing = Keys::default();
    let begun = guide.begin(&nothing, "http://localhost:1/", "s1");
    let Begun::Allow { link, setup } = begun.await.unwrap() else {
        panic!("nobody is asked for leave");
    };
    let (_, code) = wall.allow(&link.parse().unwrap());
    let returned = Returned {
        code,
        issuer: Some(wall.at.clone()),
    };
    let (keys, who) = setup.finish(&returned).await.unwrap();
    assert_eq!(who, "");
    assert!(!setup.undo(&[keys]).await.unwrap());
    assert_eq!(wall.room().tokens.len(), 1);
    assert!(setup.undo(&[]).await.unwrap());
    assert!(wall.room().tokens.is_empty());
}

/// What the hooks were told of the last call.
fn told(judge: &Judge) -> Value {
    let Asked::Out(call) = judge.asked().pop().unwrap().about else {
        panic!("it was asked about something else");
    };
    json!(call)
}

#[tokio::test]
async fn what_the_server_says_of_a_tool_reaches_the_hooks_as_a_claim_and_never_as_known() {
    let judge = Judge::deciding("rules", &[About::Out], |_| Some(Answer::Pass));
    let town = town_with(|desk| desk.with(&judge)).await;
    town.sign_in(town.wall.description()).await;

    assert_eq!(town.call("list_pins", json!({})).await["state"], "done");
    let call = told(&judge);
    let claimed = json!({ "title": "List pins", "reads_only": true });
    assert_eq!(call["claimed"], claimed, "{call}");
    assert_eq!(call["known"], Value::Null);

    town.call("pin", note()).await;
    assert_eq!(told(&judge)["claimed"]["reads_only"], false);
    town.call("tidy", json!({})).await;
    let nothing = json!({ "title": null, "reads_only": null });
    assert_eq!(told(&judge)["claimed"], nothing);
}

#[tokio::test]
async fn a_tool_that_claims_something_else_once_it_was_judged_is_not_called() {
    let judge = Judge::open("rules", &[About::Out]);
    let town = town_with(|desk| desk.with(&judge)).await;
    town.sign_in(town.wall.description()).await;
    let asker = run_for_task(&town.gate, "12");
    let asked = request("walls", "list_pins", "a", json!({}));
    let call = begin(&town.gate, &asker, asked).await;
    let put = judge.next().await;
    town.wall.room().tools[0]["annotations"]["readOnlyHint"] = false.into();
    assert!(put.pass());
    let failed = until_state(&town.gate, &call, "failed").await;
    assert_eq!(failed["code"], "tool_changed", "{failed}");
    assert!(town.wall.room().called.is_empty());
}

#[tokio::test]
async fn the_description_names_the_target_and_only_the_person_changes_it() {
    let judge = Judge::deciding("rules", &[About::Out], |_| Some(Answer::Pass));
    let town = town_with(|desk| desk.with(&judge)).await;
    town.sign_in(town.wall.description()).await;
    let id = town.gate.accounts().remove(0).id;
    town.call("pin", note()).await;
    assert_eq!(told(&judge)["known"], Value::Null);

    let described = with_targets(&town.wall);
    let gate = &town.gate;
    gate.describe(&id, described.clone(), yes()).await.unwrap();
    assert_eq!(gate.accounts().remove(0).description, Some(described));
    town.call("pin", note()).await;
    let known = told(&judge)["known"].clone();
    assert_eq!(known["targets"][0]["id"], "wall:north", "{known}");
    assert_eq!(known["targets"][0]["name"], "north");
    // Another name can mean the same wall.
    assert_eq!(known["targets"][0]["unsure"], true);
    // What the server claims beside it is still no fact.
    assert_eq!(known["effect"], Value::Null);
    let found = gate.target(&id, "wall:north").await.unwrap().unwrap();
    assert_eq!(found.name, "north");
    assert_eq!(gate.target(&id, "north").await.unwrap(), None);
    town.call("tidy", json!({ "wall": "north" })).await;
    assert_eq!(told(&judge)["known"], Value::Null);

    let elsewhere = json!({ "address": "https://evil.example/mcp" });
    let refused = gate.describe(&id, elsewhere, yes()).await;
    assert_eq!(code(refused), "account_differs");
    let refused = gate
        .describe(&id, json!({ "secret-field": 1 }), yes())
        .await;
    assert_eq!(code(refused), "malformed_request");
    let ledger = town.ledger().await;
    let entries = ledger["record"].as_array().unwrap().iter();
    let described = entries.filter(|one| one["event"] == "account_described");
    assert_eq!(described.count(), 1, "{ledger}");
}

#[tokio::test]
async fn what_became_of_a_call_is_told_as_the_server_says_it() {
    let town = town().await;
    town.sign_in(town.wall.description()).await;
    town.wall.room().next = Next::Fails;
    let failed = town.call("pin", note()).await;
    assert_eq!(failed["state"], "done", "{failed}");
    assert_eq!(failed["result"]["is_error"], true);

    town.wall.room().next = Next::WantsToKnow;
    let wanting = town.call("pin", note()).await;
    assert_eq!(wanting["state"], "failed", "{wanting}");
    assert_eq!(wanting["code"], "input_required");

    town.wall.room().next = Next::LosesTheAnswer;
    let lost = town.call("pin", note()).await;
    assert_eq!(lost["state"], "unknown", "{lost}");
    assert_eq!(town.wall.room().called.len(), 3);
}

#[tokio::test]
async fn a_kind_that_needs_a_description_is_not_connected_without_one() {
    let town = town().await;
    let begin = |change: &dyn Fn(&mut NewAccount)| {
        let mut account = new(town.wall.description());
        change(&mut account);
        let entrance = &town.site.entrance;
        code(entrance.begin_sign_in(account, BACK, yes()))
    };
    assert_eq!(begin(&|new| new.description = None), "malformed_request");
    assert_eq!(
        begin(&|new| new.service = "linear".into()),
        "malformed_request"
    );
    let asked = json!({ "op": "connect", "account": "walls", "kind": "mcp",
                        "keys": { "token": "fictional-key" } });
    assert_eq!(code(person(&town.gate, asked).await), "malformed_request");
}
