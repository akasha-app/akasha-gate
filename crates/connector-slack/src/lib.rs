//! One Slack workspace, through an app of the person's own.

mod channels;
mod client;
mod doing;
mod mark;
mod mention;
mod setup;
mod socket;
mod words;

use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_connector::input::{Fields, schema};
use akasha_gate_connector::service::{
    ActsAs, Caller, Connector, Ear, Facts, Guide, Keys, Memory, Plan, Reach, Reference, Sent,
    Service, SignedIn, Target, Task, Tool, Who,
};
use client::{Client, Trouble};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The definition of the app, for the person to create it from.
pub const MANIFEST: &str = include_str!("app.json");

const POST: &[&str] = &["to", "text", "thread"];
const LIST: &[&str] = &["in", "thread", "before", "limit"];

/// How the direct conversation is named where a target is named.
const PERSON: &str = "person";

/// Slack cuts longer texts, and then what is sent is not what was shown.
const LONGEST_TEXT: usize = 30_000;

#[derive(Clone)]
pub struct Slack {
    api: String,
    /// How long the socket may be silent before it is asked whether it lives.
    quiet: Duration,
    /// How long to wait before opening it again.
    retry: Duration,
}

impl Default for Slack {
    fn default() -> Self {
        Self {
            api: "https://slack.com/api".into(),
            quiet: Duration::from_secs(30),
            retry: Duration::from_secs(5),
        }
    }
}

impl Slack {
    /// A stand-in for Slack. Nothing in the command leads here: whoever could
    /// change the address would be given the keys.
    #[doc(hidden)]
    pub fn at(api: String, quiet: Duration, retry: Duration) -> Self {
        Self { api, quiet, retry }
    }
}

/// What Gate knows about the workspace from signing in.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Profile {
    team: String,
    /// The member the app speaks as.
    bot_user: String,
    bot: String,
    person: String,
    /// The direct conversation between the app and the person.
    channel: String,
}

impl Connector for Slack {
    fn kind(&self) -> &'static str {
        "slack"
    }

    fn keys(&self) -> &'static [&'static str] {
        &["bot", "app"]
    }

    fn needs_person(&self) -> bool {
        true
    }

    fn app_definition(&self) -> Option<&'static str> {
        Some(MANIFEST)
    }

    fn many(&self) -> bool {
        false
    }

    fn sign_in<'a>(&'a self, keys: &'a Keys, person: &'a str) -> Task<'a, Result<SignedIn>> {
        Box::pin(async move {
            for (name, prefix) in [("bot", "xoxb-"), ("app", "xapp-")] {
                if !keys.get(name).starts_with(prefix) {
                    return Err(GateError::malformed(format!(
                        "the {name} token begins with {prefix}"
                    )));
                }
            }
            if !is_id(person, "UW") {
                return Err(GateError::malformed(
                    "person must be your member ID, such as U012AB3CD, from your Slack profile",
                ));
            }
            let client = Client::new(&self.api, keys)?;
            let (own, granted) = client.who().await?;
            if let Some(granted) = granted {
                let missing = missing(&granted);
                if !missing.is_empty() {
                    return Err(GateError::MissingPermission(missing.join(", ")));
                }
            }
            client.open_socket().await?;
            let user = client.call("users.info", &[("user", person)]).await?;
            let user = &user["user"];
            if user["is_bot"] == true || user["deleted"] == true {
                return Err(GateError::malformed("person must be a member, not an app"));
            }
            let opened = client
                .call("conversations.open", &[("users", person)])
                .await?;
            let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
            let profile = Profile {
                team: text(&own["team_id"]),
                bot_user: text(&own["user_id"]),
                bot: text(&own["bot_id"]),
                person: person.into(),
                channel: text(&opened["channel"]["id"]),
            };
            if [
                &profile.team,
                &profile.bot_user,
                &profile.bot,
                &profile.channel,
            ]
            .iter()
            .any(|id| id.is_empty())
            {
                return Err(GateError::refused("incomplete_answer"));
            }
            let latest = client
                .call(
                    "conversations.history",
                    &[("channel", &profile.channel), ("limit", "1")],
                )
                .await?;
            Ok(SignedIn {
                // What the person writes from here on is for the assistant.
                position: Some(match latest["messages"][0]["ts"].as_str() {
                    Some(time) => time.into(),
                    None => "0.000000".into(),
                }),
                identity: format!("{}/{}", profile.team, profile.bot_user),
                shows: json!({
                    "workspace": own["team"], "app": own["user"],
                    "person": { "id": person, "name": name_of(user) },
                }),
                profile: json!(profile),
            })
        })
    }

    fn open(
        &self,
        account: &str,
        profile: &Value,
        keys: Keys,
        memory: Arc<dyn Memory>,
    ) -> Result<Arc<dyn Service>> {
        Ok(Arc::new(Workspace {
            account: account.into(),
            profile: serde_json::from_value(profile.clone())
                .map_err(|_| GateError::Storage("unreadable profile".into()))?,
            client: Client::new(&self.api, &keys)?,
            quiet: self.quiet,
            retry: self.retry,
            names: Mutex::default(),
            memory,
            look_next: Mutex::default(),
        }))
    }

    fn guide(&self) -> Option<&dyn Guide> {
        Some(self)
    }
}

/// What the app's definition asks for and the key does not have.
fn missing(granted: &str) -> Vec<String> {
    let granted: BTreeSet<&str> = granted.split(',').map(str::trim).collect();
    let manifest: Value = serde_json::from_str(MANIFEST).expect("the manifest is JSON");
    let needed = manifest["oauth_config"]["scopes"]["bot"].as_array();
    needed
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|scope| !granted.contains(scope))
        .map(Into::into)
        .collect()
}

struct Workspace {
    account: String,
    profile: Profile,
    client: Client,
    quiet: Duration,
    retry: Duration,
    /// Names of members and channels as last looked up, or that Slack gave
    /// none, with when.
    names: Mutex<BTreeMap<String, (Instant, Shown)>>,
    memory: Arc<dyn Memory>,
    /// Before when the channels are not looked at again.
    look_next: Mutex<Option<Instant>>,
}

/// What Slack shows of a member, a channel or the workspace.
#[derive(Clone, Default)]
struct Shown {
    name: Option<String>,
    is_program: Option<bool>,
}

/// How long a name is taken for the present one, and how long Gate does not
/// ask again after it got none.
const NAME_KEPT: Duration = Duration::from_secs(60 * 60);
const NO_NAME_KEPT: Duration = Duration::from_secs(60);
/// A message waits no longer for the names in it.
const NAME_PATIENCE: Duration = Duration::from_secs(5);

fn is_id(text: &str, kinds: &str) -> bool {
    text.len() >= 2
        && text.starts_with(|first| kinds.contains(first))
        && text
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

/// A message's own time, which is also its name.
fn is_time(text: &str) -> bool {
    text.len() <= 32
        && text.split_once('.').is_some_and(|(seconds, rest)| {
            [seconds, rest]
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        })
}

fn name_of(user: &Value) -> Value {
    [
        &user["profile"]["display_name"],
        &user["real_name"],
        &user["name"],
    ]
    .into_iter()
    .find(|name| name.as_str().is_some_and(|name| !name.is_empty()))
    .cloned()
    .unwrap_or_default()
}

impl Workspace {
    fn person_target(&self) -> Target {
        Target {
            id: self.profile.channel.clone(),
            name: PERSON.into(),
            ..Target::default()
        }
    }

    async fn channels(&self) -> Result<Vec<Value>> {
        Ok(self
            .client
            .pages(
                "conversations.list",
                &[
                    ("types", "public_channel,private_channel"),
                    ("exclude_archived", "true"),
                    ("limit", "200"),
                ],
                "channels",
                50,
            )
            .await?)
    }

    async fn find_target(&self, name: &str) -> Result<Target> {
        if name == PERSON || name == self.profile.channel {
            return Ok(self.person_target());
        }
        if is_id(name, "CG") {
            let found = self
                .client
                .call("conversations.info", &[("channel", name)])
                .await;
            return match found {
                Ok(found) => channel_target(&found["channel"]),
                Err(Trouble::Refused(_)) => Err(GateError::UnknownTarget),
                Err(trouble) => Err(trouble.into()),
            };
        }
        let Some(plain) = name.strip_prefix('#') else {
            return Err(GateError::UnknownTarget);
        };
        let channels = self.channels().await?;
        let mut found = channels.iter().filter(|channel| channel["name"] == plain);
        match (found.next(), found.next()) {
            (Some(channel), None) => channel_target(channel),
            _ => Err(GateError::UnknownTarget),
        }
    }

    async fn members(&self) -> Result<BTreeMap<String, Value>, Trouble> {
        let users = self
            .client
            .pages("users.list", &[("limit", "200")], "members", 50)
            .await?;
        Ok(users
            .into_iter()
            .filter_map(|user| Some((user["id"].as_str()?.to_owned(), user)))
            .collect())
    }

    fn is_outside(&self, user: &Value) -> bool {
        ["is_restricted", "is_ultra_restricted", "is_stranger"]
            .iter()
            .any(|flag| user[flag] == true)
            || user["team_id"] != self.profile.team.as_str()
    }

    async fn look_up_reach(&self, channel: &str) -> Result<Reach, Trouble> {
        let info = self
            .client
            .call("conversations.info", &[("channel", channel)])
            .await?;
        let info = &info["channel"];
        let mut kind = match info["is_private"] == false {
            true => "public channel, open to everyone in the workspace".to_owned(),
            false => "private channel".to_owned(),
        };
        if ["is_ext_shared", "is_org_shared", "is_pending_ext_shared"]
            .iter()
            .any(|flag| info[flag] == true)
        {
            kind += ", shared with another organization";
        }
        let users = self.members().await?;
        let mut reach = Reach {
            kind,
            ..Reach::default()
        };
        let members = self
            .client
            .pages(
                "conversations.members",
                &[("channel", channel), ("limit", "200")],
                "members",
                50,
            )
            .await?;
        for member in members {
            let Some(id) = member.as_str() else { continue };
            if id == self.profile.bot_user || id == self.profile.person {
                continue;
            }
            match users.get(id) {
                Some(user) if user["is_bot"] == true || id == "USLACKBOT" => reach.apps += 1,
                // Who is not a member of the workspace comes from elsewhere.
                user => {
                    reach.people += 1;
                    if user.is_none_or(|user| self.is_outside(user)) {
                        reach.outside += 1;
                    }
                }
            }
            reach.members.push(id.into());
        }
        Ok(reach)
    }

    /// Whom the text notifies.
    async fn notified(&self, text: &str) -> Result<Vec<Who>> {
        let mut notified = Vec::new();
        let mut mentions = mention::mentions(text);
        let mut seen = BTreeSet::new();
        mentions.retain(|mention| seen.insert(mention.clone()));
        // Asking for each of many would take minutes.
        let members = match mentions.len() > 10 {
            true => Some(self.members().await.map_err(GateError::from)?),
            false => None,
        };
        for (kind, id) in mentions {
            let name = match (kind, id.as_str()) {
                ('!', "channel" | "everyone") => Some("everyone in the channel".into()),
                ('!', "here") => Some("everyone in the channel who is active".into()),
                ('!', group) => Some(format!("the group {group}")),
                (_, user) if is_id(user, "UW") && members.is_some() => members
                    .as_ref()
                    .and_then(|members| members.get(user))
                    .and_then(|member| name_of(member).as_str().map(str::to_owned)),
                (_, user) if is_id(user, "UW") => {
                    match self.client.call("users.info", &[("user", user)]).await {
                        Ok(found) => name_of(&found["user"]).as_str().map(Into::into),
                        Err(Trouble::Refused(_)) => None,
                        Err(trouble) => return Err(trouble.into()),
                    }
                }
                _ => None,
            };
            notified.push(Who { id, name });
        }
        Ok(notified)
    }

    /// The place that is named. Without a name it is the direct conversation,
    /// or for a run for a thread of a channel that thread.
    async fn place(&self, name: Option<&str>, caller: &Caller) -> Result<(Target, Option<String>)> {
        let home = match caller {
            Caller::Run {
                home: Some(home), ..
            } if name.is_none() && home.channel != self.profile.channel => Some(home),
            _ => None,
        };
        let or = home.map_or(PERSON, |home| home.channel.as_str());
        let target = self.find_target(name.unwrap_or(or)).await?;
        Ok((target, home.map(|home| home.thread.clone())))
    }

    async fn plan_post(&self, input: &Value, caller: &Caller) -> Result<Plan> {
        let fields = Fields::of(input, POST)?;
        let text = fields.need("text")?;
        check_length(text)?;
        let (target, home) = self.place(fields.get("to"), caller).await?;
        let private = target.id == self.profile.channel;
        let mut thread = fields.get("thread").map(str::to_owned).or(home);
        if thread.as_deref().is_some_and(|thread| !is_time(thread)) {
            return Err(GateError::malformed(
                "thread must be the time of a message, such as 1797671857.904840",
            ));
        }
        if private {
            thread = self.own_thread(thread, caller)?;
        }
        let summary = match &thread {
            Some(thread) if !private => {
                let link = self.link(&target.id, thread).await?;
                format!("Reply in the thread {link}")
            }
            _ => "Post a message".into(),
        };
        let (reach, notifies) = match private {
            true => (None, Vec::new()),
            false => (
                self.reach_or_doubt(&target.id).await?,
                self.notified(text).await?,
            ),
        };
        Ok(Plan {
            knows_tool: true,
            action: "message.post".into(),
            reach,
            facts: Facts {
                only_reads: Some(false),
                reaches_others: Some(!private),
                can_be_undone: Some(private),
            },
            summary,
            notifies: Some(notifies),
            shows: text.into(),
            // It has no `action`: posts of unknown outcome are known again by
            // just this.
            payload: json!({ "channel": target.id, "thread": thread, "text": text }),
            text_at: Some("/text".into()),
            target: Some(Target { thread, ..target }),
        })
    }

    /// A lookup Slack refuses leaves doubt, and the person is told so.
    async fn reach_or_doubt(&self, channel: &str) -> Result<Option<Reach>> {
        match self.look_up_reach(channel).await {
            Ok(reach) => Ok(Some(reach)),
            Err(Trouble::Refused(_)) => Ok(None),
            Err(trouble) => Err(trouble.into()),
        }
    }

    async fn link(&self, channel: &str, time: &str) -> Result<String> {
        let found = self
            .client
            .call(
                "chat.getPermalink",
                &[("channel", channel), ("message_ts", time)],
            )
            .await;
        match found {
            Ok(found) => found["permalink"]
                .as_str()
                .map(Into::into)
                .ok_or(GateError::UnknownTarget),
            Err(Trouble::Refused(_)) => Err(GateError::UnknownTarget),
            Err(trouble) => Err(trouble.into()),
        }
    }

    async fn reference_to(&self, channel: &str, time: &str) -> Reference {
        Reference {
            id: format!("{channel}/{time}"),
            link: match channel == self.profile.channel {
                true => None,
                false => self.link(channel, time).await.ok(),
            },
        }
    }

    async fn plan_read(&self, action: &str, input: &Value, caller: &Caller) -> Result<Plan> {
        let (target, payload) = if action == "messages.list" {
            let fields = Fields::of(input, LIST)?;
            let name = fields.need("in")?;
            let target = self.find_target(name).await?;
            let mut thread = fields.get("thread").map(str::to_owned);
            if target.id == self.profile.channel && matches!(caller, Caller::Run { .. }) {
                // The rest of the conversation is for other runs.
                thread = self.own_thread(thread, caller)?;
                if thread.is_none() {
                    return Err(GateError::NotAllowed);
                }
            }
            let limit = fields.get("limit").unwrap_or("50");
            let fits = limit
                .parse::<u32>()
                .is_ok_and(|limit| (1..=200).contains(&limit));
            if !fits || limit.len() > 3 {
                return Err(GateError::malformed("limit must be from 1 to 200"));
            }
            for time in [thread.as_deref(), fields.get("before")]
                .into_iter()
                .flatten()
            {
                if !is_time(time) {
                    return Err(GateError::malformed(
                        "thread and before must be the time of a message",
                    ));
                }
            }
            let payload = json!({ "channel": target.id, "thread": thread,
                                  "before": fields.get("before"), "limit": limit });
            (target, payload)
        } else {
            Fields::of(input, &[])?;
            let nowhere = Target {
                id: String::new(),
                name: "the workspace".into(),
                ..Target::default()
            };
            (nowhere, json!({}))
        };
        Ok(Plan {
            knows_tool: true,
            action: action.into(),
            target: Some(target),
            reach: None,
            facts: Facts {
                only_reads: Some(true),
                reaches_others: Some(false),
                can_be_undone: Some(true),
            },
            summary: "Read".into(),
            notifies: Some(Vec::new()),
            shows: String::new(),
            payload,
            text_at: None,
        })
    }

    async fn list_messages(&self, payload: &Value) -> Result<Value> {
        let channel = payload["channel"].as_str().unwrap_or_default();
        let mut form = vec![
            ("channel", channel),
            ("limit", payload["limit"].as_str().unwrap_or("50")),
        ];
        if let Some(before) = payload["before"].as_str() {
            form.push(("latest", before));
        }
        let method = match payload["thread"].as_str() {
            Some(thread) => {
                form.push(("ts", thread));
                "conversations.replies"
            }
            None => "conversations.history",
        };
        let found = self.client.call(method, &form).await?;
        let mut messages: Vec<Value> = found["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|message| {
                json!({
                    "ts": message["ts"], "user": message["user"], "text": message["text"],
                    "thread": message["thread_ts"], "replies": message["reply_count"],
                    "material": words::material(message),
                    "own": self.is_own(message),
                })
            })
            .collect();
        messages.sort_by(|a, b| a["ts"].as_str().cmp(&b["ts"].as_str()));
        Ok(json!({ "messages": messages, "more": found["has_more"] == true }))
    }

    fn is_own(&self, message: &Value) -> bool {
        message["bot_id"] == self.profile.bot.as_str()
            || message["user"] == self.profile.bot_user.as_str()
    }

    /// The latest messages of a place, with what Gate left in them.
    async fn recent(&self, channel: &str, thread: Option<&str>) -> Result<Vec<Value>> {
        let mut form = vec![
            ("channel", channel),
            ("limit", "200"),
            ("include_all_metadata", "true"),
        ];
        // Replies come oldest first, so a long thread takes every page.
        let (method, pages) = match thread {
            Some(thread) => {
                form.push(("ts", thread));
                ("conversations.replies", 50)
            }
            None => ("conversations.history", 1),
        };
        Ok(self.client.pages(method, &form, "messages", pages).await?)
    }

    async fn post(
        &self,
        channel: &str,
        thread: Option<&str>,
        text: &str,
        mark: &str,
    ) -> Result<String, Trouble> {
        let metadata = mark::metadata(mark);
        let mut form = vec![
            ("channel", channel),
            ("text", text),
            ("unfurl_links", "false"),
            ("unfurl_media", "false"),
        ];
        form.extend(thread.map(|thread| ("thread_ts", thread)));
        let mut marked = form.clone();
        marked.push(("metadata", &metadata));
        let answer = match self.client.call("chat.postMessage", &marked).await {
            Err(Trouble::Refused(why)) if mark::is_refused(&why) => {
                self.client.call("chat.postMessage", &form).await?
            }
            answer => answer?,
        };
        match answer["ts"].as_str() {
            Some(time) => Ok(time.into()),
            None => Err(Trouble::Unclear),
        }
    }

    /// Reads what the person wrote in the direct conversation since then.
    /// Returns everything in order, and up to where it is complete.
    async fn missed(&self, since: &str) -> Result<(Vec<Value>, String)> {
        // A reply shows in the history only on the message it answers, so
        // that one is looked for further back.
        let seconds: i64 = since
            .split('.')
            .next()
            .and_then(|seconds| seconds.parse().ok())
            .unwrap_or_default();
        let back = format!("{}.000000", (seconds - 30 * 24 * 60 * 60).max(0));
        let channel = self.profile.channel.as_str();
        let history = self
            .client
            .pages(
                "conversations.history",
                &[("channel", channel), ("oldest", &back), ("limit", "200")],
                "messages",
                100,
            )
            .await?;
        let later = |time: &Value| time.as_str().is_some_and(|time| time > since);
        let mut complete = since.to_owned();
        let mut found = Vec::new();
        for message in history {
            if let Some(time) = message["ts"].as_str()
                && time > complete.as_str()
            {
                complete = time.into();
            }
            if later(&message["latest_reply"])
                && let Some(thread) = message["ts"].as_str()
            {
                let replies = self
                    .client
                    .pages(
                        "conversations.replies",
                        &[
                            ("channel", channel),
                            ("ts", thread),
                            ("oldest", since),
                            ("limit", "200"),
                        ],
                        "messages",
                        100,
                    )
                    .await?;
                // The message answered comes along with every page.
                found.extend(replies.into_iter().filter(|reply| reply["ts"] != thread));
            }
            found.push(message);
        }
        let mut missed = Vec::new();
        for message in found {
            // It may have been heard before Gate went away and edited since.
            if later(&message["edited"]["ts"]) {
                missed.push(json!({
                    "type": "message", "subtype": "message_changed", "channel": channel,
                    "message": message,
                }));
            }
            if later(&message["ts"]) {
                missed.push(message);
            }
        }
        missed.sort_by(|a, b| time_of(a).cmp(time_of(b)));
        Ok((missed, complete))
    }

    async fn catch_up(&self, since: &str, ear: &dyn Ear) -> Result<()> {
        let (missed, complete) = self.missed(since).await?;
        let mut missed = missed;
        for message in &mut missed {
            message["channel"] = self.profile.channel.as_str().into();
        }
        self.hand_on(ear, &missed).await?;
        ear.caught_up(&complete)
    }

    /// Gives the ear what message events hold.
    async fn hand_on(&self, ear: &dyn Ear, events: &[Value]) -> Result<()> {
        let mut arrivals = Vec::new();
        for event in events {
            let Some(mut arrival) = words::arrival(&self.account, &self.profile, event) else {
                continue;
            };
            if let Some(user) = arrival.body["user"].as_str().map(str::to_owned)
                && let Some(name) = self.known_name(&user).await
            {
                arrival.body["user_name"] = name.into();
            }
            if !arrival.direct
                && let Some(name) = self.known_name(&arrival.conversation.channel).await
            {
                arrival.body["channel_name"] = format!("#{name}").into();
            }
            arrivals.push(arrival);
        }
        ear.arrived(arrivals)
    }

    /// The name of a member or a channel, where Slack gives it in time.
    async fn known_name(&self, id: &str) -> Option<String> {
        self.known(id).await.name
    }

    async fn known(&self, id: &str) -> Shown {
        let names = || self.names.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, shown)) = names().get(id) {
            let kept = match shown.name {
                Some(_) => NAME_KEPT,
                None => NO_NAME_KEPT,
            };
            if at.elapsed() < kept {
                return shown.clone();
            }
        }
        let shown = tokio::time::timeout(NAME_PATIENCE, self.look_up_name(id)).await;
        let shown = shown.ok().and_then(Result::ok).unwrap_or_default();
        names().insert(id.into(), (Instant::now(), shown.clone()));
        shown
    }

    async fn look_up_name(&self, id: &str) -> Result<Shown, Trouble> {
        let mut is_program = None;
        let name = if is_id(id, "UW") {
            let found = self.client.call("users.info", &[("user", id)]).await?;
            is_program = found["user"]["is_bot"].as_bool();
            name_of(&found["user"])
        } else if id == self.profile.team {
            self.client.who().await?.0["team"].clone()
        } else {
            let form = [("channel", id)];
            let found = self.client.call("conversations.info", &form).await?;
            found["channel"]["name"].clone()
        };
        Ok(Shown {
            name: name.as_str().map(Into::into),
            is_program,
        })
    }

    /// In the direct conversation a run keeps to the threads of its own work.
    fn own_thread(&self, asked: Option<String>, caller: &Caller) -> Result<Option<String>> {
        let Caller::Run { home, threads } = caller else {
            return Ok(asked);
        };
        match asked {
            Some(thread) if threads.contains(&thread) => Ok(Some(thread)),
            Some(_) => Err(GateError::NotAllowed),
            None => Ok(home
                .as_ref()
                .filter(|place| place.channel == self.profile.channel)
                .map(|place| place.thread.clone())),
        }
    }
}

fn check_length(text: &str) -> Result<()> {
    match text.chars().count() > LONGEST_TEXT {
        true => Err(GateError::malformed(
            "text must be at most 30000 characters",
        )),
        false => Ok(()),
    }
}

fn time_of(message: &Value) -> &str {
    message["ts"]
        .as_str()
        .or_else(|| message["message"]["edited"]["ts"].as_str())
        .unwrap_or_default()
}

fn channel_target(channel: &Value) -> Result<Target> {
    match (channel["id"].as_str(), channel["name"].as_str()) {
        (Some(id), Some(name)) => Ok(Target {
            id: id.into(),
            name: format!("#{name}"),
            ..Target::default()
        }),
        _ => Err(GateError::UnknownTarget),
    }
}

impl Service for Workspace {
    fn tools(&self) -> Vec<Tool> {
        let does = |name, fields, needed| Tool::new(name, false, schema(fields, needed));
        let reads = |name, fields, needed| Tool::new(name, true, schema(fields, needed));
        vec![
            does("message.post", POST, &["text"]),
            does("message.update", doing::UPDATE, &["message", "text"]),
            does("message.remove", doing::REMOVE, &["message"]),
            does("status.show", doing::STATUS, &[]),
            reads("messages.list", LIST, &["in"]),
            reads("channels.list", &[], &[]),
            reads("people.list", &[], &[]),
        ]
    }

    fn acts_as(&self) -> ActsAs {
        ActsAs::App
    }

    fn target<'a>(&'a self, name: &'a str) -> Task<'a, Result<Target>> {
        Box::pin(self.find_target(name))
    }

    fn plan<'a>(
        &'a self,
        action: &'a str,
        input: &'a Value,
        caller: &'a Caller,
    ) -> Task<'a, Result<Plan>> {
        Box::pin(async move {
            match action {
                "message.post" => self.plan_post(input, caller).await,
                "message.update" | "message.remove" => {
                    self.plan_change(action, input, caller).await
                }
                "status.show" => self.plan_status(input, caller).await,
                _ => self.plan_read(action, input, caller).await,
            }
        })
    }

    fn read<'a>(&'a self, plan: &'a Plan) -> Task<'a, Result<Value>> {
        Box::pin(async move {
            match plan.action.as_str() {
                "messages.list" => self.list_messages(&plan.payload).await,
                "channels.list" => {
                    let channels = self.channels().await?;
                    let channels: Vec<Value> = channels
                        .iter()
                        .map(|channel| {
                            json!({
                                "id": channel["id"], "name": channel["name"],
                                "private": channel["is_private"], "invited": channel["is_member"],
                                "topic": channel["topic"]["value"],
                                "purpose": channel["purpose"]["value"],
                            })
                        })
                        .collect();
                    Ok(json!({ "channels": channels }))
                }
                "people.list" => {
                    let people: Vec<Value> = self
                        .members()
                        .await?
                        .into_iter()
                        .filter(|(_, user)| user["deleted"] != true)
                        .map(|(id, user)| {
                            json!({
                                "id": id, "name": name_of(&user), "app": user["is_bot"] == true,
                                "outside": self.is_outside(&user),
                                "is_the_person": id == self.profile.person,
                            })
                        })
                        .collect();
                    Ok(json!({ "people": people }))
                }
                _ => Err(GateError::UnknownAction),
            }
        })
    }

    fn perform<'a>(
        &'a self,
        target: &'a Target,
        payload: &'a Value,
        mark: &'a str,
    ) -> Task<'a, Sent> {
        Box::pin(async move {
            match payload["action"].as_str() {
                Some("message.update") => return self.update(payload).await,
                Some("message.remove") => return self.remove(payload).await,
                Some("status.show") => return self.show_status(payload).await,
                _ => {}
            }
            let text = payload["text"].as_str().unwrap_or_default();
            let thread = payload["thread"].as_str();
            match self.post(&target.id, thread, text, mark).await {
                Ok(time) => Sent::Done(self.reference_to(&target.id, &time).await),
                Err(trouble) => trouble.into(),
            }
        })
    }

    fn find<'a>(
        &'a self,
        target: &'a Target,
        payload: &'a Value,
        mark: &'a str,
        taken: &'a [String],
        _since: Timestamp,
    ) -> Task<'a, Result<Option<Reference>>> {
        Box::pin(async move {
            match payload["action"].as_str() {
                Some("message.update" | "message.remove") => {
                    return self.find_change(payload).await;
                }
                // Slack does not tell which status it shows.
                Some("status.show") => return Ok(None),
                _ => {}
            }
            let messages = self.recent(&target.id, payload["thread"].as_str()).await?;
            let own: Vec<&Value> = messages
                .iter()
                .filter(|message| self.is_own(message))
                .collect();
            let found = own
                .iter()
                .find(|message| mark::is_in(message, mark))
                .or_else(|| {
                    // Where Slack gives no mark back, the same text that
                    // belongs to no other request is this one.
                    own.iter().find(|message| {
                        !mark::is_marked(message)
                            && message["text"] == payload["text"]
                            && message["ts"].as_str().is_some_and(|time| {
                                !taken.contains(&format!("{}/{time}", target.id))
                            })
                    })
                });
            let Some(time) = found.and_then(|message| message["ts"].as_str()) else {
                return Ok(None);
            };
            Ok(Some(self.reference_to(&target.id, time).await))
        })
    }

    fn direct(&self) -> Option<&str> {
        Some(&self.profile.channel)
    }

    fn listen(self: Arc<Self>, ear: Arc<dyn Ear>) -> Option<Task<'static, ()>> {
        Some(Box::pin(socket::listen(self, ear)))
    }
}
