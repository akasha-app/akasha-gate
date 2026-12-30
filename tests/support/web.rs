//! A site that Gate's paths are part of, and whoever comes to it.

use akasha_gate_core::Gate;
use akasha_gate_web::{Entrance, Origin};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HOST, HeaderMap, HeaderName, ORIGIN};
use reqwest::{Client, Response, StatusCode, redirect};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::task::AbortHandle;

pub const NEWEST: &str = "2026-07-28";
pub const BEFORE: &str = "2025-11-25";

/// Longer than any test takes.
pub const LONG: Duration = Duration::from_secs(60);

pub struct Site {
    pub entrance: Entrance,
    pub address: SocketAddr,
    pub http: Client,
    serving: AbortHandle,
}

impl Drop for Site {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

impl Site {
    pub async fn open(gate: &Gate) -> Self {
        Self::holding(gate, LONG).await
    }

    /// One that lets go of a call after so long.
    pub async fn holding(gate: &Gate, held: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let origin = Origin::parse(
            &format!("http://localhost:{}", address.port()),
            "/allow?at=desk",
        )
        .unwrap();
        let entrance = Entrance::new(gate.clone(), origin).holding(held);
        let router = entrance.router();
        let serving = tokio::spawn(async move { axum::serve(listener, router).await });
        Self {
            entrance,
            address,
            http: Client::builder()
                .redirect(redirect::Policy::none())
                .build()
                .unwrap(),
            serving: serving.abort_handle(),
        }
    }

    pub fn origin(&self) -> String {
        format!("http://localhost:{}", self.address.port())
    }

    pub fn line(&self, token: &str, version: &'static str) -> Line {
        Line {
            http: self.http.clone(),
            address: format!("http://{}/mcp", self.address),
            token: token.into(),
            number: 1,
            version,
        }
    }

    /// Hands a form in, as the browser of the person does from a page of the
    /// site.
    pub async fn hand_in(&self, path: &str, fields: &[(&str, &str)]) -> Response {
        self.hand_in_from(path, fields, &[(ORIGIN, &self.origin())])
            .await
    }

    pub async fn hand_in_from(
        &self,
        path: &str,
        fields: &[(&str, &str)],
        headers: &[(HeaderName, &str)],
    ) -> Response {
        let mut request = self
            .http
            .post(format!("http://{}{path}", self.address))
            .form(fields);
        if !headers.iter().any(|(name, _)| *name == HOST) {
            let host = format!("localhost:{}", self.address.port());
            request = request.header(HOST, host);
        }
        for (name, value) in headers {
            request = request.header(name, *value);
        }
        request.send().await.unwrap()
    }
}

/// Where an answer sends the browser.
#[track_caller]
pub fn sent_to(answer: &Response) -> reqwest::Url {
    assert_eq!(answer.status(), StatusCode::SEE_OTHER);
    let to = answer.headers()["location"].to_str().unwrap();
    reqwest::Url::parse(to).unwrap()
}

/// What an address says of `name`.
pub fn said_in(address: &reqwest::Url, name: &str) -> Option<String> {
    let mut pairs = address.query_pairs();
    pairs
        .find(|(one, _)| one == name)
        .map(|(_, value)| value.into())
}

/// An AI's way to Gate, as the documentation of the protocol describes it.
#[derive(Clone)]
pub struct Line {
    pub http: Client,
    pub address: String,
    pub token: String,
    /// What this client calls its next request.
    pub number: i64,
    pub version: &'static str,
}

impl Line {
    pub fn headers(&self, method: &str, name: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, "application/json".parse().unwrap());
        headers.insert(
            ACCEPT,
            "application/json, text/event-stream".parse().unwrap(),
        );
        headers.insert(
            AUTHORIZATION,
            format!("Bearer {}", self.token).parse().unwrap(),
        );
        headers.insert("mcp-protocol-version", self.version.parse().unwrap());
        if self.version == NEWEST {
            headers.insert("mcp-method", method.parse().unwrap());
            if let Some(name) = name {
                headers.insert("mcp-name", name.parse().unwrap());
            }
        }
        headers
    }

    pub fn body(&self, method: &str, mut params: Value) -> Value {
        if self.version == NEWEST {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion": NEWEST,
                "io.modelcontextprotocol/clientInfo": { "name": "trial", "version": "1" },
                "io.modelcontextprotocol/clientCapabilities": {},
            });
        }
        json!({ "jsonrpc": "2.0", "id": self.number, "method": method, "params": params })
    }

    pub async fn send(&self, method: &str, params: Value) -> Response {
        let headers = self.headers(method, params["name"].as_str());
        self.http
            .post(&self.address)
            .headers(headers)
            .body(self.body(method, params).to_string())
            .send()
            .await
            .unwrap()
    }

    /// Gives a request up in the way of the earlier revision.
    pub async fn cancel(&self, number: i64) -> StatusCode {
        let headers = self.headers("notifications/cancelled", None);
        let body = json!({ "jsonrpc": "2.0", "method": "notifications/cancelled",
                           "params": { "requestId": number, "reason": "enough" } });
        let asked = self.http.post(&self.address).headers(headers);
        let answer = asked.body(body.to_string()).send().await.unwrap();
        answer.status()
    }

    /// The whole answer of the protocol.
    pub async fn ask(&self, method: &str, params: Value) -> Value {
        let answer = self.send(method, params).await;
        serde_json::from_str(&answer.text().await.unwrap()).unwrap()
    }

    pub async fn tools(&self) -> Vec<Value> {
        let answer = self.ask("tools/list", json!({})).await;
        answer["result"]["tools"].as_array().unwrap().clone()
    }

    pub async fn names(&self) -> Vec<String> {
        let tools = self.tools().await;
        let name = |tool: &Value| tool["name"].as_str().unwrap().to_owned();
        tools.iter().map(name).collect()
    }

    /// Calls a tool and gives its result.
    pub async fn call(&self, tool: &str, arguments: Value) -> Value {
        let params = json!({ "name": tool, "arguments": arguments });
        let answer = self.ask("tools/call", params).await;
        assert!(answer["result"].is_object(), "{answer}");
        answer["result"].clone()
    }

    /// The same, going on beside the test.
    pub fn calling(&self, tool: &'static str, arguments: Value) -> tokio::task::JoinHandle<Value> {
        let line = self.clone();
        tokio::spawn(async move { line.call(tool, arguments).await })
    }
}
