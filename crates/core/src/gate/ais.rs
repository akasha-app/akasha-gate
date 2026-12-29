//! Letting an AI in: who asks, what the person answers, and what the AI proves
//! itself with from then on.
//!
//! Anybody can register and ask. All of that is held in memory alone, for a
//! while and up to a number, so that nobody fills the disk or the memory
//! without the person's leave.

use super::setting_up::digest;
use super::{Gate, lock};
use crate::ai::{
    Ai, Answered, Client, Grant, GrantAnswer, KeptAi, KeptPasses, Passes, ToolRef, Wish,
};
use crate::call::Caller;
use crate::connecting::Confirmed;
use crate::hash;
use crate::names::AiId;
use crate::offer::Offered;
use crate::request::{Kept, Stage};
use crate::run::{Asker, Who};
use crate::store::{AiBy, Session};
use akasha_gate_connector::error::{GateError, Result};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jiff::{SignedDuration, Timestamp};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

/// How long a client that nobody let in is known.
const CLIENT_LASTS: SignedDuration = SignedDuration::from_mins(15);
/// How long the person has to answer.
const WISH_LASTS: SignedDuration = SignedDuration::from_mins(15);
/// How long the client has to fetch what the person granted.
const CODE_LASTS: SignedDuration = SignedDuration::from_mins(5);
/// How long an AI gets in before it has to prove itself anew.
const ACCESS_LASTS: SignedDuration = SignedDuration::from_hours(1);
/// How long an AI can stay away before the person has to let it in again.
const REFRESH_LASTS: SignedDuration = SignedDuration::from_hours(30 * 24);

/// How many clients nobody let in, and how many wishes, are kept. The oldest
/// go first: whoever floods Gate then has to go on doing so to keep others out.
const MOST_CLIENTS: usize = 256;
const MOST_WISHES: usize = 64;

/// What is held for a while and up to a number.
pub(super) struct Held<T>(Vec<(Timestamp, T)>);

impl<T> Default for Held<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> Held<T> {
    fn put(&mut self, one: T, until: Timestamp, now: Timestamp, most: usize) {
        self.0.retain(|(until, _)| now < *until);
        let beyond = (self.0.len() + 1).saturating_sub(most);
        self.0.drain(..beyond);
        self.0.push((until, one));
    }

    fn find(&self, now: Timestamp, is: impl Fn(&T) -> bool) -> Option<&(Timestamp, T)> {
        self.0.iter().find(|(until, one)| now < *until && is(one))
    }

    fn take(&mut self, now: Timestamp, is: impl Fn(&T) -> bool) -> Option<T> {
        self.0.retain(|(until, _)| now < *until);
        let at = self.0.iter().position(|(_, one)| is(one))?;
        Some(self.0.remove(at).1)
    }
}

pub(super) struct Asked {
    id: [u8; 32],
    wish: Wish,
}

/// What became of something an AI proved itself with. That it was used before
/// has to be written down although the AI gets nothing.
type Proved = std::result::Result<Passes, Option<KeptAi>>;

impl Gate {
    /// Takes note of a client that wants to ask to be let in.
    pub fn register(&self, name: Option<String>, redirects: Vec<String>) -> Result<Client> {
        self.running()?;
        let client = Client {
            id: crate::random::<16>(),
            name,
            redirects,
        };
        self.remember(client.clone());
        Ok(client)
    }

    fn remember(&self, client: Client) {
        let now = self.now();
        lock(&self.0.clients).put(client, now + CLIENT_LASTS, now, MOST_CLIENTS);
    }

    /// The client of this id: one that registered lately, or one the person let
    /// in.
    pub fn client(&self, id: &str) -> Result<Client> {
        self.running()?;
        let now = self.now();
        let held = lock(&self.0.clients)
            .find(now, |client| client.id == id)
            .map(|(_, client)| client.clone());
        if let Some(client) = held {
            return Ok(client);
        }
        let ais = self.0.store.read(|session| session.ais())?;
        ais.into_iter()
            .find(|ai| ai.is_let_in(now) && ai.client.id == id)
            .map(|ai| ai.client)
            .ok_or(GateError::UnknownAi)
    }

    /// Holds a wish until the person answers, and names it.
    pub fn wish(&self, wish: Wish) -> Result<String> {
        self.running()?;
        let id = crate::random::<32>();
        let now = self.now();
        let asked = Asked {
            id: digest(&id),
            wish,
        };
        lock(&self.0.wishes).put(asked, now + WISH_LASTS, now, MOST_WISHES);
        Ok(id)
    }

    /// What the AI says of itself that asks to be let in under this id.
    pub fn grant_asked(&self, id: &str) -> Result<Grant> {
        self.running()?;
        let id = digest(id);
        let wishes = lock(&self.0.wishes);
        let (until, asked) = wishes
            .find(self.now(), |asked| asked.id == id)
            .ok_or(GateError::GrantOver)?;
        Ok(Grant {
            calls_itself: asked.wish.client.name.clone(),
            redirect: asked.wish.redirect.clone(),
            wants: asked.wish.wants.clone(),
            until: *until,
        })
    }

    /// Answers it, once. It goes on waiting where a tool that is to be shown is
    /// not there.
    pub fn grant(&self, id: &str, _by: Confirmed, say: GrantAnswer) -> Result<Answered> {
        self.grant_asked(id)?;
        let shown = match say {
            GrantAnswer::Allow { tools } => Some(self.to_show(tools, &BTreeSet::new())?),
            GrantAnswer::Refuse => None,
        };
        let now = self.now();
        let id = digest(id);
        // Held until the answer is written, so that there is only one, and the
        // wish goes on waiting where it cannot be.
        let mut wishes = lock(&self.0.wishes);
        let (_, asked) = wishes
            .find(now, |asked| asked.id == id)
            .ok_or(GateError::GrantOver)?;
        let wish = asked.wish.clone();
        let Some(shown) = shown else {
            let entry = json!({ "name": wish.client.name });
            self.0
                .store
                .write(|session| session.record(now, "ai_refused", None, &entry))?;
            wishes.take(now, |asked| asked.id == id);
            return Ok(Answered {
                redirect: wish.redirect,
                state: wish.state,
                code: None,
            });
        };
        let code = crate::random::<32>();
        let ai = KeptAi {
            id: crate::random::<10>(),
            client: wish.client,
            redirect: wish.redirect.clone(),
            shown,
            let_in: now,
            until: now + CODE_LASTS,
            code: hash(&code),
            challenge: wish.challenge,
            passes: None,
            ended: None,
        };
        self.0.store.write(|session| {
            check_there(session, &ai.shown, &BTreeSet::new())?;
            session.save_ai(&ai)?;
            let entry = json!({ "ai": ai.id, "name": ai.client.name, "tools": ai.shown });
            session.record(now, "ai_let_in", None, &entry)
        })?;
        wishes.take(now, |asked| asked.id == id);
        Ok(Answered {
            redirect: wish.redirect,
            state: wish.state,
            code: Some(code),
        })
    }

    /// These tools, where each is there or was shown before. An account that
    /// rests has none for now, and what was shown of it can stay.
    fn to_show(
        &self,
        tools: Vec<ToolRef>,
        before: &BTreeSet<ToolRef>,
    ) -> Result<BTreeSet<ToolRef>> {
        for one in &tools {
            if !before.contains(one)
                && !self
                    .tools(&one.account)?
                    .iter()
                    .any(|tool| tool.name == one.tool)
            {
                return Err(GateError::UnknownAction);
            }
        }
        Ok(tools.into_iter().collect())
    }

    /// Lets a client in with the code the browser brought it, once. A second use
    /// ends what came of the first: one of the two was not meant to have it.
    pub fn redeem_code(
        &self,
        client: &str,
        code: &str,
        verifier: &str,
        redirect: Option<&str>,
    ) -> Result<Passes> {
        self.client(client)?;
        let now = self.now();
        self.prove(|session| {
            let Some(ai) = session.ai_by(AiBy::Code, &hash(code))? else {
                return Ok(Err(None));
            };
            let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            let right = ai.client.id == client
                && ai.challenge == challenge
                && redirect.is_none_or(|redirect| redirect == ai.redirect);
            // Whoever has the code and not what proves it theirs must not be
            // able to end what the right one got.
            if !right || !ai.is_let_in(now) {
                return Ok(Err(None));
            }
            if ai.passes.is_some() {
                self.end(session, &ai, Some("code_reused"), now)?;
                return Ok(Err(Some(ai)));
            }
            Ok(Ok(self.pass(session, ai, &crate::random::<32>(), now)?))
        })
    }

    /// Gives an AI new passes for the refresh token it has. An old one ends the
    /// AI: somebody else may have the token that took its place.
    pub fn refresh(&self, client: &str, token: &str) -> Result<Passes> {
        self.client(client)?;
        let now = self.now();
        self.prove(|session| {
            let family = token.split_once('.').map_or("", |(family, _)| family);
            let found = session.ai_by(AiBy::Family, &hash(family))?;
            let Some(ai) = found.filter(|ai| ai.client.id == client && ai.is_let_in(now)) else {
                return Ok(Err(None));
            };
            let current = ai.passes.as_ref().map(|passes| &passes.refresh);
            if current != Some(&hash(token)) {
                self.end(session, &ai, Some("refresh_reused"), now)?;
                return Ok(Err(Some(ai)));
            }
            Ok(Ok(self.pass(session, ai, family, now)?))
        })
    }

    fn prove(&self, proof: impl FnOnce(&Session) -> Result<Proved>) -> Result<Passes> {
        self.0.store.write(proof)?.map_err(|ended| {
            if let Some(ai) = ended {
                self.remember(ai.client);
            }
            GateError::GrantOver
        })
    }

    /// Makes new passes. Those before are good for nothing from then on.
    fn pass(
        &self,
        session: &Session,
        mut ai: KeptAi,
        family: &str,
        now: Timestamp,
    ) -> Result<Passes> {
        let access = crate::random::<32>();
        let refresh = format!("{family}.{}", crate::random::<32>());
        ai.until = now + REFRESH_LASTS;
        ai.passes = Some(KeptPasses {
            access: hash(&access),
            access_until: now + ACCESS_LASTS,
            family: hash(family),
            refresh: hash(&refresh),
        });
        session.save_ai(&ai)?;
        Ok(Passes {
            access,
            access_lasts: ACCESS_LASTS,
            refresh,
        })
    }

    /// The AI a token was made for.
    pub(super) fn ai_of(&self, token: &str) -> Result<Asker> {
        let now = self.now();
        let found = self
            .0
            .store
            .read(|session| session.ai_by(AiBy::Access, &hash(token)))?;
        found
            .filter(|ai| ai.is_let_in(now))
            .filter(|ai| {
                let passes = ai.passes.as_ref();
                passes.is_some_and(|passes| now < passes.access_until)
            })
            .map(|ai| Asker(Who::Ai(ai.id.into())))
            // Nothing tells whose a token was that nobody has.
            .ok_or(GateError::UnknownRun)
    }

    /// The AIs the person ever let in, in the order in which that was.
    pub fn ais(&self) -> Vec<Ai> {
        let now = self.now();
        let kept = self.0.store.read(|session| session.ais());
        let mut ais: Vec<Ai> = kept
            .unwrap_or_default()
            .into_iter()
            .map(|mut ai| {
                // The end of its time may not be noted yet.
                if ai.ended.is_none() && !ai.is_let_in(now) {
                    ai.end(ai.until);
                }
                ai.into()
            })
            .collect();
        ais.sort_by_key(|ai| ai.let_in);
        ais
    }

    /// Shows an AI these tools from now on and no other. What it called for one
    /// it is no longer shown is withdrawn, as far as it is before the hooks.
    pub fn change_ai(&self, id: &AiId, _by: Confirmed, tools: Vec<ToolRef>) -> Result<()> {
        self.running()?;
        let now = self.now();
        let before = self.0.store.read(|session| session.ai(id, now))?.shown;
        let shown = self.to_show(tools, &before)?;
        self.0.store.write(|session| {
            let mut ai = session.ai(id, now)?;
            check_there(session, &shown, &ai.shown)?;
            ai.shown = shown;
            session.save_ai(&ai)?;
            self.withdraw_of(session, id, now, |call| {
                !ai.is_shown(call.account.id.as_str(), &call.tool)
            })?;
            let entry = json!({ "ai": id, "tools": ai.shown });
            session.record(now, "ai_changed", None, &entry)
        })
    }

    /// Ends an AI at once, with what it still has before the hooks. False where
    /// it had ended before.
    pub fn end_ai(&self, id: &AiId) -> Result<bool> {
        self.running()?;
        self.end_where(None, |ai, _| ai.id == id.as_str() && ai.ended.is_none())
    }

    pub(super) fn end_lapsed_ais(&self) -> Result<()> {
        let lapsed = |ai: &KeptAi, now| ai.ended.is_none() && !ai.is_let_in(now);
        self.end_where(Some("lapsed"), lapsed).map(|_| ())
    }

    fn end_where(
        &self,
        why: Option<&str>,
        ends: impl Fn(&KeptAi, Timestamp) -> bool,
    ) -> Result<bool> {
        let now = self.now();
        let find = |session: &Session| {
            let mut ais = session.ais()?;
            ais.retain(|ai| ends(ai, now));
            Ok(ais)
        };
        // Most looks find nothing, and need not write.
        if self.0.store.read(find)?.is_empty() {
            return Ok(false);
        }
        let ended = self.0.store.write(|session| {
            let ais = find(session)?;
            for ai in &ais {
                self.end(session, ai, why, now)?;
            }
            Ok(ais)
        })?;
        let any = !ended.is_empty();
        for ai in ended {
            self.remember(ai.client);
        }
        Ok(any)
    }

    /// Nobody is there any more to go on with what comes of its calls, so none
    /// is begun. Whoever ends it has the client remembered once this is written:
    /// it may ask again at once, under the id it has.
    fn end(&self, session: &Session, ai: &KeptAi, why: Option<&str>, now: Timestamp) -> Result<()> {
        let mut ended = ai.clone();
        ended.end(now.min(ai.until));
        session.save_ai(&ended)?;
        let id = AiId::from(ai.id.as_str());
        self.leave_unattended(session, |call| is_of(call, &id))?;
        self.withdraw_of(session, &id, now, |_| true)?;
        let entry = json!({ "ai": id, "why": why });
        session.record(now, "ai_ended", None, &entry)
    }

    fn withdraw_of(
        &self,
        session: &Session,
        id: &AiId,
        now: Timestamp,
        which: impl Fn(&Kept) -> bool,
    ) -> Result<()> {
        for mut call in session.open_calls()? {
            if call.stage == Stage::Asking && is_of(&call, id) && which(&call) {
                self.change(session, &mut call, Stage::Withdrawn, now)?;
            }
        }
        Ok(())
    }

    /// The tools whoever asks can call, account by account. It is the same until
    /// an account is connected, replaced or removed, or the person shows an AI
    /// something else.
    pub fn offered(&self, asker: &Asker) -> Result<Vec<Offered>> {
        let mut offered = self.all_offered()?;
        if let Who::Ai(id) = &asker.0 {
            let now = self.now();
            let ai = self.0.store.read(|session| session.ai(id, now))?;
            offered.retain(|one| ai.is_shown(one.account_id.as_str(), &one.tool.name));
        }
        Ok(offered)
    }

    /// The accounts whoever asks may know of. An AI knows those it is shown a
    /// tool of.
    pub fn accounts_for(&self, asker: &Asker) -> Result<Vec<crate::Account>> {
        let mut accounts = self.connected();
        if let Who::Ai(id) = &asker.0 {
            let now = self.now();
            let ai = self.0.store.read(|session| session.ai(id, now))?;
            accounts.retain(|account| ai.is_shown_any_of(account.id.as_str()));
        }
        Ok(accounts)
    }
}

impl Asker {
    /// Fails for an AI that is not shown the tool, just as if there were none.
    pub(super) fn check_shown(
        &self,
        session: &Session,
        account: &str,
        tool: &str,
        now: Timestamp,
    ) -> Result<()> {
        let Who::Ai(id) = &self.0 else { return Ok(()) };
        let ai = session.ai(id, now)?;
        let account = session.account(account)?.connection;
        match ai.is_shown(&account, tool) {
            true => Ok(()),
            false if ai.is_shown_any_of(&account) => Err(GateError::UnknownAction),
            false => Err(GateError::UnknownAccount),
        }
    }
}

/// Fails where an account went since its tools were looked at. Whoever took it
/// out could not take it off what was not written yet.
fn check_there(
    session: &Session,
    shown: &BTreeSet<ToolRef>,
    before: &BTreeSet<ToolRef>,
) -> Result<()> {
    let accounts = session.accounts()?;
    let is_there = |one: &ToolRef| {
        let of = |account: &crate::store::Account| account.connection == one.account.as_str();
        before.contains(one) || accounts.iter().any(of)
    };
    match shown.iter().all(is_there) {
        true => Ok(()),
        false => Err(GateError::UnknownAccount),
    }
}

fn is_of(call: &Kept, ai: &AiId) -> bool {
    matches!(&call.caller, Caller::Ai { id, .. } if id == ai)
}
