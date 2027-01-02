//! The key an account is used with, which is renewed where the service gives
//! something to renew it with.

use super::web::Web;
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::renewing::{Door, ENDED, NOT_RENEWED};
use akasha_gate_connector::rest::Trouble;
use akasha_gate_connector::service::{Keys, Task, Tool};
use akasha_gate_connector_mcp::{Line, Server};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

/// The one key of an account.
pub const KEY: &str = "token";

/// What the vault keeps under the name of the token: one the person gave
/// alone, or this.
#[derive(Clone, Serialize, Deserialize)]
pub struct Held {
    /// Unset where the server asks for none.
    token: Option<String>,
    renewal: Option<Renewal>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Renewal {
    ends: Option<Timestamp>,
    refresh_token: String,
    counter: Counter,
}

/// Where tokens are given out, and as whom Gate asks for them there.
#[derive(Clone, Serialize, Deserialize)]
pub struct Counter {
    pub address: Url,
    /// What the tokens are for.
    pub resource: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    /// Whether the secret goes into the form and not before it.
    pub secret_in_form: bool,
}

impl Counter {
    /// Asks there for something, and says so where the server refuses it.
    pub async fn ask(
        &self,
        web: &Web,
        address: &Url,
        fields: &[(&str, &str)],
    ) -> Result<Value, Trouble> {
        let mut fields = fields.to_vec();
        let mut password = None;
        match &self.client_secret {
            Some(secret) if !self.secret_in_form => {
                let [id, secret] = [&self.client_id, secret].map(|one| encoded(one));
                password = Some(STANDARD.encode(format!("{id}:{secret}")));
            }
            secret => {
                fields.push(("client_id", &self.client_id));
                fields.extend(secret.as_deref().map(|secret| ("client_secret", secret)));
            }
        }
        let came = web.submit(address, &fields, password.as_deref()).await?;
        match (came.status, came.body["error"].as_str()) {
            (200..300, None) => Ok(came.body),
            (429, _) => Err(Trouble::Limited),
            (500.., _) => Err(Trouble::Unclear),
            (_, Some("invalid_grant")) => Err(Trouble::Refused("invalid_grant")),
            (_, Some("invalid_client" | "unauthorized_client")) => {
                Err(Trouble::Refused("invalid_client"))
            }
            (200..300, Some(_)) => Err(Trouble::Refused("refused")),
            (status, _) => Err(Trouble::of(status)),
        }
    }
}

/// As the value of a form.
fn encoded(text: &str) -> String {
    let mut url = Url::parse("http://localhost/").expect("an address");
    url.query_pairs_mut().append_key_only(text);
    url.query().unwrap_or_default().into()
}

impl Held {
    pub fn of(keys: &Keys) -> Result<Self> {
        let kept = keys.get(KEY);
        match kept.starts_with('{') {
            true => serde_json::from_str(kept)
                .map_err(|_| GateError::malformed("the token cannot be read")),
            false => Ok(Self {
                token: Some(kept.into()),
                renewal: None,
            }),
        }
    }

    /// For a server that asks for no key.
    pub fn nothing() -> Self {
        Self {
            token: None,
            renewal: None,
        }
    }

    /// Reads what was given out. What renews it can stay what it was `before`.
    pub fn given(given: &Value, counter: &Counter, before: Option<&str>) -> Result<Self, Trouble> {
        let text = |name: &str| given[name].as_str().filter(|text| !text.is_empty());
        let incomplete = Trouble::Refused("incomplete_answer");
        let is_bearer = |kind: &str| kind.eq_ignore_ascii_case("bearer");
        if !text("token_type").is_none_or(is_bearer) {
            return Err(incomplete);
        }
        let token = text("access_token").ok_or(incomplete)?.to_owned();
        let lasts = given["expires_in"]
            .as_i64()
            .or_else(|| text("expires_in")?.parse().ok());
        let ends = lasts.and_then(|lasts| {
            let lasts = SignedDuration::from_secs(lasts);
            Timestamp::now().saturating_add(lasts).ok()
        });
        let refresh_token = text("refresh_token").or(before);
        Ok(Self {
            token: Some(token),
            renewal: refresh_token.map(|refresh_token| Renewal {
                ends,
                refresh_token: refresh_token.into(),
                counter: counter.clone(),
            }),
        })
    }

    pub fn keys(&self) -> Keys {
        Keys([(KEY.to_owned(), self.written())].into())
    }

    fn written(&self) -> String {
        json!(self).to_string()
    }

    /// Whether taking this back would end what the other is used or renewed with.
    pub fn shares_a_token_with(&self, other: &Self) -> bool {
        let refresh_token = self.refresh_token();
        self.token == other.token
            || refresh_token.is_some() && refresh_token == other.refresh_token()
    }

    fn refresh_token(&self) -> Option<&str> {
        Some(&self.renewal.as_ref()?.refresh_token)
    }

    /// What ends all of it when it is taken back.
    pub fn strongest(&self) -> Option<(&'static str, &str)> {
        match &self.renewal {
            Some(renewal) => Some(("refresh_token", &renewal.refresh_token)),
            None => Some(("access_token", self.token.as_deref()?)),
        }
    }
}

/// The way to a server with one key.
pub struct Way {
    address: Url,
    held: Held,
    server: Server,
    web: Web,
}

impl Way {
    pub fn open(address: &Url, held: Held) -> Result<Self> {
        let key = held.token.as_ref().map(|token| format!("Bearer {token}"));
        let headers: Vec<_> = key.iter().map(|key| ("authorization", &**key)).collect();
        Ok(Self {
            server: Server::new(address, &headers)?,
            address: address.clone(),
            web: Web::new(address)?,
            held,
        })
    }

    /// Opens a line to the server, with the tools it has now.
    pub async fn line(&self) -> Result<(Line, Vec<Tool>), Trouble> {
        let line = self.server.open().await?;
        let tools = line.tools().await?;
        Ok((line, tools))
    }

    async fn renew(&self) -> Result<Self, Trouble> {
        let renewal = self.held.renewal.as_ref().ok_or(Trouble::Refused(ENDED))?;
        let counter = &renewal.counter;
        let fields = [
            ("grant_type", "refresh_token"),
            ("refresh_token", renewal.refresh_token.as_str()),
            ("resource", &counter.resource),
        ];
        let given = counter.ask(&self.web, &counter.address, &fields).await;
        let given = given.map_err(|trouble| match trouble {
            Trouble::Refused("invalid_grant" | "invalid_client") => Trouble::Refused(ENDED),
            Trouble::Refused(_) => Trouble::Refused(NOT_RENEWED),
            Trouble::Limited => Trouble::Limited,
            // What it was needed for has not left.
            _ => Trouble::NeverLeft,
        })?;
        Held::given(&given, counter, Some(&renewal.refresh_token))
            .ok()
            .and_then(|held| Self::open(&self.address, held).ok())
            .ok_or(Trouble::Refused(NOT_RENEWED))
    }
}

impl Door for Way {
    fn ends(&self) -> Option<Timestamp> {
        self.held.renewal.as_ref()?.ends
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
