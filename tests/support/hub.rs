//! A Gate connected to the stand-in for GitHub, and what tests do with it.

use super::github::{Hub, TOKEN};
use super::*;
use akasha_gate_connector::service::{Memory, Tool};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A Gate that has looked once, so that what happens from now on is news.
pub async fn hub() -> (Hub, Desk, Gate) {
    hub_with(|desk| desk).await
}

pub async fn hub_with(made: impl FnOnce(Desk) -> Desk) -> (Hub, Desk, Gate) {
    let hub = Hub::open().await;
    let desk = made(Desk::new(vec![hub.connector()]));
    let gate = desk.gate().await;
    connect(&gate, "hub", "github", TOKEN).await.unwrap();
    listens(&gate).await;
    (hub, desk, gate)
}

/// The same, with a hook that leaves every call to the test.
pub async fn judged_hub() -> (Arc<Judge>, Hub, Desk, Gate) {
    let judge = Judge::open("judge", &[About::Out]);
    let (hub, desk, gate) = hub_with(|desk| desk.with(&judge)).await;
    (judge, hub, desk, gate)
}

pub async fn read(gate: &Gate, tool: &str, input: Value) -> Result<Value, String> {
    read_from(gate, "hub", tool, input).await
}

pub fn tools_of(gate: &Gate) -> Vec<Tool> {
    gate.tools(&gate.accounts()[0].id).unwrap()
}

/// Each time another call, though it says the same.
pub fn to_do(tool: &str, input: Value) -> akasha_gate_core::Request {
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let key = CALLS.fetch_add(1, Ordering::Relaxed).to_string();
    request("hub", tool, &key, input)
}

/// Has it done, and returns the call.
pub async fn done(gate: &Gate, tool: &str, input: Value) -> Value {
    let call = act(gate, &run_for_task(gate, "t1"), to_do(tool, input)).await;
    until_state(gate, &call, "done").await
}

/// Begins a call and returns it with the question about it.
pub async fn begun(gate: &Gate, judge: &Judge, tool: &str, input: Value) -> (Value, Put) {
    let call = begin(gate, &run_for_task(gate, "t1"), to_do(tool, input)).await;
    (call, judge.next().await)
}

/// Where the ledger says the last thing is that was made.
pub fn link_in_the_ledger(gate: &Gate) -> Value {
    let entries = json!(gate.ledger(Default::default()).unwrap().0);
    let links = entries.as_array().unwrap().iter();
    let mut links = links.map(|one| one["reference"]["link"].clone());
    links.rfind(|link| !link.is_null()).unwrap_or_default()
}

pub fn known(put: &Put) -> Value {
    match &put.question.about {
        Asked::Out(call) => json!(call.known),
        _ => unreachable!(),
    }
}

/// Waits until Gate has looked for what it cannot know about.
pub async fn not_found(gate: &Gate, call: &Value) {
    let told = outcome(gate).await;
    assert_eq!(told["body"]["call"], call["id"]);
    assert_eq!(told["body"]["state"], "unknown");
    assert_eq!(shown(gate, call)["state"], "unknown");
}

/// Remembers nothing.
pub struct Nothing;

impl Memory for Nothing {
    fn recall(&self, _item: &str) -> Result<Option<String>> {
        Ok(None)
    }
    fn remember(&self, _item: &str, _what: &str) -> Result<()> {
        Ok(())
    }
    fn forget(&self, _item: &str, _what: &str) -> Result<()> {
        Ok(())
    }
    fn renew(&self, _key: &str, _from: &str, _to: &str) -> Result<()> {
        unreachable!()
    }
    fn see_through(&self, _work: Task<'static, ()>) -> Result<()> {
        unreachable!()
    }
}
