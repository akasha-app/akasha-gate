use serde_json::{Value, json};

/// Why a request failed. The messages name what was wrong and never quote
/// what was sent, a text from a service or a key: they end up in logs the
/// person did not choose to fill.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GateError {
    #[error("malformed request: {0}")]
    Malformed(String),
    #[error("this entrance does not allow the operation")]
    NotAllowed,
    #[error("no account has this name")]
    UnknownAccount,
    #[error("an account has this name already")]
    AccountExists,
    #[error("the first version connects one account of this kind")]
    OneAccountOnly,
    #[error("no setup waits under this state; begin again")]
    UnknownSetup,
    #[error("the new keys belong to another account; remove this one and connect that one")]
    AccountDiffers,
    #[error("Gate has no code for this action on this account, so it is refused")]
    UnknownAction,
    #[error("the service knows no target of this name, or more than one")]
    UnknownTarget,
    #[error("no request of yours has this number")]
    UnknownRequest,
    #[error("no open run has this name")]
    UnknownRun,
    #[error("no words of the person support this run, so it has none to pass on")]
    NoWords,
    #[error("the run has ended")]
    RunEnded,
    #[error("the key was used for a different request")]
    KeyReused,
    #[error("too many requests wait for the person; withdraw one or wait for an answer")]
    TooManyWaiting,
    #[error("too much was asked for this work within an hour; go on later")]
    TooOften,
    #[error("a rule of the person forbids this")]
    Forbidden,
    #[error("the rules cannot be used, so nothing is done until the person mends them: {0}")]
    RulesUnusable(String),
    #[error("no rule matches")]
    UnknownRule,
    #[error("the request no longer waits for an answer")]
    NotWaiting,
    #[error("a request under way keeps its text; answer it or wait for its end first")]
    UnderWay,
    #[error("the request changed since the version named; read it again")]
    StaleVersion,
    #[error("the service refused ({0})")]
    ServiceRefused(String),
    #[error(
        "permissions are missing: {0}; add them, install the app again where there is one, and connect"
    )]
    MissingPermission(String),
    #[error("the service could not be reached; nothing was sent")]
    ServiceUnreachable,
    #[error("the vault needs its master key: {0}")]
    MasterKey(&'static str),
    #[error("Gate is not running, or this entrance is closed")]
    NotRunning,
    #[error("another Gate runs on this directory")]
    AlreadyRunning,
    #[error("the installed skill was edited and is left as it is")]
    SkillConflict,
    #[error("invalid configuration: {0}")]
    Configuration(&'static str),
    #[error("another version of akasha-gate wrote the data")]
    UnsupportedData,
    #[error("the record failed ({0})")]
    Storage(String),
    #[error("a file operation failed ({0})")]
    Io(std::io::ErrorKind),
}

impl GateError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Malformed(_) => "malformed_request",
            Self::NotAllowed => "not_allowed",
            Self::UnknownAccount => "unknown_account",
            Self::AccountExists => "account_exists",
            Self::OneAccountOnly => "one_account_only",
            Self::UnknownSetup => "unknown_setup",
            Self::AccountDiffers => "account_differs",
            Self::UnknownAction => "unknown_action",
            Self::UnknownTarget => "unknown_target",
            Self::UnknownRequest => "unknown_request",
            Self::UnknownRun => "unknown_run",
            Self::NoWords => "no_words",
            Self::RunEnded => "run_ended",
            Self::KeyReused => "key_reused",
            Self::TooManyWaiting => "too_many_waiting",
            Self::TooOften => "too_often",
            Self::Forbidden => "forbidden",
            Self::RulesUnusable(_) => "rules_unusable",
            Self::UnknownRule => "unknown_rule",
            Self::NotWaiting => "not_waiting",
            Self::UnderWay => "under_way",
            Self::StaleVersion => "stale_version",
            Self::ServiceRefused(_) => "service_refused",
            Self::MissingPermission(_) => "missing_permission",
            Self::ServiceUnreachable => "service_unreachable",
            Self::MasterKey(_) => "master_key",
            Self::NotRunning => "not_running",
            Self::AlreadyRunning => "already_running",
            Self::SkillConflict => "skill_conflict",
            Self::Configuration(_) => "invalid_configuration",
            Self::UnsupportedData => "unsupported_data",
            Self::Storage(_) => "storage_error",
            Self::Io(_) => "io_error",
        }
    }

    pub fn to_response(&self) -> Value {
        json!({ "error": { "code": self.code(), "message": self.to_string() } })
    }

    pub(crate) fn malformed(message: impl Into<String>) -> Self {
        Self::Malformed(message.into())
    }

    /// A refusal under the name the service gave it. Anything but a bare
    /// code could quote what was sent, a key included.
    pub fn refused(code: &str) -> Self {
        let bare = !code.is_empty()
            && code.len() <= 64
            && code
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
        Self::ServiceRefused(if bare { code } else { "unnamed" }.into())
    }
}

impl From<rusqlite::Error> for GateError {
    fn from(error: rusqlite::Error) -> Self {
        // SQLite's own messages can contain paths and values.
        Self::Storage(match error.sqlite_error_code() {
            Some(code) => format!("{code:?}"),
            None => "unexpected result".into(),
        })
    }
}

impl From<std::io::Error> for GateError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.kind())
    }
}

pub type Result<T, E = GateError> = std::result::Result<T, E>;
