//! Asking a server about its sign-in. What it refuses says why in the body.

use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::rest::Trouble;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{ACCEPT, CONTENT_TYPE, WWW_AUTHENTICATE};
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use url::{Host, Url};

const PATIENCE: Duration = Duration::from_secs(30);
/// Far more than anything said about a sign-in takes.
const LARGEST: usize = 1024 * 1024;

#[derive(Clone)]
pub struct Web(Client);

pub struct Came {
    pub status: u16,
    /// Null where it is no JSON.
    pub body: Value,
    /// What the server wants to see before it lets somebody in.
    pub wants: Option<String>,
}

impl Web {
    /// Asks on behalf of the server at this address. One that is elsewhere leads
    /// to nothing on this computer.
    pub fn new(address: &Url) -> Result<Self> {
        let mut client = Client::builder()
            .timeout(PATIENCE)
            .user_agent("akasha-gate")
            // A key goes to the service and nowhere it might point to.
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never());
        if !leads_here(address) {
            let named = address.host_str().unwrap_or_default().into();
            client = client.dns_resolver(Arc::new(Elsewhere { named }));
        }
        Ok(Self(client.build().map_err(|_| {
            GateError::Configuration("no connection can be made")
        })?))
    }

    pub async fn get(&self, url: &Url) -> Result<Came, Trouble> {
        send(self.0.get(url.clone())).await
    }

    /// Knocks at an MCP server without a key.
    pub async fn knock(&self, url: &Url) -> Result<Came, Trouble> {
        let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
        let knocking = self.0.post(url.clone()).body(ping.to_string());
        let listens_for = "application/json, text/event-stream";
        send(
            knocking
                .header(CONTENT_TYPE, "application/json")
                .header(ACCEPT, listens_for),
        )
        .await
    }

    pub async fn post(&self, url: &Url, body: &Value) -> Result<Came, Trouble> {
        let sending = self.0.post(url.clone()).body(body.to_string());
        send(sending.header(CONTENT_TYPE, "application/json")).await
    }

    /// Sends a form, as somebody with a password where one is given.
    pub async fn submit(
        &self,
        url: &Url,
        fields: &[(&str, &str)],
        password: Option<&str>,
    ) -> Result<Came, Trouble> {
        let mut sending = self.0.post(url.clone()).form(fields);
        if let Some(password) = password {
            sending = sending.header("authorization", format!("Basic {password}"));
        }
        send(sending).await
    }
}

/// Whether an address is one of this computer, by whatever name it says so.
pub fn leads_here(address: &Url) -> bool {
    match address.host() {
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            name == "localhost" || name.ends_with(".localhost")
        }
        Some(Host::Ipv4(ip)) => is_of_here(ip.into()),
        Some(Host::Ipv6(ip)) => is_of_here(ip.into()),
        None => false,
    }
}

fn is_of_here(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    // A connection to the unspecified address is made to this computer.
    ip.is_loopback() || ip.is_unspecified()
}

/// Finds no address of this computer. It is asked as the connection is made, so
/// that a name cannot stand for something else by then.
struct Elsewhere {
    /// The host the person named themselves, which can be one of theirs.
    named: String,
}

impl Resolve for Elsewhere {
    fn resolve(&self, name: Name) -> Resolving {
        // No server leads to `localhost` itself, but a proxy can be there.
        let is_let_be = [self.named.as_str(), "localhost"].contains(&name.as_str());
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let found: Vec<SocketAddr> = found
                .filter(|one| is_let_be || !is_of_here(one.ip()))
                .collect();
            match found.is_empty() {
                true => Err("the name leads nowhere a server may lead".into()),
                false => Ok(Box::new(found.into_iter()) as Addrs),
            }
        })
    }
}

async fn send(sending: RequestBuilder) -> Result<Came, Trouble> {
    let sent = sending.send().await;
    let mut answer = sent.map_err(|error| match error.is_connect() || error.is_builder() {
        true => Trouble::NeverLeft,
        false => Trouble::Unclear,
    })?;
    let status = answer.status().as_u16();
    let wants = answer.headers().get(WWW_AUTHENTICATE);
    let wants = wants.and_then(|wants| Some(wants.to_str().ok()?.to_owned()));
    // What answers in a stream can go on for as long as it likes.
    let is_json = answer.headers().get(CONTENT_TYPE).is_some_and(|kind| {
        let kind = kind.as_bytes();
        kind.starts_with(b"application/") && kind.windows(4).any(|part| part == b"json")
    });
    let mut body = Vec::new();
    while is_json && let Some(more) = answer.chunk().await.map_err(|_| Trouble::Unclear)? {
        body.extend_from_slice(&more);
        if body.len() > LARGEST {
            return Err(Trouble::Unclear);
        }
    }
    Ok(Came {
        status,
        body: serde_json::from_slice(&body).unwrap_or_default(),
        wants,
    })
}

/// The value of a parameter in what a server wants to see.
pub fn parameter(wants: &str, name: &str) -> Option<String> {
    let mut rest = wants;
    while let Some(at) = rest.find(name) {
        let is_whole = !rest[..at]
            .chars()
            .next_back()
            .is_some_and(|before| before.is_ascii_alphanumeric() || "-_".contains(before));
        rest = &rest[at + name.len()..];
        if let Some(value) = rest.trim_start().strip_prefix('=').filter(|_| is_whole) {
            let value = value.trim_start();
            return Some(match value.strip_prefix('"') {
                Some(quoted) => quoted.split('"').next()?.into(),
                None => value.split([',', ' ']).next()?.into(),
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_computer_is_known_by_every_name_it_has() {
        for (address, is_here) in [
            ("https://localhost/", true),
            ("https://localhost./", true),
            ("https://service.localhost/", true),
            ("https://127.0.0.1/", true),
            ("https://127.0.0.2/", true),
            ("https://127.1/", true),
            ("https://2130706433/", true),
            ("https://0.0.0.0/", true),
            ("https://[::1]/", true),
            ("https://[::]/", true),
            ("https://[::ffff:127.0.0.2]/", true),
            ("https://auth.example/", false),
            ("https://localhost.example/", false),
            ("https://192.0.2.1/", false),
            ("https://[2001:db8::1]/", false),
        ] {
            assert_eq!(leads_here(&address.parse().unwrap()), is_here, "{address}");
        }
    }

    /// An address is resolved to itself, without asking anybody.
    #[tokio::test]
    async fn a_name_that_is_resolved_to_this_computer_leads_nowhere_unless_the_person_named_it() {
        let found = async |named: &str, name: &str| {
            let resolver = Elsewhere {
                named: named.into(),
            };
            let found = resolver.resolve(name.parse().unwrap()).await;
            found.map(Iterator::count).unwrap_or_default()
        };
        assert_eq!(found("mcp.example", "127.0.0.2").await, 0);
        assert_eq!(found("mcp.example", "::ffff:127.0.0.1").await, 0);
        assert_eq!(found("mcp.example", "192.0.2.1").await, 1);
        assert_eq!(found("127.0.0.2", "127.0.0.2").await, 1);
    }

    #[test]
    fn what_a_server_wants_is_read_by_the_whole_name() {
        let wants = "Bearer error=\"invalid_token\", \
                     resource_metadata=\"https://mcp.example/.well-known/x\", scope=\"read write\"";
        let found = |name| parameter(wants, name);
        assert_eq!(
            found("resource_metadata").unwrap(),
            "https://mcp.example/.well-known/x"
        );
        assert_eq!(found("scope").unwrap(), "read write");
        assert_eq!(found("metadata"), None);
        assert_eq!(found("realm"), None);
        assert_eq!(parameter("Bearer scope=read", "scope").unwrap(), "read");
    }
}
