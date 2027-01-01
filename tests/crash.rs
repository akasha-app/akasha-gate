//! Gate is killed between any two steps and started again: nothing the person
//! said is lost, nothing is posted twice, and nothing goes past a hook.
//!
//! Gate runs in a process of its own here, this same binary, which kills
//! itself after a given number of commits or as a hook answers. Slack and the person are on this
//! side and outlive it.

mod support;

use akasha_gate_connector_github::GitHub;
use akasha_gate_connector_slack::Slack;
use akasha_gate_core::{
    About, AccountId, Answer, Asked, Filter, Gate, LedgerFilter, Question, Settings, Subject,
};
use jiff::SignedDuration;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use support::github::{CLIENT_ID, CLIENT_SECRET, Hub, MIKA, Room, TOKEN, ago, now};
use support::kill_myself;
use support::slack::{APP, BOT, DIRECT, PERSON, Workspace, typed};
use support::{
    Desk, Judge, Pocket, akasha, arrivals, asked_about, confirm, connect, listens, open_run,
    person, rewrite, say, say_in,
};

const PATIENCE: Duration = Duration::from_secs(40);

fn number(name: &str) -> usize {
    std::env::var(name).unwrap().parse().unwrap()
}

/// Dies after so many of whatever is counted. At 0 it never does.
fn dying_after(last: usize) -> impl Fn() {
    let seen = AtomicUsize::new(0);
    move || {
        if seen.fetch_add(1, Ordering::SeqCst) + 1 == last {
            kill_myself();
        }
    }
}

const CORRECTION: &str = ", corrected";

/// A hook that corrects what the second words asked for, and a witness of what
/// it is asked after it.
fn hooks(dir: &Path) -> Vec<Arc<dyn akasha_gate_core::Hook>> {
    let path = dir.join("asked");
    let die = dying_after(number("CRASH_AS_IT_ANSWERS"));
    let note = Arc::new(move |hook: &str, question: &Question| {
        let (about, id) = match &question.about {
            Asked::Out(call) => ("out", call.id.to_string()),
            Asked::Result(call, _) => ("result", call.id.to_string()),
            Asked::Event(event) => ("event", event.id.to_string()),
            _ => unreachable!(),
        };
        let line = json!({ "question": [hook, about, id, question.round],
                           "holds": asked_about(question) });
        let mut file = std::fs::File::options()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(format!("{line}\n").as_bytes()).unwrap();
        die();
    });
    let judge = Judge::deciding("judge", &[About::Out], {
        let note = note.clone();
        move |question| {
            note("judge", question);
            let mut arguments = asked_about(question);
            Some(match arguments["text"].as_str().unwrap() {
                "news of second" => {
                    arguments["text"] = format!("news of second{CORRECTION}").into();
                    rewrite(arguments)
                }
                _ => Answer::Pass,
            })
        }
    });
    let all = [About::Out, About::Result, About::Event];
    let witness = Judge::deciding("witness", &all, move |question| {
        note("witness", question);
        Some(Answer::Pass)
    });
    vec![judge, witness]
}

/// Gate, with an Akasha that does what the person says.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "the other tests start it as a process of its own"]
async fn the_process_that_is_killed() {
    let Ok(dir) = std::env::var("CRASH_DIR") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let slack = Slack::at(
        std::env::var("CRASH_API").unwrap(),
        Duration::from_secs(5),
        Duration::from_millis(20),
    );
    let settings = Settings {
        pace: Duration::from_millis(20),
        hooks: hooks(&dir),
        receivers: vec![akasha()],
        watch: Some(Arc::new(dying_after(number("CRASH_AT")))),
        ..Settings::new(
            dir.join("gate"),
            Box::new(Pocket(std::env::var("CRASH_KEY").unwrap())),
            vec![Arc::new(slack)],
        )
    };
    let gate = Gate::start(settings).await.unwrap();
    while gate.accounts().is_empty() {
        let request = json!({ "op": "connect", "account": "studio", "kind": "slack",
                              "person": PERSON, "keys": { "bot": BOT, "app": APP } });
        let _ = person(&gate, request).await;
    }
    loop {
        for words in arrivals(&gate).await {
            if words["provenance"]["who"] == "person" {
                answer(&gate, &words).await;
            }
        }
        let report = json!({
            "calls": gate.calls(&gate.person(), Filter::default()).unwrap(),
            "arrived": arrivals(&gate).await,
            "ledger": gate.ledger(LedgerFilter { limit: Some(1000), ..Default::default() }).unwrap().0,
        });
        write_report(&dir, &report);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn write_report(dir: &Path, report: &Value) {
    std::fs::write(dir.join("new"), report.to_string()).unwrap();
    std::fs::rename(dir.join("new"), dir.join("report")).unwrap();
}

async fn answer(gate: &Gate, words: &Value) {
    let conversation = words["body"]["conversation"].as_str().unwrap();
    let (_, run) = open_run(gate, Subject::Conversation(conversation.into()));
    let said = words["body"]["text"].as_str().unwrap();
    for request in [
        say("answer", &format!("answer to {said}")),
        say_in("announce", "#proofs", &format!("news of {said}")),
    ] {
        gate.call(&run, request, Duration::ZERO).await.unwrap();
    }
    confirm(gate, words);
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// When Gate is to die.
#[derive(Clone, Copy)]
enum Death {
    Never,
    AfterCommit(usize),
    AsAHookAnswers(usize),
}

fn start(desk: &Desk, workspace: &Workspace, death: Death) -> Process {
    start_as("the_process_that_is_killed", desk, &workspace.api(), death)
}

fn start_as(what: &str, desk: &Desk, api: &str, death: Death) -> Process {
    let (commit, answer) = match death {
        Death::Never => (0, 0),
        Death::AfterCommit(number) => (number, 0),
        Death::AsAHookAnswers(number) => (0, number),
    };
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", what, "--ignored"])
        .env("CRASH_DIR", desk.dir.path())
        .env("CRASH_KEY", &desk.key)
        .env("CRASH_API", api)
        .env("CRASH_AT", commit.to_string())
        .env("CRASH_AS_IT_ANSWERS", answer.to_string())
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
        let Some(calls) = report["calls"].as_array() else {
            return false;
        };
        let settled = |call: &Value| match call["state"].as_str().unwrap() {
            "done" => call["withheld"] == false,
            "unknown" => !outcomes(&report, call, "unknown").is_empty(),
            _ => false,
        };
        !self.said.is_empty()
            && calls.len() == 2 * self.said.len()
            && calls.iter().all(settled)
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
        let mut again = start(&self.desk, &self.workspace, Death::Never);
        assert!(self.run(&mut again).await, "{at}: it ended by itself");
        // Whatever would come a second time has its chance.
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.check(at);
    }

    fn check(&self, at: &str) {
        let report = self.report();
        let calls = report["calls"].as_array().unwrap();
        assert_eq!(calls.len(), 2 * self.said.len(), "{at}: {report}");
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
        let done = calls.iter().filter(|one| one["state"] == "done").count();
        assert_eq!(posted, done, "{at}: {contents:?} {report}");
        for call in calls {
            let told = outcomes(&report, call, call["state"].as_str().unwrap());
            assert_eq!(told.len(), 1, "{at}: {call} in {report}");
        }
        // The text the hook corrected is posted nowhere.
        for text in self.workspace.texts("C1") {
            assert_ne!(text, "news of second", "{at}");
        }
        self.check_hooks(at, &report);
    }

    fn check_hooks(&self, at: &str, report: &Value) {
        let path = self.desk.dir.path().join("asked");
        let mut asked: BTreeMap<String, Value> = BTreeMap::new();
        for line in std::fs::read_to_string(path).unwrap().lines() {
            let one: Value = serde_json::from_str(line).unwrap();
            let question = one["question"].to_string();
            let holds = &one["holds"];
            // Asked again after a stop, it is the same question.
            let first = asked
                .entry(question.clone())
                .or_insert_with(|| holds.clone());
            assert_eq!(first, holds, "{at}: {question}");
        }
        let was_asked = |hook: &str, about: &str, id: &Value| {
            asked.contains_key(&json!([hook, about, id, 1]).to_string())
        };
        for call in report["calls"].as_array().unwrap() {
            assert!(was_asked("judge", "out", &call["id"]), "{at}: {call}");
            assert!(was_asked("witness", "out", &call["id"]), "{at}: {call}");
            let is_done = call["state"] == "done";
            let was_shown = was_asked("witness", "result", &call["id"]);
            assert_eq!(was_shown, is_done, "{at}: {call}");
        }
        for event in report["arrived"].as_array().unwrap() {
            let of_slack = event["kind"] != "outcome" && event["kind"] != "gap";
            assert_eq!(
                was_asked("witness", "event", &event["id"]),
                of_slack,
                "{at}: {event}"
            );
        }
        // An answer counts once, and is asked for no more.
        let mut answers = BTreeSet::new();
        for entry in report["ledger"].as_array().unwrap() {
            if entry["event"] == "answered" {
                let answer = [
                    &entry["call"],
                    &entry["hook"],
                    &entry["about"],
                    &entry["round"],
                ];
                assert!(answers.insert(json!(answer).to_string()), "{at}: {entry}");
            }
        }
        assert!(!answers.is_empty(), "{at}");
    }
}

/// What the receiver was told of a call that ended this way.
fn outcomes<'a>(report: &'a Value, call: &Value, state: &str) -> Vec<&'a Value> {
    let arrived = report["arrived"].as_array().unwrap().iter();
    arrived
        .filter(|one| {
            one["kind"] == "outcome"
                && one["body"]["call"] == call["id"]
                && one["body"]["state"] == state
        })
        .collect()
}

/// How many scenes are played side by side.
fn width() -> usize {
    std::thread::available_parallelism().map_or(2, |cores| cores.get().clamp(2, 12))
}

/// Plays the scene with an ever later death, until Gate outlives it. Returns
/// how many were tried.
async fn die_ever_later(what: &'static str, death: fn(usize) -> Death) -> usize {
    let mut first = 1;
    loop {
        let scenes: Vec<_> = (first..first + width())
            .map(|number| {
                tokio::spawn(async move {
                    let mut scene = Scene::set().await;
                    let mut process = start(&scene.desk, &scene.workspace, death(number));
                    let survived = scene.run(&mut process).await;
                    if !survived {
                        scene.recover(&format!("{what} {number}")).await;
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
            return first;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn gate_killed_after_any_commit_loses_nothing_and_repeats_nothing() {
    let tried = die_ever_later("after commit", Death::AfterCommit).await;
    // The scene has more steps than this; fewer mean nothing was killed.
    assert!(tried > 20, "only {tried} commits");
}

#[tokio::test(flavor = "multi_thread")]
async fn gate_killed_as_a_hook_answers_asks_it_the_same_again() {
    let tried = die_ever_later("at answer", Death::AsAHookAnswers).await;
    // Of the one message and the two calls it brings about.
    assert!(tried > 7, "only {tried} answers");
}

#[tokio::test(flavor = "multi_thread")]
async fn gate_killed_around_any_post_loses_nothing_and_repeats_nothing() {
    // Before and after each post the first words bring about.
    let scenes: Vec<_> = (0..4)
        .map(|n| (n / 2 + 1, n % 2 == 1))
        .map(|(number, after)| async move {
            let mut scene = Scene::set().await;
            let mut process = start(&scene.desk, &scene.workspace, Death::Never);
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
    assert_eq!(killed, 4);
}

/// Unlike the direct conversation, a channel is not read again later: a
/// message confirmed before it was kept would be gone.
#[tokio::test(flavor = "multi_thread")]
async fn gate_killed_as_it_confirms_an_event_has_kept_it() {
    let mut scene = Scene::set().await;
    let mut process = start(&scene.desk, &scene.workspace, Death::Never);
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
    let hub = GitHub::at(
        std::env::var("CRASH_API").unwrap(),
        Duration::from_millis(20),
    );
    let settings = Settings {
        receivers: vec![akasha()],
        watch: Some(Arc::new(dying_after(number("CRASH_AT")))),
        ..Settings::new(
            dir.join("gate"),
            Box::new(Pocket(std::env::var("CRASH_KEY").unwrap())),
            vec![Arc::new(hub)],
        )
    };
    let gate = Gate::start(settings).await.unwrap();
    loop {
        let accounts = gate.accounts();
        if accounts.is_empty() {
            let _ = connect(&gate, "hub", "github", TOKEN).await;
        }
        let listening = accounts.first().is_some_and(|one| one.listening);
        let trouble = accounts.first().and_then(|one| one.trouble.clone());
        write_report(
            &dir,
            &json!({ "listening": listening, "trouble": trouble, "arrived": arrivals(&gate).await }),
        );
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

/// An account whose token GitHub ends while Gate is away.
struct SignedIn {
    hub: Hub,
    desk: Desk,
    id: AccountId,
}

impl SignedIn {
    async fn set() -> Self {
        let hub = Hub::open().await;
        let mut it = Self {
            desk: Desk::new(vec![hub.connector()]),
            hub,
            id: String::new().into(),
        };
        let gate = it.gate().await;
        it.hub.room.lock().unwrap().lasts = Some(28800);
        it.sign_in(&gate, false).await;
        it.id = gate.accounts().remove(0).id;
        // From then on it knows what is news.
        listens(&gate).await;
        gate.stop().await;
        it.hub.room.lock().unwrap().tokens.clear();
        it
    }

    /// Gate in this process, with the folder of the other one.
    async fn gate(&self) -> Gate {
        let settings = Settings {
            pace: Duration::from_millis(20),
            receivers: vec![akasha()],
            ..Settings::new(
                self.desk.dir.path().join("gate"),
                Box::new(Pocket(self.desk.key.clone())),
                vec![self.hub.connector()],
            )
        };
        Gate::start(settings).await.unwrap()
    }

    async fn sign_in(&self, gate: &Gate, again: bool) {
        let mut asked = json!({ "op": "set-up", "account": "hub", "back": "http://localhost/hub",
            "keys": { "client_id": CLIENT_ID, "client_secret": CLIENT_SECRET } });
        match again {
            true => asked["again"] = true.into(),
            false => asked["kind"] = "github".into(),
        }
        let begun = person(gate, asked).await.unwrap();
        let (state, code) = self.hub.allow(begun["link"].as_str().unwrap());
        let back = json!({ "op": "set-up-done", "state": state, "code": code });
        person(gate, back).await.unwrap();
    }

    fn start(&self) -> Process {
        let _ = std::fs::remove_file(self.desk.dir.path().join("report"));
        let what = "the_process_that_looks_for_news";
        start_as(what, &self.desk, self.hub.api(), Death::Never)
    }

    /// Gate dies as this is asked, before it is answered.
    async fn dies_at(&self, asked: &str) {
        let is_dead = Arc::new(AtomicBool::new(false));
        let mut process = {
            // Nothing is answered before it is known whom to kill.
            let mut room = self.hub.room.lock().unwrap();
            let process = self.start();
            let id = process.0.id();
            let is_dead = Arc::clone(&is_dead);
            let kill = Box::new(move |_: &mut Room| {
                kill_and_see_it_dead(id);
                is_dead.store(true, Ordering::SeqCst);
            });
            room.meanwhile = Some((asked.into(), 1, kill));
            process
        };
        let begun = Instant::now();
        // Asking the process itself would take it away from whoever kills it.
        while !is_dead.load(Ordering::SeqCst) {
            assert!(begun.elapsed() < PATIENCE, "it never asked for {asked}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        process.0.wait().unwrap();
    }

    async fn reports(&self, process: &mut Process, there: fn(&Value) -> bool) {
        let begun = Instant::now();
        let path = self.desk.dir.path().join("report");
        let report = || {
            let text = std::fs::read_to_string(&path);
            text.map_or(Value::Null, |text| serde_json::from_str(&text).unwrap())
        };
        while !there(&report()) {
            assert!(begun.elapsed() < PATIENCE, "stuck: {}", report());
            assert!(process.0.try_wait().unwrap().is_none());
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

fn kill_and_see_it_dead(id: u32) {
    unsafe {
        libc::kill(id as libc::pid_t, libc::SIGKILL);
        let mut info = std::mem::zeroed();
        let how = libc::WEXITED | libc::WNOWAIT;
        assert_eq!(libc::waitid(libc::P_PID, id, &mut info, how), 0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn gate_killed_before_it_has_a_new_token_waits_for_the_person_and_loses_nothing() {
    let it = SignedIn::set().await;
    it.dies_at("renewed").await;
    let issue = it.hub.issue("acme/press", 12, MIKA, "Paper", now());
    it.hub.comment(issue, MIKA, "It is here", now());
    it.hub.notify(issue, "mention", now());
    let mut process = it.start();
    it.reports(&mut process, |report| report["trouble"] == "sign_in_ended")
        .await;
    drop(process);
    assert_eq!(it.hub.room.lock().unwrap().renewed, 1);

    let again = it.gate().await;
    it.sign_in(&again, true).await;
    let account = again.accounts().remove(0);
    assert_eq!((&account.id, account.trouble), (&it.id, None));
    let begun = Instant::now();
    let is_there = |arrived: &[Value]| {
        let mut texts = arrived.iter().map(|one| &one["body"]["text"]);
        texts.any(|text| text == "It is here")
    };
    while !is_there(&arrivals(&again).await) {
        assert!(begun.elapsed() < PATIENCE);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    again.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn gate_killed_as_it_first_uses_a_new_token_has_kept_it() {
    let it = SignedIn::set().await;
    it.dies_at("/notifications").await;
    let mut process = it.start();
    it.reports(&mut process, |report| report["listening"] == true)
        .await;
    assert_eq!(it.hub.room.lock().unwrap().renewed, 1);
}

/// Whether Gate got to that commit before it had handed over everything.
async fn catch_up_and_die_at(commit: usize) -> bool {
    let hub = Hub::open().await;
    let desk = Desk::new(Vec::new());
    let start = |death| start_as("the_process_that_looks_for_news", &desk, hub.api(), death);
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
    let mut process = start(Death::Never);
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
    let mut process = start(Death::AfterCommit(commit));
    let killed = !until(&mut process, arrived).await;
    if killed {
        process = start(Death::Never);
        assert!(until(&mut process, arrived).await, "it ended by itself");
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let arrived = report()["arrived"].clone();
    assert_eq!(arrived.as_array().unwrap().len(), 1, "{commit}: {arrived}");
    assert_eq!(arrived[0]["body"]["text"], "It is here", "commit {commit}");
    killed
}

#[tokio::test]
async fn a_stopped_gate_holds_its_folder_no_more_while_a_program_is_being_started() {
    let desk = Desk::new(Vec::new());
    let gate = desk.gate().await;
    // What starts a program is a copy of this process first, with its files.
    let copy = unsafe { libc::fork() };
    // Below, a signal to -1 would reach every process there is.
    assert!(copy >= 0, "no copy could be made");
    if copy == 0 {
        unsafe {
            libc::sleep(30);
            libc::_exit(0);
        }
    }
    let next = async {
        gate.stop().await;
        Gate::start(desk.settings()).await.map(|_| ())
    }
    .await;
    unsafe {
        libc::kill(copy, libc::SIGKILL);
        libc::waitpid(copy, std::ptr::null_mut(), 0);
    }
    next.unwrap();
}
