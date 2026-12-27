//! Where tasks lie: lists in folders and spaces of a workspace.

use super::{Hub, items, or_unknown, string};
use crate::error::{GateError, Result};
use crate::rest::Trouble;
use crate::service::{Reach, Target};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

/// How long the places are taken for the present ones. It takes a call for
/// every space to look them up, and ClickUp allows 100 calls a minute.
const KEPT: Duration = Duration::from_secs(15 * 60);
/// How soon they are looked up again for one that is not among them.
const SOON: Duration = Duration::from_secs(60);

pub(super) struct Places {
    at: Instant,
    pub all: Vec<Target>,
}

impl Places {
    pub fn get(&self, id: &str) -> Option<&Target> {
        self.all.iter().find(|place| place.id == id)
    }
}

fn place(kind: &str, shown: &Value, name: String, within: &[&str]) -> Target {
    Target {
        id: format!("{kind}:{}", string(&shown["id"])),
        name,
        within: within.iter().map(|id| (*id).to_owned()).collect(),
        unsure: false,
    }
}

pub(super) fn workspace(team: &Value) -> Target {
    place("team", team, string(&team["name"]), &[])
}

impl Hub {
    pub(super) async fn teams(&self) -> Result<Vec<Value>, Trouble> {
        let found = self.rest.get(&["team"], &[]).await?.body;
        Ok(items(&found["teams"]).cloned().collect())
    }

    async fn look_up_places(&self) -> Result<Places, Trouble> {
        let mut all = Vec::new();
        for team in self.teams().await? {
            let top = workspace(&team);
            let path = [string(&team["id"])];
            let path = ["team", &path[0], "space"];
            let spaces = self.rest.get(&path, &[("archived", "false")]).await?.body;
            for shown in items(&spaces["spaces"]) {
                let name = string(&shown["name"]);
                let space = place("space", shown, name.clone(), &[&top.id]);
                let id = string(&shown["id"]);
                let query = [("archived", "false")];
                let lists = self.rest.get(&["space", &id, "list"], &query).await?.body;
                let folders = self.rest.get(&["space", &id, "folder"], &query).await?.body;
                for list in items(&lists["lists"]) {
                    let name = format!("{name}/{}", string(&list["name"]));
                    all.push(place("list", list, name, &[&space.id, &top.id]));
                }
                for shown in items(&folders["folders"]) {
                    let name = format!("{name}/{}", string(&shown["name"]));
                    let folder = place("folder", shown, name.clone(), &[&space.id, &top.id]);
                    for list in items(&shown["lists"]) {
                        let name = format!("{name}/{}", string(&list["name"]));
                        let within = [folder.id.as_str(), &space.id, &top.id];
                        all.push(place("list", list, name, &within));
                    }
                    all.push(folder);
                }
                all.push(space);
            }
            all.push(top);
        }
        Ok(Places {
            at: Instant::now(),
            all,
        })
    }

    pub(super) async fn places(&self) -> Result<Arc<Places>, Trouble> {
        self.places_from(KEPT).await
    }

    /// The places as they are now, to be shown.
    pub(super) async fn places_now(&self) -> Result<Arc<Places>, Trouble> {
        self.places_from(Duration::ZERO).await
    }

    /// The places as they were at most that long ago.
    async fn places_from(&self, kept: Duration) -> Result<Arc<Places>, Trouble> {
        let known = self
            .places
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(known) = known
            && known.at.elapsed() < kept
        {
            return Ok(known);
        }
        let found = Arc::new(self.look_up_places().await?);
        *self.places.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&found));
        Ok(found)
    }

    /// A place by its identity, looked up anew where it is not known.
    async fn place(&self, id: &str) -> Result<Option<Target>, Trouble> {
        for kept in [KEPT, SOON] {
            if let Some(found) = self.places_from(kept).await?.get(id) {
                return Ok(Some(found.clone()));
            }
        }
        Ok(None)
    }

    pub(super) async fn find_target(&self, name: &str) -> Result<Target> {
        let numbered = |kind: &str| {
            name.strip_prefix(kind)
                .and_then(|id| id.strip_prefix(':'))
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
        };
        if numbered("list") {
            return self.list(name).await.map_err(or_unknown);
        }
        if ["folder", "space", "team"].into_iter().any(numbered) {
            return self.place(name).await?.ok_or(GateError::UnknownTarget);
        }
        for kept in [KEPT, SOON] {
            let places = self.places_from(kept).await?;
            let mut found = places.all.iter().filter(|place| place.name == name);
            match (found.next(), found.next()) {
                // It can have moved since.
                (Some(one), None) if one.id.starts_with("list:") => {
                    return self.list(&one.id).await.map_err(or_unknown);
                }
                (Some(one), None) => return Ok(one.clone()),
                (Some(_), Some(_)) => return Err(GateError::UnknownTarget),
                _ => {}
            }
        }
        Err(GateError::UnknownTarget)
    }

    pub(super) async fn show_list(&self, id: &str) -> Result<Value> {
        let id = id.strip_prefix("list:").ok_or(GateError::UnknownTarget)?;
        let found = self.rest.get(&["list", id], &[]).await;
        Ok(found.map_err(or_unknown)?.body)
    }

    pub(super) async fn list(&self, id: &str) -> Result<Target, Trouble> {
        let bare = id.strip_prefix("list:").unwrap_or(id);
        let list = self.rest.get(&["list", bare], &[]).await?.body;
        self.lies_in(&list, &list, None).await
    }

    /// The target for a list, with what it lies in as `shown` tells it, which
    /// is the list itself or one of its tasks.
    async fn lies_in(
        &self,
        list: &Value,
        shown: &Value,
        team: Option<&str>,
    ) -> Result<Target, Trouble> {
        let id = format!("list:{}", string(&list["id"]));
        let folder = Some(&shown["folder"]).filter(|folder| folder["hidden"] != true);
        let folder = folder.and_then(|folder| folder["id"].as_str());
        let space = shown["space"]["id"]
            .as_str()
            .map(|id| format!("space:{id}"));
        let above = match &space {
            Some(space) => self.place(space).await?,
            None => None,
        };
        let team = match team {
            Some(team) => Some(format!("team:{team}")),
            None => above.and_then(|space| space.within.first().cloned()),
        };
        let name = match self.places().await?.get(&id) {
            Some(known) => known.name.clone(),
            None => string(&list["name"]),
        };
        Ok(Target {
            // A list somebody shared does not say what it lies in.
            unsure: space.is_none() || team.is_none(),
            within: folder
                .map(|id| format!("folder:{id}"))
                .into_iter()
                .chain(space)
                .chain(team)
                .collect(),
            id,
            name,
        })
    }

    /// Where a task lies. It can be shown in more lists than its own, and a
    /// rule for any of them holds for it.
    pub(super) async fn target_of(&self, task: &Value) -> Result<Target, Trouble> {
        self.target_among(task, &mut BTreeMap::new()).await
    }

    /// The same for one of many tasks. `lists` keeps the further lists they are
    /// shown in, looked up after the tasks were: one that was moved before
    /// would hide a rule.
    pub(super) async fn target_among(
        &self,
        task: &Value,
        lists: &mut BTreeMap<String, Option<Target>>,
    ) -> Result<Target, Trouble> {
        let team = task["team_id"].as_str();
        let mut target = self.lies_in(&task["list"], task, team).await?;
        for list in items(&task["locations"]) {
            let id = format!("list:{}", string(&list["id"]));
            if id == target.id || target.within.contains(&id) {
                continue;
            }
            if !lists.contains_key(&id) {
                let found = match self.list(&id).await {
                    Ok(list) => Some(list),
                    Err(Trouble::Refused(_)) => None,
                    Err(trouble) => return Err(trouble),
                };
                lists.insert(id.clone(), found);
            }
            match &lists[&id] {
                Some(list) => {
                    target.within.extend(list.within.iter().cloned());
                    target.unsure |= list.unsure;
                }
                None => target.unsure = true,
            }
            target.within.push(id);
        }
        Ok(target)
    }

    pub(super) async fn look_up_reach(&self, target: &Target) -> Result<Option<Reach>> {
        let list = self.show_list(&target.id).await?;
        let Some(space) = list["space"]["id"].as_str() else {
            return Ok(None);
        };
        let place = self.place(&format!("space:{space}")).await?;
        let Some(team) = place.and_then(|space| space.within.first().cloned()) else {
            return Ok(None);
        };
        let shown = self.rest.get(&["space", space], &[]).await;
        // Who was let into a private one is not told.
        match shown {
            Ok(shown) if shown.body["private"] == false => {}
            Ok(_) | Err(Trouble::Refused(_)) => return Ok(None),
            Err(trouble) => return Err(trouble.into()),
        }
        let mut reach = Reach {
            kind: "list in a space open to the whole workspace".into(),
            ..Reach::default()
        };
        for one in self.teams().await? {
            if team != format!("team:{}", string(&one["id"])) {
                continue;
            }
            for member in items(&one["members"]) {
                let user = &member["user"];
                if self.is_person(user) {
                    continue;
                }
                let Some(role) = user["role"].as_i64() else {
                    return Ok(None);
                };
                reach.people += 1;
                if role == GUEST {
                    reach.outside += 1;
                }
                reach.members.push(user["id"].to_string());
            }
        }
        Ok(Some(reach))
    }
}

/// The role of somebody from outside the workspace.
const GUEST: i64 = 4;
