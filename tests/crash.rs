//! Gate is killed between any two steps and started again: nothing the person
//! said is lost, and nothing is posted twice.
//!
//! Gate runs in a process of its own here, this same binary, which kills
//! itself after a given number of commits. Slack and the person are on this
//! side and outlive it.

mod support;

use akasha_gate::{Entrance, Gate, Settings};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use support::slack::{APP, BOT, DIRECT, PERSON, Workspace, button, typed};
use support::{Desk, Pocket, say, say_in};

const PATIENCE: Duration = Duration::from_secs(40);

fn kill_myself() {
    // A signal nothing can catch, so that no destructor tidies up.
    unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
}

/// Gate, with a Reflex and a secretary that do what the person says.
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
        let arrived = gate
            .call(&Entrance::Reflex, &json!({ "op": "arrivals" }))
            .await
            .unwrap();
        for words in arrived["arrivals"].as_array().unwrap() {
            answer(&gate, words).await;
        }
        let requests = person(json!({ "op": "requests" })).await.unwrap();
        let outcomes = gate
            .call(&Entrance::Senses, &json!({ "op": "arrivals" }))
            .await
            .unwrap();
        let report = json!({ "requests": requests["requests"], "outcomes": outcomes["arrivals"] });
        std::fs::write(dir.join("new"), report.to_string()).unwrap();
        std::fs::rename(dir.join("new"), dir.join("report")).unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn answer(gate: &Gate, words: &Value) {
    let open = json!({ "op": "open-run", "conversation": words["conversation"] });
    let opened = gate.call(&Entrance::Reflex, &open).await.unwrap();
    let run = Entrance::Run(opened["run"]["id"].as_str().unwrap().into());
    let said = words["words"].as_str().unwrap();
    for request in [
        say("answer", &format!("answer to {said}")),
        say_in("announce", "#proofs", &format!("news of {said}")),
    ] {
        gate.call(&run, &request).await.unwrap();
    }
    let confirm = json!({ "op": "confirm", "ids": [words["id"]] });
    gate.call(&Entrance::Reflex, &confirm).await.unwrap();
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(desk: &Desk, workspace: &Workspace, crash_at: usize) -> Process {
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_process_that_is_killed", "--ignored"])
        .env("CRASH_DIR", desk.dir.path())
        .env("CRASH_KEY", &desk.key)
        .env("CRASH_API", workspace.api())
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
    pressed: Option<Instant>,
}

impl Scene {
    async fn set() -> Self {
        Self {
            workspace: Workspace::open().await,
            desk: Desk::new(Vec::new()),
            said: Vec::new(),
            pressed: None,
        }
    }

    /// What the person does: says something once Gate is there, and agrees to
    /// whatever is asked, again if a question is still there a while later.
    fn play(&mut self) {
        if self.said.is_empty() && self.workspace.is_listened_to() {
            self.workspace.says(DIRECT, PERSON, "first");
            self.said.push("first");
        }
        if self
            .pressed
            .is_none_or(|at| at.elapsed() > Duration::from_millis(300))
        {
            for question in self.workspace.questions() {
                self.workspace.press(question["ts"].as_str().unwrap(), true);
                self.pressed = Some(Instant::now());
            }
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
            && self.workspace.questions().is_empty()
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
        let outcomes = report["outcomes"].as_array().unwrap();
        assert_eq!(requests.len(), 2 * self.said.len(), "{at}: {report}");
        let mut contents = BTreeSet::new();
        for (channel, begins) in [(DIRECT, "answer to"), ("C1", "news of")] {
            let texts = self.workspace.texts(channel);
            for said in &self.said {
                let text = format!("{begins} {said}");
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
            let told = outcomes
                .iter()
                .filter(|one| one["kind"] == "outcome" && one["request"] == *id)
                .count();
            if request["target"]["id"] == "C1" {
                assert!(told >= 1, "{at}: no outcome of {request} in {outcomes:?}");
            }
            if request["state"] == "unknown" {
                let notice = format!("whether request {id} was carried out");
                let texts = self.workspace.texts(DIRECT);
                assert!(texts.iter().any(|text| text.contains(&notice)), "{at}");
            }
        }
        for message in self.workspace.messages(DIRECT) {
            assert!(button(&message, true).is_none(), "{at}: {message}");
        }
    }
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
