use super::{
    ActivationSnapshot, ContentDigest, MeshLock, ModuleManifestError as Error, ModuleStore,
};
use crate::package::{ModuleSource, StagedBundle, contained_path, module_tree_digest};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Mutex;

// Resolution selectors such as "main" are mutable. A source location
// identifies the repository and subtree from which a commit was staged.
// The activation store must not duplicate URLs or local paths from the lock.
fn origin(source: &ModuleSource, member: Option<&str>) -> ContentDigest {
    let mut hash = Sha256::new();
    let mut field = |text: &str| {
        hash.update((text.len() as u64).to_le_bytes());
        hash.update(text.as_bytes());
    };
    match source {
        ModuleSource::Git { url, .. } => {
            field("git");
            field(url);
            field(member.unwrap_or_default());
        }
        ModuleSource::Registry {
            registry,
            repository,
            path,
        } => {
            field("registry");
            field(registry);
            field(repository);
            match member {
                Some(member) => field(&Path::new(path).join(member).to_string_lossy()),
                None => field(path),
            }
        }
        ModuleSource::Path { .. } => unreachable!("only repositories have revisions"),
    }
    ContentDigest(format!("sha256:{:x}", hash.finalize()))
}

fn validate_commit(revision: &str) -> Result<(), Error> {
    if !matches!(revision.len(), 40 | 64)
        || !revision
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err(Error::Validation(
            "source revision must be a complete Git commit ID".into(),
        ));
    }
    Ok(())
}

// The module tree digest covers module.json, including the ID and version.
// This table is populated only from the actual HEAD of a private checkout.
#[derive(Default)]
pub(in crate::package) struct RevisionEvidence(
    Mutex<BTreeSet<(ContentDigest, String, ContentDigest)>>,
);

impl RevisionEvidence {
    pub(in crate::package) fn observe(
        &self,
        source: &ModuleSource,
        revision: &str,
        directory: &Path,
        bundle: Option<&StagedBundle>,
        digest: Option<&str>,
    ) -> Result<(), Error> {
        validate_commit(revision)?;
        let record = |digest: &str, member: Option<&str>| -> Result<(), Error> {
            let key = (
                origin(source, member),
                revision.to_string(),
                ContentDigest::parse(digest)?,
            );
            self.0
                .lock()
                .map_err(|_| Error::Validation("source revision evidence is unavailable".into()))?
                .insert(key);
            Ok(())
        };
        if let Some(bundle) = bundle {
            for member in bundle.locked.members.values() {
                let tree = contained_path(directory, member, "bundle member")?;
                record(&module_tree_digest(&tree)?, Some(member))?;
            }
        } else if let Some(verified) = digest {
            record(verified, None)?;
        } else {
            record(&module_tree_digest(directory)?, None)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct SourceRevision {
    origin: ContentDigest,
    revision: String,
    verified: bool,
}

impl SourceRevision {
    fn from_lock(lock: &MeshLock, id: &str) -> Result<Option<Self>, Error> {
        let entry = &lock.modules[id];
        match (&entry.source, &entry.revision) {
            (ModuleSource::Path { .. }, None) => Ok(None),
            (ModuleSource::Path { .. }, Some(_)) | (_, None) => Err(Error::Validation(format!(
                "source and revision do not agree for {id}"
            ))),
            (source, Some(revision)) => {
                validate_commit(revision)?;
                let member = lock
                    .bundle_for(id)
                    .and_then(|(_, b)| b.members.get(id).map(String::as_str));
                Ok(Some(Self {
                    origin: origin(source, member),
                    revision: revision.clone(),
                    verified: false,
                }))
            }
        }
    }

    fn matches(&self, other: &Self) -> bool {
        self.origin == other.origin && self.revision == other.revision
    }
}

impl ActivationSnapshot {
    /// Return the resolved commit observed when this tree was staged.
    /// Local sources and inherited lock-only records have no verified commit.
    pub fn verified_revision(&self, module_id: &str) -> Option<&str> {
        self.source_revisions
            .get(module_id)
            .filter(|r| r.verified)
            .map(|r| r.revision.as_str())
    }

    pub(super) fn validate_revisions(&self) -> Result<(), Error> {
        for (id, binding) in &self.source_revisions {
            if self.schema_version == 1 || !self.modules.contains_key(id) {
                return Err(Error::Validation(format!(
                    "unexpected activation source revision for {id}"
                )));
            }
            ContentDigest::parse(binding.origin.as_str())?;
            validate_commit(&binding.revision)?;
        }
        Ok(())
    }

    pub(in crate::package) fn check_lock(&self, lock: &MeshLock) -> Result<(), Error> {
        if self.generation != lock.generation
            || self.modules.len() != lock.modules.len()
            || self.composition != lock.composition
        {
            return Err(Error::Validation(format!(
                "activation generation {} does not match mesh.lock generation {}",
                self.generation, lock.generation
            )));
        }
        for (id, entry) in &lock.modules {
            let digest = ContentDigest::parse(&entry.digest)?;
            if !self
                .modules
                .get(id)
                .is_some_and(|m| m.version == entry.version && m.digest == digest)
            {
                return Err(Error::Validation(format!(
                    "activation object for {id} does not match mesh.lock"
                )));
            }
            if self.schema_version == 1 {
                continue;
            }
            match (
                self.source_revisions.get(id),
                SourceRevision::from_lock(lock, id)?,
            ) {
                (Some(stored), Some(locked)) if stored.matches(&locked) => {}
                (None, None) => {}
                _ => {
                    return Err(Error::Validation(format!(
                        "activation source revision for {id} does not match mesh.lock"
                    )));
                }
            }
        }
        Ok(())
    }
}

impl ModuleStore {
    pub(super) fn bind_revisions(
        &self,
        lock: &MeshLock,
        evidence: &RevisionEvidence,
        previous_path: Option<&Path>,
    ) -> Result<BTreeMap<String, SourceRevision>, Error> {
        let mut revisions = BTreeMap::new();
        if lock
            .modules
            .values()
            .all(|entry| !entry.source.is_remote() && entry.revision.is_none())
        {
            return Ok(revisions);
        }
        let current = self
            .active_generation()?
            .map(|generation| self.snapshot_metadata(generation))
            .transpose()?;
        // Pre-store locks and v1 snapshots did not keep checkout evidence.
        // Leave those exact records unverified until individually restaged.
        let legacy = if current.as_ref().is_none_or(|s| s.schema_version == 1) {
            let legacy = previous_path.map(MeshLock::load_or_default).transpose()?;
            if let (Some(snapshot), Some(old)) = (&current, &legacy) {
                snapshot.check_lock(old)?;
            }
            legacy
        } else {
            None
        };
        let observed = evidence
            .0
            .lock()
            .map_err(|_| Error::Validation("source revision evidence is unavailable".into()))?;
        for (id, entry) in &lock.modules {
            let Some(mut binding) = SourceRevision::from_lock(lock, id)? else {
                continue;
            };
            let digest = ContentDigest::parse(&entry.digest)?;
            let previous = current
                .as_ref()
                .filter(|s| {
                    s.modules
                        .get(id)
                        .is_some_and(|m| m.digest == digest && m.version == entry.version)
                })
                .and_then(|s| s.source_revisions.get(id))
                .filter(|r| r.matches(&binding));
            if observed.contains(&(binding.origin.clone(), binding.revision.clone(), digest)) {
                binding.verified = true;
            } else if let Some(previous) = previous {
                binding.verified = previous.verified;
            } else if !legacy.as_ref().is_some_and(|old| {
                old.modules
                    .get(id)
                    .is_some_and(|m| m.digest == entry.digest && m.version == entry.version)
                    && SourceRevision::from_lock(old, id)
                        .ok()
                        .flatten()
                        .is_some_and(|r| r.matches(&binding))
            }) {
                return Err(Error::Validation(format!(
                    "source revision for {id} does not match a staged checkout or the active generation"
                )));
            }
            revisions.insert(id.clone(), binding);
        }
        Ok(revisions)
    }
}
