//! Calls to a service that speaks JSON over HTTP.

use crate::error::{GateError, Result};
use crate::service::Target;
use jiff::{SignedDuration, Timestamp};
use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::{Method, StatusCode, Url};
use serde_json::Value;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

pub(crate) const PATIENCE: Duration = Duration::from_secs(30);
/// How long a call waits by itself until the service takes it.
const SHORT: Duration = Duration::from_secs(10);
/// How long Gate leaves a service alone that does not say for how long.
const REST: Duration = Duration::from_secs(60);
/// `Date` has whole seconds, and an answer takes its time.
const ROUNDED: SignedDuration = SignedDuration::from_secs(2);
const LONGEST_REST: Duration = Duration::from_secs(60 * 60);

/// Why a call did not succeed, told apart by what may have happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Trouble {
    /// Nothing reached the service.
    NeverLeft,
    /// The service takes no more for a while, and did not take this one.
    Limited,
    /// The service says it did not do it. Holds a bare code.
    Refused(&'static str),
    /// It may have happened.
    Unclear,
}

impl From<Trouble> for GateError {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::Refused(why) => GateError::ServiceRefused(why.into()),
            _ => GateError::ServiceUnreachable,
        }
    }
}

impl From<Trouble> for crate::service::Sent {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::Refused(why) => Self::Failed(why.into()),
            Trouble::NeverLeft | Trouble::Limited => Self::Failed("not_sent".into()),
            Trouble::Unclear => Self::Unknown,
        }
    }
}

/// What came of looking before something is sent: nothing has left yet, whatever
/// went wrong.
pub(crate) fn before_sending<T>(looked: Result<T, Trouble>) -> Result<T, Trouble> {
    looked.map_err(|trouble| match trouble {
        Trouble::Refused(why) => Trouble::Refused(why),
        _ => Trouble::NeverLeft,
    })
}

/// Tells before something is sent whether it would still go where the rules
/// were asked about.
pub(crate) fn check_unmoved(planned: &Target, now: &Target) -> Result<(), Trouble> {
    if (&now.id, &now.within) != (&planned.id, &planned.within) {
        return Err(Trouble::Refused("moved"));
    }
    match now.unsure && !planned.unsure {
        true => Err(Trouble::NeverLeft),
        false => Ok(()),
    }
}

#[derive(Debug)]
pub(crate) struct Answer {
    pub body: Value,
    headers: HeaderMap,
}

impl Answer {
    pub fn header(&self, name: &str) -> Option<&str> {
        text(&self.headers, name)
    }

    /// A time by the clock of Gate as the service would have told it, give or
    /// take what `Date` leaves out.
    pub fn at_the_service(&self, at: Timestamp) -> Timestamp {
        at + self.now().duration_since(Timestamp::now()) - ROUNDED
    }

    /// The clock of the service.
    pub fn now(&self) -> Timestamp {
        self.header("date")
            .and_then(|date| jiff::fmt::rfc2822::parse(date).ok())
            .map_or_else(Timestamp::now, |date| date.timestamp())
    }
}

pub(crate) struct Rest {
    base: Url,
    http: reqwest::Client,
    /// Until when the service wants to be left alone. Asking all the same can
    /// cost the person their access.
    rests: Mutex<Option<Instant>>,
}

impl Rest {
    /// `headers` go with every call, the key among them.
    pub fn new(base: &str, headers: &[(&'static str, &str)]) -> Result<Self> {
        let unusable = |_| GateError::Configuration("no connection can be made");
        let mut always = HeaderMap::new();
        for (name, value) in headers {
            let mut value = HeaderValue::from_str(value)
                .map_err(|_| GateError::malformed("a key holds characters no key has"))?;
            value.set_sensitive(true);
            always.insert(*name, value);
        }
        Ok(Self {
            base: Url::parse(base)
                .map_err(|_| GateError::Configuration("the service has no address"))?,
            http: reqwest::Client::builder()
                .timeout(PATIENCE)
                .user_agent("akasha-gate")
                .default_headers(always)
                // A key goes to the service and nowhere it might point to.
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(unusable)?,
            rests: Mutex::default(),
        })
    }

    pub async fn get(&self, path: &[&str], query: &[(&str, &str)]) -> Result<Answer, Trouble> {
        self.call(Method::GET, self.url(path, query), None).await
    }

    pub async fn send(
        &self,
        method: Method,
        path: &[&str],
        body: &Value,
    ) -> Result<Answer, Trouble> {
        self.call(method, self.url(path, &[]), Some(body)).await
    }

    /// Reads what an answer pointed to, where that is of the same service.
    pub async fn follow(&self, address: &str) -> Result<Answer, Trouble> {
        let path = self
            .path_of(address)
            .ok_or(Trouble::Refused("strange_address"))?;
        let mut url = self.url(&path.iter().map(String::as_str).collect::<Vec<_>>(), &[]);
        url.set_query(Url::parse(address).ok().as_ref().and_then(Url::query));
        self.call(Method::GET, url, None).await
    }

    /// The parts of an address below that of the service.
    pub fn path_of(&self, address: &str) -> Option<Vec<String>> {
        let url = Url::parse(address).ok()?;
        if url.origin() != self.base.origin() {
            return None;
        }
        let base = self.base.path().trim_end_matches('/');
        let below = url.path().strip_prefix(base)?.strip_prefix('/')?;
        let plain = |part: &str| !part.is_empty() && !part.contains('%');
        below
            .split('/')
            .map(|part| plain(part).then(|| part.to_owned()))
            .collect()
    }

    fn url(&self, path: &[&str], query: &[(&str, &str)]) -> Url {
        let mut url = self.base.clone();
        if let Ok(mut parts) = url.path_segments_mut() {
            parts.pop_if_empty().extend(path);
        }
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        url
    }

    async fn call(
        &self,
        method: Method,
        url: Url,
        body: Option<&Value>,
    ) -> Result<Answer, Trouble> {
        let mut turns = 0;
        loop {
            if self.rests().is_some_and(|until| Instant::now() < until) {
                return Err(Trouble::Limited);
            }
            let mut call = self.http.request(method.clone(), url.clone());
            if let Some(body) = body {
                call = call
                    .header("content-type", "application/json")
                    .body(body.to_string());
            }
            let answer = call.send().await.map_err(|error| {
                match error.is_connect() || error.is_builder() {
                    true => Trouble::NeverLeft,
                    false => Trouble::Unclear,
                }
            })?;
            let status = answer.status();
            let headers = answer.headers().clone();
            if let Some(wait) = asks_to_wait(status, &headers) {
                turns += 1;
                if turns > 3 || wait > SHORT {
                    *self.rests.lock().unwrap_or_else(PoisonError::into_inner) =
                        Some(Instant::now() + wait.min(LONGEST_REST));
                    return Err(Trouble::Limited);
                }
                // The service did not take it, so sending it again is the
                // first time.
                tokio::time::sleep(wait).await;
                continue;
            }
            if !status.is_success() {
                return Err(trouble_of(status));
            }
            let body = answer.bytes().await.map_err(|_| Trouble::Unclear)?;
            let body = match body.is_empty() {
                true => Value::Null,
                false => serde_json::from_slice(&body).map_err(|_| Trouble::Unclear)?,
            };
            return Ok(Answer { body, headers });
        }
    }

    fn rests(&self) -> Option<Instant> {
        *self.rests.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

/// How long the service wants to be left alone, where that is why it did not
/// take the call.
pub(crate) fn asks_to_wait(status: StatusCode, headers: &HeaderMap) -> Option<Duration> {
    let number = |name| text(headers, name).and_then(|value| value.parse::<u64>().ok());
    let after = number("retry-after").map(Duration::from_secs);
    let spent = number("x-ratelimit-remaining") == Some(0);
    let limited = match status {
        StatusCode::TOO_MANY_REQUESTS => true,
        StatusCode::FORBIDDEN => after.is_some() || spent,
        _ => false,
    };
    limited.then(|| {
        after
            .or_else(|| {
                let reset = number("x-ratelimit-reset")?;
                let now = u64::try_from(Timestamp::now().as_second()).ok()?;
                Some(Duration::from_secs(reset.saturating_sub(now) + 1))
            })
            .unwrap_or(REST)
    })
}

pub(crate) fn trouble_of(status: StatusCode) -> Trouble {
    Trouble::Refused(match status.as_u16() {
        300..400 => "moved",
        400 | 422 => "invalid",
        401 => "unauthorized",
        403 => "forbidden",
        404 => "not_found",
        408 => return Trouble::Unclear,
        409 => "conflict",
        410 => "gone",
        413 => "too_large",
        402..500 => "refused",
        _ => return Trouble::Unclear,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rest() -> Rest {
        Rest::new("https://api.example/v1", &[]).unwrap()
    }

    #[test]
    fn a_name_in_a_path_stays_one_part_of_it() {
        let url = rest().url(&["labels", "a/b c?"], &[("q", "x&y")]);
        assert_eq!(
            url.as_str(),
            "https://api.example/v1/labels/a%2Fb%20c%3F?q=x%26y"
        );
    }

    #[test]
    fn a_key_follows_no_address_outside_the_service() {
        let path = rest().path_of("https://api.example/v1/repos/a/b").unwrap();
        assert_eq!(path, ["repos", "a", "b"]);
        for strange in [
            "https://elsewhere.example/v1/repos",
            "http://api.example/v1/repos",
            "https://api.example/v2/repos",
            "https://api.example/v1/%2e%2e/repos",
            "https://api.example/v1evil/repos",
        ] {
            assert_eq!(rest().path_of(strange), None, "{strange}");
        }
    }

    #[test]
    fn only_a_refusal_for_its_number_of_calls_is_a_limit() {
        let mut headers = HeaderMap::new();
        assert_eq!(asks_to_wait(StatusCode::FORBIDDEN, &headers), None);
        assert_eq!(
            asks_to_wait(StatusCode::TOO_MANY_REQUESTS, &headers),
            Some(REST)
        );
        headers.insert("retry-after", HeaderValue::from_static("7"));
        assert_eq!(
            asks_to_wait(StatusCode::FORBIDDEN, &headers),
            Some(Duration::from_secs(7))
        );
        assert_eq!(asks_to_wait(StatusCode::NOT_FOUND, &headers), None);
    }
}
