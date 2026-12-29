//! How an AI that is not a run gets in: it registers, the person's browser
//! brings its wish to the page of the program around Gate, and the AI fetches
//! what the person granted.
//!
//! As the Model Context Protocol describes it in its revisions `2025-11-25` and
//! `2026-07-28`, by OAuth 2.1 (draft 13), RFC 8414, RFC 9728, RFC 7591, RFC 8707
//! and RFC 9207. Not offered are client ID metadata documents: Gate would have
//! to fetch an address that somebody without any proof names.

use crate::answer::{failure, foreign, read, refuse};
use crate::{Entrance, Origin};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_core::{
    Ai, AiId, Answered, Client, Confirmed, Grant, GrantAnswer, Passes, ToolRef, Wish,
};
use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HeaderMap, HeaderValue, LOCATION,
    REFERRER_POLICY,
};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use url::{Url, form_urlencoded};

const RESOURCE: &str = "/.well-known/oauth-protected-resource";
const SERVER: &str = "/.well-known/oauth-authorization-server";
const REGISTER: &str = "/oauth/register";
const AUTHORIZE: &str = "/oauth/authorize";
const TOKEN: &str = "/oauth/token";

/// The only scope there is. What an AI is shown is the person's to say, tool by
/// tool, and no client can ask for it in advance.
const SCOPE: &str = "tools";

/// What anybody may hand in without proof is held in memory, so it is short.
const LONGEST: usize = 16 * 1024;
const LONGEST_ADDRESS: usize = 2 * 1024;
const LONGEST_STATE: usize = 4 * 1024;
const LONGEST_NAME: usize = 100;
const MOST_ADDRESSES: usize = 10;

/// Where the browser goes with the person's answer. The address can hold what
/// lets the AI in, so it belongs in the `Location` of an answer and nowhere else.
pub struct Redirect {
    pub to: String,
}

impl std::fmt::Debug for Redirect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Redirect(…)")
    }
}

impl Entrance {
    /// What the AI says of itself that asks to be let in under this id.
    pub fn grant_asked(&self, id: &str) -> Result<Grant> {
        self.gate.grant_asked(id)
    }

    pub fn grant(&self, id: &str, by: Confirmed, say: GrantAnswer) -> Result<Redirect> {
        let Answered {
            redirect,
            state,
            code,
        } = self.gate.grant(id, by, say)?;
        let said = match &code {
            Some(code) => ("code", code.as_str()),
            None => ("error", "access_denied"),
        };
        let to = self.back(&redirect, &[said], state.as_deref())?;
        Ok(Redirect { to })
    }

    pub fn ais(&self) -> Vec<Ai> {
        self.gate.ais()
    }

    pub fn change_ai(&self, id: &AiId, by: Confirmed, tools: Vec<ToolRef>) -> Result<()> {
        self.gate.change_ai(id, by, tools)
    }

    pub fn end_ai(&self, id: &AiId) -> Result<bool> {
        self.gate.end_ai(id)
    }

    /// The address of a client with what it is told.
    fn back(&self, redirect: &str, said: &[(&str, &str)], state: Option<&str>) -> Result<String> {
        let mut to = Url::parse(redirect).map_err(|_| wrong_address())?;
        to.query_pairs_mut()
            .extend_pairs(said)
            .extend_pairs(state.map(|state| ("state", state)))
            .append_pair("iss", self.origin.text());
        Ok(to.into())
    }

    pub(crate) fn granting(&self) -> Router {
        Router::new()
            .route(RESOURCE, get(resource))
            .route(&format!("{RESOURCE}/mcp"), get(resource))
            .route(SERVER, get(server))
            .route(REGISTER, post(register))
            .route(AUTHORIZE, get(authorize))
            .route(TOKEN, post(token))
            .with_state(self.clone())
    }
}

fn wrong_address() -> GateError {
    GateError::malformed(
        "an address to go back to is an https one, or an http one on this computer",
    )
}

/// What a 401 of `/mcp` says, so that an AI finds its way here.
pub(crate) fn challenge(origin: &Origin, had_a_token: bool) -> HeaderValue {
    let origin = origin.text();
    let error = match had_a_token {
        true => ", error=\"invalid_token\"",
        false => "",
    };
    let challenge =
        format!("Bearer resource_metadata=\"{origin}{RESOURCE}/mcp\", scope=\"{SCOPE}\"{error}");
    // An origin is written in ASCII, so there is always a value.
    HeaderValue::from_str(&challenge).unwrap_or(HeaderValue::from_static("Bearer"))
}

fn say(status: StatusCode, what: &Value) -> Response {
    let headers = [
        (CONTENT_TYPE, "application/json"),
        (CACHE_CONTROL, "no-store"),
    ];
    (status, headers, what.to_string()).into_response()
}

/// Refuses in the way of OAuth. What was sent is never repeated.
fn no(error: &'static str, why: &'static str) -> Response {
    let what = json!({ "error": error, "error_description": why });
    say(StatusCode::BAD_REQUEST, &what)
}

/// Tells the person, since nobody else may be told.
fn dead_end(why: &str) -> Response {
    let headers = [
        (CONTENT_TYPE, "text/plain; charset=utf-8"),
        (CACHE_CONTROL, "no-store"),
        (CONTENT_SECURITY_POLICY, "frame-ancestors 'none'"),
    ];
    let words = format!("Akasha Gate cannot let this AI ask: {why}.\nBegin again from the AI.\n");
    (StatusCode::BAD_REQUEST, headers, words).into_response()
}

async fn resource(State(entrance): State<Entrance>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    if !entrance.origin.lets_in(&parts) {
        return refuse(body, foreign()).await;
    }
    let origin = entrance.origin.text();
    say(
        StatusCode::OK,
        &json!({
            "resource": entrance.origin.resource(),
            "authorization_servers": [origin],
            "scopes_supported": [SCOPE],
            "bearer_methods_supported": ["header"],
            "resource_name": "Akasha Gate",
        }),
    )
}

async fn server(State(entrance): State<Entrance>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    if !entrance.origin.lets_in(&parts) {
        return refuse(body, foreign()).await;
    }
    let origin = entrance.origin.text();
    say(
        StatusCode::OK,
        &json!({
            "issuer": origin,
            "authorization_endpoint": format!("{origin}{AUTHORIZE}"),
            "token_endpoint": format!("{origin}{TOKEN}"),
            "registration_endpoint": format!("{origin}{REGISTER}"),
            "scopes_supported": [SCOPE],
            "response_types_supported": ["code"],
            "response_modes_supported": ["query"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "token_endpoint_auth_methods_supported": ["none"],
            "code_challenge_methods_supported": ["S256"],
            "authorization_response_iss_parameter_supported": true,
        }),
    )
}

async fn register(State(entrance): State<Entrance>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    if !entrance.origin.lets_in(&parts) {
        return refuse(body, foreign()).await;
    }
    const WRONG: &str = "invalid_client_metadata";
    if !is_of_kind(&parts.headers, b"application/json") {
        return refuse(body, no(WRONG, "a client registers with JSON")).await;
    }
    let body = match read(body, LONGEST).await {
        Ok(body) => body,
        Err(refused) => return refused,
    };
    let Ok(said) = serde_json::from_slice::<Value>(&body) else {
        return no(WRONG, "it is no JSON");
    };
    let redirects = said["redirect_uris"].as_array().and_then(|all| {
        let all = all.iter().map(|one| one.as_str().map(String::from));
        all.collect::<Option<Vec<_>>>()
    });
    let Some(redirects) = redirects
        .filter(|all| (1..=MOST_ADDRESSES).contains(&all.len()))
        .filter(|all| all.iter().all(|one| is_right_address(one)))
    else {
        return no(
            "invalid_redirect_uri",
            "it takes one to ten addresses, each an https one or an http one on this computer",
        );
    };
    let name = match &said["client_name"] {
        Value::Null => None,
        Value::String(name) if is_right_name(name) => Some(name.clone()),
        _ => return no(WRONG, "a name is one short line of plain text"),
    };
    // Whatever else it wants is not to be had, and the answer says what is.
    let wants = |field: &str, needed: &str| match &said[field] {
        Value::Null => true,
        Value::Array(all) => all.iter().any(|one| one == needed),
        _ => false,
    };
    if !wants("grant_types", "authorization_code") || !wants("response_types", "code") {
        return no(WRONG, "only the grant by an authorization code is offered");
    }
    let client = match entrance.gate.register(name, redirects) {
        Ok(client) => client,
        Err(error) => return failure(&error),
    };
    let mut registered = json!({
        "client_id": client.id,
        "redirect_uris": client.redirects,
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
        "scope": SCOPE,
    });
    if let Some(name) = client.name {
        registered["client_name"] = name.into();
    }
    say(StatusCode::CREATED, &registered)
}

/// A browser comes here from wherever the AI opened it, so only the name of the
/// site is looked at. All it can do is to have the person asked.
async fn authorize(State(entrance): State<Entrance>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    if !entrance.origin.is_meant_by(&parts) {
        return refuse(body, foreign()).await;
    }
    let Some(asked) = parameters(parts.uri.query().unwrap_or_default().as_bytes()) else {
        return dead_end("it said something twice");
    };
    let client = asked.get("client_id").map(|id| entrance.gate.client(id));
    let client = match client {
        Some(Ok(client)) => client,
        None | Some(Err(GateError::UnknownAi)) => {
            return dead_end("it is not registered here, or was too long ago");
        }
        Some(Err(error)) => return failure(&error),
    };
    // Nobody is ever sent to an address that was not registered.
    let redirect = match (asked.get("redirect_uri"), &client.redirects[..]) {
        (Some(named), all) if all.iter().any(|one| is_same_address(one, named)) => named.clone(),
        (None, [only]) => only.clone(),
        _ => return dead_end("it did not register the address it wants the answer at"),
    };
    let state = asked.get("state").cloned();
    let wish = wish(&entrance.origin, client, redirect.clone(), &asked);
    let to = match wish {
        Ok(wish) => match entrance.gate.wish(wish) {
            Ok(id) => entrance.origin.asking(&id),
            Err(error) => return failure(&error),
        },
        // Anybody can register an address. Only one on this computer is gone to
        // before the person was asked: a page elsewhere could pass for Gate's.
        Err((error, _)) if loopback(&redirect).is_some() => {
            let state = state.filter(|state| is_right_state(state));
            entrance.back(&redirect, &[("error", error)], state.as_deref())
        }
        Err((_, why)) => return dead_end(why),
    };
    match to {
        Ok(to) => send_on(&to),
        Err(error) => failure(&error),
    }
}

fn wish(
    origin: &Origin,
    client: Client,
    redirect: String,
    asked: &Parameters,
) -> Result<Wish, (&'static str, &'static str)> {
    let said = |name: &str| asked.get(name).map(String::as_str);
    if said("response_type") != Some("code") {
        return Err(("unsupported_response_type", "it wants no code"));
    }
    let state = asked.get("state").cloned();
    if state.as_deref().is_some_and(|state| !is_right_state(state)) {
        return Err(("invalid_request", "its state is too long or no plain text"));
    }
    let challenge = said("code_challenge").filter(|challenge| {
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_".contains(&byte);
        challenge.len() == 43 && challenge.bytes().all(plain)
    });
    let (Some(challenge), Some("S256")) = (challenge, said("code_challenge_method")) else {
        return Err(("invalid_request", "it has no proof by S256"));
    };
    if !said("resource").is_some_and(|resource| origin.is_resource(resource)) {
        return Err(("invalid_target", "it wants to go somewhere else than Gate"));
    }
    let scope = said("scope").unwrap_or_default();
    let plain = |byte: u8| matches!(byte, 0x20..=0x21 | 0x23..=0x5B | 0x5D..=0x7E);
    if scope.len() > LONGEST_ADDRESS || !scope.bytes().all(plain) {
        return Err(("invalid_scope", "its scope is none"));
    }
    Ok(Wish {
        client,
        redirect,
        state,
        challenge: challenge.into(),
        wants: scope.split_ascii_whitespace().map(Into::into).collect(),
    })
}

async fn token(State(entrance): State<Entrance>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    if !entrance.origin.lets_in(&parts) {
        return refuse(body, foreign()).await;
    }
    if !is_of_kind(&parts.headers, b"application/x-www-form-urlencoded") {
        return refuse(body, no("invalid_request", "it takes a form")).await;
    }
    let body = match read(body, LONGEST).await {
        Ok(body) => body,
        Err(refused) => return refused,
    };
    let Some(asked) = parameters(&body) else {
        return no("invalid_request", "something is said twice");
    };
    let said = |name: &str| asked.get(name).map(String::as_str);
    let Some(client) = said("client_id") else {
        return no("invalid_request", "it needs a client_id");
    };
    if !said("resource").is_some_and(|resource| entrance.origin.is_resource(resource)) {
        return no("invalid_target", "the resource is not the address of Gate");
    }
    let gate = &entrance.gate;
    let passes = match said("grant_type") {
        Some("authorization_code") => {
            let (Some(code), Some(verifier)) = (said("code"), said("code_verifier")) else {
                return no("invalid_request", "it needs a code and a code_verifier");
            };
            gate.redeem_code(client, code, verifier, said("redirect_uri"))
        }
        Some("refresh_token") => {
            let Some(refresh) = said("refresh_token") else {
                return no("invalid_request", "it needs a refresh_token");
            };
            gate.refresh(client, refresh)
        }
        Some(_) => return no("unsupported_grant_type", "it is not offered here"),
        None => return no("invalid_request", "it needs a grant_type"),
    };
    match passes {
        Ok(Passes {
            access,
            access_lasts,
            refresh,
        }) => say(
            StatusCode::OK,
            &json!({
                "access_token": access,
                "token_type": "Bearer",
                "expires_in": access_lasts.as_secs(),
                "refresh_token": refresh,
                "scope": SCOPE,
            }),
        ),
        // Whoever hears this registers again.
        Err(GateError::UnknownAi) => no("invalid_client", "nobody is registered as this"),
        Err(GateError::GrantOver) => no(
            "invalid_grant",
            "it is wrong, was used, took too long or was ended",
        ),
        Err(error) => failure(&error),
    }
}

fn send_on(to: &str) -> Response {
    let headers = [
        (LOCATION, to),
        (CACHE_CONTROL, "no-store"),
        // The address holds what the client said.
        (REFERRER_POLICY, "no-referrer"),
        (CONTENT_SECURITY_POLICY, "frame-ancestors 'none'"),
    ];
    (StatusCode::SEE_OTHER, headers).into_response()
}

fn is_of_kind(headers: &HeaderMap, wanted: &[u8]) -> bool {
    headers.get(CONTENT_TYPE).is_some_and(|kind| {
        let kind = kind.as_bytes().split(|byte| *byte == b';').next();
        kind.is_some_and(|kind| kind.trim_ascii().eq_ignore_ascii_case(wanted))
    })
}

type Parameters = BTreeMap<String, String>;

/// What a query or a form says. Nothing where it says something twice: nobody
/// knows then what was meant. A name without a value is as good as none.
fn parameters(said: &[u8]) -> Option<Parameters> {
    let mut parameters = Parameters::new();
    for (name, value) in form_urlencoded::parse(said).filter(|(_, value)| !value.is_empty()) {
        if parameters.insert(name.into(), value.into()).is_some() {
            return None;
        }
    }
    Some(parameters)
}

fn is_right_state(state: &str) -> bool {
    state.len() <= LONGEST_STATE && state.bytes().all(|byte| matches!(byte, 0x20..=0x7E))
}

/// One line that shows as what it is: signs that turn the direction of writing
/// could make one name look like another.
fn is_right_name(name: &str) -> bool {
    let turns = |c: char| matches!(c, '\u{61C}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}');
    !name.trim().is_empty()
        && name.chars().count() <= LONGEST_NAME
        && !name.chars().any(|c| c.is_control() || turns(c))
}

fn is_right_address(address: &str) -> bool {
    address.len() <= LONGEST_ADDRESS
        && address
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !b"\\#".contains(&byte))
        && Url::parse(address).is_ok_and(|url| {
            let safe = url.scheme() == "https" || loopback(address).is_some();
            safe && url.has_host() && url.username().is_empty() && url.password().is_none()
        })
}

/// Whether the browser may be sent to `asked` for a client that registered
/// `registered`: the same letter by letter, but for the port on this computer,
/// which a program gets anew each time.
fn is_same_address(registered: &str, asked: &str) -> bool {
    let but_for_the_port = || Some(loopback(registered)? == loopback(asked)?);
    registered == asked || but_for_the_port() == Some(true)
}

/// The host and what follows the port in an `http` address on this computer.
fn loopback(address: &str) -> Option<(&str, &str)> {
    let rest = address.strip_prefix("http://")?;
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let host = crate::origin::LOOPBACK
        .into_iter()
        .find(|host| authority.starts_with(host))?;
    let port = &authority[host.len()..];
    let right = port.is_empty()
        || port.strip_prefix(':').is_some_and(|port| {
            port.bytes().all(|byte| byte.is_ascii_digit()) && port.parse::<u16>().is_ok()
        });
    right.then_some((host, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_goes_only_where_the_client_registered_whatever_the_port_on_this_computer() {
        for (registered, asked, same) in [
            ("https://ai.example/cb", "https://ai.example/cb", true),
            ("https://ai.example/cb", "https://ai.example:8443/cb", false),
            ("https://ai.example/cb", "https://ai.example/cb/", false),
            ("https://ai.example/cb", "https://ai.example/cb?a=b", false),
            ("https://ai.example/cb", "https://AI.example/cb", false),
            ("https://ai.example/cb", "http://ai.example/cb", false),
            ("http://127.0.0.1/cb", "http://127.0.0.1:9/cb", true),
            ("http://127.0.0.1:1/cb", "http://127.0.0.1:9/cb", true),
            ("http://[::1]:1/cb", "http://[::1]:9/cb", true),
            ("http://localhost:1/cb", "http://localhost:9/cb", true),
            ("http://localhost:1/cb", "http://127.0.0.1:1/cb", false),
            ("http://localhost:1/cb", "http://localhost:9/other", false),
            ("http://localhost:1/cb", "https://localhost:1/cb", false),
            (
                "http://localhost:1/cb",
                "http://localhost:9@evil.example/cb",
                false,
            ),
            (
                "http://localhost:1/cb",
                "http://localhost.evil.example/cb",
                false,
            ),
            (
                "http://localhost:1/cb",
                "http://localhost:9\\@evil.example/cb",
                false,
            ),
            ("http://localhost:1/cb", "http://localhost:99999/cb", false),
        ] {
            assert_eq!(is_same_address(registered, asked), same, "{asked}");
        }
    }

    #[test]
    fn a_client_registers_only_addresses_nobody_on_the_way_can_read() {
        for right in [
            "https://ai.example/cb",
            "https://ai.example/cb?from=gate",
            "http://localhost:3118/callback",
            "http://127.0.0.1",
            "http://[::1]:7/cb",
        ] {
            assert!(is_right_address(right), "{right}");
        }
        for wrong in [
            "",
            "/cb",
            "http://ai.example/cb",
            "http://localhost.ai.example/cb",
            "http://localhost@ai.example/cb",
            "https://rin@ai.example/cb",
            "https://ai.example/cb#here",
            "https://ai.example/a b",
            "javascript:alert(1)",
            "ai.example.app:/cb",
            "data:text/html,hello",
        ] {
            assert!(!is_right_address(wrong), "{wrong}");
        }
        assert!(!is_right_address(&format!(
            "https://ai.example/{}",
            "x".repeat(4096)
        )));
    }

    #[test]
    fn a_name_is_one_line_that_shows_as_what_it_is() {
        for right in ["Claude Code (studio)", "秘書", "a"] {
            assert!(is_right_name(right), "{right}");
        }
        for wrong in [
            "",
            "  ",
            "a\nb",
            "a\u{202E}b",
            "a\u{200B}b",
            &"a".repeat(101),
        ] {
            assert!(!is_right_name(wrong), "{wrong:?}");
        }
    }
}
