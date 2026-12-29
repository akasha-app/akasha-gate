//! Listening to a service that cannot call Gate: it is asked again and again
//! what is new.

use crate::error::{GateError, Result};
use crate::rest::Trouble;
use crate::service::{Change, Ear, Memory, Task};
use crate::wording::fingerprint;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How much of what was looked at is looked at again. A service can show
/// something later than it happened.
const LOOK_BACK: SignedDuration = SignedDuration::from_mins(10);
/// How much older than that something can be and still be the reason why an
/// item shows up as changed.
const MARGIN: SignedDuration = SignedDuration::from_mins(5);
/// How much later than what happened to it an item has to have changed for that
/// to be something else.
const ALONGSIDE: SignedDuration = SignedDuration::from_secs(10);
/// How often one item may keep a look from ending. A service can fail on it
/// forever, and the others are not to wait for that.
const TRIES: u32 = 5;

/// The time a look is about, by the clock of the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// When Gate first looked. What is older was there before.
    first: Timestamp,
    /// Up to where Gate knows everything.
    until: Timestamp,
}

impl Window {
    fn parse(text: &str) -> Result<Self> {
        let parse = |text: &str| text.parse().ok();
        text.split_once(' ')
            .and_then(|(first, until)| {
                Some(Self {
                    first: parse(first)?,
                    until: parse(until)?,
                })
            })
            .ok_or_else(|| GateError::Storage("unreadable position".into()))
    }

    /// From when on something is to be handed over. Some of it was already,
    /// which the centre notices.
    pub fn since(&self) -> Timestamp {
        self.first.max(self.until - LOOK_BACK)
    }

    pub fn is_new(&self, at: Timestamp) -> bool {
        at >= self.since()
    }

    /// Whether something from then can be why an item shows up as changed.
    pub fn explains(&self, at: Timestamp) -> bool {
        at >= self.explained_since()
    }

    pub fn explained_since(&self) -> Timestamp {
        self.since() - MARGIN
    }

    /// The time something is missing for when only what is not older than
    /// `oldest` was taken. What earlier looks took is not missing.
    pub fn missing_before(&self, oldest: Timestamp) -> Option<(Timestamp, Timestamp)> {
        (oldest >= self.until).then_some((self.until, oldest))
    }
}

impl std::fmt::Display for Window {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.first, self.until)
    }
}

/// What a look found.
#[derive(Debug)]
pub struct Look {
    /// When the service answered first, by its own clock: what happens during
    /// the look belongs to the next one.
    pub now: Timestamp,
    pub changes: Vec<Change>,
    /// From when to when there was more than was taken.
    pub skipped: Option<(Timestamp, Timestamp)>,
    /// How long the service wants to be left alone.
    pub wait: Duration,
}

impl Look {
    pub fn at(now: Timestamp) -> Self {
        Self {
            now,
            changes: Vec::new(),
            skipped: None,
            wait: Duration::ZERO,
        }
    }

    pub fn skip(&mut self, missing: Option<(Timestamp, Timestamp)>) {
        self.skipped = match (self.skipped, missing) {
            (Some((from, to)), Some((other, until))) => Some((from.min(other), to.max(until))),
            (one, other) => one.or(other),
        };
    }
}

/// Items that were opened to see what is new in them, by a key that changes
/// when they do. A look that was cut short goes on where it stopped.
pub struct Opened {
    items: Mutex<Items>,
    memory: Arc<dyn Memory>,
}

/// How Gate left an item, to know it again. A service can say later that it was
/// updated, though nothing in it is new.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Left {
    /// When it was last changed then.
    at: Timestamp,
    /// Unknown from when Gate does something more until it is seen what came of
    /// that.
    state: Option<String>,
    /// When others changed it before without a look that came upon that.
    overlooked: Vec<Timestamp>,
    /// Whether it held more than what Gate did.
    is_by_others: bool,
}

impl Left {
    /// Whether it is known what came of what Gate did.
    pub fn is_known(&self) -> bool {
        self.state.is_some()
    }

    /// When Gate did it.
    pub fn at(&self) -> Timestamp {
        self.at
    }
}

/// A fingerprint of everything an item holds, except for these fields.
pub fn state_without(item: &Value, fields: &[&str]) -> String {
    let mut item = item.clone();
    if let Some(item) = item.as_object_mut() {
        item.retain(|name, _| !fields.contains(&name.as_str()));
    }
    fingerprint(&[&item])
}

/// Whether an item that was just made is still as the answer showed it. That can
/// leave out some of what the item holds, which then counts as unchanged only
/// where the item was last changed at the same time.
pub fn is_unchanged(made: &Value, there: &Value, updated: &str, volatile: &[&str]) -> bool {
    let mut fields = there.as_object().into_iter().flatten();
    fields.all(|(name, value)| {
        volatile.contains(&name.as_str())
            || match made.get(name) {
                Some(known) => known == value,
                None => there[updated] == made[updated],
            }
    }) && there.is_object()
}

#[derive(Default)]
struct Items {
    found: BTreeMap<String, Found>,
    /// The key the last look failed at, and how often.
    stuck: Option<(String, u32)>,
    /// From when on the last look looked.
    since: Option<Timestamp>,
    done: Vec<Done>,
    /// The items Gate is doing something at.
    acting: Vec<String>,
    overlooked: Vec<Overlooked>,
}

/// Something Gate did at an item itself.
struct Done {
    item: String,
    at: Timestamp,
    /// When the item was last changed after it, if the service said so.
    left: Option<Timestamp>,
    /// The state of all that Gate was not about to change.
    rest: Option<String>,
    /// How Gate had left the item before.
    before: Option<Left>,
}

/// A change by others that no look had come upon when Gate did something there.
struct Overlooked {
    item: String,
    updated: Timestamp,
    /// When Gate did something.
    at: Timestamp,
    /// Whether the item was seen to hold more than what Gate did.
    is_proven: bool,
}

/// Lasts while Gate does something at an item. Until it is known what came of
/// that, no look can tell what the item holds because of it.
#[must_use]
pub struct Acting<'a> {
    opened: &'a Opened,
    item: String,
}

impl Drop for Acting<'_> {
    fn drop(&mut self) {
        let mut items = self.opened.items();
        if let Some(at) = items.acting.iter().position(|one| *one == self.item) {
            items.acting.swap_remove(at);
        }
    }
}

impl Items {
    fn left(&self, item: &str, at: Timestamp, state: Option<String>) -> Left {
        let others = self.overlooked.iter().filter(|one| one.item == item);
        let (proven, overlooked): (Vec<_>, Vec<_>) = others.partition(|one| one.is_proven);
        Left {
            at,
            state,
            overlooked: overlooked.iter().map(|one| one.updated).collect(),
            is_by_others: !proven.is_empty(),
        }
    }

    /// Whether an item can be as it is since then because of what Gate did.
    fn is_by_gate(&self, item: &str, updated: Timestamp) -> bool {
        let mut done = self.done.iter().filter(|one| one.item == item);
        done.any(|one| match one.left {
            Some(left) => left == updated,
            None => is_alongside(one.at, updated),
        })
    }
}

fn is_alongside(at: Timestamp, updated: Timestamp) -> bool {
    (at..=at + ALONGSIDE).contains(&updated)
}

#[derive(Default)]
pub struct Found {
    pub item: String,
    /// When the item was last changed as it was opened.
    pub updated: Option<Timestamp>,
    /// Emptied once they are kept.
    pub changes: Vec<Change>,
    /// Whether there was more in it than was taken.
    pub cut_short: bool,
    /// Whether more can come under the same key, so that it is opened again.
    pub unsettled: bool,
}

impl Found {
    fn is_kept(&self) -> bool {
        self.changes.is_empty() && !self.cut_short
    }
}

impl Opened {
    pub fn with(memory: Arc<dyn Memory>) -> Self {
        Self {
            items: Mutex::default(),
            memory,
        }
    }

    fn items(&self) -> MutexGuard<'_, Items> {
        self.items.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn knows(&self, key: &str) -> bool {
        let items = self.items();
        items.found.get(key).is_some_and(|one| !one.unsettled)
    }

    pub fn keep(&self, key: String, mut found: Found) {
        let mut items = self.items();
        if let Some(before) = items.found.remove(&key) {
            found.changes.extend(before.changes);
            found.cut_short |= before.cut_short;
        }
        items
            .overlooked
            .retain(|one| one.item != found.item || found.updated < Some(one.updated));
        items.found.insert(key, found);
    }

    /// Notes from when on a look looks, before it found anything: what Gate does
    /// meanwhile is held against it.
    pub fn looks_from(&self, window: &Window) {
        self.items().since = Some(window.since());
    }

    /// Notes that Gate is about to do something at an item, which was last
    /// changed at `updated`. If no look came upon that change yet, the next one
    /// has to tell of it beside what Gate does.
    /// `rest` is the state of all that Gate does not change.
    ///
    /// What is known of the item is kept before anything is sent: how Gate had
    /// left it does not hold any more, and what others did still does.
    pub(crate) fn is_about_to_act(
        &self,
        item: &str,
        updated: Option<Timestamp>,
        now: Timestamp,
        rest: &str,
    ) -> Result<Acting<'_>, Trouble> {
        let acting = Acting {
            opened: self,
            item: item.into(),
        };
        self.items().acting.push(item.into());
        let kept = self.memory.recall(item).map_err(|_| Trouble::NeverLeft)?;
        let before = kept.and_then(|kept| serde_json::from_str(&kept).ok());
        let mut items = self.items();
        let since = items.since.unwrap_or(now - LOOK_BACK);
        let is_left = before
            .as_ref()
            .filter(|left: &&Left| Some(left.at) == updated);
        if let Some(updated) = updated.filter(|at| *at >= since) {
            let mut found = items.found.values();
            let is_seen = found.any(|one| one.item == item && one.updated >= Some(updated));
            let overlooked = match is_left {
                _ if is_seen => Vec::new(),
                // What Gate knew of others before it was stopped still holds.
                Some(left) => {
                    let proven = left.is_by_others.then_some((updated, true));
                    let others = left.overlooked.iter().map(|at| (*at, false));
                    others.chain(proven).collect()
                }
                None if items.is_by_gate(item, updated) => Vec::new(),
                None => vec![(updated, false)],
            };
            let overlooked = overlooked.into_iter();
            items
                .overlooked
                .extend(overlooked.map(|(updated, is_proven)| Overlooked {
                    item: item.into(),
                    updated,
                    at: now,
                    is_proven,
                }));
        }
        items.done.push(Done {
            item: item.into(),
            at: now,
            left: None,
            rest: Some(rest.into()),
            before,
        });
        let known = items.left(item, updated.unwrap_or(now), None);
        drop(items);
        let kept = self.remember(item, &known);
        self.came_to(item, kept.map_err(|_| Trouble::NeverLeft))?;
        Ok(acting)
    }

    pub fn is_acting(&self, item: &str) -> bool {
        self.items().acting.iter().any(|one| one == item)
    }

    /// Notes when Gate made an item or commented on it, by the service.
    pub fn has_added(&self, item: &str, at: Option<Timestamp>) {
        self.items().done.extend(at.map(|at| Done {
            item: item.into(),
            at,
            left: None,
            rest: None,
            before: None,
        }));
    }

    /// Takes back what Gate was about to do where that surely did not happen.
    pub(crate) fn came_to<T>(&self, item: &str, sent: Result<T, Trouble>) -> Result<T, Trouble> {
        if sent
            .as_ref()
            .is_err_and(|trouble| !matches!(trouble, Trouble::Unclear))
        {
            let is_it = |one: &Done| one.item == item && one.left.is_none();
            let mut items = self.items();
            let last = items.done.iter().rposition(is_it);
            let done = last.map(|last| items.done.remove(last));
            drop(items);
            match (done.and_then(|done| done.before), self.left(item)) {
                (Some(before), _) => {
                    let _ = self.remember(item, &before);
                }
                (None, Some(known)) if known.overlooked.is_empty() && !known.is_by_others => {
                    let _ = self.forget(item, &known);
                }
                _ => {}
            }
        }
        sent
    }

    /// Notes how what Gate was about to do left the item.
    pub fn has_changed(&self, item: &str, updated: Option<Timestamp>) {
        let mut items = self.items();
        let mut done = items.done.iter_mut().rev();
        if let Some(last) = done.find(|one| one.item == item) {
            last.left = updated;
        }
    }

    /// Whether all is as it was but for what Gate was about to do, though no
    /// answer said that it did. After a restart nothing tells.
    pub fn is_all_gate_did(&self, item: &str, rest: &str) -> bool {
        let items = self.items();
        let mut done = items.done.iter().rev();
        let last = done.find(|one| one.item == item && one.rest.is_some());
        last.is_some_and(|one| one.left.is_none() && one.rest.as_deref() == Some(rest))
    }

    /// Notes that somebody else changed an item, at `updated` at the latest, so
    /// that the change is told of beside what Gate did.
    pub fn is_by_others(&self, item: &str, updated: Timestamp) {
        let mut items = self.items();
        for found in items.found.values_mut() {
            // A look can have taken it for what Gate did.
            found.unsettled |= found.item == item && found.updated >= Some(updated);
        }
        items.overlooked.push(Overlooked {
            item: item.into(),
            updated,
            at: updated,
            is_proven: true,
        });
    }

    /// Notes the state Gate left an item in, last changed then.
    pub fn has_left(&self, item: &str, updated: Timestamp, state: &str) {
        let left = self.items().left(item, updated, Some(state.into()));
        // Without it a later look only tells of more than is new.
        let _ = self.remember(item, &left);
    }

    /// How Gate left an item, where it takes the state of the item to tell when
    /// it was last changed.
    pub fn left_before(&self, item: &str, updated: Option<Timestamp>) -> Option<Left> {
        self.left(item).filter(|left| Some(left.at) != updated)
    }

    /// When an item in this state was last changed. Where it is as Gate left
    /// it, that is when Gate did, whatever the service says.
    pub(crate) fn last_changed(
        &self,
        item: &str,
        left: &Left,
        state: &str,
        updated: Option<Timestamp>,
    ) -> Result<Option<Timestamp>, Trouble> {
        if left.state.as_deref() == Some(state) {
            return Ok(Some(left.at));
        }
        for one in &mut self.items().done {
            if one.item == item && one.before.as_ref() == Some(left) {
                one.before = None;
            }
        }
        self.forget(item, left).map_err(|_| Trouble::Unclear)?;
        if let Some(updated) = updated {
            self.is_by_others(item, updated);
        }
        Ok(updated)
    }

    /// How Gate left an item, while nobody is known to have changed it since.
    /// Where that cannot be read, a look only tells of more than is new.
    pub fn left(&self, item: &str) -> Option<Left> {
        let kept = self.memory.recall(item).ok()??;
        serde_json::from_str(&kept).ok()
    }

    fn remember(&self, item: &str, left: &Left) -> Result<()> {
        self.memory.remember(item, &json!(left).to_string())
    }

    fn forget(&self, item: &str, left: &Left) -> Result<()> {
        self.memory.forget(item, &json!(left).to_string())
    }

    /// Ends a look that came upon these: adds all that is not kept yet, also
    /// of an item that changed again meanwhile.
    pub fn hand_over(&self, look: &mut Look, window: &Window, keys: &BTreeSet<String>) {
        let mut items = self.items();
        items.stuck = None;
        let since = window.since();
        // What Gate did can be as much later as the service took for it.
        items.done.retain(|one| one.at + MARGIN >= since);
        items.overlooked.retain(|one| one.at + MARGIN >= since);
        items
            .found
            .retain(|key, one| keys.contains(key) || !one.is_kept());
        for one in items.found.values() {
            look.changes.extend(one.changes.iter().cloned());
            look.skip(one.cut_short.then_some((window.since(), look.now)));
        }
    }

    /// What was handed over is kept now.
    pub fn is_kept(&self) {
        for one in self.items().found.values_mut() {
            one.changes.clear();
            one.cut_short = false;
        }
    }

    /// Whether to go on without what cannot be opened.
    pub fn gives_up_on(&self, key: &str) -> bool {
        let mut items = self.items();
        let tries = match &items.stuck {
            Some((stuck, tries)) if stuck == key => tries + 1,
            _ => 1,
        };
        items.stuck = Some((key.into(), tries));
        tries >= TRIES
    }

    /// Follows why an item, last changed then, changed since it was opened under
    /// another key.
    pub fn reasons<'a>(
        &self,
        item: &str,
        key: &str,
        updated: Option<Timestamp>,
        window: &'a Window,
    ) -> Reasons<'a> {
        // Where it is not known what came of what Gate did, that may be this,
        // as long as a look can still come upon it.
        let is_late = |at: Timestamp| at + LOOK_BACK >= window.explained_since();
        let mut left = self.left(item);
        if let Some(left) = left.as_mut().filter(|left| Some(left.at) != updated) {
            let may_be_this = left.state.is_none();
            left.is_by_others &= may_be_this && is_late(left.at);
            left.overlooked.retain(|at| may_be_this && is_late(*at));
        }
        let is_by_others = left.as_ref().is_some_and(|left| left.is_by_others);
        let kept = left.into_iter().flat_map(|left| left.overlooked);
        let items = self.items();
        let others = items.found.iter().filter(|(other, _)| *other != key);
        let opened = others.filter(|(_, one)| one.item == item);
        let overlooked = items.overlooked.iter().filter(|one| one.item == item);
        let (proven, overlooked): (Vec<_>, Vec<_>) = overlooked.partition(|one| one.is_proven);
        Reasons {
            window,
            known: opened.filter_map(|(_, one)| one.updated).max(),
            latest: None,
            overlooked: overlooked
                .iter()
                .map(|one| one.updated)
                .chain(kept)
                .collect(),
            is_by_others: is_by_others || !proven.is_empty(),
        }
    }
}

/// What happened to an item, to tell whether that is all that changed it.
pub struct Reasons<'a> {
    window: &'a Window,
    known: Option<Timestamp>,
    latest: Option<Timestamp>,
    overlooked: Vec<Timestamp>,
    is_by_others: bool,
}

impl Reasons<'_> {
    /// Notes that something happened, and says when if that is news.
    pub fn note(&mut self, at: Option<Timestamp>) -> Option<Timestamp> {
        let explains = |at: &Timestamp| {
            self.window.explains(*at) && self.known.is_none_or(|known| *at > known)
        };
        let reason = at.filter(explains);
        self.latest = self.latest.max(reason);
        self.overlooked
            .retain(|updated| !reason.is_some_and(|at| is_alongside(at, *updated)));
        at.filter(|at| self.window.is_new(*at))
    }

    pub fn is_empty(&self) -> bool {
        self.latest.is_none()
    }

    /// Whether the item, last changed then, was changed by something else.
    pub fn leave_open(&self, updated: Timestamp) -> bool {
        self.window.is_new(updated)
            && self.known.is_none_or(|known| updated > known)
            && (self.is_mixed()
                || self
                    .latest
                    .is_none_or(|latest| updated > latest + ALONGSIDE))
    }

    /// Whether others changed the item too, so that the change is not Gate's
    /// alone.
    pub fn is_mixed(&self) -> bool {
        self.is_by_others || !self.overlooked.is_empty()
    }
}

pub trait Source: Send + Sync + 'static {
    fn account(&self) -> &str;

    /// How long to wait between two looks.
    fn pace(&self) -> Duration;

    /// Finds what is new in the window. Without one it is the first look,
    /// which only has to tell the time.
    fn look<'a>(&'a self, window: Option<&'a Window>) -> Task<'a, Result<Look>>;

    /// What the last look found is kept.
    fn is_kept(&self) {}
}

/// Tells the ear that the service is out of reach, however that came.
struct Standing<'a>(&'a dyn Ear);

impl Drop for Standing<'_> {
    fn drop(&mut self) {
        self.0.disconnected();
    }
}

pub async fn listen<S: Source>(source: Arc<S>, ear: Arc<dyn Ear>) {
    loop {
        let Err(why) = keep_looking(source.as_ref(), ear.as_ref()).await;
        eprintln!("akasha-gate: {}: {why}; trying again", source.account());
        tokio::time::sleep(source.pace()).await;
    }
}

async fn keep_looking(source: &dyn Source, ear: &dyn Ear) -> Result<std::convert::Infallible> {
    let mut standing = None;
    loop {
        let known = ear.position()?;
        let window = known.as_deref().map(Window::parse).transpose()?;
        let look = source.look(window.as_ref()).await?;
        ear.changed(look.changes)?;
        if let Some((from, to)) = look.skipped {
            ear.skipped(from, to)?;
        }
        source.is_kept();
        // Only now: what was not kept yet has to be found again after a stop.
        let window = match window {
            Some(window) => Window {
                until: window.until.max(look.now),
                ..window
            },
            None => Window {
                first: look.now,
                until: look.now,
            },
        };
        ear.caught_up(&window.to_string())?;
        if standing.is_none() {
            ear.resumed()?;
            standing = Some(Standing(ear));
        }
        ear.heard();
        tokio::time::sleep(source.pace().max(look.wait)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn a_look_goes_back_a_little_but_never_to_before_the_first() {
        let first: Timestamp = "2026-12-21T09:00:00Z".parse().unwrap();
        let minutes = SignedDuration::from_mins;
        let window = |after| Window {
            first,
            until: first + minutes(after),
        };
        assert!(window(5).is_new(first));
        assert!(!window(5).is_new(first - SignedDuration::from_secs(1)));
        assert!(window(60).is_new(first + minutes(55)));
        assert!(!window(60).is_new(first + minutes(45)));
        assert!(window(60).explains(first + minutes(46)));
        let kept = window(60);
        assert_eq!(Window::parse(&kept.to_string()).unwrap(), kept);
    }

    #[derive(Default)]
    struct Head(Mutex<BTreeMap<String, String>>);

    impl Memory for Head {
        fn keep_key(&self, _name: &str, _key: &str) -> Result<()> {
            Ok(())
        }
        fn recall(&self, item: &str) -> Result<Option<String>> {
            Ok(self.0.lock().unwrap().get(item).cloned())
        }
        fn remember(&self, item: &str, what: &str) -> Result<()> {
            self.0.lock().unwrap().insert(item.into(), what.into());
            Ok(())
        }
        fn forget(&self, item: &str, what: &str) -> Result<()> {
            let mut kept = self.0.lock().unwrap();
            kept.retain(|key, known| key != item || known != what);
            Ok(())
        }
    }

    fn opened() -> Opened {
        Opened::with(Arc::new(Head::default()))
    }

    fn acts(opened: &Opened, updated: Option<Timestamp>, now: Timestamp) {
        assert!(opened.is_about_to_act(ITEM, updated, now, "rest").is_ok());
    }

    const ITEM: &str = "note:1";

    fn second(after: i64) -> Timestamp {
        let start: Timestamp = "2026-12-21T09:00:00Z".parse().unwrap();
        start + SignedDuration::from_secs(after)
    }

    fn window(until: i64) -> Window {
        Window {
            first: second(-10_000),
            until: second(until),
        }
    }

    fn looks(opened: &Opened, until: i64) {
        opened.looks_from(&window(until));
        let mut look = Look::at(second(until));
        opened.hand_over(&mut look, &window(until), &BTreeSet::new());
    }

    fn is_mixed(opened: &Opened) -> bool {
        is_mixed_at(opened, 0)
    }

    fn is_mixed_at(opened: &Opened, until: i64) -> bool {
        opened.reasons(ITEM, "key", None, &window(until)).is_mixed()
    }

    #[test]
    fn what_others_did_right_after_gate_is_not_gates() {
        let opened = opened();
        acts(&opened, Some(second(-9_000)), second(0));
        opened.has_changed(ITEM, Some(second(1)));
        acts(&opened, Some(second(5)), second(6));
        assert!(is_mixed(&opened));
    }

    #[test]
    fn a_look_that_began_before_gate_acted_does_not_forget_how_it_left_the_item() {
        let opened = opened();
        opened.has_left(ITEM, second(0), "before");
        let left = opened.left_before(ITEM, Some(second(5))).unwrap();
        opened.has_left(ITEM, second(10), "after");
        let _ = opened.last_changed(ITEM, &left, "older", Some(second(5)));
        assert_eq!(opened.left(ITEM).unwrap().at, second(10));
    }

    #[test]
    fn how_gate_left_an_item_only_holds_again_where_nothing_was_sent() {
        for (trouble, holds) in [(Trouble::NeverLeft, true), (Trouble::Unclear, false)] {
            let opened = opened();
            opened.has_left(ITEM, second(0), "before");
            acts(&opened, Some(second(0)), second(5));
            assert_eq!(opened.left(ITEM).unwrap().state, None);
            assert!(opened.came_to::<()>(ITEM, Err(trouble)).is_err());
            assert_eq!(opened.left(ITEM).unwrap().state.is_some(), holds);
        }
    }

    #[test]
    fn what_somebody_was_seen_to_change_meanwhile_keeps_the_old_state_from_holding_again() {
        let opened = opened();
        opened.has_left(ITEM, second(0), "before");
        let left = opened.left_before(ITEM, Some(second(5))).unwrap();
        acts(&opened, Some(second(0)), second(5));
        let _ = opened.last_changed(ITEM, &left, "theirs", Some(second(5)));
        let refused = opened.came_to::<()>(ITEM, Err(Trouble::NeverLeft));
        assert!(refused.is_err());
        assert_eq!(opened.left(ITEM), None);
    }

    #[test]
    fn what_others_did_is_known_after_a_stop_before_or_after_gate_sent_something() {
        let head = Arc::new(Head::default());
        let opened = Opened::with(head.clone());
        acts(&opened, Some(second(-60)), second(0));
        opened.has_changed(ITEM, Some(second(0)));
        opened.has_left(ITEM, second(0), "left");
        acts(&opened, Some(second(0)), second(5));
        for updated in [second(0), second(6)] {
            let opened = Opened::with(head.clone());
            let window = window(30);
            let reasons = opened.reasons(ITEM, "key", Some(updated), &window);
            assert!(reasons.is_mixed(), "{updated}");
        }
    }

    #[test]
    fn nothing_is_sent_where_what_is_known_cannot_be_kept() {
        #[derive(Default)]
        struct Stubborn(Head, AtomicBool);

        impl Memory for Stubborn {
            fn keep_key(&self, name: &str, key: &str) -> Result<()> {
                self.0.keep_key(name, key)
            }
            fn recall(&self, item: &str) -> Result<Option<String>> {
                self.0.recall(item)
            }
            fn remember(&self, item: &str, what: &str) -> Result<()> {
                match self.1.swap(true, Ordering::Relaxed) {
                    true => self.0.remember(item, what),
                    false => Err(GateError::Storage("full".into())),
                }
            }
            fn forget(&self, item: &str, what: &str) -> Result<()> {
                self.0.forget(item, what)
            }
        }

        let opened = Opened::with(Arc::new(Stubborn::default()));
        let acting = opened.is_about_to_act(ITEM, None, second(5), "rest");
        assert!(matches!(acting, Err(Trouble::NeverLeft)));
        assert!(!opened.is_acting(ITEM));
        // Gate did nothing that somebody's change could be taken for.
        acts(&opened, Some(second(6)), second(40));
        assert!(is_mixed(&opened));
    }

    #[test]
    fn what_was_not_sent_explains_nothing() {
        for (trouble, explains) in [(Trouble::NeverLeft, false), (Trouble::Unclear, true)] {
            let opened = opened();
            acts(&opened, Some(second(-9_000)), second(0));
            assert!(opened.came_to::<()>(ITEM, Err(trouble)).is_err());
            acts(&opened, Some(second(5)), second(40));
            assert_eq!(is_mixed(&opened), !explains);
        }
    }

    #[test]
    fn what_the_service_took_long_for_is_still_gates() {
        let opened = opened();
        acts(&opened, Some(second(-9_000)), second(0));
        opened.has_changed(ITEM, Some(second(25)));
        acts(&opened, Some(second(25)), second(26));
        assert!(!is_mixed(&opened));
    }

    #[test]
    fn what_others_did_is_remembered_as_long_as_it_can_still_arrive() {
        let opened = opened();
        looks(&opened, -600);
        acts(&opened, Some(second(-590)), second(0));
        looks(&opened, 60);
        assert!(is_mixed_at(&opened, 60));
        looks(&opened, 2_000);
        assert!(!is_mixed_at(&opened, 2_000));
    }

    #[test]
    fn a_comment_that_was_known_explains_nothing_that_came_after() {
        let opened = opened();
        let known = Found {
            item: ITEM.into(),
            updated: Some(second(0)),
            ..Found::default()
        };
        opened.keep("known".into(), known);
        acts(&opened, Some(second(5)), second(20));
        let window = window(30);
        let mut reasons = opened.reasons(ITEM, "key", None, &window);
        reasons.note(Some(second(0)));
        assert!(reasons.is_mixed());
    }

    #[test]
    fn what_others_did_while_gate_was_off_is_not_gates() {
        let opened = opened();
        opened.looks_from(&window(-3_600));
        acts(&opened, Some(second(-1_800)), second(0));
        assert!(is_mixed(&opened));
    }

    #[test]
    fn a_comment_explains_no_other_change_before_it() {
        let opened = opened();
        acts(&opened, Some(second(-100)), second(-90));
        opened.has_changed(ITEM, Some(second(-89)));
        acts(&opened, Some(second(-50)), second(-40));
        let window = window(0);
        let mut reasons = opened.reasons(ITEM, "key", None, &window);
        reasons.note(Some(second(-50)));
        assert!(reasons.is_mixed());
    }
}
