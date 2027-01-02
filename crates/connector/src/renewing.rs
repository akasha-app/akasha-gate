//! Keys that end after some hours and are renewed before that, or as soon as
//! the service takes them no more.
//!
//! A service can end the keys it renews at once, so what it answers must not be
//! lost: the renewing goes on when nobody waits for it, and what came is in the
//! vault before it is used. When Gate is killed in between, the sign-in is
//! gone, and the person has to sign in again.

use crate::error::GateError;
use crate::rest::Trouble;
use crate::service::{Memory, Task};
use jiff::{SignedDuration, Timestamp};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The trouble of an account the person has to sign in to again.
pub const ENDED: &str = "sign_in_ended";
/// The service did not renew it now, for a reason that can pass.
pub const NOT_RENEWED: &str = "not_renewed";

/// How long after it could not be kept a key is put into the vault again.
const AGAIN: Duration = Duration::from_millis(500);
/// How long before its end a key is renewed. What is under way with it then
/// takes less.
const AHEAD: SignedDuration = SignedDuration::from_mins(5);
/// A key that is not taken so soon after it was renewed is refused for another
/// reason, and renewing it again would not help, unless it has ended already or
/// nobody knows when it does.
const FRESH: Duration = Duration::from_secs(10 * 60);

/// Whether something was refused because of the key alone, and nothing is known
/// of what was asked for.
pub fn is_about_the_key(trouble: &Trouble) -> bool {
    matches!(trouble, Trouble::Refused(why) if ["unauthorized", ENDED, NOT_RENEWED].contains(why))
}

/// The way to a service with one key.
pub trait Door: Send + Sync + Sized + 'static {
    /// When the key ends, where that is known.
    fn ends(&self) -> Option<Timestamp>;

    fn can_be_renewed(&self) -> bool;

    /// What the vault keeps of it: the key with all it takes to renew it. As
    /// one, they are replaced at once.
    fn written(&self) -> String;

    /// Asks for what comes in its place. A refusal as [`ENDED`] is for good.
    fn renewed(&self) -> Task<'_, Result<Self, Trouble>>;
}

/// The door there is now.
pub struct Renewing<D>(Arc<Inner<D>>);

struct Inner<D> {
    /// What the vault calls it.
    key: &'static str,
    memory: Arc<dyn Memory>,
    now: Mutex<Now<D>>,
    renewing: tokio::sync::Mutex<()>,
    /// Whether it cannot be renewed any more.
    has_ended: AtomicBool,
    /// Whether the service did not take the key last. It is asked again all the
    /// same, since nothing says that this stays so.
    is_refused: AtomicBool,
}

struct Now<D> {
    door: Arc<D>,
    renewed: Option<Instant>,
    /// What the vault holds.
    kept: String,
}

impl<D: Door> Renewing<D> {
    /// `kept` is what the vault holds under this name.
    pub fn new(
        key: &'static str,
        door: D,
        kept: impl Into<String>,
        memory: Arc<dyn Memory>,
    ) -> Self {
        Self(Arc::new(Inner {
            key,
            memory,
            now: Mutex::new(Now {
                door: Arc::new(door),
                renewed: None,
                kept: kept.into(),
            }),
            renewing: tokio::sync::Mutex::default(),
            has_ended: AtomicBool::new(false),
            is_refused: AtomicBool::new(false),
        }))
    }

    /// Whether the person has to sign in again, as far as is known.
    pub fn has_ended(&self) -> bool {
        self.0.has_ended.load(Ordering::SeqCst) || self.0.is_refused.load(Ordering::SeqCst)
    }

    /// The door as it is, whether or not it still opens.
    pub fn current(&self) -> Arc<D> {
        Arc::clone(&self.0.now().door)
    }

    /// What to ask again through, where the service did not take the key: then it
    /// did nothing yet.
    pub async fn instead_of(
        &self,
        door: &Arc<D>,
        trouble: Option<&Trouble>,
    ) -> Result<Option<Arc<D>>, Trouble> {
        let is_refused = trouble == Some(&Trouble::Refused("unauthorized"));
        match is_refused && door.can_be_renewed() && !self.0.is_fresh(door) {
            true => self.renew(Arc::clone(door)).await.map(Some),
            false => Ok(None),
        }
    }

    /// Takes from what came whether the service takes the key.
    pub fn note<T>(&self, came: &Result<T, Trouble>) {
        let is_refused = match came {
            Ok(_) => false,
            Err(Trouble::Refused(why)) => *why == "unauthorized",
            Err(_) => return,
        };
        self.0.is_refused.store(is_refused, Ordering::SeqCst);
    }

    /// The door to ask through now.
    pub async fn door(&self) -> Result<Arc<D>, Trouble> {
        if self.0.has_ended.load(Ordering::SeqCst) {
            return Err(Trouble::Refused(ENDED));
        }
        let door = self.current();
        let ends_soon = door
            .ends()
            .is_some_and(|ends| Timestamp::now() + AHEAD >= ends);
        match ends_soon && door.can_be_renewed() && !self.0.is_fresh(&door) {
            true => self.renew(door).await,
            false => Ok(door),
        }
    }

    /// Brings what comes in the place of this one.
    async fn renew(&self, old: Arc<D>) -> Result<Arc<D>, Trouble> {
        let (tell, told) = tokio::sync::oneshot::channel();
        let inner = Arc::clone(&self.0);
        let work = Box::pin(async move {
            let _ = tell.send(inner.renew(&old).await);
            // What the vault holds is worth nothing any more, and a stop waits
            // for this.
            loop {
                let is_over = inner.keep(&mut inner.now());
                if is_over {
                    break;
                }
                tokio::time::sleep(AGAIN).await;
            }
        });
        self.0
            .memory
            .see_through(work)
            .map_err(|_| Trouble::NeverLeft)?;
        told.await.unwrap_or(Err(Trouble::NeverLeft))
    }
}

impl<D: Door> Inner<D> {
    fn now(&self) -> MutexGuard<'_, Now<D>> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_fresh(&self, door: &Arc<D>) -> bool {
        let now = self.now();
        Arc::ptr_eq(&now.door, door)
            && now.renewed.is_some_and(|at| at.elapsed() < FRESH)
            && door.ends().is_some_and(|ends| Timestamp::now() < ends)
    }

    /// Puts the key into the vault, and says whether that is over. It is not
    /// where the vault takes nothing now.
    fn keep(&self, now: &mut Now<D>) -> bool {
        let written = now.door.written();
        if now.kept != written {
            match self.memory.renew(self.key, &now.kept, &written) {
                // Others came in its place, or are to.
                Ok(()) | Err(GateError::UnknownAccount | GateError::NotRunning) => {
                    now.kept = written;
                }
                Err(_) => return false,
            }
        }
        true
    }

    async fn renew(&self, old: &Arc<D>) -> Result<Arc<D>, Trouble> {
        let _alone = self.renewing.lock().await;
        let current = Arc::clone(&self.now().door);
        if !Arc::ptr_eq(&current, old) {
            return Ok(current);
        }
        if self.has_ended.load(Ordering::SeqCst) {
            return Err(Trouble::Refused(ENDED));
        }
        let door = match old.renewed().await {
            Ok(door) => Arc::new(door),
            Err(trouble) => {
                if trouble == Trouble::Refused(ENDED) {
                    self.has_ended.store(true, Ordering::SeqCst);
                }
                return Err(trouble);
            }
        };
        let mut now = self.now();
        now.door = Arc::clone(&door);
        now.renewed = Some(Instant::now());
        self.keep(&mut now);
        Ok(door)
    }
}
