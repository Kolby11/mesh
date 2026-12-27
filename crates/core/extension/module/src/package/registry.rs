//! The registry index: which public modules exist, and exactly what each
//! published version is ([02 §6](../../../../../../docs/spec/02-installation.md)).
//!
//! The index is data built from public Git repositories. Every version names
//! one commit and the digest of the module's tree there, so an install either
//! reproduces what was indexed or fails.

use super::{
    CORE_SCOPE, CompositorSupport, ModuleId, ModuleKind, ModuleManifest, ModuleManifestError,
    ModuleSource, dependency_spec_to_string,
};
use mesh_core_service::{canonical_interface_name, parse_contract_version, parse_version_req};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub const REGISTRY_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_REGISTRY: &str = "https://kolby11.github.io/mesh/index.json";
/// Overrides [`DEFAULT_REGISTRY`] with another index URL or file.
pub const REGISTRY_ENV: &str = "MESH_REGISTRY";

const MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryIndex {
    pub schema_version: u32,
    /// Unix seconds.
    #[serde(default)]
    pub generated_at: u64,
    #[serde(default)]
    pub packages: BTreeMap<String, RegistryPackage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryPackage {
    pub kind: ModuleKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    /// The public repository, `https://` only.
    pub repository: String,
    /// Shipped with MESH, so there is nothing to install.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bundled: bool,
    pub latest: String,
    pub versions: BTreeMap<String, RegistryVersion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub themes: Vec<RegistryTheme>,
    /// Interfaces this module provides, as `name` → version.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub implements: BTreeMap<String, String>,
    /// Image paths relative to the index.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screenshots: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryVersion {
    pub revision: String,
    /// Explicit install set for a bundle. Empty for individual modules.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub members: BTreeMap<String, ModuleKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    /// The module's directory in the repository; empty for its root.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    pub digest: String,
    /// Unix seconds at which the index first saw this version.
    #[serde(default)]
    pub published: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_runtime: Option<u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dependencies: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub optional_dependencies: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub interfaces: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<RegistryCapability>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub binaries: Vec<BinaryRequirement>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub compositors: BTreeMap<String, CompositorSupport>,
}

/// An executable the module runs, installed by the system's package manager.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BinaryRequirement {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    /// Distribution → package name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub packages: BTreeMap<String, String>,
}

impl From<&crate::manifest::BinaryDependency> for BinaryRequirement {
    fn from(binary: &crate::manifest::BinaryDependency) -> Self {
        Self {
            name: binary.name.clone(),
            reason: binary.reason.clone(),
            optional: binary.optional,
            packages: binary.packages.clone().into_iter().collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryCapability {
    pub id: String,
    /// `standard`, `elevated` or `high`.
    pub level: String,
    pub description: String,
    #[serde(default = "default_true", skip_serializing_if = "Clone::clone")]
    pub required: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryTheme {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub modes: Vec<String>,
    /// The composition the theme is designed for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composition: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fonts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub icons: Vec<String>,
    /// Token → `#rrggbb[aa]` in the default mode.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: BTreeMap<String, String>,
}

/// An index together with where it was read from.
#[derive(Debug, Clone)]
pub struct Registry {
    pub location: String,
    pub index: RegistryIndex,
    /// Why a cached copy is in use instead of the current index.
    pub stale: Option<String>,
}

/// One module to fetch, pinned to what the index recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryStep {
    pub module_id: String,
    pub version: String,
    pub source: ModuleSource,
    pub revision: String,
    pub digest: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RegistryPlan {
    /// Dependencies in id order, then the requested module.
    pub steps: Vec<RegistryStep>,
    /// Required interfaces nothing installed or planned provides → modules in
    /// the index that do.
    pub missing_interfaces: BTreeMap<String, Vec<String>>,
}

/// `@scope/name` with an optional `@<version range>`.
pub fn parse_registry_request(
    request: &str,
) -> Result<(String, Option<String>), ModuleManifestError> {
    let (id, range) = match request
        .strip_prefix('@')
        .and_then(|rest| rest.split_once('@'))
    {
        Some((rest, range)) => (format!("@{rest}"), Some(range.to_string())),
        None => (request.to_string(), None),
    };
    ModuleId::parse(&id)?;
    if let Some(range) = &range
        && parse_version_req(range).is_none()
    {
        return Err(ModuleManifestError::Validation(format!(
            "'{range}' is not a version range"
        )));
    }
    Ok((id, range))
}

/// Every module `manifest` needs installed: declared dependencies and, for a
/// composition, what it extends, mounts, binds and starts.
pub fn required_modules(manifest: &ModuleManifest) -> BTreeMap<String, String> {
    let mut required = manifest
        .mesh
        .dependencies
        .modules
        .iter()
        .filter(|(_, spec)| !spec.is_optional())
        .map(|(id, spec)| (id.clone(), dependency_spec_to_string(spec)))
        .collect::<BTreeMap<_, _>>();
    let mut also = |id: &str| {
        // A theme may be named by its scoped id.
        let id = id.split(':').next().unwrap_or(id);
        if id != manifest.name && ModuleId::parse(id).is_ok() {
            required.entry(id.to_string()).or_insert_with(|| "*".into());
        }
    };
    if let Some(parent) = &manifest.mesh.extends {
        also(parent);
    }
    if let Some(compose) = &manifest.mesh.compose {
        for root in compose.roots.values() {
            also(&root.module);
        }
        for id in compose
            .providers
            .values()
            .chain(&compose.background_services)
            .chain(&compose.resources.theme)
            .chain(compose.resources.icons.iter().flatten())
            .chain(compose.resources.fonts.iter().flatten())
            .chain(compose.resources.languages.iter().flatten())
            .chain(compose.resources.sounds.iter().flatten())
        {
            also(id);
        }
    }
    for theme in &manifest.mesh.contributes.themes {
        if let Some(parent) = &theme.extends {
            also(parent);
        }
    }
    required
}

fn satisfies(range: &str, version: &str) -> bool {
    parse_contract_version(version)
        .zip(parse_version_req(range))
        .is_some_and(|(version, range)| range.matches(&version))
}

impl RegistryPackage {
    /// The newest version every range in `ranges` accepts. A prerelease is
    /// only chosen by a range that names one, as in Cargo.
    fn select<'a>(
        &'a self,
        ranges: impl Iterator<Item = &'a str> + Clone,
    ) -> Option<(&'a str, &'a RegistryVersion)> {
        self.versions
            .iter()
            .filter(|(version, _)| ranges.clone().all(|range| satisfies(range, version)))
            .max_by_key(|(version, _)| parse_contract_version(version))
            .map(|(version, entry)| (version.as_str(), entry))
    }
}

impl RegistryIndex {
    pub fn from_json(input: &str) -> Result<Self, ModuleManifestError> {
        let fail = |message: String| ModuleManifestError::Validation(message);
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Header {
            schema_version: u32,
        }
        let json = |error: serde_json::Error| fail(format!("registry index is not valid: {error}"));
        let header: Header = serde_json::from_str(input).map_err(json)?;
        if header.schema_version != REGISTRY_SCHEMA_VERSION {
            return Err(fail(format!(
                "registry index uses schema {}, but this MESH reads {REGISTRY_SCHEMA_VERSION}; update MESH",
                header.schema_version
            )));
        }
        serde_json::from_str(input).map_err(json)
    }

    /// Packages matching every word of `query`, best first.
    pub fn search(&self, query: &str, kind: Option<ModuleKind>) -> Vec<(&str, &RegistryPackage)> {
        let words = query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        let score = |id: &str, package: &RegistryPackage| {
            let id = id.to_lowercase();
            let description = package.description.as_deref().unwrap_or("").to_lowercase();
            let labels = package
                .themes
                .iter()
                .map(|theme| &theme.label)
                .chain(&package.keywords)
                .map(|text| text.to_lowercase())
                .collect::<Vec<_>>();
            words
                .iter()
                .map(|word| {
                    if id.contains(word.as_str()) {
                        Some(3)
                    } else if labels.iter().any(|label| label.contains(word.as_str())) {
                        Some(2)
                    } else {
                        description.contains(word.as_str()).then_some(1)
                    }
                })
                .sum::<Option<u32>>()
        };
        let mut found = self
            .packages
            .iter()
            .filter(|(_, package)| kind.is_none_or(|kind| package.kind == kind))
            .filter_map(|(id, package)| Some((score(id, package)?, id.as_str(), package)))
            .collect::<Vec<_>>();
        found.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(right.1)));
        found
            .into_iter()
            .map(|(_, id, package)| (id, package))
            .collect()
    }

    /// Choose one version of `request` and of everything it needs that
    /// `installed` lacks. Installed modules are never changed: one outside a
    /// needed range is an error that names it.
    pub fn plan_install(
        &self,
        location: &str,
        request: &str,
        installed: &[ModuleManifest],
    ) -> Result<RegistryPlan, ModuleManifestError> {
        let fail = |message: String| ModuleManifestError::Validation(message);
        let (root, range) = parse_registry_request(request)?;
        let installed = installed
            .iter()
            .map(|manifest| (manifest.name.as_str(), manifest))
            .collect::<BTreeMap<_, _>>();
        if installed.contains_key(root.as_str()) {
            return Err(fail(if root.starts_with(CORE_SCOPE) {
                format!("{root} is included with MESH; there is nothing to install")
            } else {
                format!("{root} is already installed; `mesh-shell update {root}` updates it")
            }));
        }

        self.resolve_requests(
            location,
            &BTreeMap::from([(root, range.unwrap_or_else(|| "*".to_string()))]),
            &installed,
        )
    }

    /// Resolve all pinned updates from one index together, so shared new
    /// dependencies satisfy every request. Other installed versions stay fixed.
    pub fn plan_update_dependencies(
        &self,
        location: &str,
        pins: &BTreeMap<String, String>,
        installed: &[ModuleManifest],
    ) -> Result<Vec<RegistryStep>, ModuleManifestError> {
        if pins.is_empty() {
            return Ok(Vec::new());
        }
        let installed = installed
            .iter()
            .filter(|manifest| !pins.contains_key(&manifest.name))
            .map(|manifest| (manifest.name.as_str(), manifest))
            .collect();
        let plan = self.resolve_requests(location, pins, &installed)?;
        Ok(plan
            .steps
            .into_iter()
            .filter(|step| !pins.contains_key(&step.module_id))
            .collect())
    }

    fn resolve_requests(
        &self,
        location: &str,
        requests: &BTreeMap<String, String>,
        installed: &BTreeMap<&str, &ModuleManifest>,
    ) -> Result<RegistryPlan, ModuleManifestError> {
        let fail = |message: String| ModuleManifestError::Validation(message);
        let root = requests
            .keys()
            .next()
            .ok_or_else(|| fail("empty registry request".into()))?;
        // Choosing a version can add requirements that rule out an earlier
        // choice, so choose again from all of them until nothing changes.
        let mut chosen: BTreeMap<String, (&str, &RegistryVersion)> = BTreeMap::new();
        for _ in 0..64 {
            let mut ranges: BTreeMap<&str, BTreeMap<&str, &str>> = BTreeMap::new();
            for (id, range) in requests {
                ranges.entry(id).or_default().insert("you", range);
            }
            let mut queue = requests.keys().map(String::as_str).collect::<Vec<_>>();
            let mut seen = queue.iter().copied().collect::<BTreeSet<_>>();
            while let Some(id) = queue.pop() {
                let Some((_, version)) = chosen.get(id) else {
                    continue;
                };
                for (dependency, range) in &version.dependencies {
                    ranges.entry(dependency).or_default().insert(id, range);
                    if seen.insert(dependency) {
                        queue.push(dependency);
                    }
                }
            }
            let mut next = BTreeMap::new();
            for (id, ranges) in &ranges {
                let demands = || {
                    ranges
                        .iter()
                        .map(|(by, range)| format!("{by} needs {range}"))
                        .collect::<Vec<_>>()
                        .join("; ")
                };
                if let Some(manifest) = installed.get(id) {
                    if ranges
                        .values()
                        .all(|range| satisfies(range, &manifest.version))
                    {
                        continue;
                    }
                    let remedy = if id.starts_with(CORE_SCOPE) {
                        "update MESH".into()
                    } else {
                        format!("run `mesh-shell update {id}` first")
                    };
                    return Err(fail(format!(
                        "{id} {} is installed, but {}; {remedy}",
                        manifest.version,
                        demands()
                    )));
                }
                if id.starts_with(CORE_SCOPE) {
                    return Err(fail(format!(
                        "{id} comes with MESH but is not in this installation ({}); update MESH",
                        demands()
                    )));
                }
                let package = self.packages.get(*id).ok_or_else(|| {
                    fail(if *id == root.as_str() {
                        format!("{id} is not in the registry")
                    } else {
                        format!("{id} is not in the registry ({})", demands())
                    })
                })?;
                let version = package.select(ranges.values().copied()).ok_or_else(|| {
                    fail(format!(
                        "no published version of {id} fits ({}); published: {}",
                        demands(),
                        package
                            .versions
                            .keys()
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                })?;
                next.insert(id.to_string(), version);
            }
            let settled = next.len() == chosen.len()
                && next
                    .iter()
                    .all(|(id, (version, _))| chosen.get(id).is_some_and(|old| old.0 == *version));
            chosen = next;
            if settled {
                return self.finish_plan(location, root, &chosen, installed);
            }
        }
        Err(fail(format!(
            "the version requirements of {root} contradict each other"
        )))
    }

    fn finish_plan(
        &self,
        location: &str,
        root: &str,
        chosen: &BTreeMap<String, (&str, &RegistryVersion)>,
        installed: &BTreeMap<&str, &ModuleManifest>,
    ) -> Result<RegistryPlan, ModuleManifestError> {
        let mut steps = chosen
            .keys()
            .filter(|id| *id != root)
            .map(String::as_str)
            .chain([root])
            .map(|id| self.step(location, id, chosen[id].0))
            .collect::<Result<Vec<_>, _>>()?;
        steps.dedup();
        let provided = installed
            .values()
            .flat_map(|manifest| manifest.mesh.implementations())
            .map(|declaration| canonical_interface_name(&declaration.interface))
            .chain(
                chosen
                    .keys()
                    .flat_map(|id| self.packages[id].implements.keys().cloned()),
            )
            .collect::<BTreeSet<_>>();
        let missing_interfaces = chosen
            .values()
            .flat_map(|(_, version)| version.interfaces.keys())
            .filter(|interface| !provided.contains(*interface) && !is_core_interface(interface))
            .map(|interface| (interface.clone(), self.providers_of(interface)))
            .collect();
        Ok(RegistryPlan {
            steps,
            missing_interfaces,
        })
    }

    pub fn providers_of(&self, interface: &str) -> Vec<String> {
        self.packages
            .iter()
            .filter(|(_, package)| package.implements.contains_key(interface))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// How to fetch one published version.
    pub fn step(
        &self,
        location: &str,
        module_id: &str,
        version: &str,
    ) -> Result<RegistryStep, ModuleManifestError> {
        let missing = || {
            ModuleManifestError::Validation(format!("{module_id} {version} is not in the registry"))
        };
        let package = self.packages.get(module_id).ok_or_else(missing)?;
        let entry = package.versions.get(version).ok_or_else(missing)?;
        validate_listed_repository(location, &package.repository)?;
        Ok(RegistryStep {
            module_id: module_id.into(),
            version: version.into(),
            source: ModuleSource::Registry {
                registry: location.into(),
                repository: package.repository.clone(),
                path: entry.path.clone(),
            },
            revision: entry.revision.clone(),
            digest: entry.digest.clone(),
        })
    }
}

/// Interfaces the shell itself serves have no provider module.
pub(super) fn is_core_interface(interface: &str) -> bool {
    matches!(
        interface,
        "mesh.auth-agent"
            | "mesh.automation"
            | "mesh.capture"
            | "mesh.composition"
            | "mesh.debug"
            | "mesh.diagnostics"
            | "mesh.keybinds"
            | "mesh.locale"
            | "mesh.packages"
            | "mesh.session-lock"
            | "mesh.settings"
            | "mesh.theme"
    )
}

/// Index data chooses the URLs Git connects to, so only `https://` ones are
/// accepted.
pub fn validate_repository_url(url: &str) -> Result<(), ModuleManifestError> {
    let public = url.strip_prefix("https://").is_some_and(|rest| {
        !rest.is_empty()
            && !rest.starts_with(['/', '-'])
            && !rest.contains('@')
            && !rest.chars().any(|c| c.is_whitespace() || c.is_control())
    });
    if public {
        Ok(())
    } else {
        Err(ModuleManifestError::Validation(format!(
            "repository '{url}' must be a public https:// URL"
        )))
    }
}

/// [`validate_repository_url`], except that an index which is itself a local
/// file may also name local repositories, for trying modules before they are
/// published.
pub(super) fn validate_listed_repository(
    registry: &str,
    repository: &str,
) -> Result<(), ModuleManifestError> {
    if !registry.contains("://") && Path::new(repository).is_absolute() {
        return Ok(());
    }
    validate_repository_url(repository)
}

impl Registry {
    /// The configured index location.
    pub fn default_location() -> String {
        std::env::var(REGISTRY_ENV)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_REGISTRY.into())
    }

    /// Read the index at `location`, an `https://` URL or a file. A download
    /// that fails falls back to the last good copy under `cache_dir`: its
    /// versions are pinned, so an old index is incomplete but not wrong.
    pub fn load(location: &str, cache_dir: Option<&Path>) -> Result<Self, ModuleManifestError> {
        Self::load_with_cancellation(location, cache_dir, None)
    }

    /// Like [`Self::load`], but a cancelled download interrupts curl and
    /// returns an error even when a stale index is available.
    pub fn load_with_cancellation(
        location: &str,
        cache_dir: Option<&Path>,
        cancelled: Option<&AtomicBool>,
    ) -> Result<Self, ModuleManifestError> {
        let fail = |message: String| ModuleManifestError::Validation(message);
        let check = || {
            if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                Err(fail("package operation cancelled".into()))
            } else {
                Ok(())
            }
        };
        check()?;
        let local = location
            .strip_prefix("http://")
            .and_then(|rest| rest.split(['/', ':']).next())
            .is_some_and(|host| host == "localhost" || host == "127.0.0.1");
        if !location.starts_with("https://") && !local {
            if location.contains("://") {
                return Err(fail(format!(
                    "registry '{location}' must be an https:// URL or a file"
                )));
            }
            let input =
                read_index(Path::new(location)).map_err(|source| ModuleManifestError::Io {
                    path: PathBuf::from(location),
                    source,
                })?;
            return Ok(Self {
                location: location.into(),
                index: RegistryIndex::from_json(&input)?,
                stale: None,
            });
        }
        let cached = cache_dir.map(|directory| {
            directory.join(format!("{:x}.json", Sha256::digest(location.as_bytes())))
        });
        let downloaded = download(location, if local { "=http" } else { "=https" }, cancelled)
            .and_then(|input| Ok((RegistryIndex::from_json(&input)?, input)));
        check()?;
        match downloaded {
            Ok((index, input)) => {
                if let Some(path) = cached
                    && let Err(error) =
                        super::profile::atomic_write_unlocked(&path, input.as_bytes())
                {
                    tracing::warn!("could not cache the registry index: {error}");
                }
                Ok(Self {
                    location: location.into(),
                    index,
                    stale: None,
                })
            }
            Err(error) => {
                let copy = cached
                    .and_then(|path| read_index(&path).ok())
                    .and_then(|input| RegistryIndex::from_json(&input).ok())
                    .ok_or_else(|| fail(error.to_string()))?;
                Ok(Self {
                    location: location.into(),
                    index: copy,
                    stale: Some(error.to_string()),
                })
            }
        }
    }
}

/// `~/.cache/mesh/registry`, honouring `XDG_CACHE_HOME`.
pub fn registry_cache_dir() -> Option<PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cache")))?;
    Some(cache.join("mesh/registry"))
}

fn read_index(path: &Path) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind, Read};
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() > MAX_INDEX_BYTES {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "registry must be a regular file of at most 64 MiB",
        ));
    }
    let mut input = String::new();
    std::fs::File::open(path)?
        .take(MAX_INDEX_BYTES + 1)
        .read_to_string(&mut input)?;
    if input.len() as u64 > MAX_INDEX_BYTES {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "registry exceeds 64 MiB",
        ));
    }
    Ok(input)
}

fn download(
    url: &str,
    protocols: &str,
    cancelled: Option<&AtomicBool>,
) -> Result<String, ModuleManifestError> {
    let fail = |message: String| ModuleManifestError::Validation(message);
    let mut curl = std::process::Command::new("curl");
    curl.args([
        "--disable",
        "--globoff",
        "--fail",
        "--silent",
        "--show-error",
    ])
    .args((protocols == "=https").then_some("--location"))
    .args(["--proto", protocols, "--proto-redir", protocols])
    .args(["--connect-timeout", "10", "--max-time", "60"])
    .args(["--max-filesize", &MAX_INDEX_BYTES.to_string()])
    .args(["--compressed", "--url", url]);
    let output = super::fetch::output(&mut curl, cancelled, MAX_INDEX_BYTES as usize)
        .map_err(|error| fail(format!("cannot run curl to read the registry: {error}")))?;
    if !output.status.success() {
        return Err(fail(format!(
            "cannot read the registry {url}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    if output.stdout.len() as u64 > MAX_INDEX_BYTES {
        return Err(fail("registry exceeds 64 MiB".into()));
    }
    String::from_utf8(output.stdout)
        .map_err(|_| fail(format!("the registry {url} is not UTF-8 text")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updated_roots_resolve_one_shared_dependency_or_refuse() {
        let mut registry = index(serde_json::json!({
            "@me/a":{"versions":{"2.0.0":{"dependencies":{"@me/common":"^1"}}}},
            "@me/b":{"versions":{"2.0.0":{"dependencies":{"@me/common":"<1.5"}}}},
            "@me/common":{"versions":{"1.0.0":{},"1.6.0":{}}}
        }));
        let pins = BTreeMap::from([
            ("@me/a".to_string(), "2.0.0".to_string()),
            ("@me/b".to_string(), "2.0.0".to_string()),
        ]);
        let steps = registry
            .plan_update_dependencies("index", &pins, &[])
            .unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].module_id, "@me/common");
        assert_eq!(steps[0].version, "1.0.0");
        registry
            .packages
            .get_mut("@me/common")
            .unwrap()
            .versions
            .remove("1.0.0");
        assert!(
            registry
                .plan_update_dependencies("index", &pins, &[])
                .is_err()
        );
        assert!(parse_registry_request("xme/a@1").is_err());
    }

    fn index(packages: serde_json::Value) -> RegistryIndex {
        let mut packages = packages;
        for package in packages.as_object_mut().unwrap().values_mut() {
            let versions = package["versions"].as_object_mut().unwrap();
            for version in versions.values_mut() {
                version["revision"] = "abc".into();
                version["digest"] = "sha256:00".into();
            }
            let latest = versions.keys().next_back().unwrap().clone();
            package["latest"] = latest.into();
            package["repository"] = "https://example.org/r".into();
            if package.get("kind").is_none() {
                package["kind"] = "library".into();
            }
        }
        RegistryIndex::from_json(
            &serde_json::json!({"schemaVersion": 1, "packages": packages}).to_string(),
        )
        .unwrap()
    }

    fn installed(name: &str, version: &str) -> ModuleManifest {
        ModuleManifest::from_json_str(
            &serde_json::json!({"name": name, "version": version,
                "mesh": {"apiVersion": "0.1", "kind": "library"}})
            .to_string(),
        )
        .unwrap()
    }

    fn versions(plan: &RegistryPlan) -> Vec<String> {
        plan.steps
            .iter()
            .map(|step| format!("{}@{}", step.module_id, step.version))
            .collect()
    }

    #[test]
    fn requests_name_a_module_and_an_optional_range() {
        assert_eq!(
            parse_registry_request("@a/b@^1.2").unwrap(),
            ("@a/b".into(), Some("^1.2".into()))
        );
        assert_eq!(
            parse_registry_request("@a/b").unwrap(),
            ("@a/b".into(), None)
        );
        for bad in ["a/b", "@a/../b", "@a/b@latest", "@a", ""] {
            assert!(parse_registry_request(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_plan_brings_missing_dependencies_and_keeps_installed_ones() {
        let index = index(serde_json::json!({
            "@a/desk": {"versions": {"1.0.0": {"dependencies": {"@a/bar": "^1", "@a/kit": "*"}}}},
            "@a/bar": {"versions": {"1.0.0": {}, "1.10.0": {}, "1.9.0": {}, "2.0.0": {}}},
            "@a/kit": {"versions": {"3.0.0": {}}},
        }));
        let plan = index
            .plan_install("x", "@a/desk", &[installed("@a/kit", "1.0.0")])
            .unwrap();
        assert_eq!(versions(&plan), ["@a/bar@1.10.0", "@a/desk@1.0.0"]);
    }

    #[test]
    fn a_later_requirement_can_lower_an_earlier_choice() {
        let index = index(serde_json::json!({
            "@a/desk": {"versions": {"1.0.0": {"dependencies": {"@a/bar": "*", "@a/old": "*"}}}},
            "@a/bar": {"versions": {"1.0.0": {}, "2.0.0": {"dependencies": {"@a/extra": "*"}}}},
            "@a/old": {"versions": {"1.0.0": {"dependencies": {"@a/bar": "^1"}}}},
            "@a/extra": {"versions": {"1.0.0": {}}},
        }));
        let plan = index.plan_install("x", "@a/desk", &[]).unwrap();
        assert_eq!(
            versions(&plan),
            ["@a/bar@1.0.0", "@a/old@1.0.0", "@a/desk@1.0.0"]
        );
    }

    #[test]
    fn a_dependency_cycle_is_planned_once() {
        let index = index(serde_json::json!({
            "@a/one": {"versions": {"1.0.0": {"dependencies": {"@a/two": "*"}}}},
            "@a/two": {"versions": {"1.0.0": {"dependencies": {"@a/one": "*"}}}},
        }));
        let plan = index.plan_install("x", "@a/one", &[]).unwrap();
        assert_eq!(versions(&plan), ["@a/two@1.0.0", "@a/one@1.0.0"]);
    }

    #[test]
    fn unmet_requirements_say_what_to_do() {
        let index = index(serde_json::json!({
            "@a/desk": {"versions": {"1.0.0": {"dependencies": {"@mesh/material": ">=2"}}}},
            "@a/gone": {"versions": {"1.0.0": {"dependencies": {"@a/nowhere": "*"}}}},
            "@a/bar": {"versions": {"1.0.0": {}}},
        }));
        for (request, present, message) in [
            (
                "@a/desk",
                vec![installed("@mesh/material", "1.0.0")],
                "update MESH",
            ),
            ("@a/desk", vec![], "comes with MESH"),
            (
                "@a/gone",
                vec![],
                "@a/nowhere is not in the registry (@a/gone needs *)",
            ),
            ("@a/bar@^2", vec![], "published: 1.0.0"),
            (
                "@a/bar",
                vec![installed("@a/bar", "1.0.0")],
                "already installed",
            ),
        ] {
            let error = index
                .plan_install("x", request, &present)
                .unwrap_err()
                .to_string();
            assert!(error.contains(message), "{error}");
        }
    }

    #[test]
    fn a_missing_provider_is_reported_with_candidates() {
        let index = index(serde_json::json!({
            "@a/mixer": {"versions": {"1.0.0": {"interfaces": {"acme.sound": "*", "mesh.settings": "*"}}}},
            "@a/pulse": {"implements": {"acme.sound": "1.0"}, "versions": {"1.0.0": {}}},
        }));
        let plan = index.plan_install("x", "@a/mixer", &[]).unwrap();
        assert_eq!(
            plan.missing_interfaces,
            BTreeMap::from([("acme.sound".into(), vec!["@a/pulse".into()])])
        );
    }

    #[test]
    fn repositories_are_public_https_urls() {
        validate_repository_url("https://github.com/alice/shell").unwrap();
        validate_listed_repository("/tmp/index.json", "/tmp/modules").unwrap();
        assert!(validate_listed_repository("https://example.org/i", "/tmp/modules").is_err());
        for bad in [
            "http://example.org/r",
            "ssh://git@example.org/r",
            "ext::sh -c x",
            "--upload-pack=x",
            "https://user:secret@example.org/r",
            "https://",
        ] {
            assert!(validate_repository_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_newer_index_schema_asks_for_an_update() {
        let error = RegistryIndex::from_json(r#"{"schemaVersion":2,"packages":[]}"#).unwrap_err();
        assert!(error.to_string().contains("update MESH"));
    }

    #[test]
    fn a_composition_needs_what_it_mounts_and_binds() {
        let manifest = ModuleManifest::from_json_str(
            r#"{"name":"@a/desk","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"composition",
              "extends":"@a/base",
              "uses":{"modules":{"@a/bar":"^1"}},
              "compose":{"roots":{"@a/bar#main":{"module":"@a/bar"},"@a/dock#main":{"module":"@a/dock"}},
                "providers":{"mesh.audio":"@a/audio"},"backgroundServices":["@a/walls"],
                "resources":{"theme":"@a/ink","icons":["@a/icons"]}}}}"#,
        )
        .unwrap();
        let required = required_modules(&manifest);
        assert_eq!(required["@a/bar"], "^1");
        assert_eq!(
            required.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "@a/audio", "@a/bar", "@a/base", "@a/dock", "@a/icons", "@a/ink", "@a/walls"
            ]
        );
    }

    #[test]
    fn search_ranks_names_over_descriptions() {
        let index = index(serde_json::json!({
            "@a/luna": {"kind": "theme", "description": "Blue bars", "versions": {"1.0.0": {}}},
            "@a/hill": {"kind": "ui", "description": "A luna backdrop", "versions": {"1.0.0": {}}},
        }));
        let ids = |found: Vec<(&str, &RegistryPackage)>| {
            found
                .iter()
                .map(|(id, _)| id.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(index.search("LUNA", None)), ["@a/luna", "@a/hill"]);
        assert_eq!(ids(index.search("luna", Some(ModuleKind::Ui))), ["@a/hill"]);
        assert!(index.search("luna green", None).is_empty());
    }
}
