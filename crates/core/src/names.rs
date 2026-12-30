//! The names things go by, each a type of its own.

use akasha_gate_connector::error::{GateError, Result};
use serde::{Deserialize, Serialize};

macro_rules! names {
    ($($(#[$about:meta])* $name:ident,)*) => {$(
        $(#[$about])*
        #[derive(
            Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<String> for $name {
            fn from(name: String) -> Self {
                Self(name)
            }
        }

        impl From<&str> for $name {
            fn from(name: &str) -> Self {
                Self(name.into())
            }
        }
    )*};
}

names! {
    CallId,
    RunId,
    EventId,
    /// New with every connecting, also under a name used before. It stays when
    /// only the keys change.
    AccountId,
    /// An AI the person let in.
    AiId,
    /// Whoever is offered what arrives.
    ReceiverName,
}

impl CallId {
    pub(crate) fn number(&self) -> Option<i64> {
        self.0.parse().ok()
    }
}

impl From<i64> for CallId {
    fn from(number: i64) -> Self {
        Self(number.to_string())
    }
}

/// A bare word that says why. It never holds a text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Code(String);

impl Code {
    /// Nothing where the word holds anything but lower-case letters, digits
    /// and `_`, or is too long to be one.
    fn parse(word: &str) -> Option<Self> {
        let bare = (1..=64).contains(&word.len())
            && word
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
        bare.then(|| Self(word.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::str::FromStr for Code {
    type Err = GateError;

    fn from_str(word: &str) -> Result<Self> {
        Self::parse(word).ok_or_else(|| {
            GateError::malformed("a code is up to 64 lower-case letters, digits and _")
        })
    }
}

impl Code {
    /// What is no bare word becomes `unnamed`, since it could quote a text.
    pub(crate) fn bare(word: &str) -> Self {
        Self::parse(word).unwrap_or_else(|| Self("unnamed".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_never_becomes_a_code() {
        assert_eq!(Code::bare("person_refused").as_str(), "person_refused");
        for text in ["", "The proof is ready", "Said", &"a".repeat(65)] {
            assert_eq!(Code::bare(text).as_str(), "unnamed", "{text}");
            assert!(text.parse::<Code>().is_err(), "{text}");
        }
    }
}
