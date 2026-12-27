use super::HarnessError;
use mesh_core_module::package::{
    InstalledModuleGraph, MeshLock, ModuleManifestError as Error, RootModuleGraphManifest,
    ShellProfile, contained_path, load_installed_module_graph_for_profile, module_source_files,
    module_store_dir, module_tree_digest, resolve_contained_module_file,
};
use std::fs;
use std::path::Path;

/// Relocating the graph preserves the original distribution by relative path.
/// The installation directory, however, must stay inside the private config.
/// Resolve managed packages through their active objects and keep the lock
/// with them so the private shell applies the same provenance policy.
pub(super) fn stage_installs(
    graph_path: &Path,
    config: &Path,
    document: &serde_json::Value,
) -> Result<Option<InstalledModuleGraph>, HarnessError> {
    if document["mesh"]["installDir"].is_null() {
        return Ok(None);
    }
    stage(graph_path, config)
        .map_err(|error| HarnessError::Setup(format!("staging installed modules: {error}")))
}

fn stage(graph_path: &Path, config: &Path) -> Result<Option<InstalledModuleGraph>, Error> {
    let root = RootModuleGraphManifest::from_path(graph_path)?;
    let source = graph_path
        .parent()
        .ok_or_else(|| Error::Validation("missing graph directory".into()))?;
    let lock_path = source.join("mesh.lock");
    let active = module_store_dir(source).join("active-generation");
    let tree = root.writable_modules_dir(source);
    if !tree.try_exists().map_err(io_error(&tree))?
        && !lock_path.try_exists().map_err(io_error(&lock_path))?
        && !active.try_exists().map_err(io_error(&active))?
        && root.read_only_roots.is_empty()
    {
        return Ok(None);
    }

    // Remounts reuse the same private snapshot and scoped storage.
    let previous = config.join("module.json");
    if previous.try_exists().map_err(io_error(&previous))? {
        return load_installed_module_graph_for_profile(&previous, &ShellProfile::new()).map(Some);
    }
    let lock = lock_path
        .try_exists()
        .map_err(io_error(&lock_path))?
        .then(|| MeshLock::from_path(&lock_path))
        .transpose()?;
    let inventory = load_installed_module_graph_for_profile(graph_path, &ShellProfile::new())?;
    for module in inventory.modules() {
        if inventory.read_only_source(&module.id).is_some() {
            continue;
        }
        let source = module.manifest_path.parent().ok_or_else(|| {
            Error::Validation(format!("missing module directory for {}", module.id))
        })?;
        let destination = root.package_destination(config, &module.id)?;
        let digest = match lock.as_ref().and_then(|lock| lock.modules.get(&module.id)) {
            Some(entry) => entry.digest.clone(),
            None => module_tree_digest(source)?,
        };
        copy_tree(source, &destination)?;
        if module_tree_digest(&destination)? != digest {
            return Err(Error::Validation(format!(
                "{} does not match the reviewed source. Check the package with mesh-shell lock verify",
                module.id
            )));
        }
    }
    if let Some(lock) = lock {
        lock.save_exact(&config.join("mesh.lock"))?;
    }
    Ok(Some(inventory))
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_owned(),
        source,
    }
}

/// Redirect the exact installed source to its private copy. An unrelated
/// directory declaring the same ID must still fail the mount identity check.
pub(super) fn private_source(
    inventory: &InstalledModuleGraph,
    config: &Path,
    module_id: &str,
    requested: &Path,
) -> Option<std::path::PathBuf> {
    if inventory.read_only_source(module_id).is_some() {
        return None;
    }
    let original = inventory.module(module_id)?.manifest_path.parent()?;
    if original.canonicalize().ok()? != requested.canonicalize().ok()? {
        return None;
    }
    let root = RootModuleGraphManifest::from_path(&config.join("module.json")).ok()?;
    root.package_destination(config, module_id).ok()
}

fn copy_tree(source: &Path, destination: &Path) -> Result<(), Error> {
    let files = module_source_files(source)?;
    let parent = destination
        .parent()
        .ok_or_else(|| Error::Validation("invalid module destination".into()))?;
    fs::create_dir_all(parent).map_err(io_error(parent))?;
    fs::create_dir(destination).map_err(io_error(destination))?;
    for relative in files {
        let path = resolve_contained_module_file(source, &relative, "installed module file")?;
        let target = contained_path(destination, &relative, "private module file")?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(io_error(parent))?;
        }
        fs::copy(path, &target).map_err(io_error(&target))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::harness::profiles::ProfileSandbox;
    use mesh_core_module::package::{
        InstallApproval, PackageOperation, PackageOwner, PackageTransaction,
    };
    use serde_json::json;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn module(folder: &Path, id: &str) {
        fs::create_dir_all(folder).unwrap();
        fs::write(
            folder.join("module.json"),
            json!({
                "name":id, "version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"library"}
            })
            .to_string(),
        )
        .unwrap();
        fs::write(folder.join("source"), "published").unwrap();
    }

    fn release_private_store(dir: &Path) {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                release_private_store(&entry.path());
            }
        }
    }

    #[test]
    fn install_dir_harness_copies_active_objects_and_reuses_the_reviewed_inventory() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config");
        fs::create_dir_all(config.join("profiles")).unwrap();
        let graph = config.join("module.json");
        let document = json!({"mesh":{"modulesDir":"../modules","installDir":"managed"}});
        fs::write(&graph, document.to_string()).unwrap();
        module(&temp.path().join("modules/library/base"), "@mesh/base");
        let source = temp.path().join("source");
        module(&source, "@me/tool");
        let mut tx =
            PackageTransaction::begin(&config, PackageOwner::Cli, PackageOperation::Install)
                .unwrap();
        tx.install_package(
            &graph,
            source.to_str().unwrap(),
            None,
            true,
            InstallApproval::default(),
        )
        .unwrap();
        tx.commit().unwrap();
        let editable = config.join("managed/me/tool/source");
        fs::write(&editable, "unreviewed").unwrap();
        let folder = config.join("managed/home/local");
        module(&folder, "@me/local");
        fs::create_dir(folder.join(".git")).unwrap();
        fs::write(folder.join(".git/config"), "private").unwrap();
        let sandbox = ProfileSandbox::prepare(&graph).unwrap();
        let private = &sandbox.sandbox_config;
        let inventory =
            load_installed_module_graph_for_profile(&graph, &ShellProfile::new()).unwrap();
        let original = inventory
            .module("@me/tool")
            .unwrap()
            .manifest_path
            .parent()
            .unwrap();
        assert_eq!(
            private_source(&inventory, private, "@me/tool", original),
            Some(private.join("managed/me/tool"))
        );
        assert!(private_source(&inventory, private, "@me/tool", &source).is_none());
        assert!(
            private_source(&inventory, private, "@me/tool", editable.parent().unwrap()).is_none()
        );
        assert_eq!(
            fs::read_to_string(private.join("managed/me/tool/source")).unwrap(),
            "published"
        );
        assert_eq!(fs::read_to_string(&editable).unwrap(), "unreviewed");
        assert!(private.join("managed/me/local/source").is_file());
        assert!(!private.join("managed/me/local/.git").exists());
        assert!(!private.join("managed/mesh/base").exists());
        let lock = MeshLock::from_path(&private.join("mesh.lock")).unwrap();
        assert_eq!(lock.modules.len(), 1);
        assert!(lock.modules.contains_key("@me/tool"));
        fs::write(folder.join("source"), "later").unwrap();
        let remount = stage_installs(&graph, private, &document).unwrap().unwrap();
        assert!(remount.read_only_source("@mesh/base").unwrap().primary);
        assert!(remount.module("@me/tool").is_some());
        assert_eq!(
            fs::read_to_string(private.join("managed/me/local/source")).unwrap(),
            "published"
        );
        release_private_store(&config.join(".mesh-store"));
    }

    #[test]
    fn install_dir_harness_never_follows_indirect_source_files() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("module");
        module(&source, "@me/tool");
        symlink(source.join("source"), source.join("indirect")).unwrap();
        let target = temp.path().join("out");
        assert!(copy_tree(&source, &target).is_err());
        assert!(!target.exists());
    }
}
