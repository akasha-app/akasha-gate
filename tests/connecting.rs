//! Connecting accounts from a page of the program that runs Gate, which never
//! sees a key.

mod support;

use akasha_gate_connector::error::Result;
use akasha_gate_core::{Account, Confirmed, Gate, NewAccount, SignInAnswer};
use akasha_gate_web::KeyForm;
use jiff::SignedDuration;
use reqwest::StatusCode;
use reqwest::header::{HOST, ORIGIN};
use serde_json::{Value, json};
use std::sync::Arc;
use support::board::Board;
use support::slack::{APP, BOT, CONFIGURATION, Fault, PERSON, Workspace};
use support::web::{Site, said_in, sent_to};
use support::*;

const BACK: &str = "/accounts?from=gate";
const PIN: &str = "rin-4711";

fn yes() -> Confirmed {
    Confirmed::by_the_person()
}

fn new(service: &str) -> NewAccount {
    NewAccount {
        name: "studio".into(),
        service: service.into(),
        person: Some("rin".into()),
        description: None,
        replace: false,
    }
}

async fn studio() -> (Desk, Gate, Site) {
    let desk = Desk::new(vec![Arc::new(Board::new())]);
    let gate = desk.gate().await;
    let site = Site::open(&gate).await;
    (desk, gate, site)
}

fn form(site: &Site) -> KeyForm {
    site.entrance.begin_keys(new("board"), BACK, yes()).unwrap()
}

async fn ledger(gate: &Gate) -> Vec<Value> {
    let record = person(gate, json!({ "op": "record" })).await.unwrap();
    record["record"].as_array().unwrap().clone()
}

/// The code a form came to nothing with.
async fn refused_with(site: &Site, form: &KeyForm, fields: &[(&str, &str)]) -> String {
    let answer = site.hand_in(&form.post_to, fields).await;
    let to = sent_to(&answer);
    assert_eq!(said_in(&to, "connected"), None);
    said_in(&to, "failed").unwrap()
}

#[tokio::test]
async fn a_key_typed_into_the_form_connects_the_account_and_shows_up_nowhere() {
    log::keep();
    let (desk, gate, site) = studio().await;
    let form = form(&site);
    assert_eq!(form.fields, ["pin"]);
    let lasts = form.until.duration_since(desk.watch.now()).as_secs();
    assert!((14 * 60..=15 * 60).contains(&lasts), "{lasts}");

    let answer = site.hand_in(&form.post_to, &[("pin", PIN)]).await;
    let to = sent_to(&answer);
    let account = gate.accounts().remove(0);
    assert_eq!(said_in(&to, "connected").unwrap(), account.id.as_str());
    assert_eq!(to.origin().ascii_serialization(), site.origin());
    // What the program itself put there stays.
    assert_eq!(said_in(&to, "from").unwrap(), "gate");
    assert_eq!((account.name.as_str(), account.trouble), ("studio", None));

    let headers = format!("{:?}", answer.headers());
    let answered = headers + &answer.text().await.unwrap();
    let ticket = form.post_to.rsplit('/').next().unwrap();
    assert!(!format!("{form:?}").contains(ticket));
    let ledger = json!(ledger(&gate).await).to_string();
    gate.stop().await;
    for secret in [PIN, ticket] {
        assert!(!answered.contains(secret), "{answered}");
        assert!(!ledger.contains(secret), "{ledger}");
        assert_eq!(log::lines_with(secret), Vec::<String>::new());
        nowhere_on_disk(desk.dir.path(), secret);
    }
}

#[tokio::test]
async fn a_ticket_works_once_for_a_quarter_of_an_hour_and_not_after_a_stop() {
    let (desk, gate, site) = studio().await;
    let gone = async |site: &Site, path: &str| {
        let answer = site.hand_in(path, &[("pin", PIN)]).await;
        assert_eq!(answer.status(), StatusCode::NOT_FOUND, "{path}");
    };
    gone(&site, "/gate/keys/guessed").await;

    // One that came to nothing is used as well.
    let used = form(&site);
    assert_eq!(
        refused_with(&site, &used, &[("pin", "")]).await,
        "malformed_request"
    );
    gone(&site, &used.post_to).await;

    let late = form(&site);
    desk.watch.turn(SignedDuration::from_mins(15));
    gone(&site, &late.post_to).await;

    let stopped = form(&site);
    let gate = desk.again(gate).await;
    let site = Site::open(&gate).await;
    gone(&site, &stopped.post_to).await;
    assert!(gate.accounts().is_empty());

    let form = form(&site);
    let both = [("pin", PIN)];
    let (one, two) = tokio::join!(
        site.hand_in(&form.post_to, &both),
        site.hand_in(&form.post_to, &both)
    );
    let mut answers = [one.status(), two.status()];
    answers.sort();
    assert_eq!(answers, [StatusCode::SEE_OTHER, StatusCode::NOT_FOUND]);
    assert_eq!(gate.accounts().len(), 1);
}

#[tokio::test]
async fn a_form_from_anywhere_else_is_refused_and_leaves_the_ticket_as_it_was() {
    let (_desk, gate, site) = studio().await;
    let form = form(&site);
    let own = site.origin();
    let port = site.address.port();
    let loopback = format!("127.0.0.1:{port}");
    let rebound = format!("rebound.example:{port}");
    for headers in [
        vec![],
        vec![(ORIGIN, "null")],
        vec![(ORIGIN, "https://evil.example")],
        vec![(ORIGIN, "http://localhost:9")],
        vec![(ORIGIN, own.as_str()), (HOST, rebound.as_str())],
        vec![(ORIGIN, own.as_str()), (HOST, loopback.as_str())],
        vec![(ORIGIN, own.as_str()), (HOST, "localhost:9")],
    ] {
        let answer = site
            .hand_in_from(&form.post_to, &[("pin", PIN)], &headers)
            .await;
        assert_eq!(answer.status(), StatusCode::FORBIDDEN, "{headers:?}");
    }
    let long = "x".repeat(1024 * 1024);
    let answer = site.hand_in(&form.post_to, &[("pin", &long)]).await;
    assert_eq!(answer.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(gate.accounts().is_empty());
    sent_to(&site.hand_in(&form.post_to, &[("pin", PIN)]).await);
    assert_eq!(gate.accounts().len(), 1);
}

#[tokio::test]
async fn what_went_wrong_is_told_by_a_code_and_never_by_what_was_typed() {
    let (_desk, gate, site) = studio().await;
    for (fields, code, why) in [
        (
            vec![("pin", "SECRET")],
            "service_refused",
            Some("wrong_pin"),
        ),
        (vec![], "malformed_request", None),
        (
            vec![("pin", PIN), ("SECRET", "x")],
            "malformed_request",
            None,
        ),
        (
            vec![("pin", PIN), ("pin", "SECRET-2")],
            "malformed_request",
            None,
        ),
    ] {
        let answer = site.hand_in(&form(&site).post_to, &fields).await;
        let to = sent_to(&answer);
        assert_eq!(said_in(&to, "failed").as_deref(), Some(code), "{fields:?}");
        assert_eq!(said_in(&to, "why").as_deref(), why);
        assert!(!format!("{answer:?}").contains("SECRET"));
        assert!(!answer.text().await.unwrap().contains("SECRET"));
    }
    assert!(gate.accounts().is_empty());

    let taken = form(&site);
    sent_to(&site.hand_in(&form(&site).post_to, &[("pin", PIN)]).await);
    let code = refused_with(&site, &taken, &[("pin", PIN)]).await;
    assert_eq!(code, "account_exists");
}

#[tokio::test]
async fn nothing_begins_that_could_not_end_well() {
    let (_desk, gate, site) = studio().await;
    let begin = |change: &dyn Fn(&mut NewAccount), back: &str| {
        let mut account = new("board");
        change(&mut account);
        site.entrance.begin_keys(account, back, yes())
    };
    for (change, back) in [
        (
            &(|new: &mut NewAccount| new.name = "Studio!".into()) as &dyn Fn(&mut _),
            BACK,
        ),
        (&|new: &mut NewAccount| new.service = "pigeon".into(), BACK),
        (&|_| {}, "https://evil.example/accounts"),
        (&|_| {}, "//evil.example/accounts"),
        (&|_| {}, "/accounts#part"),
        (&|_| {}, "http://rin@localhost/accounts"),
        (&|_| {}, "javascript:alert(1)"),
    ] {
        assert_eq!(code(begin(change, back)), "malformed_request", "{back}");
    }
    let sign_in = site.entrance.begin_sign_in(new("board"), BACK, yes());
    assert_eq!(code(sign_in), "malformed_request");

    sent_to(&site.hand_in(&form(&site).post_to, &[("pin", PIN)]).await);
    assert_eq!(code(begin(&|_| {}, BACK)), "account_exists");
    let old = gate.accounts().remove(0).id;
    let form = begin(&|new: &mut NewAccount| new.replace = true, BACK).unwrap();
    sent_to(&site.hand_in(&form.post_to, &[("pin", "mika-1")]).await);
    assert_ne!(gate.accounts().remove(0).id, old);
    let unknown = site.entrance.begin_rekey(&old, BACK, yes());
    assert_eq!(code(unknown), "unknown_account");
}

#[tokio::test]
async fn new_keys_are_given_to_an_account_that_stays_the_same() {
    let (_desk, gate, site) = studio().await;
    sent_to(&site.hand_in(&form(&site).post_to, &[("pin", PIN)]).await);
    let id = gate.accounts().remove(0).id;

    let anew = || site.entrance.begin_rekey(&id, BACK, yes()).unwrap();
    assert_eq!(anew().fields, ["pin"]);
    let answer = site.hand_in(&anew().post_to, &[("pin", "rin-4712")]).await;
    assert_eq!(
        said_in(&sent_to(&answer), "connected").unwrap(),
        id.as_str()
    );
    let others = refused_with(&site, &anew(), &[("pin", "mika-1")]).await;
    assert_eq!(others, "account_differs");
    let account = gate.accounts().remove(0);
    assert_eq!((account.id, account.trouble), (id, None));
}

#[tokio::test]
async fn an_account_is_removed_once() {
    let (_desk, gate, site) = studio().await;
    sent_to(&site.hand_in(&form(&site).post_to, &[("pin", PIN)]).await);
    let id = gate.accounts().remove(0).id;
    assert!(gate.disconnect(&id, yes()).await.unwrap());
    assert!(gate.status().accounts.is_empty());
    assert!(!gate.disconnect(&id, yes()).await.unwrap());
}

#[tokio::test]
async fn an_account_that_ended_stays_known_by_its_id_and_name() {
    let (desk, gate, site) = studio().await;
    sent_to(&site.hand_in(&form(&site).post_to, &[("pin", PIN)]).await);
    let first = gate.accounts().remove(0);
    assert_eq!(first.ended, None);
    let anew = NewAccount {
        replace: true,
        ..new("board")
    };
    let form = site.entrance.begin_keys(anew, BACK, yes()).unwrap();
    let before = desk.watch.now();
    sent_to(&site.hand_in(&form.post_to, &[("pin", "mika-1")]).await);
    let second = gate.accounts().remove(0).id;
    desk.watch.turn(SignedDuration::from_hours(1));
    assert!(gate.disconnect(&second, yes()).await.unwrap());

    let gate = desk.again(gate).await;
    let ended = gate.accounts();
    let known: Vec<_> = ended
        .iter()
        .map(|one| (&one.id, one.name.as_str(), one.service.as_str()))
        .collect();
    assert_eq!(
        known,
        [(&first.id, "studio", "board"), (&second, "studio", "board")]
    );
    let hours = |one: &Account| one.ended.unwrap().duration_since(before).as_hours();
    assert_eq!([hours(&ended[0]), hours(&ended[1])], [0, 1]);
    // Who the person was there is not kept.
    assert!(ended.iter().all(|one| one.signed_in.person.is_none()));
    // To the person and to an AI it is gone.
    let command = json!({ "op": "accounts" });
    assert_eq!(person(&gate, command).await.unwrap()["accounts"], json!([]));
    assert!(gate.accounts_for(&gate.akasha()).unwrap().is_empty());
    assert_eq!(code(gate.places(&second)), "unknown_account");
    assert_eq!(code(gate.tools(&second)), "unknown_account");
}

async fn office() -> (Workspace, Desk, Gate, Site) {
    let workspace = Workspace::open().await;
    let desk = Desk::new(vec![workspace.connector()]);
    let gate = desk.gate().await;
    let site = Site::open(&gate).await;
    (workspace, desk, gate, site)
}

fn at_slack() -> NewAccount {
    NewAccount {
        person: None,
        ..new("slack")
    }
}

/// Hands the set-up token in and allows the app, up to where Slack sends the
/// browser back.
async fn allowed(workspace: &Workspace, site: &Site) -> (String, String) {
    let form = site
        .entrance
        .begin_sign_in(at_slack(), BACK, yes())
        .unwrap();
    assert_eq!(form.fields, ["setup"]);
    let answer = site
        .hand_in(&form.post_to, &[("setup", CONFIGURATION)])
        .await;
    let to = sent_to(&answer);
    assert_eq!(to.host_str(), Some("slack.com"));
    let back = said_in(&to, "redirect_uri").unwrap();
    assert_eq!(back, format!("{}{BACK}", site.origin()));
    workspace.allow(to.as_str())
}

fn code_alone(code: &str) -> SignInAnswer {
    SignInAnswer::Code {
        code: code.into(),
        issuer: None,
    }
}

async fn finish(gate: &Gate, state: &str, code: &str) -> Result<String> {
    let answer = code_alone(code);
    let account = gate.finish_sign_in(state, answer).await?;
    Ok(account.unwrap().to_string())
}

#[tokio::test]
async fn slack_is_connected_by_a_token_in_the_form_and_a_click_at_slack() {
    log::keep();
    let (workspace, desk, gate, site) = office().await;
    let (state, one) = allowed(&workspace, &site).await;
    let id = finish(&gate, &state, &one).await.unwrap();
    let account = gate.accounts().remove(0);
    assert_eq!(account.id.as_str(), id);
    assert_eq!(account.signed_in.person.unwrap().id, PERSON);
    assert_eq!(code(finish(&gate, &state, &one).await), "unknown_setup");
    let ledger = json!(ledger(&gate).await).to_string();
    gate.stop().await;
    for secret in [CONFIGURATION, BOT, APP, "fictional-secret-A1"] {
        assert!(!ledger.contains(secret));
        nowhere_on_disk(desk.dir.path(), secret);
        assert_eq!(log::lines_with(secret), Vec::<String>::new());
    }
    assert!(!format!("{:?}", code_alone(&one)).contains(&one));
}

#[tokio::test]
async fn a_sign_in_that_is_refused_there_connects_nothing() {
    let (workspace, _desk, gate, site) = office().await;
    let (state, _) = allowed(&workspace, &site).await;
    let refused = gate.finish_sign_in(&state, SignInAnswer::Refused).await;
    assert_eq!(refused.unwrap(), None);
    assert!(gate.accounts().is_empty());
    assert_eq!(workspace.apps(), Vec::<String>::new());

    let begin = || {
        site.entrance
            .begin_sign_in(at_slack(), BACK, yes())
            .unwrap()
    };
    let code = refused_with(&site, &begin(), &[("setup", "xoxb-another-kind")]).await;
    assert_eq!(code, "malformed_request");
    workspace.fault("apps.manifest.create", Fault::LimitedForLong);
    let answer = site
        .hand_in(&begin().post_to, &[("setup", CONFIGURATION)])
        .await;
    let to = sent_to(&answer);
    // Whoever knows that waiting helps does not try in vain.
    assert_eq!(said_in(&to, "why").as_deref(), Some("ratelimited"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_browser_that_goes_away_leaves_no_app_nobody_knows_of() {
    let (workspace, _desk, gate, site) = office().await;
    let (reached, mut is_reached) = tokio::sync::mpsc::unbounded_channel();
    let (go_on, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    workspace.room.lock().unwrap().hook = Some(Arc::new(move |method, after| {
        if method == "apps.manifest.create" && !after {
            reached.send(()).unwrap();
            wait.lock().unwrap().recv().unwrap();
        }
    }));
    let form = site
        .entrance
        .begin_sign_in(at_slack(), BACK, yes())
        .unwrap();
    let site = Arc::new(site);
    let handing_in = tokio::spawn({
        let site = site.clone();
        async move {
            site.hand_in(&form.post_to, &[("setup", CONFIGURATION)])
                .await
        }
    });
    is_reached.recv().await.unwrap();
    handing_in.abort();
    a_while().await;
    go_on.send(()).unwrap();
    eventually("the app is made", async || {
        (workspace.apps() == ["A1"]).then_some(())
    })
    .await;
    // Gate knows of it, so it takes it back.
    gate.stop().await;
    assert_eq!(workspace.apps(), Vec::<String>::new());
}
