//! How the person lets an AI in, from its registration to its end, over real
//! HTTP.

mod support;

use akasha_gate_core::{
    About, Ai, Filter, Gate, GrantAnswer, LedgerFilter, Settings, Subject, ToolRef,
};
use jiff::SignedDuration;
use reqwest::header::{HOST, HeaderName, ORIGIN, WWW_AUTHENTICATE};
use reqwest::{StatusCode, Url};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::ai::*;
use support::board::Board;
use support::web::{NEWEST, Site, said_in, sent_to};
use support::*;

const PIN: &str = "studio__note_pin";
const LIST: &str = "studio__messages_list";
const OF_GATE: [&str; 4] = [
    "gate__accounts",
    "gate__call",
    "gate__calls",
    "gate__withdraw",
];

struct Studio {
    board: Board,
    desk: Desk,
    gate: Gate,
    site: Site,
}

async fn studio(judges: &[&Arc<Judge>]) -> Studio {
    let board = Board::new();
    let mut desk = Desk::new(vec![Arc::new(board.clone())]);
    for judge in judges {
        desk = desk.with(judge);
    }
    let gate = desk.gate().await;
    connect_board(&gate, "studio", false).await;
    Studio {
        site: Site::open(&gate).await,
        board,
        desk,
        gate,
    }
}

async fn connect_board(gate: &Gate, name: &str, again: bool) {
    if again {
        let gone = json!({ "op": "disconnect", "account": name });
        person(gate, gone).await.unwrap();
    }
    let asked = json!({ "op": "connect", "account": name, "kind": "board", "person": "rin",
                        "keys": { "pin": "rin-4711" } });
    person(gate, asked).await.unwrap();
}

impl Studio {
    fn both(&self) -> Vec<ToolRef> {
        tools_of(&self.gate, "studio", &["note.pin", "messages.list"])
    }

    fn pin(&self) -> Vec<ToolRef> {
        tools_of(&self.gate, "studio", &["note.pin"])
    }

    /// Gate stops and starts, and with it the site, at another port.
    async fn again(self) -> Self {
        let gate = self.desk.again(self.gate).await;
        Self {
            site: Site::open(&gate).await,
            gate,
            ..self
        }
    }

    fn ledger(&self) -> Vec<(String, Value)> {
        let all = LedgerFilter {
            limit: Some(1000),
            ..LedgerFilter::default()
        };
        let (entries, _) = self.gate.ledger(all).unwrap();
        entries
            .into_iter()
            .filter(|one| one.event.starts_with("ai_"))
            .map(|one| (one.event, one.detail))
            .collect()
    }

    /// Why the last AI ended, if it did.
    fn ended_for(&self) -> Value {
        assert!(still_in(&self.gate).is_empty());
        let (event, detail) = self.ledger().pop().unwrap();
        assert_eq!(event, "ai_ended");
        detail["why"].clone()
    }

    async fn status(&self, passes: &Passes) -> StatusCode {
        let line = self.site.line_of(passes);
        line.send("tools/list", json!({})).await.status()
    }
}

fn note(text: &str) -> Value {
    json!({ "to": "#proofs", "text": text })
}

#[tokio::test]
async fn an_ai_finds_its_way_from_the_first_refusal_to_a_call() {
    let studio = studio(&[]).await;
    let (site, origin) = (&studio.site, studio.site.origin());
    let nobody = site.line("", NEWEST).send("tools/list", json!({})).await;
    assert_eq!(nobody.status(), StatusCode::UNAUTHORIZED);
    let challenge = nobody.headers()[WWW_AUTHENTICATE].to_str().unwrap();
    let suffixed = "/.well-known/oauth-protected-resource/mcp";
    let expected = format!("resource_metadata=\"{origin}{suffixed}\"");
    assert!(challenge.starts_with("Bearer ") && challenge.contains(&expected));

    let resource = site.json(suffixed).await;
    assert_eq!(resource["resource"], site.resource());
    assert_eq!(resource["authorization_servers"], json!([origin]));
    let root = site.json("/.well-known/oauth-protected-resource").await;
    assert_eq!(root, resource);

    let server = site.json("/.well-known/oauth-authorization-server").await;
    assert_eq!(server["issuer"], origin);
    for (what, path) in [
        ("authorization_endpoint", "/oauth/authorize"),
        ("token_endpoint", "/oauth/token"),
        ("registration_endpoint", "/oauth/register"),
    ] {
        assert_eq!(server[what], format!("{origin}{path}"));
    }
    assert_eq!(server["code_challenge_methods_supported"], json!(["S256"]));
    let methods = &server["token_endpoint_auth_methods_supported"];
    assert_eq!(*methods, json!(["none"]));
    assert_eq!(
        server["authorization_response_iss_parameter_supported"],
        true
    );

    let client = site.register().await;
    let page = sent_to(&site.authorize(&client, &[("scope", "tools")]).await);
    // What the program itself put into the address of its page stays.
    assert_eq!(
        (page.path(), said_in(&page, "at").unwrap()),
        ("/allow", "desk".into())
    );
    let id = said_in(&page, "id").unwrap();
    let asked = site.entrance.grant_asked(&id).unwrap();
    assert_eq!(asked.calls_itself.as_deref(), Some("Helper"));
    assert_eq!(asked.redirect, BACK);
    assert_eq!(asked.wants, ["tools"]);
    // Nothing is told or done before the person answered.
    assert!(studio.gate.ais().is_empty() && studio.ledger().is_empty());

    let tools = studio.both();
    let say = GrantAnswer::Allow {
        tools: tools.clone(),
    };
    let to = site.entrance.grant(&id, yes(), say).unwrap();
    let to = Url::parse(&to.to).unwrap();
    assert!(to.as_str().starts_with(BACK));
    assert_eq!(said_in(&to, "state").unwrap(), "a state & more");
    assert_eq!(said_in(&to, "iss").unwrap(), origin);
    let code = said_in(&to, "code").unwrap();
    let passes = got(&client, site.redeem(&client, &code, &[]).await).await;

    let line = site.line_of(&passes);
    let mut names = vec![PIN, LIST];
    names.extend(OF_GATE);
    assert_eq!(line.names().await, names);
    let result = line.call(PIN, note("Dry.")).await;
    assert_eq!(result["structuredContent"]["gate"]["state"], "done");
    assert_eq!(studio.board.pinned(), ["Dry."]);

    let [ai] = &studio.gate.ais()[..] else {
        panic!()
    };
    assert_eq!(ai.calls_itself.as_deref(), Some("Helper"));
    assert_eq!((ai.redirect.as_str(), &ai.tools.len()), (BACK, &2));
    let call = studio.gate.calls(&studio.gate.person(), Filter::default());
    let caller = json!(call.unwrap()[0].call.caller);
    assert_eq!(
        caller,
        json!({ "kind": "ai", "id": ai.id, "name": "Helper" })
    );
    let let_in = json!({ "ai": ai.id, "name": "Helper", "tools": ai.tools });
    assert_eq!(studio.ledger(), [("ai_let_in".into(), let_in)]);
}

#[tokio::test]
async fn a_refusal_is_told_to_the_ai_and_the_person_is_asked_once() {
    let studio = studio(&[]).await;
    let site = &studio.site;
    let client = site.register().await;
    let id = site.ask(&client).await;
    let to = site
        .entrance
        .grant(&id, yes(), GrantAnswer::Refuse)
        .unwrap();
    let to = Url::parse(&to.to).unwrap();
    assert_eq!(said_in(&to, "error").unwrap(), "access_denied");
    assert_eq!(said_in(&to, "state").unwrap(), "a state & more");
    assert_eq!(said_in(&to, "iss").unwrap(), site.origin());
    assert_eq!(said_in(&to, "code"), None);
    assert!(studio.gate.ais().is_empty());
    assert_eq!(
        studio.ledger(),
        [("ai_refused".into(), json!({ "name": "Helper" }))]
    );
    let again = site.entrance.grant(&id, yes(), GrantAnswer::Refuse);
    assert_eq!(code(again), "grant_over");
    assert_eq!(code(site.entrance.grant_asked(&id)), "grant_over");
    assert_eq!(code(site.entrance.grant_asked("guessed")), "grant_over");
}

#[tokio::test]
async fn a_wish_goes_on_waiting_where_a_tool_is_not_there() {
    let studio = studio(&[]).await;
    let site = &studio.site;
    let id = site.ask(&site.register().await).await;
    let allow = |account: &str, tool: &str| {
        let tools = vec![ToolRef {
            account: account.into(),
            tool: tool.into(),
        }];
        code(
            site.entrance
                .grant(&id, yes(), GrantAnswer::Allow { tools }),
        )
    };
    let studio_id = studio.gate.accounts().remove(0).id;
    assert_eq!(allow("gone", "note.pin"), "unknown_account");
    assert_eq!(allow(studio_id.as_str(), "note.burn"), "unknown_action");
    site.allow(&id, studio.pin());
}

#[tokio::test]
async fn nobody_is_sent_to_an_address_that_was_not_registered() {
    let studio = studio(&[]).await;
    let site = &studio.site;
    let client = site.register().await;
    for (client, change) in [
        ("guessed", vec![]),
        ("", vec![]),
        (&*client, vec![("redirect_uri", "https://evil.example/cb")]),
        (
            &client,
            vec![("redirect_uri", "http://localhost:3118/other")],
        ),
        (
            &client,
            vec![("redirect_uri", "http://127.0.0.1:3118/callback")],
        ),
        (
            &client,
            vec![("redirect_uri", "http://localhost:1@evil.example/callback")],
        ),
    ] {
        let answer = site.authorize(client, &change).await;
        assert_eq!(answer.status(), StatusCode::BAD_REQUEST, "{change:?}");
        assert!(!answer.headers().contains_key("location"));
        assert!(!answer.text().await.unwrap().contains("evil"));
    }
    // The port is whichever the AI got on this computer.
    let elsewhere = [("redirect_uri", "http://localhost:9/callback")];
    let page = sent_to(&site.authorize(&client, &elsewhere).await);
    let asked = site.entrance.grant_asked(&said_in(&page, "id").unwrap());
    assert_eq!(asked.unwrap().redirect, "http://localhost:9/callback");
    // With a single address there is nothing to choose.
    let page = sent_to(&site.authorize(&client, &[("redirect_uri", "")]).await);
    let asked = site.entrance.grant_asked(&said_in(&page, "id").unwrap());
    assert_eq!(asked.unwrap().redirect, BACK);
}

#[tokio::test]
async fn what_is_wrong_with_a_wish_is_told_to_the_ai_only_on_this_computer() {
    let studio = studio(&[]).await;
    let site = &studio.site;
    let far = json!({ "redirect_uris": ["https://ai.example/cb"] });
    let (_, far) = site.try_register(&far).await;
    let far = far["client_id"].as_str().unwrap();
    let near = site.register().await;
    let other = site.resource().replace("/mcp", "/other");
    let long = "x".repeat(5000);
    for (change, error) in [
        (("response_type", "token"), "unsupported_response_type"),
        (("response_type", ""), "unsupported_response_type"),
        (("code_challenge", ""), "invalid_request"),
        (("code_challenge", "short"), "invalid_request"),
        (("code_challenge_method", "plain"), "invalid_request"),
        (("code_challenge_method", ""), "invalid_request"),
        (("resource", ""), "invalid_target"),
        (("resource", other.as_str()), "invalid_target"),
        (("resource", "https://evil.example/mcp"), "invalid_target"),
        (("scope", "\"all\""), "invalid_scope"),
        (("state", long.as_str()), "invalid_request"),
    ] {
        let to = sent_to(&site.authorize(&near, &[change]).await);
        assert!(to.as_str().starts_with(BACK), "{to}");
        assert_eq!(said_in(&to, "error").as_deref(), Some(error), "{change:?}");
        assert_eq!(said_in(&to, "iss").unwrap(), site.origin());
        let state = (change.0 != "state").then(|| "a state & more".to_owned());
        assert_eq!(said_in(&to, "state"), state);

        let change = [("redirect_uri", "https://ai.example/cb"), change];
        let answer = site.authorize(far, &change).await;
        assert_eq!(answer.status(), StatusCode::BAD_REQUEST, "{change:?}");
        assert!(!answer.headers().contains_key("location"));
    }
    let twice = format!(
        "/oauth/authorize?client_id={near}&client_id={far}&redirect_uri={BACK}&response_type=code"
    );
    assert_eq!(site.get(&twice).await.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_code_is_good_only_for_whoever_can_prove_that_it_is_theirs() {
    let studio = studio(&[]).await;
    let site = &studio.site;
    let client = site.register().await;
    let other = site.register().await;
    let code = site.allow(&site.ask(&client).await, studio.pin());
    let wrong = "another-verifier-of-the-right-length-0123456789";
    for (change, error) in [
        (("code_verifier", wrong), "invalid_grant"),
        (("code_verifier", ""), "invalid_request"),
        (("code", "guessed"), "invalid_grant"),
        (("client_id", other.as_str()), "invalid_grant"),
        (("client_id", "guessed"), "invalid_client"),
        (("client_id", ""), "invalid_request"),
        (
            ("redirect_uri", "http://localhost:9/callback"),
            "invalid_grant",
        ),
        (("resource", "https://evil.example/mcp"), "invalid_target"),
        (("resource", ""), "invalid_target"),
        (("grant_type", "password"), "unsupported_grant_type"),
        (("grant_type", ""), "invalid_request"),
    ] {
        let answer = site.redeem(&client, &code, &[change]).await;
        assert_eq!(denied(answer).await, error, "{change:?}");
    }
    let passes = got(&client, site.redeem(&client, &code, &[]).await).await;

    // Whoever got hold of the code alone cannot end what came of it either.
    let thief = site
        .redeem(&client, &code, &[("code_verifier", wrong)])
        .await;
    assert_eq!(denied(thief).await, "invalid_grant");
    assert_eq!(studio.status(&passes).await, StatusCode::OK);

    let twice = site.redeem(&client, &code, &[]).await;
    assert_eq!(denied(twice).await, "invalid_grant");
    assert_eq!(studio.status(&passes).await, StatusCode::UNAUTHORIZED);
    let refreshed = site.refresh(&passes, &[]).await;
    assert_eq!(denied(refreshed).await, "invalid_grant");
    assert_eq!(studio.ended_for(), "code_reused");
}

#[tokio::test]
async fn an_old_refresh_token_ends_the_ai() {
    let studio = studio(&[]).await;
    let site = &studio.site;
    let first = site.let_in(studio.pin()).await;
    let mut passes = first.clone();
    for _ in 0..3 {
        let before = passes.clone();
        passes = got(&passes.client, site.refresh(&passes, &[]).await).await;
        assert_ne!(passes.refresh, before.refresh);
        assert_eq!(studio.status(&before).await, StatusCode::UNAUTHORIZED);
        assert_eq!(studio.status(&passes).await, StatusCode::OK);
    }
    // Neither a guess nor another client's use of it is an old one.
    let other = site.register().await;
    for change in [
        ("refresh_token", "guessed"),
        ("refresh_token", "guessed.too"),
        ("client_id", &other),
    ] {
        let answer = site.refresh(&first, &[change]).await;
        assert_eq!(denied(answer).await, "invalid_grant");
    }
    let elsewhere = [("resource", "https://evil.example/mcp")];
    let answer = site.refresh(&passes, &elsewhere).await;
    assert_eq!(denied(answer).await, "invalid_target");
    assert_eq!(studio.status(&passes).await, StatusCode::OK);

    // However old it is. By now a registration alone would be forgotten.
    studio.desk.watch.turn(SignedDuration::from_mins(16));
    let answer = site.refresh(&first, &[]).await;
    assert_eq!(denied(answer).await, "invalid_grant");
    assert_eq!(studio.status(&passes).await, StatusCode::UNAUTHORIZED);
    let answer = site.refresh(&passes, &[]).await;
    assert_eq!(denied(answer).await, "invalid_grant");
    assert_eq!(studio.ended_for(), "refresh_reused");
    // The client goes on under the id it has, and the person is asked anew.
    let id = site.ask(&passes.client).await;
    site.allow(&id, studio.pin());
    assert_eq!(still_in(&studio.gate).len(), 1);
}

#[tokio::test]
async fn everything_outlives_its_time_and_no_more() {
    let studio = studio(&[]).await;
    let (site, turn) = (&studio.site, |by| studio.desk.watch.turn(by));
    let (minute, hour) = (SignedDuration::from_mins(1), SignedDuration::from_hours(1));

    let client = site.register().await;
    turn(minute * 14);
    let id = site.ask(&client).await;
    turn(minute * 14);
    assert!(site.entrance.grant_asked(&id).is_ok());
    let gone = site.authorize(&client, &[]).await;
    assert_eq!(gone.status(), StatusCode::BAD_REQUEST);
    // The wish does not need the registration any more, nor the client it.
    let code_of = site.allow(&id, studio.pin());
    turn(minute * 4);
    let passes = got(&client, site.redeem(&client, &code_of, &[]).await).await;

    let late = site.ask(&client).await;
    turn(minute * 15);
    let say = GrantAnswer::Allow {
        tools: studio.pin(),
    };
    assert_eq!(code(site.entrance.grant(&late, yes(), say)), "grant_over");

    let id = site.ask(&client).await;
    let unused = site.allow(&id, studio.pin());
    assert_eq!(still_in(&studio.gate).len(), 2);
    turn(minute * 5);
    let answer = site.redeem(&client, &unused, &[]).await;
    assert_eq!(denied(answer).await, "invalid_grant");
    assert_eq!(still_in(&studio.gate).len(), 1);

    // An hour is not quite over since the token was made.
    turn(minute * 39);
    assert_eq!(studio.status(&passes).await, StatusCode::OK);
    turn(minute);
    assert_eq!(studio.status(&passes).await, StatusCode::UNAUTHORIZED);
    let passes = got(&client, site.refresh(&passes, &[]).await).await;
    assert_eq!(studio.status(&passes).await, StatusCode::OK);

    // It may stay away for a month, each time anew.
    turn(hour * (30 * 24 - 1));
    let passes = got(&client, site.refresh(&passes, &[]).await).await;
    turn(hour * (30 * 24 - 1));
    let passes = got(&client, site.refresh(&passes, &[]).await).await;
    turn(hour * (30 * 24));
    assert!(still_in(&studio.gate).is_empty());
    assert_eq!(studio.status(&passes).await, StatusCode::UNAUTHORIZED);
    eventually("Gate notes the end", async || {
        let ends = studio.ledger().into_iter();
        let ends = ends.filter(|(event, _)| event == "ai_ended");
        let whys: Vec<_> = ends.map(|(_, detail)| detail["why"].clone()).collect();
        (whys == ["lapsed", "lapsed"]).then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_tool_that_is_not_shown_is_as_good_as_none() {
    let studio = studio(&[]).await;
    connect_board(&studio.gate, "attic", false).await;
    let line = studio.site.line_of(&studio.site.let_in(studio.pin()).await);
    let mut names = vec![PIN];
    names.extend(OF_GATE);
    assert_eq!(line.names().await, names);
    let tried = async |tool: &str| {
        let params = json!({ "name": tool, "arguments": {} });
        let mut answer = line.ask("tools/call", params).await;
        answer["error"].take()
    };
    let none = tried("studio__no_such_tool").await;
    assert!(none.is_object());
    for hidden in [LIST, "attic__note_pin", "attic__messages_list"] {
        assert_eq!(tried(hidden).await, none, "{hidden}");
    }
    let accounts = line.call("gate__accounts", json!({})).await;
    let accounts = accounts["structuredContent"]["accounts"]
        .as_array()
        .unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0]["name"], "studio");

    // The same holds past the site.
    let asker = studio.gate.asker_of(&line.token).unwrap();
    // Nothing of such a call reaches the service.
    studio.board.0.lock().unwrap().meanwhile = Some(Box::new(|| ()));
    for (account, tool, expected) in [
        ("studio", "messages.list", "unknown_action"),
        ("studio", "no.such", "unknown_action"),
        ("attic", "note.pin", "unknown_account"),
        ("nowhere", "note.pin", "unknown_account"),
    ] {
        let request = request(account, tool, "k", json!({}));
        assert_eq!(refused(&studio.gate, &asker, request).await, expected);
    }
    assert!(studio.board.0.lock().unwrap().meanwhile.is_some());
    // A run is shown everything, as ever.
    let (_, token) = studio.gate.open_run(Subject::Task("12".into())).unwrap();
    let run = studio.site.line(token.expose(), NEWEST);
    assert_eq!(run.names().await.len(), 8);
}

#[tokio::test]
async fn an_account_that_is_connected_later_or_anew_is_not_shown_until_the_person_says_so() {
    let studio = studio(&[]).await;
    let passes = studio.site.let_in(studio.both()).await;
    let line = studio.site.line_of(&passes);
    connect_board(&studio.gate, "attic", false).await;
    assert_eq!(line.names().await.len(), 6);
    connect_board(&studio.gate, "studio", true).await;
    assert_eq!(line.names().await, OF_GATE);
    let ai = studio.gate.ais().remove(0);
    assert!(ai.tools.is_empty());

    let attic = tools_of(&studio.gate, "attic", &["messages.list"]);
    let entrance = &studio.site.entrance;
    entrance.change_ai(&ai.id, yes(), attic.clone()).unwrap();
    assert_eq!(line.names().await[0], "attic__messages_list");
    assert_eq!(studio.gate.ais()[0].tools, attic);
    let entry = json!({ "ai": ai.id, "tools": attic });
    assert_eq!(studio.ledger().pop().unwrap(), ("ai_changed".into(), entry));

    let made_up = vec![ToolRef {
        account: attic[0].account.clone(),
        tool: "note.burn".into(),
    }];
    let refused = entrance.change_ai(&ai.id, yes(), made_up);
    assert_eq!(code(refused), "unknown_action");
    let nobody = entrance.change_ai(&"nobody".into(), yes(), Vec::new());
    assert_eq!(code(nobody), "unknown_ai");
    entrance.change_ai(&ai.id, yes(), Vec::new()).unwrap();
    assert_eq!(line.names().await, OF_GATE);
}

#[tokio::test]
async fn what_waits_for_a_tool_that_is_taken_away_is_withdrawn() {
    let judge = Judge::open("judge", &[About::Out]);
    let studio = studio(&[&judge]).await;
    let line = studio
        .site
        .line_of(&studio.site.let_in(studio.both()).await);
    let pinning = line.calling(PIN, note("Dry."));
    judge.next().await;
    let listing = line.calling(LIST, json!({ "to": "#proofs" }));
    let list = judge.next().await;
    let ai = studio.gate.ais().remove(0);
    let left = tools_of(&studio.gate, "studio", &["messages.list"]);
    studio.site.entrance.change_ai(&ai.id, yes(), left).unwrap();
    let pinned = pinning.await.unwrap();
    assert_eq!(pinned["structuredContent"]["gate"]["code"], "withdrawn");
    assert!(list.pass());
    let listed = listing.await.unwrap();
    assert_eq!(listed["structuredContent"]["gate"]["state"], "done");
    assert!(studio.board.pinned().is_empty());
}

#[tokio::test]
async fn an_ai_that_is_ended_is_out_at_once_with_all_that_was_not_done() {
    let judge = Judge::open("judge", &[About::Out]);
    let studio = studio(&[&judge]).await;
    let passes = studio.site.let_in(studio.both()).await;
    let other = studio.site.let_in(studio.both()).await;
    let calling = studio.site.line_of(&passes).calling(PIN, note("Dry."));
    let put = judge.next().await;
    let others = studio.site.line_of(&other).calling(PIN, note("Wet."));
    let of_other = judge.next().await;
    let ai = studio.gate.ais().remove(0).id;
    let entrance = &studio.site.entrance;
    // By now its registration would be forgotten, had nobody let it in.
    studio.desk.watch.turn(SignedDuration::from_mins(16));
    assert!(entrance.end_ai(&ai).unwrap());
    assert!(!entrance.end_ai(&ai).unwrap());
    assert!(!entrance.end_ai(&"nobody".into()).unwrap());

    let told = calling.await.unwrap();
    assert_eq!(told["structuredContent"]["gate"]["code"], "withdrawn");
    eventually("the hook hears of it", async || {
        (!judge.ended().is_empty()).then_some(())
    })
    .await;
    put.pass();
    assert_eq!(studio.status(&passes).await, StatusCode::UNAUTHORIZED);
    let answer = studio.site.refresh(&passes, &[]).await;
    assert_eq!(denied(answer).await, "invalid_grant");
    // It may ask again, under the name it has.
    studio.site.ask(&passes.client).await;

    assert!(of_other.pass());
    let told = others.await.unwrap();
    assert_eq!(told["structuredContent"]["gate"]["state"], "done");
    assert_eq!(studio.status(&other).await, StatusCode::OK);
    assert_eq!(studio.board.pinned(), ["Wet."]);
    let ended = json!({ "ai": ai, "why": null });
    assert_eq!(studio.ledger().pop().unwrap(), ("ai_ended".into(), ended));
}

#[tokio::test]
async fn an_ai_that_ended_is_still_known_by_its_name() {
    let studio = studio(&[]).await;
    let ended = studio.site.let_in(studio.both()).await;
    let lapsed = studio.site.let_in(studio.pin()).await;
    let ids: Vec<_> = studio.gate.ais().into_iter().map(|ai| ai.id).collect();
    assert!(studio.gate.ais().iter().all(|ai| ai.ended.is_none()));
    assert!(studio.site.entrance.end_ai(&ids[0]).unwrap());
    studio.desk.watch.turn(SignedDuration::from_hours(31 * 24));

    let known = |gate: &Gate| {
        let ais = gate.ais();
        let named = |ai: &Ai| ai.calls_itself.as_deref() == Some("Helper");
        assert!(ais.iter().all(|ai| named(ai) && ai.tools.is_empty()));
        assert!(ais.iter().all(|ai| ai.ended.unwrap() >= ai.let_in));
        ais.into_iter().map(|ai| ai.id).collect::<Vec<_>>()
    };
    assert_eq!(known(&studio.gate), ids);
    let studio = studio.again().await;
    assert_eq!(known(&studio.gate), ids);
    // However much later Gate noted it.
    let lapse = &studio.gate.ais()[1];
    assert_eq!(lapse.ended, Some(lapse.until));

    // It is known, and that is all.
    for (id, passes) in ids.iter().zip([&ended, &lapsed]) {
        let entrance = &studio.site.entrance;
        assert_eq!(studio.status(passes).await, StatusCode::UNAUTHORIZED);
        let answer = studio.site.refresh(passes, &[]).await;
        assert_eq!(answer.status(), StatusCode::BAD_REQUEST);
        assert!(!entrance.end_ai(id).unwrap());
        assert_eq!(
            code(entrance.change_ai(id, yes(), studio.pin())),
            "unknown_ai"
        );
    }
    let ends = studio.ledger().into_iter();
    assert_eq!(ends.filter(|(event, _)| event == "ai_ended").count(), 2);
}

#[tokio::test]
async fn an_ai_that_is_ended_while_its_call_is_worked_out_makes_none() {
    let studio = studio(&[]).await;
    let line = studio
        .site
        .line_of(&studio.site.let_in(studio.both()).await);
    let (gate, ai) = (studio.gate.clone(), studio.gate.ais().remove(0).id);
    studio.board.0.lock().unwrap().meanwhile = Some(Box::new(move || {
        gate.end_ai(&ai).unwrap();
    }));
    let told = line.call(PIN, note("Dry.")).await;
    assert_eq!(told["structuredContent"]["error"]["code"], "unknown_ai");
    assert!(studio.board.pinned().is_empty());
}

#[tokio::test]
async fn a_tool_that_is_taken_away_while_a_call_is_worked_out_is_not_called() {
    let studio = studio(&[]).await;
    let line = studio
        .site
        .line_of(&studio.site.let_in(studio.both()).await);
    let (gate, ai) = (studio.gate.clone(), studio.gate.ais().remove(0).id);
    let left = tools_of(&gate, "studio", &["messages.list"]);
    studio.board.0.lock().unwrap().meanwhile = Some(Box::new(move || {
        gate.change_ai(&ai, yes(), left).unwrap();
    }));
    let told = line.call(PIN, note("Dry.")).await;
    assert_eq!(told["structuredContent"]["error"]["code"], "unknown_action");
    assert!(studio.board.pinned().is_empty());
}

#[tokio::test]
async fn an_ai_sees_only_its_own_calls() {
    let studio = studio(&[]).await;
    let one = studio
        .site
        .line_of(&studio.site.let_in(studio.both()).await);
    let two = studio
        .site
        .line_of(&studio.site.let_in(studio.both()).await);
    let done = one.call(PIN, note("Dry.")).await;
    let call = &done["structuredContent"]["gate"]["call"];
    let calls = async |line: &web::Line| {
        let calls = line.call("gate__calls", json!({})).await;
        calls["structuredContent"]["calls"]
            .as_array()
            .unwrap()
            .len()
    };
    assert_eq!((calls(&one).await, calls(&two).await), (1, 0));
    let seen = two.call("gate__call", json!({ "call": call })).await;
    assert_eq!(
        seen["structuredContent"]["error"]["code"],
        "unknown_request"
    );
}

#[tokio::test]
async fn an_ai_stays_let_in_over_a_restart_and_a_wish_does_not() {
    let studio = studio(&[]).await;
    let site = &studio.site;
    let passes = site.let_in(studio.pin()).await;
    let client = site.register().await;
    let code_of = site.allow(&site.ask(&client).await, studio.both());
    let waiting = site.ask(&client).await;
    let forgotten = site.register().await;
    let before = studio.gate.ais();

    let studio = studio.again().await;
    let site = &studio.site;
    assert_eq!(studio.gate.ais(), before);
    assert_eq!(studio.status(&passes).await, StatusCode::OK);
    got(&client, site.redeem(&client, &code_of, &[]).await).await;
    got(&passes.client, site.refresh(&passes, &[]).await).await;
    assert_eq!(code(site.entrance.grant_asked(&waiting)), "grant_over");
    // The client that was let in can ask again, and the other one cannot.
    site.ask(&client).await;
    let answer = site.authorize(&forgotten, &[]).await;
    assert_eq!(answer.status(), StatusCode::BAD_REQUEST);

    let studio = studio.again().await;
    let answer = studio.site.refresh(&passes, &[]).await;
    assert_eq!(denied(answer).await, "invalid_grant");
    assert_eq!(still_in(&studio.gate).len(), 1);
    assert_eq!(studio.status(&passes).await, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_ai_whose_time_ran_out_while_gate_was_away_has_nothing_done_afterwards() {
    let judge = Judge::open("judge", &[About::Out]);
    let mut studio = studio(&[&judge]).await;
    let passes = studio.site.let_in(studio.both()).await;
    let calling = studio.site.line_of(&passes).calling(PIN, note("Dry."));
    judge.next().await;
    studio.gate.stop().await;
    calling.abort();

    studio.desk.watch.turn(SignedDuration::from_hours(31 * 24));
    // Nothing is left to hold the call back.
    studio.desk.hooks.clear();
    let studio = studio.again().await;
    let ended = eventually("the call ends", async || {
        let calls = studio.gate.calls(&studio.gate.person(), Filter::default());
        let call = json!(calls.unwrap().remove(0));
        (call["state"] != "waiting").then_some(call)
    })
    .await;
    assert_eq!(ended["code"], "withdrawn", "{ended}");
    assert!(studio.board.pinned().is_empty());
    assert_eq!(studio.ended_for(), "lapsed");
}

/// Disconnects the account at each moment Gate looks at the clock while it
/// answers a wish, one after the other.
#[tokio::test(flavor = "multi_thread")]
async fn an_account_that_goes_while_the_person_answers_is_not_shown() {
    for moment in 1..=4 {
        let desk = Desk::new(vec![Arc::new(Board::new())]);
        let due: Arc<Mutex<Option<(usize, Gate)>>> = Arc::default();
        let settings = desk.settings();
        let (clock, looks) = (settings.clock.clone(), due.clone());
        let here = tokio::runtime::Handle::current();
        let gate = Gate::start(Settings {
            // Only the answer is to look at the clock.
            pace: Duration::from_secs(3600),
            clock: Arc::new(move || {
                let now = {
                    let mut looks = looks.lock().unwrap();
                    match looks.take() {
                        Some((1, gate)) => Some(gate),
                        Some((more, gate)) => {
                            *looks = Some((more - 1, gate));
                            None
                        }
                        None => None,
                    }
                };
                if let Some(gate) = now {
                    let here = here.clone();
                    let going = std::thread::spawn(move || {
                        let gone = json!({ "op": "disconnect", "account": "studio" });
                        here.block_on(person(&gate, gone)).unwrap();
                    });
                    going.join().unwrap();
                }
                clock()
            }),
            ..settings
        })
        .await
        .unwrap();
        connect_board(&gate, "studio", false).await;
        let site = Site::open(&gate).await;
        let tools = tools_of(&gate, "studio", &["note.pin"]);
        let id = site.ask(&site.register().await).await;
        *due.lock().unwrap() = Some((moment, gate.clone()));
        let answered = site
            .entrance
            .grant(&id, yes(), GrantAnswer::Allow { tools });
        due.lock().unwrap().take();
        match answered {
            Ok(_) if gate.accounts().is_empty() => {
                assert!(
                    still_in(&gate).remove(0).tools.is_empty(),
                    "at look {moment}"
                );
            }
            Ok(_) => assert_eq!(still_in(&gate).len(), 1),
            Err(_) => {
                assert!(gate.ais().is_empty());
                site.allow(&id, Vec::new());
            }
        }
        gate.stop().await;
    }
}

#[tokio::test]
async fn a_flood_of_registrations_and_wishes_fills_nothing_and_keeps_nobody_out() {
    let studio = studio(&[]).await;
    let site = &studio.site;
    let passes = site.let_in(studio.pin()).await;
    let sizes = || {
        let files = files(studio.desk.dir.path());
        files.iter().map(|(_, bytes)| bytes.len()).sum::<usize>()
    };
    let before = sizes();
    let first = site.register().await;
    let early = site.ask(&first).await;
    for _ in 0..300 {
        site.register().await;
    }
    let gone = site.authorize(&first, &[]).await;
    assert_eq!(gone.status(), StatusCode::BAD_REQUEST);
    let last = site.register().await;
    let mut wishes = Vec::new();
    for _ in 0..70 {
        wishes.push(site.ask(&last).await);
    }
    assert_eq!(code(site.entrance.grant_asked(&early)), "grant_over");
    let held = wishes.iter();
    let held = held.filter(|id| site.entrance.grant_asked(id).is_ok());
    assert_eq!(held.count(), 64);
    assert_eq!(sizes(), before);
    // Whoever is in stays in, and the latest to ask is answered.
    assert_eq!(studio.status(&passes).await, StatusCode::OK);
    site.allow(wishes.last().unwrap(), studio.pin());
}

#[tokio::test]
async fn only_what_fits_is_registered() {
    let studio = studio(&[]).await;
    let site = &studio.site;
    let many: Vec<_> = (0..11).map(|n| format!("http://localhost/{n}")).collect();
    for (said, error) in [
        (json!({}), "invalid_redirect_uri"),
        (json!({ "redirect_uris": [] }), "invalid_redirect_uri"),
        (
            json!({ "redirect_uris": [BACK, 7] }),
            "invalid_redirect_uri",
        ),
        (json!({ "redirect_uris": many }), "invalid_redirect_uri"),
        (
            json!({ "redirect_uris": ["http://ai.example/"] }),
            "invalid_redirect_uri",
        ),
        (
            json!({ "redirect_uris": [BACK], "client_name": "a\nb" }),
            "invalid_client_metadata",
        ),
        (
            json!({ "redirect_uris": [BACK], "grant_types": ["client_credentials"] }),
            "invalid_client_metadata",
        ),
        (json!([]), "invalid_redirect_uri"),
    ] {
        let (status, answer) = site.try_register(&said).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
        assert_eq!(answer["error"], error, "{said}");
    }
    let long = json!({ "redirect_uris": [BACK], "client_name": "x".repeat(20_000) });
    let (status, _) = site.try_register(&long).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    // No client has a secret, whatever it asks for.
    let secret =
        json!({ "redirect_uris": [BACK], "token_endpoint_auth_method": "client_secret_basic" });
    let (status, answer) = site.try_register(&secret).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(answer["token_endpoint_auth_method"], "none");
    assert!(answer["client_secret"].is_null());
}

#[tokio::test]
async fn no_path_answers_another_page_or_under_another_name() {
    let studio = studio(&[]).await;
    let site = &studio.site;
    let own = site.origin();
    let client = site.register().await;
    let wish = site.authorize(&client, &[]).await.url().clone();
    let asked = format!("{}?{}", wish.path(), wish.query().unwrap());
    let send = async |path: &str, name: HeaderName, value: &str| {
        let post = path == "/oauth/register" || path == "/oauth/token";
        let address = format!("{own}{path}");
        let request = match post {
            true => site.http.post(address),
            false => site.http.get(address),
        };
        let answer = request.header(name, value).send().await.unwrap();
        assert!(!answer.headers().contains_key("access-control-allow-origin"));
        answer.status()
    };
    for path in [
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
        "/.well-known/oauth-authorization-server",
        "/oauth/register",
        "/oauth/token",
        &asked,
    ] {
        let rebound = send(path, HOST, "rebound.example").await;
        assert_eq!(rebound, StatusCode::FORBIDDEN, "{path}");
        let known = send(path, HOST, "127.0.0.1:9").await;
        assert_ne!(known, StatusCode::FORBIDDEN, "{path}");
        let foreign = send(path, ORIGIN, "https://evil.example").await;
        // The browser comes to this one from wherever the AI opened it.
        let expected = path == asked;
        assert_eq!(foreign != StatusCode::FORBIDDEN, expected, "{path}");
    }
}

#[tokio::test]
async fn nothing_that_lets_an_ai_in_shows_up_anywhere() {
    log::keep();
    let studio = studio(&[]).await;
    let site = &studio.site;
    let client = site.register().await;
    let id = site.ask(&client).await;
    let say = GrantAnswer::Allow {
        tools: studio.pin(),
    };
    let to = site.entrance.grant(&id, yes(), say).unwrap();
    let mut shown = format!("{to:?}{:?}", site.entrance.grant_asked(&id));
    let code = said_in(&Url::parse(&to.to).unwrap(), "code").unwrap();
    let first = got(&client, site.redeem(&client, &code, &[]).await).await;
    let second = got(&client, site.refresh(&first, &[]).await).await;
    site.line_of(&second).call(PIN, note("Dry.")).await;
    for (passes, change) in [
        (&second, ("resource", "https://evil.example")),
        (&first, ("grant_type", "refresh_token")),
    ] {
        shown += &site.refresh(passes, &[change]).await.text().await.unwrap();
    }
    let ended = site.line_of(&second).send("tools/list", json!({})).await;
    shown += &format!("{:?}", ended.headers());
    shown += &ended.text().await.unwrap();
    shown += &json!(studio.gate.ais()).to_string();
    shown += &format!("{:?}{:?}", studio.gate.ais(), studio.gate.status());
    let everything = LedgerFilter {
        limit: Some(1000),
        ..LedgerFilter::default()
    };
    shown += &format!("{:?}", studio.gate.ledger(everything).unwrap());
    studio.gate.stop().await;
    let secrets = [
        &code,
        &first.access,
        &first.refresh,
        &second.access,
        &second.refresh,
        &VERIFIER.to_owned(),
    ];
    for secret in secrets {
        assert!(!shown.contains(secret.as_str()), "{shown}");
        assert_eq!(log::lines_with(secret), Vec::<String>::new());
        nowhere_on_disk(studio.desk.dir.path(), secret);
    }
}
