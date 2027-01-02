//! Signing in to an MCP server as the protocol has it: the server says who
//! gives the leave, and Gate asks there as a client that registers by itself
//! or that the person registered.

use super::Described;
use super::access::{Counter, Held, Way};
use super::description::Client;
use super::web::{Came, Web, leads_here, parameter};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::rest::Trouble;
use akasha_gate_connector::service::{Begun, Guide, Keys, Returned, Setup, Task};
use akasha_gate_connector_mcp::{is_here, is_private};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex, PoisonError};
use url::Url;

const PROTECTED: &str = "oauth-protected-resource";

impl Guide for Described {
    fn keys(&self) -> &'static [&'static str] {
        match self.description.as_ref().map(|one| one.client) {
            Some(Client::Own) => &["client_id", "client_secret"],
            _ => &[],
        }
    }

    fn is_for_the_same(&self) -> bool {
        true
    }

    fn check(&self, keys: &Keys) -> Result<()> {
        let is_plain = |key: &String| key.bytes().all(|byte| byte.is_ascii_graphic());
        match keys.0.values().all(is_plain) {
            true => Ok(()),
            false => Err(GateError::malformed(
                "the client_id and the client_secret hold characters they cannot have",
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
            let description = self.description()?;
            let address = &description.address;
            let web = Web::new(address)?;
            let Some(asked) = Asked::find(&web, address).await? else {
                let held = Held::nothing();
                return match Way::open(address, held.clone())?.line().await {
                    Ok(_) => Ok(Begun::Ready(held.keys(), String::new())),
                    Err(Trouble::Refused("unauthorized")) => {
                        Err(GateError::refused("sign_in_unknown"))
                    }
                    Err(trouble) => Err(trouble.into()),
                };
            };
            let giver = Giver::find(&web, address, &asked.giver).await?;
            let counter = match description.client {
                Client::Own => giver.counter(
                    asked.resource.clone(),
                    keys.get("client_id").into(),
                    Some(keys.get("client_secret").into()),
                ),
                Client::Registered => giver.register(&web, asked.resource.clone(), back).await?,
            };
            let verifier = {
                let mut random = [0; 32];
                getrandom::fill(&mut random)
                    .map_err(|_| GateError::Configuration("the system gives no random numbers"))?;
                URL_SAFE_NO_PAD.encode(random)
            };
            let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
            let mut link = giver.leave.clone();
            link.query_pairs_mut().extend_pairs([
                ("response_type", "code"),
                ("client_id", &counter.client_id),
                ("redirect_uri", back),
                ("state", state),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
                ("resource", &counter.resource),
            ]);
            link.query_pairs_mut().extend_pairs(&description.authorize);
            let named = (!description.scopes.is_empty()).then(|| description.scopes.join(" "));
            if let Some(scope) = giver.scope(named.or(asked.scope)) {
                link.query_pairs_mut().append_pair("scope", &scope);
            }
            Ok(Begun::Allow {
                link: link.into(),
                setup: Arc::new(SigningIn {
                    web,
                    giver,
                    counter,
                    back: back.into(),
                    verifier,
                    held: Mutex::default(),
                }),
            })
        })
    }
}

/// What a server says of who may use it.
struct Asked {
    /// What the leave is for.
    resource: String,
    /// Who gives the leave.
    giver: Url,
    scope: Option<String>,
}

impl Asked {
    /// Nothing where the server says nothing of a sign-in.
    async fn find(web: &Web, address: &Url) -> Result<Option<Self>> {
        let wants = web.knock(address).await?.wants.unwrap_or_default();
        let named = parameter(&wants, "resource_metadata");
        let places = match named {
            Some(place) => vec![place.parse().map_err(|_| strange())?],
            None => well_known(address, PROTECTED),
        };
        let Some(said) = first(web, address, &places).await? else {
            return Ok(None);
        };
        let resource = said["resource"].as_str().unwrap_or_default();
        if !lies_in(address, resource) {
            return Err(GateError::refused("resource_differs"));
        }
        let giver = said["authorization_servers"][0].as_str();
        let giver = giver.and_then(|giver| giver.parse().ok());
        Ok(Some(Self {
            resource: resource.into(),
            giver: giver.ok_or_else(strange)?,
            scope: parameter(&wants, "scope").or_else(|| {
                let all: Vec<&str> = texts(&said["scopes_supported"]).collect();
                (!all.is_empty()).then(|| all.join(" "))
            }),
        }))
    }
}

/// Whoever gives the leave, by what they say of themselves.
struct Giver {
    issuer: String,
    /// Whether they say who they are when they send the person back.
    names_itself: bool,
    /// Where the person gives the leave.
    leave: Url,
    tokens: Url,
    registration: Option<Url>,
    revocation: Option<Url>,
    /// How a client may prove itself.
    proofs: Vec<String>,
    gives_offline_access: bool,
}

impl Giver {
    async fn find(web: &Web, address: &Url, giver: &Url) -> Result<Self> {
        let mut places = well_known(giver, "oauth-authorization-server");
        // A part of the address belongs to the one it is asked about.
        if giver.path() != "/" {
            places.truncate(1);
        }
        places.extend(
            well_known(giver, "openid-configuration")
                .into_iter()
                .take(1),
        );
        if giver.path() != "/" {
            let mut below = giver.clone();
            let path = giver.path().trim_end_matches('/');
            below.set_path(&format!("{path}/.well-known/openid-configuration"));
            places.push(below);
        }
        let said = first(web, address, &places).await?.ok_or_else(strange)?;
        let issuer = said["issuer"].as_str().unwrap_or_default();
        if issuer.trim_end_matches('/') != giver.as_str().trim_end_matches('/') {
            return Err(GateError::refused("issuer_differs"));
        }
        if !texts(&said["code_challenge_methods_supported"]).any(|one| one == "S256") {
            return Err(GateError::refused("sign_in_too_weak"));
        }
        let place = |name: &str| {
            let place = said[name].as_str()?.parse().ok()?;
            is_as_safe(&place, address).then_some(place)
        };
        let proofs = texts(&said["token_endpoint_auth_methods_supported"]);
        let mut proofs: Vec<String> = proofs.map(Into::into).collect();
        if proofs.is_empty() {
            proofs.push("client_secret_basic".into());
        }
        Ok(Self {
            issuer: issuer.into(),
            names_itself: said["authorization_response_iss_parameter_supported"] == true,
            leave: place("authorization_endpoint").ok_or_else(strange)?,
            tokens: place("token_endpoint").ok_or_else(strange)?,
            registration: place("registration_endpoint"),
            revocation: place("revocation_endpoint"),
            proofs,
            gives_offline_access: texts(&said["scopes_supported"])
                .any(|one| one == "offline_access"),
        })
    }

    /// Without it some give nothing to renew a token with.
    fn scope(&self, asked: Option<String>) -> Option<String> {
        let has_it = |scope: &String| scope.split(' ').any(|one| one == "offline_access");
        match asked {
            Some(scope) if self.gives_offline_access && !has_it(&scope) => {
                Some(format!("{scope} offline_access"))
            }
            // Where none is named they give what they usually do, which naming
            // this one alone would replace.
            asked => asked,
        }
    }

    fn takes(&self, proof: &str) -> bool {
        self.proofs.iter().any(|one| one == proof)
    }

    fn counter(&self, resource: String, id: String, secret: Option<String>) -> Counter {
        Counter {
            address: self.tokens.clone(),
            resource,
            client_id: id,
            client_secret: secret,
            secret_in_form: !self.takes("client_secret_basic"),
        }
    }

    async fn register(&self, web: &Web, resource: String, back: &str) -> Result<Counter> {
        let needed = || GateError::refused("registration_needed");
        let address = self.registration.as_ref().ok_or_else(needed)?;
        let ways = ["none", "client_secret_basic", "client_secret_post"];
        let proof = ways.into_iter().find(|one| self.takes(one));
        let is_here = Url::parse(back).is_ok_and(|back| is_here(&back));
        let client = json!({
            "client_name": "Akasha Gate",
            "redirect_uris": [back],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": proof.ok_or_else(needed)?,
            "application_type": if is_here { "native" } else { "web" },
        });
        let came = web.post(address, &client).await?;
        let text = |name: &str| came.body[name].as_str().filter(|text| !text.is_empty());
        let id = match (came.status, text("client_id")) {
            (200..300, Some(id)) => id,
            (200..300, None) => return Err(GateError::refused("incomplete_answer")),
            (400..500, _) => return Err(needed()),
            _ => return Err(GateError::ServiceUnreachable),
        };
        let mut counter = self.counter(resource, id.into(), text("client_secret").map(Into::into));
        // It may have decided on another way than it was asked for.
        match text("token_endpoint_auth_method") {
            Some("none") => counter.client_secret = None,
            Some(proof) => counter.secret_in_form = proof == "client_secret_post",
            None => {}
        }
        Ok(counter)
    }
}

struct SigningIn {
    web: Web,
    giver: Giver,
    counter: Counter,
    back: String,
    /// Shows that whoever trades the code is who asked for it.
    verifier: String,
    held: Mutex<Option<Held>>,
}

impl Setup for SigningIn {
    fn finish<'a>(&'a self, returned: &'a Returned) -> Task<'a, Result<(Keys, String)>> {
        Box::pin(async move {
            // Another one could have sent the person here with a code of theirs,
            // or wants the one that is for this one.
            let is_from_them = match &returned.issuer {
                Some(issuer) => *issuer == self.giver.issuer,
                None => !self.giver.names_itself,
            };
            if !is_from_them {
                return Err(GateError::refused("issuer_differs"));
            }
            let fields = [
                ("grant_type", "authorization_code"),
                ("code", returned.code.as_str()),
                ("redirect_uri", &self.back),
                ("code_verifier", &self.verifier),
                ("resource", &self.counter.resource),
            ];
            let given = self
                .counter
                .ask(&self.web, &self.counter.address, &fields)
                .await?;
            let held = Held::given(&given, &self.counter, None)?;
            let keys = held.keys();
            *self.held.lock().unwrap_or_else(PoisonError::into_inner) = Some(held);
            Ok((keys, String::new()))
        })
    }

    fn undo<'a>(&'a self, connected: &'a [Keys]) -> Task<'a, Result<bool>> {
        Box::pin(async move {
            let held = self
                .held
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let (Some(held), Some(address)) = (held, &self.giver.revocation) else {
                return Ok(false);
            };
            let mut others = connected.iter().filter_map(|keys| Held::of(keys).ok());
            if others.any(|other| held.shares_a_token_with(&other)) {
                return Ok(false);
            }
            let Some((kind, token)) = held.strongest() else {
                return Ok(false);
            };
            let fields = [("token", token), ("token_type_hint", kind)];
            self.counter.ask(&self.web, address, &fields).await?;
            Ok(true)
        })
    }
}

/// Whether the address is the one named or lies below it.
fn lies_in(address: &Url, resource: &str) -> bool {
    let Ok(resource) = Url::parse(resource) else {
        return false;
    };
    let whole = resource.path().trim_end_matches('/');
    let below = address.path().strip_prefix(whole);
    resource.origin() == address.origin()
        && below.is_some_and(|below| below.is_empty() || below.starts_with('/'))
}

/// Whether a server may lead there. None that is elsewhere leads to this
/// computer.
fn is_as_safe(place: &Url, address: &Url) -> bool {
    is_private(place) && (leads_here(address) || !leads_here(place))
}

/// Where something is said about an address: with its path, and without.
fn well_known(about: &Url, what: &str) -> Vec<Url> {
    let path = about.path().trim_end_matches('/');
    let mut places = vec![format!("/.well-known/{what}{path}")];
    if !path.is_empty() {
        places.push(format!("/.well-known/{what}"));
    }
    let at = |path: String| {
        let mut place = about.clone();
        place.set_path(&path);
        place.set_query(None);
        place
    };
    places.into_iter().map(at).collect()
}

/// What the first of these places that says something says.
async fn first(web: &Web, address: &Url, places: &[Url]) -> Result<Option<Value>> {
    for place in places {
        if !is_as_safe(place, address) {
            return Err(strange());
        }
        match web.get(place).await? {
            Came {
                status: 200, body, ..
            } if body.is_object() => return Ok(Some(body)),
            Came { status: 500.., .. } => return Err(GateError::ServiceUnreachable),
            _ => {}
        }
    }
    Ok(None)
}

fn texts(list: &Value) -> impl Iterator<Item = &str> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn strange() -> GateError {
    GateError::refused("sign_in_unknown")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        text.parse().unwrap()
    }

    #[test]
    fn a_server_speaks_only_for_what_it_lies_in() {
        let address = url("https://mcp.example/team/mcp");
        for (resource, is_its) in [
            ("https://mcp.example/team/mcp", true),
            ("https://mcp.example/team", true),
            ("https://mcp.example", true),
            ("https://mcp.example/team/m", false),
            ("https://mcp.example/other", false),
            ("https://other.example/team/mcp", false),
            ("http://mcp.example/team/mcp", false),
            ("", false),
        ] {
            assert_eq!(lies_in(&address, resource), is_its, "{resource}");
        }
    }

    #[test]
    fn no_server_elsewhere_leads_to_this_computer_or_past_encryption() {
        let (there, here) = (url("https://mcp.example/"), url("http://localhost:1/"));
        assert!(is_as_safe(&url("https://auth.example/"), &there));
        assert!(!is_as_safe(&url("http://auth.example/"), &there));
        assert!(!is_as_safe(&url("http://localhost:2/"), &there));
        assert!(!is_as_safe(&url("https://127.0.0.1/"), &there));
        assert!(!is_as_safe(&url("https://127.0.0.2/"), &there));
        assert!(!is_as_safe(&url("https://[::ffff:127.0.0.1]/"), &there));
        assert!(is_as_safe(&url("http://localhost:2/"), &here));
        assert!(!is_as_safe(&url("javascript:alert(1)"), &here));
    }
}
