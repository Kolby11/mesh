//! File exchange for profile deltas. Only installed modules participate in
//! resolution. A document carries no package sources, approvals or signatures.

mod preferences;
mod requirements;
mod scaffold;

pub use scaffold::bundle_profile;

use super::{ProfilePaths, ShellProfile, validate_profile_id, write_atomically};
use crate::package::{
    InstalledModuleGraph, MeshLock, ModuleManifestError as Error, RootModuleGraphManifest,
    load_installed_module_graph_for_profile, module_store_dir, validate_no_symlink_path,
    validate_regular_file,
};
use requirements::Requirements;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

const FORMAT: &str = "mesh.profile";
const VERSION: u32 = 1;
const FILE_LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    format: String,
    version: u32,
    id: String,
    profile: ShellProfile,
    requires: Requirements,
}

/// Summary of the portable document and its destination profile name.
#[derive(Debug, PartialEq, Eq)]
pub struct ProfileTransfer {
    pub id: String,
    pub modules: usize,
    pub bundles: usize,
    pub omitted_local_preferences: bool,
}

impl Document {
    fn summary(&self, omitted_local_preferences: bool) -> ProfileTransfer {
        ProfileTransfer {
            id: self.id.clone(),
            modules: self.requires.modules.len(),
            bundles: self.requires.bundles.len(),
            omitted_local_preferences,
        }
    }

    fn read(path: &Path) -> Result<Self, Error> {
        validate_regular_file(path, "portable profile")?;
        let mut bytes = Vec::new();
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .and_then(|file| file.take(FILE_LIMIT + 1).read_to_end(&mut bytes))
            .map_err(|source| Error::Io {
                path: path.into(),
                source,
            })?;
        check_size(&bytes)?;
        let document: Self = serde_json::from_slice(&bytes).map_err(|source| Error::Json {
            path: path.into(),
            source,
        })?;
        if document.format != FORMAT || document.version != VERSION {
            return Err(Error::Validation(
                "unsupported portable profile format or version".into(),
            ));
        }
        validate_profile_id(&document.id)?;
        Ok(document)
    }
}

fn check_size(bytes: &[u8]) -> Result<(), Error> {
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(Error::Validation(
            "portable profiles may not exceed 2 MiB".into(),
        ));
    }
    Ok(())
}

fn ensure_new(path: &Path) -> Result<(), Error> {
    validate_no_symlink_path(path, "profile destination")?;
    match fs::symlink_metadata(path) {
        Ok(_) => Err(Error::Validation(format!(
            "{} already exists. Choose a new name.",
            path.display()
        ))),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(Error::Io {
            path: path.into(),
            source,
        }),
    }
}

fn export_destination(paths: &ProfilePaths, root: &Path, destination: &Path) -> Result<(), Error> {
    ensure_new(destination)?;
    let root = RootModuleGraphManifest::from_path(root)?;
    let parent = destination
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = fs::canonicalize(parent).map_err(|source| Error::Io {
        path: parent.into(),
        source,
    })?;
    let config = fs::canonicalize(&paths.config_dir).map_err(|source| Error::Io {
        path: paths.config_dir.clone(),
        source,
    })?;
    if parent.starts_with(config.join("profiles"))
        || (parent == config
            && matches!(
                destination.file_name().and_then(|name| name.to_str()),
                Some("active-profile" | "module.json" | "mesh.lock" | "settings.json")
            ))
    {
        return Err(Error::Validation(
            "choose an export file outside the installed profile files and control-plane records"
                .into(),
        ));
    }
    let directory = parent.join(
        destination
            .file_name()
            .ok_or_else(|| Error::Validation("choose a new destination".into()))?,
    );
    let modules = config.join(&root.modules_dir);
    let under_modules = match fs::canonicalize(&modules) {
        Ok(modules) => directory.starts_with(modules),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            modules.file_name() == directory.file_name()
                && modules
                    .parent()
                    .is_some_and(|p| fs::canonicalize(p).is_ok_and(|base| base == parent))
        }
        Err(error) => {
            return Err(Error::Io {
                path: modules,
                source: error,
            });
        }
    };
    let touches_install = root.install_dir.is_some() && {
        let install = root.writable_modules_dir(&config);
        directory.starts_with(&install) || install.starts_with(&directory)
    };
    if under_modules
        || touches_install
        || crate::package::distribution::package_workspace(&config, &directory)
        || root
            .read_only_roots
            .iter()
            .any(|dir| directory.starts_with(dir))
        || directory.starts_with(module_store_dir(&config))
        || directory.starts_with(config.join("lock-history"))
    {
        return Err(Error::Validation(
            "choose a destination outside the installed module trees and package store".into(),
        ));
    }
    Ok(())
}

fn project(
    root: &Path,
    profile: &mut ShellProfile,
    requested: Option<&Requirements>,
    lock: &MeshLock,
) -> Result<(InstalledModuleGraph, bool), Error> {
    profile.normalize_sparse_roots();
    profile.validate()?;
    let mut omitted = preferences::filter_placements(profile)?;
    let settings = std::mem::take(&mut profile.settings);
    // Inspect only the composition and placement graph until we have the
    // target machine's own schemas for the incoming preferences.
    let graph = match load_installed_module_graph_for_profile(root, profile) {
        Ok(graph) => graph,
        Err(error) => {
            if let Some(requested) = requested
                && let Ok(installed) =
                    load_installed_module_graph_for_profile(root, &ShellProfile::new())
            {
                requested.check(&installed, lock)?;
            }
            return Err(error);
        }
    };
    if let Some(requested) = requested {
        requested.check(&graph, lock)?;
    }
    profile.settings = preferences::portable_settings(&graph, &settings);
    omitted |= profile.settings != settings;
    profile.validate()?;
    Ok((graph, omitted))
}

/// Write a portable profile to a new regular file in an existing directory.
/// The installed profile, active selection and package lock stay intact.
pub fn export_portable_profile(
    root: &Path,
    id: &str,
    destination: &Path,
) -> Result<ProfileTransfer, Error> {
    validate_regular_file(root, "root module graph")?;
    let paths = ProfilePaths::from_root_graph(root)?;
    let _guard = paths.acquire_control_plane_lock()?;
    export_destination(&paths, root, destination)?;
    let mut profile = paths.load(id)?;
    profile.revision = 0;
    let lock = MeshLock::load_or_default(&paths.config_dir.join("mesh.lock"))?;
    let (graph, omitted) = project(root, &mut profile, None, &lock)?;
    let document = Document {
        format: FORMAT.into(),
        version: VERSION,
        id: id.into(),
        requires: Requirements::for_profile(&profile, &graph, &lock)?,
        profile,
    };
    let mut bytes = serde_json::to_vec_pretty(&document).map_err(|source| Error::Json {
        path: destination.into(),
        source,
    })?;
    bytes.push(b'\n');
    check_size(&bytes)?;
    write_atomically(destination, &bytes, false)?;
    Ok(document.summary(omitted))
}

/// Validate a portable profile against local requirements. With dry_run
/// disabled, create it at revision one without changing the active pointer.
/// An existing profile is never replaced, even at revision zero.
pub fn import_portable_profile(
    root: &Path,
    source: &Path,
    name: Option<&str>,
    dry_run: bool,
) -> Result<ProfileTransfer, Error> {
    validate_regular_file(root, "root module graph")?;
    let paths = ProfilePaths::from_root_graph(root)?;
    let mut document = Document::read(source)?;
    if let Some(name) = name {
        document.id = name.into();
    }
    let destination = paths.profile_path(&document.id)?;
    let _guard = (!dry_run)
        .then(|| paths.acquire_control_plane_lock())
        .transpose()?;
    ensure_new(&destination)?;
    if paths.active_profile_id()?.as_deref() == Some(&document.id) {
        return Err(Error::Validation(
            "this name is already selected by the active profile pointer. Choose another with --as.".into(),
        ));
    }
    let lock = MeshLock::load_or_default(&paths.config_dir.join("mesh.lock"))?;
    let (graph, omitted) = project(root, &mut document.profile, Some(&document.requires), &lock)?;
    if omitted || document.profile.revision != 0 {
        return Err(Error::Validation(
            "this document contains local or unsupported preferences. Re-export it from the original profile.".into(),
        ));
    }
    // Requirements in the file are only claims. Verify the actual closure
    // even when a sender has omitted an entry or a local version adds edges.
    let resolved = Requirements::for_profile(&document.profile, &graph, &lock)?;
    if let Some(module) = requirements::direct_references(&document.profile, &graph)
        .into_iter()
        .find(|module| {
            resolved.modules.contains_key(module) && !document.requires.modules.contains_key(module)
        })
    {
        return Err(Error::Validation(format!(
            "the profile omits a requirement for {module}. Ask for a fresh export."
        )));
    }
    if !dry_run {
        document.profile.revision = 1;
        let mut bytes =
            serde_json::to_vec_pretty(&document.profile).map_err(|source| Error::Json {
                path: destination.clone(),
                source,
            })?;
        bytes.push(b'\n');
        write_atomically(&destination, &bytes, false)?;
    }
    Ok(document.summary(false))
}

#[cfg(test)]
mod tests;
