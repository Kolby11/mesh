//! Optional package-manager roots are an input to graph resolution. They
//! never participate in writable inventory or content-store transactions.

use super::{
    InstalledModuleEntry, InstalledModuleGraph, LoadedModuleManifest, LockedBundle, MeshLock,
    ModuleId, ModuleManifestError as Error, RootModuleGraphManifest, RuntimeHold,
    RuntimeIncompatibility, StagedBundle, check_installable_module_id, contained_path,
    module_store_dir,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

/// Provenance of a module or bundle outside the writable package tree.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ReadOnlySource {
    /// Validated search root from the user's module graph.
    pub root: PathBuf,
    /// The graph's own modulesDir when package writes go to installDir.
    pub primary: bool,
    /// Distribution name for a bundle and all of its declared members.
    pub bundle: Option<String>,
}

#[derive(Default, Debug, serde::Serialize)]
pub(super) struct ReadOnlyInventory {
    pub(super) sources: BTreeMap<String, ReadOnlySource>,
    pub(super) bundles: BTreeMap<String, LockedBundle>,
}

/// Keep the author's modules out of the package journal and generations.
/// Only this original modulesDir can supply unlocked modules in core scope.
pub(super) struct PrimaryInventory {
    pub source: ReadOnlySource,
    primary: BTreeSet<String>,
    writable: BTreeSet<String>,
}

impl PrimaryInventory {
    pub fn new(path: &Path, lock: &MeshLock) -> Result<Self, Error> {
        let root = path.canonicalize().map_err(|source| Error::Io {
            path: path.into(),
            source,
        })?;
        let mut writable = BTreeSet::new();
        for id in lock.modules.keys().chain(lock.bundles.keys()) {
            check_installable_module_id(id).map_err(Error::Validation)?;
            writable.insert(id.clone());
        }
        Ok(Self {
            source: ReadOnlySource {
                root,
                primary: true,
                bundle: None,
            },
            primary: BTreeSet::new(),
            writable,
        })
    }

    pub fn claim(&mut self, id: &str, primary: bool) -> Result<(), Error> {
        ModuleId::parse(id)?;
        if !primary {
            check_installable_module_id(id).map_err(Error::Validation)?;
        }
        if (primary && self.writable.contains(id)) || (!primary && self.primary.contains(id)) {
            return Err(Error::Validation(format!(
                "duplicate_module: {id} appears in both modulesDir and the writable package inventory"
            )));
        }
        if primary {
            if !self.primary.insert(id.to_owned()) {
                return Err(Error::Validation(format!(
                    "duplicate_module: {id} appears twice in modulesDir"
                )));
            }
        } else {
            self.writable.insert(id.to_owned());
        }
        Ok(())
    }

    pub fn register(self, inventory: &mut ReadOnlyInventory) {
        inventory
            .sources
            .extend(self.primary.into_iter().map(|id| (id, self.source.clone())));
    }
}

fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

pub(super) fn package_workspace(config: &Path, directory: &Path) -> bool {
    directory
        .strip_prefix(config)
        .ok()
        .and_then(|path| path.components().next())
        .is_some_and(|name| name.as_os_str().as_encoded_bytes().starts_with(b".mesh-"))
}

pub(super) fn validate_roots(roots: &[PathBuf]) -> Result<(), Error> {
    for (index, root) in roots.iter().enumerate() {
        if !root.is_absolute()
            || root.parent().is_none()
            || root
                .components()
                .any(|component| component == Component::ParentDir)
            || root.as_os_str().as_encoded_bytes().contains(&0)
        {
            return Err(Error::Validation(format!(
                "mesh.readOnlyRoots[{index}] must be an absolute directory below / without '..': {}",
                root.display()
            )));
        }
        if let Some(other) = roots[..index].iter().find(|other| overlap(root, other)) {
            return Err(Error::Validation(format!(
                "overlapping mesh.readOnlyRoots: {} and {}",
                other.display(),
                root.display()
            )));
        }
    }
    Ok(())
}

pub(super) fn validate_locations(
    root: &RootModuleGraphManifest,
    config_dir: &Path,
) -> Result<(), Error> {
    if root.read_only_roots.is_empty() && root.install_dir.is_none() {
        return Ok(());
    }
    let config_dir = if config_dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        config_dir
    };
    let config_dir = config_dir.canonicalize().map_err(|source| Error::Io {
        path: config_dir.into(),
        source,
    })?;
    let requested = config_dir.join(&root.modules_dir);
    super::paths::validate_no_symlink_path(&requested, "modulesDir")?;
    let mut modules = config_dir.clone();
    for component in Path::new(&root.modules_dir).components() {
        match component {
            Component::Normal(name) => modules.push(name),
            Component::ParentDir => {
                modules.pop();
            }
            _ => {}
        }
    }
    // The raw path check stops at the first missing directory. A later
    // parent component can still lead to an existing symlink.
    if requested != modules {
        super::paths::validate_no_symlink_path(&modules, "modulesDir")?;
    }
    let mut protected = vec![
        module_store_dir(&config_dir),
        config_dir.join("profiles"),
        config_dir.join("lock-history"),
    ];
    if let Some(directory) = &root.install_dir {
        let target = contained_path(&config_dir, directory, "mesh.installDir")?;
        if !requested.is_dir() || !modules.is_dir() {
            return Err(Error::Validation(
                "mesh.modulesDir must exist when using mesh.installDir".into(),
            ));
        }
        if target.exists() && !target.is_dir() {
            return Err(Error::Validation(
                "mesh.installDir must be a directory".into(),
            ));
        }
        if package_workspace(&config_dir, &modules)
            || protected.iter().any(|area| overlap(&modules, area))
        {
            return Err(Error::Validation(
                "mesh.modulesDir overlaps package state".into(),
            ));
        }
        if overlap(&target, &modules) || protected.iter().any(|area| overlap(&target, area)) {
            return Err(Error::Validation(
                "mesh.installDir overlaps the distribution or package state".into(),
            ));
        }
        protected.push(target);
    }
    protected.push(modules);
    for directory in &root.read_only_roots {
        if config_dir.starts_with(directory)
            || package_workspace(&config_dir, directory)
            || protected.iter().any(|area| overlap(directory, area))
        {
            return Err(Error::Validation(format!(
                "mesh.readOnlyRoots entry {} overlaps writable module or package state",
                directory.display()
            )));
        }
        super::paths::validate_no_symlink_path(directory, "mesh.readOnlyRoots")?;
        if !directory.is_dir() {
            return Err(Error::Validation(format!(
                "mesh.readOnlyRoots entry {} must be an existing directory",
                directory.display()
            )));
        }
    }
    Ok(())
}

struct Member {
    directory: PathBuf,
    source: ReadOnlySource,
    expected: Option<String>,
}

impl ReadOnlyInventory {
    fn claim(
        &mut self,
        id: &str,
        source: &ReadOnlySource,
        writable: &BTreeSet<String>,
    ) -> Result<(), Error> {
        ModuleId::parse(id)?;
        check_installable_module_id(id).map_err(Error::Validation)?;
        if writable.contains(id) {
            return Err(Error::Validation(format!(
                "duplicate_module: {id} appears in writable inventory or lock and read-only root {}",
                source.root.display()
            )));
        }
        if let Some(first) = self.sources.insert(id.to_owned(), source.clone()) {
            return Err(Error::Validation(format!(
                "duplicate_module: {id} appears more than once in read-only roots {} and {}",
                first.root.display(),
                source.root.display()
            )));
        }
        Ok(())
    }

    fn discover(
        &mut self,
        roots: &[PathBuf],
        writable: &BTreeSet<String>,
    ) -> Result<Vec<Member>, Error> {
        let mut members = Vec::new();
        for directory in roots {
            let found = super::installed_graph::discover_distribution_dirs(directory);
            if let Some((path, reason)) = found.skipped.first() {
                return Err(Error::Validation(format!(
                    "read-only module discovery failed at {}: {reason}",
                    path.display()
                )));
            }
            for path in found.dirs {
                let mut source = ReadOnlySource {
                    root: directory.clone(),
                    primary: false,
                    bundle: None,
                };
                if !path
                    .join("bundle.json")
                    .try_exists()
                    .map_err(|source| Error::Io {
                        path: path.clone(),
                        source,
                    })?
                {
                    members.push(Member {
                        directory: path,
                        source,
                        expected: None,
                    });
                    continue;
                }
                let bundle = StagedBundle::from_directory(&path)?.ok_or_else(|| {
                    Error::Validation(format!(
                        "bundle descriptor disappeared from {}",
                        path.display()
                    ))
                })?;
                source.bundle = Some(bundle.name.clone());
                if !bundle.locked.members.contains_key(&bundle.name) {
                    self.claim(&bundle.name, &source, writable)?;
                }
                for (id, relative) in &bundle.locked.members {
                    self.claim(id, &source, writable)?;
                    members.push(Member {
                        directory: contained_path(&path, relative, "bundle member")?,
                        source: source.clone(),
                        expected: Some(id.clone()),
                    });
                }
                self.bundles.insert(bundle.name, bundle.locked);
            }
        }
        Ok(members)
    }

    pub(super) fn load(
        root: &mut RootModuleGraphManifest,
        mut writable: BTreeSet<String>,
        lock: &MeshLock,
        previous: Option<&InstalledModuleGraph>,
        modules: &mut Vec<LoadedModuleManifest>,
        incompatible: &mut Vec<RuntimeIncompatibility>,
        load_manifests: impl Fn(&[PathBuf]) -> Vec<Result<LoadedModuleManifest, Error>>,
    ) -> Result<Self, Error> {
        let mut inventory = Self::default();
        if root.read_only_roots.is_empty() {
            return Ok(inventory);
        }
        writable.extend(modules.iter().map(|module| module.manifest.name.clone()));
        writable.extend(lock.modules.keys().cloned());
        writable.extend(lock.bundles.keys().cloned());
        writable.extend(incompatible.iter().map(|item| item.module_id.clone()));
        let members = inventory.discover(&root.read_only_roots, &writable)?;
        let paths = members
            .iter()
            .map(|member| member.directory.clone())
            .collect::<Vec<_>>();
        let results = load_manifests(&paths);
        for (member, result) in members.into_iter().zip(results) {
            let (id, loaded) = match result {
                Ok(loaded) => (loaded.manifest.name.clone(), Some(loaded)),
                Err(Error::RuntimeTooOld {
                    module_id,
                    path,
                    required,
                    ..
                }) => {
                    let old = previous.filter(|graph| {
                        graph.read_only_source(&module_id) == Some(&member.source)
                            && graph.module(&module_id).is_some_and(|node| {
                                node.manifest_path.parent() == Some(member.directory.as_path())
                            })
                    });
                    let held = super::installed_graph::held_module_version(old, &module_id);
                    incompatible.push(RuntimeIncompatibility {
                        module_id: module_id.clone(),
                        manifest_path: path,
                        required_revision: required,
                        hold: if held.is_some() {
                            RuntimeHold::Held
                        } else {
                            RuntimeHold::Excluded
                        },
                    });
                    (module_id, held)
                }
                Err(error) => {
                    return Err(Error::Validation(format!(
                        "read-only module {} could not be loaded: {error}",
                        member.directory.display()
                    )));
                }
            };
            if let Some(expected) = member.expected {
                if expected != id {
                    return Err(Error::Validation(format!(
                        "read-only bundle member {expected} changed to {id} during discovery"
                    )));
                }
            } else {
                inventory.claim(&id, &member.source, &writable)?;
            }
            let Some(loaded) = loaded else {
                continue;
            };
            let entry = InstalledModuleEntry {
                kind: loaded.manifest.mesh.kind,
                path: ModuleId::parse(&id)?.relative_path().to_owned(),
                enabled: !root.disabled.contains(&id),
            };
            root.modules.insert(id, entry);
            modules.push(loaded);
        }
        for (name, bundle) in &inventory.bundles {
            bundle.check_requirements(name, |id| {
                modules
                    .iter()
                    .find(|module| module.manifest.name == id)
                    .map(|module| module.manifest.version.as_str())
            })?;
        }
        Ok(inventory)
    }

    pub(super) fn check_bundles(
        &self,
        policy: &super::TrustPolicy,
        failures: &mut BTreeMap<String, String>,
    ) {
        for (name, bundle) in &self.bundles {
            if let Err(error) = bundle.check_trust(name, policy, false) {
                for member in bundle.members.keys() {
                    failures.insert(member.clone(), format!("read-only bundle {name}: {error}"));
                }
            }
        }
    }
}
