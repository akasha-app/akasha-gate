//! The boards of GitHub Projects: what a call does to one, and what is on it.

mod news;

use super::access::NOT_IN_SCOPE;
use super::calling::{Arguments, facts, number, payload_of, text};
use super::tools::{self, Meaning};
use super::{Hub, is_pull, or_unknown, parts, string};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::rest::Trouble;
use akasha_gate_connector::service::{Plan, Reach, Reference, Target, Tool};
use akasha_gate_connector::wording::fingerprint;
use jiff::civil::Date;
use serde_json::{Map, Value, json};

pub use news::*;

/// The permission it takes to change a board.
pub const CHANGES: &str = "project";
/// The one it takes to look at one.
pub const LOOKS: &str = "read:project";
/// How many pages of what is on a board are read.
const ITEMS: usize = 10;
/// How many items one call changes.
const AT_ONCE: usize = 50;

const BOARD: &str = "query Board($owner: String!, $number: Int!) {
  repositoryOwner(login: $owner) {
    ... on User { databaseId }
    ... on Organization { databaseId }
    ... on ProjectV2Owner { projectV2(number: $number) { ...Board } }
  }
}";
/// The open ones cannot be asked for alone.
const OWN: &str = "query Boards($after: String) {
  viewer {
    databaseId
    projectsV2(
      first: 100, after: $after, orderBy: { field: UPDATED_AT, direction: DESC }
    ) {
      nodes { ...Board }
      pageInfo { hasNextPage endCursor }
    }
  }
}";
/// The boards an issue or a pull request is on.
const PLACES: &str = "query Places($content: ID!) {
  node(id: $content) {
    ... on Issue { projectItems(first: 100) { nodes { project { fullDatabaseId } } } }
    ... on PullRequest { projectItems(first: 100) { nodes { project { fullDatabaseId } } } }
  }
}";
const OF_BOARD: &str = "
fragment Board on ProjectV2 {
  id fullDatabaseId title url public closed
  fields(first: 100) {
    nodes {
      ... on ProjectV2FieldCommon { databaseId name dataType isIssueField }
      ... on ProjectV2SingleSelectField { options { id name } }
    }
  }
}";

/// Asks for items, those of a whole board or some of them.
fn asking_items(what: &str) -> String {
    let field = "field { ... on ProjectV2FieldCommon { databaseId } }";
    format!(
        "{what}
fragment People on UserConnection {{ nodes {{ databaseId login }} }}
fragment Item on ProjectV2Item {{
  id fullDatabaseId type project {{ id }} isArchived createdAt updatedAt
  creator {{
    __typename login
    ... on User {{ databaseId }}
    ... on Bot {{ databaseId }}
  }}
  content {{
    ... on DraftIssue {{ title body assignees(first: 20) {{ ...People }} }}
    ... on Issue {{
      title number url closed repository {{ nameWithOwner }}
      assignees(first: 20) {{ ...People }}
    }}
    ... on PullRequest {{
      title number url closed repository {{ nameWithOwner }}
      assignees(first: 20) {{ ...People }}
    }}
  }}
  fieldValues(first: 50) {{
    nodes {{
      ... on ProjectV2ItemFieldTextValue {{ text {field} }}
      ... on ProjectV2ItemFieldNumberValue {{ number {field} }}
      ... on ProjectV2ItemFieldDateValue {{ date {field} }}
      ... on ProjectV2ItemFieldSingleSelectValue {{ name optionId {field} }}
      ... on ProjectV2ItemFieldIterationValue {{ iterationId {field} }}
      ... on ProjectV2ItemFieldMultiSelectValue {{ options {{ id }} {field} }}
      ... on ProjectV2ItemIssueFieldValue {{
        {field}
        issueFieldValue {{
          ... on IssueFieldTextValue {{ text: value }}
          ... on IssueFieldNumberValue {{ number: value }}
          ... on IssueFieldDateValue {{ date: value }}
          ... on IssueFieldSingleSelectValue {{ optionId }}
          ... on IssueFieldMultiSelectValue {{ options {{ name }} }}
        }}
      }}
    }}
  }}
}}"
    )
}

const ALL: &str = "query Items(
  $board: ID!, $after: String, $states: [ProjectV2ItemArchivedState!]!
) {
  node(id: $board) {
    ... on ProjectV2 {
      items(first: 100, after: $after, archivedStates: $states) {
        nodes { ...Item }
        pageInfo { hasNextPage endCursor }
      }
    }
  }
}";
const SOME: &str = "query Some($items: [ID!]!) { nodes(ids: $items) { ...Item } }";

/// What each operation needs, which the schema of its tool leaves open.
fn needs(method: &str) -> &'static [&'static str] {
    match method {
        "list_projects" => &[],
        "create_project" => &["owner_type", "title"],
        "get_project_field" => &["project_number", "field_id"],
        "get_project_item" => &["project_number", "item_id"],
        "get_project_status_update" => &["status_update_id"],
        "get_project_view" => &["view_id"],
        "add_project_item" => &["project_number", "item_type", "item_owner", "item_repo"],
        "update_project_item" => &["project_number", "updated_field"],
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
    for name in needs(text(given, "method")) {
        if given.get(*name).is_none_or(Value::is_null) {
            return Err(GateError::malformed(format!("arguments need `{name}`")));
        }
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
    node: String,
    public: bool,
    url: String,
    fields: Vec<Field>,
}

struct Field {
    id: u64,
    name: String,
    kind: String,
    /// Whether it is one of the issue, which the board only shows.
    of_issue: bool,
    /// The ids and the names of what can be chosen.
    options: Vec<(String, String)>,
}

impl Board {
    fn of(owner: &Value) -> Result<Self> {
        let shown = &owner["projectV2"];
        if shown.is_null() {
            return Err(GateError::UnknownTarget);
        }
        let (Some(id), Some(node), Some(title), Some(owner)) = (
            whole(&shown["fullDatabaseId"]),
            shown["id"].as_str(),
            shown["title"].as_str(),
            owner["databaseId"].as_u64(),
        ) else {
            return Err(GateError::refused("incomplete_answer"));
        };
        let fields = shown["fields"]["nodes"].as_array().into_iter().flatten();
        let field = |one: &Value| {
            let options = one["options"].as_array().into_iter().flatten();
            Some(Field {
                id: whole(&one["databaseId"])?,
                name: string(&one["name"]),
                kind: string(&one["dataType"]),
                of_issue: one["isIssueField"] != false,
                options: options
                    .map(|one| (string(&one["id"]), string(&one["name"])))
                    .collect(),
            })
        };
        Ok(Self {
            target: Target {
                id: format!("project:{id}"),
                name: title.into(),
                within: vec![format!("owner:{owner}")],
                ..Target::default()
            },
            node: node.into(),
            public: shown["public"] != false,
            url: string(&shown["url"]),
            fields: fields.filter_map(field).collect(),
        })
    }

    /// The field that is to be set, where it can be set to that.
    fn field(&self, wanted: &Value) -> Result<&Field> {
        let is_it = |one: &&Field| match wanted["name"].as_str() {
            Some(name) => one.name.to_lowercase() == name.to_lowercase(),
            None => whole(&wanted["id"]) == Some(one.id),
        };
        let mut found = self.fields.iter().filter(is_it);
        let field = match (found.next(), found.next()) {
            (Some(field), None) => field,
            (None, _) => return Err(GateError::malformed("the board has no such field")),
            _ => {
                return Err(GateError::malformed(
                    "the board has several fields of this name; give the id of one",
                ));
            }
        };
        match (field.kind.as_str(), &wanted["value"]) {
            (_, Value::Null) => {}
            ("DATE", date) => check_date(date)?,
            ("SINGLE_SELECT", chosen) => {
                let chosen = chosen.as_str().unwrap_or_default().to_lowercase();
                let mut options = field.options.iter();
                if !options.any(|(id, name)| *id == chosen || name.to_lowercase() == chosen) {
                    return Err(GateError::malformed("the field has no such option"));
                }
            }
            _ => {}
        }
        Ok(field)
    }

    /// Names a field of the board by what stays, so that a call that waits for
    /// somebody to judge it cannot come to change another one of that name.
    fn pin(&self, field: &Field, wanted: &Value) -> Value {
        let mut value = wanted["value"].clone();
        if let Some(chosen) = value.as_str().filter(|_| field.kind == "SINGLE_SELECT") {
            let is_it =
                |(_, name): &&(String, String)| name.to_lowercase() == chosen.to_lowercase();
            if let Some((id, _)) = field.options.iter().find(is_it) {
                value = id.as_str().into();
            }
        }
        json!({ "id": field.id, "value": value })
    }
}

impl Field {
    /// Whether what it holds is the board's own, and nothing of the issue.
    fn is_the_boards(&self) -> bool {
        !self.of_issue
            && [
                "TEXT",
                "NUMBER",
                "DATE",
                "SINGLE_SELECT",
                "ITERATION",
                "MULTI_SELECT",
            ]
            .contains(&self.kind.as_str())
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

/// How a call names an item.
enum Wanted {
    Node(String),
    Id(u64),
    Issue(String, u64),
}

impl Wanted {
    fn of(given: &Arguments) -> Result<Self> {
        if let Some(node) = given.get("node_id").and_then(Value::as_str) {
            return Ok(Self::Node(node.into()));
        }
        if given.contains_key("item_id") {
            let id = number(given, "item_id")?;
            return Ok(Self::Id(id.parse().unwrap_or_default()));
        }
        let repo = format!("{}/{}", text(given, "item_owner"), text(given, "item_repo"));
        if repo.starts_with('/') || repo.ends_with('/') {
            return Err(GateError::malformed(
                "an item is named by `item_id`, or by `item_owner`, `item_repo` and `issue_number`",
            ));
        }
        let number = number(given, "issue_number")?;
        Ok(Self::Issue(repo, number.parse().unwrap_or_default()))
    }

    fn is(&self, item: &Value) -> bool {
        match self {
            Self::Node(node) => item["id"] == node.as_str(),
            Self::Id(id) => whole(&item["fullDatabaseId"]) == Some(*id),
            Self::Issue(repo, number) => {
                let content = &item["content"];
                let there = content["repository"]["nameWithOwner"].as_str();
                item["type"] == "ISSUE"
                    && content["number"] == *number
                    && there.is_some_and(|there| there.eq_ignore_ascii_case(repo))
            }
        }
    }
}

/// Tells what a field of an item holds from anything else it can hold.
fn held(item: &Value, field: &Value) -> String {
    let mut values = item["fieldValues"]["nodes"]
        .as_array()
        .into_iter()
        .flatten();
    let value = values.find(|one| one["field"]["databaseId"] == *field && !field.is_null());
    fingerprint(&[&value.map(value_of).unwrap_or_default()])
}

/// What it is, whatever it is called.
fn value_of(shown: &Value) -> Value {
    let one = match &shown["issueFieldValue"] {
        Value::Null => shown,
        of_issue => of_issue,
    };
    let kinds = [
        "optionId",
        "iterationId",
        "date",
        "number",
        "text",
        "options",
    ];
    let value = |kind| match &one[kind] {
        // `3` and `3.0` are one number.
        Value::Number(number) => number.as_f64().into(),
        // In whatever order they were chosen.
        Value::Array(options) => {
            let mut options = options.clone();
            options.sort_by_key(Value::to_string);
            options.into()
        }
        other => other.clone(),
    };
    kinds.map(value).to_vec().into()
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
        let query = format!("{BOARD}{OF_BOARD}");
        let found = self.access.query(&query, given).await.map_err(or_missing)?;
        Board::of(&found["repositoryOwner"])
    }

    /// What is on a board in one of these states, and whether that is all.
    async fn items_of(&self, board: &Board, states: &[&str]) -> Result<(Vec<Value>, bool)> {
        let mut found = Vec::new();
        let mut after = Value::Null;
        for _ in 0..ITEMS {
            let given = json!({ "board": board.node, "after": after, "states": states });
            let came = self.access.query(&asking_items(ALL), given).await;
            let mut page = came.map_err(or_missing)?["node"]["items"].take();
            match page["nodes"].take() {
                Value::Array(items) => found.extend(items),
                _ => return Err(GateError::refused("incomplete_answer")),
            }
            if page["pageInfo"]["hasNextPage"] != true {
                return Ok((found, true));
            }
            after = page["pageInfo"]["endCursor"].take();
        }
        Ok((found, false))
    }

    /// Those of these items there are.
    async fn items_by_id(&self, nodes: &Value) -> Result<Vec<Value>, Trouble> {
        let given = json!({ "items": nodes });
        let mut found = self.access.query(&asking_items(SOME), given).await?;
        match found["nodes"].take() {
            Value::Array(mut items) => {
                items.retain(|item| !item.is_null());
                Ok(items)
            }
            _ => Err(Trouble::Unclear),
        }
    }

    pub(super) async fn plan_on_board(
        &self,
        tool: &Tool,
        given: &Arguments,
        meaning: &Meaning,
    ) -> Result<Plan> {
        let method = text(given, "method");
        let changes_items = ["update_project_item", "update_project_items"].contains(&method);
        let number = number(given, "project_number")?;
        let board = self.board(text(given, "owner"), &number).await?;
        let mut payload = payload_of(tool, given);
        let mut is_on_board = true;
        if changes_items {
            let field = board.field(&given["updated_field"])?;
            is_on_board = field.is_the_boards();
            payload["field"] = field.id.into();
            if is_on_board {
                let pinned = board.pin(field, &given["updated_field"]);
                payload["arguments"]["updated_field"] = pinned;
            }
        }
        let mut titles = Vec::new();
        if method == "add_project_item" {
            let issue = self.added(given).await?;
            payload["link"] = issue["html_url"].clone();
            payload["node"] = issue["node_id"].clone();
            titles.push(string(&issue["title"]));
        }
        if changes_items || method == "delete_project_item" {
            let items = given.get("items").and_then(Value::as_array);
            let wanted: Vec<Wanted> = match items.filter(|_| method == "update_project_items") {
                Some(items) => items
                    .iter()
                    .filter_map(Value::as_object)
                    .map(Wanted::of)
                    .collect::<Result<_>>()?,
                None => vec![Wanted::of(given)?],
            };
            if wanted.is_empty() || wanted.len() > AT_ONCE {
                return Err(GateError::malformed(format!(
                    "`items` must hold between 1 and {AT_ONCE} of them"
                )));
            }
            let (items, is_all) = self.items_of(&board, &["ARCHIVED", "NOT_ARCHIVED"]).await?;
            let mut before = Map::new();
            for wanted in wanted {
                let found = items.iter().find(|item| wanted.is(item)).cloned();
                let item = match (found, &wanted) {
                    (Some(item), _) => item,
                    (None, Wanted::Node(node)) if !is_all => {
                        let found = self.items_by_id(&json!([node])).await;
                        let mut found = found.map_err(or_missing)?.into_iter();
                        let is_here = |item: &Value| item["project"]["id"] == board.node.as_str();
                        found.find(is_here).ok_or(GateError::UnknownTarget)?
                    }
                    (None, _) if is_all => return Err(GateError::UnknownTarget),
                    (None, _) => {
                        return Err(GateError::malformed(
                            "the board holds more than can be looked through; name the item by \
                             `node_id` in `update_project_items`",
                        ));
                    }
                };
                before.insert(string(&item["id"]), held(&item, &payload["field"]).into());
                titles.push(string(&item["content"]["title"]));
            }
            payload["items"] = before.into();
        }
        titles.retain(|title| !title.is_empty());
        let mut shows = tools::shown(given);
        if !titles.is_empty() {
            shows = format!("Now called: {}\n\n{shows}", titles.join("\n"));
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

    /// Looks whether the items still hold what they held when whoever judges it
    /// was asked, and returns them. Nothing has left yet, whatever comes of this.
    pub(super) async fn check_items(&self, payload: &Value) -> Result<Vec<Value>, Trouble> {
        let Some(before) = payload["items"].as_object().filter(|one| !one.is_empty()) else {
            return Ok(Vec::new());
        };
        // One of the issue goes by its name, which can be another's by now.
        let given = &payload["arguments"];
        let wanted = &given["updated_field"];
        if wanted["name"].is_string() {
            let board = self.board_of(given).await?;
            let there = board.field(wanted).map(|field| json!(field.id)).ok();
            if there.as_ref() != Some(&payload["field"]) {
                return Err(Trouble::Refused("changed_meanwhile"));
            }
        }
        let nodes: Vec<&String> = before.keys().collect();
        let found = match self.items_by_id(&json!(nodes)).await {
            Ok(found) => found,
            Err(Trouble::Refused(why)) => return Err(Trouble::Refused(why)),
            Err(_) => return Err(Trouble::NeverLeft),
        };
        for (node, before) in before {
            let Some(item) = found.iter().find(|item| item["id"] == node.as_str()) else {
                return Err(Trouble::Refused("target_gone"));
            };
            if held(item, &payload["field"]) != *before {
                return Err(Trouble::Refused("changed_meanwhile"));
            }
        }
        Ok(found)
    }

    /// Names what a call made on a board, or the board it made.
    pub(super) async fn made_on_board(
        &self,
        given: &Arguments,
        payload: &Value,
        answer: &Value,
    ) -> Option<Reference> {
        let link = |link: &Value| link.as_str().map(Into::into);
        match text(given, "method") {
            "add_project_item" => Some(Reference {
                id: format!("project_item:{}", whole(&answer["full_database_id"])?),
                link: link(&payload["link"]),
            }),
            "create_project" => {
                let number = answer["number"].to_string();
                let made = self.board(text(given, "owner"), &number).await.ok()?;
                Some(Reference {
                    id: made.target.id,
                    link: link(&answer["url"]),
                })
            }
            _ => None,
        }
    }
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
