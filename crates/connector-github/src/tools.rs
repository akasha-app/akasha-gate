//! What the tools of GitHub's MCP server mean, as its source and its
//! documentation tell, and how they have to look for that to hold.

use super::boards::{CHANGES, LOOKS};
use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::service::Tool;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Where a call has its effect, or what it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The repository that `owner` and `repo` name.
    Repo,
    /// The board that `owner` and `project_number` name.
    Board,
    /// Whoever this argument names.
    Owner(&'static str),
    /// Whoever this argument names, or the person where it is left out.
    OwnerOrPerson(&'static str),
    /// GitHub as a whole.
    Everywhere,
    /// It may be somewhere the arguments do not say.
    Unknown,
}

/// What a call makes that arrives as news again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Makes {
    Nothing,
    Issue,
    Pull,
    Comment,
    CodeComment,
}

#[derive(Debug, Clone)]
pub struct Meaning {
    pub reads: bool,
    pub place: Place,
    pub reaches_others: Option<bool>,
    pub can_be_undone: Option<bool>,
    pub what: &'static str,
    /// The arguments whose texts can call somebody, and those that name people.
    /// Unset where others are told too.
    pub notifies: Option<(&'static [&'static str], &'static [&'static str])>,
    /// The argument with the number of the issue or pull request it changes.
    pub item: Option<&'static str>,
    pub makes: Makes,
    /// Whether GitHub's server makes a single request for it, so that a refusal
    /// of GitHub's says that nothing was done.
    pub is_one_request: bool,
}

/// The arguments of each tool, with `*` after what is required. Copied from the
/// snapshots in `pkg/github/__toolsnaps__` of
/// <https://github.com/github/github-mcp-server>, commit abadc771.
const SHAPES: &[(&str, &str)] = &[
    ("get_me", ""),
    ("get_team_members", "org*:string team_slug*:string"),
    ("get_teams", "user:string"),
    (
        "assign_copilot_to_issue",
        "base_ref:string custom_instructions:string issue_number*:number owner*:string \
         repo*:string",
    ),
    (
        "request_copilot_review",
        "owner*:string pullNumber*:number repo*:string",
    ),
    (
        "add_issue_comment",
        "body:string comment_id:integer issue_number*:number owner*:string reaction:string \
         repo*:string",
    ),
    ("get_label", "name*:string owner*:string repo*:string"),
    (
        "issue_read",
        "issue_number*:number \
         method*:string[get|get_comments|get_sub_issues|get_parent|get_labels] owner*:string \
         page:number perPage:number repo*:string",
    ),
    (
        "issue_write",
        "assignees:array<string> body:string duplicate_of:number \
         issue_fields:array<object{delete:boolean,field_name*:string,field_option_name:string,\
         value:string|number|boolean}> issue_number:number labels:array<string> \
         method*:string[create|update] milestone:number owner*:string parent_issue_number:number \
         parent_owner:string parent_repo:string repo*:string state:string state_reason:string \
         status:string title:string type:string|null",
    ),
    ("list_issue_fields", "owner*:string repo:string"),
    ("list_issue_types", "owner*:string repo:string"),
    (
        "list_issues",
        "after:string direction:string \
         field_filters:array<object{field_name*:string,value*:string}> fields:array<string> \
         labels:array<string> orderBy:string owner*:string perPage:number repo*:string \
         since:string state:string",
    ),
    (
        "search_issues",
        "fields:array<string> order:string owner:string page:number perPage:number query*:string \
         repo:string sort:string",
    ),
    (
        "sub_issue_write",
        "after_id:number before_id:number issue_number*:number method*:string owner*:string \
         replace_parent:boolean repo*:string sub_issue_id*:number",
    ),
    (
        "update_issue_comment",
        "body*:string comment_id*:integer owner*:string repo*:string",
    ),
    (
        "update_issue_status",
        "duplicate_of:number issue_number*:number owner*:string repo*:string status*:string",
    ),
    (
        "add_comment_to_pending_review",
        "body*:string line:number owner*:string path*:string pullNumber*:number repo*:string \
         side:string startLine:number startSide:string subjectType*:string",
    ),
    (
        "add_reply_to_pull_request_comment",
        "body:string commentId*:number owner*:string pullNumber:number reaction:string \
         repo*:string",
    ),
    (
        "create_pull_request",
        "base*:string body:string draft:boolean head*:string maintainer_can_modify:boolean \
         owner*:string repo*:string reviewers:array<string> title*:string",
    ),
    (
        "list_pull_requests",
        "base:string direction:string fields:array<string> head:string owner*:string page:number \
         perPage:number repo*:string sort:string state:string",
    ),
    (
        "merge_pull_request",
        "commit_message:string commit_title:string expectedHeadSha:string merge_method:string \
         owner*:string pullNumber*:number repo*:string",
    ),
    (
        "pull_request_read",
        "after:string method*:string[get|get_diff|get_status|get_files|get_commits|\
         get_review_comments|get_reviews|get_comments|get_check_runs] owner*:string page:number \
         perPage:number pullNumber*:number repo*:string",
    ),
    (
        "pull_request_review_write",
        "body:string commitID:string event:string \
         method*:string[create|submit_pending|delete_pending|resolve_thread|unresolve_thread] \
         owner*:string pullNumber*:number repo*:string resolutionReason:string threadId:string",
    ),
    (
        "search_pull_requests",
        "fields:array<string> order:string owner:string page:number perPage:number query*:string \
         repo:string sort:string",
    ),
    (
        "update_pull_request",
        "base:string body:string draft:boolean maintainer_can_modify:boolean owner*:string \
         pullNumber*:number repo*:string reviewers:array<string> state:string title:string",
    ),
    (
        "update_pull_request_branch",
        "expectedHeadSha:string owner*:string pullNumber*:number repo*:string",
    ),
    (
        "create_branch",
        "branch*:string from_branch:string owner*:string repo*:string",
    ),
    (
        "create_or_update_file",
        "allow_symlink_write:boolean branch*:string content*:string message*:string owner*:string \
         path*:string repo*:string sha:string",
    ),
    (
        "create_repository",
        "autoInit:boolean description:string name*:string organization:string private:boolean",
    ),
    (
        "delete_file",
        "branch*:string message*:string owner*:string path*:string repo*:string",
    ),
    ("delete_repository", "owner*:string repo*:string"),
    (
        "fork_repository",
        "organization:string owner*:string repo*:string",
    ),
    (
        "get_commit",
        "detail:string owner*:string page:number perPage:number repo*:string sha*:string",
    ),
    (
        "get_file_blame",
        "after:string end_line:number owner*:string path*:string perPage:number ref:string \
         repo*:string start_line:number",
    ),
    (
        "get_file_contents",
        "fields:array<string> owner*:string path:string ref:string repo*:string sha:string",
    ),
    ("get_latest_release", "owner*:string repo*:string"),
    (
        "get_release_by_tag",
        "owner*:string repo*:string tag*:string",
    ),
    ("get_tag", "owner*:string repo*:string tag*:string"),
    (
        "list_branches",
        "owner*:string page:number perPage:number repo*:string",
    ),
    (
        "list_commits",
        "author:string fields:array<string> owner*:string page:number path:string perPage:number \
         repo*:string sha:string since:string until:string",
    ),
    (
        "list_releases",
        "fields:array<string> owner*:string page:number perPage:number repo*:string",
    ),
    (
        "list_repository_collaborators",
        "affiliation:string owner*:string page:number perPage:number repo*:string",
    ),
    (
        "list_tags",
        "owner*:string page:number perPage:number repo*:string",
    ),
    (
        "push_files",
        "branch*:string files*:array<object{content*:string,path*:string}> message*:string \
         owner*:string repo*:string",
    ),
    (
        "search_code",
        "fields:array<string> order:string page:number perPage:number query*:string sort:string",
    ),
    (
        "search_commits",
        "order:string page:number perPage:number query*:string sort:string",
    ),
    (
        "search_repositories",
        "minimal_output:boolean order:string page:number perPage:number query*:string sort:string",
    ),
    (
        "search_users",
        "order:string page:number perPage:number query*:string sort:string",
    ),
    (
        "projects_get",
        "field_id:number field_names:array<string> fields:array<string> item_id:number \
         method*:string[get_project|get_project_field|get_project_item|\
         get_project_status_update|get_project_view] owner:string \
         owner_type:string[user|org] project_number:number status_update_id:string \
         view_id:string",
    ),
    (
        "projects_list",
        "after:string before:string field_names:array<string> fields:array<string> \
         method*:string[list_projects|list_project_fields|list_project_items|\
         list_project_status_updates|list_project_views] owner*:string \
         owner_type:string[user|org] perPage:number project_number:number query:string",
    ),
    (
        "projects_write",
        "body:string field_name:string filter:string|null issue_number:number item_id:number \
         item_owner:string item_repo:string item_type:string[issue|pull_request] \
         items:array<object(object{node_id*:string}|object{item_id*:integer}|\
         object{issue_number*:integer,item_owner*:string,item_repo*:string})> \
         iteration_duration:number \
         iterations:array<object{duration*:number,start_date*:string,title*:string}> \
         layout:string method*:string[add_project_item|update_project_item|\
         update_project_items|delete_project_item|create_project_status_update|\
         create_project_view|update_project_view|delete_project_view|create_project|\
         create_iteration_field] name:string owner*:string owner_type:string[user|org] \
         project_number:number pull_request_number:number start_date:string status:string \
         target_date:string title:string \
         updated_field:object(object{id*:integer,value*:any}|object{name*:string,value*:any}) \
         view_id:string visible_field_names:array<string> visible_fields:array<string>",
    ),
];

/// Arguments of a reading that hold the words of whoever asks.
pub const WORDS: &[&str] = &["query", "field_filters"];

/// The permissions of which a tool needs one, besides what every account has.
pub fn needs(tool: &str) -> &'static [&'static str] {
    match tool {
        "projects_get" | "projects_list" => &[CHANGES, LOOKS],
        "projects_write" => &[CHANGES],
        _ => &[],
    }
}

struct Argument {
    is_required: bool,
    shape: &'static str,
    /// The values that are known, where a new one changes what the tool does.
    values: Option<Vec<&'static str>>,
}

fn arguments_of(tool: &str) -> Option<BTreeMap<&'static str, Argument>> {
    let (_, shapes) = SHAPES.iter().find(|(name, _)| *name == tool)?;
    let argument = |text: &'static str| {
        let (name, shape) = text.split_once(':')?;
        let (shape, values) = match shape.strip_suffix(']').and_then(|one| one.split_once('[')) {
            Some((shape, values)) => (shape, Some(values.split('|').collect())),
            None => (shape, None),
        };
        let argument = Argument {
            is_required: name.ends_with('*'),
            shape,
            values,
        };
        Some((name.trim_end_matches('*'), argument))
    };
    shapes.split_whitespace().map(argument).collect()
}

/// What a schema takes, in the way of the table above.
fn shape_of(schema: &Value) -> String {
    let one = |kind: &str| match kind {
        "array" => format!("array<{}>", shape_of(&schema["items"])),
        "object" if schema["properties"].is_object() => {
            let required = required(schema);
            let mut parts: Vec<String> = schema["properties"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, part)| {
                    let mark = if required.contains(&name.as_str()) {
                        "*"
                    } else {
                        ""
                    };
                    format!("{name}{mark}:{}", shape_of(part))
                })
                .collect();
            parts.sort();
            format!("object{{{}}}", parts.join(","))
        }
        "object" if schema["oneOf"].is_array() => {
            let ways = schema["oneOf"].as_array().into_iter().flatten();
            let ways: Vec<String> = ways.map(shape_of).collect();
            format!("object({})", ways.join("|"))
        }
        kind => kind.into(),
    };
    let all = |list: &[Value], shape: &dyn Fn(&Value) -> String| {
        list.iter().map(shape).collect::<Vec<_>>().join("|")
    };
    match (&schema["type"], &schema["anyOf"]) {
        (Value::String(kind), _) => one(kind),
        (Value::Array(kinds), _) => all(kinds, &|kind| one(kind.as_str().unwrap_or("any"))),
        (_, Value::Array(kinds)) => all(kinds, &shape_of),
        _ => "any".into(),
    }
}

fn required(schema: &Value) -> Vec<&str> {
    let list = schema["required"].as_array().into_iter().flatten();
    list.filter_map(Value::as_str).collect()
}

/// Whether a tool still takes what the table says, as far as that says what the
/// tool does.
fn looks_as_known(tool: &Tool, known: &BTreeMap<&str, Argument>) -> bool {
    let there = &tool.schema["properties"];
    let is_same = |(name, argument): (&&str, &Argument)| match there.get(name) {
        Some(schema) => {
            let is_known = |known: &Vec<&str>, value: &Value| {
                value.as_str().is_some_and(|one| known.contains(&one))
            };
            shape_of(schema) == argument.shape
                && argument.values.as_ref().is_none_or(|known| {
                    // Without a list it takes anything.
                    let values = schema["enum"].as_array();
                    values.is_some_and(|all| all.iter().all(|value| is_known(known, value)))
                })
        }
        None => !argument.is_required,
    };
    known.iter().all(is_same)
        && required(&tool.schema)
            .iter()
            .all(|name| known.get(name).is_some_and(|one| one.is_required))
}

/// Whether a tool only reads, whatever its arguments. Unset where that is not
/// known, or no longer.
pub fn reads_only(tool: &Tool) -> Option<bool> {
    let known = arguments_of(&tool.name)?;
    looks_as_known(tool, &known).then(|| reading(&tool.name).is_some())
}

fn reading(tool: &str) -> Option<Place> {
    Some(match tool {
        "get_me"
        | "get_teams"
        | "search_issues"
        | "search_pull_requests"
        | "search_code"
        | "search_commits"
        | "search_repositories"
        | "search_users" => Place::Everywhere,
        "get_team_members" => Place::Owner("org"),
        "list_issue_fields" | "list_issue_types" => Place::Owner("owner"),
        "get_label"
        | "issue_read"
        | "list_issues"
        | "list_pull_requests"
        | "pull_request_read"
        | "get_commit"
        | "get_file_blame"
        | "get_file_contents"
        | "get_latest_release"
        | "get_release_by_tag"
        | "get_tag"
        | "list_branches"
        | "list_commits"
        | "list_releases"
        | "list_repository_collaborators"
        | "list_tags" => Place::Repo,
        "projects_get" | "projects_list" => Place::Board,
        _ => return None,
    })
}

/// What this call does. Nothing where the tool is not known, does not look as it
/// did, or is given something the table knows nothing of.
pub fn meaning(tool: &Tool, given: &Map<String, Value>) -> Option<Meaning> {
    let known = arguments_of(&tool.name)?;
    let there = tool.schema["properties"].as_object()?;
    let is_known = |name: &String| known.contains_key(name.as_str()) && there.contains_key(name);
    let has_all = known
        .iter()
        .all(|(name, one)| !one.is_required || given.contains_key(*name));
    let is_told = looks_as_known(tool, &known) && has_all && given.keys().all(is_known);
    if !is_told {
        return None;
    }
    if let Some(place) = reading(&tool.name) {
        let place = match given.contains_key("repo") && place != Place::Everywhere {
            true => Place::Repo,
            false => match given.get("method").and_then(Value::as_str) {
                Some("list_projects") => Place::Owner("owner"),
                // They are named by an id alone, which can be one of any board.
                Some("get_project_status_update" | "get_project_view") => Place::Everywhere,
                _ => place,
            },
        };
        return Some(Meaning {
            reads: true,
            place,
            reaches_others: Some(false),
            can_be_undone: Some(true),
            what: "Read",
            notifies: Some((&[], &[])),
            item: None,
            makes: Makes::Nothing,
            is_one_request: false,
        });
    }
    writing(&tool.name, given)
}

fn writing(tool: &str, given: &Map<String, Value>) -> Option<Meaning> {
    let has = |name: &str| given.get(name).is_some_and(|value| !value.is_null());
    let text = |name: &str| given.get(name).and_then(Value::as_str);
    // Watchers, apps and hooks learn of it, and nothing takes that back.
    let seen = Meaning {
        reads: false,
        place: Place::Repo,
        reaches_others: Some(true),
        can_be_undone: Some(false),
        what: "",
        notifies: Some((&[], &[])),
        item: None,
        makes: Makes::Nothing,
        is_one_request: false,
    };
    Some(match tool {
        "issue_write" => match text("method")? {
            "create" => Meaning {
                what: "Open an issue",
                place: match has("parent_owner") || has("parent_repo") {
                    true => Place::Unknown,
                    false => Place::Repo,
                },
                notifies: Some((&["title", "body"], &["assignees"])),
                makes: Makes::Issue,
                is_one_request: !has("parent_issue_number") && !has("issue_fields"),
                ..seen
            },
            "update" => Meaning {
                what: match text("state") {
                    Some("closed") => "Close",
                    Some("open") => "Open again",
                    Some(_) => return None,
                    None => "Change",
                },
                notifies: Some((&["title", "body"], &["assignees"])),
                item: Some("issue_number"),
                is_one_request: !has("state") && !has("issue_fields"),
                ..seen
            },
            _ => return None,
        },
        "update_issue_status" => Meaning {
            what: "Change the status of",
            item: Some("issue_number"),
            ..seen
        },
        "add_issue_comment" if has("body") => Meaning {
            what: "Comment on",
            notifies: Some((&["body"], &[])),
            item: Some("issue_number"),
            makes: Makes::Comment,
            is_one_request: !has("reaction"),
            ..seen
        },
        "add_issue_comment" => Meaning {
            what: "React to",
            can_be_undone: None,
            item: Some("issue_number"),
            is_one_request: !has("comment_id"),
            ..seen
        },
        "update_issue_comment" => Meaning {
            what: "Write a comment anew on",
            notifies: Some((&["body"], &[])),
            is_one_request: true,
            ..seen
        },
        // The one below can lie in another repository.
        "sub_issue_write" => Meaning {
            what: "Change what lies below an issue",
            place: Place::Unknown,
            ..seen
        },
        "assign_copilot_to_issue" => Meaning {
            what: "Have Copilot work on",
            notifies: None,
            item: Some("issue_number"),
            ..seen
        },
        "request_copilot_review" => Meaning {
            what: "Have Copilot review",
            notifies: None,
            item: Some("pullNumber"),
            is_one_request: true,
            ..seen
        },
        "create_pull_request" => Meaning {
            what: "Open a pull request",
            notifies: Some((&["title", "body"], &["reviewers"])),
            makes: Makes::Pull,
            is_one_request: !has("reviewers"),
            ..seen
        },
        "update_pull_request" => Meaning {
            what: match text("state") {
                Some("closed") => "Close",
                Some("open") => "Open again",
                Some(_) => return None,
                None => "Change",
            },
            notifies: Some((&["title", "body"], &["reviewers"])),
            item: Some("pullNumber"),
            ..seen
        },
        // What it says of itself can hold the texts of the pull request.
        "merge_pull_request" => Meaning {
            what: "Merge",
            notifies: None,
            item: Some("pullNumber"),
            is_one_request: true,
            ..seen
        },
        // The branch can lie in a fork.
        "update_pull_request_branch" => Meaning {
            what: "Bring the branch of a pull request up to date",
            place: Place::Unknown,
            notifies: None,
            is_one_request: true,
            ..seen
        },
        "pull_request_review_write" => match (text("method")?, text("event")) {
            ("create", None) => Meaning {
                what: "Begin a review nobody else sees yet of",
                reaches_others: Some(false),
                can_be_undone: Some(true),
                item: Some("pullNumber"),
                ..seen
            },
            ("create", Some("APPROVE" | "REQUEST_CHANGES" | "COMMENT")) => Meaning {
                what: "Review",
                notifies: Some((&["body"], &[])),
                item: Some("pullNumber"),
                ..seen
            },
            // It takes along the comments that were written before.
            ("submit_pending", Some("APPROVE" | "REQUEST_CHANGES" | "COMMENT")) => Meaning {
                what: "Send the review that was begun of",
                notifies: None,
                item: Some("pullNumber"),
                ..seen
            },
            ("delete_pending", None) => Meaning {
                what: "Throw away the review that was begun of",
                reaches_others: Some(false),
                item: Some("pullNumber"),
                ..seen
            },
            // The thread is named by an id alone, and the rest is not looked at.
            ("resolve_thread" | "unresolve_thread", None) => Meaning {
                what: "Settle a thread of a review, or open it again",
                place: Place::Unknown,
                can_be_undone: Some(true),
                notifies: None,
                ..seen
            },
            _ => return None,
        },
        "add_comment_to_pending_review" => Meaning {
            what: "Add to a review nobody else sees yet of",
            reaches_others: Some(false),
            can_be_undone: None,
            item: Some("pullNumber"),
            ..seen
        },
        "add_reply_to_pull_request_comment" if has("body") => Meaning {
            what: "Answer a comment on the code of",
            notifies: Some((&["body"], &[])),
            item: Some("pullNumber"),
            makes: Makes::CodeComment,
            is_one_request: !has("reaction"),
            ..seen
        },
        "add_reply_to_pull_request_comment" => Meaning {
            what: "React to a comment on code",
            can_be_undone: None,
            is_one_request: true,
            ..seen
        },
        "create_branch" => Meaning {
            what: "Make a branch",
            can_be_undone: None,
            ..seen
        },
        "create_or_update_file" => Meaning {
            what: "Write a file",
            notifies: Some((&["message"], &[])),
            ..seen
        },
        "delete_file" => Meaning {
            what: "Remove a file",
            notifies: Some((&["message"], &[])),
            ..seen
        },
        "push_files" => Meaning {
            what: "Push files",
            notifies: Some((&["message"], &[])),
            ..seen
        },
        "projects_write" => {
            // Who sees a board is known only of a public one.
            let on_board = Meaning {
                place: Place::Board,
                reaches_others: None,
                can_be_undone: Some(true),
                ..seen
            };
            match text("method")? {
                "add_project_item" => Meaning {
                    what: "Put something on the board",
                    ..on_board
                },
                "update_project_item" | "update_project_items" => Meaning {
                    what: "Change a field of what is on the board",
                    is_one_request: true,
                    ..on_board
                },
                "delete_project_item" => Meaning {
                    what: "Take something off the board",
                    can_be_undone: Some(false),
                    is_one_request: true,
                    ..on_board
                },
                "create_project_status_update" => Meaning {
                    what: "Tell how things stand on the board",
                    can_be_undone: None,
                    notifies: None,
                    ..on_board
                },
                "create_project_view" => Meaning {
                    what: "Add a view to the board",
                    ..on_board
                },
                "update_project_view" => Meaning {
                    what: "Change a view of the board",
                    can_be_undone: None,
                    ..on_board
                },
                "delete_project_view" => Meaning {
                    what: "Remove a view of the board",
                    can_be_undone: Some(false),
                    ..on_board
                },
                "create_iteration_field" => Meaning {
                    what: "Add a field to the board",
                    ..on_board
                },
                "create_project" => Meaning {
                    what: "Make a board",
                    place: Place::Owner("owner"),
                    ..on_board
                },
                _ => return None,
            }
        }
        "create_repository" => Meaning {
            what: "Make a repository",
            place: Place::OwnerOrPerson("organization"),
            reaches_others: match given.get("private") {
                Some(Value::Bool(false)) => Some(true),
                _ => None,
            },
            is_one_request: true,
            ..seen
        },
        "delete_repository" => Meaning {
            what: "Remove the whole repository",
            ..seen
        },
        // It is made elsewhere, and shows in the one it is made from.
        "fork_repository" => Meaning {
            what: "Fork a repository",
            place: Place::Unknown,
            reaches_others: None,
            is_one_request: true,
            ..seen
        },
        _ => return None,
    })
}

/// Holds arguments against the schema of a tool, as far as GitHub's go, so that
/// whoever calls learns which one is wrong before anybody is asked. What this
/// lets through the server can still refuse.
pub fn check(tool: &Tool, given: &Map<String, Value>) -> Result<()> {
    check_object(&tool.schema, given, "arguments")
}

fn check_object(schema: &Value, given: &Map<String, Value>, of: &str) -> Result<()> {
    for name in required(schema) {
        let takes_anything = schema["properties"][name]
            .as_object()
            .is_some_and(Map::is_empty);
        let is_missing = given
            .get(name)
            .is_none_or(|value| value.is_null() && !takes_anything);
        if is_missing {
            return Err(GateError::malformed(format!("{of} need `{name}`")));
        }
    }
    let closed = schema["additionalProperties"] == false;
    for (name, value) in given {
        match schema["properties"].get(name) {
            Some(schema) => check_value(schema, value, name)?,
            None if closed => {
                return Err(GateError::malformed(format!("{of} hold a field too many")));
            }
            None => {}
        }
    }
    Ok(())
}

fn check_value(schema: &Value, value: &Value, name: &str) -> Result<()> {
    let ways = schema["anyOf"].as_array().or(schema["oneOf"].as_array());
    if let Some(ways) = ways {
        let mut ways = ways.iter();
        return match ways.any(|way| check_value(way, value, name).is_ok()) {
            true => Ok(()),
            false => Err(GateError::malformed(format!("`{name}` is of a wrong kind"))),
        };
    }
    let is = |kind: &str| match kind {
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.is_i64() || value.is_u64(),
        "boolean" => value.is_boolean(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "null" => value.is_null(),
        _ => true,
    };
    let kinds: Vec<&str> = match &schema["type"] {
        Value::String(kind) => vec![kind],
        Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    if !kinds.is_empty() && !kinds.iter().any(|kind| is(kind)) {
        let kinds = kinds.join(" or ");
        return Err(GateError::malformed(format!("`{name}` must be {kinds}")));
    }
    if let Some(values) = schema["enum"].as_array()
        && !values.contains(value)
    {
        let values: Vec<_> = values.iter().filter_map(Value::as_str).collect();
        return Err(GateError::malformed(format!(
            "`{name}` must be one of: {}",
            values.join(", ")
        )));
    }
    if schema["minLength"].as_u64() > Some(0) && value == "" {
        return Err(GateError::malformed(format!("`{name}` must not be empty")));
    }
    for item in value.as_array().into_iter().flatten() {
        check_value(&schema["items"], item, name)?;
    }
    match value.as_object() {
        Some(parts) => check_object(schema, parts, name),
        None => Ok(()),
    }
}

/// The whole of what is sent, for the person to read.
pub fn shown(given: &Map<String, Value>) -> String {
    let long = |value: &Value| value.as_str().is_some_and(|text| text.contains('\n'));
    let (long, short): (Vec<_>, Vec<_>) = given.iter().partition(|(_, value)| long(value));
    let short = short.into_iter().map(|(name, value)| match value {
        Value::String(text) => format!("{name}: {text}"),
        Value::Array(_) | Value::Object(_) => format!("{name}:\n{value:#}"),
        value => format!("{name}: {value}"),
    });
    let long = long
        .into_iter()
        .map(|(name, value)| format!("{name}:\n{}", value.as_str().unwrap_or_default()));
    short.chain(long).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests;
