//! The key an account is used with, which is renewed where the tokens of the
//! person's app end after some hours.

use super::GitHub;
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::renewing::{Door, ENDED, NOT_RENEWED, Renewing};
use akasha_gate_connector::rest::{Answer, Rest, Trouble};
use akasha_gate_connector::service::{Keys, Memory, Task, Tool};
use akasha_gate_connector_mcp::{Line, Server};
use jiff::{SignedDuration, Timestamp};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, PoisonError};

/// The one key of an account.
const KEY: &str = "token";
pub const TRADE: [&str; 3] = ["login", "oauth", "access_token"];
/// Where GitHub says what a token may do.
pub const SCOPES: &str = "x-oauth-scopes";
/// The token may not do it.
pub const NOT_IN_SCOPE: &str = "not_in_scope";
/// Whether one of these is among what GitHub granted.
pub fn has_any(granted: &str, scopes: &[&str]) -> bool {
    let mut granted = granted.split(',').map(str::trim);
    granted.any(|one| scopes.contains(&one))
}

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
}

/// The ways to GitHub with one token.
struct Ways {
    github: GitHub,
    held: Held,
    rest: Rest,
    server: Server,
}

impl Ways {
    fn open(github: &GitHub, held: Held) -> Result<Self> {
        Ok(Self {
            rest: github.rest(&held.token)?,
            server: github.server(&held.token)?,
            github: github.clone(),
            held,
        })
    }

    async fn line(&self) -> Result<(Line, Vec<Tool>), Trouble> {
        let line = self.server.open().await?;
        let tools = line.tools().await?;
        Ok((line, tools))
    }

    async fn renew(&self) -> Result<Self, Trouble> {
        let renewal = self.held.renewal.as_ref().ok_or(Trouble::Refused(ENDED))?;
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
        let not_now = |_| Trouble::Refused(NOT_RENEWED);
        let web = self.github.trade().map_err(not_now)?;
        let given = match web.submit(&TRADE, &fields).await {
            Ok(given) => given,
            // GitHub knows no such app.
            Err(Trouble::Refused("not_found")) => return Err(Trouble::Refused(ENDED)),
            Err(Trouble::Refused(_)) => return Err(Trouble::Refused(NOT_RENEWED)),
            Err(Trouble::Limited) => return Err(Trouble::Limited),
            // What it was needed for has not left.
            Err(_) => return Err(Trouble::NeverLeft),
        };
        // It is refused with the status of a success.
        match given.body["error"].as_str() {
            None => {}
            Some("bad_refresh_token" | "incorrect_client_credentials") => {
                return Err(Trouble::Refused(ENDED));
            }
            Some(_) => return Err(Trouble::Refused(NOT_RENEWED)),
        }
        let held = Held::given(&given.body, client_id, client_secret)
            .map_err(|_| Trouble::Refused(NOT_RENEWED))?;
        Self::open(&self.github, held).map_err(not_now)
    }
}

impl Door for Ways {
    fn ends(&self) -> Option<Timestamp> {
        self.held.renewal.as_ref().map(|renewal| renewal.ends)
    }

    fn can_be_renewed(&self) -> bool {
        self.held.renewal.is_some()
    }

    fn written(&self) -> String {
        self.held.written()
    }

    fn renewed(&self) -> Task<'_, Result<Self, Trouble>> {
        Box::pin(self.renew())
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

pub struct Access {
    ways: Renewing<Ways>,
    /// What the token may do, as GitHub said it last with an answer.
    scopes: Mutex<Option<String>>,
}

impl Access {
    pub fn open(
        github: &GitHub,
        keys: &Keys,
        scopes: Option<String>,
        memory: Arc<dyn Memory>,
    ) -> Result<Self> {
        let ways = Ways::open(github, Held::of(keys)?)?;
        Ok(Self {
            ways: Renewing::new(KEY, ways, keys.get(KEY), memory),
            scopes: Mutex::new(scopes),
        })
    }

    /// Whether the person has to sign in again, as far as is known.
    pub fn has_ended(&self) -> bool {
        self.ways.has_ended()
    }

    /// Whether the token may do one of these, unless GitHub has not said yet.
    pub fn may(&self, scopes: &[&str]) -> Option<bool> {
        let granted = self.scopes.lock().unwrap_or_else(PoisonError::into_inner);
        Some(has_any(granted.as_ref()?, scopes))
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
        let errors = answer["errors"].as_array().into_iter().flatten();
        let mut kinds = errors.map(|error| error["type"].as_str().unwrap_or_default());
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
        let ways = self.ways.door().await?;
        let came = ask.of(&ways.rest).await;
        let came = match self.ways.instead_of(&ways, came.as_ref().err()).await? {
            Some(ways) => ask.of(&ways.rest).await,
            None => came,
        };
        self.ways.note(&came);
        let scopes = came.as_ref().ok().and_then(|came| came.header(SCOPES));
        if let Some(scopes) = scopes {
            *self.scopes.lock().unwrap_or_else(PoisonError::into_inner) = Some(scopes.into());
        }
        came
    }

    /// Opens a line to the server, with the tools it has now.
    pub async fn line(&self) -> Result<(Line, Vec<Tool>), Trouble> {
        let ways = self.ways.door().await?;
        let came = ways.line().await;
        match self.ways.instead_of(&ways, came.as_ref().err()).await? {
            Some(ways) => ways.line().await,
            None => came,
        }
    }

    /// Whether another token can have come, or can come, in the place of one.
    pub fn renews(&self) -> bool {
        self.ways.current().can_be_renewed()
    }

    pub fn path_of(&self, address: &str) -> Option<Vec<String>> {
        self.ways.current().rest.path_of(address)
    }
}
