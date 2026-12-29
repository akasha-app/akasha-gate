//! Listening to a service that cannot call Gate: it is asked again and again
//! what is new.

use crate::error::{GateError, Result};
use crate::rest::Trouble;
use crate::service::{Change, Ear, Task};
use jiff::{SignedDuration, Timestamp};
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
#[derive(Default)]
pub struct Opened(Mutex<Items>);

#[derive(Default)]
struct Items {
    found: BTreeMap<String, Found>,
    /// The key the last look failed at, and how often.
    stuck: Option<(String, u32)>,
    /// From when on the last look looked.
    since: Option<Timestamp>,
    done: Vec<Done>,
    overlooked: Vec<Overlooked>,
}

/// Something Gate did at an item itself.
struct Done {
    item: String,
    at: Timestamp,
    /// When the item was last changed after it, if the service said so.
    left: Option<Timestamp>,
}

/// A change by others that no look had come upon when Gate did something there.
struct Overlooked {
    item: String,
    updated: Timestamp,
    /// When Gate did something.
    at: Timestamp,
}

impl Items {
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
    fn items(&self) -> MutexGuard<'_, Items> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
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
    pub fn is_about_to_act(&self, item: &str, updated: Option<Timestamp>, now: Timestamp) {
        let mut items = self.items();
        let since = items.since.unwrap_or(now - LOOK_BACK);
        if let Some(updated) = updated.filter(|at| *at >= since) {
            let mut found = items.found.values();
            let is_seen = found.any(|one| one.item == item && one.updated >= Some(updated));
            if !is_seen && !items.is_by_gate(item, updated) {
                items.overlooked.push(Overlooked {
                    item: item.into(),
                    updated,
                    at: now,
                });
            }
        }
        items.done.push(Done {
            item: item.into(),
            at: now,
            left: None,
        });
    }

    /// Notes when Gate made an item or commented on it, by the service.
    pub fn has_added(&self, item: &str, at: Option<Timestamp>) {
        self.items().done.extend(at.map(|at| Done {
            item: item.into(),
            at,
            left: None,
        }));
    }

    /// Takes back what Gate was about to do where that surely did not happen.
    pub(crate) fn came_to<T>(&self, item: &str, sent: Result<T, Trouble>) -> Result<T, Trouble> {
        if sent
            .as_ref()
            .is_err_and(|trouble| !matches!(trouble, Trouble::Unclear))
        {
            let mut items = self.items();
            let is_it = |one: &Done| one.item == item && one.left.is_none();
            if let Some(last) = items.done.iter().rposition(is_it) {
                items.done.remove(last);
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

    /// Whether what an item came to can only be what Gate did, though no answer
    /// said so. After a restart nothing tells.
    pub fn is_by_gate(&self, item: &str, updated: Option<Timestamp>) -> bool {
        updated.is_some_and(|updated| self.items().is_by_gate(item, updated))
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

    /// Follows why an item changed since it was opened under another key.
    pub fn reasons<'a>(&self, item: &str, key: &str, window: &'a Window) -> Reasons<'a> {
        let items = self.items();
        let others = items.found.iter().filter(|(other, _)| *other != key);
        let opened = others.filter(|(_, one)| one.item == item);
        let overlooked = items.overlooked.iter().filter(|one| one.item == item);
        Reasons {
            window,
            known: opened.filter_map(|(_, one)| one.updated).max(),
            latest: None,
            overlooked: overlooked.map(|one| one.updated).collect(),
        }
    }
}

/// What happened to an item, to tell whether that is all that changed it.
pub struct Reasons<'a> {
    window: &'a Window,
    known: Option<Timestamp>,
    latest: Option<Timestamp>,
    overlooked: Vec<Timestamp>,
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

    /// Whether others changed the item before Gate did, so that the change is
    /// not Gate's alone.
    pub fn is_mixed(&self) -> bool {
        !self.overlooked.is_empty()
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
        opened.reasons(ITEM, "key", &window(0)).is_mixed()
    }

    #[test]
    fn what_others_did_right_after_gate_is_not_gates() {
        let opened = Opened::default();
        opened.is_about_to_act(ITEM, Some(second(-9_000)), second(0));
        opened.has_changed(ITEM, Some(second(1)));
        opened.is_about_to_act(ITEM, Some(second(5)), second(6));
        assert!(is_mixed(&opened));
    }

    #[test]
    fn what_was_not_sent_explains_nothing() {
        for (trouble, explains) in [(Trouble::NeverLeft, false), (Trouble::Unclear, true)] {
            let opened = Opened::default();
            opened.is_about_to_act(ITEM, Some(second(-9_000)), second(0));
            assert!(opened.came_to::<()>(ITEM, Err(trouble)).is_err());
            opened.is_about_to_act(ITEM, Some(second(5)), second(40));
            assert_eq!(is_mixed(&opened), !explains);
        }
    }

    #[test]
    fn what_the_service_took_long_for_is_still_gates() {
        let opened = Opened::default();
        opened.is_about_to_act(ITEM, Some(second(-9_000)), second(0));
        opened.has_changed(ITEM, Some(second(25)));
        opened.is_about_to_act(ITEM, Some(second(25)), second(26));
        assert!(!is_mixed(&opened));
    }

    #[test]
    fn what_others_did_is_remembered_as_long_as_it_can_still_arrive() {
        let opened = Opened::default();
        looks(&opened, -600);
        opened.is_about_to_act(ITEM, Some(second(-590)), second(0));
        looks(&opened, 60);
        assert!(is_mixed(&opened));
        looks(&opened, 2_000);
        assert!(!is_mixed(&opened));
    }

    #[test]
    fn a_comment_that_was_known_explains_nothing_that_came_after() {
        let opened = Opened::default();
        let known = Found {
            item: ITEM.into(),
            updated: Some(second(0)),
            ..Found::default()
        };
        opened.keep("known".into(), known);
        opened.is_about_to_act(ITEM, Some(second(5)), second(20));
        let window = window(30);
        let mut reasons = opened.reasons(ITEM, "key", &window);
        reasons.note(Some(second(0)));
        assert!(reasons.is_mixed());
    }

    #[test]
    fn what_others_did_while_gate_was_off_is_not_gates() {
        let opened = Opened::default();
        opened.looks_from(&window(-3_600));
        opened.is_about_to_act(ITEM, Some(second(-1_800)), second(0));
        assert!(is_mixed(&opened));
    }

    #[test]
    fn a_comment_explains_no_other_change_before_it() {
        let opened = Opened::default();
        opened.is_about_to_act(ITEM, Some(second(-100)), second(-90));
        opened.has_changed(ITEM, Some(second(-89)));
        opened.is_about_to_act(ITEM, Some(second(-50)), second(-40));
        let window = window(0);
        let mut reasons = opened.reasons(ITEM, "key", &window);
        reasons.note(Some(second(-50)));
        assert!(reasons.is_mixed());
    }
}
