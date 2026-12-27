//! Tracked forks: a user-owned copy of a module that remembers its upstream,
//! so upstream updates can be reviewed and merged instead of overwritten.
//! See [02 §3](../../../../../../docs/spec/02-installation.md).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{ModuleManifestError, NodeSlotOverride, ShellProfile};

/// Directory inside a fork holding its record and the upstream snapshot it
/// was last synchronized with. Module discovery stops at the fork's own
/// `module.json`, so the snapshot is never loaded as a module.
pub const FORK_STATE_DIR: &str = ".mesh-fork";
const RECORD_FILE: &str = "fork.json";
const BASE_DIR: &str = "base";
/// A rebase in progress inside [`FORK_STATE_DIR`]: the staged snapshot, the
/// originals of every file it rewrites, and the journal that marks it
/// prepared. Its presence after a failure means the rebase must be undone.
const REBASE_DIR: &str = "rebase";
const REBASE_JOURNAL: &str = "journal.json";
const REBASE_BASE: &str = "base";
const REBASE_PREVIOUS_BASE: &str = "previous-base";
const REBASE_ORIGINALS: &str = "originals";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ForkRecord {
    pub upstream: String,
    /// Upstream version of the snapshot the fork last synchronized with.
    pub upstream_version: String,
}

fn io_error(path: &Path, source: std::io::Error) -> ModuleManifestError {
    ModuleManifestError::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn invalid(message: impl Into<String>) -> ModuleManifestError {
    ModuleManifestError::Validation(message.into())
}

/// The fork record of `fork_dir`, or `None` when it is not a tracked fork.
pub fn fork_record(fork_dir: &Path) -> Result<Option<ForkRecord>, ModuleManifestError> {
    let path = fork_dir.join(FORK_STATE_DIR).join(RECORD_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|source| ModuleManifestError::Json { path, source }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(&path, error)),
    }
}

impl super::InstalledModuleGraph {
    /// Check that a source may become editable local code. A disabled
    /// upstream can still be forked when its provenance is accepted.
    pub fn check_fork_source(&self, id: &str) -> Result<(), ModuleManifestError> {
        let module = self
            .module(id)
            .ok_or_else(|| invalid(format!("module {id} is not installed")))?;
        if !module.trust_allowed {
            return Err(invalid(format!(
                "cannot fork {id} because its provenance was rejected"
            )));
        }
        if self.runtime_hold(id).is_some() {
            return Err(invalid(format!(
                "update MESH before forking {id} from a newer runtime"
            )));
        }
        if !self.trust_policy().allows(super::TrustTier::Local) {
            return Err(invalid(format!(
                "a fork of {id} has local provenance, below the configured {:?} trust minimum",
                self.trust_policy().minimum
            )));
        }
        Ok(())
    }
}

/// Copy `upstream_dir` to `destination` as module `fork_id`, keeping a
/// snapshot of the upstream tree for later diffs and rebases. Callers must
/// check [`super::InstalledModuleGraph::check_fork_source`] before copying.
///
/// Interface modules are refused: a copy would declare a second contract
/// under the same interface name.
pub fn create_fork(
    upstream_dir: &Path,
    upstream_id: &str,
    upstream_version: &str,
    fork_id: &str,
    destination: &Path,
) -> Result<ForkRecord, ModuleManifestError> {
    if destination.exists() {
        return Err(invalid(format!("{} already exists", destination.display())));
    }
    let upstream_manifest = upstream_dir.join("module.json");
    let text = std::fs::read_to_string(&upstream_manifest)
        .map_err(|error| io_error(&upstream_manifest, error))?;
    let manifest: serde_json::Value =
        serde_json::from_str(&text).map_err(|source| ModuleManifestError::Json {
            path: upstream_manifest.clone(),
            source,
        })?;
    if manifest["mesh"]["kind"] == "interface" {
        return Err(invalid(format!(
            "{upstream_id} is an interface module and cannot be forked: the copy would \
             declare a second {} contract. Fork a provider or consumer instead, or \
             publish a new interface under its own name",
            manifest["mesh"]["interface"]["name"]
                .as_str()
                .unwrap_or("interface")
        )));
    }
    let renamed = rename_manifest(&text, upstream_id, fork_id).ok_or_else(|| {
        invalid(format!(
            "{} does not name {upstream_id}",
            upstream_manifest.display()
        ))
    })?;
    let record = ForkRecord {
        upstream: upstream_id.to_string(),
        upstream_version: upstream_version.to_string(),
    };
    // Build the whole fork beside its destination and publish it with one
    // rename, so a failure part way leaves nothing that blocks a retry.
    let staging = fork_staging_path(destination)?;
    let built = (|| {
        copy_tree(upstream_dir, &staging)?;
        copy_tree(upstream_dir, &staging.join(FORK_STATE_DIR).join(BASE_DIR))?;
        let manifest = staging.join("module.json");
        std::fs::write(&manifest, &renamed).map_err(|error| io_error(&manifest, error))?;
        write_record(&staging, &record)?;
        if destination.exists() {
            return Err(invalid(format!("{} already exists", destination.display())));
        }
        std::fs::rename(&staging, destination).map_err(|error| io_error(destination, error))
    })();
    if let Err(error) = built {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error);
    }
    Ok(record)
}

fn fork_staging_path(destination: &Path) -> Result<PathBuf, ModuleManifestError> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let parent = destination
        .parent()
        .ok_or_else(|| invalid(format!("{} has no parent directory", destination.display())))?;
    std::fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
    let name = destination
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(parent.join(format!(
        ".{name}.fork-staging-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )))
}

/// Replace the manifest's top-level `"name"` value in place, keeping the rest
/// of its text byte for byte. `None` when the top-level name is not `from`.
fn rename_manifest(text: &str, from: &str, to: &str) -> Option<String> {
    let span = top_level_string_value(text, "name")?;
    let current: String = serde_json::from_str(&text[span.clone()]).ok()?;
    if current != from {
        return None;
    }
    let mut renamed = String::with_capacity(text.len() + to.len());
    renamed.push_str(&text[..span.start]);
    renamed.push_str(&serde_json::to_string(to).ok()?);
    renamed.push_str(&text[span.end..]);
    Some(renamed)
}

/// Byte span, quotes included, of the string value of `key` in the top-level
/// object of a JSON document.
fn top_level_string_value(text: &str, key: &str) -> Option<std::ops::Range<usize>> {
    let bytes = text.as_bytes();
    let string_end = |start: usize| {
        let mut index = start + 1;
        while index < bytes.len() {
            match bytes[index] {
                b'\\' => index += 2,
                b'"' => return Some(index + 1),
                _ => index += 1,
            }
        }
        None
    };
    let skip_whitespace = |mut index: usize| {
        while bytes.get(index).is_some_and(u8::is_ascii_whitespace) {
            index += 1;
        }
        index
    };
    let mut depth = 0usize;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                let end = string_end(index)?;
                let after = skip_whitespace(end);
                if depth == 1
                    && bytes.get(after) == Some(&b':')
                    && serde_json::from_str::<String>(&text[index..end]).ok()? == key
                {
                    let value = skip_whitespace(after + 1);
                    return (bytes.get(value) == Some(&b'"'))
                        .then(|| string_end(value).map(|end| value..end))
                        .flatten();
                }
                index = end;
            }
            b'{' | b'[' => {
                depth += 1;
                index += 1;
            }
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

/// Replace the record through a rename, so it always names one complete
/// snapshot version.
fn write_record(fork_dir: &Path, record: &ForkRecord) -> Result<(), ModuleManifestError> {
    let path = fork_dir.join(FORK_STATE_DIR).join(RECORD_FILE);
    let mut text =
        serde_json::to_string_pretty(record).map_err(|source| ModuleManifestError::Json {
            path: path.clone(),
            source,
        })?;
    text.push('\n');
    let staged = path.with_extension("json.next");
    std::fs::write(&staged, text).map_err(|error| io_error(&staged, error))?;
    std::fs::rename(&staged, &path).map_err(|error| io_error(&path, error))
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), ModuleManifestError> {
    std::fs::create_dir_all(to).map_err(|error| io_error(to, error))?;
    for path in tree_files(from)? {
        let target = to.join(&path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
        }
        std::fs::copy(from.join(&path), &target).map_err(|error| io_error(&target, error))?;
        #[cfg(unix)]
        {
            // A package manager can publish every file as 0444. Only the
            // private copy needs to be writable by its new owner.
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = target
                .metadata()
                .map_err(|error| io_error(&target, error))?
                .permissions();
            let mode = (permissions.mode() & 0o755) | 0o600;
            if permissions.mode() & 0o7777 != mode {
                permissions.set_mode(mode);
                std::fs::set_permissions(&target, permissions)
                    .map_err(|error| io_error(&target, error))?;
            }
        }
    }
    Ok(())
}

/// Regular files relative to `root`. The top-level detached signature
/// attests to the upstream ID and must never be copied or merged into a fork.
fn tree_files(root: &Path) -> Result<BTreeSet<PathBuf>, ModuleManifestError> {
    let mut files = BTreeSet::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        let dir = root.join(&relative);
        for entry in std::fs::read_dir(&dir).map_err(|error| io_error(&dir, error))? {
            let entry = entry.map_err(|error| io_error(&dir, error))?;
            let name = entry.file_name();
            if relative.as_os_str().is_empty()
                && (name == FORK_STATE_DIR || name == super::MODULE_SIGNATURE_FILE)
            {
                continue;
            }
            let path = relative.join(&name);
            let kind = entry.file_type().map_err(|error| io_error(&dir, error))?;
            if kind.is_symlink() {
                return Err(invalid(format!(
                    "module tree contains unsupported symlink {}",
                    root.join(&path).display()
                )));
            }
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() {
                files.insert(path);
            }
        }
    }
    Ok(files)
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, ModuleManifestError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(path, error)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChange {
    Added,
    Removed,
    Modified,
}

/// One changed file with a unified diff when both sides are text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkFileDiff {
    pub path: PathBuf,
    pub change: FileChange,
    pub patch: Option<String>,
}

/// Changes since the fork last synchronized: upstream's (snapshot → current
/// upstream) and the fork's own (snapshot → fork).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkDiff {
    pub upstream: Vec<ForkFileDiff>,
    pub local: Vec<ForkFileDiff>,
}

pub fn diff_fork(fork_dir: &Path, upstream_dir: &Path) -> Result<ForkDiff, ModuleManifestError> {
    recover_fork(fork_dir)?;
    let base = fork_dir.join(FORK_STATE_DIR).join(BASE_DIR);
    Ok(ForkDiff {
        upstream: diff_trees(&base, upstream_dir)?,
        local: diff_trees(&base, fork_dir)?,
    })
}

fn diff_trees(from: &Path, to: &Path) -> Result<Vec<ForkFileDiff>, ModuleManifestError> {
    let paths = tree_files(from)?
        .into_iter()
        .chain(tree_files(to)?)
        .collect::<BTreeSet<_>>();
    let mut changes = Vec::new();
    for path in paths {
        let (old, new) = (
            read_optional(&from.join(&path))?,
            read_optional(&to.join(&path))?,
        );
        let change = match (&old, &new) {
            (None, Some(_)) => FileChange::Added,
            (Some(_), None) => FileChange::Removed,
            (Some(old), Some(new)) if old != new => FileChange::Modified,
            _ => continue,
        };
        let text = |bytes: &Option<Vec<u8>>| match bytes {
            Some(bytes) => std::str::from_utf8(bytes).ok().map(str::to_string),
            None => Some(String::new()),
        };
        let patch = match (text(&old), text(&new)) {
            (Some(old), Some(new)) => Some(
                similar::TextDiff::from_lines(&old, &new)
                    .unified_diff()
                    .header(
                        &format!("a/{}", path.display()),
                        &format!("b/{}", path.display()),
                    )
                    .to_string(),
            ),
            _ => None,
        };
        changes.push(ForkFileDiff {
            path,
            change,
            patch,
        });
    }
    Ok(changes)
}

/// What a rebase did to each file that changed upstream.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RebaseOutcome {
    /// Upstream changes taken where the fork had not edited the file.
    pub updated: Vec<PathBuf>,
    /// Files both sides changed whose edits merged cleanly.
    pub merged: Vec<PathBuf>,
    /// Files left with conflict markers (or, for binary files, the fork's
    /// version beside `<file>.upstream`).
    pub conflicts: Vec<PathBuf>,
}

/// Merge upstream changes since the snapshot into the fork, then make the
/// current upstream the new snapshot. Conflicts are written in place with
/// markers; the fork's record advances to `upstream_version`.
///
/// The rebase is a transaction over the fork's files, its snapshot and its
/// record. Every result is computed and the new snapshot and the originals
/// are staged before the first file is rewritten. A failure afterwards
/// restores the fork; an interrupted rebase is undone by the next
/// [`recover_fork`], which this and [`diff_fork`] run first.
pub fn rebase_fork(
    fork_dir: &Path,
    upstream_dir: &Path,
    upstream_version: &str,
) -> Result<RebaseOutcome, ModuleManifestError> {
    recover_fork(fork_dir)?;
    let record = fork_record(fork_dir)?
        .ok_or_else(|| invalid(format!("{} is not a tracked fork", fork_dir.display())))?;
    let (writes, outcome) = plan_rebase(fork_dir, upstream_dir)?;
    let journal = RebaseJournal {
        previous_version: record.upstream_version.clone(),
        next_version: upstream_version.to_string(),
        touched: writes
            .iter()
            .map(|(path, _)| TouchedFile {
                path: path.clone(),
                existed: std::fs::symlink_metadata(fork_dir.join(path)).is_ok(),
            })
            .collect(),
    };
    let rebase_dir = fork_dir.join(FORK_STATE_DIR).join(REBASE_DIR);
    if let Err(error) = stage_rebase(fork_dir, upstream_dir, &journal) {
        let _ = std::fs::remove_dir_all(&rebase_dir);
        return Err(error);
    }
    let next = ForkRecord {
        upstream_version: upstream_version.to_string(),
        ..record
    };
    if let Err(error) = commit_rebase(fork_dir, &writes, &next) {
        if !fail_point::crashed() {
            roll_back_rebase(fork_dir, &journal)?;
        }
        return Err(error);
    }
    std::fs::remove_dir_all(&rebase_dir).map_err(|error| io_error(&rebase_dir, error))?;
    Ok(outcome)
}

/// Finish what an interrupted [`rebase_fork`] left behind: a rebase whose
/// record already advanced is complete and only its staging is removed; any
/// other is rolled back to the fork's state before it started.
pub fn recover_fork(fork_dir: &Path) -> Result<(), ModuleManifestError> {
    let rebase_dir = fork_dir.join(FORK_STATE_DIR).join(REBASE_DIR);
    if !rebase_dir.exists() {
        return Ok(());
    }
    let journal_path = rebase_dir.join(REBASE_JOURNAL);
    let journal = match std::fs::read_to_string(&journal_path) {
        Ok(text) => serde_json::from_str::<RebaseJournal>(&text).map_err(|source| {
            ModuleManifestError::Json {
                path: journal_path.clone(),
                source,
            }
        })?,
        // No journal: the rebase stopped while staging, before any fork file
        // was touched.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return std::fs::remove_dir_all(&rebase_dir)
                .map_err(|error| io_error(&rebase_dir, error));
        }
        Err(error) => return Err(io_error(&journal_path, error)),
    };
    // The staged snapshot is published only after every file write, and the
    // record only after that, so both together mean the rebase completed.
    let committed = fork_record(fork_dir)?
        .is_some_and(|record| record.upstream_version == journal.next_version)
        && !rebase_dir.join(REBASE_BASE).exists();
    if !committed {
        roll_back_rebase(fork_dir, &journal)?;
        return Ok(());
    }
    std::fs::remove_dir_all(&rebase_dir).map_err(|error| io_error(&rebase_dir, error))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RebaseJournal {
    previous_version: String,
    next_version: String,
    touched: Vec<TouchedFile>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TouchedFile {
    path: PathBuf,
    existed: bool,
}

type PlannedWrite = (PathBuf, Option<Vec<u8>>);

/// Every file write the rebase makes, without touching the fork.
fn plan_rebase(
    fork_dir: &Path,
    upstream_dir: &Path,
) -> Result<(Vec<PlannedWrite>, RebaseOutcome), ModuleManifestError> {
    let base_dir = fork_dir.join(FORK_STATE_DIR).join(BASE_DIR);
    let paths = tree_files(&base_dir)?
        .into_iter()
        .chain(tree_files(upstream_dir)?)
        .collect::<BTreeSet<_>>();
    let mut writes = Vec::new();
    let mut outcome = RebaseOutcome::default();
    for path in paths {
        let base = read_optional(&base_dir.join(&path))?;
        let upstream = read_optional(&upstream_dir.join(&path))?;
        if upstream == base {
            continue;
        }
        let fork = read_optional(&fork_dir.join(&path))?;
        if fork == upstream {
            continue;
        }
        if fork == base {
            writes.push((path.clone(), upstream));
            outcome.updated.push(path);
            continue;
        }
        let texts = [&base, &fork, &upstream].map(|bytes| {
            bytes
                .as_deref()
                .map(|bytes| std::str::from_utf8(bytes).ok())
                .unwrap_or(Some(""))
        });
        match texts {
            [Some(base), Some(fork), Some(upstream)]
                if fork_exists_or_upstream(&fork, &upstream) =>
            {
                let (merged, clean) = merge3(base, fork, upstream);
                writes.push((path.clone(), Some(merged.into_bytes())));
                if clean {
                    outcome.merged.push(path);
                } else {
                    outcome.conflicts.push(path);
                }
            }
            _ => {
                let mut side = path.clone().into_os_string();
                side.push(".upstream");
                writes.push((PathBuf::from(side), upstream));
                outcome.conflicts.push(path);
            }
        }
    }
    Ok((writes, outcome))
}

/// Stage the new snapshot and the originals of every touched file, then
/// publish the journal that marks the rebase prepared.
fn stage_rebase(
    fork_dir: &Path,
    upstream_dir: &Path,
    journal: &RebaseJournal,
) -> Result<(), ModuleManifestError> {
    let rebase_dir = fork_dir.join(FORK_STATE_DIR).join(REBASE_DIR);
    std::fs::create_dir_all(&rebase_dir).map_err(|error| io_error(&rebase_dir, error))?;
    copy_tree(upstream_dir, &rebase_dir.join(REBASE_BASE))?;
    let originals = rebase_dir.join(REBASE_ORIGINALS);
    for touched in journal.touched.iter().filter(|touched| touched.existed) {
        let target = originals.join(&touched.path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
        }
        std::fs::copy(fork_dir.join(&touched.path), &target)
            .map_err(|error| io_error(&target, error))?;
    }
    let journal_path = rebase_dir.join(REBASE_JOURNAL);
    let staged = rebase_dir.join("journal.json.next");
    let text = serde_json::to_vec_pretty(journal).map_err(|source| ModuleManifestError::Json {
        path: journal_path.clone(),
        source,
    })?;
    std::fs::write(&staged, text).map_err(|error| io_error(&staged, error))?;
    std::fs::rename(&staged, &journal_path).map_err(|error| io_error(&journal_path, error))
}

/// Rewrite the fork's files, swap in the staged snapshot, then advance the
/// record. The record write is the commit point.
fn commit_rebase(
    fork_dir: &Path,
    writes: &[PlannedWrite],
    next: &ForkRecord,
) -> Result<(), ModuleManifestError> {
    let state = fork_dir.join(FORK_STATE_DIR);
    let rebase_dir = state.join(REBASE_DIR);
    for (index, (path, bytes)) in writes.iter().enumerate() {
        fail_point::check(fail_point::Step::Write(index))?;
        write_optional(&fork_dir.join(path), bytes.as_deref())?;
    }
    fail_point::check(fail_point::Step::RetireBase)?;
    let base = state.join(BASE_DIR);
    let previous = rebase_dir.join(REBASE_PREVIOUS_BASE);
    std::fs::rename(&base, &previous).map_err(|error| io_error(&base, error))?;
    fail_point::check(fail_point::Step::PublishBase)?;
    let staged = rebase_dir.join(REBASE_BASE);
    std::fs::rename(&staged, &base).map_err(|error| io_error(&base, error))?;
    fail_point::check(fail_point::Step::Record)?;
    write_record(fork_dir, next)
}

/// Put back every touched file, the previous snapshot and the previous
/// record, then drop the staging.
fn roll_back_rebase(fork_dir: &Path, journal: &RebaseJournal) -> Result<(), ModuleManifestError> {
    let state = fork_dir.join(FORK_STATE_DIR);
    let rebase_dir = state.join(REBASE_DIR);
    let originals = rebase_dir.join(REBASE_ORIGINALS);
    for touched in &journal.touched {
        let target = fork_dir.join(&touched.path);
        if touched.existed {
            let original = std::fs::read(originals.join(&touched.path))
                .map_err(|error| io_error(&originals.join(&touched.path), error))?;
            write_optional(&target, Some(&original))?;
        } else {
            write_optional(&target, None)?;
        }
    }
    let previous = rebase_dir.join(REBASE_PREVIOUS_BASE);
    if previous.exists() {
        let base = state.join(BASE_DIR);
        if base.exists() {
            std::fs::remove_dir_all(&base).map_err(|error| io_error(&base, error))?;
        }
        std::fs::rename(&previous, &base).map_err(|error| io_error(&base, error))?;
    }
    if let Some(record) = fork_record(fork_dir)?
        && record.upstream_version != journal.previous_version
    {
        write_record(
            fork_dir,
            &ForkRecord {
                upstream_version: journal.previous_version.clone(),
                ..record
            },
        )?;
    }
    std::fs::remove_dir_all(&rebase_dir).map_err(|error| io_error(&rebase_dir, error))
}

/// Injected rebase failures for tests. A crash leaves the fork exactly as the
/// failed step found it, without the in-process rollback.
mod fail_point {
    use super::ModuleManifestError;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Step {
        Write(usize),
        RetireBase,
        PublishBase,
        Record,
    }

    #[cfg(test)]
    thread_local! {
        pub(super) static FAIL: std::cell::Cell<Option<(Step, bool)>> =
            const { std::cell::Cell::new(None) };
        static CRASHED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[cfg(test)]
    pub(super) fn check(step: Step) -> Result<(), ModuleManifestError> {
        match FAIL.with(std::cell::Cell::get) {
            Some((failing, crash)) if failing == step => {
                CRASHED.with(|crashed| crashed.set(crash));
                Err(ModuleManifestError::Validation(format!(
                    "injected failure at {step:?}"
                )))
            }
            _ => Ok(()),
        }
    }

    #[cfg(test)]
    pub(super) fn crashed() -> bool {
        CRASHED.with(|crashed| crashed.replace(false))
    }

    #[cfg(not(test))]
    pub(super) fn check(_step: Step) -> Result<(), ModuleManifestError> {
        Ok(())
    }

    #[cfg(not(test))]
    pub(super) fn crashed() -> bool {
        false
    }
}

/// A deletion on one side against an edit on the other is a conflict that
/// the text merge cannot express.
fn fork_exists_or_upstream(fork: &&str, upstream: &&str) -> bool {
    !fork.is_empty() || !upstream.is_empty()
}

fn write_optional(path: &Path, bytes: Option<&[u8]>) -> Result<(), ModuleManifestError> {
    match bytes {
        Some(bytes) => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
            }
            std::fs::write(path, bytes).map_err(|error| io_error(path, error))
        }
        None => match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(io_error(path, error))
            }
            _ => Ok(()),
        },
    }
}

/// One side's replacement of base lines `start..end`.
struct Edit<'a> {
    start: usize,
    end: usize,
    lines: Vec<&'a str>,
    fork: bool,
}

fn edits<'a>(base: &[&'a str], side: &'a str, fork: bool) -> Vec<Edit<'a>> {
    let side_lines = split_lines(side);
    let diff = similar::TextDiff::configure().diff_slices(base, &side_lines);
    diff.ops()
        .iter()
        .filter(|op| op.tag() != similar::DiffTag::Equal)
        .map(|op| {
            let (old, new) = (op.old_range(), op.new_range());
            Edit {
                start: old.start,
                end: old.end,
                lines: side_lines[new].to_vec(),
                fork,
            }
        })
        .collect()
}

fn split_lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// Line-based three-way merge. Returns the merged text and whether it merged
/// without conflicts; conflicting regions carry git-style markers.
pub fn merge3(base: &str, fork: &str, upstream: &str) -> (String, bool) {
    let base_lines = split_lines(base);
    let mut all = edits(&base_lines, fork, true);
    all.extend(edits(&base_lines, upstream, false));
    all.sort_by_key(|edit| (edit.start, edit.end));

    let mut output = String::new();
    let mut clean = true;
    let mut position = 0;
    let mut index = 0;
    while index < all.len() {
        let (start, mut end) = (all[index].start, all[index].end);
        let mut cluster = vec![&all[index]];
        index += 1;
        // Edits overlap when they share base lines, or when both sides insert
        // at the same point; merely adjacent edits apply in order.
        while index < all.len()
            && (all[index].start < end
                || (all[index].start == all[index].end
                    && all[index].start == end
                    && cluster.iter().any(|edit| {
                        edit.fork != all[index].fork && edit.start == edit.end && edit.end == end
                    })))
        {
            end = end.max(all[index].end);
            cluster.push(&all[index]);
            index += 1;
        }
        output.extend(base_lines[position..start].iter().copied());
        let side = |fork: bool| {
            let mut text = String::new();
            let mut cursor = start;
            for edit in cluster.iter().filter(|edit| edit.fork == fork) {
                text.extend(base_lines[cursor..edit.start].iter().copied());
                text.extend(edit.lines.iter().copied());
                cursor = edit.end;
            }
            text.extend(base_lines[cursor..end].iter().copied());
            text
        };
        let touched = |fork: bool| cluster.iter().any(|edit| edit.fork == fork);
        let (ours, theirs) = (side(true), side(false));
        if !touched(false) || ours == theirs {
            output.push_str(&ours);
        } else if !touched(true) {
            output.push_str(&theirs);
        } else {
            clean = false;
            let terminated = |text: &str| {
                if text.is_empty() || text.ends_with('\n') {
                    text.to_string()
                } else {
                    format!("{text}\n")
                }
            };
            output.push_str("<<<<<<< fork\n");
            output.push_str(&terminated(&ours));
            output.push_str("=======\n");
            output.push_str(&terminated(&theirs));
            output.push_str(">>>>>>> upstream\n");
        }
        position = end;
    }
    output.extend(base_lines[position..].iter().copied());
    (output, clean)
}

/// The active profile's sparse delta after replacing every use of `upstream`
/// with `fork`: roots, providers, and placements in customizable slots
/// (including host defaults the profile did not override). `effective` is
/// the composition-resolved profile, `inherited` the roots its composition
/// supplies (see [`super::inherited_roots`]), and `slot_defaults` each active
/// root's `(instance, slot, default references)`.
///
/// An instance id begins with its module id, so an active root of `upstream`
/// moves to `<fork>#<suffix>` as a complete root of the profile, taking its
/// settings and node slots along. The old key is deleted when the profile owned
/// it and deactivated when the composition supplies it.
pub fn rewire_profile(
    profile: &ShellProfile,
    effective: &ShellProfile,
    inherited: &std::collections::BTreeMap<String, super::ProfileRootInstance>,
    slot_defaults: &[(String, String, Vec<String>)],
    upstream: &str,
    fork: &str,
) -> (ShellProfile, bool) {
    let mut next = profile.clone();
    let mut changed = next.dependency_forks.get(upstream).map(String::as_str) != Some(fork);
    next.dependency_forks
        .insert(upstream.to_string(), fork.to_string());
    let mut renamed = std::collections::BTreeMap::new();
    for (instance, root) in &effective.roots {
        if root.module != upstream || !root.is_active() {
            continue;
        }
        let Some(suffix) = instance.strip_prefix(&format!("{upstream}#")) else {
            continue;
        };
        let moved = format!("{fork}#{suffix}");
        next.roots.remove(instance);
        if let Some(base) = inherited.get(instance) {
            next.roots.insert(
                instance.clone(),
                super::ProfileRootInstance {
                    module: base.module.clone(),
                    entrypoint: base.entrypoint.clone(),
                    active: Some(false),
                    surface: None,
                    role: None,
                },
            );
        }
        next.roots.insert(
            moved.clone(),
            super::ProfileRootInstance {
                module: fork.to_string(),
                entrypoint: root.entrypoint.clone(),
                active: Some(true),
                surface: root.surface.clone(),
                role: root.role,
            },
        );
        if let Some(settings) = next
            .settings
            .remove(instance)
            .or_else(|| effective.settings.get(instance).cloned())
        {
            next.settings.insert(moved.clone(), settings);
        }
        next.node_slots.remove(instance);
        renamed.insert(instance.clone(), moved);
        changed = true;
    }
    for (interface, provider) in &effective.providers {
        if provider == upstream {
            next.providers.insert(interface.clone(), fork.to_string());
            changed = true;
        }
    }
    if effective.background_services.contains(upstream) {
        next.background_services.remove(upstream);
        next.remove_background_services.insert(upstream.to_string());
        next.remove_background_services.remove(fork);
        next.background_services.insert(fork.to_string());
        changed = true;
    }
    let prefix = format!("{upstream}:");
    let rewrite = |reference: &str| {
        reference
            .strip_prefix(&prefix)
            .map(|contribution| format!("{fork}:{contribution}"))
    };
    let mut slots = effective
        .node_slots
        .iter()
        .flat_map(|(instance, slots)| {
            slots
                .iter()
                .map(move |(slot, over)| (instance.clone(), slot.clone(), over.nodes.clone()))
        })
        .collect::<Vec<_>>();
    for (instance, slot, defaults) in slot_defaults {
        let overridden = effective
            .node_slots
            .get(instance)
            .is_some_and(|slots| slots.contains_key(slot));
        if !overridden {
            slots.push((
                instance.clone(),
                slot.clone(),
                defaults
                    .iter()
                    .enumerate()
                    .map(|(index, reference)| super::ComponentPlacement {
                        id: format!("default-{index}"),
                        contribution: reference.clone(),
                        props: Default::default(),
                    })
                    .collect(),
            ));
        }
    }
    for (instance, slot, mut nodes) in slots {
        let mut touched = false;
        for node in &mut nodes {
            if let Some(reference) = rewrite(&node.contribution) {
                node.contribution = reference;
                touched = true;
            }
        }
        let moved = renamed.get(&instance);
        // A moved root takes every slot with it: nothing is inherited under
        // its new key.
        if touched || moved.is_some() {
            next.node_slots
                .entry(moved.cloned().unwrap_or(instance))
                .or_default()
                .insert(slot, NodeSlotOverride { nodes });
            changed = true;
        }
    }
    (next, changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mesh-fork-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn three_way_merge_keeps_both_sides_and_marks_overlaps() {
        let base = "a\nb\nc\nd\ne\n";
        let (merged, clean) = merge3(base, "a\nB\nc\nd\ne\n", "a\nb\nc\nD\ne\n");
        assert!(clean);
        assert_eq!(merged, "a\nB\nc\nD\ne\n");
        let (merged, clean) = merge3(base, "a\nfork\nc\nd\ne\n", "a\nupstream\nc\nd\ne\n");
        assert!(!clean);
        assert_eq!(
            merged,
            "a\n<<<<<<< fork\nfork\n=======\nupstream\n>>>>>>> upstream\nc\nd\ne\n"
        );
        let (merged, clean) = merge3(base, "A\nb\nc\nd\ne\n", "a\nB\nc\nd\ne\n");
        assert!(clean, "adjacent edits merge");
        assert_eq!(merged, "A\nB\nc\nd\ne\n");
        let (merged, clean) = merge3(base, "a\nb\nfork\nc\nd\ne\n", "a\nb\nupstream\nc\nd\ne\n");
        assert!(!clean, "insertions at one point conflict");
        assert!(merged.contains("<<<<<<< fork\nfork\n=======\nupstream\n"));
        let (merged, clean) = merge3(base, "a\nsame\nc\nd\ne\n", "a\nsame\nc\nd\ne\n");
        assert!(clean);
        assert_eq!(merged, "a\nsame\nc\nd\ne\n");
        let (merged, clean) = merge3(
            base,
            "a\nb\nc\nd\ne\nfork tail\n",
            "upstream head\na\nb\nc\nd\ne\n",
        );
        assert!(clean);
        assert_eq!(merged, "upstream head\na\nb\nc\nd\ne\nfork tail\n");
    }

    #[test]
    fn interface_modules_are_not_forked() {
        let root = temp_dir("interface");
        let upstream = root.join("upstream");
        std::fs::create_dir_all(&upstream).unwrap();
        std::fs::write(
            upstream.join("module.json"),
            r#"{"name": "@mesh/wm-interface", "version": "1.1.0",
                "mesh": {"kind": "interface", "interface": {"name": "mesh.wm"}}}"#,
        )
        .unwrap();
        let fork = root.join("fork");

        let error = create_fork(&upstream, "@mesh/wm-interface", "1.1.0", "@me/wm", &fork)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("interface module") && error.contains("mesh.wm"),
            "{error}"
        );
        assert!(!fork.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn profile_graph_checks_fork_provenance_and_isolates_profiles() {
        let root = temp_dir("profile-graph");
        let modules = root.join("modules");
        let upstream = modules.join("mesh/component");
        let frontend = modules.join("mesh/panel");
        std::fs::create_dir_all(&upstream).unwrap();
        std::fs::create_dir_all(&frontend).unwrap();
        std::fs::write(
            root.join("module.json"),
            r#"{"mesh":{"schemaVersion":1,"modulesDir":"modules"}}"#,
        )
        .unwrap();
        std::fs::write(upstream.join("module.json"), r##"{"name": "@mesh/component", "version": "1.0.0", "mesh": {"apiVersion":"0.1","kind":"ui","entry":"main.mesh","theme":{"tokens":{"panel.color":"#112233"}}}}"##).unwrap();
        std::fs::write(frontend.join("module.json"), r#"{"name":"@mesh/panel","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh","surface":{"anchor":"top","layer":"top"},"uses":{"modules":{"@mesh/component":"^1"}}}}"#).unwrap();
        let fork = modules.join("local/component");
        create_fork(
            &upstream,
            "@mesh/component",
            "1.0.0",
            "@local/component",
            &fork,
        )
        .unwrap();
        let mut profile = ShellProfile::new();
        profile.roots.insert(
            "@mesh/panel#default".into(),
            super::super::ProfileRootInstance {
                module: "@mesh/panel".into(),
                entrypoint: "main".into(),
                active: Some(true),
                surface: None,
                role: None,
            },
        );
        let original = super::super::load_installed_module_graph_for_profile(
            &root.join("module.json"),
            &profile,
        )
        .unwrap();
        profile
            .dependency_forks
            .insert("@mesh/component".into(), "@local/component".into());
        let mapped = super::super::load_installed_module_graph_for_profile(
            &root.join("module.json"),
            &profile,
        )
        .unwrap();
        assert!(original.module("@mesh/component").unwrap().enabled);
        assert!(mapped.module("@local/component").unwrap().enabled);
        assert!(!mapped.module("@mesh/component").unwrap().enabled);
        assert_eq!(
            mapped.theme_token_families("@mesh/panel"),
            ["@local/component"]
        );
        assert_ne!(original.revision(), mapped.revision());
        std::fs::remove_file(fork.join(FORK_STATE_DIR).join(RECORD_FILE)).unwrap();
        assert!(
            super::super::load_installed_module_graph_for_profile(
                &root.join("module.json"),
                &profile
            )
            .is_err()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn manifest_renaming_is_independent_of_formatting() {
        let minified = r#"{"mesh":{"name":"@mesh/clock"},"name":"@mesh/clock","version":"1"}"#;
        assert_eq!(
            rename_manifest(minified, "@mesh/clock", "@me/clock").as_deref(),
            Some(r#"{"mesh":{"name":"@mesh/clock"},"name":"@me/clock","version":"1"}"#)
        );
        let spaced = "{\n\t\"version\" : \"1\",\n\t\"name\"\n  :  \"@mesh/clock\"\n}\n";
        assert_eq!(
            rename_manifest(spaced, "@mesh/clock", "@me/clock").as_deref(),
            Some("{\n\t\"version\" : \"1\",\n\t\"name\"\n  :  \"@me/clock\"\n}\n")
        );
        let escaped = r#"{"description":"say \"name\": \"@mesh/clock\"","name":"@mesh\/clock"}"#;
        assert_eq!(
            rename_manifest(escaped, "@mesh/clock", "@me/clock").as_deref(),
            Some(r#"{"description":"say \"name\": \"@mesh/clock\"","name":"@me/clock"}"#)
        );
        assert!(rename_manifest(minified, "@mesh/other", "@me/clock").is_none());
        assert!(
            rename_manifest(r#"{"mesh":{"name":"@mesh/clock"}}"#, "@mesh/clock", "@me/x").is_none()
        );
    }

    #[test]
    fn a_failed_fork_leaves_no_destination_or_staging() {
        let root = temp_dir("fork-failure");
        let upstream = root.join("upstream");
        std::fs::create_dir_all(&upstream).unwrap();
        std::fs::write(
            upstream.join("module.json"),
            r#"{"name":"@mesh/clock","version":"1"}"#,
        )
        .unwrap();
        std::os::unix::fs::symlink(upstream.join("module.json"), upstream.join("link.json"))
            .unwrap();
        let modules = root.join("modules");
        let fork = modules.join("@me").join("clock");

        assert!(create_fork(&upstream, "@mesh/clock", "1", "@me/clock", &fork).is_err());
        assert!(!fork.exists());
        assert_eq!(std::fs::read_dir(modules.join("@me")).unwrap().count(), 0);

        std::fs::remove_file(upstream.join("link.json")).unwrap();
        create_fork(&upstream, "@mesh/clock", "1", "@me/clock", &fork).unwrap();
        assert!(
            std::fs::read_to_string(fork.join("module.json"))
                .unwrap()
                .contains(r#""name":"@me/clock""#)
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn forks_record_upstream_and_rebase_upstream_changes() {
        let root = temp_dir("rebase");
        let upstream = root.join("upstream");
        std::fs::create_dir_all(upstream.join("src")).unwrap();
        std::fs::write(
            upstream.join("module.json"),
            "{\n  \"name\": \"@mesh/clock\",\n  \"version\": \"0.1.0\"\n}\n",
        )
        .unwrap();
        std::fs::write(upstream.join("src/main.mesh"), "one\ntwo\nthree\nfour\n").unwrap();
        std::fs::write(upstream.join("src/style.css"), "a {}\n").unwrap();
        let fork = root.join("fork");

        let record = create_fork(&upstream, "@mesh/clock", "0.1.0", "@me/clock", &fork).unwrap();
        assert_eq!(fork_record(&fork).unwrap(), Some(record));
        assert!(
            std::fs::read_to_string(fork.join("module.json"))
                .unwrap()
                .contains("\"@me/clock\"")
        );
        assert!(
            tree_files(&fork)
                .unwrap()
                .iter()
                .all(|path| !path.starts_with(FORK_STATE_DIR))
        );

        std::fs::write(fork.join("src/main.mesh"), "ONE\ntwo\nthree\nfour\n").unwrap();
        std::fs::write(upstream.join("src/main.mesh"), "one\ntwo\nthree\nFOUR\n").unwrap();
        std::fs::write(upstream.join("src/style.css"), "a { color: red }\n").unwrap();
        std::fs::write(upstream.join("src/new.mesh"), "new\n").unwrap();
        std::fs::write(
            upstream.join("module.json"),
            "{\n  \"name\": \"@mesh/clock\",\n  \"version\": \"0.2.0\"\n}\n",
        )
        .unwrap();

        let diff = diff_fork(&fork, &upstream).unwrap();
        assert_eq!(diff.upstream.len(), 4);
        assert!(
            diff.local
                .iter()
                .any(|change| change.path == Path::new("src/main.mesh"))
        );

        let outcome = rebase_fork(&fork, &upstream, "0.2.0").unwrap();
        assert!(outcome.conflicts.is_empty(), "{outcome:?}");
        assert_eq!(
            std::fs::read_to_string(fork.join("src/main.mesh")).unwrap(),
            "ONE\ntwo\nthree\nFOUR\n"
        );
        assert_eq!(
            std::fs::read_to_string(fork.join("src/new.mesh")).unwrap(),
            "new\n"
        );
        let manifest = std::fs::read_to_string(fork.join("module.json")).unwrap();
        assert!(
            manifest.contains("\"@me/clock\"") && manifest.contains("0.2.0"),
            "{manifest}"
        );
        assert_eq!(
            fork_record(&fork).unwrap().unwrap().upstream_version,
            "0.2.0"
        );
        assert!(diff_fork(&fork, &upstream).unwrap().upstream.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    fn every_file(root: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
        let mut files = std::collections::BTreeMap::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    let bytes = std::fs::read(&path).unwrap();
                    files.insert(path.strip_prefix(root).unwrap().to_path_buf(), bytes);
                }
            }
        }
        files
    }

    /// A fork with a local edit, and an upstream that changed, added and
    /// removed files since the fork's snapshot.
    fn diverged_fork(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = temp_dir(name);
        let upstream = root.join("upstream");
        std::fs::create_dir_all(upstream.join("src")).unwrap();
        std::fs::write(
            upstream.join("module.json"),
            "{\n  \"name\": \"@mesh/clock\",\n  \"version\": \"0.1.0\"\n}\n",
        )
        .unwrap();
        std::fs::write(upstream.join("src/main.mesh"), "one\ntwo\nthree\nfour\n").unwrap();
        std::fs::write(upstream.join("src/old.mesh"), "old\n").unwrap();
        let fork = root.join("fork");
        create_fork(&upstream, "@mesh/clock", "0.1.0", "@me/clock", &fork).unwrap();
        std::fs::write(fork.join("src/main.mesh"), "ONE\ntwo\nthree\nfour\n").unwrap();
        std::fs::write(upstream.join("src/main.mesh"), "one\ntwo\nthree\nFOUR\n").unwrap();
        std::fs::write(upstream.join("src/new.mesh"), "new\n").unwrap();
        std::fs::remove_file(upstream.join("src/old.mesh")).unwrap();
        (root, upstream, fork)
    }

    #[test]
    fn a_failed_rebase_restores_files_snapshot_and_record() {
        let steps = [
            fail_point::Step::Write(0),
            fail_point::Step::Write(2),
            fail_point::Step::RetireBase,
            fail_point::Step::PublishBase,
            fail_point::Step::Record,
        ];
        for (index, step) in steps.into_iter().enumerate() {
            for crash in [false, true] {
                let (root, upstream, fork) =
                    diverged_fork(&format!("rebase-failure-{index}-{crash}"));
                let before = every_file(&fork);

                fail_point::FAIL.with(|fail| fail.set(Some((step, crash))));
                let result = rebase_fork(&fork, &upstream, "0.2.0");
                fail_point::FAIL.with(|fail| fail.set(None));
                assert!(result.is_err(), "{step:?} must fail");

                if crash {
                    assert!(fork.join(FORK_STATE_DIR).join(REBASE_DIR).exists());
                    recover_fork(&fork).unwrap();
                }
                assert_eq!(every_file(&fork), before, "{step:?} crash={crash}");

                let outcome = rebase_fork(&fork, &upstream, "0.2.0").unwrap();
                assert!(outcome.conflicts.is_empty(), "{outcome:?}");
                assert_eq!(
                    std::fs::read_to_string(fork.join("src/main.mesh")).unwrap(),
                    "ONE\ntwo\nthree\nFOUR\n"
                );
                assert!(!fork.join("src/old.mesh").exists());
                assert_eq!(
                    fork_record(&fork).unwrap().unwrap().upstream_version,
                    "0.2.0"
                );
                assert!(!fork.join(FORK_STATE_DIR).join(REBASE_DIR).exists());
                std::fs::remove_dir_all(root).unwrap();
            }
        }
    }

    #[test]
    fn recovery_keeps_a_rebase_that_reached_its_record() {
        let (root, upstream, fork) = diverged_fork("rebase-committed");
        rebase_fork(&fork, &upstream, "0.2.0").unwrap();
        let after = every_file(&fork);
        let rebase_dir = fork.join(FORK_STATE_DIR).join(REBASE_DIR);
        std::fs::create_dir_all(rebase_dir.join(REBASE_PREVIOUS_BASE)).unwrap();
        std::fs::write(
            rebase_dir.join(REBASE_JOURNAL),
            serde_json::to_vec(&RebaseJournal {
                previous_version: "0.1.0".into(),
                next_version: "0.2.0".into(),
                touched: vec![TouchedFile {
                    path: "src/main.mesh".into(),
                    existed: true,
                }],
            })
            .unwrap(),
        )
        .unwrap();

        recover_fork(&fork).unwrap();
        assert_eq!(every_file(&fork), after);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rewiring_replaces_roots_providers_and_slot_references() {
        let profile: ShellProfile =
            serde_json::from_value(serde_json::json!({ "schemaVersion": 3 })).unwrap();
        let effective: ShellProfile = serde_json::from_value(serde_json::json!({
            "schemaVersion": 3,
            "roots": { "@mesh/bar#default": { "module": "@mesh/bar" } },
            "providers": { "mesh.clock": "@mesh/clock-backend" },
            "nodeSlots": { "@mesh/bar#default": { "start": { "nodes": [
                { "id": "a", "use": "@mesh/clock:clock" },
                { "id": "b", "use": "@mesh/other:item" }
            ] } } }
        }))
        .unwrap();
        let defaults = vec![(
            "@mesh/bar#default".to_string(),
            "end".to_string(),
            vec!["@mesh/clock:clock".to_string()],
        )];
        let none = std::collections::BTreeMap::new();
        let (next, changed) = rewire_profile(
            &profile,
            &effective,
            &none,
            &defaults,
            "@mesh/clock",
            "@me/clock",
        );
        assert!(changed);
        let start = &next.node_slots["@mesh/bar#default"]["start"].nodes;
        assert_eq!(start[0].contribution, "@me/clock:clock");
        assert_eq!(start[1].contribution, "@mesh/other:item");
        assert_eq!(
            next.node_slots["@mesh/bar#default"]["end"].nodes[0].contribution,
            "@me/clock:clock"
        );
        assert!(next.roots.is_empty());

        let (next, _) = rewire_profile(&profile, &effective, &none, &[], "@mesh/bar", "@me/bar");
        assert!(!next.roots.contains_key("@mesh/bar#default"));
        assert_eq!(next.roots["@me/bar#default"].module, "@me/bar");
        assert_eq!(
            next.node_slots["@me/bar#default"]["start"].nodes[0].contribution,
            "@mesh/clock:clock"
        );
        next.validate().unwrap();
        let (next, _) = rewire_profile(
            &profile,
            &effective,
            &none,
            &[],
            "@mesh/clock-backend",
            "@me/clock-backend",
        );
        assert_eq!(next.providers["mesh.clock"], "@me/clock-backend");
    }

    #[test]
    fn rewiring_replaces_inherited_background_service() {
        let profile = ShellProfile::new();
        let mut effective = ShellProfile::new();
        effective.background_services.insert("@mesh/service".into());
        let (next, changed) = rewire_profile(
            &profile,
            &effective,
            &Default::default(),
            &[],
            "@mesh/service",
            "@local/service",
        );
        assert!(changed);
        assert!(next.remove_background_services.contains("@mesh/service"));
        assert!(next.background_services.contains("@local/service"));
    }

    #[test]
    fn forking_an_inherited_root_rekeys_it_and_deactivates_the_original() {
        let desk = crate::package::ModuleManifest::from_json_str(
            r#"{"name":"@me/desk","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"composition",
                "compose":{"roots":{"@mesh/bar#top":{"module":"@mesh/bar","surface":{"anchor":"top"}}},
                "settings":{"@mesh/bar#top":{"props":{"dense":true}}}}}}"#,
        )
        .unwrap();
        let bar = crate::package::ModuleManifest::from_json_str(
            r#"{"name":"@mesh/bar","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}"#,
        )
        .unwrap();
        let mut fork = bar.clone();
        fork.name = "@me/bar".into();
        let manifests = [&desk, &bar, &fork];
        let profile =
            ShellProfile::from_json_str(r#"{"schemaVersion":3,"from":{"module":"@me/desk"}}"#)
                .unwrap();
        let effective = crate::package::resolve_composition(&profile, manifests)
            .unwrap()
            .to_profile();
        let inherited = crate::package::inherited_roots(&profile, manifests).unwrap();

        let (next, changed) = rewire_profile(
            &profile,
            &effective,
            &inherited,
            &[],
            "@mesh/bar",
            "@me/bar",
        );
        assert!(changed);
        next.validate().unwrap();
        assert_eq!(next.roots["@mesh/bar#top"].active, Some(false));
        let moved = &next.roots["@me/bar#top"];
        assert_eq!(moved.module, "@me/bar");
        assert_eq!(moved.active, Some(true));
        assert_eq!(next.settings["@me/bar#top"]["props"]["dense"], true);

        let rewired = crate::package::resolve_composition(&next, manifests).unwrap();
        assert!(
            rewired.orphaned_overrides.is_empty(),
            "{:?}",
            rewired.orphaned_overrides
        );
        let runtime = rewired.to_profile();
        assert!(!runtime.roots["@mesh/bar#top"].is_active());
        assert!(runtime.roots["@me/bar#top"].is_active());
        assert_eq!(
            runtime.roots["@me/bar#top"]
                .surface
                .as_ref()
                .and_then(|surface| surface.anchor.as_deref()),
            Some("top")
        );
    }
}
