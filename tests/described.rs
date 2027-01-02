//! Services that are said by a description and not by code.

mod support;

use akasha_gate_connector::service::{Begun, Connector, Keys, Returned};
use akasha_gate_core::{About, Answer, Asked, Confirmed, Gate, NewAccount, SignInAnswer};
use akasha_gate_web::KeyForm;
use jiff::{SignedDuration, Timestamp};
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
    let often = Duration::from_millis(50);
    all.map(|one| Arc::new(one.looking_every(often)) as _)
        .collect()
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
fn descriptions_of_common_services_come_with_gate() {
    let all = connectors();
    let kinds: Vec<_> = all
        .iter()
        .map(|one| (one.kind(), one.takes_description(), one.identity()))
        .collect();
    let shipped = [
        ("linear", "https://mcp.linear.app/mcp"),
        ("gmail", "https://gmailmcp.googleapis.com/mcp/v1self"),
        (
            "google_calendar",
            "https://calendarmcp.googleapis.com/mcp/v1self",
        ),
        ("clickup", "https://mcp.clickup.com/mcp"),
        ("slite", "https://api.slite.com/mcp"),
    ];
    let shipped = shipped.map(|(kind, address)| (kind, false, Some(address)));
    assert_eq!(kinds[..5], shipped);
    let reading = all
        .iter()
        .filter_map(|one| Some((one.kind(), one.reading()?)));
    let watched = [
        ("gmail", "search_threads"),
        ("google_calendar", "list_events"),
    ];
    assert_eq!(reading.collect::<Vec<_>>(), watched);
    assert_eq!(kinds[5..], [("mcp", true, None)]);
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
async fn the_sign_in_asks_for_what_the_server_names_unless_the_description_says_otherwise() {
    let town = town().await;
    town.sign_in(town.wall.description()).await;
    assert_eq!(town.wall.room().wanted["scope"], "read write");

    let town = crate::town().await;
    let mut description = town.wall.description();
    description["scopes"] = json!(["pins.read", "pins.write"]);
    description["authorize"] = json!({ "access_type": "offline" });
    town.sign_in(description).await;
    let wanted = town.wall.room().wanted.clone();
    assert_eq!(wanted["scope"], "pins.read pins.write");
    assert_eq!(wanted["access_type"], "offline");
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
    town.wall.room().lasts = Some(1);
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
    town.wall.room().lasts = Some(86_400);
    let town = town.stop_and_start().await;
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
async fn a_key_of_which_nobody_says_how_long_it_lasts_is_renewed_as_often_as_it_ends() {
    let town = town().await;
    town.wall.room().lasts = None;
    town.sign_in(town.wall.description()).await;
    for _ in 0..3 {
        town.wall.room().tokens.clear();
        assert_eq!(town.call("list_pins", json!({})).await["state"], "done");
        assert_eq!(town.trouble(), None);
    }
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
    let connector = connectors().pop().unwrap();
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

#[tokio::test]
async fn a_token_is_not_taken_back_where_an_account_in_use_is_renewed_with_the_same() {
    let wall = Wall::open().await;
    wall.room().renews_with_the_same = true;
    let connector = connectors().pop().unwrap();
    let connector = connector.described(&wall.description()).unwrap();
    let guide = connector.guide().unwrap();
    let sign_in = async || {
        let nothing = Keys::default();
        let begun = guide.begin(&nothing, "http://localhost:1/", "s1").await;
        let Begun::Allow { link, setup } = begun.unwrap() else {
            panic!("nobody is asked for leave");
        };
        let (_, code) = wall.allow(&link.parse().unwrap());
        let issuer = Some(wall.at.clone());
        let (keys, _) = setup.finish(&Returned { code, issuer }).await.unwrap();
        (keys, setup)
    };
    let (in_use, _) = sign_in().await;
    let (_, abandoned) = sign_in().await;
    assert!(!abandoned.undo(&[in_use]).await.unwrap());
    assert!(!wall.room().asked.contains(&"POST /revoke".into()));
    assert!(abandoned.undo(&[]).await.unwrap());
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
    let named_by = |name: &str| {
        let mut tools = town.gate.tools(&id).unwrap().into_iter();
        tools.find(|tool| tool.name == name).unwrap().target
    };
    assert_eq!(named_by("pin"), None);

    let described = with_targets(&town.wall);
    let gate = &town.gate;
    gate.describe(&id, described.clone(), yes()).await.unwrap();
    assert_eq!(gate.accounts().remove(0).description, Some(described));
    assert_eq!(named_by("pin").as_deref(), Some("wall"));
    assert_eq!(named_by("tidy"), None);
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

fn watched(wall: &Wall) -> Value {
    let mut description = wall.description();
    description["watch"] = json!({
        "tool": "list_pins", "arguments": { "newest": true }, "minutes": 5, "items": "/pins",
        "kind": "pin", "id": "/id", "title": "/title", "state": "/state", "text": "/note/text",
        "by": "/author", "link": "/url", "cut": true,
    });
    description
}

fn pin(id: u32, state: &str) -> Value {
    json!({ "id": id, "title": "The kiln", "state": state, "note": { "text": "It is dry." },
            "author": "mika", "url": format!("https://wall.example/{id}") })
}

impl Town {
    fn looks(&self) -> usize {
        self.wall.room().called.len()
    }

    /// Waits until Gate has looked again, from beginning to end.
    async fn looked(&self) {
        let before = self.looks();
        eventually("Gate looks again", async || {
            (self.looks() > before + 1).then_some(())
        })
        .await;
    }

    async fn stop_and_start(self) -> Self {
        let gate = self.desk.again(self.gate).await;
        let site = Site::open(&gate).await;
        Self { gate, site, ..self }
    }
}

async fn watched_town(pins: Vec<Value>) -> Town {
    let town = town().await;
    town.wall.room().pins = pins;
    town.sign_in(watched(&town.wall)).await;
    listens(&town.gate).await;
    town
}

#[tokio::test]
async fn what_differs_from_the_last_time_arrives_once_as_a_change() {
    let town = watched_town(vec![pin(1, "open"), pin(2, "open")]).await;
    assert_eq!(
        town.wall.room().called[0]["arguments"],
        json!({ "newest": true })
    );
    town.looked().await;
    assert!(arrivals(&town.gate).await.is_empty());

    town.wall.room().pins = vec![pin(3, "open"), pin(1, "done")];
    town.looked().await;
    let arrived = arrivals(&town.gate).await;
    assert_eq!(arrived.len(), 2, "{arrived:?}");
    let (made, changed) = (&arrived[0], &arrived[1]);
    assert_eq!(made["kind"], "change");
    assert_eq!(made["provenance"]["who"], "unknown");
    assert_eq!(made["provenance"]["name"], "mika");
    assert_eq!(made["body"]["what"], "created");
    assert_eq!(made["body"]["text"], "It is dry.");
    assert_eq!(made["body"]["cut"], true);
    let item = &made["body"]["item"];
    for (field, expected) in [
        ("id", "3"),
        ("kind", "pin"),
        ("title", "The kiln"),
        ("state", "open"),
        ("link", "https://wall.example/3"),
    ] {
        assert_eq!(item[field], expected, "{field}");
    }
    assert_eq!(changed["body"]["what"], "changed");
    assert_eq!(changed["body"]["item"]["id"], "1");
    for one in &arrived {
        ids_tell_nothing(one, &["kiln", "mika"]);
    }

    // Back as it was before is a change again, and back in the list is none.
    town.wall.room().pins = vec![pin(1, "open"), pin(2, "open"), pin(3, "open")];
    town.looked().await;
    let arrived = arrivals(&town.gate).await;
    assert_eq!(arrived.len(), 3, "{arrived:?}");
    assert_eq!(arrived[2]["body"]["item"]["id"], "1");
}

#[tokio::test]
async fn nothing_of_an_item_that_is_named_by_its_title_is_left_when_it_is_erased() {
    let named = |name: &str| {
        let link = format!("https://wall.example/{name}");
        json!({ "id": name, "title": name, "state": name, "url": link, "author": name })
    };
    let (old, new) = ("Mikas-old-illness", "Mikas-new-illness");
    let town = watched_town(vec![named(old)]).await;
    town.looked().await;
    town.wall.room().pins = vec![named(new), named(old)];
    arrival(&town.gate, |one| one["body"]["item"]["id"] == new).await;
    town.looked().await;

    let find = json!({ "op": "erase", "find": new });
    let found = person(&town.gate, find).await.unwrap();
    let ids = vec![found["items"][0]["id"].clone()];
    let erase = json!({ "op": "erase", "ids": ids });
    person(&town.gate, erase).await.unwrap();
    let left = arrivals(&town.gate).await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["body"]["erased"], true);
    assert_eq!(left[0]["body"]["what"], "created");
    assert_eq!(left[0]["body"]["item"]["kind"], "pin");
    assert!(!left[0].to_string().contains(new), "{}", left[0]);
    // It stays known, and does not come back as new.
    town.looked().await;
    assert_eq!(arrivals(&town.gate).await.len(), 1);
    town.gate.stop().await;
    let holds = |bytes: &[u8], text: &str| {
        let mut parts = bytes.windows(text.len());
        parts.any(|one| one == text.as_bytes())
    };
    for (path, bytes) in files(&town.desk.dir.path().join("local")) {
        assert!(!holds(&bytes, new) && !holds(&bytes, old), "{path:?}");
    }
}

#[tokio::test]
async fn what_changed_while_gate_was_stopped_arrives_when_it_runs_again() {
    let town = watched_town(vec![pin(1, "open")]).await;
    town.looked().await;
    let wall = town.wall.clone();
    let town = {
        town.gate.stop().await;
        wall.room().pins = vec![pin(1, "done")];
        town.stop_and_start().await
    };
    arrival(&town.gate, |one| one["body"]["item"]["id"] == "1").await;
    town.looked().await;
    assert_eq!(arrivals(&town.gate).await.len(), 1);
    town.gate.stop().await;
    for text in ["The kiln", "It is dry."] {
        // What arrived is kept with its text until it is confirmed.
        let kept = files(&town.desk.dir.path().join("local"));
        let holds = |bytes: &[u8]| bytes.windows(text.len()).any(|one| one == text.as_bytes());
        assert!(!kept.iter().any(|(_, bytes)| holds(bytes)));
    }
}

#[tokio::test]
async fn where_the_service_says_when_something_changed_only_that_counts() {
    let ago = |hours| (Timestamp::now() - SignedDuration::from_hours(hours)).to_string();
    let at = |id: u32, at: &str, state: &str| {
        let mut pin = pin(id, state);
        pin["at"] = at.into();
        pin
    };
    let (long_ago, before, now) = (ago(24 * 9), ago(2), ago(0));
    let town = town().await;
    town.wall.room().pins = vec![at(1, &before, "open")];
    let mut description = watched(&town.wall);
    description["watch"]["changed"] = "/at".into();
    town.sign_in(description).await;
    listens(&town.gate).await;
    town.looked().await;
    // One that only moved into the list is no news, and one that came late is.
    town.wall.room().pins = vec![
        at(1, &before, "seen"),
        at(2, &long_ago, "open"),
        at(3, &before, "open"),
    ];
    town.looked().await;
    town.wall.room().pins[0] = at(1, &now, "done");
    town.looked().await;
    let arrived = arrivals(&town.gate).await;
    let items: Vec<_> = arrived
        .iter()
        .map(|one| &one["body"]["item"]["id"])
        .collect();
    assert_eq!(items, ["3", "1"]);
    assert_eq!(arrived[1]["at"], now);
}

#[tokio::test]
async fn a_watch_is_begun_and_ended_by_describing_the_account_anew() {
    let town = town().await;
    town.wall.room().pins = vec![pin(1, "open")];
    town.sign_in(town.wall.description()).await;
    a_while().await;
    assert_eq!(town.looks(), 0);
    let account = town.gate.accounts().remove(0);
    assert!(!account.listening);
    assert!(!account.tells_news);
    assert_eq!(account.reading, None);

    let id = account.id;
    let description = watched(&town.wall);
    town.gate.describe(&id, description, yes()).await.unwrap();
    listens(&town.gate).await;
    let account = town.gate.accounts().remove(0);
    assert!(account.tells_news);
    assert_eq!(account.reading.as_deref(), Some("list_pins"));
    town.wall.room().pins.push(pin(2, "open"));
    arrival(&town.gate, |one| one["body"]["item"]["id"] == "2").await;
    assert_eq!(arrivals(&town.gate).await.len(), 1);

    let description = town.wall.description();
    town.gate.describe(&id, description, yes()).await.unwrap();
    eventually("nobody listens", async || {
        (!town.gate.accounts()[0].listening).then_some(())
    })
    .await;
    let account = town.gate.accounts().remove(0);
    assert!(!account.tells_news);
    assert_eq!(account.reading, None);
    let looks = town.looks();
    a_while().await;
    assert_eq!(town.looks(), looks);
}

#[tokio::test]
async fn a_tool_that_is_said_to_change_something_is_never_called_by_itself() {
    let town = town().await;
    let mut description = watched(&town.wall);
    description["watch"]["tool"] = "pin".into();
    town.sign_in(description).await;
    a_while().await;
    assert_eq!(town.looks(), 0);
    assert!(!town.gate.accounts()[0].listening);
}

#[tokio::test]
async fn a_look_that_fails_is_made_again_and_nothing_is_lost() {
    let town = watched_town(vec![]).await;
    town.looked().await;
    for next in [Next::Fails, Next::WantsToKnow, Next::LosesTheAnswer] {
        {
            let mut room = town.wall.room();
            let id = 10 + room.pins.len() as u32;
            room.next = next;
            room.pins.push(pin(id, "open"));
        }
        town.looked().await;
    }
    town.looked().await;
    assert_eq!(arrivals(&town.gate).await.len(), 3);
}

#[tokio::test]
async fn a_watch_that_comes_back_begins_anew() {
    let town = watched_town(vec![pin(1, "open")]).await;
    let id = town.gate.accounts().remove(0).id;
    let describe = async |description: Value| {
        town.gate.describe(&id, description, yes()).await.unwrap();
        a_while().await;
    };
    let turn_it = async |state: &str| {
        town.wall.room().pins = vec![pin(1, state)];
        town.looked().await;
    };
    town.looked().await;
    turn_it("done").await;
    assert_eq!(arrivals(&town.gate).await.len(), 1);

    let mut other = watched(&town.wall);
    other["watch"]["kind"] = "note".into();
    let mut failing = watched(&town.wall);
    failing["watch"]["tool"] = "gone".into();
    for (between, sees) in [(other, 1), (failing, 0), (town.wall.description(), 0)] {
        let before = arrivals(&town.gate).await.len();
        describe(between).await;
        town.wall.room().pins = vec![pin(1, "open")];
        a_while().await;
        assert_eq!(arrivals(&town.gate).await.len(), before + sees);
        describe(watched(&town.wall)).await;
        town.looked().await;
        assert_eq!(arrivals(&town.gate).await.len(), before + sees);
        turn_it("done").await;
        assert_eq!(arrivals(&town.gate).await.len(), before + sees + 1);
    }
}

#[tokio::test]
async fn a_key_that_is_refused_only_for_a_look_is_renewed_as_well() {
    let town = watched_town(vec![]).await;
    {
        let mut room = town.wall.room();
        room.shows_tools = true;
        room.tokens.clear();
        room.pins.push(pin(1, "open"));
    }
    arrival(&town.gate, |one| one["body"]["item"]["id"] == "1").await;
}

#[tokio::test]
async fn what_stays_the_same_for_long_is_still_known() {
    let town = watched_town(vec![pin(1, "open")]).await;
    town.looked().await;
    let most_of_what_is_kept = SignedDuration::from_hours(80 * 24);
    town.desk.watch.turn(most_of_what_is_kept);
    town.looked().await;
    town.gate.stop().await;
    // Gate tidies up when it starts.
    town.desk.watch.turn(most_of_what_is_kept);
    town.wall.room().pins = vec![pin(1, "done")];
    let town = town.stop_and_start().await;
    arrival(&town.gate, |one| one["body"]["item"]["id"] == "1").await;
}

#[tokio::test]
async fn a_list_is_found_where_the_service_keeps_it_for_programs() {
    let town = watched_town(vec![]).await;
    {
        let mut room = town.wall.room();
        room.talks = true;
        room.pins.push(pin(1, "open"));
    }
    arrival(&town.gate, |one| one["body"]["item"]["id"] == "1").await;
}
