//! Where a client keeps the token that proves its grant.

use std::io::{Error, ErrorKind, Read, Result, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;

/// `$MESH_AUTOMATION_TOKEN_DIR`, else `mesh/automation` in the user's state
/// directory.
fn directory() -> Result<PathBuf> {
    let from_env = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    if let Some(directory) = from_env("MESH_AUTOMATION_TOKEN_DIR") {
        return Ok(directory);
    }
    from_env("XDG_STATE_HOME")
        .or_else(|| from_env("HOME").map(|home| home.join(".local/state")))
        .map(|state| state.join("mesh/automation"))
        .ok_or_else(|| {
            Error::new(
                ErrorKind::NotFound,
                "neither XDG_STATE_HOME nor HOME is set",
            )
        })
}

/// `client` must be a valid client name, which cannot leave the directory.
pub fn path(client: &str) -> Result<PathBuf> {
    if !valid_client_name(client) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "a client name is 1 to 64 letters, digits, '.', '_' or '-', starting with a letter or digit",
        ));
    }
    Ok(directory()?.join(format!("{client}.token")))
}

/// The naming rule of docs/spec/11-automation-ipc.md §2.
pub fn valid_client_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|first: char| first.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
}

pub fn load(client: &str) -> Option<String> {
    let mut token = String::new();
    std::fs::File::open(path(client).ok()?)
        .ok()?
        .take(256)
        .read_to_string(&mut token)
        .ok()?;
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_string())
}

/// Replace the stored token. The file is readable by its owner only from the
/// moment it exists.
pub fn save(client: &str, token: &str) -> Result<PathBuf> {
    let path = path(client)?;
    let directory = path.parent().expect("a token path has a directory");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    let staged = path.with_extension(format!("token.{}", std::process::id()));
    let _ = std::fs::remove_file(&staged);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&staged)
        .and_then(|mut file| writeln!(file, "{token}").and_then(|()| file.sync_all()))
        .and_then(|()| std::fs::rename(&staged, &path));
    if let Err(error) = written {
        let _ = std::fs::remove_file(&staged);
        return Err(error);
    }
    Ok(path)
}

/// Delete the stored token, if there is one.
pub fn remove(client: &str) -> Result<()> {
    match std::fs::remove_file(path(client)?) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_could_leave_the_directory_are_refused() {
        for name in ["", "..", "../x", "a/b", "-x", "a b"] {
            assert!(path(name).is_err(), "{name:?}");
        }
    }
}
