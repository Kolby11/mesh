//! Which remedy a module update for a newer runtime needs: restarting into
//! the MESH binary on disk, or updating MESH first. See
//! `docs/spec/01-module-system.md` §3.5.

use super::*;
use mesh_core_module::package::{RUNTIME_REVISION, RuntimeHold, RuntimeIncompatibility};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::time::{Duration, Instant};

/// How often the binary on disk is checked for a replacement while a module
/// waits for a newer runtime.
const INSTALLED_BINARY_CHECK_INTERVAL: Duration = Duration::from_secs(5);
/// A healthy `mesh-shell version --json` answers in milliseconds.
const PROBE_TIMEOUT: Duration = Duration::from_secs(1);

/// What makes a held or left-out module loadable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::shell) enum RuntimeRemedy {
    /// The binary on disk is new enough; this process predates it.
    Restart,
    /// The binary on disk is too old as well.
    Update,
}

impl RuntimeRemedy {
    pub(in crate::shell) fn for_requirement(required: u32, installed: Option<u32>) -> Self {
        if installed.is_some_and(|installed| installed >= required) {
            Self::Restart
        } else {
            Self::Update
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    device: u64,
    inode: u64,
    len: u64,
    modified: (i64, i64),
}

impl FileIdentity {
    fn of(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        Some(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            len: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
        })
    }
}

/// The MESH binary this process was started from, as it is on disk now.
#[derive(Debug)]
pub(in crate::shell) struct InstalledRuntime {
    executable: Option<PathBuf>,
    /// The file this process is running.
    started: Option<FileIdentity>,
    /// The last replacement probed, and the revision it reported.
    probed: Option<(FileIdentity, Option<u32>)>,
    next_check: Instant,
    revision: Option<u32>,
    probe: fn(&Path) -> Option<u32>,
}

impl InstalledRuntime {
    /// Call before anything can replace the binary: the path is read once.
    pub(in crate::shell) fn capture() -> Self {
        Self::at(std::env::current_exe().ok(), probe_runtime_revision)
    }

    fn at(executable: Option<PathBuf>, probe: fn(&Path) -> Option<u32>) -> Self {
        let started = executable.as_deref().and_then(FileIdentity::of);
        Self {
            executable,
            started,
            probed: None,
            next_check: Instant::now(),
            revision: Some(RUNTIME_REVISION),
            probe,
        }
    }

    /// A binary on disk that reports `revision`, without touching the disk.
    #[cfg(test)]
    pub(in crate::shell) fn reporting(revision: Option<u32>) -> Self {
        Self {
            executable: None,
            started: None,
            probed: None,
            next_check: Instant::now() + Duration::from_secs(3600),
            revision,
            probe: |_| None,
        }
    }

    pub(in crate::shell) fn executable(&self) -> Option<&Path> {
        self.executable.as_deref()
    }

    /// Runtime revision of the binary on disk; `None` when it is missing or
    /// does not report one, as a binary older than the revision scheme does.
    /// The file is examined at most once per
    /// [`INSTALLED_BINARY_CHECK_INTERVAL`] and run only after it changed.
    pub(in crate::shell) fn revision(&mut self, now: Instant) -> Option<u32> {
        if now < self.next_check {
            return self.revision;
        }
        self.next_check = now + INSTALLED_BINARY_CHECK_INTERVAL;
        let current = self.executable.as_deref().and_then(FileIdentity::of);
        self.revision = match (current, self.executable.as_deref()) {
            (Some(current), _) if Some(current) == self.started => Some(RUNTIME_REVISION),
            (Some(current), Some(path)) => match self.probed {
                Some((probed, revision)) if probed == current => revision,
                _ => {
                    let revision = (self.probe)(path);
                    self.probed = Some((current, revision));
                    revision
                }
            },
            _ => None,
        };
        self.revision
    }
}

/// Ask a MESH binary for its runtime revision without loading any module.
fn probe_runtime_revision(executable: &Path) -> Option<u32> {
    let mut child = std::process::Command::new(executable)
        .args(["version", "--json"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    parse_version_report(&output.stdout)
}

fn parse_version_report(stdout: &[u8]) -> Option<u32> {
    let report: serde_json::Value = serde_json::from_slice(stdout).ok()?;
    u32::try_from(report.get("runtime_revision")?.as_u64()?).ok()
}

fn incompatibility_json(
    incompatibility: &RuntimeIncompatibility,
    installed: Option<u32>,
) -> serde_json::Value {
    serde_json::json!({
        "module_id": incompatibility.module_id,
        "module_name": mesh_core_diagnostics::readable_module_name(&incompatibility.module_id),
        "required_revision": incompatibility.required_revision,
        "hold": incompatibility.hold,
        "remedy": RuntimeRemedy::for_requirement(incompatibility.required_revision, installed),
    })
}

/// User-facing wording for one incompatibility, shared by `mesh.diagnostics`.
pub(in crate::shell) fn incompatibility_summary(
    incompatibility: &RuntimeIncompatibility,
    installed: Option<u32>,
) -> String {
    let state = match incompatibility.hold {
        RuntimeHold::Held => "Its earlier version keeps running.",
        RuntimeHold::Excluded => "It is not loaded.",
    };
    match RuntimeRemedy::for_requirement(incompatibility.required_revision, installed) {
        RuntimeRemedy::Restart => format!("Restart MESH to load the update. {state}"),
        RuntimeRemedy::Update => format!("Update MESH, then restart it. {state}"),
    }
}

impl Shell {
    pub(in crate::shell) fn runtime_incompatibilities(&self) -> &[RuntimeIncompatibility] {
        self.installed_module_graph
            .as_ref()
            .map_or(&[], |graph| graph.runtime_incompatibilities())
    }

    /// Revision of the binary on disk, examined only while a module waits
    /// for a newer runtime. Otherwise this process's own revision.
    pub(in crate::shell) fn installed_runtime_revision(&mut self) -> Option<u32> {
        if self.runtime_incompatibilities().is_empty() {
            return Some(RUNTIME_REVISION);
        }
        self.installed_runtime.revision(Instant::now())
    }

    /// The `runtime` member of `mesh.packages`.
    pub(in crate::shell) fn runtime_compatibility_json(
        &self,
        installed: Option<u32>,
    ) -> serde_json::Value {
        let modules = self
            .runtime_incompatibilities()
            .iter()
            .map(|incompatibility| incompatibility_json(incompatibility, installed))
            .collect::<Vec<_>>();
        let remedy = self
            .runtime_incompatibilities()
            .iter()
            .map(|incompatibility| {
                RuntimeRemedy::for_requirement(incompatibility.required_revision, installed)
            })
            // A restart is offered as soon as it loads any waiting module.
            .min_by_key(|remedy| *remedy != RuntimeRemedy::Restart);
        serde_json::json!({
            "revision": RUNTIME_REVISION,
            "installed_revision": installed,
            "remedy": remedy,
            "modules": modules,
        })
    }

    /// Shut down and let the caller of [`Shell::run`] start the binary on
    /// disk in this process's place. Only a user request reaches this.
    pub(in crate::shell) fn begin_restart(&mut self) {
        if self.begin_shutdown() {
            self.restart_requested = true;
            tracing::info!("shell restart requested");
        }
    }

    /// Whether [`Shell::run`] returned because a restart was requested.
    pub fn restart_requested(&self) -> bool {
        self.restart_requested
    }

    /// Replace this process with the binary it was started from, as it is on
    /// disk now, with the original arguments. Call after [`Shell::run`]
    /// returned and the shell was dropped. Returns only on failure.
    pub fn exec_installed_binary(executable: &Path) -> std::io::Error {
        std::process::Command::new(executable)
            .args(std::env::args_os().skip(1))
            .exec()
    }

    /// Path of the binary this process was started from.
    pub fn installed_binary(&self) -> Option<PathBuf> {
        self.installed_runtime.executable().map(Path::to_path_buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_restart_helps_only_when_the_binary_on_disk_is_new_enough() {
        assert_eq!(RuntimeRemedy::for_requirement(3, Some(3)), RuntimeRemedy::Restart);
        assert_eq!(RuntimeRemedy::for_requirement(3, Some(4)), RuntimeRemedy::Restart);
        assert_eq!(RuntimeRemedy::for_requirement(3, Some(2)), RuntimeRemedy::Update);
        assert_eq!(RuntimeRemedy::for_requirement(3, None), RuntimeRemedy::Update);
    }

    #[test]
    fn version_report_carries_the_runtime_revision() {
        assert_eq!(
            parse_version_report(br#"{"version":"0.1.0","runtime_revision":7}"#),
            Some(7)
        );
        assert_eq!(parse_version_report(b"mesh-shell 0.1.0\n"), None);
        assert_eq!(parse_version_report(br#"{"version":"0.1.0"}"#), None);
    }

    fn write_binary(path: &Path, script: &str) {
        let staged = path.with_extension("staged");
        std::fs::write(&staged, script).unwrap();
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Replaced by rename, as a build or package manager does.
        std::fs::rename(&staged, path).unwrap();
    }

    #[test]
    fn the_unreplaced_binary_is_this_process_and_is_never_run() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mesh-shell");
        write_binary(&path, "#!/bin/sh\nexit 1\n");
        let mut installed = InstalledRuntime::at(Some(path), |_| panic!("probed"));
        assert_eq!(installed.revision(Instant::now()), Some(RUNTIME_REVISION));
    }

    #[test]
    fn a_replaced_binary_is_asked_for_its_revision_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mesh-shell");
        write_binary(&path, "#!/bin/sh\nexit 1\n");
        let mut installed = InstalledRuntime::at(Some(path.clone()), probe_runtime_revision);

        write_binary(
            &path,
            "#!/bin/sh\necho ran >> \"$0.runs\"\necho '{\"runtime_revision\":41}'\n",
        );
        let later = Instant::now();
        assert_eq!(installed.revision(later), Some(41));
        assert_eq!(installed.revision(later + INSTALLED_BINARY_CHECK_INTERVAL), Some(41));
        let runs = std::fs::read_to_string(dir.path().join("mesh-shell.runs")).unwrap();
        assert_eq!(runs.lines().count(), 1);

        // A binary from before the revision scheme prints no report.
        write_binary(&path, "#!/bin/sh\necho 'mesh-shell 0.1.0'\n");
        assert_eq!(
            installed.revision(later + INSTALLED_BINARY_CHECK_INTERVAL * 2),
            None
        );

        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            installed.revision(later + INSTALLED_BINARY_CHECK_INTERVAL * 3),
            None
        );
    }
}
