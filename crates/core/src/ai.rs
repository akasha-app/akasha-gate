//! The AIs the person lets in, and what each of them is shown.

use crate::names::{AccountId, AiId};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// One tool of one account.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ToolRef {
    pub account: AccountId,
    /// As [`Tool::name`](crate::Tool::name) has it.
    pub tool: String,
}

/// What an AI that asks to be let in says of itself, for the person to decide.
/// Nobody checked any of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// The name it gave itself, which can be anybody's.
    pub calls_itself: Option<String>,
    /// Where the browser is sent with the answer. Whoever is there gets in.
    pub redirect: String,
    /// The scopes it asked for. Gate has only one, `tools`: what the AI is shown
    /// is up to the answer alone.
    pub wants: Vec<String>,
    pub until: Timestamp,
}

/// What the person says to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrantAnswer {
    /// Lets it in and shows it these tools and no other.
    Allow {
        tools: Vec<ToolRef>,
    },
    Refuse,
}

/// An AI the person let in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ai {
    pub id: AiId,
    /// The name it gave itself, which nobody checked.
    pub calls_itself: Option<String>,
    pub redirect: String,
    /// None once it ended.
    pub tools: Vec<ToolRef>,
    pub let_in: Timestamp,
    /// It ends then, unless it comes back before.
    pub until: Timestamp,
    /// Since when it is let in no more. It stays known, so that whoever keeps
    /// something under its id still finds whose that was.
    pub ended: Option<Timestamp>,
}

/// A program that may ask to be let in. Nobody checked who it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Client {
    pub id: String,
    pub name: Option<String>,
    /// Where the browser may be sent with an answer for it.
    pub redirects: Vec<String>,
}

/// What a client asks the person for.
#[derive(Clone)]
pub struct Wish {
    pub client: Client,
    /// One of the client's, which whoever makes the wish has checked.
    pub redirect: String,
    /// Handed back with the answer.
    pub state: Option<String>,
    /// The digest of what the client will prove itself with.
    pub challenge: String,
    pub wants: Vec<String>,
}

/// What the person answered, for the browser to take back.
pub struct Answered {
    pub redirect: String,
    pub state: Option<String>,
    /// Lets the client in once. Nothing where the person refused.
    pub code: Option<String>,
}

/// What an AI proves itself with. Gate keeps only digests of it.
pub struct Passes {
    pub access: String,
    pub access_lasts: SignedDuration,
    pub refresh: String,
}

/// An AI as Gate keeps it. Every secret is there as a digest alone.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct KeptAi {
    pub id: String,
    pub client: Client,
    pub redirect: String,
    pub shown: BTreeSet<ToolRef>,
    pub let_in: Timestamp,
    pub until: Timestamp,
    /// Stays once it was used, so that a second use is noticed.
    pub code: String,
    pub challenge: String,
    /// Nothing until the code was used, nor after the end.
    pub passes: Option<KeptPasses>,
    pub ended: Option<Timestamp>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct KeptPasses {
    pub access: String,
    pub access_until: Timestamp,
    /// The part that is the same in every refresh token the AI ever had, so that
    /// each of the old ones is known without keeping them.
    pub family: String,
    /// The refresh token that is good now, as a whole.
    pub refresh: String,
}

impl KeptAi {
    pub fn is_let_in(&self, now: Timestamp) -> bool {
        self.ended.is_none() && now < self.until
    }

    pub fn is_shown(&self, account: &str, tool: &str) -> bool {
        self.shown
            .iter()
            .any(|one| one.account.as_str() == account && one.tool == tool)
    }

    pub fn is_shown_any_of(&self, account: &str) -> bool {
        self.shown.iter().any(|one| one.account.as_str() == account)
    }

    /// Nothing of what let it in or was shown to it is left.
    pub fn end(&mut self, now: Timestamp) {
        self.shown.clear();
        self.passes = None;
        self.ended = Some(now);
    }
}

impl From<KeptAi> for Ai {
    fn from(ai: KeptAi) -> Self {
        Self {
            id: ai.id.into(),
            calls_itself: ai.client.name,
            redirect: ai.redirect,
            tools: ai.shown.into_iter().collect(),
            let_in: ai.let_in,
            until: ai.until,
            ended: ai.ended,
        }
    }
}
