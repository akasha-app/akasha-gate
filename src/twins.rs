//! Telling what Gate sent, but got no answer for, from the same thing that the
//! person did themselves.

use crate::rest::Trouble;
use crate::service::Reference;
use jiff::{SignedDuration, Timestamp};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};

/// How far back the person's own are looked for before something is sent. It
/// covers a clock that is wrong by less than that.
const BEFORE: SignedDuration = SignedDuration::from_hours(1);

/// Something by the person that is of the kind that is sent.
pub(crate) struct Twin {
    pub reference: Reference,
    /// Whether it equals what is sent. What does not can be edited until it does.
    pub same: bool,
    pub at: Timestamp,
}

/// Those that were there before something was sent, by its mark.
#[derive(Default)]
pub(crate) struct Twins(Mutex<BTreeMap<String, BTreeSet<String>>>);

impl Twins {
    /// From when on they are to be looked for before something is sent.
    pub fn since() -> Timestamp {
        Timestamp::now() - BEFORE
    }

    /// Notes what is there before something is sent, unless that was too much
    /// to look through.
    pub fn note(
        &self,
        mark: &str,
        twins: Result<Option<Vec<Twin>>, Trouble>,
    ) -> Result<(), Trouble> {
        let twins = match twins {
            Ok(Some(twins)) => twins,
            Ok(None) => return Ok(()),
            Err(Trouble::Refused(why)) => return Err(Trouble::Refused(why)),
            // Nothing has left yet.
            Err(_) => return Err(Trouble::NeverLeft),
        };
        let ids = twins.into_iter().map(|twin| twin.reference.id).collect();
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        known.insert(mark.into(), ids);
        Ok(())
    }

    pub fn forget(&self, mark: &str) {
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        known.remove(mark);
    }

    /// The one that was sent at about that time. Where nobody knows what was
    /// there before, as after a restart, it can be the person's own, however
    /// the times compare: they may write while Gate is about to send.
    pub fn sent(
        &self,
        mark: &str,
        twins: Option<Vec<Twin>>,
        taken: &[String],
        since: Timestamp,
    ) -> Option<Reference> {
        let known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let before = known.get(mark)?;
        let mut twins = twins?.into_iter().filter(|twin| {
            let id = &twin.reference.id;
            twin.same && twin.at >= since && !taken.contains(id) && !before.contains(id)
        });
        twins.next().map(|twin| twin.reference)
    }
}

/// A service may keep other ends of lines than it was given.
pub(crate) fn same_text(one: &Value, other: &Value) -> bool {
    let plain = |text: &Value| {
        let text = text.as_str().unwrap_or_default();
        text.replace("\r\n", "\n").trim_end().to_owned()
    };
    plain(one) == plain(other)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn twin(id: &str, at: Timestamp) -> Twin {
        Twin {
            reference: Reference {
                id: id.into(),
                link: None,
            },
            same: true,
            at,
        }
    }

    #[test]
    fn what_was_there_before_or_can_have_been_is_not_what_was_sent() {
        let sent_at: Timestamp = "2026-12-21T09:00:00Z".parse().unwrap();
        let later = |seconds| sent_at + SignedDuration::from_secs(seconds);
        let twins = Twins::default();
        let found = |after: i64, taken: &[String]| {
            let there = vec![twin("old", sent_at), twin("new", later(after))];
            twins
                .sent("m", Some(there), taken, sent_at)
                .map(|one| one.id)
        };
        assert_eq!(found(1, &[]), None);
        assert_eq!(found(600, &[]), None);
        twins.note("m", Ok(None)).unwrap();
        assert_eq!(found(600, &[]), None);
        twins
            .note("m", Ok(Some(vec![twin("old", sent_at)])))
            .unwrap();
        assert_eq!(found(1, &[]).as_deref(), Some("new"));
        assert_eq!(found(1, &["new".into()]), None);
        assert_eq!(found(-1, &[]), None);
        let draft = Twin {
            same: false,
            ..twin("new", later(1))
        };
        twins.note("m", Ok(Some(vec![draft]))).unwrap();
        assert_eq!(found(1, &[]).as_deref(), Some("old"));
    }
}
