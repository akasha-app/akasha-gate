//! The boards of GitHub Projects: which one a call changes.

use super::access::NOT_IN_SCOPE;
use super::calling::{Arguments, facts, number, payload_of, text};
use super::tools::{self, Meaning};
use super::{Hub, is_pull, or_unknown, parts, string};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::rest::Trouble;
use akasha_gate_connector::service::{Plan, Reach, Reference, Target, Tool};
use akasha_gate_connector::wording::shown;
use jiff::civil::Date;
use serde_json::{Value, json};

/// The permission it takes to change a board.
pub const CHANGES: &str = "project";
/// The one it takes to look at one.
pub const LOOKS: &str = "read:project";

const BY_NUMBER: &str = "query Board($owner: String!, $number: Int!) {
  repositoryOwner(login: $owner) {
    ... on ProjectV2Owner { projectV2(number: $number) { ...Shown } }
  }
}";
const BY_ID: &str = "query BoardById($id: ID!) { node(id: $id) { ...Shown } }";
const SHOWN: &str = "fragment Shown on ProjectV2 {
  id title url public
  owner {
    ... on User { databaseId }
    ... on Organization { databaseId }
  }
  fields(first: 100) {
    nodes {
      ... on ProjectV2FieldCommon { databaseId name isIssueField }
    }
  }
}";

/// How many items one call changes.
const AT_ONCE: usize = 50;

/// What each operation needs, which the schema of its tool leaves open.
fn needs(given: &Arguments) -> &'static [&'static str] {
    match text(given, "method") {
        "update_project_item" if given.contains_key("item_id") => {
            &["project_number", "updated_field", "item_id"]
        }
        "update_project_item" => &[
            "project_number",
            "updated_field",
            "item_owner",
            "item_repo",
            "issue_number",
        ],
        "list_projects" => &[],
        "create_project" => &["owner_type", "title"],
        "get_project_field" => &["project_number", "field_id"],
        "get_project_item" => &["project_number", "item_id"],
        "get_project_status_update" => &["status_update_id"],
        "get_project_view" => &["view_id"],
        "add_project_item" => &["project_number", "item_type", "item_owner", "item_repo"],
        "update_project_items" => &["project_number", "updated_field", "items"],
        "delete_project_item" => &["project_number", "item_id"],
        "create_project_view" => &["project_number", "name", "layout"],
        "update_project_view" | "delete_project_view" => &["project_number", "view_id"],
        "create_iteration_field" => &[
            "project_number",
            "field_name",
            "iteration_duration",
            "start_date",
        ],
        _ => &["project_number"],
    }
}

/// Refuses what GitHub's server would refuse in words that do not tell whether
/// something was done.
pub fn check(given: &Arguments) -> Result<()> {
    for name in needs(given) {
        if given.get(*name).is_none_or(Value::is_null) {
            return Err(GateError::malformed(format!("arguments need `{name}`")));
        }
    }
    let items = given.get("items").and_then(Value::as_array);
    if items.is_some_and(|items| items.is_empty() || items.len() > AT_ONCE) {
        return Err(GateError::malformed(format!(
            "`items` must hold between 1 and {AT_ONCE} of them"
        )));
    }
    let of_iterations = given.get("iterations").and_then(Value::as_array);
    let of_iterations = of_iterations.into_iter().flatten();
    let dates = [given.get("start_date"), given.get("target_date")];
    let dates = dates.into_iter().flatten();
    for date in dates.chain(of_iterations.map(|one| &one["start_date"])) {
        check_date(date)?;
    }
    Ok(())
}

fn check_date(date: &Value) -> Result<()> {
    let date = date.as_str().unwrap_or_default();
    match date.len() == 10 && date.parse::<Date>().is_ok() {
        true => Ok(()),
        false => Err(GateError::malformed("a date must be written YYYY-MM-DD")),
    }
}

pub struct Board {
    pub target: Target,
    public: bool,
    url: String,
    fields: Vec<Field>,
}

struct Field {
    id: u64,
    name: String,
    /// Whether it is one of the issue, which the board only shows.
    of_issue: bool,
}

impl Board {
    fn of(shown: &Value) -> Result<Self> {
        // Something else than a board has nothing of what was asked for.
        if shown.as_object().is_none_or(|shown| shown.is_empty()) {
            return Err(GateError::UnknownTarget);
        }
        let (Some(id), Some(title), Some(owner)) = (
            shown["id"].as_str(),
            shown["title"].as_str(),
            shown["owner"]["databaseId"].as_u64(),
        ) else {
            return Err(GateError::refused("incomplete_answer"));
        };
        let fields = shown["fields"]["nodes"].as_array().into_iter().flatten();
        let field = |one: &Value| {
            Some(Field {
                id: whole(&one["databaseId"])?,
                name: string(&one["name"]),
                of_issue: one["isIssueField"] != false,
            })
        };
        Ok(Self {
            target: Target {
                // GitHub finds a board by this one alone, and not by its number
                // in the database.
                id: format!("project:{id}"),
                name: title.into(),
                within: vec![format!("owner:{owner}")],
                ..Target::default()
            },
            public: shown["public"] != false,
            url: string(&shown["url"]),
            fields: fields.filter_map(field).collect(),
        })
    }

    /// Whether what is to be set is the board's own, and nothing of the issue.
    fn is_its_own(&self, wanted: &Value) -> Result<bool> {
        let is_it = |one: &&Field| match wanted["name"].as_str() {
            Some(name) => one.name.to_lowercase() == name.to_lowercase(),
            None => whole(&wanted["id"]) == Some(one.id),
        };
        let mut found = self.fields.iter().filter(is_it).peekable();
        match found.peek() {
            Some(_) => Ok(found.all(|field| !field.of_issue)),
            None => Err(GateError::malformed("the board has no such field")),
        }
    }
}

/// GitHub gives a large number as a text.
fn whole(value: &Value) -> Option<u64> {
    let of_number = |one: &Value| one.as_f64().map(|one| one as u64);
    match value {
        Value::String(text) => text.parse().ok(),
        value => value.as_u64().or_else(|| of_number(value)),
    }
}

/// Boards are asked for as one thing among others that the token may not do.
fn or_missing(trouble: Trouble) -> GateError {
    match trouble {
        Trouble::Refused(NOT_IN_SCOPE) => GateError::MissingPermission(CHANGES.into()),
        trouble => or_unknown(trouble),
    }
}

impl Hub {
    /// Refuses what the token may not do. GitHub would refuse it as well, and
    /// not say so in a way that tells what the person can do about it.
    pub(super) async fn check_may(&self, tool: &str) -> Result<()> {
        let needs = tools::needs(tool);
        if needs.is_empty() {
            return Ok(());
        }
        if self.access.may(needs).is_none() {
            self.access.get(&["user"], &[]).await?;
        }
        match self.access.may(needs) {
            Some(false) => Err(GateError::MissingPermission(CHANGES.into())),
            _ => Ok(()),
        }
    }

    pub(super) async fn board(&self, owner: &str, number: &str) -> Result<Board> {
        parts(&format!("{owner}/x"))?;
        let number: u32 = number.parse().map_err(|_| GateError::UnknownTarget)?;
        let given = json!({ "owner": owner, "number": number });
        let found = self.look_up(BY_NUMBER, given).await?;
        Board::of(&found["repositoryOwner"]["projectV2"])
    }

    pub(super) async fn board_by_id(&self, id: &str) -> Result<Board> {
        let found = self.look_up(BY_ID, json!({ "id": id })).await?;
        Board::of(&found["node"])
    }

    async fn look_up(&self, query: &str, given: Value) -> Result<Value> {
        let query = format!("{query}\n{SHOWN}");
        self.access.query(&query, given).await.map_err(or_missing)
    }

    pub(super) async fn plan_on_board(
        &self,
        tool: &Tool,
        given: &Arguments,
        meaning: &Meaning,
    ) -> Result<Plan> {
        let method = text(given, "method");
        let number = number(given, "project_number")?;
        let board = self.board(text(given, "owner"), &number).await?;
        let mut payload = payload_of(tool, given);
        let is_on_board = match method {
            "update_project_item" | "update_project_items" => {
                board.is_its_own(&given["updated_field"])?
            }
            _ => true,
        };
        let mut shows = shown(given);
        if method == "add_project_item" {
            let issue = self.added(given).await?;
            payload["link"] = issue["html_url"].clone();
            shows = format!("Now called: {}\n\n{shows}", string(&issue["title"]));
        }
        let mut facts = facts(meaning);
        facts.reaches_others = (is_on_board && board.public).then_some(true);
        let reach = Reach {
            kind: "public board, open to everyone on the internet".into(),
            public: true,
            ..Reach::default()
        };
        Ok(Plan {
            knows_tool: true,
            action: tool.name.clone(),
            reach: (is_on_board && board.public).then_some(reach),
            facts,
            summary: format!("{} {} in your name", meaning.what, board.url),
            notifies: is_on_board.then(Vec::new),
            shows,
            payload,
            text_at: None,
            target: is_on_board.then_some(board.target),
            claimed: Default::default(),
        })
    }

    /// The issue or pull request that is put on a board.
    async fn added(&self, given: &Arguments) -> Result<Value> {
        let repo = format!("{}/{}", text(given, "item_owner"), text(given, "item_repo"));
        let wants_pull = text(given, "item_type") == "pull_request";
        let field = match wants_pull {
            true => "pull_request_number",
            false => "issue_number",
        };
        let issue = self.issue(&repo, &number(given, field)?).await?;
        match is_pull(&issue) == wants_pull {
            true => Ok(issue),
            false => Err(GateError::malformed(
                "`item_type` is not what stands under this number",
            )),
        }
    }
}

/// Names what a call put on a board.
pub fn put(payload: &Value, answer: &Value) -> Option<Reference> {
    Some(Reference {
        id: format!("project_item:{}", whole(&answer["full_database_id"])?),
        link: payload["link"].as_str().map(Into::into),
    })
}

/// What an error says that GitHub's server gave before it changed anything: a
/// name it could not find, or that none of the items could be changed.
pub fn refusal(error: &Value) -> Option<Trouble> {
    if error["error"].is_string() {
        return Some(Trouble::Refused("invalid"));
    }
    let is_none = |count: &str| error[count] == 0;
    (is_none("succeeded") && is_none("unknown")).then_some(Trouble::Refused("refused"))
}
