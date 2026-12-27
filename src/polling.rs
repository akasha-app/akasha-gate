//! Listening to a service that cannot call Gate: it is asked again and again
//! what is new.

use crate::error::{GateError, Result};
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
        items.found.insert(key, found);
    }

    /// Ends a look that came upon these: adds all that is not kept yet, also
    /// of an item that changed again meanwhile.
    pub fn hand_over(&self, look: &mut Look, window: &Window, keys: &BTreeSet<String>) {
        let mut items = self.items();
        items.stuck = None;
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
        Reasons {
            window,
            known: opened.filter_map(|(_, one)| one.updated).max(),
            latest: None,
        }
    }
}

/// What happened to an item, to tell whether that is all that changed it.
pub struct Reasons<'a> {
    window: &'a Window,
    known: Option<Timestamp>,
    latest: Option<Timestamp>,
}

impl Reasons<'_> {
    /// Notes that something happened, and says when if that is news.
    pub fn note(&mut self, at: Option<Timestamp>) -> Option<Timestamp> {
        let explains = |at: &Timestamp| {
            self.window.explains(*at) && self.known.is_none_or(|known| *at > known)
        };
        self.latest = self.latest.max(at.filter(explains));
        at.filter(|at| self.window.is_new(*at))
    }

    pub fn is_empty(&self) -> bool {
        self.latest.is_none()
    }

    /// Whether the item, last changed then, was changed by something else.
    pub fn leave_open(&self, updated: Timestamp) -> bool {
        self.window.is_new(updated)
            && self.known.is_none_or(|known| updated > known)
            && self
                .latest
                .is_none_or(|latest| updated > latest + ALONGSIDE)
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
}
