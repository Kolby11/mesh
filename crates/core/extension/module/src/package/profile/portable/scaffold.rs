//! Write a reviewable, local shell source. No package transaction is opened
//! by this command, so the active profile and inventory cannot change.

use super::{
    Error, MeshLock, ProfilePaths, ProfileTransfer, Requirements, ShellProfile, check_size,
    export_destination, project,
    requirements::{composition_references, direct_references},
    write_atomically,
};
use crate::package::{
    EffectiveComposition, ModuleId, ModuleManifest, ProfileRootInstance, RUNTIME_REVISION,
    StagedBundle, apply_layout_preferences, check_installable_module_id,
    composition::resolve_layout,
};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.into(),
        source,
    }
}

// The composition contract reserves shell.layout and shell.theme for users.
// Translate the layout into anchors and let the composition name a theme
// module. A receiving profile supplies its own mode and token preferences.
pub(super) fn design(
    profile: &mut ShellProfile,
    layout: &EffectiveComposition,
) -> Result<bool, Error> {
    let Some(Value::Object(mut shell)) = profile.settings.remove("shell") else {
        return Ok(false);
    };
    let mut omitted = false;
    if let Some(preferences) = shell.remove("layout") {
        let settings = serde_json::from_value(preferences)
            .map_err(|_| Error::Validation("invalid profile layout".into()))?;
        let roots = &layout.layout.roots;
        let (placed, warnings) = apply_layout_preferences(roots.clone(), &settings);
        omitted |= !warnings.is_empty() || roots.is_empty();
        for (original, placed) in roots.iter().zip(placed) {
            if let Some(anchor) = placed.anchor.filter(|_| placed.anchor != original.anchor) {
                let root = profile.roots.entry(original.id.clone()).or_insert_with(|| {
                    ProfileRootInstance {
                        module: layout.spec.roots[&original.id].module.clone(),
                        active: None,
                        ..Default::default()
                    }
                });
                root.surface.get_or_insert_default().anchor = Some(anchor.into());
            }
        }
    }
    if let Some(theme) = shell.remove("theme") {
        if let Some(pin) = theme["active"].as_str() {
            let module = pin.split_once(':').map_or(pin, |(id, _)| id);
            profile.resources.theme = Some(module.to_owned());
        }
        if let Some(context) = theme["context"].as_object() {
            for (key, value) in context {
                if !layout.spec.context.contains_key(key) {
                    profile.context.insert(key.clone(), value.clone());
                }
            }
        }
        omitted |= theme
            .as_object()
            .is_some_and(|theme| theme.keys().any(|key| key != "context"));
    }
    if !shell.is_empty() {
        profile
            .settings
            .insert("shell".into(), Value::Object(shell));
    }
    Ok(omitted)
}

fn encode(document: &Value, path: &Path) -> Result<Vec<u8>, Error> {
    let mut bytes = serde_json::to_vec_pretty(document).map_err(|source| Error::Json {
        path: path.into(),
        source,
    })?;
    bytes.push(b'\n');
    check_size(&bytes)?;
    Ok(bytes)
}

fn write_bundle(directory: &Path, bundle: &Value, module: &Value) -> Result<(), Error> {
    let shell = directory.join("shell");
    let manifest = shell.join("module.json");
    let descriptor = directory.join("bundle.json");
    let payload = encode(module, &manifest)?;
    let description = encode(bundle, &descriptor)?;
    let create = |path: &Path| {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(path)
            .map_err(io(path))
    };
    create(directory)?;
    let mut created = Vec::new();
    let result = (|| {
        create(&shell)?;
        // Write the package descriptor last. A reader cannot see a valid
        // distribution until the sole declared member is fully synced.
        for (path, bytes) in [(&manifest, &payload), (&descriptor, &description)] {
            write_atomically(path, bytes, false)?;
            created.push(path);
        }
        StagedBundle::from_directory(directory)?
            .ok_or_else(|| Error::Validation("the new bundle descriptor is missing".into()))?;
        Ok(())
    })();
    if result.is_err() {
        for file in created.iter().rev() {
            let _ = fs::remove_file(file);
        }
        let _ = fs::remove_dir(shell);
        let _ = fs::remove_dir(directory);
    }
    result
}

/// Create a local bundle containing one composition in a new directory.
/// It extends the source profile's composition and references its modules
/// by ID and range. This does not install, publish or activate anything.
pub fn bundle_profile(
    root: &Path,
    id: &str,
    name: &str,
    directory: &Path,
) -> Result<ProfileTransfer, Error> {
    ModuleId::parse(name)?;
    check_installable_module_id(name).map_err(Error::Validation)?;
    super::validate_regular_file(root, "root module graph")?;
    let paths = ProfilePaths::from_root_graph(root)?;
    let _guard = paths.acquire_control_plane_lock()?;
    export_destination(&paths, root, directory)?;
    let mut profile = paths.load(id)?;
    if !profile.dependency_forks.is_empty() {
        return Err(Error::Validation("a composition cannot bind profile-specific dependency forks. Use profile export to preserve those mappings.".into()));
    }
    let lock = MeshLock::load_or_default(&paths.config_dir.join("mesh.lock"))?;
    let (graph, mut omitted) = project(root, &mut profile, None, &lock)?;
    if graph.module(name).is_some()
        || graph.read_only_source(name).is_some()
        || lock.bundle_for(name).is_some()
        || lock.modules.contains_key(name)
    {
        return Err(Error::Validation(format!(
            "{name} is already installed. Choose another bundle name."
        )));
    }
    let layout = resolve_layout(
        &profile,
        graph
            .modules()
            .into_iter()
            .map(|node| node.manifest.as_ref()),
    )?;
    if !layout.orphaned_overrides.is_empty() {
        return Err(Error::Validation("the profile has stale overrides. Review them before creating a bundle, or use profile export.".into()));
    }
    if !layout
        .spec
        .roots
        .values()
        .any(ProfileRootInstance::is_active)
    {
        return Err(Error::Validation(
            "a shell bundle needs an active root surface".into(),
        ));
    }
    omitted |= design(&mut profile, &layout)?;
    let direct = direct_references(&profile, &graph);
    let mut requires = Requirements::for_profile(&profile, &graph, &lock)?.modules;
    requires.retain(|module, _| direct.contains(module));
    // A settings owner is needed to validate a preference. It becomes a
    // runtime dependency only if the composition also references it.
    let used = composition_references(&profile);
    let modules = requires
        .iter()
        .filter(|(id, _)| used.contains(*id))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut compose = json!(profile.as_composition_spec());
    if let Some(map) = compose.as_object_mut() {
        map.retain(|_, entry| {
            !matches!(entry,Value::Object(obj) if obj.is_empty())
                && !matches!(entry,Value::Array(items) if items.is_empty())
        });
    }
    let mut module = json!({
        "name":name, "version":"0.1.0", "mesh":{
            "apiVersion":"0.1", "minRuntime":RUNTIME_REVISION, "kind":"composition",
            "uses":{"modules":modules}, "compose":compose
        }
    });
    if let Some(from) = profile.from {
        module["mesh"]["extends"] = Value::String(from.module);
    }
    ModuleManifest::from_json_str(&module.to_string())?;
    let bundle = json!({
        "schemaVersion":1, "name":name, "version":"0.1.0",
        "modules":["shell"],"shell":name,"requires":requires
    });
    write_bundle(directory, &bundle, &module)?;
    Ok(ProfileTransfer {
        id: name.into(),
        modules: requires.len(),
        bundles: 1,
        omitted_local_preferences: omitted,
    })
}
