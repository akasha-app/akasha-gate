//! What the person sets in `config.toml`.

use crate::hook::About;
use crate::program::Program;
use akasha_gate_connector::error::{GateError, Result};
use serde::Deserialize;
use serde::de::IgnoredAny;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    /// How long the text of what was sent or stopped is kept.
    pub content_days: u16,
    /// How many events wait for a receiver before the oldest are dropped.
    pub arrivals: u32,
    pub hooks: Vec<Line>,
    /// Gate asks no questions of its own any more. A file from when it did
    /// must not keep it from starting.
    #[serde(rename = "question_hours")]
    _question_hours: IgnoredAny,
    #[serde(rename = "questions")]
    _questions: IgnoredAny,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            content_days: 90,
            arrivals: 10_000,
            hooks: Vec::new(),
            _question_hours: IgnoredAny,
            _questions: IgnoredAny,
        }
    }
}

/// A hook that is a program.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Line {
    name: String,
    run: Vec<String>,
    #[serde(default = "patience")]
    seconds: u32,
    on: Option<Vec<Subject>>,
}

fn patience() -> u32 {
    20
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Subject {
    Out,
    Result,
    Event,
}

impl Config {
    pub fn read(dir: &Path) -> Result<Self> {
        let found: Self = match std::fs::read_to_string(dir.join("config.toml")) {
            Ok(text) => toml::from_str(&text)
                .map_err(|_| GateError::Configuration("config.toml is not understood"))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error.into()),
        };
        if found.content_days == 0
            || found.arrivals == 0
            || found.hooks.iter().any(|hook| hook.seconds == 0)
        {
            return Err(GateError::Configuration(
                "a number in config.toml must be above zero",
            ));
        }
        Ok(found)
    }
}

impl TryFrom<Line> for Program {
    type Error = GateError;

    fn try_from(line: Line) -> Result<Self> {
        let mut run = line.run.into_iter();
        let program = run
            .next()
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or(GateError::Configuration(
                "`run` of a hook must begin with the absolute path of a program",
            ))?;
        let on = line
            .on
            .unwrap_or_else(|| vec![Subject::Out, Subject::Result, Subject::Event]);
        if on.is_empty() {
            return Err(GateError::Configuration("`on` of a hook names nothing"));
        }
        let about = on.into_iter().map(|one| match one {
            Subject::Out => About::Out,
            Subject::Result => About::Result,
            Subject::Event => About::Event,
        });
        Ok(Self {
            name: line.name,
            about: about.collect(),
            program,
            arguments: run.collect(),
            patience: Duration::from_secs(line.seconds.into()),
        })
    }
}
