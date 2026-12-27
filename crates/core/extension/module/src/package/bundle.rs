//! A bundle is a source of modules, never a graph node or an execution context.

use super::{
    MeshLock, ModuleId, ModuleKind, ModuleManifest, ModuleManifestError as Error,
    ModuleRelativePath, SignedProvenance, StagedModuleSource, TrustPolicy, TrustTier,
    bundle_tree_digest, check_installable_module_id, contained_path,
};
use mesh_core_service::{parse_contract_version, parse_version_req};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BundleManifest {
    schema_version: u32,
    name: String,
    version: String,
    modules: Vec<String>,
    shell: Option<String>,
    mesh_api: Option<String>,
    #[serde(default)]
    requires: BTreeMap<String, String>,
    #[serde(default)]
    sources: BTreeMap<String, IndexSource>,
    #[serde(default)]
    preview: Vec<String>,
    description: Option<String>,
    #[serde(rename = "repository")]
    _repository: Option<String>,
    license: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct IndexSource {
    index: String,
}

/// Membership and version of a distribution source. Source, revision, trust
/// and content identity of individual modules live in their own lock entries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LockedBundle {
    pub version: String,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignedProvenance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    /// Module ID to relative directory in the source.
    pub members: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub requires: BTreeMap<String, String>,
}

/// One reviewed bundle and its exact module set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StagedBundle {
    pub name: String,
    pub locked: LockedBundle,
    pub description: Option<String>,
    pub license: Option<String>,
    pub preview: Vec<String>,
}

fn validate_paths<'a>(paths: impl IntoIterator<Item = &'a String>) -> Result<(), Error> {
    let mut seen: Vec<&Path> = vec![];
    for path in paths {
        ModuleRelativePath::parse("bundle member", path)?;
        if path
            .split('/')
            .any(|p| matches!(p, "" | "." | ".git" | "target" | "node_modules"))
        {
            return Err(Error::Validation(format!(
                "invalid bundle directory '{path}'"
            )));
        }
        let path = Path::new(path);
        if seen
            .iter()
            .any(|other| other.starts_with(path) || path.starts_with(other))
        {
            return Err(Error::Validation(format!(
                "overlapping bundle directories at {}",
                path.display()
            )));
        }
        seen.push(path);
        if seen.len() > 256 {
            return Err(Error::Validation(
                "a bundle may list at most 256 modules".into(),
            ));
        }
    }
    if seen.is_empty() {
        return Err(Error::Validation(
            "a bundle must list at least one module".into(),
        ));
    }
    Ok(())
}

impl LockedBundle {
    fn validate(&self, name: &str) -> Result<(), Error> {
        ModuleId::parse(name)?;
        check_installable_module_id(name).map_err(Error::Validation)?;
        if parse_contract_version(&self.version).is_none() || !self.digest.starts_with("sha256:") {
            return Err(Error::Validation(format!(
                "invalid version or digest for bundle {name}"
            )));
        }
        if let Some(signature) = &self.signature {
            signature.validate().map_err(Error::Validation)?;
        }
        validate_paths(self.members.values())?;
        for member in self.members.keys() {
            ModuleId::parse(member)?;
            if member != name
                && !member
                    .strip_prefix(name)
                    .is_some_and(|suffix| suffix.starts_with('-'))
            {
                return Err(Error::Validation(format!(
                    "bundle {name} cannot own {member}, expected {name} or {name}-…"
                )));
            }
        }
        if let Some(shell) = &self.shell
            && !self.members.contains_key(shell)
        {
            return Err(Error::Validation(format!(
                "bundle {name} does not contain its shell {shell}"
            )));
        }
        for (id, range) in &self.requires {
            ModuleId::parse(id)?;
            if id == name || self.members.contains_key(id) || parse_version_req(range).is_none() {
                return Err(Error::Validation(format!(
                    "invalid requirement {id}@{range} for bundle {name}"
                )));
            }
        }
        Ok(())
    }

    /// Apply trust policy to the distribution independently of its members.
    pub fn check_trust(&self, name: &str, policy: &TrustPolicy, remote: bool) -> Result<(), Error> {
        let tier = if self.signature.is_some() {
            TrustTier::Verified
        } else {
            TrustTier::for_source(remote)
        };
        policy
            .validate_candidate(
                name,
                &self.version,
                &self.digest,
                tier,
                self.signature.as_ref(),
            )
            .map_err(Error::Validation)
    }

    /// Reject a candidate graph that would leave a bundle dependency unsatisfied.
    pub fn check_requirements<'a>(
        &self,
        name: &str,
        version: impl Fn(&str) -> Option<&'a str>,
    ) -> Result<(), Error> {
        for (id, range) in &self.requires {
            if !version(id)
                .and_then(parse_contract_version)
                .zip(parse_version_req(range))
                .is_some_and(|(version, range)| range.matches(&version))
            {
                return Err(Error::Validation(format!(
                    "bundle {name} needs {id} {range}, install a compatible version first"
                )));
            }
        }
        Ok(())
    }
}

impl StagedBundle {
    /// Read the distribution descriptor after validating the entire source.
    /// A module directory without a descriptor returns `None`.
    pub fn from_directory(dir: &Path) -> Result<Option<Self>, Error> {
        super::validate_module_tree(dir)?;
        Self::read(dir)
    }

    pub(super) fn read(dir: &Path) -> Result<Option<Self>, Error> {
        let path = dir.join("bundle.json");
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(Error::Io { path, source }),
        };
        if dir.join("module.json").exists() {
            return Err(Error::Validation(
                "a source cannot contain both bundle.json and module.json at its root".into(),
            ));
        }
        let bundle: BundleManifest =
            serde_json::from_slice(&bytes).map_err(|source| Error::Json { path, source })?;
        if bundle.schema_version != 1 {
            return Err(Error::Validation(format!(
                "unsupported bundle schemaVersion {}",
                bundle.schema_version
            )));
        }
        if let Some(range) = &bundle.mesh_api
            && !parse_version_req(range).is_some_and(|req| {
                req.matches(&parse_contract_version(env!("CARGO_PKG_VERSION")).unwrap())
            })
        {
            return Err(Error::Validation(format!(
                "bundle {} needs MESH API {range}",
                bundle.name
            )));
        }
        for (id, source) in &bundle.sources {
            if !bundle.requires.contains_key(id) || source.index != "mesh" {
                return Err(Error::Validation(format!(
                    "unsupported bundle dependency source for {id}"
                )));
            }
        }
        for preview in &bundle.preview {
            let path = contained_path(dir, preview, "bundle preview")?;
            if !path.is_file() {
                return Err(Error::Validation(format!(
                    "missing bundle preview '{preview}'"
                )));
            }
        }
        validate_paths(&bundle.modules)?;
        let mut members = BTreeMap::new();
        for path in bundle.modules {
            let member = contained_path(dir, &path, "bundle member")?;
            let manifest = ModuleManifest::from_path(&member.join("module.json"))?;
            if bundle.shell.as_ref() == Some(&manifest.name)
                && manifest.mesh.kind != ModuleKind::Composition
            {
                return Err(Error::Validation(format!(
                    "bundle shell {} must be a composition",
                    manifest.name
                )));
            }
            if members.insert(manifest.name.clone(), path).is_some() {
                return Err(Error::Validation(format!(
                    "duplicate bundle module {}",
                    manifest.name
                )));
            }
        }
        let locked = LockedBundle {
            version: bundle.version,
            shell: bundle.shell,
            requires: bundle.requires,
            digest: bundle_tree_digest(dir)?,
            signature: super::trust::load_signature(dir, super::BUNDLE_SIGNATURE_FILE)?,
            members,
        };
        locked.validate(&bundle.name)?;
        Ok(Some(Self {
            name: bundle.name,
            locked,
            description: bundle.description,
            license: bundle.license,
            preview: bundle.preview,
        }))
    }
}

impl MeshLock {
    /// Find a bundle by its public name or any one of its members.
    pub fn bundle_for(&self, id: &str) -> Option<(&str, &LockedBundle)> {
        self.bundles
            .iter()
            .find(|(name, bundle)| name.as_str() == id || bundle.members.contains_key(id))
            .map(|(name, bundle)| (name.as_str(), bundle))
    }

    /// Return the affected member ids when the active policy no longer
    /// accepts a locked distribution. Individual modules still need their
    /// own trust assessment even if their distribution is accepted.
    pub fn bundle_trust_failures(&self, policy: &TrustPolicy) -> BTreeMap<String, String> {
        let mut failures = BTreeMap::new();
        for (name, bundle) in &self.bundles {
            let Some(entry) = bundle
                .members
                .keys()
                .next()
                .and_then(|id| self.modules.get(id))
            else {
                continue;
            };
            if let Err(error) = bundle.check_trust(name, policy, entry.source.is_remote()) {
                for member in bundle.members.keys() {
                    failures.insert(member.clone(), format!("bundle {name}: {error}"));
                }
            }
        }
        failures
    }

    pub(super) fn validate_bundles(&self) -> Result<(), Error> {
        let mut owners = BTreeSet::new();
        for (name, bundle) in &self.bundles {
            bundle.validate(name)?;
            if self.modules.contains_key(name) && !bundle.members.contains_key(name) {
                return Err(Error::Validation(format!(
                    "bundle name {name} is already used by another module"
                )));
            }
            let mut first = None;
            for id in bundle.members.keys() {
                let Some(entry) = self.modules.get(id) else {
                    return Err(Error::Validation(format!(
                        "bundle {name} is missing {id} in mesh.lock"
                    )));
                };
                if !owners.insert(id) {
                    return Err(Error::Validation(format!(
                        "{id} belongs to more than one bundle"
                    )));
                }
                let origin = (&entry.source, &entry.revision);
                if first.replace(origin).is_some_and(|other| other != origin) {
                    return Err(Error::Validation(format!(
                        "bundle {name} has mixed sources or revisions"
                    )));
                }
            }
        }
        Ok(())
    }
}

// Staging is public, so an API client can submit a subset or splice sources
// together. Require every declared directory exactly once before any approval.
pub(super) fn check_install_set(
    staged: &[(&StagedModuleSource, ModuleManifest)],
    lock: &MeshLock,
    installed: &BTreeMap<String, String>,
    policy: &TrustPolicy,
) -> Result<(), Error> {
    let mut versions = installed.clone();
    let mut bundles = BTreeMap::new();
    for (source, manifest) in staged {
        if versions
            .insert(manifest.name.clone(), manifest.version.clone())
            .is_some()
            || lock.bundle_for(&manifest.name).is_some()
        {
            return Err(Error::Validation(format!(
                "module {} is already installed or repeated",
                manifest.name
            )));
        }
        if let Some(bundle) = source.bundle() {
            let name = &bundle.name;
            if lock.bundle_for(name).is_some() || installed.contains_key(name) {
                return Err(Error::Validation(format!(
                    "bundle {name} is already installed"
                )));
            }
            if !bundles.contains_key(name) {
                let member = bundle.locked.members.get(&manifest.name).ok_or_else(|| {
                    Error::Validation(format!("unexpected {} in {name}", manifest.name))
                })?;
                let root = source
                    .path()
                    .ancestors()
                    .nth(Path::new(member).components().count())
                    .ok_or_else(|| Error::Validation(format!("missing root of bundle {name}")))?;
                if StagedBundle::read(root)?.as_ref() != Some(bundle) {
                    return Err(Error::Validation(format!(
                        "bundle {name} changed after staging"
                    )));
                }
                bundle
                    .locked
                    .check_trust(name, policy, source.source().is_remote())?;
            }
            let (origin, members) = bundles.entry(name).or_insert((bundle, BTreeSet::new()));
            if !std::ptr::eq(*origin, bundle)
                || !members.insert(&manifest.name)
                || !bundle
                    .locked
                    .members
                    .get(&manifest.name)
                    .is_some_and(|p| source.path().ends_with(p))
            {
                return Err(Error::Validation(format!(
                    "inconsistent member {} for bundle {name}",
                    manifest.name
                )));
            }
        }
    }
    if let Some((source, manifest)) = staged.last()
        && let Some(bundle) = source.bundle()
        && bundle
            .locked
            .shell
            .as_ref()
            .is_some_and(|shell| shell != &manifest.name)
    {
        return Err(Error::Validation(format!(
            "expected the declared shell of bundle {} last",
            bundle.name
        )));
    }
    for (name, (bundle, members)) in bundles {
        if !members.into_iter().eq(bundle.locked.members.keys()) {
            return Err(Error::Validation(format!(
                "incomplete installation of bundle {name}"
            )));
        }
        bundle
            .locked
            .check_requirements(name, |id| versions.get(id).map(String::as_str))?;
    }
    Ok(())
}
