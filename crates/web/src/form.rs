//! Where the person hands in keys, past the program whose page they are on.

use crate::Entrance;
use crate::answer::{failure, foreign, read, refusal, refuse};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_core::{AccountId, Came, Code, Confirmed, NewAccount, Redeemed, Wanted};
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, LOCATION, REFERRER_POLICY};
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use url::{Url, form_urlencoded};

pub(crate) const KEYS: &str = "/gate/keys/";

/// Longer than all the keys of an account.
const LONGEST: usize = 64 * 1024;

/// A form for the page of the person to draw. Whoever has the address can hand
/// in keys of their own, so it belongs on that page and nowhere else.
pub struct KeyForm {
    /// What each field is called and which key it takes.
    pub fields: Vec<String>,
    /// The path on the site itself that the browser posts the form to, as a
    /// form usually is. It works once.
    pub post_to: String,
    pub until: Timestamp,
}

impl std::fmt::Debug for KeyForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyForm")
            .field("fields", &self.fields)
            .field("until", &self.until)
            .finish_non_exhaustive()
    }
}

impl Entrance {
    pub fn begin_sign_in(&self, new: NewAccount, back: &str, by: Confirmed) -> Result<KeyForm> {
        self.form(Wanted::SignIn(new), back, by)
    }

    /// Signs in to the account there is again, which stays the same. It is what
    /// one with the trouble `sign_in_ended` waits for.
    pub fn begin_sign_in_again(
        &self,
        account: &AccountId,
        back: &str,
        by: Confirmed,
    ) -> Result<KeyForm> {
        self.form(Wanted::SignInAgain(account.clone()), back, by)
    }

    pub fn begin_keys(&self, new: NewAccount, back: &str, by: Confirmed) -> Result<KeyForm> {
        self.form(Wanted::Keys(new), back, by)
    }

    pub fn begin_rekey(&self, account: &AccountId, back: &str, by: Confirmed) -> Result<KeyForm> {
        self.form(Wanted::Rekey(account.clone()), back, by)
    }

    fn form(&self, wanted: Wanted, back: &str, by: Confirmed) -> Result<KeyForm> {
        let ticket = self.gate.issue(wanted, self.origin.within(back)?, by)?;
        Ok(KeyForm {
            fields: ticket.fields,
            post_to: format!("{KEYS}{}", ticket.secret),
            until: ticket.until,
        })
    }
}

pub(crate) async fn take(
    State(entrance): State<Entrance>,
    Path(ticket): Path<String>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    if !entrance.origin.sent(&parts) {
        return refuse(body, foreign()).await;
    }
    // Only whoever was let in may send much.
    if !entrance.gate.is_issued(&ticket) {
        return refuse(body, failure(&GateError::UnknownSetup)).await;
    }
    let of_a_form = parts.headers.get(CONTENT_TYPE).is_some_and(|kind| {
        let kind = kind.as_bytes().split(|byte| *byte == b';').next();
        kind.is_some_and(|kind| kind.eq_ignore_ascii_case(b"application/x-www-form-urlencoded"))
    });
    if !of_a_form {
        let message = "it takes what a form sends";
        return refuse(
            body,
            refusal(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "malformed_request",
                message,
            ),
        )
        .await;
    }
    let fields = match read(body, LONGEST).await {
        Ok(body) => form_urlencoded::parse(&body).into_owned().collect(),
        Err(refused) => return refused,
    };
    match entrance.gate.redeem(&ticket, fields).await {
        Ok(redeemed) => send_on(redeemed),
        Err(error) => failure(&error),
    }
}

fn send_on(Redeemed { back, came }: Redeemed) -> Response {
    let with = |pairs: &[(&str, &str)]| match Url::parse(&back) {
        Ok(mut back) => {
            back.query_pairs_mut().extend_pairs(pairs);
            back.into()
        }
        Err(_) => back.clone(),
    };
    let to = match came {
        Ok(Came::AllowAt(link)) => link,
        Ok(Came::Connected(account)) => with(&[("connected", account.as_str())]),
        Err(error) => {
            let mut pairs = vec![("failed", error.code())];
            if let GateError::ServiceRefused(why) = &error
                && why.parse::<Code>().is_ok()
            {
                pairs.push(("why", why));
            }
            with(&pairs)
        }
    };
    let headers = [
        (LOCATION, to.as_str()),
        (CACHE_CONTROL, "no-store"),
        // The address holds the ticket.
        (REFERRER_POLICY, "no-referrer"),
    ];
    (StatusCode::SEE_OTHER, headers).into_response()
}
