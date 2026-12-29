use akasha_gate_connector::error::{GateError, Result};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// What cannot be made again, below Gate's folder.
pub fn data(dir: &Path) -> PathBuf {
    dir.join("data")
}

/// What means something on this computer alone, below Gate's folder.
pub fn local(dir: &Path) -> PathBuf {
    dir.join("local")
}

pub fn vault(dir: &Path) -> PathBuf {
    local(dir).join("vault")
}

/// Creates the directory for this account alone, or closes it to others.
pub fn make_private(path: &Path) -> Result<()> {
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
pub fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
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
