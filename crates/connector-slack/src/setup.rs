//! Making an app of the person's own for them, from the one token Slack lets
//! them make by hand.
//!
//! Slack is never told that the app keeps no secret (`pkce_enabled`): its
//! documentation says that such an app may not ask for a bot when the browser
//! is sent back to the person's own computer.

use super::client::{Client, Trouble};
use super::{MANIFEST, Slack};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Begun, Guide, Keys, Returned, Setup, Task};
use serde_json::{Value, json};
use std::sync::Arc;

const AUTHORIZE: &str = "https://slack.com/oauth/v2/authorize";

/// What Slack says of a key that opens nothing any more, as when its app was
/// deleted or removed from the workspace.
const DEAD: &[&str] = &["account_inactive", "invalid_auth", "token_revoked"];

struct Making {
    api: String,
    client: Client,
    /// The person's configuration token, which can also remove the app.
    token: String,
    app: String,
    app_key: String,
    client_id: String,
    client_secret: String,
    back: String,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().into()
}

impl Guide for Slack {
    fn keys(&self) -> &'static [&'static str] {
        &["setup"]
    }

    fn check(&self, keys: &Keys) -> Result<()> {
        match keys.get("setup").starts_with("xoxe.") {
            true => Ok(()),
            false => Err(GateError::malformed(
                "the setup token is an app configuration token, which begins with xoxe.",
            )),
        }
    }

    fn begin<'a>(
        &'a self,
        keys: &'a Keys,
        back: &'a str,
        state: &'a str,
    ) -> Task<'a, Result<Begun>> {
        Box::pin(async move {
            let mut definition: Value =
                serde_json::from_str(MANIFEST).expect("the manifest is JSON");
            definition["oauth_config"]["redirect_urls"] = json!([back]);
            let token = keys.get("setup");
            let client = Client::new(&self.api, &Keys::default())?;
            let made = client
                .send(
                    "apps.manifest.create",
                    &[
                        ("manifest", &definition.to_string()),
                        ("generate_app_token", "true"),
                    ],
                    Some(token),
                )
                .await
                .map_err(|trouble| match trouble {
                    // Slack makes about one app a minute, so whoever tries
                    // again meets this and has to know that waiting helps.
                    Trouble::Limited => GateError::refused("ratelimited"),
                    trouble => trouble.into(),
                })?
                .0;
            let making = Making {
                api: self.api.clone(),
                client,
                token: token.into(),
                app: text(&made["app_id"]),
                app_key: text(&made["app_token"]),
                client_id: text(&made["credentials"]["client_id"]),
                client_secret: text(&made["credentials"]["client_secret"]),
                back: back.into(),
            };
            if [
                &making.app,
                &making.app_key,
                &making.client_id,
                &making.client_secret,
            ]
            .iter()
            .any(|part| part.is_empty())
            {
                if !making.app.is_empty() {
                    let _ = making.remove().await;
                }
                return Err(GateError::refused("incomplete_answer"));
            }
            let scopes: Vec<&str> = definition["oauth_config"]["scopes"]["bot"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let link = reqwest::Url::parse_with_params(
                AUTHORIZE,
                [
                    ("client_id", making.client_id.as_str()),
                    ("scope", &scopes.join(",")),
                    ("redirect_uri", back),
                    ("state", state),
                ],
            )
            .expect("the address is one");
            Ok(Begun::Allow {
                link: link.into(),
                setup: Arc::new(making),
            })
        })
    }
}

impl Making {
    async fn remove(&self) -> Result<(), Trouble> {
        self.client
            .send(
                "apps.manifest.delete",
                &[("app_id", &self.app)],
                Some(&self.token),
            )
            .await?;
        Ok(())
    }

    /// Whether an account speaks through this app. The person can have taken
    /// its keys from Slack's own pages and connected it by hand.
    async fn is_used_by(&self, keys: &Keys) -> Result<bool> {
        let client = Client::new(&self.api, keys)?;
        let own = match client.who().await {
            Ok((own, _)) => own,
            Err(Trouble::Refused(why)) if DEAD.contains(&why.as_str()) => return Ok(false),
            Err(trouble) => return Err(trouble.into()),
        };
        let bot = text(&own["bot_id"]);
        let found = client.call("bots.info", &[("bot", &bot)]).await?;
        match found["bot"]["app_id"].as_str() {
            Some(app) => Ok(app == self.app),
            None => Err(GateError::refused("incomplete_answer")),
        }
    }
}

impl Setup for Making {
    fn finish<'a>(&'a self, returned: &'a Returned) -> Task<'a, Result<(Keys, String)>> {
        Box::pin(async move {
            let (given, _) = self
                .client
                .send(
                    "oauth.v2.access",
                    &[
                        ("client_id", &self.client_id),
                        ("client_secret", &self.client_secret),
                        ("code", &returned.code),
                        ("redirect_uri", &self.back),
                    ],
                    None,
                )
                .await?;
            let bot = text(&given["access_token"]);
            let person = text(&given["authed_user"]["id"]);
            if bot.is_empty() || person.is_empty() {
                return Err(GateError::refused("incomplete_answer"));
            }
            let keys = [("bot", bot), ("app", self.app_key.clone())];
            Ok((
                Keys(keys.map(|(name, key)| (name.into(), key)).into()),
                person,
            ))
        })
    }

    fn undo<'a>(&'a self, connected: &'a [Keys]) -> Task<'a, Result<bool>> {
        Box::pin(async move {
            for keys in connected {
                if self.is_used_by(keys).await? {
                    return Ok(false);
                }
            }
            self.remove().await?;
            Ok(true)
        })
    }
}
