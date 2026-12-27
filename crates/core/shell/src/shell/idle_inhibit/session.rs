use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use super::super::ipc::current_uid;

pub(super) struct SessionMarker {
    path: PathBuf,
    enabled: bool,
}

impl SessionMarker {
    pub(super) fn current(interface: &str, provider: &str) -> Option<Self> {
        // With an inherited descriptor the advertised path may name a
        // different compositor. Never guess which session to resume.
        if std::env::var_os("WAYLAND_SOCKET").is_some() {
            return None;
        }
        let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
        let display = std::env::var_os("WAYLAND_DISPLAY")?;
        Self::for_socket(
            &runtime,
            &runtime.join(display),
            &mesh_core_config::default_module_graph_path(),
            interface,
            provider,
        )
    }

    pub(super) fn for_socket(
        runtime: &Path,
        socket: &Path,
        graph: &Path,
        interface: &str,
        provider: &str,
    ) -> Option<Self> {
        let owner = current_uid();
        let directory = runtime.symlink_metadata().ok()?;
        if !runtime.is_absolute()
            || !directory.is_dir()
            || directory.uid() != owner
            || directory.mode() & 0o077 != 0
        {
            return None;
        }
        let socket = socket.symlink_metadata().ok()?;
        if !socket.file_type().is_socket() || socket.uid() != owner {
            return None;
        }
        // Display names are routinely reused by the next compositor,
        // including when logind keeps the user's runtime directory alive.
        let mut key = Sha256::new();
        for field in [
            graph.as_os_str().as_encoded_bytes(),
            interface.as_bytes(),
            provider.as_bytes(),
        ] {
            key.update(field);
            key.update([0]);
        }
        key.update(socket.dev().to_le_bytes());
        key.update(socket.ino().to_le_bytes());
        key.update(socket.ctime().to_le_bytes());
        key.update(socket.ctime_nsec().to_le_bytes());
        let path = runtime.join(format!("mesh-idle-{:x}", key.finalize()));
        let enabled = match path.symlink_metadata() {
            Ok(file)
                if file.is_file()
                    && file.uid() == owner
                    && file.nlink() == 1
                    && file.len() == 0
                    && file.mode() & 0o077 == 0 =>
            {
                true
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            _ => return None,
        };
        Some(Self { path, enabled })
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn remember(&mut self, enabled: bool) {
        if enabled == self.enabled {
            return;
        }
        // Only a change of the active request touches the local runtime
        // directory. A failed write must never add I/O to every frame.
        self.enabled = enabled;
        let result = if enabled {
            fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&self.path)
                .map(drop)
        } else {
            fs::remove_file(&self.path)
        };
        if let Err(error) = result {
            tracing::warn!(%error, "could not remember Wayland idle inhibition for this session");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::os::unix::net::UnixListener;

    #[test]
    fn idle_marker_is_scoped_to_the_socket_graph_and_provider() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path();
        fs::set_permissions(runtime, fs::Permissions::from_mode(0o700)).unwrap();
        let socket = runtime.join("wayland-0");
        let listener = UnixListener::bind(&socket).unwrap();
        let open = |graph: &str, interface: &str, provider: &str| {
            SessionMarker::for_socket(runtime, &socket, Path::new(graph), interface, provider)
                .unwrap()
        };
        let current = || open("/graph", "idle", "@test/idle");
        let mut marker = current();
        assert!(!marker.enabled());
        marker.remember(true);
        assert!(current().enabled());
        assert!(!open("/other", "idle", "@test/idle").enabled());
        assert!(!open("/graph", "other", "@test/idle").enabled());
        assert!(!open("/graph", "idle", "@test/other").enabled());
        marker.remember(false);
        assert!(!current().enabled());
        marker.remember(true);
        fs::remove_file(&socket).unwrap();
        let _next = UnixListener::bind(&socket).unwrap();
        assert!(!current().enabled());
        drop(listener);
    }

    #[test]
    fn idle_marker_rejects_symlinks_public_directories_and_non_sockets() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path();
        fs::set_permissions(runtime, fs::Permissions::from_mode(0o700)).unwrap();
        let socket = runtime.join("wayland-0");
        let open =
            || SessionMarker::for_socket(runtime, &socket, Path::new("/graph"), "idle", "provider");
        fs::write(&socket, "").unwrap();
        assert!(open().is_none());
        fs::remove_file(&socket).unwrap();
        let _listener = UnixListener::bind(&socket).unwrap();
        let path = open().unwrap().path;
        let other = runtime.join("other");
        fs::write(&other, "unchanged").unwrap();
        symlink(&other, &path).unwrap();
        assert!(open().is_none());
        assert_eq!(fs::read_to_string(other).unwrap(), "unchanged");
        fs::remove_file(path).unwrap();
        fs::set_permissions(runtime, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(open().is_none());
    }
}
