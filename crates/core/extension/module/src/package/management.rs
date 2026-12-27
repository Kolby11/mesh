use super::*;
use std::path::{Path, PathBuf};

/// Durable decisions for installing one reviewed module. Source preparation,
/// approval UI and live runtime publication remain with the caller.
pub struct InstallPlan {
    pub root: RootModuleGraphManifest,
    pub profile: Option<(String, ShellProfile)>,
    pub activate_composition: bool,
}

impl ShellProfile {
    /// Make this profile an instance of `composition`. A profile that starts
    /// from a paired composition pins the theme it was drawn with, unless it
    /// already pins one of its own; the pin a former paired composition left
    /// goes with it.
    pub fn start_from(
        &mut self,
        composition: &ModuleManifest,
        manifests: &[ModuleManifest],
    ) -> Result<(), ModuleManifestError> {
        if composition.is_host_preset(manifests) {
            return Err(ModuleManifestError::Validation(format!(
                "{} is a machine host preset. Select it with mesh.host in the root module graph",
                composition.name
            )));
        }
        let started =
            self.from.as_ref().map(|from| from.module.as_str()) != Some(composition.name.as_str());
        let theme_pin = |shell: &serde_json::Value| shell["theme"].clone();
        let former = match &self.from {
            Some(from) if started && manifests.iter().any(|known| known.name == from.module) => {
                paired_theme_settings(self, manifests)?
            }
            _ => None,
        };
        self.from = Some(CompositionRef {
            module: composition.name.clone(),
            version: Some(composition.version.clone()),
        });
        if !started {
            return Ok(());
        }
        let shell_settings = self.settings.get_mut(mesh_core_config::SHELL_NAMESPACE);
        if let Some(shell) = shell_settings
            && former.is_some_and(|former| theme_pin(shell) == theme_pin(&former))
            && let Some(shell) = shell.as_object_mut()
        {
            shell.remove("theme");
        }
        if !profile_pins_theme(self)
            && let Some(pinned) = paired_theme_settings(self, manifests)?
        {
            let shell = self
                .settings
                .entry(mesh_core_config::SHELL_NAMESPACE.into())
                .or_insert_with(|| serde_json::json!({}));
            mesh_core_config::merge_json(shell, &pinned);
        }
        Ok(())
    }
}

/// The shell settings that pin the theme `profile`'s composition is paired
/// with; `None` when the composition follows the user's theme.
fn paired_theme_settings(
    profile: &ShellProfile,
    manifests: &[ModuleManifest],
) -> Result<Option<serde_json::Value>, ModuleManifestError> {
    let mut plain = ShellProfile::new();
    // The installed version decides; an outdated version pin is not an error here.
    plain.from = profile.from.as_ref().map(|from| CompositionRef {
        module: from.module.clone(),
        version: None,
    });
    let resources = composition::resolve_layout(&plain, manifests)?
        .spec
        .resources;
    let (Some(ThemeBinding::Paired), Some(module)) = (resources.theme_binding, resources.theme)
    else {
        return Ok(None);
    };
    let themes = manifests
        .iter()
        .find(|manifest| manifest.name == module)
        .map(|manifest| manifest.mesh.contributes.themes.as_slice());
    let active = match themes {
        Some([theme]) => format!("{module}:{}", theme.id),
        _ => module,
    };
    Ok(Some(serde_json::json!({ "theme": { "active": active } })))
}

impl InstallPlan {
    pub fn prepare_inventory(
        mut root: RootModuleGraphManifest,
        manifest: &ModuleManifest,
        destination: &Path,
        modules_dir: &Path,
    ) -> Result<RootModuleGraphManifest, ModuleManifestError> {
        let approvals = root
            .capability_approvals
            .entry(manifest.name.clone())
            .or_default();
        approvals.extend(manifest.mesh.capabilities.required.iter().cloned());
        approvals.sort();
        approvals.dedup();
        if !root.modules.is_empty() {
            let relative = destination
                .strip_prefix(modules_dir)
                .map_err(|_| {
                    ModuleManifestError::Validation(
                        "installed module escaped the modules directory".into(),
                    )
                })?
                .to_string_lossy()
                .replace('\\', "/");
            root.record_installed_module(
                manifest.name.clone(),
                InstalledModuleEntry {
                    kind: manifest.mesh.kind,
                    path: relative,
                    enabled: true,
                },
            );
        }
        Ok(root)
    }

    pub fn prepare(
        root: RootModuleGraphManifest,
        paths: &ProfilePaths,
        manifest: &ModuleManifest,
        manifests: &[ModuleManifest],
        profile_id: Option<&str>,
        available_only: bool,
    ) -> Result<Self, ModuleManifestError> {
        let mut plan = Self {
            root,
            profile: None,
            activate_composition: false,
        };
        if available_only {
            return Ok(plan);
        }
        let selected = profile_id
            .map(str::to_string)
            .or(paths.active_profile_id()?);
        let selected = match manifest.mesh.kind {
            ModuleKind::Composition if !manifest.is_host_preset(manifests) => {
                plan.activate_composition = true;
                Some(selected.unwrap_or_else(|| DEFAULT_PROFILE_ID.to_string()))
            }
            ModuleKind::Ui if manifest.mesh.has_default_placement() => selected,
            _ => None,
        };
        if let Some(id) = selected {
            let mut profile = paths.load_or_default(&id)?;
            if plan.activate_composition {
                profile.start_from(manifest, manifests)?;
            } else {
                profile.add_root(manifest)?;
            }
            profile.active_module_ids_with_host(plan.root.host.as_deref(), manifests)?;
            plan.profile = Some((id, profile));
        }
        Ok(plan)
    }

    pub fn persist_profile(
        &self,
        transaction: &mut PackageTransaction,
        paths: &ProfilePaths,
    ) -> Result<(), ModuleManifestError> {
        if let Some((id, profile)) = &self.profile {
            transaction.save_profile_if_revision(paths, id, profile, profile.revision)?;
        }
        Ok(())
    }
}

impl InstallPlan {
    /// Select a new profile for offline clients. A running shell publishes the
    /// pointer only after preparing its runtime candidate.
    pub fn select_if_missing(
        &self,
        transaction: &mut PackageTransaction,
        paths: &ProfilePaths,
    ) -> Result<(), ModuleManifestError> {
        if let Some((id, _)) = &self.profile
            && paths.active_profile_id()?.is_none()
        {
            transaction.set_active_profile(paths, id)?;
        }
        Ok(())
    }
}

/// A validated removal decision shared by CLI and live package management.
/// No files are changed until every dependent profile has been inspected.
pub struct UninstallPlan {
    pub root: RootModuleGraphManifest,
    pub installed_at: Vec<PathBuf>,
    pub removed: std::collections::BTreeSet<String>,
    pub profiles: Vec<(String, ShellProfile)>,
    pub active_profile_changed: bool,
}

impl InstalledModuleGraph {
    /// Reject package mutations outside the writable inventory.
    pub fn check_writable_package(&self, id: &str) -> Result<(), ModuleManifestError> {
        if let Some(source) = self.read_only_source(id) {
            if source.primary {
                return Err(ModuleManifestError::Validation(format!(
                    "{id} belongs to the read-only distribution in {}. Create a local fork to edit it",
                    source.root.display()
                )));
            }
            return Err(ModuleManifestError::Validation(format!(
                "{id} belongs to the read-only root {}. Change it with the package manager that supplies it",
                source.root.display()
            )));
        }
        Ok(())
    }
}

impl UninstallPlan {
    pub fn prepare(
        mut root: RootModuleGraphManifest,
        graph: &InstalledModuleGraph,
        lock: &MeshLock,
        paths: &ProfilePaths,
        modules_dir: &Path,
        module_id: &str,
        force: bool,
    ) -> Result<Self, ModuleManifestError> {
        ModuleId::parse(module_id)?;
        let fail = |message: String| ModuleManifestError::Validation(message);
        graph.check_writable_package(module_id)?;
        let removed = match lock.bundle_for(module_id) {
            Some((name, _)) if name != module_id => {
                return Err(fail(format!(
                    "{module_id} is a member of {name}. Uninstall the bundle {name} as a unit"
                )));
            }
            Some((_, bundle)) => bundle
                .members
                .keys()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>(),
            None => std::collections::BTreeSet::from([module_id.to_owned()]),
        };
        if !force && root.host.as_ref().is_some_and(|id| removed.contains(id)) {
            return Err(fail(format!(
                "{module_id} is the machine host preset; choose another host or repeat with --force"
            )));
        }
        let mut installed_at = Vec::with_capacity(removed.len());
        let manifests = graph
            .modules()
            .into_iter()
            .map(|node| &*node.manifest)
            .collect::<Vec<_>>();
        for module_id in removed.iter().map(String::as_str) {
            let node = graph
                .module(module_id)
                .ok_or_else(|| fail(format!("module {module_id} is not installed")))?;
            installed_at.push(contained_path(
                modules_dir,
                &node.path,
                "installed module path",
            )?);
            if let Some((consumer, _)) = lock
                .bundles
                .iter()
                .chain(graph.read_only_bundles())
                .find(|(_, bundle)| bundle.requires.contains_key(module_id))
            {
                return Err(fail(format!(
                    "{module_id} is required by bundle {consumer}, remove it first"
                )));
            }
            let mut dependents = lock
                .modules
                .get(module_id)
                .map(|entry| entry.requested_by.clone())
                .unwrap_or_default();
            for manifest in &manifests {
                if manifest.name != module_id
                    && (manifest.mesh.extends.as_deref() == Some(module_id)
                        || manifest
                            .mesh
                            .dependencies
                            .modules
                            .get(module_id)
                            .is_some_and(|dependency| !dependency.is_optional())
                        || manifest
                            .mesh
                            .uses
                            .modules
                            .get(module_id)
                            .is_some_and(|dependency| !dependency.is_optional()))
                {
                    dependents.insert(manifest.name.clone());
                }
            }
            dependents.retain(|id| !removed.contains(id));
            if !force && !dependents.is_empty() {
                return Err(fail(format!(
                    "{module_id} is still required by {}; remove those first or repeat with --force",
                    dependents.into_iter().collect::<Vec<_>>().join(", ")
                )));
            }
            if !force
                && graph
                    .layout_entrypoint()
                    .is_some_and(|layout| layout.module_id == module_id)
            {
                return Err(fail(format!(
                    "{module_id} is the active layout module; select another layout or repeat with --force"
                )));
            }
            if !force
                && graph
                    .backend_provider_contributions()
                    .into_iter()
                    .any(|provider| {
                        provider.module_id == module_id
                            && graph
                                .active_provider(&provider.interface)
                                .is_some_and(|active| active.module_id == module_id)
                    })
            {
                return Err(fail(format!(
                    "{module_id} provides an active backend; select another provider or repeat with --force"
                )));
            }
        }
        let compositions = manifests
            .iter()
            .filter(|manifest| manifest.mesh.kind == ModuleKind::Composition)
            .map(|manifest| (manifest.name.as_str(), *manifest))
            .collect();
        let chain_removed = |id: &str| -> Result<bool, ModuleManifestError> {
            Ok(composition::composition_chain(id, &compositions)?
                .iter()
                .any(|member| removed.contains(member)))
        };
        let mut profiles = Vec::new();
        for id in paths.list()? {
            let mut profile = paths.load(&id)?;
            let resolved = resolve_composition_with_host(
                &profile,
                root.host.as_deref(),
                manifests.iter().copied(),
            )?;
            let effective = resolved.to_profile();
            let inherits_removed = match &profile.from {
                Some(from) => chain_removed(&from.module)?,
                None => false,
            } || match resolved.host.as_deref() {
                Some(host) => chain_removed(host)?,
                None => false,
            };
            if !inherits_removed
                && !removed
                    .iter()
                    .any(|id| effective.references_module(id) || profile.references_module(id))
            {
                continue;
            }
            if !force {
                return Err(fail(format!(
                    "{module_id} is referenced by profile {id}; remove it from that profile or repeat with --force"
                )));
            }
            let revision = profile.revision;
            if inherits_removed
                || effective
                    .resources
                    .theme
                    .as_ref()
                    .is_some_and(|id| removed.contains(id))
            {
                // Flatten the resolved layer before removing provenance; otherwise
                // inherited roots, resources and slot overrides would disappear.
                profile = effective.clone();
                profile.roots = resolved.spec.roots.clone();
                profile.node_slots = resolved.spec.node_slots.clone();
                // Detached orphan overrides remain editable but must not gain
                // an active root merely because their composition disappeared.
                for orphan in &resolved.orphaned_overrides {
                    if let Some(root) = profile.roots.get_mut(orphan) {
                        root.active = Some(false);
                    }
                }
                profile.from = None;
                profile.revision = revision;
            }
            if profile.from.is_some() {
                profile.resources = effective.resources.clone();
                profile.node_slots = resolved.spec.node_slots.clone();
                profile.slots = effective.slots.clone();
            }
            for module_id in removed.iter().map(String::as_str) {
                profile.remove_module_references(module_id);
                if profile.from.is_some() || resolved.host.is_some() {
                    for (id, instance) in &effective.roots {
                        if instance.module == module_id {
                            let mut inactive = instance.clone();
                            inactive.active = Some(false);
                            profile.roots.insert(id.clone(), inactive);
                        }
                    }
                    if effective.background_services.contains(module_id) {
                        profile
                            .remove_background_services
                            .insert(module_id.to_owned());
                    }
                    profile.remove_providers.extend(
                        effective
                            .providers
                            .iter()
                            .filter(|(_, provider)| provider.as_str() == module_id)
                            .map(|(interface, _)| interface.clone()),
                    );
                }
            }
            profile.validate()?;
            profiles.push((id, profile));
        }
        let active = paths.active_profile_id()?;
        let active_profile_changed =
            active.is_some_and(|active| profiles.iter().any(|(id, _)| *id == active));
        if force
            && let Some(host) = root.host.as_deref()
            && chain_removed(host)?
        {
            root.host = None;
        }
        for id in &removed {
            if force {
                root.remove_module_references(id);
            } else {
                root.forget_uninstalled_module(id);
            }
        }
        Ok(Self {
            root,
            installed_at,
            removed,
            profiles,
            active_profile_changed,
        })
    }

    pub fn persist(
        &self,
        transaction: &mut PackageTransaction,
        root_path: &Path,
        paths: &ProfilePaths,
    ) -> Result<(), ModuleManifestError> {
        for (id, profile) in &self.profiles {
            transaction.save_profile_if_revision(paths, id, profile, profile.revision)?;
        }
        transaction.save_root(root_path, &self.root)?;
        for path in &self.installed_at {
            transaction.remove(path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "mesh-management-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            fs::create_dir_all(root.join("modules")).unwrap();
            fs::write(root.join("module.json"), r#"{"name":"@me/config","version":"1","mesh":{"modulesDir":"modules","modules":{}}}"#).unwrap();
            Self(root)
        }
        fn module(&self, name: &str, mut mesh: serde_json::Value) -> ModuleManifest {
            mesh["apiVersion"] = "0.1".into();
            let directory = self.0.join("modules").join(name);
            fs::create_dir_all(&directory).unwrap();
            let value =
                serde_json::json!({"name":format!("@me/{name}"),"version":"1.0.0","mesh":mesh});
            fs::write(directory.join("module.json"), value.to_string()).unwrap();
            fs::write(directory.join("main.mesh"), "<template><box/></template>").unwrap();
            fs::write(directory.join("main.luau"), "function start(self) end").unwrap();
            ModuleManifest::from_path(&directory.join("module.json")).unwrap()
        }
        fn paths(&self) -> ProfilePaths {
            ProfilePaths::from_root_graph(&self.0.join("module.json")).unwrap()
        }
        fn graph(&self) -> InstalledModuleGraph {
            load_authoring_snapshot(&self.0.join("module.json")).unwrap()
        }
        fn plan(&self, module: &str, force: bool) -> Result<UninstallPlan, ModuleManifestError> {
            UninstallPlan::prepare(
                RootModuleGraphManifest::from_path(&self.0.join("module.json"))?,
                &self.graph(),
                &MeshLock::new(),
                &self.paths(),
                &self.0.join("modules"),
                module,
                force,
            )
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            fn make_writable(path: &Path) {
                use std::os::unix::fs::PermissionsExt;
                let Ok(metadata) = fs::symlink_metadata(path) else {
                    return;
                };
                if metadata.file_type().is_symlink() {
                    return;
                }
                let mut permissions = metadata.permissions();
                permissions
                    .set_mode(permissions.mode() | if metadata.is_dir() { 0o700 } else { 0o600 });
                let _ = fs::set_permissions(path, permissions);
                if metadata.is_dir()
                    && let Ok(entries) = fs::read_dir(path)
                {
                    for entry in entries.flatten() {
                        make_writable(&entry.path());
                    }
                }
            }
            make_writable(&self.0);
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_profile_started_from_a_paired_composition_pins_its_theme() {
        let fixture = Fixture::new();
        fixture.module(
            "ink",
            serde_json::json!({"kind":"theme","contributes":{"themes":[
                {"id":"ink","modes":{"dark":"theme.css"},"default_mode":"dark"}]}}),
        );
        let composition = |name: &str, compose: serde_json::Value| {
            fixture.module(
                name,
                serde_json::json!({"kind":"composition","compose":{"resources":compose}}),
            )
        };
        let paper = composition(
            "paper",
            serde_json::json!({"theme":"@me/ink","themeBinding":"paired"}),
        );
        let standard = composition("standard", serde_json::json!({"theme":"@me/ink"}));
        let manifests = fixture
            .graph()
            .modules()
            .into_iter()
            .map(|node| (*node.manifest).clone())
            .collect::<Vec<_>>();
        let start = |mut profile: ShellProfile, composition: &ModuleManifest| {
            profile.start_from(composition, &manifests).unwrap();
            profile
        };
        let theme = |profile: &ShellProfile| {
            profile
                .settings
                .get("shell")
                .map_or(serde_json::Value::Null, |shell| shell["theme"].clone())
        };
        let ink = serde_json::json!({"active":"@me/ink:ink"});

        let paired = start(ShellProfile::new(), &paper);
        assert_eq!(theme(&paired), ink);
        assert_eq!(paired.from.as_ref().unwrap().module, "@me/paper");
        assert!(!profile_pins_theme(&start(ShellProfile::new(), &standard)));

        // Leaving the paired shell follows the user's theme again.
        assert!(!profile_pins_theme(&start(paired.clone(), &standard)));

        // A theme the user chose survives both directions.
        let mut chosen = paired.clone();
        chosen.settings.insert(
            "shell".into(),
            serde_json::json!({"theme":{"active":"mine"}}),
        );
        let chosen = start(chosen, &standard);
        assert_eq!(theme(&chosen)["active"], "mine");
        assert_eq!(theme(&start(chosen, &paper))["active"], "mine");

        // Updating a shell does not pin a theme the user released.
        let mut released = paired;
        released.settings.clear();
        assert!(!profile_pins_theme(&start(released, &paper)));

        let root = RootModuleGraphManifest::from_path(&fixture.0.join("module.json")).unwrap();
        let plan =
            InstallPlan::prepare(root, &fixture.paths(), &paper, &manifests, None, false).unwrap();
        assert_eq!(theme(&plan.profile.unwrap().1), ink);
    }

    #[test]
    fn forced_composition_removal_preserves_resolved_contents_and_revision() {
        let fixture = Fixture::new();
        fixture.module(
            "panel",
            serde_json::json!({"kind":"ui","entry":"main.mesh","surface":{"anchor":"top"}}),
        );
        fixture.module(
            "base",
            serde_json::json!({"kind":"composition","compose":{
                "roots":{"@me/panel#top":{"module":"@me/panel","surface":{"anchor":"top"}}},
                "settings":{"@me/panel":{"density":"compact"}},
                "resources":{"icons":[]},
                "slots":{"me.settings":{"order":["@me/panel"]}},
                "nodeSlots":{"@me/panel#top":{"start":{"nodes":[]}}}
            }}),
        );
        fixture.module(
            "desk",
            serde_json::json!({"kind":"composition","extends":"@me/base","compose":{}}),
        );
        let profile = ShellProfile::from_json_str(r#"{"schemaVersion":3,"from":{"module":"@me/desk"},"roots":{"@me/panel#top":{"surface":{"anchor":"bottom"}},"@me/panel#orphan":{"surface":{"anchor":"left"}}}}"#).unwrap();
        let committed = fixture
            .paths()
            .save_if_revision("work", &profile, 0)
            .unwrap();
        fixture.paths().set_active("work").unwrap();
        assert!(fixture.plan("@me/base", false).is_err());
        let plan = fixture.plan("@me/base", true).unwrap();
        assert!(plan.active_profile_changed);
        let candidate = &plan.profiles[0].1;
        assert_eq!(candidate.revision, committed.revision);
        assert!(candidate.from.is_none());
        assert!(!candidate.roots["@me/panel#orphan"].is_active());
        assert_eq!(
            candidate.roots["@me/panel#orphan"]
                .surface
                .as_ref()
                .unwrap()
                .anchor
                .as_deref(),
            Some("left")
        );
        assert_eq!(
            candidate.roots["@me/panel#top"]
                .surface
                .as_ref()
                .unwrap()
                .anchor
                .as_deref(),
            Some("bottom")
        );
        assert_eq!(candidate.settings["@me/panel"]["density"], "compact");
        assert_eq!(candidate.slots["me.settings"].order, ["@me/panel"]);
        assert!(candidate.node_slots.contains_key("@me/panel#top"));
        assert_eq!(candidate.resources.icons, Some(vec![]));
        let mut transaction =
            PackageTransaction::begin(&fixture.0, PackageOwner::Cli, PackageOperation::Uninstall)
                .unwrap();
        plan.persist(
            &mut transaction,
            &fixture.0.join("module.json"),
            &fixture.paths(),
        )
        .unwrap();
        transaction.commit().unwrap();
        assert_eq!(fixture.paths().load("work").unwrap().revision, 2);
        assert!(fixture.graph().module("@me/panel").unwrap().enabled);
    }

    #[test]
    fn forced_host_removal_preserves_each_profiles_effective_services() {
        let fixture = Fixture::new();
        fs::write(
            fixture.0.join("module.json"),
            r#"{"mesh":{"modulesDir":"modules","host":"@me/linux"}}"#,
        )
        .unwrap();
        fixture.module(
            "audio",
            serde_json::json!({"kind":"backend","entry":"main.luau",
            "interfaces":[{"name":"me.audio","version":"1","contract":{}}],
            "implements":[{"interface":"me.audio","version":"1"}]}),
        );
        fixture.module(
            "base",
            serde_json::json!({"kind":"composition","compose":{"providers":{"me.audio":"@me/audio"}}}),
        );
        fixture.module(
            "linux",
            serde_json::json!({"kind":"composition","extends":"@me/base","compose":{}}),
        );
        fixture.module(
            "desk",
            serde_json::json!({"kind":"composition","compose":{"defaultHost":"@me/not-installed"}}),
        );
        let profile =
            ShellProfile::from_json_str(r#"{"schemaVersion":3,"from":{"module":"@me/desk"}}"#)
                .unwrap();
        fixture
            .paths()
            .save_if_revision("work", &profile, 0)
            .unwrap();
        fixture.paths().set_active("work").unwrap();
        fixture
            .paths()
            .save_if_revision("empty", &ShellProfile::new(), 0)
            .unwrap();
        for removed in ["@me/base", "@me/linux"] {
            assert!(fixture.plan(removed, false).is_err());
            let plan = fixture.plan(removed, true).unwrap();
            assert!(plan.active_profile_changed && plan.root.host.is_none());
            assert_eq!(plan.profiles.len(), 2);
            for (_, profile) in &plan.profiles {
                assert!(profile.from.is_none());
                assert_eq!(profile.providers["me.audio"], "@me/audio");
            }
        }
    }

    #[test]
    fn forced_service_removal_subtracts_inherited_bindings_without_detaching_the_profile() {
        let fixture = Fixture::new();
        fixture.module(
            "panel",
            serde_json::json!({"kind":"ui","entry":"main.mesh","surface":{"anchor":"top"}}),
        );
        fixture.module(
            "audio",
            serde_json::json!({"kind":"backend","entry":"main.luau",
            "interfaces":[{"name":"me.audio","version":"1","contract":{}}],
            "implements":[{"interface":"me.audio","version":"1"}]}),
        );
        fixture.module(
            "desk",
            serde_json::json!({"kind":"composition","compose":{
                "roots":{"@me/panel#top":{"module":"@me/panel"}},
                "backgroundServices":["@me/audio"],"providers":{"me.audio":"@me/audio"}
            }}),
        );
        let profile =
            ShellProfile::from_json_str(r#"{"schemaVersion":3,"from":{"module":"@me/desk"}}"#)
                .unwrap();
        fixture.paths().save("work", &profile).unwrap();
        fixture.paths().set_active("work").unwrap();
        let plan = fixture.plan("@me/audio", true).unwrap();
        let profile = &plan.profiles[0].1;
        assert_eq!(profile.from.as_ref().unwrap().module, "@me/desk");
        assert!(profile.remove_background_services.contains("@me/audio"));
        assert!(profile.remove_providers.contains("me.audio"));
        let mut transaction =
            PackageTransaction::begin(&fixture.0, PackageOwner::Cli, PackageOperation::Uninstall)
                .unwrap();
        plan.persist(
            &mut transaction,
            &fixture.0.join("module.json"),
            &fixture.paths(),
        )
        .unwrap();
        transaction.commit().unwrap();
        let graph = fixture.graph();
        assert!(graph.module("@me/panel").unwrap().enabled);
        assert!(graph.module("@me/audio").is_none());
    }

    #[test]
    fn a_provider_with_a_different_contract_version_is_not_selected_without_consumers() {
        let fixture = Fixture::new();
        fixture.module(
            "audio",
            serde_json::json!({"kind":"backend","entry":"main.luau",
            "interfaces":[{"name":"me.audio","version":"1.0","contract":{}}],
            "implements":[{"interface":"me.audio","version":"1.1"}]}),
        );
        assert!(fixture.graph().active_provider("me.audio").is_none());
    }

    #[test]
    fn uninstall_refuses_required_installed_dependencies_even_without_a_lock_entry() {
        let fixture = Fixture::new();
        fixture.module("shared", serde_json::json!({"kind":"library"}));
        fixture.module(
            "consumer",
            serde_json::json!({"kind":"library","uses":{"modules":{"@me/shared":"*"}}}),
        );
        let error = fixture.plan("@me/shared", false).err().unwrap().to_string();
        assert!(error.contains("required by @me/consumer"), "{error}");
        assert!(fixture.0.join("modules/shared/module.json").exists());
    }

    #[test]
    fn package_engines_preserve_unlocked_sources_and_return_the_published_generation() {
        let fixture = Fixture::new();
        fixture.module(
            "desk",
            serde_json::json!({"kind":"composition","compose":{}}),
        );
        let paths = fixture.paths();
        let profile =
            ShellProfile::from_json_str(r#"{"schemaVersion":3,"from":{"module":"@me/desk"}}"#)
                .unwrap();
        paths.save("work", &profile).unwrap();
        paths.set_active("work").unwrap();
        let root_path = fixture.0.join("module.json");
        let source = fixture.0.join("source");
        fs::create_dir_all(&source).unwrap();
        fs::write(
            source.join("module.json"),
            r#"{"name":"@me/helpers","version":"1","mesh":{"apiVersion":"0.1","kind":"library"}}"#,
        )
        .unwrap();
        let mut transaction =
            PackageTransaction::begin(&fixture.0, PackageOwner::Cli, PackageOperation::Install)
                .unwrap();
        let installed = transaction
            .install_package(
                &root_path,
                source.to_str().unwrap(),
                None,
                true,
                InstallApproval {
                    allow_elevated: false,
                    allow_high: false,
                },
            )
            .unwrap();
        assert!(installed.graph.module("@me/desk").is_some());
        assert!(
            installed
                .graph
                .module("@me/helpers")
                .unwrap()
                .manifest_path
                .starts_with(fixture.0.join(".mesh-store"))
        );
        transaction.commit().unwrap();
        let mut transaction =
            PackageTransaction::begin(&fixture.0, PackageOwner::Shell, PackageOperation::Uninstall)
                .unwrap();
        let removed = transaction
            .uninstall_package(&root_path, "@me/helpers", false)
            .unwrap();
        assert!(removed.graph.module("@me/desk").is_some());
        assert!(removed.graph.module("@me/helpers").is_none());
        transaction.commit().unwrap();
        assert!(!fixture.0.join("modules/me/helpers").exists());
    }

    fn bundle_source(fixture: &Fixture, shell: bool) -> PathBuf {
        let source = fixture.0.join("distribution");
        for (dir, name, mesh) in [
            (
                "composition",
                "@me/studio",
                serde_json::json!({"apiVersion":"0.1","kind":"composition","compose":{}, "uses":{"modules":{"@me/studio-tools":"*"}}}),
            ),
            (
                "lib/tools",
                "@me/studio-tools",
                serde_json::json!({"apiVersion":"0.1","kind":"library"}),
            ),
        ] {
            fs::create_dir_all(source.join(dir)).unwrap();
            fs::write(
                source.join(dir).join("module.json"),
                serde_json::json!({
                    "name":name, "version":"1.0.0", "mesh": mesh
                })
                .to_string(),
            )
            .unwrap();
        }
        let mut bundle = serde_json::json!({
            "schemaVersion":1, "name":"@me/studio", "version":"2.1.0", "modules":["composition", "lib/tools"],
            "meshApi": ">=0.1"
        });
        if shell {
            bundle["shell"] = "@me/studio".into();
        }
        fs::write(source.join("bundle.json"), bundle.to_string()).unwrap();
        source
    }

    #[test]
    fn read_only_bundles_protect_member_ids_and_external_dependencies_on_force() {
        let fixture = Fixture::new();
        let root_path = fixture.0.join("module.json");
        fixture.module("base", serde_json::json!({"kind":"library"}));
        let source = bundle_source(&fixture, false);
        let descriptor = source.join("bundle.json");
        let mut contents: serde_json::Value =
            serde_json::from_slice(&fs::read(&descriptor).unwrap()).unwrap();
        contents["requires"] = serde_json::json!({"@me/base":"*"});
        fs::write(&descriptor, contents.to_string()).unwrap();
        let mut root = RootModuleGraphManifest::from_path(&root_path).unwrap();
        root.read_only_roots = vec![source.clone()];
        root.save(&root_path).unwrap();

        let tx =
            PackageTransaction::begin(&fixture.0, PackageOwner::Cli, PackageOperation::Install)
                .unwrap();
        let staged = tx.stage_package_source(source.to_str().unwrap()).unwrap();
        let message = tx
            .preview_install(&root_path, &staged)
            .unwrap_err()
            .to_string();
        assert!(message.contains("read-only root"), "{message}");
        tx.abort().unwrap();
        for (id, expected) in [
            ("@me/studio", "read-only root"),
            ("@me/studio-tools", "read-only root"),
            ("@me/base", "required by bundle @me/studio"),
        ] {
            let mut tx = PackageTransaction::begin(
                &fixture.0,
                PackageOwner::Cli,
                PackageOperation::Uninstall,
            )
            .unwrap();
            let message = tx
                .uninstall_package(&root_path, id, true)
                .err()
                .unwrap()
                .to_string();
            assert!(message.contains(expected), "{message}");
            tx.abort().unwrap();
            assert!(!fixture.0.join("mesh.lock").exists());
            assert!(descriptor.exists());
        }
    }

    #[test]
    fn bundle_install_review_and_removal_are_single_profile_and_lock_changes() {
        let fixture = Fixture::new();
        let paths = fixture.paths();
        paths.save("work", &ShellProfile::new()).unwrap();
        paths.set_active("work").unwrap();
        let source = bundle_source(&fixture, true);
        let root = fixture.0.join("module.json");
        let lock_path = fixture.0.join("mesh.lock");
        let mut tx =
            PackageTransaction::begin(&fixture.0, PackageOwner::Shell, PackageOperation::Install)
                .unwrap();
        let staged = tx.stage_package_source(source.to_str().unwrap()).unwrap();
        assert_eq!(staged.len(), 2);
        assert!(tx.preview_install(&root, &staged[..1]).is_err());
        let installed = tx
            .install_staged(&root, staged, None, false, InstallApproval::default())
            .unwrap();
        assert_eq!(installed.manifest.name, "@me/studio");
        assert_eq!(installed.dependencies[0].name, "@me/studio-tools");
        assert!(installed.plan.activate_composition);
        tx.commit().unwrap();
        let lock = MeshLock::from_path(&lock_path).unwrap();
        assert_eq!(lock.generation, 1);
        assert_eq!(lock.bundles["@me/studio"].version, "2.1.0");
        assert_eq!(
            lock.bundles["@me/studio"].members["@me/studio-tools"],
            "lib/tools"
        );
        assert_eq!(lock.composition.as_ref().unwrap().module, "@me/studio");
        let before = fs::read(&lock_path).unwrap();
        let profile = paths.load("work").unwrap();
        assert_eq!(profile.from.as_ref().unwrap().module, "@me/studio");
        let mut tx =
            PackageTransaction::begin(&fixture.0, PackageOwner::Cli, PackageOperation::Uninstall)
                .unwrap();
        assert!(
            tx.uninstall_package(&root, "@me/studio-tools", true)
                .is_err()
        );
        assert!(tx.uninstall_package(&root, "@me/studio", false).is_err());
        assert_eq!(before, fs::read(&lock_path).unwrap());
        let removed = tx.uninstall_package(&root, "@me/studio", true).unwrap();
        assert!(removed.active_profile_changed);
        assert!(removed.graph.module("@me/studio-tools").is_none());
        let published = MeshLock::from_path(&lock_path).unwrap().generation;
        assert_eq!(published, 2);
        tx.abort().unwrap();
        assert_eq!(before, fs::read(&lock_path).unwrap());
        assert_eq!(paths.load("work").unwrap().revision, profile.revision);
        assert!(fixture.graph().module("@me/studio-tools").is_some());
        let mut tx =
            PackageTransaction::begin(&fixture.0, PackageOwner::Shell, PackageOperation::Uninstall)
                .unwrap();
        tx.uninstall_package(&root, "@me/studio", true).unwrap();
        tx.commit().unwrap();
        let lock = MeshLock::from_path(&lock_path).unwrap();
        assert_eq!(lock.generation, published + 1);
        assert!(fixture.0.join(".mesh-store/activations/2/snapshot.json").is_file());
        assert!(!fixture.0.join("lock-history/mesh-2.lock").exists());
        assert!(lock.bundles.is_empty() && lock.modules.is_empty() && lock.composition.is_none());
        assert!(paths.load("work").unwrap().from.is_none());
        assert_eq!(paths.load("work").unwrap().revision, profile.revision + 1);
    }

    #[test]
    fn bundle_without_a_shell_never_selects_the_last_member() {
        let fixture = Fixture::new();
        let root = fixture.0.join("module.json");
        let source = bundle_source(&fixture, false);
        let mut tx =
            PackageTransaction::begin(&fixture.0, PackageOwner::Cli, PackageOperation::Install)
                .unwrap();
        let installed = tx
            .install_package(
                &root,
                source.to_str().unwrap(),
                None,
                false,
                InstallApproval::default(),
            )
            .unwrap();
        assert!(!installed.plan.activate_composition);
        assert!(installed.plan.profile.is_none());
        tx.commit().unwrap();
        let mut tx =
            PackageTransaction::begin(&fixture.0, PackageOwner::Shell, PackageOperation::Uninstall)
                .unwrap();
        tx.uninstall_package(&root, "@me/studio", false).unwrap();
        tx.commit().unwrap();
    }

    #[test]
    fn bundle_signature_covers_the_descriptor_and_each_member() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new();
        let source = bundle_source(&fixture, true);
        let key = fixture.0.join("key.der");
        let private =
            ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
                .unwrap();
        fs::write(&key, private.as_ref()).unwrap();
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
        let public = sign_module(&source, "publisher", &key).unwrap();
        assert!(source.join(BUNDLE_SIGNATURE_FILE).is_file());
        assert!(!source.join(MODULE_SIGNATURE_FILE).exists());
        let root_path = fixture.0.join("module.json");
        let mut root = RootModuleGraphManifest::from_path(&root_path).unwrap();
        let tx =
            PackageTransaction::begin(&fixture.0, PackageOwner::Cli, PackageOperation::Install)
                .unwrap();
        let staged = tx.stage_package_source(source.to_str().unwrap()).unwrap();
        assert!(tx.preview_install(&root_path, &staged).is_err());
        tx.abort().unwrap();
        root.trust_policy.keys.insert(
            "publisher".to_owned(),
            TrustedKey {
                algorithm: "ed25519".into(),
                public_key: public,
            },
        );
        root.save(&root_path).unwrap();
        let tx =
            PackageTransaction::begin(&fixture.0, PackageOwner::Cli, PackageOperation::Install)
                .unwrap();
        let staged = tx.stage_package_source(source.to_str().unwrap()).unwrap();
        tx.preview_install(&root_path, &staged).unwrap();
        fs::write(staged[0].path().join("edited"), "changed").unwrap();
        assert!(tx.preview_install(&root_path, &staged).is_err());
        fs::write(source.join("lib/tools/additional"), "changed").unwrap();
        let staged = tx.stage_package_source(source.to_str().unwrap()).unwrap();
        assert!(tx.preview_install(&root_path, &staged).is_err());
        assert!(!fixture.0.join("mesh.lock").exists());
        tx.abort().unwrap();
        fs::remove_file(source.join("lib/tools/additional")).unwrap();
        let mut tx =
            PackageTransaction::begin(&fixture.0, PackageOwner::Cli, PackageOperation::Install)
                .unwrap();
        tx.install_package(
            &root_path,
            source.to_str().unwrap(),
            None,
            true,
            InstallApproval::default(),
        )
        .unwrap();
        tx.commit().unwrap();
        assert!(!fixture.graph().diagnostics().iter().any(|d| matches!(
            d.status.as_str(),
            "trust_policy_blocked" | "signature_invalid"
        )));
        let mut root = RootModuleGraphManifest::from_path(&root_path).unwrap();
        root.trust_policy.keys.clear();
        root.save(&root_path).unwrap();
        let graph = fixture.graph();
        for id in ["@me/studio", "@me/studio-tools"] {
            assert!(
                graph.diagnostics().iter().any(|d| d.module_id == id
                    && d.status == "signature_invalid"
                    && d.message.contains("bundle @me/studio")),
                "{:?}",
                graph.diagnostics()
            );
        }
    }

    #[test]
    fn bundle_rejects_escaping_overlapping_ambiguous_or_incomplete_sources() {
        let fixture = Fixture::new();
        let source = bundle_source(&fixture, true);
        let path = source.join("bundle.json");
        let base: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let tx =
            PackageTransaction::begin(&fixture.0, PackageOwner::Shell, PackageOperation::Install)
                .unwrap();
        for (field, invalid) in [
            ("modules", serde_json::json!([])),
            ("modules", serde_json::json!(["../"])),
            ("modules", serde_json::json!(["lib", "lib/tools"])),
            ("modules", serde_json::json!(["lib/tools", "lib/tools"])),
            ("modules", serde_json::json!(["/lib/tools"])),
            ("modules", serde_json::json!(["lib/./tools"])),
            ("modules", serde_json::json!(["composition", ".git"])),
            ("name", serde_json::json!("@mesh/studio")),
            ("name", serde_json::json!("@me/stud")),
            ("shell", serde_json::json!("@me/studio-tools")),
            ("shell", serde_json::json!("@me/missing")),
            ("requires", serde_json::json!({"@me/missing":"*"})),
            ("postinstall", serde_json::json!("echo hi")),
            ("meshApi", serde_json::json!(">=9000")),
        ] {
            let mut bad = base.clone();
            bad[field] = invalid;
            fs::write(&path, bad.to_string()).unwrap();
            let result = tx
                .stage_package_source(source.to_str().unwrap())
                .map_err(|e| e.to_string())
                .and_then(|sources| {
                    tx.preview_install(&fixture.0.join("module.json"), &sources)
                        .map_err(|e| e.to_string())
                });
            assert!(result.is_err(), "accepted {bad}");
        }
        fs::write(&path, base.to_string()).unwrap();
        std::os::unix::fs::symlink(&fixture.0, source.join("escape")).unwrap();
        assert!(tx.stage_package_source(source.to_str().unwrap()).is_err());
        assert!(!fixture.0.join("mesh.lock").exists());
    }

    #[test]
    fn failed_install_activation_restores_source_profiles_and_inventory() {
        let fixture = Fixture::new();
        let paths = fixture.paths();
        paths.save("work", &ShellProfile::new()).unwrap();
        paths.set_active("work").unwrap();
        let root_path = fixture.0.join("module.json");
        let root_before = fs::read(&root_path).unwrap();
        let profile_before = fs::read(paths.profile_path("work").unwrap()).unwrap();
        let source = fixture.0.join("source");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("module.json"), serde_json::json!({"name":"@me/new-panel","version":"1","mesh":{
            "apiVersion":"0.1","kind":"ui","entry":"main.mesh","surface":{"anchor":"top"},"uses":{"modules":{"@me/missing":"*"}}
        }}).to_string()).unwrap();
        fs::write(source.join("main.mesh"), "<template><box/></template>").unwrap();
        let mut transaction =
            PackageTransaction::begin(&fixture.0, PackageOwner::Cli, PackageOperation::Install)
                .unwrap();
        assert!(
            transaction
                .install_package(
                    &root_path,
                    source.to_str().unwrap(),
                    None,
                    false,
                    InstallApproval {
                        allow_elevated: false,
                        allow_high: false
                    }
                )
                .is_err()
        );
        transaction.abort().unwrap();
        assert_eq!(fs::read(&root_path).unwrap(), root_before);
        assert_eq!(
            fs::read(paths.profile_path("work").unwrap()).unwrap(),
            profile_before
        );
        assert!(!fixture.0.join("modules/me/new-panel").exists());
        assert!(!fixture.0.join(".mesh-package-transaction.json").exists());
    }

    #[test]
    fn uninstall_refuses_an_inferred_active_provider_without_an_explicit_binding() {
        let fixture = Fixture::new();
        fixture.module(
            "audio",
            serde_json::json!({"kind":"backend","entry":"main.luau",
            "interfaces":[{"name":"me.audio","version":"1","contract":{}}],
            "implements":[{"interface":"me.audio","version":"1"}]}),
        );
        let error = fixture.plan("@me/audio", false).err().unwrap().to_string();
        assert!(error.contains("active backend"), "{error}");
        assert!(fixture.0.join("modules/audio/module.json").exists());
    }

    #[test]
    fn install_refuses_a_module_that_needs_a_newer_runtime() {
        let fixture = Fixture::new();
        let source = fixture.0.join("incoming");
        fs::create_dir_all(&source).unwrap();
        fs::write(
            source.join("module.json"),
            serde_json::json!({"name":"@me/future","version":"1.0.0","mesh":{
                "apiVersion":"0.1","minRuntime":RUNTIME_REVISION + 1,"kind":"ui","entry":"main.mesh"}})
            .to_string(),
        )
        .unwrap();
        fs::write(source.join("main.mesh"), "<template><box/></template>").unwrap();

        let mut transaction =
            PackageTransaction::begin(&fixture.0, PackageOwner::Cli, PackageOperation::Install)
                .unwrap();
        let error = transaction
            .install_package(
                &fixture.0.join("module.json"),
                source.to_str().unwrap(),
                None,
                true,
                InstallApproval::default(),
            )
            .err()
            .expect("a binary must not install what it cannot run");
        assert!(
            matches!(
                &error,
                PackageInstallError::Manifest(ModuleManifestError::RuntimeTooOld {
                    module_id,
                    required,
                    ..
                }) if module_id == "@me/future" && *required == RUNTIME_REVISION + 1
            ),
            "{error}"
        );
        transaction.abort().unwrap();
        assert!(!fixture.0.join("modules/future").exists());
        assert!(fixture.graph().module("@me/future").is_none());
    }

    #[test]
    fn install_profile_plans_are_revision_checked_and_placement_driven() {
        let fixture = Fixture::new();
        let panel = fixture.module(
            "panel",
            serde_json::json!({"kind":"ui","entry":"main.mesh","surface":{"anchor":"top"}}),
        );
        fixture.paths().save("work", &ShellProfile::new()).unwrap();
        fixture.paths().set_active("work").unwrap();
        let graph = fixture.graph();
        let manifests = graph
            .modules()
            .into_iter()
            .map(|node| (*node.manifest).clone())
            .collect::<Vec<_>>();
        let root = RootModuleGraphManifest::from_path(&fixture.0.join("module.json")).unwrap();
        let plan = InstallPlan::prepare(
            root.clone(),
            &fixture.paths(),
            &panel,
            &manifests,
            None,
            false,
        )
        .unwrap();
        assert_eq!(plan.profile.as_ref().unwrap().0, "work");
        assert!(
            plan.profile
                .as_ref()
                .unwrap()
                .1
                .roots
                .contains_key("@me/panel#default")
        );
        let available =
            InstallPlan::prepare(root, &fixture.paths(), &panel, &manifests, None, true).unwrap();
        assert!(available.profile.is_none());
        fixture
            .paths()
            .save_if_revision("work", &ShellProfile::new(), 0)
            .unwrap();
        let mut transaction =
            PackageTransaction::begin(&fixture.0, PackageOwner::Cli, PackageOperation::Install)
                .unwrap();
        assert!(
            plan.persist_profile(&mut transaction, &fixture.paths())
                .is_err()
        );
        transaction.abort().unwrap();
        assert_eq!(fixture.paths().load("work").unwrap().revision, 1);
    }
}

#[cfg(test)]
mod inherited_removal_tests {
    use super::*;
    #[test]
    fn invalid_removal_module_ids_are_rejected_when_loading_profiles() {
        assert!(
            ShellProfile::from_json_str(
                r#"{"schemaVersion":3,"removeBackgroundServices":["../audio"]}"#
            )
            .is_err()
        );
        assert!(
            ShellProfile::from_json_str(r#"{"schemaVersion":3,"removeProviders":[""]}"#).is_err()
        );
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PackageInstallError {
    #[error(transparent)]
    Manifest(#[from] ModuleManifestError),
    #[error(transparent)]
    Review(#[from] InstallReviewError),
}

pub struct InstalledPackage {
    pub manifest: ModuleManifest,
    pub bundle: Option<StagedBundle>,
    /// Modules installed because `manifest` needs them.
    pub dependencies: Vec<ModuleManifest>,
    pub destination: PathBuf,
    pub modules_dir: PathBuf,
    pub graph: InstalledModuleGraph,
    pub plan: InstallPlan,
}

impl PackageTransaction {
    /// Stage, review and persist an installation under this transaction's
    /// journal. The caller commits after offline selection or live preparation;
    /// an error leaves rollback to the transaction's abort/Drop boundary.
    pub fn install_package(
        &mut self,
        root_path: &Path,
        source: &str,
        profile_id: Option<&str>,
        available_only: bool,
        approval: InstallApproval,
    ) -> Result<InstalledPackage, PackageInstallError> {
        let staged = self.stage_package_source(source)?;
        self.install_staged(root_path, staged, profile_id, available_only, approval)
    }

    /// Install `request` (`@scope/name[@range]`) and every module it needs
    /// from a registry, as one change: one lock generation, or nothing.
    /// Dependencies become available without being added to the profile.
    pub fn install_registry_plan(
        &mut self,
        root_path: &Path,
        plan: &RegistryPlan,
        profile_id: Option<&str>,
        available_only: bool,
        approval: InstallApproval,
    ) -> Result<InstalledPackage, PackageInstallError> {
        let staged = self.stage_registry_modules(&plan.steps)?;
        self.install_staged(root_path, staged, profile_id, available_only, approval)
    }

    /// Inspect an entire staged install, including permissions supplied by
    /// other modules in the same plan. Nothing is placed or approved.
    pub fn preview_install(
        &self,
        root_path: &Path,
        staged: &[StagedModuleSource],
    ) -> Result<Vec<(ModuleManifest, InstallReview)>, PackageInstallError> {
        let root = RootModuleGraphManifest::from_path(root_path)?;
        let config_dir = root_path.parent().ok_or_else(|| {
            ModuleManifestError::Validation("root module graph has no parent directory".into())
        })?;
        let graph = load_authoring_snapshot(root_path)?;
        let lock = MeshLock::load_or_default(&config_dir.join("mesh.lock"))?;
        Self::review_against(&root, config_dir, &graph, &lock, staged)
    }

    fn review_against(
        root: &RootModuleGraphManifest,
        config_dir: &Path,
        graph: &InstalledModuleGraph,
        lock: &MeshLock,
        staged: &[StagedModuleSource],
    ) -> Result<Vec<(ModuleManifest, InstallReview)>, PackageInstallError> {
        let mut packages = Vec::with_capacity(staged.len());
        let installed = graph
            .modules()
            .into_iter()
            .map(|node| (node.id.clone(), node.manifest.version.clone()))
            .collect();
        let mut catalog = graph.capability_catalog().clone();
        for staged in staged {
            let manifest = ModuleManifest::from_path(&staged.path().join("module.json"))?;
            graph.check_writable_package(&manifest.name)?;
            if let Some(bundle) = staged.bundle() {
                graph.check_writable_package(&bundle.name)?;
            }
            catalog = candidate_catalog(&catalog, &manifest);
            let destination = root.package_destination(config_dir, &manifest.name)?;
            if destination.exists() {
                return Err(ModuleManifestError::Validation(format!(
                    "module {} is already installed at {}",
                    manifest.name,
                    destination.display()
                ))
                .into());
            }
            packages.push((staged, manifest));
        }
        super::bundle::check_install_set(&packages, lock, &installed, &root.trust_policy)?;
        packages
            .into_iter()
            .map(|(source, manifest)| {
                let review = super::install_review::inspect_install(
                    &root.trust_policy,
                    source.path(),
                    &manifest,
                    source.source().is_remote(),
                    &catalog,
                )?;
                Ok((manifest, review))
            })
            .collect()
    }

    /// Review and place `staged`. The last module is the requested one.
    pub fn install_staged(
        &mut self,
        root_path: &Path,
        staged: Vec<StagedModuleSource>,
        profile_id: Option<&str>,
        available_only: bool,
        approval: InstallApproval,
    ) -> Result<InstalledPackage, PackageInstallError> {
        let mut root = RootModuleGraphManifest::from_path(root_path)?;
        let config_dir = root_path.parent().ok_or_else(|| {
            ModuleManifestError::Validation("root module graph has no parent directory".into())
        })?;
        let modules_dir = root.writable_modules_dir(config_dir);
        let current = load_authoring_snapshot(root_path)?;
        let mut lock = MeshLock::load_or_default(&config_dir.join("mesh.lock"))?;
        let reviewed = Self::review_against(&root, config_dir, &current, &lock, &staged)?;
        // Until publication, discovery still belongs to the old generation.
        // Plan against the reviewed manifests without mixing both inventories.
        let mut manifests = current
            .modules()
            .into_iter()
            .map(|node| (*node.manifest).clone())
            .collect::<Vec<_>>();
        drop(current);
        let mut packages = Vec::with_capacity(staged.len());
        for (source, (manifest, review)) in staged.into_iter().zip(reviewed) {
            review.require_approval(&manifest.name, approval)?;
            let destination = root.package_destination(config_dir, &manifest.name)?;
            root = InstallPlan::prepare_inventory(root, &manifest, &destination, &modules_dir)?;
            manifests.push(manifest.clone());
            packages.push((source, manifest, destination));
        }
        let paths = ProfilePaths::from_root_graph(root_path)?;
        let (source, requested, _) = packages
            .last()
            .ok_or_else(|| ModuleManifestError::Validation("there is nothing to install".into()))?;
        let bundle = source.bundle().cloned();
        let available_only =
            available_only || bundle.as_ref().is_some_and(|b| b.locked.shell.is_none());
        let plan = InstallPlan::prepare(
            root,
            &paths,
            requested,
            &manifests,
            profile_id,
            available_only,
        )?;
        for (staged, _, destination) in &packages {
            self.place_staged_module(staged, destination)?;
        }
        self.save_root(root_path, &plan.root)?;
        plan.persist_profile(self, &paths)?;
        for (staged, manifest, destination) in &packages {
            if let Some(bundle) = staged.bundle() {
                lock.bundles
                    .entry(bundle.name.clone())
                    .or_insert_with(|| bundle.locked.clone());
            }
            lock.upsert_module(
                manifest,
                destination,
                staged.source(),
                staged.revision(),
                &manifests,
                plan.activate_composition && manifest.name == requested.name,
            )?;
        }
        self.save_lock(&mut lock, &plan.root, &modules_dir)?;
        let graph = load_authoring_snapshot(root_path)?;
        for (_, manifest, _) in &packages {
            if !graph.module(&manifest.name).is_some_and(|node| {
                node.kind == manifest.mesh.kind && node.manifest.version == manifest.version
            }) {
                return Err(ModuleManifestError::Validation(format!(
                    "installed module {} was not discovered with the expected kind and version",
                    manifest.name
                ))
                .into());
            }
        }
        let (_, manifest, destination) = packages.pop().expect("a requested module was reviewed");
        Ok(InstalledPackage {
            manifest,
            bundle,
            dependencies: packages
                .into_iter()
                .map(|(_, manifest, _)| manifest)
                .collect(),
            destination,
            modules_dir,
            graph,
            plan,
        })
    }
}

pub struct UninstalledPackage {
    pub graph: InstalledModuleGraph,
    pub active_profile_changed: bool,
    pub active_profile_id: Option<String>,
}

impl PackageTransaction {
    /// Validate every removal decision, then journal source/profile/lock changes.
    /// The returned graph reflects the newly published durable generation.
    pub fn uninstall_package(
        &mut self,
        root_path: &Path,
        module_id: &str,
        force: bool,
    ) -> Result<UninstalledPackage, ModuleManifestError> {
        let root = RootModuleGraphManifest::from_path(root_path)?;
        let config_dir = root_path.parent().ok_or_else(|| {
            ModuleManifestError::Validation("root module graph has no parent directory".into())
        })?;
        let modules_dir = root.writable_modules_dir(config_dir);
        let graph = load_authoring_snapshot(root_path)?;
        let paths = ProfilePaths::from_root_graph(root_path)?;
        let active_profile_id = paths.active_profile_id()?;
        let lock_path = config_dir.join("mesh.lock");
        let mut lock = MeshLock::load_or_default(&lock_path)?;
        let plan =
            UninstallPlan::prepare(root, &graph, &lock, &paths, &modules_dir, module_id, force)?;
        plan.persist(self, root_path, &paths)?;
        let mut changed = lock.bundles.remove(module_id).is_some();
        for id in &plan.removed {
            changed |= lock.modules.remove(id).is_some();
        }
        if lock
            .composition
            .as_ref()
            .is_some_and(|composition| plan.removed.contains(&composition.module))
        {
            lock.composition = None;
            changed = true;
        }
        lock.refresh_metadata(
            graph
                .modules()
                .into_iter()
                .filter(|node| !plan.removed.contains(&node.id))
                .map(|node| &*node.manifest),
        );
        if changed || lock_path.exists() {
            self.save_lock(&mut lock, &plan.root, &modules_dir)?;
        }
        let graph = load_authoring_snapshot(root_path)?;
        if let Some(id) = plan.removed.iter().find(|id| graph.module(id).is_some()) {
            return Err(ModuleManifestError::Validation(format!(
                "uninstall would reactivate another copy of {id}. Rename or remove the duplicate source first"
            )));
        }
        Ok(UninstalledPackage {
            graph,
            active_profile_changed: plan.active_profile_changed,
            active_profile_id,
        })
    }
}
