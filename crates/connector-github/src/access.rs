//! The key an account is used with. Where the tokens of the person's app end
//! after some hours, it is renewed before that, or as soon as GitHub takes the
//! token no more.
//!
//! GitHub ends the tokens it renews at once, so what it answers must not be
//! lost: the renewing goes on when nobody waits for it, and what came is in the
//! vault before it is used. When Gate is killed in between, the sign-in is
//! gone, and the person has to sign in again.

use super::GitHub;
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::rest::{Answer, Rest, Trouble};
use akasha_gate_connector::service::{Keys, Memory, Tool};
use akasha_gate_connector_mcp::{Line, Server};
use jiff::{SignedDuration, Timestamp};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The one key of an account.
const KEY: &str = "token";
pub const TRADE: [&str; 3] = ["login", "oauth", "access_token"];
/// The trouble of an account the person has to sign in to again.
pub const ENDED: &str = "sign_in_ended";
/// How long after it could not be kept a token is put into the vault again.
const AGAIN: Duration = Duration::from_millis(500);
/// Where GitHub says what a token may do.
pub const SCOPES: &str = "x-oauth-scopes";
/// The token may not do it.
pub const NOT_IN_SCOPE: &str = "not_in_scope";
/// GitHub did not renew it now, for a reason that can pass.
const NOT_RENEWED: &str = "not_renewed";

/// Whether something was refused because of the key alone, and nothing is known
/// of what was asked for.
pub fn is_about_the_key(trouble: &Trouble) -> bool {
    matches!(trouble, Trouble::Refused(why) if ["unauthorized", ENDED, NOT_RENEWED].contains(why))
}

/// Whether one of these is among what GitHub granted.
pub fn has_any(granted: &str, scopes: &[&str]) -> bool {
    let mut granted = granted.split(',').map(str::trim);
    granted.any(|one| scopes.contains(&one))
}

/// How long before its end a token is renewed. What is under way with it then
/// takes less.
const AHEAD: SignedDuration = SignedDuration::from_mins(5);
/// A token GitHub does not take so soon after it was renewed is refused for
/// another reason, and renewing it again would not help.
const FRESH: Duration = Duration::from_secs(10 * 60);

/// What the vault keeps under the name of the token: the token alone, or with
/// all it takes to renew it. As one key, they are replaced at once.
#[derive(Clone, Serialize, Deserialize)]
pub struct Held {
    pub token: String,
    renewal: Option<Renewal>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Renewal {
    ends: Timestamp,
    refresh_token: String,
    client_id: String,
    client_secret: String,
}

impl Held {
    pub fn of(keys: &Keys) -> Result<Self> {
        let kept = keys.get(KEY);
        match kept.starts_with('{') {
            true => serde_json::from_str(kept)
                .map_err(|_| GateError::malformed("the token cannot be read")),
            false => Ok(Self {
                token: kept.into(),
                renewal: None,
            }),
        }
    }

    /// Reads what GitHub gave the app.
    pub fn given(given: &Value, client_id: &str, client_secret: &str) -> Result<Self, Trouble> {
        let text = |name: &str| {
            let text = given[name].as_str().filter(|text| !text.is_empty());
            text.map(str::to_owned)
                .ok_or(Trouble::Refused("incomplete_answer"))
        };
        let renewal = match &given["expires_in"] {
            Value::Null => None,
            lasts => {
                let lasts = lasts
                    .as_i64()
                    .ok_or(Trouble::Refused("incomplete_answer"))?;
                Some(Renewal {
                    ends: Timestamp::now()
                        .saturating_add(SignedDuration::from_secs(lasts))
                        .map_err(|_| Trouble::Refused("incomplete_answer"))?,
                    refresh_token: text("refresh_token")?,
                    client_id: client_id.into(),
                    client_secret: client_secret.into(),
                })
            }
        };
        Ok(Self {
            token: text("access_token")?,
            renewal,
        })
    }

    pub fn keys(&self) -> Keys {
        Keys([(KEY.to_owned(), self.written())].into())
    }

    fn written(&self) -> String {
        match self.renewal {
            Some(_) => json!(self).to_string(),
            None => self.token.clone(),
        }
    }

    fn ends_soon(&self) -> bool {
        self.renewal
            .as_ref()
            .is_some_and(|renewal| Timestamp::now() + AHEAD >= renewal.ends)
    }
}

/// The ways to GitHub with one token.
struct Door {
    held: Held,
    rest: Rest,
    server: Server,
    renewed: Option<Instant>,
}

impl Door {
    fn open(github: &GitHub, held: Held, renewed: Option<Instant>) -> Result<Self> {
        Ok(Self {
            rest: github.rest(&held.token)?,
            server: github.server(&held.token)?,
            held,
            renewed,
        })
    }

    async fn line(&self) -> Result<(Line, Vec<Tool>), Trouble> {
        let line = self.server.open().await?;
        let tools = line.tools().await?;
        Ok((line, tools))
    }

    fn is_fresh(&self) -> bool {
        self.renewed.is_some_and(|at| at.elapsed() < FRESH)
    }
}

/// What is asked, so that it can be asked again with another token.
enum Ask<'a> {
    For(&'a [&'a str], &'a [(&'a str, &'a str)]),
    Next(&'a str),
    Query(&'a Value),
}

impl Ask<'_> {
    async fn of(&self, rest: &Rest) -> Result<Answer, Trouble> {
        match self {
            Self::For(path, query) => rest.get(path, query).await,
            Self::Next(address) => rest.follow(address).await,
            Self::Query(body) => rest.send(Method::POST, &["graphql"], body).await,
        }
    }
}

pub struct Access(Arc<Inner>);

struct Inner {
    github: GitHub,
    /// Where tokens are given out.
    web: Rest,
    memory: Arc<dyn Memory>,
    now: Mutex<Now>,
    renewing: tokio::sync::Mutex<()>,
    /// Whether it cannot be renewed any more.
    has_ended: AtomicBool,
    /// Whether GitHub did not take the token last. It is asked again all the
    /// same, since nothing says that this stays so.
    is_refused: AtomicBool,
    /// What the token may do, as GitHub said it last with an answer.
    scopes: Mutex<Option<String>>,
}

struct Now {
    door: Arc<Door>,
    /// What the vault holds.
    kept: String,
}

impl Access {
    pub fn open(
        github: &GitHub,
        keys: &Keys,
        scopes: Option<String>,
        memory: Arc<dyn Memory>,
    ) -> Result<Self> {
        let door = Arc::new(Door::open(github, Held::of(keys)?, None)?);
        let kept = keys.get(KEY).to_owned();
        Ok(Self(Arc::new(Inner {
            web: github.trade()?,
            github: github.clone(),
            memory,
            now: Mutex::new(Now { door, kept }),
            renewing: tokio::sync::Mutex::default(),
            has_ended: AtomicBool::new(false),
            is_refused: AtomicBool::new(false),
            scopes: Mutex::new(scopes),
        })))
    }

    /// Whether the person has to sign in again, as far as is known.
    pub fn has_ended(&self) -> bool {
        self.0.has_ended.load(Ordering::SeqCst) || self.0.is_refused.load(Ordering::SeqCst)
    }

    /// Whether the token may do one of these, unless GitHub has not said yet.
    pub fn may(&self, scopes: &[&str]) -> Option<bool> {
        let granted = self.0.scopes();
        let granted = granted.as_ref()?;
        Some(has_any(granted, scopes))
    }

    pub async fn get(&self, path: &[&str], query: &[(&str, &str)]) -> Result<Answer, Trouble> {
        self.asked(Ask::For(path, query)).await
    }

    pub async fn follow(&self, address: &str) -> Result<Answer, Trouble> {
        self.asked(Ask::Next(address)).await
    }

    /// Asks a question over GraphQL. It must not change anything, since it can
    /// be asked twice.
    pub async fn query(&self, query: &str, given: Value) -> Result<Value, Trouble> {
        let body = json!({ "query": query, "variables": given });
        let mut answer = self.asked(Ask::Query(&body)).await?.body;
        // It is refused with the status of a success.
        let kinds = answer["errors"].as_array().into_iter().flatten();
        let kinds = kinds.map(|error| error["type"].as_str().unwrap_or_default());
        let mut kinds = kinds.filter(|kind| {
            // Of some things asked for by their ids, those that are there come
            // beside it.
            !(*kind == "NOT_FOUND" && answer["data"]["nodes"].is_array())
        });
        match kinds.next() {
            None => Ok(answer["data"].take()),
            Some("NOT_FOUND") => Err(Trouble::Refused("not_found")),
            Some("INSUFFICIENT_SCOPES") => Err(Trouble::Refused(NOT_IN_SCOPE)),
            Some("RATE_LIMITED" | "RATE_LIMIT") => Err(Trouble::Limited),
            Some("FORBIDDEN") => Err(Trouble::Refused("forbidden")),
            Some(_) => Err(Trouble::Unclear),
        }
    }

    async fn asked(&self, ask: Ask<'_>) -> Result<Answer, Trouble> {
        let door = self.door().await?;
        let came = ask.of(&door.rest).await;
        let came = match self.instead_of(&door, came.as_ref().err()).await? {
            Some(door) => ask.of(&door.rest).await,
            None => came,
        };
        self.0.note(&came);
        came
    }

    /// Opens a line to the server, with the tools it has now.
    pub async fn line(&self) -> Result<(Line, Vec<Tool>), Trouble> {
        let door = self.door().await?;
        let came = door.line().await;
        match self.instead_of(&door, came.as_ref().err()).await? {
            Some(door) => door.line().await,
            None => came,
        }
    }

    /// Whether another token can have come, or can come, in the place of one.
    pub fn renews(&self) -> bool {
        self.0.door().held.renewal.is_some()
    }

    pub fn path_of(&self, address: &str) -> Option<Vec<String>> {
        self.0.door().rest.path_of(address)
    }

    async fn door(&self) -> Result<Arc<Door>, Trouble> {
        if self.0.has_ended.load(Ordering::SeqCst) {
            return Err(Trouble::Refused(ENDED));
        }
        let door = self.0.door();
        match door.held.ends_soon() && !door.is_fresh() {
            true => self.renew(door).await,
            false => Ok(door),
        }
    }

    /// What to ask again with, where GitHub did not take the token: then it did
    /// nothing yet.
    async fn instead_of(
        &self,
        door: &Arc<Door>,
        trouble: Option<&Trouble>,
    ) -> Result<Option<Arc<Door>>, Trouble> {
        let is_over = trouble == Some(&Trouble::Refused("unauthorized"));
        match is_over && door.held.renewal.is_some() && !door.is_fresh() {
            true => self.renew(Arc::clone(door)).await.map(Some),
            false => Ok(None),
        }
    }

    /// Brings what comes in the place of this one.
    async fn renew(&self, old: Arc<Door>) -> Result<Arc<Door>, Trouble> {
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

impl Inner {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn door(&self) -> Arc<Door> {
        Arc::clone(&self.now().door)
    }

    /// Puts the token into the vault, and says whether that is over. It is not
    /// where the vault takes nothing now.
    fn keep(&self, now: &mut Now) -> bool {
        let written = now.door.held.written();
        if now.kept != written {
            match self.memory.renew(KEY, &now.kept, &written) {
                // Others came in its place, or are to.
                Ok(()) | Err(GateError::UnknownAccount | GateError::NotRunning) => {
                    now.kept = written;
                }
                Err(_) => return false,
            }
        }
        true
    }

    fn scopes(&self) -> MutexGuard<'_, Option<String>> {
        self.scopes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn note(&self, came: &Result<Answer, Trouble>) {
        let scopes = came.as_ref().ok().and_then(|came| came.header(SCOPES));
        if let Some(scopes) = scopes {
            *self.scopes() = Some(scopes.into());
        }
        let is_refused = match came {
            Ok(_) => false,
            Err(Trouble::Refused(why)) => *why == "unauthorized",
            Err(_) => return,
        };
        self.is_refused.store(is_refused, Ordering::SeqCst);
    }

    fn end(&self) -> Trouble {
        self.has_ended.store(true, Ordering::SeqCst);
        Trouble::Refused(ENDED)
    }

    async fn renew(&self, old: &Arc<Door>) -> Result<Arc<Door>, Trouble> {
        let _alone = self.renewing.lock().await;
        let now = self.door();
        if !Arc::ptr_eq(&now, old) {
            return Ok(now);
        }
        let Some(renewal) = old.held.renewal.as_ref() else {
            return Ok(now);
        };
        if self.has_ended.load(Ordering::SeqCst) {
            return Err(Trouble::Refused(ENDED));
        }
        let Renewal {
            client_id,
            client_secret,
            refresh_token,
            ..
        } = renewal;
        let fields = [
            ("client_id", client_id.as_str()),
            ("client_secret", client_secret),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
        ];
        let given = match self.web.submit(&TRADE, &fields).await {
            Ok(given) => given,
            // GitHub knows no such app.
            Err(Trouble::Refused("not_found")) => return Err(self.end()),
            Err(Trouble::Refused(_)) => return Err(Trouble::Refused(NOT_RENEWED)),
            Err(Trouble::Limited) => return Err(Trouble::Limited),
            // What it was needed for has not left.
            Err(_) => return Err(Trouble::NeverLeft),
        };
        // It is refused with the status of a success.
        match given.body["error"].as_str() {
            None => {}
            Some("bad_refresh_token" | "incorrect_client_credentials") => return Err(self.end()),
            Some(_) => return Err(Trouble::Refused(NOT_RENEWED)),
        }
        let held = Held::given(&given.body, client_id, client_secret)
            .map_err(|_| Trouble::Refused(NOT_RENEWED))?;
        let door = Door::open(&self.github, held, Some(Instant::now()));
        let door = Arc::new(door.map_err(|_| Trouble::Refused(NOT_RENEWED))?);
        let mut now = self.now();
        now.door = Arc::clone(&door);
        self.keep(&mut now);
        Ok(door)
    }
}
