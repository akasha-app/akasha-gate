//! Answers that go before what a path is for.

use akasha_gate_connector::error::GateError;
use axum::body::{Body, Bytes};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, WWW_AUTHENTICATE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use serde_json::json;
use std::time::Duration;

/// How long somebody may take to say what they want.
const PATIENCE: Duration = Duration::from_secs(30);

/// How long, and for how much, somebody is heard out who is refused.
const COURTESY: Duration = Duration::from_secs(1);
const MOST_UNWANTED: usize = 8 * 1024 * 1024;

pub fn refusal(status: StatusCode, code: &str, message: &str) -> Response {
    let body = json!({ "error": { "code": code, "message": message } });
    let headers = [
        (CONTENT_TYPE, "application/json"),
        (CACHE_CONTROL, "no-store"),
    ];
    let mut answer = (status, headers, body.to_string()).into_response();
    if status == StatusCode::UNAUTHORIZED {
        let bearer = HeaderValue::from_static("Bearer");
        answer.headers_mut().insert(WWW_AUTHENTICATE, bearer);
    }
    answer
}

pub fn foreign() -> Response {
    let message = "neither another page nor another name of this computer leads here";
    refusal(StatusCode::FORBIDDEN, "foreign_page", message)
}

pub fn failure(error: &GateError) -> Response {
    let status = match error {
        GateError::RunEnded | GateError::UnknownRun | GateError::UnknownAi => {
            StatusCode::UNAUTHORIZED
        }
        GateError::UnknownSetup => StatusCode::NOT_FOUND,
        GateError::NotRunning => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    refusal(status, error.code(), &error.to_string())
}

/// Reads what was sent, so much of it at most and for so long at most.
pub async fn read(body: Body, most: usize) -> Result<Bytes, Response> {
    let mut read = Vec::new();
    let reading = take(body, |chunk| {
        let fits = read.len() + chunk.len() <= most;
        if fits {
            read.extend_from_slice(chunk);
        }
        fits
    });
    let (status, message) = match tokio::time::timeout(PATIENCE, reading).await {
        Ok(Ok(true)) => return Ok(read.into()),
        Ok(Ok(false)) => (StatusCode::PAYLOAD_TOO_LARGE, "it is too long"),
        Ok(Err(_)) => (StatusCode::BAD_REQUEST, "it is incomplete"),
        Err(_) => (StatusCode::REQUEST_TIMEOUT, "it took too long"),
    };
    Err(refusal(status, "malformed_request", message))
}

/// Refuses without a look at what was sent. It is let in all the same: a
/// connection that is closed with something unread is reset, and whoever sent
/// it may then never see the answer.
pub async fn refuse(body: Body, answer: Response) -> Response {
    let _ = tokio::time::timeout(COURTESY, take(body, |_| false)).await;
    answer
}

/// Goes through what was sent. Whether all of it was wanted, of which nothing
/// more is once something was not.
async fn take(body: Body, mut want: impl FnMut(&Bytes) -> bool) -> Result<bool, axum::Error> {
    let mut chunks = body.into_data_stream();
    let (mut wanted, mut unwanted) = (true, 0);
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk?;
        wanted = wanted && want(&chunk);
        if !wanted {
            unwanted += chunk.len();
        }
        if unwanted > MOST_UNWANTED {
            break;
        }
    }
    Ok(wanted)
}
