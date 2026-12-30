use super::{
    ModuleManifestError, ProfilePaths, ShellProfile, load_authoring_snapshot,
};
use mesh_core_config::SettingsStore;
use std::path::{Path, PathBuf};

/// Whether a profile pins its own theme. The theme is otherwise the user's
/// shared choice, which every shell follows.
pub fn profile_pins_theme(profile: &super::ShellProfile) -> bool {
    profile
        .settings
        .get(mesh_core_config::SHELL_NAMESPACE)
        .and_then(|shell| shell.get("theme"))
        .and_then(serde_json::Value::as_object)
        .is_some_and(|theme| {
            theme
                .keys()
                .any(|key| key != "stylesheet" && key != "context")
        })
}

fn shared_selects_theme(document: &serde_json::Value) -> bool {
    document
        .get(mesh_core_config::SHELL_NAMESPACE)
        .and_then(|shell| shell.get("theme"))
        .and_then(|theme| theme.get("active"))
        .is_some()
}

/// Layer a profile's sparse preferences and per-instance surface overrides on
/// top of shared user defaults. The shared document remains untouched.
///
/// A profile's `resources.theme` is a recommendation: it applies only while
/// the user has not chosen a theme. A theme in the profile's own settings is
/// a pin and always applies.
pub fn effective_profile_settings(
    shared: SettingsStore,
    profile: Option<&super::ShellProfile>,
) -> Result<SettingsStore, mesh_core_config::ConfigError> {
    let Some(profile) = profile else {
        return Ok(shared);
    };
    let path = shared.path().to_path_buf();
    let mut document = shared.to_value();
    let user_selected_theme = shared_selects_theme(&document);
    let shared_anchored = document
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, namespace)| {
            namespace
                .get("surface")
                .and_then(|surface| surface.get("anchor"))
                .is_some()
        })
        .map(|(name, _)| name.clone())
        .collect::<std::collections::BTreeSet<_>>();
    let root = document
        .as_object_mut()
        .expect("SettingsStore always serializes an object");
    if profile_pins_theme(profile)
        && let Some(theme) = root
            .get_mut(mesh_core_config::SHELL_NAMESPACE)
            .and_then(|shell| shell.get_mut("theme"))
            .and_then(serde_json::Value::as_object_mut)
    {
        theme.remove("accessibility_tokens");
    }
    if let Some(theme) = profile
        .resources
        .theme
        .as_ref()
        .filter(|_| !user_selected_theme)
    {
        let target = root
            .entry("shell".to_string())
            .or_insert_with(|| serde_json::json!({}));
        mesh_core_config::merge_json(target, &serde_json::json!({ "theme": { "active": theme } }));
    }
    for (namespace, overrides) in &profile.settings {
        let target = root
            .entry(namespace.clone())
            .or_insert_with(|| serde_json::json!({}));
        mesh_core_config::merge_json(target, overrides);
    }
    if !profile.context.is_empty() {
        let target = root
            .entry(mesh_core_config::SHELL_NAMESPACE.to_string())
            .or_insert_with(|| serde_json::json!({}));
        mesh_core_config::merge_json(
            target,
            &serde_json::json!({ "theme": { "context": profile.context } }),
        );
    }
    for (instance_id, instance) in profile.roots.iter().filter(|(_, root)| root.is_active()) {
        let Some(surface) = &instance.surface else {
            continue;
        };
        let target = root
            .entry(instance_id.clone())
            .or_insert_with(|| serde_json::json!({}));
        let mut placement = serde_json::json!(surface);
        if let Some(fields) = placement.as_object_mut() {
            if let Some(app_id) = fields.remove("appId") {
                fields.insert("app_id".into(), app_id);
            }
            // Promotion eligibility belongs to the manifest, outside user settings.
            fields.remove("promotable");
            fields.remove("aliases");
            fields.remove("exclusive_group");
            fields.remove("shell_role");
        }
        mesh_core_config::merge_json(target, &serde_json::json!({ "surface": placement }));
    }
    let diagnostics = place_layout_preferences(root, &profile.layout, &shared_anchored);
    let mut store = SettingsStore::from_value(path, document)?;
    for diagnostic in diagnostics {
        store.push_document_diagnostic(mesh_core_config::SettingsDiagnostic::warning(
            mesh_core_config::SHELL_NAMESPACE,
            "layout.dock_side",
            diagnostic.message,
            "tag exactly one side root as the dock (\"role\": \"dock\"), or place the roots yourself with their \"surface\" blocks in the profile",
        ));
    }
    Ok(store)
}

/// Write the anchors the user's layout preferences move into the effective
/// document. A root keeps its anchor when the profile placed it, or when the
/// composition left it to its module and the shared settings placed it.
fn place_layout_preferences(
    document: &mut serde_json::Map<String, serde_json::Value>,
    design: &super::ProfileLayoutDesign,
    shared_anchored: &std::collections::BTreeSet<String>,
) -> Vec<super::LayoutPreferenceDiagnostic> {
    if design.roots.is_empty() {
        return Vec::new();
    }
    let settings = document
        .get(mesh_core_config::SHELL_NAMESPACE)
        .and_then(|shell| shell.get("layout"))
        .and_then(|layout| {
            serde_json::from_value::<mesh_core_config::LayoutSettings>(layout.clone()).ok()
        })
        .unwrap_or_default();
    let mut designed = design.roots.clone();
    for root in &mut designed {
        root.pinned |=
            design.module_anchored.contains(&root.id) && shared_anchored.contains(&root.id);
    }
    let (placed, diagnostics) = super::apply_layout_preferences(designed.clone(), &settings);
    for (designed, placed) in designed.iter().zip(&placed) {
        if let Some(anchor) = placed.anchor.filter(|_| placed.anchor != designed.anchor) {
            let target = document
                .entry(placed.id.clone())
                .or_insert_with(|| serde_json::json!({}));
            mesh_core_config::merge_json(
                target,
                &serde_json::json!({ "surface": { "anchor": anchor } }),
            );
        }
    }
    diagnostics
}

/// A profile-aware settings candidate. Mutations remain sparse in the active
/// profile; shared fallback preferences are never copied into that profile.
pub struct ProfileSettings {
    shared: SettingsStore,
    paths: ProfilePaths,
    profile: Option<(String, ShellProfile)>,
    effective: SettingsStore,
    fallback: SettingsStore,
}

impl ProfileSettings {
    pub fn load(graph_path: &Path, shared: SettingsStore) -> Result<Self, ModuleManifestError> {
        let paths = ProfilePaths::from_root_graph(graph_path)?;
        let profile = paths.load_active()?;
        let graph = if profile
            .as_ref()
            .is_some_and(|(_, profile)| profile.from.is_some())
        {
            Some(load_authoring_snapshot(graph_path)?)
        } else {
            None
        };
        let resolve = |profile: &ShellProfile| -> Result<ShellProfile, ModuleManifestError> {
            match &graph {
                Some(graph) => Ok(graph.resolve_composition(profile)?.to_profile()),
                None => Ok(profile.clone()),
            }
        };
        let resolved = profile
            .as_ref()
            .map(|(_, profile)| resolve(profile))
            .transpose()?;
        let fallback_profile = profile
            .as_ref()
            .map(|(_, profile)| {
                let mut defaults = profile.clone();
                defaults.settings.clear();
                resolve(&defaults)
            })
            .transpose()?;
        let map_config_error = |error: mesh_core_config::ConfigError| {
            ModuleManifestError::Validation(error.to_string())
        };
        let effective = effective_profile_settings(shared.clone(), resolved.as_ref())
            .map_err(map_config_error)?;
        let fallback = effective_profile_settings(shared.clone(), fallback_profile.as_ref())
            .map_err(map_config_error)?;
        Ok(Self {
            shared,
            paths,
            profile,
            effective,
            fallback,
        })
    }

    pub fn effective(&self) -> &SettingsStore {
        &self.effective
    }

    pub fn path(&self) -> PathBuf {
        self.profile
            .as_ref()
            .map(|(id, _)| self.paths.profile_path(id).expect("loaded profile id"))
            .unwrap_or_else(|| self.shared.path().to_path_buf())
    }

    pub fn merge_namespace(&mut self, namespace: &str, value: &serde_json::Value) {
        if let Some((_, profile)) = &mut self.profile {
            mesh_core_config::merge_json(
                profile
                    .settings
                    .entry(namespace.to_string())
                    .or_insert_with(|| serde_json::json!({})),
                value,
            );
        } else {
            self.shared.merge_namespace(namespace, value);
        }
        self.effective.merge_namespace(namespace, value);
    }

    pub fn reset_namespace(&mut self, namespace: &str) -> bool {
        if let Some((_, profile)) = &mut self.profile {
            let had = profile.settings.remove(namespace).is_some();
            self.effective.reset_namespace(namespace);
            self.effective
                .merge_namespace(namespace, &self.fallback.namespace(namespace));
            had
        } else {
            // An instance key also reads its base module's overrides, which
            // resetting the instance leaves alone.
            let before = self.shared.to_value();
            self.shared.reset_namespace(namespace);
            self.effective = self.shared.clone();
            self.shared.to_value() != before
        }
    }

    pub fn save(mut self) -> Result<(), ModuleManifestError> {
        let config_error = |error: mesh_core_config::ConfigError| {
            ModuleManifestError::Validation(error.to_string())
        };
        let graph_directory = self
            .paths
            .active_profile_path()
            .parent()
            .expect("profile pointer parent")
            .to_path_buf();
        let shared_directory = self
            .shared
            .path()
            .parent()
            .unwrap_or_else(|| Path::new("."));
        let mut directories = vec![graph_directory, shared_directory.to_path_buf()];
        for directory in &mut directories {
            std::fs::create_dir_all(&directory).map_err(|source| ModuleManifestError::Io {
                path: directory.clone(),
                source,
            })?;
            *directory =
                std::fs::canonicalize(&directory).map_err(|source| ModuleManifestError::Io {
                    path: directory.clone(),
                    source,
                })?;
        }
        let graph_directory = directories[0].clone();
        let shared_directory = directories[1].clone();
        directories.sort();
        directories.dedup();
        let locks = directories
            .iter()
            .map(|directory| super::profile::acquire_control_plane_lock(directory))
            .collect::<Result<Vec<_>, _>>()?;
        let lock = locks
            .iter()
            .find(|lock| lock.directory() == graph_directory)
            .expect("graph lock acquired");
        let shared_guard = locks
            .iter()
            .find(|lock| lock.directory() == shared_directory)
            .expect("settings lock acquired");
        if let Some((id, profile)) = &self.profile {
            if self.paths.active_profile_id()?.as_deref() != Some(id) {
                return Err(ModuleManifestError::Validation(
                    "active profile changed during settings preparation".into(),
                ));
            }
            self.shared
                .check_revision_locked(self.shared.revision(), shared_guard)
                .map_err(config_error)?;
            self.paths
                .save_if_revision_locked(id, profile, profile.revision, lock)?;
        } else {
            if self.paths.active_profile_id()?.is_some() {
                return Err(ModuleManifestError::Validation(
                    "active profile changed during settings preparation".into(),
                ));
            }
            self.shared
                .save_if_revision_locked(self.shared.revision(), shared_guard)
                .map_err(config_error)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture() -> (PathBuf, ProfilePaths, SettingsStore) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "mesh-preferences-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("modules/desk")).unwrap();
        fs::write(
            root.join("module.json"),
            r#"{"name":"@me/config","version":"1","mesh":{"modulesDir":"modules","modules":{}}}"#,
        )
        .unwrap();
        fs::write(root.join("modules/desk/module.json"), r#"{"name":"@me/desk","version":"1","mesh":{"apiVersion":"0.1","kind":"composition","compose":{"settings":{"@me/widget":{"density":"compact"}}}}}"#).unwrap();
        let shared = SettingsStore::from_value(
            root.join("external/settings.json"),
            serde_json::json!({"shell":{"theme":{"active":"shared"}},"@me/widget":{"size":10}}),
        )
        .unwrap();
        shared.save().unwrap();
        let paths = ProfilePaths::from_root_graph(&root.join("module.json")).unwrap();
        (root, paths, shared)
    }

    #[test]
    fn composition_preferences_are_read_and_profile_writes_remain_sparse() {
        let (root, paths, shared) = fixture();
        let profile = ShellProfile::from_json_str(r#"{"schemaVersion":3,"from":{"module":"@me/desk"},"settings":{"shell":{"i18n":{"policy":"manual","locale":"sk"}}}}"#).unwrap();
        paths.save("work", &profile).unwrap();
        paths.set_active("work").unwrap();
        let before = fs::read(shared.path()).unwrap();
        let mut preferences =
            ProfileSettings::load(&root.join("module.json"), shared.clone()).unwrap();
        assert_eq!(preferences.effective().shell().theme.active, "shared");
        assert_eq!(preferences.effective().shell().i18n.locale, "sk");
        assert_eq!(
            preferences.effective().namespace("@me/widget"),
            serde_json::json!({"size":10,"density":"compact"})
        );
        assert_eq!(preferences.path(), paths.profile_path("work").unwrap());
        preferences.merge_namespace("@me/widget", &serde_json::json!({"size":20}));
        preferences.save().unwrap();
        let saved = paths.load("work").unwrap();
        assert_eq!(saved.settings["@me/widget"], serde_json::json!({"size":20}));
        assert_eq!(fs::read(shared.path()).unwrap(), before);
        let mut preferences = ProfileSettings::load(&root.join("module.json"), shared).unwrap();
        assert!(preferences.reset_namespace("@me/widget"));
        assert_eq!(
            preferences.effective().namespace("@me/widget"),
            serde_json::json!({"size":10,"density":"compact"})
        );
        preferences.save().unwrap();
        assert!(
            !paths
                .load("work")
                .unwrap()
                .settings
                .contains_key("@me/widget")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resetting_an_instance_without_its_own_overrides_clears_nothing() {
        let (root, _paths, shared) = fixture();
        let mut preferences =
            ProfileSettings::load(&root.join("module.json"), shared.clone()).unwrap();
        assert!(
            !preferences.reset_namespace("@me/widget#top"),
            "only the base module holds overrides"
        );
        assert_eq!(
            preferences.effective().namespace("@me/widget#top"),
            serde_json::json!({"size":10})
        );
        assert!(preferences.reset_namespace("@me/widget"));
        assert_eq!(
            preferences.effective().namespace("@me/widget"),
            serde_json::json!({})
        );
        preferences.save().unwrap();
        assert!(
            !SettingsStore::load_from(shared.path())
                .unwrap()
                .has_namespace("@me/widget")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn profile_placement_preserves_absent_fields_and_maps_the_window_app_id() {
        let id = "@me/window#main";
        let shared = SettingsStore::from_value(
            PathBuf::from("/settings.json"),
            serde_json::json!({id: {"surface": {"resizable": false}}}),
        ).unwrap();
        let profile = ShellProfile::from_json_str(r#"{"schemaVersion":3,"roots":{"@me/window#main":{"module":"@me/window","surface":{"role":"window","appId":"org.example.App"}}}}"#).unwrap();
        let effective = effective_profile_settings(shared, Some(&profile)).unwrap();
        assert_eq!(effective.namespace(id), serde_json::json!({
            "surface": {"role":"window", "app_id":"org.example.App", "resizable":false}
        }));
    }

    #[test]
    fn profile_stylesheets_are_sparse_and_do_not_pin_theme_selection() {
        let shared = SettingsStore::from_value(
            PathBuf::from("/settings.json"),
            serde_json::json!({"shell":{"theme":{"active":"shared"}}}),
        )
        .unwrap();
        let mut first = ShellProfile::new();
        first.settings.insert(
            "shell".into(),
            serde_json::json!({"theme":{"stylesheet":"@mesh/bar::part(frame) { opacity: .5; }"}}),
        );
        let second = ShellProfile::new();
        assert!(!profile_pins_theme(&first));
        let effective = effective_profile_settings(shared.clone(), Some(&first)).unwrap();
        assert_eq!(effective.shell().theme.active, "shared");
        assert!(!effective.shell().theme.stylesheet.is_empty());
        assert!(
            effective_profile_settings(shared.clone(), Some(&second))
                .unwrap()
                .shell()
                .theme
                .stylesheet
                .is_empty()
        );
        assert!(shared.shell().theme.stylesheet.is_empty());
    }

    #[test]
    fn theme_follows_the_user_unless_the_profile_pins_it() {
        let unset = SettingsStore::from_value(
            PathBuf::from("/settings.json"),
            serde_json::json!({"shell":{"i18n":{"locale":"en"}}}),
        )
        .unwrap();
        let chosen = SettingsStore::from_value(
            PathBuf::from("/settings.json"),
            serde_json::json!({"shell":{"theme":{"active":"user"}}}),
        )
        .unwrap();
        let mut profile = ShellProfile::new();
        profile.resources.theme = Some("@me/recommended".into());
        let theme = |shared: &SettingsStore, profile: &ShellProfile| {
            effective_profile_settings(shared.clone(), Some(profile))
                .unwrap()
                .shell()
                .theme
                .active
                .clone()
        };
        assert_eq!(theme(&unset, &profile), "@me/recommended");
        assert_eq!(theme(&chosen, &profile), "user");
        assert!(!profile_pins_theme(&profile));
        profile.settings.insert(
            "shell".into(),
            serde_json::json!({"theme":{"active":"pinned"}}),
        );
        assert!(profile_pins_theme(&profile));
        assert_eq!(theme(&chosen, &profile), "pinned");
    }

    #[test]
    fn a_pinned_theme_owns_its_own_accessibility_token_layer() {
        let shared = SettingsStore::from_value(
            PathBuf::from("/settings.json"),
            serde_json::json!({"shell":{"theme":{
                "active":"shared",
                "tokens":{"glass.example":"blur(12px)"},
                "accessibility_tokens":{"glass.example":"none"},
            }}}),
        ).unwrap();
        let mut profile = ShellProfile::new();
        let unpinned = effective_profile_settings(shared.clone(), Some(&profile)).unwrap();
        assert_eq!(unpinned.shell().theme.accessibility_tokens["glass.example"], "none");

        profile.settings.insert(
            "shell".into(),
            serde_json::json!({"theme":{"active":"pinned"}}),
        );
        let pinned = effective_profile_settings(shared, Some(&profile)).unwrap();
        assert_eq!(pinned.shell().theme.tokens["glass.example"], "blur(12px)");
        assert!(pinned.shell().theme.accessibility_tokens.is_empty());
    }

    #[test]
    fn stale_shared_profile_and_active_pointer_candidates_are_rejected() {
        let (root, paths, mut shared) = fixture();
        paths.save("work", &ShellProfile::new()).unwrap();
        paths.set_active("work").unwrap();
        let stale = ProfileSettings::load(&root.join("module.json"), shared.clone()).unwrap();
        shared.merge_namespace("shell", &serde_json::json!({"theme":{"active":"changed"}}));
        shared.save_if_revision(0).unwrap();
        assert!(stale.save().is_err());
        let stale = ProfileSettings::load(&root.join("module.json"), shared.clone()).unwrap();
        paths
            .save_if_revision("work", &ShellProfile::new(), 0)
            .unwrap();
        assert!(stale.save().is_err());
        let stale = ProfileSettings::load(&root.join("module.json"), shared).unwrap();
        paths.restore_active(None).unwrap();
        assert!(stale.save().is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_writes_stay_in_shared_settings_and_reject_a_new_active_profile() {
        let (root, paths, shared) = fixture();
        let stale = ProfileSettings::load(&root.join("module.json"), shared.clone()).unwrap();
        let mut preferences =
            ProfileSettings::load(&root.join("module.json"), shared.clone()).unwrap();
        assert_eq!(preferences.path(), shared.path());
        preferences.merge_namespace("@me/widget", &serde_json::json!({"size":30}));
        preferences.save().unwrap();
        assert_eq!(
            SettingsStore::load_from(shared.path())
                .unwrap()
                .namespace("@me/widget")["size"],
            30
        );
        paths.save("work", &ShellProfile::new()).unwrap();
        paths.set_active("work").unwrap();
        assert!(stale.save().is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
