//! What an AI calls Gate by: the Model Context Protocol, without a session.

use crate::Origin;
use crate::answer::{failure, foreign, read, refusal, refuse};
use crate::oauth::challenge;
use crate::places::Places;
use crate::underway::{Underway, given_up_by};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_core::{Asker, CallId, Filter, Gate, OF_GATE, Offered, Request, Said, State, Told};
use axum::body::Body;
use axum::extract;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::http::request::Parts;
use axum::response::Response;
use jiff::Timestamp;
use rmcp::ErrorData;
use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CacheScope, CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
    Implementation, JsonObject, ListToolsResult, PaginatedRequestParams, ProtocolVersion,
    ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde::Deserialize;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;

const LONGEST: usize = 1024 * 1024;

/// Requests at once. More for each than an assistant calls at a time.
const PLACES: (usize, usize) = (16, 128);

/// Beside these, so that a request can be given up while all places are taken.
const SPARE: (usize, usize) = (2, 16);
const LONGEST_CANCELLATION: usize = 4 * 1024;

const VERSIONS: &[ProtocolVersion] =
    &[ProtocolVersion::V_2025_11_25, ProtocolVersion::V_2026_07_28];

const INSTRUCTIONS: &str = "\
Every tool acts through an account of the person this assistant works for. \
Somebody may have to decide on a call first. When it is `waiting`, do not make \
it again: look at it with gate__call, or take it back with gate__withdraw. \
Give a call a `key` of its own in `gate`, and it is made once however often \
you repeat it.";

/// The path, and all it needs to know.
#[derive(Clone)]
pub(crate) struct Line {
    gate: Gate,
    origin: Origin,
    places: Places,
    spare: Places,
    underway: Underway,
    speaker: StreamableHttpService<Speaker, NeverSessionManager>,
}

impl Line {
    pub fn new(gate: &Gate, origin: &Origin, held: Duration) -> Self {
        let underway = Underway::default();
        let speaker = Speaker {
            gate: gate.clone(),
            underway: underway.clone(),
            held,
        };
        // `answer` checked the host before, and knows better which are right.
        let config = StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .with_max_request_body_bytes(LONGEST)
            .disable_allowed_hosts();
        Self {
            gate: gate.clone(),
            origin: origin.clone(),
            places: Places::new(PLACES.0, PLACES.1),
            spare: Places::new(SPARE.0, SPARE.1),
            underway,
            speaker: StreamableHttpService::new(
                move || Ok(speaker.clone()),
                Arc::default(),
                config,
            ),
        }
    }

    /// Whoever the request proves to come from.
    fn asker(&self, parts: &Parts) -> Result<Asker> {
        let token = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .map_or("", |(_, token)| token.trim());
        self.gate.asker_of(token)
    }
}

pub(crate) async fn answer(
    extract::State(line): extract::State<Line>,
    request: extract::Request,
) -> Response {
    let (mut parts, body) = request.into_parts();
    if !line.origin.lets_in(&parts) {
        return refuse(body, foreign()).await;
    }
    let asker = match line.asker(&parts) {
        Ok(asker) => asker,
        Err(error) => {
            let mut answer = failure(&error);
            if answer.status() == StatusCode::UNAUTHORIZED {
                let had_a_token = parts.headers.contains_key(AUTHORIZATION);
                let challenge = challenge(&line.origin, had_a_token);
                answer.headers_mut().insert(WWW_AUTHENTICATE, challenge);
            }
            return refuse(body, answer).await;
        }
    };
    let crowded = || {
        let message = "too much is under way at once; wait for an answer first";
        refusal(StatusCode::TOO_MANY_REQUESTS, "too_often", message)
    };
    let place = line.places.take(&asker);
    let spare = match &place {
        Some(_) => None,
        None => line.spare.take(&asker),
    };
    let body = match (&place, &spare) {
        (Some(_), _) => match read(body, LONGEST).await {
            Ok(body) => body,
            Err(refused) => return refused,
        },
        (None, Some(_)) => match read(body, LONGEST_CANCELLATION).await {
            Ok(body) if given_up_by(&body).is_some() => body,
            _ => return crowded(),
        },
        (None, None) => return refuse(body, crowded()).await,
    };
    // The library gets the rest of the request, and is not to have the token.
    parts.headers.remove(AUTHORIZATION);
    parts.extensions.insert(asker.clone());
    let request = extract::Request::from_parts(parts, Body::from(body.clone()));
    let answer = line.speaker.handle(request).await.map(Body::new);
    // Only a notification is accepted like this, and only one the library found
    // nothing wrong with. Without a session it does nothing more about it.
    if answer.status() == StatusCode::ACCEPTED
        && let Some(id) = given_up_by(&body)
    {
        line.underway.give_up(&asker, &id);
    }
    answer
}

#[derive(Clone)]
struct Speaker {
    gate: Gate,
    underway: Underway,
    held: Duration,
}

impl ServerHandler for Speaker {
    fn get_info(&self) -> ServerConfig {
        let server = Implementation::new("akasha-gate", env!("CARGO_PKG_VERSION"));
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(server)
            .with_instructions(INSTRUCTIONS)
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        VERSIONS.into()
    }

    async fn list_tools(
        &self,
        _page: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let offered = self.gate.offered(asker(&context)?).map_err(internal)?;
        let tools = offered
            .into_iter()
            .map(shown)
            .chain(OF_GATE.map(of_gate))
            .collect();
        // Another account can be there the next time, and each is shown what is
        // theirs, so nobody keeps it.
        Ok(ListToolsResult::with_all_items(tools)
            .with_ttl_ms(0)
            .with_cache_scope(CacheScope::Private))
    }

    async fn call_tool(
        &self,
        asked: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let asker = asker(&context)?;
        let entered = self.underway.enter(asker, context.id.clone());
        let arguments = asked.arguments.unwrap_or_default();
        let answering = async {
            if OF_GATE.contains(&&*asked.name) {
                return Ok(self.own(asker, &asked.name, arguments).await);
            }
            let offered = self.gate.offered(asker).map_err(internal)?;
            let offered = offered.into_iter().find(|one| one.name == asked.name);
            let offered = offered
                .ok_or_else(|| ErrorData::invalid_params("there is no tool of this name", None))?;
            Ok(self.pass_on(asker, offered, arguments).await)
        };
        let result = tokio::select! {
            result = answering => result?,
            // Whoever asked gave up. Gate is told so by `answering` being dropped.
            () = context.ct.cancelled() => return Err(internal(GateError::NotRunning)),
            () = entered.given_up() => return Err(internal(GateError::NotRunning)),
        };
        Ok(result
            .unwrap_or_else(|error| {
                let code = error.code();
                result_of(
                    true,
                    format!("Not done ({code}): {error}"),
                    error.to_response(),
                )
            })
            .into())
    }
}

fn asker(context: &RequestContext<RoleServer>) -> Result<&Asker, ErrorData> {
    let parts = context.extensions.get::<Parts>();
    let asker = parts.and_then(|parts| parts.extensions.get::<Asker>());
    asker.ok_or_else(|| internal(GateError::NotAllowed))
}

fn internal(error: GateError) -> ErrorData {
    ErrorData::internal_error(error.to_string(), None)
}

impl Speaker {
    async fn pass_on(
        &self,
        asker: &Asker,
        offered: Offered,
        mut arguments: JsonObject,
    ) -> Result<CallToolResult> {
        // No tool has a field of this name itself. One that seemed to change
        // something a moment ago can be called with it still.
        let said = arguments.remove("gate");
        let request = Request {
            account: offered.account,
            tool: offered.tool.name,
            arguments: arguments.into(),
            said: said.map_or_else(|| Ok(Said::default()), read_said)?,
        };
        let told = self.gate.call_on_a_line(asker, request, self.held);
        Ok(tell(told.await?))
    }

    async fn own(
        &self,
        asker: &Asker,
        tool: &str,
        arguments: JsonObject,
    ) -> Result<CallToolResult> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Nothing {}
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct One {
            call: CallId,
        }
        #[derive(Default, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        struct Some {
            state: Option<String>,
            key: Option<String>,
            limit: Option<usize>,
        }
        let arguments = arguments.into();
        let answer = match tool {
            "gate__accounts" => {
                let Nothing {} = parse(arguments)?;
                json!({ "accounts": self.gate.accounts_for(asker)? })
            }
            "gate__call" => {
                let One { call } = parse(arguments)?;
                json!({ "call": self.gate.call_state(asker, call)? })
            }
            "gate__calls" => {
                let Some { state, key, limit } = parse(arguments)?;
                let filter = Filter {
                    state,
                    key,
                    limit,
                    ..Filter::default()
                };
                json!({ "calls": self.gate.calls(asker, filter)? })
            }
            "gate__withdraw" => {
                let One { call } = parse(arguments)?;
                json!({ "withdrawn": self.gate.withdraw(asker, call).await? })
            }
            _ => return Err(GateError::UnknownAction),
        };
        Ok(result_of(false, answer.to_string(), answer))
    }
}

/// The words are for clients that show an AI nothing else.
fn result_of(is_error: bool, words: String, structured: Value) -> CallToolResult {
    let content = vec![ContentBlock::text(words)];
    let mut result = match is_error {
        true => CallToolResult::error(content),
        false => CallToolResult::success(content),
    };
    result.structured_content = Some(structured);
    result
}

fn tell(told: Told) -> CallToolResult {
    let mut gate = json!(told);
    let result = gate
        .as_object_mut()
        .and_then(|gate| gate.remove("result"))
        .unwrap_or_default();
    let Told { call, state, notes } = told;
    let (is_error, mut words) = match &state {
        State::Waiting => (
            false,
            format!("Waiting for a decision as call {call}. Do not make it again."),
        ),
        State::Done { withheld: true, .. } => (
            false,
            format!("Done as call {call}. What came of it is withheld."),
        ),
        State::Done { .. } => (false, format!("Done as call {call}.")),
        State::Stopped { hook, code, .. } => (
            true,
            format!("Not done: `{hook}` stopped call {call} ({code})."),
        ),
        State::Failed { code } => (true, format!("Not done: call {call} failed ({code}).")),
        _ => (
            true,
            format!("Nobody can tell whether call {call} was done. Look before you repeat it."),
        ),
    };
    for note in &notes {
        words += &format!("\n`{}` says: {}", note.hook, note.say);
    }
    if !result.is_null() {
        words += &format!("\n{result}");
    }
    result_of(is_error, words, json!({ "gate": gate, "result": result }))
}

/// Whether it surely changes nothing, so that nothing has to be said about it.
fn is_harmless(offered: &Offered) -> bool {
    offered.tool.reads_only == Some(true)
}

fn read_said(said: Value) -> Result<Said> {
    #[derive(Default, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Claims {
        key: Option<String>,
        reason: Option<String>,
        goes_on: bool,
        until: Option<Timestamp>,
    }
    let claims: Claims = parse(said)?;
    Ok(Said {
        reason: claims.reason,
        key: claims.key,
        goes_on: claims.goes_on,
        until: claims.until,
    })
}

/// The reason why it does not fit could quote it, so it is left out.
fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value)
        .map_err(|_| GateError::malformed("the arguments do not fit the schema of the tool"))
}

fn object(value: Value) -> JsonObject {
    match value {
        Value::Object(object) => object,
        _ => JsonObject::new(),
    }
}

fn shown(offered: Offered) -> Tool {
    let harmless = is_harmless(&offered);
    let mut schema = object(offered.tool.schema);
    if !harmless {
        let properties = schema.entry("properties").or_insert_with(|| json!({}));
        properties["gate"] = json!({
            "type": "object",
            "description": "What to tell about this call. The service does not get it.",
            "properties": {
                "key": {
                    "type": "string", "minLength": 1, "maxLength": 200,
                    "description": "Names this one call. Repeated with it, it is not made again.",
                },
                "reason": {
                    "type": "string", "maxLength": 500,
                    "description": "Why it is made, for whoever decides on it.",
                },
                "goes_on": {
                    "type": "boolean",
                    "description": "Whether your work goes on with what comes of it.",
                },
                "until": {
                    "type": "string", "format": "date-time",
                    "description": "Until when it is wanted, if nobody decided before.",
                },
            },
            "additionalProperties": false,
        });
    }
    let mut description = format!(
        "`{}` in the account `{}` of {}.",
        offered.tool.name, offered.account, offered.service
    );
    if let Some(theirs) = &offered.tool.description {
        description += &format!("\n\n{theirs}");
    }
    let mut hints = ToolAnnotations::new();
    hints.read_only_hint = offered.tool.reads_only;
    Tool::new(offered.name, description, schema).with_annotations(hints)
}

fn of_gate(name: &'static str) -> Tool {
    let one = json!({ "call": { "type": "string", "description": "The id of the call." } });
    let (description, properties, needed) = match name {
        "gate__accounts" => (
            "The accounts there are to act through.",
            json!({}),
            json!([]),
        ),
        "gate__call" => (
            "How a call of this work stands, and what came of it.",
            one,
            json!(["call"]),
        ),
        "gate__withdraw" => (
            "Takes back a call of this work that nobody has decided on yet.",
            one,
            json!(["call"]),
        ),
        _ => (
            "The calls of this work, latest first.",
            json!({
                "state": { "enum": ["waiting", "done", "stopped", "failed", "unknown"] },
                "key": { "type": "string", "description": "The key the call was made with." },
                "limit": { "type": "integer", "minimum": 1 },
            }),
            json!([]),
        ),
    };
    let schema = object(json!({
        "type": "object", "properties": properties, "required": needed,
        "additionalProperties": false,
    }));
    let hints = ToolAnnotations::new().read_only(name != "gate__withdraw");
    Tool::new(name, description, schema).with_annotations(hints)
}
