//! What another program can do with Gate, by nothing but what it is given.

use akasha_gate::{
    By, Confirmed, Filter, Gate, GateError, GrantAnswer, KeySource, MasterKey, NewAccount, Request,
    Settings, Subject, Web, connectors, erase,
};
use axum::Router;
use axum::routing::get;
use reqwest::StatusCode;
use std::path::Path;
use std::time::Duration;

fn settings(dir: &Path, key: &str) -> Settings {
    Settings {
        dir: dir.into(),
        key: KeySource::Given(MasterKey::parse(key).unwrap()),
        connectors: connectors(),
        hooks: Vec::new(),
        receivers: vec!["program".into()],
        web: Web {
            origin: "http://localhost:4173".into(),
            grant_page: "/allow".into(),
        },
    }
}

#[test]
fn a_program_learns_how_each_service_is_connected() {
    let all = connectors();
    let ways = |service: &str| {
        let of = |one: &&akasha_gate::Connector| one.service() == service;
        let ways = all.iter().find(of).unwrap().ways();
        ways.into_iter()
            .map(|way| (way.by, way.fields.join(" "), way.needs_person))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ways("slack"),
        [
            (By::SignIn, "setup".into(), false),
            (By::Keys, "bot app".into(), true)
        ]
    );
    assert_eq!(
        ways("github"),
        [
            (By::SignIn, "client_id client_secret".into(), false),
            (By::Keys, "token".into(), false)
        ]
    );
    assert_eq!(
        ways("linear"),
        [
            (By::SignIn, String::new(), false),
            (By::Keys, "token".into(), false)
        ]
    );
    // A key of theirs ends within about an hour.
    for google in ["gmail", "google_calendar"] {
        let sign_in = (By::SignIn, "client_id client_secret".into(), false);
        assert_eq!(ways(google), [sign_in]);
    }
}

#[test]
fn a_program_learns_where_signing_in_again_keeps_the_account() {
    let all = connectors().into_iter();
    let again = all.map(|one| (one.service().to_owned(), one.is_for_the_same()));
    let others: Vec<_> = again
        .filter(|(_, is_for_the_same)| !is_for_the_same)
        .collect();
    assert_eq!(others, [("slack".to_owned(), false)]);
}

#[test]
fn the_app_a_program_hands_out_is_the_one_the_command_prints() {
    let app = |service: &str| {
        let all = connectors();
        let one = all.iter().find(|one| one.service() == service).unwrap();
        one.app_definition()
    };
    let printed = std::process::Command::new(env!("CARGO_BIN_EXE_akasha-gate"))
        .arg("manifest")
        .output()
        .unwrap();
    let printed = String::from_utf8(printed.stdout).unwrap();
    let given = app("slack").unwrap();
    assert_eq!(given.trim_end(), printed.trim_end());
    let given: serde_json::Value = serde_json::from_str(given).unwrap();
    assert!(given["oauth_config"]["scopes"]["bot"].is_array());
    assert_eq!(app("github"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_belongs_to_one_gate_and_one_key() {
    let dir = tempfile::tempdir().unwrap();
    let key = MasterKey::generate();
    let gate = Gate::start(settings(dir.path(), &key)).await.unwrap();
    assert!(gate.status().running);
    let second = Gate::start(settings(dir.path(), &key)).await;
    assert!(matches!(second, Err(GateError::AlreadyRunning)));
    gate.stop().await;

    let other = Gate::start(settings(dir.path(), &MasterKey::generate())).await;
    assert_eq!(other.err().unwrap().code(), "master_key");
    Gate::start(settings(dir.path(), &key))
        .await
        .unwrap()
        .stop()
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_program_that_runs_it_reaches_a_gate_within_another_program() {
    let root = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
    let key = MasterKey::generate();
    let gate = Gate::start(settings(&root.path().join("gate"), &key))
        .await
        .unwrap();
    let status = tokio::process::Command::new(env!("CARGO_BIN_EXE_akasha-gate"))
        .arg("status")
        .env("AKASHA_DIR", root.path())
        .output()
        .await
        .unwrap();
    let answer: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(answer["error"]["code"], "not_running");
    assert!(!root.path().join("gate/local/entrances").exists());
    gate.stop().await;
}

#[test]
fn a_program_can_leave_out_a_service() {
    let services: Vec<_> = connectors()
        .iter()
        .map(|one| one.service().to_owned())
        .collect();
    assert!(services.contains(&"slack".into()) && services.contains(&"github".into()));
}

#[test]
fn a_gate_can_be_used_from_another_runtime_than_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let key = MasterKey::generate();
    let home = tokio::runtime::Runtime::new().unwrap();
    let gate = home
        .block_on(Gate::start(settings(dir.path(), &key)))
        .unwrap();
    let elsewhere = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    elsewhere.block_on(async {
        let who = "program".into();
        assert!(
            gate.events(&who, 10, Duration::from_millis(20))
                .await
                .unwrap()
                .is_empty()
        );
        let nowhere = Request {
            account: "studio".into(),
            tool: "message.post".into(),
            ..Request::default()
        };
        let refused = gate.call(&gate.akasha(), nowhere, Duration::ZERO).await;
        assert!(matches!(refused, Err(GateError::UnknownAccount)));
        assert!(
            gate.calls(&gate.akasha(), Filter::default())
                .unwrap()
                .is_empty()
        );
        gate.stop().await;
    });
}

#[test]
fn erasing_where_gate_never_was_finds_nothing_and_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    assert!(erase::find(dir.path(), "a word").unwrap().is_empty());
    let removed = erase::remove(dir.path(), &["call:1".into()]).unwrap();
    assert_eq!(removed.unknown, ["call:1"]);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_has_the_paths_of_gate_within_its_own_site() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let origin = format!("http://localhost:{port}");
    let dir = tempfile::tempdir().unwrap();
    let mut settings = settings(dir.path(), &MasterKey::generate());
    settings.web.origin = origin.clone();
    let gate = Gate::start(settings).await.unwrap();
    let site = Router::new()
        .route("/", get(async || "the program's own page"))
        .merge(gate.router());
    tokio::spawn(async move { axum::serve(listener, site).await });
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    let own = http.get(&origin).send().await.unwrap();
    assert_eq!(own.text().await.unwrap(), "the program's own page");

    let (_, token) = gate.open_run(Subject::Task("12".into())).unwrap();
    let line = |token: &str| {
        http.post(format!("{origin}/mcp"))
            .bearer_auth(token)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-11-25")
            .body(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
            .send()
    };
    let tools = line(token.expose()).await.unwrap().text().await.unwrap();
    assert!(tools.contains("gate__withdraw"), "{tools}");
    let nobody = line("guessed").await.unwrap();
    assert_eq!(nobody.status(), StatusCode::UNAUTHORIZED);

    let new = NewAccount {
        name: "studio".into(),
        service: "slack".into(),
        person: None,
        description: None,
        replace: false,
    };
    let form = gate
        .begin_sign_in(new, "/accounts", Confirmed::by_the_person())
        .unwrap();
    assert_eq!(form.fields, ["setup"]);
    let posted = http
        .post(format!("{origin}{}", form.post_to))
        .header("origin", &origin)
        .form(&[("setup", "not a token for this")])
        .send()
        .await
        .unwrap();
    let to = posted.headers()["location"].to_str().unwrap();
    assert_eq!(to, format!("{origin}/accounts?failed=malformed_request"));
    gate.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_lets_an_ai_in_from_a_page_of_its_own() {
    // The example of RFC 7636, appendix B.
    const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    const BACK: &str = "https://ai.example/back";
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let origin = origin.replace("127.0.0.1", "localhost");
    let dir = tempfile::tempdir().unwrap();
    let mut settings = settings(dir.path(), &MasterKey::generate());
    settings.web.origin = origin.clone();
    let gate = Gate::start(settings).await.unwrap();
    let site = gate.router();
    tokio::spawn(async move { axum::serve(listener, site).await });
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let json = |text: String| serde_json::from_str::<serde_json::Value>(&text).unwrap();

    let registering = http
        .post(format!("{origin}/oauth/register"))
        .header("content-type", "application/json")
        .body(format!(
            r#"{{"client_name":"Helper","redirect_uris":["{BACK}"]}}"#
        ));
    let registered = registering.send().await.unwrap().text().await.unwrap();
    let client = json(registered)["client_id"].as_str().unwrap().to_owned();
    let mut address = reqwest::Url::parse(&format!("{origin}/oauth/authorize")).unwrap();
    let resource = format!("{origin}/mcp");
    address.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("client_id", &client),
        ("redirect_uri", BACK),
        ("code_challenge", CHALLENGE),
        ("code_challenge_method", "S256"),
        ("resource", &resource),
    ]);
    let sent = http.get(address).send().await.unwrap();
    let page = sent.headers()["location"].to_str().unwrap();
    let id = page.strip_prefix(&format!("{origin}/allow?id=")).unwrap();

    let asked = gate.grant_asked(id).unwrap();
    assert_eq!(asked.calls_itself.as_deref(), Some("Helper"));
    assert_eq!(asked.redirect, BACK);
    let allow = GrantAnswer::Allow { tools: Vec::new() };
    let to = gate.grant(id, Confirmed::by_the_person(), allow).unwrap();
    assert!(!format!("{to:?}").contains("ai.example"));
    let to = reqwest::Url::parse(&to.to).unwrap();
    let (_, code) = to.query_pairs().find(|(name, _)| name == "code").unwrap();
    let fetching = http.post(format!("{origin}/oauth/token")).form(&[
        ("grant_type", "authorization_code"),
        ("client_id", &client),
        ("code", &code),
        ("code_verifier", VERIFIER),
        ("resource", &resource),
    ]);
    assert_eq!(fetching.send().await.unwrap().status(), StatusCode::OK);

    let ai = gate.ais().remove(0);
    gate.change_ai(&ai.id, Confirmed::by_the_person(), Vec::new())
        .unwrap();
    assert!(gate.end_ai(&ai.id).unwrap());
    assert!(gate.ais().remove(0).ended.is_some());
    gate.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_site_others_can_listen_in_on_or_answer_for_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let key = MasterKey::generate();
    for (origin, grant_page) in [
        ("http://akasha.example", "/allow"),
        ("http://localhost:4173", "https://evil.example/allow"),
        ("http://localhost:4173", "//evil.example/allow"),
    ] {
        let mut settings = settings(dir.path(), &key);
        settings.web.origin = origin.into();
        settings.web.grant_page = grant_page.into();
        let refused = Gate::start(settings).await.err().unwrap();
        assert_eq!(refused.code(), "invalid_configuration", "{grant_page}");
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
