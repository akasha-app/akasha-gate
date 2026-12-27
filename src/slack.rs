//! One Slack workspace, through an app of the person's own.

mod client;
mod mark;
mod setup;
mod show;
mod socket;
mod words;

use crate::error::{GateError, Result};
use crate::service::{
    Caller, Connector, Ear, Facts, Guide, Keys, May, Note, Person, Place, Plan, Reach, Reference,
    Reworded, Sent, Service, SignedIn, Target, Task,
};
use client::{Client, Trouble};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The definition of the app, for the person to create it from.
pub const MANIFEST: &str = include_str!("slack/app.json");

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
            Ok(SignedIn {
                identity: format!("{}/{}", profile.team, profile.bot_user),
                shows: json!({
                    "workspace": own["team"], "app": own["user"],
                    "person": { "id": person, "name": name_of(user) },
                }),
                profile: json!(profile),
            })
        })
    }

    fn open(&self, account: &str, profile: &Value, keys: Keys) -> Result<Arc<dyn Service>> {
        Ok(Arc::new(Workspace {
            account: account.into(),
            profile: serde_json::from_value(profile.clone())
                .map_err(|_| GateError::Storage("unreadable profile".into()))?,
            client: Client::new(&self.api, &keys)?,
            quiet: self.quiet,
            retry: self.retry,
            names: Mutex::default(),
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
    names: Mutex<BTreeMap<String, (Instant, Option<String>)>>,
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

    /// Whom the text notifies, in words.
    async fn notified(&self, text: &str) -> Result<Vec<String>> {
        let mut notified = Vec::new();
        let mut mentions = show::mentions(text);
        let mut seen = BTreeSet::new();
        mentions.retain(|mention| seen.insert(mention.clone()));
        // Asking for each of many would take minutes.
        let members = match mentions.len() > 10 {
            true => Some(self.members().await.map_err(GateError::from)?),
            false => None,
        };
        for (kind, id) in mentions {
            let line = match (kind, id.as_str()) {
                ('!', "channel" | "everyone") => "everyone in the channel".into(),
                ('!', "here") => "everyone in the channel who is active".into(),
                ('!', group) => format!("the group {group}"),
                (_, user) if is_id(user, "UW") && members.is_some() => members
                    .as_ref()
                    .and_then(|members| members.get(user))
                    .and_then(|member| name_of(member).as_str().map(str::to_owned))
                    .map_or_else(|| user.into(), |name| format!("{name} ({user})")),
                (_, user) if is_id(user, "UW") => {
                    match self.client.call("users.info", &[("user", user)]).await {
                        Ok(found) => match name_of(&found["user"]).as_str() {
                            Some(name) => format!("{name} ({user})"),
                            None => user.into(),
                        },
                        Err(Trouble::Refused(_)) => user.into(),
                        Err(trouble) => return Err(trouble.into()),
                    }
                }
                (_, other) => other.into(),
            };
            if !notified.contains(&line) {
                notified.push(line);
            }
        }
        Ok(notified)
    }

    async fn plan_post(&self, input: &Value, caller: &Caller) -> Result<Plan> {
        let fields = Fields::of(input, &["to", "text", "thread"])?;
        let text = fields
            .get("text")
            .ok_or_else(|| GateError::malformed("input needs `text`"))?;
        check_length(text)?;
        // A run for a thread of a channel answers there.
        let home = match caller {
            Caller::Run {
                home: Some(home), ..
            } if fields.get("to").is_none() && home.channel != self.profile.channel => Some(home),
            _ => None,
        };
        let name = home.map_or(PERSON, |home| home.channel.as_str());
        let target = self.find_target(fields.get("to").unwrap_or(name)).await?;
        let private = target.id == self.profile.channel;
        let mut thread = fields
            .get("thread")
            .or(home.map(|home| home.thread.as_str()))
            .map(str::to_owned);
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
            action: "message.post".into(),
            reach,
            facts: Facts {
                only_reads: false,
                reaches_others: Some(!private),
                can_be_undone: Some(private),
            },
            summary,
            notifies,
            shows: text.into(),
            payload: json!({ "channel": target.id, "thread": thread, "text": text }),
            editable: true,
            target,
            thread,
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

    async fn plan_read(&self, action: &str, input: &Value, caller: &Caller) -> Result<Plan> {
        let (target, payload) = if action == "messages.list" {
            let fields = Fields::of(input, &["in", "thread", "before", "limit"])?;
            let name = fields
                .get("in")
                .ok_or_else(|| GateError::malformed("input needs `in`"))?;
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
            action: action.into(),
            target,
            thread: None,
            reach: None,
            facts: Facts {
                only_reads: true,
                reaches_others: Some(false),
                can_be_undone: Some(true),
            },
            summary: "Read".into(),
            notifies: Vec::new(),
            shows: String::new(),
            payload,
            editable: false,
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
        blocks: Option<&Value>,
        mark: &str,
    ) -> Result<String, Trouble> {
        let blocks = blocks.map(Value::to_string);
        let metadata = mark::metadata(mark);
        let mut form = vec![
            ("channel", channel),
            ("text", text),
            ("unfurl_links", "false"),
            ("unfurl_media", "false"),
        ];
        form.extend(thread.map(|thread| ("thread_ts", thread)));
        form.extend(blocks.as_deref().map(|blocks| ("blocks", blocks)));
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
                && let Some(name) = self.known_name(&arrival.target.id).await
            {
                arrival.body["channel_name"] = format!("#{name}").into();
            }
            arrivals.push(arrival);
        }
        ear.arrived(arrivals)
    }

    /// The name of a member or a channel, where Slack gives it in time.
    async fn known_name(&self, id: &str) -> Option<String> {
        let names = || self.names.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, name)) = names().get(id) {
            let kept = match name {
                Some(_) => NAME_KEPT,
                None => NO_NAME_KEPT,
            };
            if at.elapsed() < kept {
                return name.clone();
            }
        }
        let name = tokio::time::timeout(NAME_PATIENCE, self.look_up_name(id)).await;
        let name = name.ok().and_then(Result::ok).flatten();
        names().insert(id.into(), (Instant::now(), name.clone()));
        name
    }

    async fn look_up_name(&self, id: &str) -> Result<Option<String>, Trouble> {
        let name = if is_id(id, "UW") {
            let found = self.client.call("users.info", &[("user", id)]).await?;
            name_of(&found["user"])
        } else {
            let form = [("channel", id)];
            let found = self.client.call("conversations.info", &form).await?;
            found["channel"]["name"].clone()
        };
        Ok(name.as_str().map(Into::into))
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

/// The named texts of an input, and nothing Gate would have to overlook.
struct Fields<'a>(&'a Value);

impl<'a> Fields<'a> {
    fn of(input: &'a Value, known: &[&str]) -> Result<Self> {
        for (name, value) in input.as_object().into_iter().flatten() {
            if !known.contains(&name.as_str()) {
                return Err(GateError::malformed(format!(
                    "input knows only these fields: {}",
                    known.join(", ")
                )));
            }
            if value.as_str().is_none_or(|text| text.trim().is_empty()) {
                return Err(GateError::malformed(
                    "every field of input must be a string that is not empty",
                ));
            }
        }
        Ok(Self(input))
    }

    fn get(&self, name: &str) -> Option<&'a str> {
        self.0.get(name).and_then(Value::as_str)
    }
}

impl Service for Workspace {
    fn actions(&self) -> &'static [(&'static str, bool)] {
        &[
            ("message.post", false),
            ("messages.list", true),
            ("channels.list", true),
            ("people.list", true),
        ]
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
                _ => self.plan_read(action, input, caller).await,
            }
        })
    }

    fn reach<'a>(&'a self, target: &'a Target) -> Task<'a, Result<Option<Reach>>> {
        Box::pin(async move {
            if target.id == self.profile.channel {
                return Ok(None);
            }
            self.reach_or_doubt(&target.id).await
        })
    }

    fn read<'a>(&'a self, plan: &'a Plan, _may: &'a May<'a>) -> Task<'a, Result<Value>> {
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

    fn reword<'a>(
        &'a self,
        target: &'a Target,
        payload: &'a Value,
        text: &'a str,
    ) -> Task<'a, Result<Reworded>> {
        Box::pin(async move {
            check_length(text)?;
            let mut payload = payload.clone();
            payload["text"] = text.into();
            Ok(Reworded {
                notifies: match target.id == self.profile.channel {
                    true => Vec::new(),
                    false => self.notified(text).await?,
                },
                shows: text.into(),
                payload,
            })
        })
    }

    fn perform<'a>(
        &'a self,
        target: &'a Target,
        payload: &'a Value,
        mark: &'a str,
    ) -> Task<'a, Sent> {
        Box::pin(async move {
            let text = payload["text"].as_str().unwrap_or_default();
            let thread = payload["thread"].as_str();
            match self.post(&target.id, thread, text, None, mark).await {
                Ok(time) => Sent::Done(Reference {
                    link: match target.id == self.profile.channel {
                        true => None,
                        false => self.link(&target.id, &time).await.ok(),
                    },
                    id: format!("{}/{time}", target.id),
                }),
                Err(Trouble::Refused(why)) => Sent::Failed(why),
                Err(Trouble::NeverLeft | Trouble::Limited) => Sent::Failed("not_sent".into()),
                Err(Trouble::Unclear) => Sent::Unknown,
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
            let messages = self.recent(&target.id, payload["thread"].as_str()).await?;
            // What Gate says itself is never what a request sent, even where it
            // reads the same and carries no mark.
            let own: Vec<&Value> = messages
                .iter()
                .filter(|message| self.is_own(message) && !show::is_note(message))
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
            Ok(Some(Reference {
                id: format!("{}/{time}", target.id),
                link: match target.id == self.profile.channel {
                    true => None,
                    false => self.link(&target.id, time).await.ok(),
                },
            }))
        })
    }

    fn status<'a>(&'a self, at: &'a Place, text: Option<&'a str>) -> Task<'a, Result<()>> {
        Box::pin(async move {
            // Between these Slack writes links and mentions.
            let text = text.unwrap_or_default().replace(['<', '>'], "");
            let loading = json!([text]).to_string();
            let mut form = vec![
                ("channel_id", at.channel.as_str()),
                ("thread_ts", at.thread.as_str()),
                ("status", text.as_str()),
            ];
            // Slack puts a wording of its own in the place of the status, and
            // shows only a loading message as it stands.
            if !text.is_empty() {
                form.push(("loading_messages", &loading));
            }
            // The newer agents.sessions.setStatus takes no text of one's own
            // and needs the agent feature of Slack.
            self.client
                .call("assistant.threads.setStatus", &form)
                .await?;
            Ok(())
        })
    }

    fn person(&self) -> Option<&dyn Person> {
        Some(self)
    }

    fn listen(self: Arc<Self>, ear: Arc<dyn Ear>) -> Option<Task<'static, ()>> {
        Some(Box::pin(socket::listen(self, ear)))
    }
}

impl Person for Workspace {
    fn channel(&self) -> &str {
        &self.profile.channel
    }

    fn tell_in<'a>(
        &'a self,
        channel: &'a str,
        note: &'a Note,
        thread: Option<&'a str>,
        mark: &'a str,
    ) -> Task<'a, Result<String>> {
        Box::pin(async move {
            let (text, blocks) = show::note(note, mark);
            Ok(self
                .post(channel, thread, &text, Some(&blocks), mark)
                .await?)
        })
    }

    fn restate_in<'a>(
        &'a self,
        channel: &'a str,
        at: &'a str,
        note: &'a Note,
        mark: &'a str,
    ) -> Task<'a, Result<()>> {
        Box::pin(async move {
            let (text, blocks) = show::note(note, mark);
            let blocks = blocks.to_string();
            let form = [
                ("channel", channel),
                ("ts", at),
                ("text", &text),
                ("blocks", &blocks),
            ];
            self.client.call("chat.update", &form).await?;
            Ok(())
        })
    }

    fn take_back<'a>(&'a self, at: &'a str) -> Task<'a, Result<()>> {
        Box::pin(async move {
            let form = [("channel", self.profile.channel.as_str()), ("ts", at)];
            self.client.call("chat.delete", &form).await?;
            Ok(())
        })
    }

    fn told_in<'a>(
        &'a self,
        channel: &'a str,
        thread: Option<&'a str>,
        mark: &'a str,
    ) -> Task<'a, Result<Option<String>>> {
        Box::pin(async move {
            let messages = self.recent(channel, thread).await?;
            Ok(messages
                .iter()
                .find(|message| {
                    self.is_own(message)
                        && (mark::is_in(message, mark)
                            || message["blocks"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .any(|block| block["block_id"] == mark))
                })
                .and_then(|message| message["ts"].as_str())
                .map(Into::into))
        })
    }
}
