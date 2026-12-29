//! An AI that asks to be let in, as the documentation of the protocol has it
//! do, and the person who answers.

use super::web::{Line, NEWEST, Site, said_in, sent_to};
use akasha_gate_core::{Ai, Asker, Confirmed, Gate, GrantAnswer, ToolRef, Wish};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::{Response, StatusCode, Url};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const BACK: &str = "http://localhost:3118/callback";
pub const VERIFIER: &str = "a-verifier-that-nobody-guesses-0123456789-abcdef";

pub fn yes() -> Confirmed {
    Confirmed::by_the_person()
}

pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// These tools of the account of this name.
pub fn tools_of(gate: &Gate, account: &str, tools: &[&str]) -> Vec<ToolRef> {
    let accounts = gate.accounts();
    let account = accounts.iter().find(|one| one.name == account).unwrap();
    let named = |tool: &&str| ToolRef {
        account: account.id.clone(),
        tool: (*tool).into(),
    };
    tools.iter().map(named).collect()
}

/// Those that are let in now.
pub fn still_in(gate: &Gate) -> Vec<Ai> {
    let mut ais = gate.ais();
    ais.retain(|ai| ai.ended.is_none());
    ais
}

/// Lets an AI in past the site.
pub fn let_in(gate: &Gate, name: &str, tools: Vec<ToolRef>) -> Asker {
    let client = gate.register(Some(name.into()), vec![BACK.into()]).unwrap();
    let id = client.id.clone();
    let wish = Wish {
        client,
        redirect: BACK.into(),
        state: None,
        challenge: challenge(VERIFIER),
        wants: Vec::new(),
    };
    let wish = gate.wish(wish).unwrap();
    let answered = gate.grant(&wish, yes(), GrantAnswer::Allow { tools });
    let code = answered.unwrap().code.unwrap();
    let passes = gate.redeem_code(&id, &code, VERIFIER, None).unwrap();
    gate.asker_of(&passes.access).unwrap()
}

/// What an AI holds once it is in.
#[derive(Clone)]
pub struct Passes {
    pub client: String,
    pub access: String,
    pub refresh: String,
}

impl Passes {
    fn of(client: &str, said: &Value) -> Self {
        let word = |name: &str| said[name].as_str().unwrap().to_owned();
        Self {
            client: client.into(),
            access: word("access_token"),
            refresh: word("refresh_token"),
        }
    }
}

/// Changes what is sent: another value, or none where it is empty.
pub fn with<'a>(
    said: &[(&'a str, &'a str)],
    change: &[(&'a str, &'a str)],
) -> Vec<(&'a str, &'a str)> {
    let mut said = said.to_vec();
    said.retain(|(name, _)| !change.iter().any(|(changed, _)| changed == name));
    said.extend(change.iter().filter(|(_, value)| !value.is_empty()));
    said
}

impl Site {
    pub fn resource(&self) -> String {
        format!("{}/mcp", self.origin())
    }

    pub async fn get(&self, path: &str) -> Response {
        let address = format!("{}{path}", self.origin());
        self.http.get(address).send().await.unwrap()
    }

    pub async fn json(&self, path: &str) -> Value {
        let answer = self.get(path).await;
        assert_eq!(answer.status(), StatusCode::OK, "{path}");
        serde_json::from_str(&answer.text().await.unwrap()).unwrap()
    }

    pub async fn try_register(&self, said: &Value) -> (StatusCode, Value) {
        let address = format!("{}/oauth/register", self.origin());
        let asked = self.http.post(address).body(said.to_string());
        let asked = asked.header("content-type", "application/json");
        let answer = asked.send().await.unwrap();
        let status = answer.status();
        let said = serde_json::from_str(&answer.text().await.unwrap());
        (status, said.unwrap_or_default())
    }

    pub async fn register(&self) -> String {
        let said = json!({ "client_name": "Helper", "redirect_uris": [BACK],
                           "token_endpoint_auth_method": "none" });
        let (status, said) = self.try_register(&said).await;
        assert_eq!(status, StatusCode::CREATED, "{said}");
        said["client_id"].as_str().unwrap().into()
    }

    /// Opens the address an AI sends the browser to.
    pub async fn authorize(&self, client: &str, change: &[(&str, &str)]) -> Response {
        let (resource, challenge) = (self.resource(), challenge(VERIFIER));
        let said = [
            ("response_type", "code"),
            ("client_id", client),
            ("redirect_uri", BACK),
            ("state", "a state & more"),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("resource", &resource),
        ];
        let mut address = Url::parse(&self.origin()).unwrap();
        address.set_path("/oauth/authorize");
        address.query_pairs_mut().extend_pairs(with(&said, change));
        self.http.get(address).send().await.unwrap()
    }

    /// The same, and gives the id the page of the person is opened with.
    pub async fn ask(&self, client: &str) -> String {
        let page = sent_to(&self.authorize(client, &[]).await);
        assert_eq!(page.origin().ascii_serialization(), self.origin());
        said_in(&page, "id").unwrap()
    }

    /// Lets the AI in that asks under `id`, and gives the code it is told.
    pub fn allow(&self, id: &str, tools: Vec<ToolRef>) -> String {
        let to = self.entrance.grant(id, yes(), GrantAnswer::Allow { tools });
        let to = Url::parse(&to.unwrap().to).unwrap();
        said_in(&to, "code").unwrap()
    }

    pub async fn token(&self, said: &[(&str, &str)]) -> Response {
        let address = format!("{}/oauth/token", self.origin());
        self.http.post(address).form(said).send().await.unwrap()
    }

    pub async fn redeem(&self, client: &str, code: &str, change: &[(&str, &str)]) -> Response {
        let resource = self.resource();
        let said = [
            ("grant_type", "authorization_code"),
            ("client_id", client),
            ("code", code),
            ("code_verifier", VERIFIER),
            ("redirect_uri", BACK),
            ("resource", &resource),
        ];
        self.token(&with(&said, change)).await
    }

    pub async fn refresh(&self, passes: &Passes, change: &[(&str, &str)]) -> Response {
        let resource = self.resource();
        let said = [
            ("grant_type", "refresh_token"),
            ("client_id", &passes.client),
            ("refresh_token", &passes.refresh),
            ("resource", &resource),
        ];
        self.token(&with(&said, change)).await
    }

    /// The whole way.
    pub async fn let_in(&self, tools: Vec<ToolRef>) -> Passes {
        let client = self.register().await;
        let code = self.allow(&self.ask(&client).await, tools);
        got(&client, self.redeem(&client, &code, &[]).await).await
    }

    pub fn line_of(&self, passes: &Passes) -> Line {
        self.line(&passes.access, NEWEST)
    }
}

/// The passes an answer holds.
pub async fn got(client: &str, answer: Response) -> Passes {
    assert_eq!(answer.headers()["cache-control"], "no-store");
    let status = answer.status();
    let said = answer.text().await.unwrap();
    assert_eq!(status, StatusCode::OK, "{said}");
    Passes::of(client, &serde_json::from_str(&said).unwrap())
}

/// The word an answer refuses with.
pub async fn denied(answer: Response) -> String {
    assert_eq!(answer.status(), StatusCode::BAD_REQUEST);
    let said: Value = serde_json::from_str(&answer.text().await.unwrap()).unwrap();
    said["error"].as_str().unwrap().into()
}
