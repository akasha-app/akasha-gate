//! The vault: keys of accounts, sealed with an age key only this process
//! holds, one file per key in a directory of their own. Only Gate opens one,
//! when a call to a service needs it. The person can open a key without Gate,
//! with the master key and an age tool.

use crate::root::{make_private, replace};
use age::secrecy::ExposeSecret;
use akasha_gate_connector::error::{GateError, Result};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// The list of keys beside the sealed files. It holds no key.
const INDEX: &str = "index.toml";

/// The key the vault is sealed with: an age identity
/// (`AGE-SECRET-KEY-PQ-1…`).
#[derive(Clone)]
pub struct MasterKey(Arc<age::pq::Identity>);

impl MasterKey {
    pub fn parse(text: &str) -> Result<Self> {
        text.trim()
            .parse::<age::pq::Identity>()
            .map(|identity| Self(Arc::new(identity)))
            .map_err(|_| GateError::MasterKey("what was found is not an age key"))
    }

    /// A new key, written the way [`Self::parse`] reads it.
    pub fn generate() -> String {
        age::pq::Identity::generate()
            .to_string()
            .expose_secret()
            .to_owned()
    }

    fn recipient(&self) -> age::pq::Recipient {
        self.0.to_public()
    }
}

impl std::fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MasterKey(…)")
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Index {
    /// The public half of the master key, to tell a wrong one at once.
    #[serde(default)]
    recipient: String,
    #[serde(default)]
    keys: BTreeMap<String, Kept>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Kept {
    file: String,
    created: Timestamp,
    updated: Timestamp,
}

pub struct Vault {
    dir: PathBuf,
    key: MasterKey,
    /// Writes to the index one at a time.
    lock: Mutex<()>,
}

impl Vault {
    /// Whether a vault was begun in `dir`, so that a missing master key is a
    /// loss and not a first start.
    pub fn exists(dir: &Path) -> bool {
        dir.join(INDEX).exists()
    }

    /// Opens the vault in `dir`, or begins one for this key.
    pub fn open(dir: &Path, key: &MasterKey) -> Result<Self> {
        make_private(dir)?;
        let vault = Self {
            dir: dir.into(),
            key: key.clone(),
            lock: Mutex::default(),
        };
        let mut index = vault.index()?;
        let recipient = key.recipient().to_string();
        if index.recipient.is_empty() {
            index.recipient = recipient;
            vault.write_index(&index)?;
        } else if index.recipient != recipient {
            return Err(GateError::MasterKey(
                "the vault was sealed with another key",
            ));
        } else {
            vault.drop_strays(&index)?;
        }
        Ok(vault)
    }

    /// Removes the sealed files the index does not know, which are left when
    /// Gate was stopped between writing the two.
    fn drop_strays(&self, index: &Index) -> Result<()> {
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let is_key = Path::new(&name).extension().is_some_and(|end| end == "age");
            if is_key && !index.keys.values().any(|kept| name == *kept.file) {
                std::fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }

    /// Puts a key in, replacing one of the same name.
    pub fn put(&self, name: &str, value: &str, at: Timestamp) -> Result<()> {
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_:.".contains(&byte))
        {
            return Err(GateError::malformed(
                "a key's name is letters, digits and - _ : .",
            ));
        }
        if value.is_empty() {
            return Err(GateError::malformed("a key must not be empty"));
        }
        let sealed = self.seal(value)?;
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut index = self.index()?;
        let file = format!("{}.age", name.replace(':', "="));
        replace(&self.dir.join(&file), &sealed)?;
        let created = index.keys.get(name).map_or(at, |kept| kept.created);
        index.keys.insert(
            name.into(),
            Kept {
                file,
                created,
                updated: at,
            },
        );
        self.write_index(&index)
    }

    /// Puts a key in the place of this one, and says whether either was there.
    pub fn exchange(&self, name: &str, from: &str, to: &str, at: Timestamp) -> Result<bool> {
        let sealed = self.seal(to)?;
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        if !(self.reveal(name)?).is_some_and(|there| there == from || there == to) {
            return Ok(false);
        }
        let mut index = self.index()?;
        let Some(kept) = index.keys.get_mut(name) else {
            return Ok(false);
        };
        kept.updated = at;
        let file = self.dir.join(&kept.file);
        // Last, so that the old key is still there where the index is not
        // written.
        self.write_index(&index)?;
        replace(&file, &sealed)?;
        Ok(true)
    }

    fn seal(&self, value: &str) -> Result<Vec<u8>> {
        age::encrypt(&self.key.recipient(), value.as_bytes())
            .map_err(|_| GateError::MasterKey("a key could not be sealed"))
    }

    /// Takes a key out. Whether there was one.
    pub fn delete(&self, name: &str) -> Result<bool> {
        let _guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut index = self.index()?;
        let Some(kept) = index.keys.remove(name) else {
            return Ok(false);
        };
        self.write_index(&index)?;
        match std::fs::remove_file(self.dir.join(&kept.file)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(true),
        }
    }

    /// The names of the keys, and when each was last replaced.
    pub fn list(&self) -> Result<BTreeMap<String, Timestamp>> {
        Ok(self
            .index()?
            .keys
            .into_iter()
            .map(|(name, kept)| (name, kept.updated))
            .collect())
    }

    /// The key itself, for a call to a service.
    pub fn reveal(&self, name: &str) -> Result<Option<String>> {
        let Some(kept) = self.index()?.keys.remove(name) else {
            return Ok(None);
        };
        let sealed = std::fs::read(self.dir.join(&kept.file))?;
        let open = age::decrypt(self.key.0.as_ref(), &sealed)
            .map_err(|_| GateError::MasterKey("a key in the vault cannot be opened"))?;
        String::from_utf8(open)
            .map(Some)
            .map_err(|_| GateError::MasterKey("a key in the vault is damaged"))
    }

    fn index(&self) -> Result<Index> {
        match std::fs::read_to_string(self.dir.join(INDEX)) {
            Ok(text) => toml::from_str(&text)
                .map_err(|_| GateError::Configuration("the vault's index is damaged")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Index::default()),
            Err(error) => Err(error.into()),
        }
    }

    fn write_index(&self, index: &Index) -> Result<()> {
        let text = toml::to_string(index)
            .map_err(|_| GateError::Configuration("the vault's index cannot be written"))?;
        replace(&self.dir.join(INDEX), text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> MasterKey {
        MasterKey::parse(&MasterKey::generate()).unwrap()
    }

    #[test]
    fn a_key_is_listed_by_its_name_alone_and_no_file_holds_it_in_the_clear() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path(), &key()).unwrap();
        vault
            .put("studio:bot", "xoxb-correct-horse", Timestamp::UNIX_EPOCH)
            .unwrap();

        assert_eq!(
            vault.list().unwrap().into_keys().collect::<Vec<_>>(),
            ["studio:bot"]
        );
        assert_eq!(
            vault.reveal("studio:bot").unwrap().as_deref(),
            Some("xoxb-correct-horse")
        );
        for file in std::fs::read_dir(dir.path()).unwrap() {
            let bytes = std::fs::read(file.unwrap().path()).unwrap();
            assert!(!bytes.windows(5).any(|part| part == b"horse"));
        }
    }

    #[test]
    fn another_master_key_is_refused_before_anything_is_written() {
        let dir = tempfile::tempdir().unwrap();
        Vault::open(dir.path(), &key()).unwrap();
        assert!(matches!(
            Vault::open(dir.path(), &key()),
            Err(GateError::MasterKey(_))
        ));
    }

    #[test]
    fn a_sealed_file_left_by_a_stop_goes_at_the_next_start_and_no_other_does() {
        let dir = tempfile::tempdir().unwrap();
        let key = key();
        let vault = Vault::open(dir.path(), &key).unwrap();
        vault
            .put("studio:bot", "xoxb-kept", Timestamp::UNIX_EPOCH)
            .unwrap();
        std::fs::copy(
            dir.path().join("studio=bot.age"),
            dir.path().join("studio=left.age"),
        )
        .unwrap();

        let vault = Vault::open(dir.path(), &key).unwrap();
        assert!(!dir.path().join("studio=left.age").exists());
        assert_eq!(
            vault.reveal("studio:bot").unwrap().as_deref(),
            Some("xoxb-kept")
        );
    }

    #[test]
    fn a_key_that_is_there_no_more_is_not_replaced_by_what_it_became() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path(), &key()).unwrap();
        let at = Timestamp::UNIX_EPOCH;
        assert!(!vault.exchange("hub:a:token", "one", "two", at).unwrap());
        assert_eq!(vault.reveal("hub:a:token").unwrap(), None);
        vault.put("hub:a:token", "one", at).unwrap();
        assert!(vault.exchange("hub:a:token", "one", "two", at).unwrap());
        assert!(!vault.exchange("hub:a:token", "one", "three", at).unwrap());
        assert_eq!(vault.reveal("hub:a:token").unwrap().unwrap(), "two");
        // It can be there though an error was told of it.
        assert!(vault.exchange("hub:a:token", "one", "two", at).unwrap());
    }

    #[test]
    fn names_that_differ_only_in_punctuation_do_not_share_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path(), &key()).unwrap();
        let at = Timestamp::UNIX_EPOCH;
        vault.put("a:b", "one", at).unwrap();
        vault.put("a-b", "two", at).unwrap();
        assert_eq!(vault.reveal("a:b").unwrap().as_deref(), Some("one"));
        assert!(vault.put("a/b", "three", at).is_err());
        assert!(vault.delete("a:b").unwrap());
        assert_eq!(vault.reveal("a:b").unwrap(), None);
        assert_eq!(vault.reveal("a-b").unwrap().as_deref(), Some("two"));
    }
}
