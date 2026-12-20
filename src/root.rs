use crate::error::{GateError, Result};
use std::ffi::OsString;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// What fits into the address of a Unix socket, its final zero left out.
const LONGEST_SOCKET: usize = if cfg!(target_os = "macos") { 103 } else { 107 };

/// Gate's folder in the directory of Akasha, as the environment names it.
pub fn directory() -> Result<PathBuf> {
    let dir = folder(std::env::var_os("AKASHA_DIR"), std::env::home_dir())?;
    if crate::entrance::longest_socket(&dir) > LONGEST_SOCKET {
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

/// What cannot be made again, below Gate's folder.
pub(crate) fn data(dir: &Path) -> PathBuf {
    dir.join("data")
}

/// What means something on this computer alone, below Gate's folder.
pub(crate) fn local(dir: &Path) -> PathBuf {
    dir.join("local")
}

pub(crate) fn vault(dir: &Path) -> PathBuf {
    local(dir).join("vault")
}

/// Creates the directory for this account alone, or closes it to others.
pub(crate) fn make_private(path: &Path) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    if std::fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Writes the file whole or not at all, readable by this account alone.
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let dir = path
        .parent()
        .ok_or(GateError::Configuration("a file of Gate needs a directory"))?;
    // A temporary file is created with mode 0600.
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    staged.write_all(bytes)?;
    staged.as_file().sync_all()?;
    staged.persist(path).map_err(|failed| failed.error)?;
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
