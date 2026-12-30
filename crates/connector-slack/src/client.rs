use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::{Keys, Sent};
use serde_json::Value;
use std::time::Duration;

const PATIENCE: Duration = Duration::from_secs(30);

/// Why a call did not succeed, told apart by what may have happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Trouble {
    /// Nothing reached Slack.
    NeverLeft,
    /// Slack takes no more of these for so long, and did not take this one.
    Limited(Duration),
    /// Slack says it did not do it, and why.
    Refused(String),
    /// It may have happened.
    Unclear,
}

impl From<Trouble> for GateError {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::Refused(why) => GateError::ServiceRefused(why),
            _ => GateError::ServiceUnreachable,
        }
    }
}

impl From<Trouble> for Sent {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::Refused(why) => Sent::Failed(why),
            Trouble::NeverLeft | Trouble::Limited(_) => Sent::Failed("not_sent".into()),
            Trouble::Unclear => Sent::Unknown,
        }
    }
}

pub(super) struct Client {
    api: String,
    http: reqwest::Client,
    bot: String,
    app: String,
}

impl Client {
    pub fn new(api: &str, keys: &Keys) -> Result<Self> {
        Ok(Self {
            api: api.into(),
            http: reqwest::Client::builder()
                .timeout(PATIENCE)
                // A key goes to Slack and nowhere Slack might point to.
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| GateError::Configuration("no connection can be made"))?,
            bot: keys.get("bot").into(),
            app: keys.get("app").into(),
        })
    }

    pub async fn call(&self, method: &str, form: &[(&str, &str)]) -> Result<Value, Trouble> {
        Ok(self.send(method, form, Some(&self.bot)).await?.0)
    }

    /// Whom the key belongs to, and what it may do where Slack says so.
    pub async fn who(&self) -> Result<(Value, Option<String>), Trouble> {
        self.send("auth.test", &[], Some(&self.bot)).await
    }

    /// Asks for the address of a new socket.
    pub async fn open_socket(&self) -> Result<String, Trouble> {
        let (opened, _) = self
            .send("apps.connections.open", &[], Some(&self.app))
            .await?;
        let url = opened["url"].as_str().ok_or(Trouble::Unclear)?;
        // What arrives decides what the secretary does, so nobody in between
        // may write into it.
        match url.starts_with("wss://") || self.api.starts_with("http://") {
            true => Ok(url.into()),
            false => Err(Trouble::Refused("insecure_socket".into())),
        }
    }

    pub async fn send(
        &self,
        method: &str,
        form: &[(&str, &str)],
        key: Option<&str>,
    ) -> Result<(Value, Option<String>), Trouble> {
        let mut turns = 0;
        loop {
            let mut call = self.http.post(format!("{}/{method}", self.api));
            if let Some(key) = key {
                call = call.bearer_auth(key);
            }
            let answer = call.form(form).send().await.map_err(|error| {
                match error.is_connect() || error.is_builder() {
                    true => Trouble::NeverLeft,
                    false => Trouble::Unclear,
                }
            })?;
            if answer.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
                let wait = answer
                    .headers()
                    .get("retry-after")
                    .and_then(|wait| wait.to_str().ok()?.parse().ok())
                    .map_or(Duration::from_secs(1), Duration::from_secs);
                turns += 1;
                if turns > 3 || wait > PATIENCE {
                    return Err(Trouble::Limited(wait));
                }
                // Slack did not take it, so sending it again is the first time.
                tokio::time::sleep(wait).await;
                continue;
            }
            if !answer.status().is_success() {
                return Err(Trouble::Unclear);
            }
            let granted = answer
                .headers()
                .get("x-oauth-scopes")
                .and_then(|granted| Some(granted.to_str().ok()?.to_owned()));
            let body = answer.bytes().await.map_err(|_| Trouble::Unclear)?;
            let body: Value = serde_json::from_slice(&body).map_err(|_| Trouble::Unclear)?;
            if body["ok"] == true {
                return Ok((body, granted));
            }
            return Err(match body["error"].as_str() {
                // Slack warns that a part of it may have happened.
                None
                | Some(
                    "internal_error" | "fatal_error" | "request_timeout" | "service_unavailable",
                ) => Trouble::Unclear,
                Some(code) => match GateError::refused(code) {
                    GateError::ServiceRefused(code) => Trouble::Refused(code),
                    _ => Trouble::Unclear,
                },
            });
        }
    }

    /// Follows the pages of a list. One that does not end within `most` pages
    /// is taken as it is when it is asked for one page, and refused otherwise.
    pub async fn pages(
        &self,
        method: &str,
        form: &[(&str, &str)],
        list: &str,
        most: usize,
    ) -> Result<Vec<Value>, Trouble> {
        let mut found = Vec::new();
        let mut cursor = String::new();
        for _ in 0..most {
            let mut form = form.to_vec();
            if !cursor.is_empty() {
                form.push(("cursor", &cursor));
            }
            let mut page = self.call(method, &form).await?;
            if let Value::Array(items) = page[list].take() {
                found.extend(items);
            }
            cursor = page["response_metadata"]["next_cursor"]
                .as_str()
                .unwrap_or_default()
                .into();
            if cursor.is_empty() || most == 1 {
                return Ok(found);
            }
        }
        Err(Trouble::Refused("too_long_a_list".into()))
    }
}
