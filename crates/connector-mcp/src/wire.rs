//! Requests to an MCP server over HTTP, and what is known of the last one.

use akasha_gate_connector::rest::Trouble;
use futures_util::stream::BoxStream;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderName, HeaderValue};
use reqwest::{Client, Response, StatusCode};
use rmcp::model::{
    ClientJsonRpcMessage, ClientRequest, ErrorCode, ErrorData, JsonRpcMessage, RequestId,
    ServerJsonRpcMessage,
};
use rmcp::transport::streamable_http_client::{
    SseError, StreamableHttpClient, StreamableHttpError, StreamableHttpPostResponse,
};
use sse_stream::Sse;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

const SESSION: &str = "mcp-session-id";
const LISTENS_FOR: &str = "application/json, text/event-stream";

/// Without a text, since `rmcp` writes it into the log.
#[derive(Debug, thiserror::Error)]
#[error("the MCP server gave no answer that can be used")]
pub struct NoAnswer;

type Failure = StreamableHttpError<NoAnswer>;

#[derive(Clone)]
pub struct Wire {
    http: Client,
    largest: usize,
    state: Arc<Mutex<State>>,
}

struct State {
    /// What the last request came to if nothing more is heard of it.
    trouble: Trouble,
    has_called: bool,
}

impl Wire {
    pub fn new(http: Client, largest: usize) -> Self {
        let state = State {
            trouble: Trouble::NeverLeft,
            has_called: false,
        };
        Self {
            http,
            largest,
            state: Arc::new(Mutex::new(state)),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Why there was no answer to the last request.
    pub fn trouble(&self) -> Trouble {
        self.state().trouble.clone()
    }

    fn failed(&self, trouble: Trouble) -> Failure {
        self.state().trouble = trouble;
        Failure::Client(NoAnswer)
    }

    async fn post(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session: Option<Arc<str>>,
        headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<StreamableHttpPostResponse, Failure> {
        let JsonRpcMessage::Request(asked) = &message else {
            // Nothing is waited for, so that what comes of it says nothing about
            // the call it can be about.
            let _ = self.request(&uri, &message, session, headers).send().await;
            return Ok(StreamableHttpPostResponse::Accepted);
        };
        let probes = matches!(asked.request, ClientRequest::DiscoverRequest(_));
        {
            let mut state = self.state();
            if matches!(asked.request, ClientRequest::CallToolRequest(_)) {
                // The last request was the call, and what it came to stands.
                if state.has_called {
                    return Err(Failure::Client(NoAnswer));
                }
                state.has_called = true;
            }
            state.trouble = Trouble::Unclear;
        }
        let id = asked.id.clone();
        let sent = self.request(&uri, &message, session, headers).send().await;
        let answer = sent.map_err(|error| {
            self.failed(match error.is_connect() || error.is_builder() {
                true => Trouble::NeverLeft,
                false => Trouble::Unclear,
            })
        })?;
        let status = answer.status();
        if !status.is_success() {
            let trouble = trouble_of(status);
            if probes && is_of_an_older_server(status) {
                return Ok(StreamableHttpPostResponse::Json(
                    self.refusal_of(answer, id).await,
                    None,
                ));
            }
            return Err(self.failed(trouble));
        }
        let session = answer
            .headers()
            .get(SESSION)
            .and_then(|session| session.to_str().ok())
            .map(Into::into);
        match self.answer_to(answer, &id).await {
            Some(answer) => Ok(StreamableHttpPostResponse::Json(answer, session)),
            None => Err(self.failed(Trouble::Unclear)),
        }
    }

    fn request(
        &self,
        uri: &str,
        message: &ClientJsonRpcMessage,
        session: Option<Arc<str>>,
        headers: HashMap<HeaderName, HeaderValue>,
    ) -> reqwest::RequestBuilder {
        let mut request = self.http.post(uri).header(ACCEPT, LISTENS_FOR);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        if let Some(session) = session {
            request = request.header(SESSION, session.as_ref());
        }
        let body = serde_json::to_vec(message).expect("a message is JSON");
        request.header(CONTENT_TYPE, "application/json").body(body)
    }

    /// Why a server that knows nothing of `server/discover` turned it down. It
    /// need not say so in the words of the protocol.
    async fn refusal_of(&self, answer: Response, id: RequestId) -> ServerJsonRpcMessage {
        match self.answer_to(answer, &id).await {
            Some(refusal @ JsonRpcMessage::Error(_)) => refusal,
            _ => {
                let why = ErrorData::new(ErrorCode::METHOD_NOT_FOUND, "unknown", None);
                ServerJsonRpcMessage::error(why, Some(id))
            }
        }
    }

    /// The answer to this request, alone or among other things in a stream.
    /// What the server asks for itself in there goes unanswered, and a stream
    /// that ends early is not taken up again.
    async fn answer_to(
        &self,
        mut answer: Response,
        id: &RequestId,
    ) -> Option<ServerJsonRpcMessage> {
        let kind = answer.headers().get(CONTENT_TYPE)?.to_str().ok()?;
        let streams = kind.starts_with("text/event-stream");
        let mut taken = 0;
        let mut held = Vec::new();
        while let Some(more) = answer.chunk().await.ok()? {
            taken += more.len();
            if taken > self.largest {
                return None;
            }
            held.extend_from_slice(&more);
            while streams && let Some(event) = take_event(&mut held) {
                if let Some(found) = message_to(&event, id) {
                    return Some(found);
                }
            }
        }
        match streams {
            true => None,
            false => message_to(&held, id),
        }
    }
}

fn message_to(text: &[u8], id: &RequestId) -> Option<ServerJsonRpcMessage> {
    let message: ServerJsonRpcMessage = serde_json::from_slice(text).ok()?;
    let answers = match &message {
        JsonRpcMessage::Response(answer) => Some(&answer.id) == Some(id),
        // One that could not be read has no number to give back.
        JsonRpcMessage::Error(error) => error.id.as_ref().is_none_or(|one| one == id),
        _ => false,
    };
    let mut message = answers.then_some(message)?;
    if let JsonRpcMessage::Error(error) = &mut message {
        error.id = Some(id.clone());
    }
    Some(message)
}

/// Takes the data of the first whole event out of what was received.
fn take_event(held: &mut Vec<u8>) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    let mut from = 0;
    loop {
        let length = held[from..].iter().position(|byte| *byte == b'\n')?;
        let line = &held[from..from + length];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        from += length + 1;
        if line.is_empty() {
            held.drain(..from);
            return Some(data);
        }
        if let Some(text) = line.strip_prefix(b"data:") {
            if !data.is_empty() {
                data.push(b'\n');
            }
            data.extend_from_slice(text.strip_prefix(b" ").unwrap_or(text));
        }
    }
}

/// Only these say that the server did not take the request.
fn trouble_of(status: StatusCode) -> Trouble {
    match status.as_u16() {
        400 => Trouble::Refused("invalid"),
        401 => Trouble::Refused("unauthorized"),
        403 => Trouble::Refused("forbidden"),
        404 => Trouble::Refused("not_found"),
        429 => Trouble::Limited,
        _ => Trouble::Unclear,
    }
}

fn is_of_an_older_server(status: StatusCode) -> bool {
    matches!(status.as_u16(), 400 | 404 | 405 | 406 | 415 | 422)
}

impl StreamableHttpClient for Wire {
    type Error = NoAnswer;

    async fn post_message(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        _auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<StreamableHttpPostResponse, Failure> {
        self.post(uri, message, session_id, custom_headers).await
    }

    async fn delete_session(
        &self,
        uri: Arc<str>,
        session_id: Arc<str>,
        _auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<(), Failure> {
        let mut request = self.http.delete(uri.as_ref());
        for (name, value) in custom_headers {
            request = request.header(name, value);
        }
        let _ = request.header(SESSION, session_id.as_ref()).send().await;
        Ok(())
    }

    /// Nothing is expected but answers, and those come with the request.
    async fn get_stream(
        &self,
        _uri: Arc<str>,
        _session_id: Option<Arc<str>>,
        _last_event_id: Option<String>,
        _auth_header: Option<String>,
        _custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<BoxStream<'static, Result<Sse, SseError>>, Failure> {
        Err(Failure::ServerDoesNotSupportSse)
    }
}
