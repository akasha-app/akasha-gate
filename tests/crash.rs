//! Gate is killed between any two steps and started again: nothing the person
//! said is lost, and nothing is posted twice.
//!
//! Gate runs in a process of its own here, this same binary, which kills
//! itself after a given number of commits. Slack and the person are on this
//! side and outlive it.

mod support;

use akasha_gate::{Entrance, Gate, Settings};
use jiff::SignedDuration;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use support::github::{Hub, MIKA, TOKEN, ago};
use support::slack::{APP, BOT, DIRECT, PERSON, Workspace, typed};
use support::{Desk, Pocket, akasha, judge, say, say_in};

const PATIENCE: Duration = Duration::from_secs(40);

fn kill_myself() {
    // A signal nothing can catch, so that no destructor tidies up.
    unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
}

/// Gate, with an Akasha that does what the person says and judges what it asks
/// for.
#[tokio::test]
#[ignore = "the other tests start it as a process of its own"]
async fn the_process_that_is_killed() {
    let Ok(dir) = std::env::var("CRASH_DIR") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let last: usize = std::env::var("CRASH_AT").unwrap().parse().unwrap();
    let commits = AtomicUsize::new(0);
    let slack = akasha_gate::slack::Slack::at(
        std::env::var("CRASH_API").unwrap(),
        Duration::from_secs(5),
        Duration::from_millis(20),
    );
    let settings = Settings {
        pace: Duration::from_millis(20),
        // Whoever asks here is also the one who decides.
        patience: Duration::ZERO,
        watch: Some(Arc::new(move || {
            if commits.fetch_add(1, Ordering::SeqCst) + 1 == last {
                kill_myself();
            }
        })),
        ..Settings::new(
            dir.join("gate"),
            Box::new(Pocket(std::env::var("CRASH_KEY").unwrap())),
            vec![Arc::new(slack)],
        )
    };
    let gate = Gate::start(settings).await.unwrap();
    let person = async |request: Value| gate.call(&Entrance::Person, &request).await;
    while person(json!({ "op": "accounts" })).await.unwrap()["accounts"] == json!([]) {
        let request = json!({ "op": "connect", "account": "studio", "kind": "slack",
                              "person": PERSON, "keys": { "bot": BOT, "app": APP } });
        let _ = person(request).await;
    }
    loop {
        let arrived = akasha(&gate, json!({ "op": "arrivals" })).await.unwrap();
        for words in arrived["arrivals"].as_array().unwrap() {
            if words["person"] == true {
                answer(&gate, words).await;
            }
        }
        decide(&gate).await;
        let requests = person(json!({ "op": "requests" })).await.unwrap();
        let arrived = akasha(&gate, json!({ "op": "arrivals" })).await.unwrap();
        let report = json!({ "requests": requests["requests"], "arrived": arrived["arrivals"] });
        std::fs::write(dir.join("new"), report.to_string()).unwrap();
        std::fs::rename(dir.join("new"), dir.join("report")).unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn answer(gate: &Gate, words: &Value) {
    let open = json!({ "op": "open-run", "conversation": words["conversation"] });
    let opened = akasha(gate, open).await.unwrap();
    let run = Entrance::Run(opened["run"]["id"].as_str().unwrap().into());
    let said = words["text"].as_str().unwrap();
    for request in [
        say("answer", &format!("answer to {said}")),
        say_in("announce", "#proofs", &format!("news of {said}")),
    ] {
        gate.call(&run, &request).await.unwrap();
    }
    let confirm = json!({ "op": "confirm", "ids": [words["id"]] });
    akasha(gate, confirm).await.unwrap();
}

/// The model lets pass what the first words asked for and leaves the rest to
/// the person, who agrees to it with a text of their own.
async fn decide(gate: &Gate) {
    let pending = akasha(gate, json!({ "op": "pending" })).await.unwrap();
    // A request can have moved on since, and is then seen at the next turn.
    for request in pending["judge"].as_array().unwrap() {
        let passes = request["shows"] == "news of first";
        let _ = judge(gate, request, if passes { "pass" } else { "ask" }).await;
    }
    for request in pending["waiting"].as_array().unwrap() {
        let text = format!("{}{CORRECTION}", request["shows"].as_str().unwrap());
        let answer = json!({ "op": "approve", "request": request["ref"], "text": text });
        let _ = akasha(gate, answer).await;
    }
}

const CORRECTION: &str = ", corrected";

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(desk: &Desk, workspace: &Workspace, crash_at: usize) -> Process {
    start_as(
        "the_process_that_is_killed",
        desk,
        &workspace.api(),
        crash_at,
    )
}

fn start_as(what: &str, desk: &Desk, api: &str, crash_at: usize) -> Process {
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", what, "--ignored"])
        .env("CRASH_DIR", desk.dir.path())
        .env("CRASH_KEY", &desk.key)
        .env("CRASH_API", api)
        .env("CRASH_AT", crash_at.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    Process(child)
}

struct Scene {
    workspace: Workspace,
    desk: Desk,
    said: Vec<&'static str>,
}

impl Scene {
    async fn set() -> Self {
        Self {
            workspace: Workspace::open().await,
            desk: Desk::new(Vec::new()),
            said: Vec::new(),
        }
    }

    /// The person says something once Gate is there.
    fn play(&mut self) {
        if self.said.is_empty() && self.workspace.is_listened_to() {
            self.workspace.says(DIRECT, PERSON, "first");
            self.said.push("first");
        }
    }

    fn report(&self) -> Value {
        let text = std::fs::read_to_string(self.desk.dir.path().join("report"));
        text.map_or(Value::Null, |text| serde_json::from_str(&text).unwrap())
    }

    fn is_over(&self) -> bool {
        let report = self.report();
        let Some(requests) = report["requests"].as_array() else {
            return false;
        };
        let settled = |request: &Value| {
            request["state"] == "done"
                || request["state"] == "unknown" && request["why"] == "not_found"
        };
        !self.said.is_empty()
            && requests.len() == 2 * self.said.len()
            && requests.iter().all(settled)
            && self.workspace.unconfirmed() == 0
    }

    /// Until Gate dies (false) or everything is done (true).
    async fn run(&mut self, process: &mut Process) -> bool {
        let begun = Instant::now();
        loop {
            if process.0.try_wait().unwrap().is_some() {
                return false;
            }
            if self.is_over() {
                return true;
            }
            assert!(begun.elapsed() < PATIENCE, "stuck: {}", self.report());
            self.play();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// After a crash: more is said while nobody listens, and Gate comes back.
    async fn recover(&mut self, at: &str) {
        if !self.said.is_empty() {
            self.workspace.put(DIRECT, typed(PERSON, "second"));
            self.said.push("second");
        }
        let _ = std::fs::remove_file(self.desk.dir.path().join("report"));
        let mut again = start(&self.desk, &self.workspace, 0);
        assert!(self.run(&mut again).await, "{at}: it ended by itself");
        // Whatever would come a second time has its chance.
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.check(at);
    }

    fn check(&self, at: &str) {
        let report = self.report();
        let requests = report["requests"].as_array().unwrap();
        let arrived = report["arrived"].as_array().unwrap();
        assert_eq!(requests.len(), 2 * self.said.len(), "{at}: {report}");
        let mut notes = self.workspace.messages(DIRECT);
        notes.retain(|one| one["blocks"][0]["type"] == "header" && heading(one) != "Akasha Gate");
        let mut contents = BTreeSet::new();
        for (channel, begins) in [(DIRECT, "answer to"), ("C1", "news of")] {
            let texts = self.workspace.texts(channel);
            for said in &self.said {
                let mut text = format!("{begins} {said}");
                if channel != DIRECT && *said != "first" {
                    text += CORRECTION;
                }
                let posted = texts.iter().filter(|one| **one == text).count();
                assert!(posted <= 1, "{at}: {text} was posted {posted} times");
                contents.insert((text, posted));
            }
        }
        let posted = contents.iter().filter(|(_, posted)| *posted == 1).count();
        let done = requests.iter().filter(|one| one["state"] == "done").count();
        assert_eq!(posted, done, "{at}: {contents:?} {report}");
        for request in requests {
            let id = &request["id"];
            let told = arrived
                .iter()
                .filter(|one| one["kind"] == "outcome" && one["request"] == *id)
                .count();
            if request["target"]["id"] == "C1" {
                assert!(told >= 1, "{at}: no outcome of {request} in {arrived:?}");
            }
            if request["state"] == "unknown" {
                let notice = format!("whether request {id} was carried out");
                let texts = self.workspace.texts(DIRECT);
                let noticed = texts.iter().any(|text| text.contains(&notice));
                let unconfirmed = notes.iter().any(|note| heading(note) == "Unconfirmed");
                assert!(noticed || unconfirmed, "{at}");
            }
        }
        // Gate says that something waits once for each request the person
        // decided on, however often it was stopped.
        let asked = requests
            .iter()
            .filter(|one| one["decided"]["by"] == "person")
            .count();
        assert!(notes.len() <= asked, "{at}: {notes:?}");
        // The text the person did not want is posted nowhere.
        for text in self.workspace.texts("C1") {
            assert_ne!(text, "news of second", "{at}");
        }
    }
}

fn heading(note: &Value) -> &str {
    note["blocks"][0]["text"]["text"]
        .as_str()
        .unwrap_or_default()
}

/// How many scenes are played side by side.
fn width() -> usize {
    std::thread::available_parallelism().map_or(2, |cores| cores.get().clamp(2, 12))
}

#[tokio::test(flavor = "multi_thread")]
async fn gate_killed_after_any_commit_loses_nothing_and_repeats_nothing() {
    let mut first = 1;
    loop {
        let scenes: Vec<_> = (first..first + width())
            .map(|commit| {
                tokio::spawn(async move {
                    let mut scene = Scene::set().await;
                    let mut process = start(&scene.desk, &scene.workspace, commit);
                    let survived = scene.run(&mut process).await;
                    if !survived {
                        scene.recover(&format!("after commit {commit}")).await;
                    }
                    survived
                })
            })
            .collect();
        first += scenes.len();
        let mut survived = true;
        for scene in scenes {
            survived &= scene.await.unwrap();
        }
        if survived {
            break;
        }
    }
    eprintln!("killed after each of some {first} commits");
    // The scene has more steps than this; fewer mean nothing was killed.
    assert!(first > 20, "only {first} commits");
}

#[tokio::test(flavor = "multi_thread")]
async fn gate_killed_around_any_post_loses_nothing_and_repeats_nothing() {
    let scenes: Vec<_> = (0..12)
        .map(|n| (n / 2 + 1, n % 2 == 1))
        .map(|(number, after)| async move {
            let mut scene = Scene::set().await;
            let mut process = start(&scene.desk, &scene.workspace, 0);
            let pid = Arc::new(AtomicU32::new(process.0.id()));
            let posts = AtomicUsize::new(0);
            scene.workspace.room.lock().unwrap().hook = Some(Arc::new(move |method, done| {
                if method != "chat.postMessage" || done != after {
                    return;
                }
                if posts.fetch_add(1, Ordering::SeqCst) + 1 == number {
                    let pid = pid.swap(0, Ordering::SeqCst);
                    unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
                }
            }));
            if scene.run(&mut process).await {
                return false;
            }
            let when = if after { "after" } else { "before" };
            scene.recover(&format!("{when} post {number}")).await;
            true
        })
        .collect();
    let limit = Arc::new(tokio::sync::Semaphore::new(width()));
    let scenes: Vec<_> = scenes
        .into_iter()
        .map(|scene| {
            let limit = limit.clone();
            tokio::spawn(async move {
                let _turn = limit.acquire().await.unwrap();
                scene.await
            })
        })
        .collect();
    let mut killed = 0;
    for scene in scenes {
        killed += usize::from(scene.await.unwrap());
    }
    assert!(killed >= 6, "only {killed} were killed");
}

/// Unlike the direct conversation, a channel is not read again later: a
/// message confirmed before it was kept would be gone.
#[tokio::test(flavor = "multi_thread")]
async fn gate_killed_as_it_confirms_an_event_has_kept_it() {
    let mut scene = Scene::set().await;
    let mut process = start(&scene.desk, &scene.workspace, 0);
    // Until it caught up: what comes before waits for that.
    assert!(scene.run(&mut process).await);
    let pid = process.0.id();
    scene.workspace.room.lock().unwrap().hook = Some(Arc::new(move |method, _| {
        if method == "confirmation" {
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        }
    }));
    scene.workspace.says("C1", "UMIKA", "The plates are ready");
    process.0.wait().unwrap();
    scene.workspace.room.lock().unwrap().hook = None;
    scene.recover("at the confirmation").await;
    let report = scene.report().to_string();
    assert!(report.contains("The plates are ready"), "{report}");
}

/// Gate again, with an account it has to ask what is new.
#[tokio::test]
#[ignore = "another test starts it as a process of its own"]
async fn the_process_that_looks_for_news() {
    let Ok(dir) = std::env::var("CRASH_DIR") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let last: usize = std::env::var("CRASH_AT").unwrap().parse().unwrap();
    let commits = AtomicUsize::new(0);
    let hub = akasha_gate::github::GitHub::at(
        std::env::var("CRASH_API").unwrap(),
        Duration::from_millis(20),
    );
    let settings = Settings {
        watch: Some(Arc::new(move || {
            if commits.fetch_add(1, Ordering::SeqCst) + 1 == last {
                kill_myself();
            }
        })),
        ..Settings::new(
            dir.join("gate"),
            Box::new(Pocket(std::env::var("CRASH_KEY").unwrap())),
            vec![Arc::new(hub)],
        )
    };
    let gate = Gate::start(settings).await.unwrap();
    loop {
        let accounts = json!({ "op": "accounts" });
        let accounts = gate.call(&Entrance::Person, &accounts).await.unwrap();
        if accounts["accounts"] == json!([]) {
            let request = json!({ "op": "connect", "account": "hub", "kind": "github",
                                  "keys": { "token": TOKEN } });
            let _ = gate.call(&Entrance::Person, &request).await;
        }
        let arrived = akasha(&gate, json!({ "op": "arrivals" })).await.unwrap();
        let report = json!({ "listening": accounts["accounts"][0]["listening"],
                             "arrived": arrived["arrivals"] });
        std::fs::write(dir.join("new"), report.to_string()).unwrap();
        std::fs::rename(dir.join("new"), dir.join("report")).unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Gate looks back a little at every look, which would hide a wrong order.
/// So this happened in the middle of a long absence.
#[tokio::test(flavor = "multi_thread")]
async fn gate_killed_while_it_catches_up_on_news_hands_over_each_once() {
    let scenes = (1..=12).map(|commit| tokio::spawn(catch_up_and_die_at(commit)));
    let mut killed = 0;
    for scene in scenes.collect::<Vec<_>>() {
        killed += usize::from(scene.await.unwrap());
    }
    assert!(killed >= 4, "only {killed} were killed");
}

/// Whether Gate got to that commit before it had handed over everything.
async fn catch_up_and_die_at(commit: usize) -> bool {
    let hub = Hub::open().await;
    let desk = Desk::new(Vec::new());
    let start = |crash_at| {
        start_as(
            "the_process_that_looks_for_news",
            &desk,
            hub.api(),
            crash_at,
        )
    };
    let path = desk.dir.path().join("report");
    let report = || {
        let text = std::fs::read_to_string(&path);
        text.map_or(Value::Null, |text| serde_json::from_str(&text).unwrap())
    };
    let until = async |process: &mut Process, there: fn(&Value) -> bool| {
        let begun = Instant::now();
        while !there(&report()) {
            assert!(begun.elapsed() < PATIENCE, "commit {commit}: it never came");
            if process.0.try_wait().unwrap().is_some() {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        true
    };

    hub.room.lock().unwrap().behind = SignedDuration::from_hours(3);
    let mut process = start(0);
    assert!(until(&mut process, |report| report["listening"] == true).await);
    drop(process);
    std::fs::remove_file(&path).unwrap();

    hub.room.lock().unwrap().behind = SignedDuration::ZERO;
    let issue = hub.issue("acme/press", 12, MIKA, "Paper", ago(600));
    hub.comment(issue, MIKA, "It is here", ago(60));
    hub.notify(issue, "mention", ago(60));
    let arrived = |report: &Value| {
        report["arrived"]
            .as_array()
            .is_some_and(|one| !one.is_empty())
    };
    let mut process = start(commit);
    let killed = !until(&mut process, arrived).await;
    if killed {
        process = start(0);
        assert!(until(&mut process, arrived).await, "it ended by itself");
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let arrived = report()["arrived"].clone();
    assert_eq!(arrived.as_array().unwrap().len(), 1, "{commit}: {arrived}");
    assert_eq!(arrived[0]["text"], "It is here", "commit {commit}");
    killed
}
