use akasha_gate_connector::error::{GateError, Result};
use akasha_gate_core::longest_socket;
use std::ffi::OsString;
use std::path::PathBuf;

/// What fits into the address of a Unix socket, its final zero left out.
const LONGEST_SOCKET: usize = if cfg!(target_os = "macos") { 103 } else { 107 };

/// Gate's folder in the directory of Akasha, as the environment names it.
pub fn directory() -> Result<PathBuf> {
    let dir = folder(std::env::var_os("AKASHA_DIR"), std::env::home_dir())?;
    if longest_socket(&dir) > LONGEST_SOCKET {
        return Err(GateError::Configuration(
            "AKASHA_DIR is too long a path for the system's sockets; name a shorter one",
        ));
    }
    Ok(dir)
}

fn folder(named: Option<OsString>, home: Option<PathBuf>) -> Result<PathBuf> {
    let root = match named {
        Some(named) => Some(PathBuf::from(named))
            .filter(|root| root.is_absolute())
            .ok_or(GateError::Configuration(
                "AKASHA_DIR must be an absolute path",
            ))?,
        None => home
            .filter(|home| home.is_absolute())
            .ok_or(GateError::Configuration("there is no home directory"))?
            .join(".local/share/akasha"),
    };
    Ok(root.join("gate"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn gates_folder_lies_in_the_directory_the_environment_names_or_below_home() {
        let home = || Some(PathBuf::from("/home/mika"));
        let found = |named: Option<&str>| folder(named.map(Into::into), home());
        assert_eq!(
            found(Some("/srv/trial")).unwrap(),
            Path::new("/srv/trial/gate")
        );
        assert_eq!(
            found(None).unwrap(),
            Path::new("/home/mika/.local/share/akasha/gate")
        );
        for wrong in ["", "trial", "./trial", "~/trial"] {
            assert!(found(Some(wrong)).is_err(), "{wrong}");
        }
        assert!(folder(None, None).is_err());
    }
}
