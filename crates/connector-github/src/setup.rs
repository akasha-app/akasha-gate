//! Signing in with an OAuth app the person registered at GitHub.

use super::GitHub;
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::rest::Rest;
use akasha_gate_connector::service::{Begun, Guide, Keys, Setup, Task};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use reqwest::{Method, Url};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex, PoisonError};

struct SigningIn {
    web: Rest,
    /// Speaks as the app instead of the person.
    api: Rest,
    client_id: String,
    client_secret: String,
    back: String,
    /// Shows that whoever trades the code is who asked for it.
    verifier: String,
    token: Mutex<Option<String>>,
}

impl Guide for GitHub {
    fn keys(&self) -> &'static [&'static str] {
        &["client_id", "client_secret"]
    }

    fn check(&self, keys: &Keys) -> Result<()> {
        let client = keys.get("client_id");
        if client.starts_with("Iv") {
            return Err(GateError::malformed(
                "the client_id is one of a GitHub App, which cannot read notifications; \
                 register an OAuth app",
            ));
        }
        for (name, key) in [
            ("client_id", client),
            ("client_secret", keys.get("client_secret")),
        ] {
            if key.is_empty() || !key.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
                return Err(GateError::malformed(format!(
                    "the {name} has to be as GitHub shows it with the OAuth app"
                )));
            }
        }
        Ok(())
    }

    fn begin<'a>(
        &'a self,
        keys: &'a Keys,
        back: &'a str,
        state: &'a str,
    ) -> Task<'a, Result<Begun>> {
        Box::pin(async move {
            let (client_id, client_secret) = (keys.get("client_id"), keys.get("client_secret"));
            let mut random = [0; 32];
            getrandom::fill(&mut random)
                .map_err(|_| GateError::Configuration("the system gives no random numbers"))?;
            let verifier = URL_SAFE_NO_PAD.encode(random);
            let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
            let link = Url::parse_with_params(
                &format!("{}/login/oauth/authorize", self.web),
                [
                    ("client_id", client_id),
                    ("redirect_uri", back),
                    ("scope", "repo"),
                    ("state", state),
                    ("code_challenge", &challenge),
                    ("code_challenge_method", "S256"),
                ],
            )
            .map_err(|_| GateError::Configuration("the service has no address"))?;
            let app = STANDARD.encode(format!("{client_id}:{client_secret}"));
            Ok(Begun {
                link: link.into(),
                setup: Arc::new(SigningIn {
                    web: Rest::new(&self.web, &[("accept", "application/json")])?,
                    api: Rest::new(&self.api, &super::headers(&format!("Basic {app}")))?,
                    client_id: client_id.into(),
                    client_secret: client_secret.into(),
                    back: back.into(),
                    verifier,
                    token: Mutex::default(),
                }),
            })
        })
    }
}

impl Setup for SigningIn {
    fn finish<'a>(&'a self, code: &'a str) -> Task<'a, Result<(Keys, String)>> {
        Box::pin(async move {
            let fields = [
                ("client_id", self.client_id.as_str()),
                ("client_secret", &self.client_secret),
                ("code", code),
                ("redirect_uri", &self.back),
                ("code_verifier", &self.verifier),
            ];
            let path = ["login", "oauth", "access_token"];
            let given = self.web.submit(&path, &fields).await?.body;
            // It is refused with the status of a success.
            if let Some(why) = given["error"].as_str() {
                return Err(GateError::refused(why));
            }
            let token = given["access_token"]
                .as_str()
                .filter(|token| !token.is_empty())
                .ok_or_else(|| GateError::refused("incomplete_answer"))?;
            *self.token.lock().unwrap_or_else(PoisonError::into_inner) = Some(token.into());
            // Renewing it takes the secret of the app, which is not kept.
            if !given["expires_in"].is_null() {
                return Err(GateError::malformed(
                    "the tokens of this app end after some hours, and Gate cannot renew them; \
                     switch off \"Expire user access tokens\" in the app at GitHub and begin again",
                ));
            }
            let keys = [("token".to_owned(), token.to_owned())];
            Ok((Keys(keys.into()), String::new()))
        })
    }

    fn undo<'a>(&'a self, connected: &'a [Keys]) -> Task<'a, Result<bool>> {
        Box::pin(async move {
            let token = {
                let token = self.token.lock().unwrap_or_else(PoisonError::into_inner);
                token.clone()
            };
            // The app is the person's own, so without a token nothing was made.
            let Some(token) = token else {
                return Ok(false);
            };
            if connected.iter().any(|keys| keys.get("token") == token) {
                return Ok(false);
            }
            let path = ["applications", &self.client_id, "token"];
            let body = json!({ "access_token": token });
            self.api.send(Method::DELETE, &path, &body).await?;
            Ok(true)
        })
    }
}
