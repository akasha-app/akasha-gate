//! Where the vault's master key comes from.

use crate::vault::{MasterKey, Vault};
use akasha_gate_connector::error::{GateError, Result};
use std::path::Path;

/// The environment variable a server hands the master key over in.
pub const KEY_VARIABLE: &str = "AKASHA_GATE_KEY";

/// A place that keeps the master key. Tests use one of their own: the
/// person's keychain is not theirs to write to.
pub trait KeyStore: Send + Sync {
    fn load(&self) -> Result<Option<MasterKey>>;
    fn save(&self, key: &str) -> Result<()>;
}

/// The master key for the vault in `dir`. A first start makes one; a vault
/// whose key is gone is never given a new one, which would hide the loss.
pub fn master_key(store: &dyn KeyStore, vault: &Path) -> Result<MasterKey> {
    if let Some(key) = store.load()? {
        return Ok(key);
    }
    if Vault::exists(vault) {
        return Err(GateError::MasterKey(
            "the vault exists, but its key was not found",
        ));
    }
    let key = MasterKey::generate();
    store.save(&key)?;
    MasterKey::parse(&key)
}

/// The key of the Gate in `dir`: the environment where it names one, else the
/// system's keychain.
pub fn system(dir: &Path) -> Result<Box<dyn KeyStore>> {
    if let Some(key) = std::env::var_os(KEY_VARIABLE) {
        if cfg!(target_os = "macos") {
            // There every program of the account can read the environment of
            // every other one.
            return Err(GateError::MasterKey(
                "AKASHA_GATE_KEY is not safe on macOS; unset it to use the keychain",
            ));
        }
        let key = key
            .into_string()
            .map_err(|_| GateError::MasterKey("AKASHA_GATE_KEY is not an age key"))?;
        return Ok(Box::new(Given(MasterKey::parse(&key)?)));
    }
    keychain(dir)
}

/// A master key whoever starts Gate holds already.
pub struct Given(pub MasterKey);

impl KeyStore for Given {
    fn load(&self) -> Result<Option<MasterKey>> {
        Ok(Some(self.0.clone()))
    }

    fn save(&self, _key: &str) -> Result<()> {
        Err(GateError::MasterKey("the key given cannot be exchanged"))
    }
}

/// The system's keychain, where it has one.
#[cfg(target_os = "macos")]
pub fn keychain(dir: &Path) -> Result<Box<dyn KeyStore>> {
    // Two directories are two Gates, so a trial never takes the key of the
    // real one or leaves its own in that place.
    Ok(Box::new(Keychain {
        account: crate::root::vault(dir).to_string_lossy().into_owned(),
    }))
}

#[cfg(not(target_os = "macos"))]
pub fn keychain(_dir: &Path) -> Result<Box<dyn KeyStore>> {
    Err(GateError::MasterKey(
        "set AKASHA_GATE_KEY; `akasha-gate key` prints a new one",
    ))
}

#[cfg(target_os = "macos")]
struct Keychain {
    account: String,
}

#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "akasha-gate";

#[cfg(target_os = "macos")]
impl KeyStore for Keychain {
    fn load(&self) -> Result<Option<MasterKey>> {
        use security_framework::passwords::get_generic_password;
        const NOT_FOUND: i32 = -25300;
        match get_generic_password(KEYCHAIN_SERVICE, &self.account) {
            Ok(key) => String::from_utf8(key)
                .map_err(|_| GateError::MasterKey("the keychain item is damaged"))
                .and_then(|key| MasterKey::parse(&key).map(Some)),
            Err(error) if error.code() == NOT_FOUND => Ok(None),
            Err(_) => Err(GateError::MasterKey(
                "the keychain did not give it out; is it locked?",
            )),
        }
    }

    fn save(&self, key: &str) -> Result<()> {
        use security_framework::passwords::set_generic_password;
        set_generic_password(KEYCHAIN_SERVICE, &self.account, key.as_bytes())
            .map_err(|_| GateError::MasterKey("the keychain did not take it; is it locked?"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Pocket(Mutex<Option<String>>);

    impl KeyStore for Pocket {
        fn load(&self) -> Result<Option<MasterKey>> {
            let kept = self.0.lock().unwrap();
            kept.as_deref().map(MasterKey::parse).transpose()
        }
        fn save(&self, key: &str) -> Result<()> {
            *self.0.lock().unwrap() = Some(key.into());
            Ok(())
        }
    }

    #[test]
    fn the_first_start_makes_a_key_and_the_next_one_finds_it() {
        let dir = tempfile::tempdir().unwrap();
        let pocket = Pocket::default();
        let key = master_key(&pocket, dir.path()).unwrap();
        Vault::open(dir.path(), &key).unwrap();
        let again = master_key(&pocket, dir.path()).unwrap();
        assert!(Vault::open(dir.path(), &again).is_ok());
    }

    #[test]
    fn a_vault_whose_key_is_gone_is_not_given_a_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let key = master_key(&Pocket::default(), dir.path()).unwrap();
        Vault::open(dir.path(), &key).unwrap();
        let emptied = Pocket::default();
        assert!(matches!(
            master_key(&emptied, dir.path()),
            Err(GateError::MasterKey(_))
        ));
        assert!(emptied.load().unwrap().is_none());
    }
}
