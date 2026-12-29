//! The person's leave to edit. It comes to an account that has its key: nothing
//! Slite documents lets one of the two do for both.

use super::Slite;
use super::editing::{Addresses, KEY, call, client, json_of, key_of};
use crate::error::{GateError, Result};
use crate::service::{Begun, Guide, Keys, Setup, Task};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;

const SCOPES: &str = "openid email mcp:read mcp:write offline_access";

struct Asking {
    http: reqwest::Client,
    addresses: Addresses,
    /// The address of whom the account belongs to.
    email: String,
    client: String,
    verifier: String,
    back: String,
}

impl Guide for Slite {
    fn keys(&self) -> &'static [&'static str] {
        &[]
    }

    fn adds(&self) -> bool {
        true
    }

    fn check(&self, _keys: &Keys) -> Result<()> {
        Ok(())
    }

    fn begin<'a>(
        &'a self,
        keys: &'a Keys,
        back: &'a str,
        state: &'a str,
    ) -> Task<'a, Result<Begun>> {
        Box::pin(async move {
            let me = self.rest(keys)?.get(&["me"], &[]).await?.body;
            let email = me["email"].as_str().ok_or_else(incomplete)?;
            let http = client()?;
            let asked = json!({
                "client_name": "Akasha Gate", "redirect_uris": [back],
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"], "token_endpoint_auth_method": "none",
                "scope": SCOPES,
            });
            let register = http
                .post(&self.addresses.register)
                .header("content-type", "application/json")
                .body(asked.to_string());
            let made = json_of(call(register).await?).await?;
            let client = made["client_id"].as_str().ok_or_else(incomplete)?;
            let verifier = crate::gate::random() + &crate::gate::random() + &crate::gate::random();
            let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            let link = reqwest::Url::parse_with_params(
                &self.addresses.authorize,
                [
                    ("response_type", "code"),
                    ("client_id", client),
                    ("redirect_uri", back),
                    ("scope", SCOPES),
                    // Without it a server may give nothing that lasts.
                    ("prompt", "consent"),
                    ("state", state),
                    ("code_challenge", &challenge),
                    ("code_challenge_method", "S256"),
                    ("resource", &self.addresses.server),
                ],
            )
            .map_err(|_| GateError::Configuration("the service has no address"))?;
            Ok(Begun {
                link: link.into(),
                setup: Arc::new(Asking {
                    addresses: self.addresses.clone(),
                    email: email.into(),
                    client: client.into(),
                    back: back.into(),
                    verifier,
                    http,
                }),
            })
        })
    }
}

impl Setup for Asking {
    fn finish<'a>(&'a self, code: &'a str) -> Task<'a, Result<(Keys, String)>> {
        Box::pin(async move {
            let asked = [
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", &self.back),
                ("client_id", &self.client),
                ("code_verifier", &self.verifier),
                ("resource", &self.addresses.server),
            ];
            let answer = call(self.http.post(&self.addresses.token).form(&asked)).await?;
            let given = json_of(answer).await?;
            // It comes from Slite itself over an encrypted connection, so that
            // its signature proves nothing more.
            let who = claims(&given["id_token"]).ok_or_else(incomplete)?;
            let is_for_gate = match &who["aud"] {
                Value::Array(all) => all.iter().any(|one| *one == self.client),
                one => *one == self.client,
            };
            if who["iss"] != self.addresses.issuer || !is_for_gate {
                return Err(incomplete());
            }
            let email = who["email"].as_str().ok_or_else(incomplete)?;
            // What is edited would appear in the name of somebody else than
            // what is written.
            if !email.eq_ignore_ascii_case(&self.email) {
                return Err(GateError::refused("another_person"));
            }
            let refresh = given["refresh_token"].as_str().ok_or_else(incomplete)?;
            let key = (KEY.into(), key_of(&self.client, refresh));
            Ok((Keys([key].into()), String::new()))
        })
    }

    /// Slite names no way to take back that a program made itself known. Without
    /// the person's leave that opens nothing.
    fn undo<'a>(&'a self, _connected: &'a [Keys]) -> Task<'a, Result<bool>> {
        Box::pin(async { Ok(false) })
    }
}

fn claims(token: &Value) -> Option<Value> {
    let body = token.as_str()?.split('.').nth(1)?;
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(body).ok()?).ok()
}

fn incomplete() -> GateError {
    GateError::refused("incomplete_answer")
}
