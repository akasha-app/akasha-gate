//! What is new on Slite: every note that was edited is looked at.

use super::blocks::without_names;
use super::{
    Hub, fits, id_of, items, state_of, string, target_below, time, version_at, version_of,
};
use crate::error::Result;
use crate::polling::{Found, Look, Source, Window};
use crate::rest::Trouble;
use crate::service::{Change, Target, Task};
use jiff::{SignedDuration, Timestamp};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// How many pages of notes one look takes.
const NOTES: usize = 6;
/// How many pages of 100 hits it takes to learn where they lie.
const HITS: usize = 5;
/// How long the search is given to learn of an edition. A look goes back
/// further than that.
const INDEXED: SignedDuration = SignedDuration::from_mins(5);

impl Source for Hub {
    fn account(&self) -> &str {
        &self.account
    }

    fn pace(&self) -> Duration {
        self.pace
    }

    fn look<'a>(&'a self, window: Option<&'a Window>) -> Task<'a, Result<Look>> {
        Box::pin(async move {
            let mut look = Look::at(self.rest.get(&["me"], &[]).await?.now());
            let Some(window) = window else {
                return Ok(look);
            };
            self.opened.looks_from(window);
            let (mut notes, more) = self.notes(None, window.since(), NOTES).await?;
            if more {
                let oldest = notes.last().and_then(|one| time(&one["lastEditedAt"]));
                look.skip(oldest.and_then(|oldest| window.missing_before(oldest)));
            }
            notes.retain(|note| {
                time(&note["lastEditedAt"]).is_some_and(|edited| window.is_new(edited))
            });
            let is_known = |note: &Value| self.opened.knows(&version_of(note));
            let hits = match notes.iter().all(is_known) {
                true => BTreeMap::new(),
                false => self.edited(window).await?,
            };
            let mut seen = BTreeSet::new();
            for note in &notes {
                let key = version_of(note);
                if !self.opened.knows(&key) {
                    let item = id_of(note);
                    if self.opened.is_acting(&item) {
                        continue;
                    }
                    let above = hits.get(&id_of(note)).and_then(|hit| fits(note, hit));
                    let target = match above {
                        Some(above) => target_below(note, &above, false),
                        None if is_fresh(note, look.now) => continue,
                        None => match self.target_of(note).await {
                            Ok(target) => target,
                            Err(Trouble::Unclear) if !self.opened.gives_up_on(&key) => {
                                return Err(Trouble::Unclear.into());
                            }
                            Err(Trouble::Unclear | Trouble::Refused(_)) => {
                                target_below(note, &[], true)
                            }
                            Err(trouble) => return Err(trouble.into()),
                        },
                    };
                    let Some(found) = self.open_note(note, target, window, &key, look.now).await?
                    else {
                        continue;
                    };
                    // The next look tells what came of it.
                    if self.opened.is_acting(&item) {
                        continue;
                    }
                    self.opened.keep(key.clone(), found);
                }
                seen.insert(key);
            }
            self.opened.hand_over(&mut look, window, &seen);
            Ok(look)
        })
    }

    fn is_kept(&self) {
        self.opened.is_kept();
    }
}

fn is_fresh(note: &Value, now: Timestamp) -> bool {
    time(&note["lastEditedAt"]).is_some_and(|edited| edited > now - INDEXED)
}

impl Hub {
    /// What the search knows of the notes edited in the window.
    async fn edited(&self, window: &Window) -> Result<BTreeMap<String, Value>, Trouble> {
        let after = (window.since() - SignedDuration::from_secs(1)).to_string();
        let mut hits = BTreeMap::new();
        for page in 0..HITS {
            let number = page.to_string();
            let query = [
                ("lastEditedAfter", after.as_str()),
                ("includeArchived", "true"),
                ("hitsPerPage", "100"),
                ("page", &number),
            ];
            let found = self.rest.get(&["search-notes"], &query).await?.body;
            hits.extend(items(&found["hits"]).map(|hit| (id_of(hit), hit.clone())));
            if page as u64 + 1 >= found["nbPages"].as_u64().unwrap_or_default() {
                break;
            }
        }
        Ok(hits)
    }

    /// When a note was last edited, which Slite may say was updated since.
    async fn last_edited(&self, note: &Value, key: &str) -> Result<Option<Timestamp>, Trouble> {
        let updated = time(&note["lastEditedAt"]);
        let item = id_of(note);
        let Some(left) = self.opened.left_before(&item, updated) else {
            return Ok(updated);
        };
        match self.note(&string(&note["id"])).await {
            Ok(whole) => {
                let there = time(&whole["lastEditedAt"]).max(updated);
                let state = state_of(&whole);
                let changed = self.opened.last_changed(&item, &left, &state, there)?;
                // The next look tells of what came after this one listed it.
                Ok(match there > updated {
                    true if left.is_known() => Some(left.at()),
                    true => updated,
                    false => changed,
                })
            }
            Err(Trouble::Refused(_)) => Ok(updated),
            Err(Trouble::Unclear) if self.opened.gives_up_on(key) => Ok(updated),
            Err(trouble) => Err(trouble),
        }
    }

    async fn open_note(
        &self,
        note: &Value,
        mut target: Target,
        window: &Window,
        key: &str,
        now: Timestamp,
    ) -> Result<Option<Found>> {
        let updated = self.last_edited(note, key).await?;
        let mut item = self.item(note);
        let mut reasons = self.opened.reasons(&item.id, key, updated, window);
        let created = reasons.note(time(&note["createdAt"]));
        let mut text = String::new();
        if created.is_some() {
            let looked = async {
                let whole = self.note(&string(&note["id"])).await?;
                let target = self.target_of(&whole).await?;
                Ok((whole, target))
            };
            match looked.await {
                Ok((whole, lies)) => {
                    // The texts and the place are of one moment: it can be
                    // moved out of sight or into it, and changed then.
                    target = lies;
                    item = self.item(&whole);
                    if target.unsure && is_fresh(&whole, now) {
                        return Ok(None);
                    }
                    text = without_names(&string(&whole["content"]));
                }
                // It is gone meanwhile, or too large.
                Err(Trouble::Refused(_)) => {}
                Err(Trouble::Unclear) if self.opened.gives_up_on(key) => {}
                Err(trouble) => return Err(trouble.into()),
            }
        }
        let change = |id: String, at, what: &str| Change {
            id,
            at,
            what: what.into(),
            item: item.clone(),
            target: target.clone(),
            user: None,
            user_name: None,
            by: None,
            text: String::new(),
            link: item.link.clone(),
            for_person: false,
            reason: None,
            own: None,
        };
        let mut changes = Vec::new();
        if let Some(at) = created {
            changes.push(Change {
                text,
                own: Some(item.id.clone()),
                ..change(format!("{}:created", item.id), at, "created")
            });
        }
        if let Some(at) = updated.filter(|at| reasons.leave_open(*at)) {
            let id = format!("{}:changed@{at}", item.id);
            changes.push(Change {
                own: (!reasons.is_mixed()).then(|| version_at(&item.id, updated)),
                ..change(id, at, "changed")
            });
        }
        Ok(Some(Found {
            item: item.id.clone(),
            updated,
            changes,
            cut_short: false,
            unsettled: false,
        }))
    }
}
