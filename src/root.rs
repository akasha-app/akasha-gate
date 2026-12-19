use crate::error::{GateError, Result};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

/// What fits into the address of a Unix socket, its final zero left out.
const LONGEST_SOCKET: usize = if cfg!(target_os = "macos") { 103 } else { 107 };

/// The directory Gate keeps its data in, as the environment names it.
///
/// It must be apart from the root the other components share: the agent can
/// write there, and must reach neither the keys nor the limits.
pub fn directory() -> Result<PathBuf> {
    let home = std::env::home_dir().filter(|home| home.is_absolute());
    let named = |name: &str, message| match std::env::var_os(name) {
        Some(dir) => {
            let dir = PathBuf::from(dir);
            match dir.is_absolute() {
                true => Ok(Some(dir)),
                false => Err(GateError::Configuration(message)),
            }
        }
        None => Ok(None),
    };
    let below_home = |path: &str| {
        home.as_ref()
            .map(|home| home.join(path))
            .ok_or(GateError::Configuration("there is no home directory"))
    };
    let dir = match named(
        "AKASHA_GATE_DIR",
        "AKASHA_GATE_DIR must be an absolute directory",
    )? {
        Some(dir) => dir,
        None => below_home(".local/share/akasha-gate")?,
    };
    let shared = match named("AKASHA_DATA", "AKASHA_DATA must be an absolute directory")? {
        Some(shared) => shared,
        None => below_home(".local/share/akasha")?,
    };
    apart(&dir, &shared)?;
    if crate::entrance::longest_socket(&dir) > LONGEST_SOCKET {
        return Err(GateError::Configuration(
            "Gate's directory has too long a path for the system's sockets; set AKASHA_GATE_DIR",
        ));
    }
    Ok(dir)
}

fn apart(dir: &Path, shared: &Path) -> Result<()> {
    let (dir, shared) = (settled(dir), settled(shared));
    if dir.starts_with(&shared) || shared.starts_with(&dir) {
        return Err(GateError::Configuration(
            "Gate's directory must be apart from AKASHA_DATA, which the agent can write to",
        ));
    }
    Ok(())
}

/// The path with symbolic links followed as far as it exists.
fn settled(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                plain.pop();
            }
            Component::CurDir => {}
            part => plain.push(part),
        }
        if let Ok(real) = plain.canonicalize() {
            plain = real;
        }
    }
    plain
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
    fn gates_directory_is_refused_inside_around_and_through_a_link_to_the_shared_root() {
        let at = tempfile::tempdir().unwrap();
        let shared = at.path().join("shared");
        std::fs::create_dir(&shared).unwrap();
        std::os::unix::fs::symlink(&shared, at.path().join("link")).unwrap();

        assert!(apart(&at.path().join("gate"), &shared).is_ok());
        assert!(apart(&at.path().join("shared-gate"), &shared).is_ok());
        for wrong in ["shared", "shared/gate", "", "link/gate", "gate/../shared/x"] {
            assert!(apart(&at.path().join(wrong), &shared).is_err(), "{wrong}");
        }
    }
}
