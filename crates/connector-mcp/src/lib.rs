//! Calling the tools of a service through its own MCP server.
//!
//! The library for the protocol, `rmcp`, writes what is called and what is
//! answered into the log at the level `trace`, as it does on the side where Gate
//! is called itself. Leave that out of a log somebody else reads.

mod wire;

use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::rest::Trouble;
use akasha_gate_connector::service::{Claimed, Tool};
use reqwest::Url;
use reqwest::header::{HeaderMap, HeaderValue};
use rmcp::handler::client::ClientHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ClientCapabilities, ClientConfig,
    ErrorCode, Implementation, JsonObject, ProtocolVersion,
};
use rmcp::service::{
    ClientLifecycleMode, ClientServiceExt, RoleClient, RunningService, ServiceError,
};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use serde_json::{Map, Value};
use std::time::Duration;
use wire::Wire;

/// A tool of a service can make many requests of its own.
const PATIENCE: Duration = Duration::from_secs(60);
/// The most an answer may hold, and the list of tools with all its pages.
const LARGEST: usize = 16 * 1024 * 1024;
const PAGES: usize = 50;
/// The server did not do it, since it has to ask the person something first.
const INPUT_REQUIRED: &str = "input_required";

/// The MCP server of a service.
pub struct Server {
    address: Url,
    http: reqwest::Client,
    largest: usize,
}

impl Server {
    /// `headers` go with every request, the key among them.
    pub fn new(address: impl AsRef<str>, headers: &[(&'static str, &str)]) -> Result<Self> {
        Self::with(address.as_ref(), headers, PATIENCE)
    }

    fn with(address: &str, headers: &[(&'static str, &str)], patience: Duration) -> Result<Self> {
        let address =
            Url::parse(address)
                .ok()
                .filter(is_private)
                .ok_or(GateError::Configuration(
                    "an MCP server needs an encrypted address",
                ))?;
        let mut always = HeaderMap::new();
        for (name, value) in headers {
            let mut value = HeaderValue::from_str(value)
                .map_err(|_| GateError::malformed("a key holds characters no key has"))?;
            value.set_sensitive(true);
            always.insert(*name, value);
        }
        Ok(Self {
            address,
            http: reqwest::Client::builder()
                .timeout(patience)
                .user_agent("akasha-gate")
                .default_headers(always)
                // A key goes to the service and nowhere it might point to.
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .build()
                .map_err(|_| GateError::Configuration("no connection can be made"))?,
            largest: LARGEST,
        })
    }

    /// Opens a line for the tools that are there now and one call.
    pub async fn open(&self) -> Result<Line, Trouble> {
        let wire = Wire::new(self.http.clone(), self.largest);
        let config = StreamableHttpClientTransportConfig::with_uri(self.address.as_str())
            .reinit_on_expired_session(false);
        let transport = StreamableHttpClientTransport::with_client(wire.clone(), config);
        let ways = ClientLifecycleMode::Auto {
            preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            legacy_version: Some(ProtocolVersion::V_2025_11_25),
        };
        match Alone.serve_with_lifecycle(transport, ways).await {
            Ok(running) => Ok(Line { running, wire }),
            Err(_) => Err(wire.trouble()),
        }
    }
}

/// Anybody on the way could read the key, so it stays on this computer or is
/// encrypted.
pub fn is_private(address: &Url) -> bool {
    address.scheme() == "https" || address.scheme() == "http" && is_here(address)
}

/// Whether it is of this computer.
pub fn is_here(address: &Url) -> bool {
    let host = address.host_str();
    host.is_some_and(|host| ["localhost", "127.0.0.1", "[::1]"].contains(&host))
}

/// A client that offers the server nothing: no model, no files, no questions
/// to the person.
struct Alone;

impl ClientHandler for Alone {
    fn get_info(&self) -> ClientConfig {
        ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("akasha-gate", env!("CARGO_PKG_VERSION")),
        )
    }
}

/// One connection. It is over with the call, so that none is ever made again
/// because of something that happened to the connection.
pub struct Line {
    running: RunningService<RoleClient, Alone>,
    wire: Wire,
}

impl Line {
    /// All tools there are now. What the server says of them itself, such as
    /// that one only reads, is no fact, and is handed on as what it is: a claim.
    pub async fn tools(&self) -> Result<Vec<Tool>, Trouble> {
        let listed = self.running.list_all_tools_with_max_pages(PAGES).await;
        let tools = listed.map_err(|_| self.wire.trouble())?.items;
        let tool = |tool: rmcp::model::Tool| Tool {
            name: tool.name.into(),
            reads_only: None,
            schema: Value::Object((*tool.input_schema).clone()),
            description: tool.description.map(Into::into),
            target: None,
            claimed: {
                let hints = tool.annotations.unwrap_or_default();
                Claimed {
                    title: tool.title.or(hints.title),
                    reads_only: hints.read_only_hint,
                }
            },
        };
        Ok(tools.into_iter().map(tool).collect())
    }

    /// Calls a tool, once. [`Trouble::Unclear`] is anything after which it may
    /// have been done.
    pub async fn call(
        self,
        tool: impl Into<String>,
        arguments: Map<String, Value>,
    ) -> Result<Answer, Trouble> {
        let params = CallToolRequestParams::new(tool.into())
            .with_arguments(JsonObject::from_iter(arguments));
        match self.running.call_tool_once(params).await {
            Ok(CallToolResponse::Complete(result)) => Ok(Answer::of(result)),
            // It wants to know something of the person first, and nobody here
            // may answer that for them.
            Ok(CallToolResponse::InputRequired(_)) => Err(Trouble::Refused(INPUT_REQUIRED)),
            // The server goes on by itself.
            Ok(_) => Err(Trouble::Unclear),
            Err(ServiceError::McpError(error)) => Err(match error.code {
                ErrorCode::INVALID_PARAMS => Trouble::Refused("invalid"),
                ErrorCode::METHOD_NOT_FOUND => Trouble::Refused("unknown_tool"),
                ErrorCode::MISSING_REQUIRED_CLIENT_CAPABILITY => Trouble::Refused(INPUT_REQUIRED),
                _ => Trouble::Unclear,
            }),
            Err(_) => Err(self.wire.trouble()),
        }
    }
}

/// What a tool gave back.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// Whether the tool says that it failed.
    pub is_error: bool,
    /// Its text, read as JSON where it is that, or a list of its parts.
    pub content: Value,
    /// The same for a program, where the tool gave it. Its text can then be a
    /// sentence about it.
    pub structured: Option<Value>,
}

impl Answer {
    fn of(result: CallToolResult) -> Self {
        let mut parts: Vec<Value> = result
            .content
            .iter()
            .map(|part| match part.as_text() {
                Some(text) => {
                    serde_json::from_str(&text.text).unwrap_or_else(|_| text.text.clone().into())
                }
                None => serde_json::to_value(part).unwrap_or_default(),
            })
            .collect();
        Self {
            is_error: result.is_error == Some(true),
            content: match parts.len() {
                0 => result.structured_content.clone().unwrap_or_default(),
                1 => parts.remove(0),
                _ => parts.into(),
            },
            structured: result.structured_content,
        }
    }
}

#[cfg(test)]
mod tests;
