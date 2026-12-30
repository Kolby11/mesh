use super::super::*;
use super::PendingControlPlaneCommit;

const THEME_RELOAD_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);
const SHELL_SETTINGS_RELOAD_POLL_INTERVAL: std::time::Duration =
    std::time::Duration::from_millis(500);

const THEME_DETAIL_CACHE_BYTES: u64 = 8 * 1024 * 1024;

#[cfg(test)]
thread_local! {
    pub(in crate::shell) static THEME_PAYLOAD_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Everything the theme service payload is built from. Settings and catalog
/// facts can change without a new theme revision.
#[derive(Clone, PartialEq)]
pub(in crate::shell) struct ThemePayloadInputs {
    theme: (String, u64),
    graph_revision: Option<u64>,
    durable_revision: DurableControlPlaneRevision,
    source_fingerprint: Option<u64>,
    active_profile: Option<String>,
    resource_revision: u64,
    mode_policy: mesh_core_theme::ThemeModePolicy,
    icon_pack: Option<String>,
    font_family: Option<String>,
    backdrop: Option<String>,
    backdrop_ready: bool,
    sound_theme: Option<String>,
}

type CachedThemeDetails<K> = Option<(K, mesh_core_theme::transport::PreparedDetails)>;

fn remember_theme_details<K>(
    cached: &mut CachedThemeDetails<K>,
    inputs: K,
    prepared: &mesh_core_theme::transport::PreparedDetails,
) {
    *cached = (prepared.descriptor()["bytes"].as_u64().unwrap_or(u64::MAX)
        <= THEME_DETAIL_CACHE_BYTES)
        .then(|| (inputs, prepared.clone()));
}

fn prepared_theme_details<K: PartialEq>(
    cached: &mut CachedThemeDetails<K>,
    inputs: K,
    build: impl FnOnce() -> mesh_core_theme::transport::PreparedDetails,
) -> mesh_core_theme::transport::PreparedDetails {
    if let Some((known, prepared)) = cached
        && *known == inputs
    {
        return prepared.clone();
    }
    let prepared = build();
    remember_theme_details(cached, inputs, &prepared);
    prepared
}

fn profile_shell_theme_object(
    settings: &mut serde_json::Value,
) -> &mut serde_json::Map<String, serde_json::Value> {
    let object = settings
        .as_object_mut()
        .expect("profile shell settings must be an object");
    if !object
        .get("theme")
        .is_some_and(serde_json::Value::is_object)
    {
        object.insert("theme".into(), serde_json::json!({}));
    }
    object
        .get_mut("theme")
        .and_then(serde_json::Value::as_object_mut)
        .expect("theme settings object was just initialized")
}

fn set_profile_theme_selection(settings: &mut serde_json::Value, theme_id: &str) {
    if !settings.is_object() {
        *settings = serde_json::json!({});
    }
    let theme = profile_shell_theme_object(settings);
    theme.insert("active".into(), serde_json::Value::String(theme_id.into()));
    theme.remove("mode");
}

fn set_profile_theme_mode(settings: &mut serde_json::Value, mode: &str) {
    if !settings.is_object() {
        *settings = serde_json::json!({});
    }
    let theme = profile_shell_theme_object(settings);
    theme.insert("mode".into(), serde_json::Value::String(mode.into()));
}

pub(in crate::shell) use mesh_core_frontend_shell_adapter::ThemeScope;

/// Where a theme selection is written. Without an explicit scope the choice
/// stays where the current value lives: in the profile when it pins its own
/// theme, otherwise in the shared settings every shell follows. `Profile`
/// pins; `User` releases a pin, so the shell follows the shared choice again.
fn theme_write_target(
    profile: Option<&mut mesh_core_module::package::ShellProfile>,
    scope: Option<ThemeScope>,
) -> Option<&mut mesh_core_module::package::ShellProfile> {
    let profile = profile?;
    let pinned = mesh_core_module::package::profile_pins_theme(profile);
    match scope {
        Some(ThemeScope::Profile) => Some(profile),
        None if pinned => Some(profile),
        Some(ThemeScope::User) | None => {
            if pinned {
                release_profile_theme(profile);
            }
            None
        }
    }
}

/// Most user token overrides one `set_tokens` call may write.
const MAX_TOKEN_PATCH_ENTRIES: usize = 64;

/// Apply a token patch to one sparse override layer. A value sets the
/// override and `null` removes it.
fn patch_theme_tokens(
    shell: &mut serde_json::Value,
    layer: &str,
    patch: &serde_json::Map<String, serde_json::Value>,
) {
    if !shell.is_object() {
        *shell = serde_json::json!({});
    }
    let shell = shell.as_object_mut().expect("shell settings are an object");
    let theme = shell
        .entry("theme")
        .or_insert_with(|| serde_json::json!({}));
    if !theme.is_object() {
        *theme = serde_json::json!({});
    }
    let theme = theme.as_object_mut().expect("theme settings are an object");
    let tokens = theme
        .entry(layer)
        .or_insert_with(|| serde_json::json!({}));
    if !tokens.is_object() {
        *tokens = serde_json::json!({});
    }
    let tokens = tokens
        .as_object_mut()
        .expect("token overrides are an object");
    for (name, value) in patch {
        if value.is_null() {
            tokens.remove(name);
        } else {
            tokens.insert(name.clone(), value.clone());
        }
    }
    if tokens.is_empty() {
        theme.remove(layer);
    }
    if theme.is_empty() {
        shell.remove("theme");
    }
}

fn release_profile_theme(profile: &mut mesh_core_module::package::ShellProfile) {
    let Some(shell) = profile
        .settings
        .get_mut(mesh_core_config::SHELL_NAMESPACE)
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    // The user stylesheet and context are not part of the pinned look.
    let kept = ["stylesheet", "context"]
        .into_iter()
        .filter_map(|key| Some((key.to_owned(), shell.get("theme")?.get(key)?.clone())))
        .collect::<serde_json::Map<_, _>>();
    shell.remove("theme");
    if !kept.is_empty() {
        shell.insert("theme".into(), kept.into());
    }
    if shell.is_empty() {
        profile.settings.remove(mesh_core_config::SHELL_NAMESPACE);
    }
}

/// A validated settings candidate that has not crossed its durable commit
/// boundary yet. Theme and locale preparation consume this value before any
/// live shell state changes, so a rejected candidate cannot leave persistence
/// and runtime state divergent.
#[derive(Debug)]
pub(in crate::shell) struct ControlPlaneSettingsCandidate {
    pub(in crate::shell) store: SettingsStore,
    pub(in crate::shell) shared_revision: u64,
    /// The shared document, when a mutation under an active profile changed
    /// it (a theme choice that follows the user across shells).
    pub(in crate::shell) shared_update: Option<SettingsStore>,
    pub(in crate::shell) profile_commit: Option<ProfileSettingsCommit>,
}

#[derive(Debug)]
pub(in crate::shell) struct ProfileSettingsCommit {
    paths: mesh_core_module::package::ProfilePaths,
    profile_id: String,
    profile: mesh_core_module::package::ShellProfile,
    expected_revision: u64,
    changed: bool,
}

#[derive(Debug)]
pub(in crate::shell) struct ControlPlaneSettingsCommit {
    pub(in crate::shell) store: SettingsStore,
    pub(in crate::shell) revision: DurableControlPlaneRevision,
    /// The profile document this commit wrote, so graph reconciliation does not
    /// mistake the shell's own write for an external authoring change and
    /// reactivate every surface.
    pub(in crate::shell) profile_authoring: Option<(String, serde_json::Value)>,
}

fn persist_control_plane_settings(
    candidate: ControlPlaneSettingsCandidate,
) -> Result<ControlPlaneSettingsCommit, ShellRunError> {
    let ControlPlaneSettingsCandidate {
        mut store,
        shared_revision,
        shared_update,
        profile_commit,
    } = candidate;
    let shared = SettingsStore::load_from(store.path())
        .map_err(|error| ShellRunError::Package(format!("failed to reload settings: {error}")))?;
    shared
        .check_revision(shared_revision)
        .map_err(|error| ShellRunError::Package(error.to_string()))?;

    let mut profile_authoring = None;
    let revision = if let Some(commit) = profile_commit {
        let mut committed_shared = shared_revision;
        if let Some(mut shared) = shared_update {
            shared
                .save_if_revision(shared_revision)
                .map_err(|error| ShellRunError::Package(error.to_string()))?;
            committed_shared = shared.revision();
        }
        let profile_revision = if commit.changed || committed_shared == shared_revision {
            commit
                .paths
                .save_if_revision(
                    &commit.profile_id,
                    &commit.profile,
                    commit.expected_revision,
                )
                .map_err(|error| ShellRunError::Package(error.to_string()))?
                .revision
        } else {
            commit.expected_revision
        };
        profile_authoring = commit
            .paths
            .load(&commit.profile_id)
            .ok()
            .and_then(|saved| serde_json::to_value(saved).ok())
            .map(|value| (commit.profile_id.clone(), value));
        DurableControlPlaneRevision::new(committed_shared, Some(profile_revision))
    } else {
        store
            .save_if_revision(shared_revision)
            .map_err(|error| ShellRunError::Package(error.to_string()))?;
        DurableControlPlaneRevision::new(store.revision(), None)
    };

    Ok(ControlPlaneSettingsCommit {
        store,
        revision,
        profile_authoring,
    })
}

pub(super) fn theme_source_fingerprint_for(
    settings: &mesh_core_config::ShellSettings,
    graph: &InstalledModuleGraph,
) -> Result<u64, mesh_core_theme::ThemeError> {
    let descriptor = graph
        .theme_catalog()
        .get(&settings.theme.active)
        .ok_or_else(|| mesh_core_theme::ThemeError::NotFound(settings.theme.active.clone()))?;
    let mode = selected_theme_mode(settings, descriptor)?;
    if descriptor.mode(&mode).is_none() {
        return Err(mesh_core_theme::ThemeError::Composition(format!(
            "theme '{}' has no mode '{mode}'",
            descriptor.id
        )));
    }
    graph.theme_catalog().pack_fingerprint(&descriptor.id, &mode)
}

fn theme_source_fingerprint(shell: &Shell) -> Result<u64, mesh_core_theme::ThemeError> {
    let graph = shell.installed_module_graph.as_ref().ok_or_else(|| {
        mesh_core_theme::ThemeError::NotFound(shell.settings.theme.active.clone())
    })?;
    theme_source_fingerprint_for(&shell.settings, graph)
}

fn theme_preview_palette(theme: &mesh_core_theme::Theme) -> serde_json::Value {
    let color = |name: &str, fallback: &str| {
        theme
            .token(name)
            .map(ToString::to_string)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| fallback.to_string())
    };
    let surface = color("color.surface", "transparent");
    let on_surface = color("color.on-surface", "currentcolor");

    serde_json::json!({
        "surface": surface,
        "surface_container_low": color("color.surface-container-low", &surface),
        "surface_container_high": color("color.surface-container-high", &surface),
        "primary": color("color.primary", &on_surface),
        "outline_variant": color("color.outline-variant", &on_surface),
        "on_surface": on_surface,
    })
}

fn system_resources_json(
    settings: &ShellSettings,
    resources: &mesh_core_resources::SystemResourceCatalog,
    sounds: &mesh_core_resources::SoundRegistry,
    preferred_sounds: &[&str],
) -> serde_json::Value {
    serde_json::json!({
        "sound_theme": settings.sounds.theme,
        "active_sound_theme": sounds.effective_chain(preferred_sounds).first(),
        "sound_themes": sounds.themes(),
        "active_icon_theme": settings.icons.default_pack,
        "active_font_family": settings.fonts.ui_family,
        "icon_themes": resources.icon_themes.iter().filter(|theme| !theme.hidden).map(|theme| serde_json::json!({
            "id": theme.id,
            "name": theme.name,
            "path": theme.path,
            "inherits": theme.inherits,
        })).collect::<Vec<_>>(),
        "font_revision": format!("{:016x}", resources.revision),
        "font_total": resources.font_families.len(),
        "font_families": resources.font_families.iter().take(24).map(|family| serde_json::json!({
            "name": family.name,
            "face_count": family.face_count,
            "monospace": family.monospace,
        })).collect::<Vec<_>>(),
    })
}

/// The complete document of the last published theme change, written out when
/// an event or a reader first needs it: it lists every token, and most changes
/// have neither.
pub(in crate::shell) type ThemeChangeDetails = Arc<
    std::sync::LazyLock<
        mesh_core_theme::transport::PreparedDetails,
        Box<dyn FnOnce() -> mesh_core_theme::transport::PreparedDetails + Send>,
    >,
>;

#[derive(Clone)]
struct ThemeChange {
    snapshot: Arc<mesh_core_theme::ThemeSnapshot>,
    previous: Arc<mesh_core_theme::ThemeSnapshot>,
    mode_policy: serde_json::Value,
    modes: serde_json::Value,
    durable_revision: String,
}

impl ThemeChange {
    fn revision(&self) -> String {
        format!("{:016x}", self.snapshot.revision)
    }

    fn document(&self) -> serde_json::Value {
        let snapshot = &self.snapshot;
        let changed_tokens = snapshot
            .changed_token_names(&self.previous)
            .iter()
            .map(|name| {
                serde_json::json!({
                    "name": name,
                    "value": snapshot.tokens.get(name),
                    "provenance": snapshot.provenance.get(name),
                })
            })
            .collect::<Vec<_>>();
        serde_json::json!({
            "theme_id": snapshot.id,
            "mode": snapshot.mode,
            "mode_policy": self.mode_policy,
            "modes": self.modes,
            "color_scheme": snapshot.color_scheme,
            "contrast": snapshot.contrast,
            "revision": self.revision(),
            "durable_revision": self.durable_revision,
            "tokens": snapshot.tokens,
            "provenance": snapshot.provenance,
            "changed_token_count": changed_tokens.len(),
            "changed_tokens": changed_tokens,
        })
    }
}

impl Shell {
    pub(in crate::shell) fn read_theme_details(
        &self,
        payload: &serde_json::Value,
    ) -> serde_json::Value {
        let mut documents = self.theme_detail_documents.borrow_mut();
        if let Some(published) = &documents.published
            && payload["revision"] == published.descriptor()["revision"]
        {
            return published.read(payload);
        }
        let snapshot =
            prepared_theme_details(&mut documents.snapshot, self.theme_payload_inputs(), || {
                mesh_core_theme::transport::PreparedDetails::new(&self.full_theme_service_payload())
            });
        // Subscribers page through the snapshot after every theme change;
        // comparing it first leaves the change document unbuilt.
        if payload["revision"] != snapshot.descriptor()["revision"]
            && let Some(change) = &self.last_theme_change_details
            && payload["revision"] == change.descriptor()["revision"]
        {
            return change.read(payload);
        }
        snapshot.read(payload)
    }

    pub(in crate::shell) fn list_theme_font_families(
        &self,
        payload: &serde_json::Value,
    ) -> serde_json::Value {
        let resources = &self.resource_snapshot.host_catalog;
        let offset = payload
            .get("offset")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let limit = payload
            .get("limit")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(24)
            .clamp(1, 24);
        let offset = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(resources.font_families.len());
        let end = offset
            .saturating_add(limit as usize)
            .min(resources.font_families.len());
        serde_json::json!({
            "ok": true,
            "status": "applied",
            "families": resources.font_families[offset..end].iter().map(|family| serde_json::json!({
                "name": family.name,
                "face_count": family.face_count,
                "monospace": family.monospace,
            })).collect::<Vec<_>>(),
            "next_offset": (end < resources.font_families.len()).then_some(end),
            "total": resources.font_families.len(),
            "revision": format!("{:016x}", resources.revision),
        })
    }

    /// Prepare a shared or active-profile settings candidate. The closure
    /// receives the shared candidate when no profile is active, otherwise it
    /// receives the sparse profile override that owns the write.
    pub(in crate::shell) fn prepare_control_plane_settings<F>(
        &self,
        mutate: F,
    ) -> Result<ControlPlaneSettingsCandidate, ShellRunError>
    where
        F: FnOnce(
            &mut SettingsStore,
            Option<&mut mesh_core_module::package::ShellProfile>,
        ) -> Result<(), ShellRunError>,
    {
        if self.composition_editor.previewing() {
            return Err(ShellRunError::Package("confirm or cancel the live composition preview first".into()));
        }
        let shared_path = self.settings_watch.path.clone();
        let mut shared = SettingsStore::load_from(&shared_path)
            .map_err(|error| ShellRunError::Package(format!("failed to load settings: {error}")))?;
        let shared_revision = shared.revision();
        let mut profile_commit = if let Some(profile_id) = self.active_profile_id.clone() {
            let paths = mesh_core_module::package::ProfilePaths::from_root_graph(
                &self.installed_module_graph_path(),
            )
            .map_err(|error| ShellRunError::Package(error.to_string()))?;
            let profile = paths
                .load(&profile_id)
                .map_err(|error| ShellRunError::Package(error.to_string()))?;
            Some((paths, profile_id, profile))
        } else {
            None
        };

        let shared_before = shared.to_value();
        let profile_before = profile_commit
            .as_ref()
            .map(|(_, _, profile)| serde_json::to_value(profile).ok());
        mutate(
            &mut shared,
            profile_commit.as_mut().map(|(_, _, profile)| profile),
        )?;

        let (mut store, shared_update, profile_commit) = if let Some((paths, profile_id, profile)) =
            profile_commit
        {
            // The sparse profile is what gets written, but the live store must
            // keep its composition's settings (instance props, surfaces),
            // exactly as startup and profile switches resolve them.
            let effective = match self.installed_module_graph.as_ref() {
                Some(graph) => super::super::discovery::resolve_profile(&profile, graph)
                    .map_err(|error| ShellRunError::Package(error.to_string()))?,
                None => profile.clone(),
            };
            let store = super::super::discovery::effective_profile_settings(
                shared.clone(),
                Some(&effective),
            )
            .map_err(|error| ShellRunError::Package(error.to_string()))?;
            let changed = profile_before != Some(serde_json::to_value(&profile).ok());
            let shared_update = (shared.to_value() != shared_before).then_some(shared);
            let expected_revision = profile.revision;
            (
                store,
                shared_update,
                Some(ProfileSettingsCommit {
                    paths,
                    profile_id,
                    profile,
                    expected_revision,
                    changed,
                }),
            )
        } else {
            (shared, None, None)
        };

        if let Some(graph) = self.installed_module_graph.as_ref() {
            super::super::discovery::register_graph_settings_schemas(&mut store, graph)
                .map_err(|error| ShellRunError::Package(error.to_string()))?;
        }

        Ok(ControlPlaneSettingsCandidate {
            store,
            shared_revision,
            shared_update,
            profile_commit,
        })
    }

    /// Commit a prepared candidate through the owning file's revision check.
    /// Durable serialization and fsync happen on a worker while the shell loop
    /// continues processing compositor and component work. The completion
    /// message is the acknowledgement that permits the live snapshot swap.
    pub(in crate::shell) fn commit_control_plane_settings(
        &mut self,
        candidate: ControlPlaneSettingsCandidate,
        theme: Option<(ThemeEngine, ThemeWatchState)>,
        locale: Option<LocaleEngine>,
        theme_effect: bool,
        locale_effect: bool,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        if self.pending_control_plane_commit.is_some() || self.pending_profile_write.is_some() {
            return Err(ShellRunError::Package(
                "settings mutation rejected while another durable control-plane write is pending"
                    .into(),
            ));
        }

        let commit = move || persist_control_plane_settings(candidate);
        let Some(tx) = self.file_watcher_tx.clone() else {
            let commit = commit()?;
            return self.commit_control_plane_batch(
                commit,
                theme,
                locale,
                theme_effect,
                locale_effect,
            );
        };
        let wake = self.wake_handle.clone();
        let worker = std::thread::spawn(move || {
            let result = commit().map_err(|error| error.to_string());
            let _ = tx.send(ShellMessage::ControlPlaneSettingsCommitFinished { result });
            if let Some(wake) = wake {
                wake.wake();
            }
        });
        self.pending_control_plane_commit = Some(PendingControlPlaneCommit {
            worker,
            theme,
            locale,
            theme_effect,
            locale_effect,
            call_ids: Vec::new(),
            preparation_guard: None,
        });
        Ok(VecDeque::new())
    }

    /// Publish the effective settings snapshot through the ordinary interface
    /// path. Consumers observe one revisioned value and never need the
    /// settings-file path or a raw component namespace injected by the shell.
    pub(in crate::shell) fn sync_settings_service_state(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let mut namespaces = self.settings_store.public_value();
        if let Some(shell) = namespaces
            .get_mut(mesh_core_config::SHELL_NAMESPACE)
            .and_then(serde_json::Value::as_object_mut)
        {
            shell.remove(super::super::automation::SETTINGS_SECTION);
        }
        let revision = self.control_plane_revision.as_string();
        let payload = serde_json::json!({
            "revision": revision.clone(),
            "durable_revision": revision,
            "namespaces": namespaces,
            "layout": self.layout_preferences_payload(),
            "outputs": self.output_preferences_payload(),
            "auth_agent": { "enabled": self.settings.auth_agent.enabled },
        });
        self.broadcast_service_event(ServiceEvent::Updated {
            service: "mesh.settings".into(),
            source_module: self.active_service_provider_or("mesh.settings", "@mesh/shell"),
            payload,
        })
    }

    /// Each `shell.layout` preference with the value in effect, the layer
    /// that supplied it (`layout`, `global` or `profile`) and what each user
    /// layer holds (`null` when that layer leaves it alone).
    fn layout_preferences_payload(&self) -> serde_json::Value {
        let (shared_shell, profile_shell) = self.shell_preference_layers();
        let entry = |key: &str, value: &str, parse: fn(&str) -> Option<&'static str>| {
            let read = |shell: &serde_json::Value| {
                shell
                    .get("layout")
                    .and_then(|layout| layout.get(key))
                    .and_then(serde_json::Value::as_str)
                    .and_then(parse)
            };
            let source = mesh_core_module::package::layout_preference_source(key, &shared_shell, profile_shell);
            serde_json::json!({
                "value": value,
                "source": source.as_str(),
                "global": read(&shared_shell),
                "profile": profile_shell.and_then(read),
                "has_profile": self.active_profile_id.is_some(),
            })
        };
        serde_json::json!({
            "dock_side": entry("dock_side", self.settings.layout.dock_side.as_str(), mesh_core_config::canonical_dock_side),
            "banner_position": entry("banner_position", self.settings.layout.banner_position.as_str(), mesh_core_config::canonical_banner_position),
        })
    }

    /// The shared document's and the active profile's own `shell` sections.
    fn shell_preference_layers(&self) -> (serde_json::Value, Option<&serde_json::Value>) {
        let profile_shell = self
            .active_profile_authoring
            .as_ref()
            .and_then(|(_, profile)| profile.get("settings"))
            .and_then(|settings| settings.get(mesh_core_config::SHELL_NAMESPACE));
        // Without a profile the effective store is the shared document; with
        // one, the shared default may be hidden behind the profile's value.
        let shared_shell = if profile_shell.is_some() {
            SettingsStore::load_from(&self.settings_watch.path)
                .map(|shared| shared.namespace(mesh_core_config::SHELL_NAMESPACE))
                .unwrap_or_else(|_| serde_json::json!({}))
        } else {
            self.settings_store
                .namespace(mesh_core_config::SHELL_NAMESPACE)
        };
        (shared_shell, profile_shell)
    }

    /// `shell.outputs` as `{ mode, primary, connected }`: each preference
    /// with the value in effect, its source (`default`, `global` or
    /// `profile`) and what each user layer holds; `primary.value` is the
    /// resolved primary connector. `connected` lists the outputs in
    /// compositor order with their logical geometry.
    fn output_preferences_payload(&self) -> serde_json::Value {
        let (shared_shell, profile_shell) = self.shell_preference_layers();
        let read = |shell: &serde_json::Value, key: &str| {
            shell
                .get("outputs")
                .and_then(|outputs| outputs.get(key))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        };
        let entry = |key: &str, value: serde_json::Value| {
            let profile = profile_shell.and_then(|shell| read(shell, key));
            let global = read(&shared_shell, key);
            let source = if profile.is_some() {
                "profile"
            } else if global.is_some() {
                "global"
            } else {
                "default"
            };
            serde_json::json!({
                "value": value,
                "source": source,
                "global": global,
                "profile": profile,
                "has_profile": self.active_profile_id.is_some(),
            })
        };
        let outputs = self.output_placement.outputs();
        let primary = mesh_core_surface_policy::outputs::primary_output(
            outputs,
            self.settings.outputs.primary.as_deref(),
        )
        .map(|index| outputs[index].name.clone());
        serde_json::json!({
            "mode": entry("mode", self.settings.outputs.mode.as_str().into()),
            "primary": entry("primary", primary.clone().into()),
            "connected": outputs
                .iter()
                .map(|output| {
                    let safe_area = self.output_placement.safe_area(&output.name);
                    let (work_width, work_height) = output.work_area(safe_area);
                    serde_json::json!({
                        "name": output.name,
                        "x": output.x,
                        "y": output.y,
                        "width": output.width,
                        "height": output.height,
                        "primary": primary.as_deref() == Some(output.name.as_str()),
                        "safe_area": {
                            "top": safe_area.top,
                            "right": safe_area.right,
                            "bottom": safe_area.bottom,
                            "left": safe_area.left,
                        },
                        "work_area": {
                            "width": work_width,
                            "height": work_height,
                        },
                    })
                })
                .collect::<Vec<_>>(),
        })
    }

    /// Publish one committed control-plane snapshot in a fixed order. All
    /// three runtime snapshots are installed before component callbacks run;
    /// callbacks and service observers then see settings, theme, and locale in
    /// that order and receive effects in the same batch.
    pub(in crate::shell) fn commit_control_plane_batch(
        &mut self,
        commit: ControlPlaneSettingsCommit,
        theme: Option<(ThemeEngine, ThemeWatchState)>,
        locale: Option<LocaleEngine>,
        theme_effect: bool,
        locale_effect: bool,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let icons_changed =
            self.settings.icons.default_pack != commit.store.shell().icons.default_pack;
        if (theme_effect || icons_changed) && !commit.store.shell().motion.reduced {
            self.capture_appearance_fades();
        }
        self.apply_control_plane_batch(commit, theme, locale, theme_effect, locale_effect)
    }

    /// [`Self::commit_control_plane_batch`] without the appearance fade. A
    /// profile switch has its own handoff between the outgoing and incoming
    /// surfaces.
    pub(in crate::shell) fn apply_control_plane_batch(
        &mut self,
        commit: ControlPlaneSettingsCommit,
        theme: Option<(ThemeEngine, ThemeWatchState)>,
        locale: Option<LocaleEngine>,
        theme_effect: bool,
        locale_effect: bool,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let batch_started = std::time::Instant::now();
        #[cfg(test)]
        let mut profile_started = std::time::Instant::now();
        #[cfg(test)]
        macro_rules! profile_commit_phase {
            ($phase:literal) => {
                if std::env::var_os("MESH_PROFILE_THEME_COMMIT").is_some() {
                    eprintln!("theme commit {}: {:.3}ms", $phase, profile_started.elapsed().as_secs_f64() * 1000.0);
                }
                profile_started = std::time::Instant::now();
            };
        }
        if let Some(authoring) = commit.profile_authoring {
            self.active_profile_authoring = Some(authoring);
        }
        let wallpaper_changed =
            self.settings.render.backdrop.image != commit.store.shell().render.backdrop.image;
        let layout_changed = self.settings.layout != commit.store.shell().layout;
        let sounds_changed = self.settings.sounds != commit.store.shell().sounds;
        let locale_effect = locale_effect
            || self.settings.i18n.hour_cycle != commit.store.shell().i18n.hour_cycle
            || self.settings.i18n.first_day != commit.store.shell().i18n.first_day;
        self.settings_store = Arc::new(commit.store);
        self.settings =
            mesh_core_config::resolve_shell_locale_settings(self.settings_store.shell());
        mesh_core_locale::set_hour_cycle(self.settings.i18n.hour_cycle);
        mesh_core_locale::set_week_start(self.settings.i18n.first_day);
        self.control_plane_revision = commit.revision;

        if let Some((theme, watch)) = theme {
            self.install_prepared_theme(PreparedThemeState {
                engine: theme,
                watch,
            });
        }
        if let Some(locale) = locale {
            self.locale = locale;
        }

        self.reconcile_icon_shell_default();
        self.finish_backdrop_load();
        let was_ready = self.backdrop_ready;
        self.apply_backdrop();
        let theme_effect = theme_effect || wallpaper_changed || self.backdrop_ready != was_ready;
        self.mark_switch("backdrop ready");
        if wallpaper_changed {
            self.schedule_heap_reclaim();
        }
        #[cfg(test)]
        profile_commit_phase!("install");

        let mut requests = VecDeque::new();
        // This is intentionally the first effect phase: settings-dependent
        // component state is ready before the appearance and locale signals.
        self.apply_committed_backend_settings();
        self.apply_settings_to_components()?;
        self.mark_switch("component settings applied");
        #[cfg(test)]
        profile_commit_phase!("component_settings");
        requests.extend(self.sync_settings_service_state()?);
        self.mark_switch("settings service published");
        if layout_changed {
            // Placed anchors appear in both the active composition and preset previews.
            self.packages_state_inputs = None;
            requests.extend(self.sync_composition_service_state()?);
        }
        #[cfg(test)]
        profile_commit_phase!("settings_publish");
        if theme_effect {
            self.packages_state_inputs = None;
            requests.extend(self.mark_components_theme_changed()?);
            self.mark_switch("theme invalidated");
            #[cfg(test)]
            profile_commit_phase!("component_theme");
            requests.extend(self.sync_theme_service_state()?);
            #[cfg(test)]
            if std::env::var_os("MESH_PROFILE_THEME_COMMIT").is_some() {
                eprintln!(
                    "theme commit theme_publish: {:.3}ms",
                    profile_started.elapsed().as_secs_f64() * 1000.0
                );
            }
        }
        if sounds_changed && !theme_effect {
            self.refresh_backend_ambient_context();
            requests.extend(self.sync_theme_service_state()?);
        }
        if locale_effect {
            requests.extend(self.mark_components_locale_changed()?);
            requests.extend(self.sync_locale_service_state()?);
        }
        tracing::debug!(
            "control-plane batch applied in {:?} (theme: {theme_effect}, locale: {locale_effect})",
            batch_started.elapsed()
        );
        Ok(requests)
    }

    /// Install a fully prepared theme candidate and refresh the managed watch
    /// set at the same in-memory commit boundary. Preparation is the only
    /// fallible CSS/source phase; this operation only swaps owned snapshots.
    pub(in crate::shell) fn install_prepared_theme(&mut self, candidate: PreparedThemeState) {
        let PreparedThemeState { engine, mut watch } = candidate;
        watch.revision = engine.active_snapshot().revision;
        self.theme = engine;
        self.theme_watch = watch;
        self.reconcile_file_watcher();
    }

    /// Commit a theme candidate used by hot reload. The candidate has already
    /// been parsed, composed, and fingerprinted, so a failure in notification
    /// handling retains the exact previous renderer snapshot and watch state.
    fn commit_prepared_theme(
        &mut self,
        candidate: PreparedThemeState,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let previous_theme = self.theme.clone();
        let previous_watch = self.theme_watch.clone();
        self.install_prepared_theme(candidate);
        let mut requests = match self.mark_components_theme_changed() {
            Ok(requests) => requests,
            Err(error) => {
                self.theme = previous_theme;
                self.theme_watch = previous_watch;
                self.reconcile_file_watcher();
                self.record_theme_reload_failure(&error);
                return Ok(VecDeque::new());
            }
        };
        match self.sync_theme_service_state() {
            Ok(effects) => requests.extend(effects),
            Err(error) => {
                self.theme = previous_theme;
                self.theme_watch = previous_watch;
                self.reconcile_file_watcher();
                self.record_theme_reload_failure(&error);
                return Ok(VecDeque::new());
            }
        }
        Ok(requests)
    }

    pub(in crate::shell) fn reload_theme_if_changed(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let now = std::time::Instant::now();
        if now < self.next_theme_reload_check {
            return Ok(VecDeque::new());
        }
        // Keep polling even when inotify is active. Theme selection can move
        // the source into a directory that the startup watcher did not know;
        // the fingerprint makes this poll cheap and content-sensitive.
        self.next_theme_reload_check = self.next_reload_check(now, THEME_RELOAD_POLL_INTERVAL);

        let has_authorized_theme = self.installed_module_graph.as_ref().is_some_and(|graph| {
            graph
                .theme_catalog()
                .get(&self.settings.theme.active)
                .is_some()
        });
        if !has_authorized_theme {
            return Ok(VecDeque::new());
        }

        let fingerprint = match theme_source_fingerprint(self) {
            Ok(fingerprint) => fingerprint,
            Err(error) => {
                self.record_theme_reload_failure(&error);
                return Ok(VecDeque::new());
            }
        };

        let selected_mode = self
            .installed_module_graph
            .as_ref()
            .and_then(|graph| graph.theme_catalog().get(&self.settings.theme.active))
            .map(|descriptor| selected_theme_mode(&self.settings, descriptor))
            .transpose();
        let selected_mode = match selected_mode {
            Ok(mode) => mode,
            Err(error) => {
                self.record_theme_reload_failure(&error);
                return Ok(VecDeque::new());
            }
        };

        let modified_at = std::fs::metadata(&self.theme_watch.path)
            .ok()
            .and_then(|metadata| metadata.modified().ok());

        if self.theme_watch.fingerprint == Some(fingerprint)
            && self.theme_watch.modified_at == modified_at
            && self.theme_watch.mode == selected_mode
        {
            return Ok(VecDeque::new());
        }

        let Some(graph) = self.installed_module_graph.as_ref() else {
            return Ok(VecDeque::new());
        };
        let mut candidate = match prepare_theme_state_for_graph(&self.settings, graph) {
            Ok(candidate) => candidate,
            Err(error) => {
                self.record_theme_reload_failure(&error);
                return Ok(VecDeque::new());
            }
        };
        candidate.engine.update_active(|theme| {
            apply_font_family(theme, self.settings.fonts.ui_family.as_deref());
            crate::shell::discovery::apply_font_registry_tokens(theme, &self.font_registry);
        });
        candidate.watch.revision = candidate.engine.active_snapshot().revision;
        tracing::info!(
            "reloaded active theme '{}' from {}",
            candidate.engine.active().id,
            candidate.watch.path.display()
        );
        self.commit_prepared_theme(candidate)
    }

    fn record_theme_reload_failure(&mut self, error: &dyn std::fmt::Display) {
        self.diagnostics.record_lifecycle_error(
            "@mesh/shell",
            "theme_reload_rejected",
            error.to_string(),
        );
        tracing::warn!("retaining last-known-good theme after reload failure: {error}");
    }

    pub(in crate::shell) fn mark_components_theme_changed(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let snapshot = Arc::clone(self.theme.active_snapshot());
        self.refresh_backend_ambient_context();
        for component_index in 0..self.components.len() {
            if self.components[component_index].pinned_theme.is_some() {
                continue;
            }
            match self.components[component_index].component.theme_changed() {
                Ok(()) => self.components[component_index].parent.force_full_present = true,
                Err(error) => {
                    self.contain_component_failure(component_index, "theme", &error);
                }
            }
        }
        // Broadcast event so script-side subscribers can react. Painter-level
        // invalidation is handled by `theme_changed()` above; the event is
        // additive — components that opt in via `handle_core_event` can use it
        // for non-visual derived state (e.g. icon name based on dark mode).
        // Effects the subscribers emit in response are returned to the caller
        // rather than dropped.
        self.broadcast_core_event(CoreEvent::ThemeChanged { snapshot })
    }

    pub(in crate::shell) fn apply_set_theme(
        &mut self,
        theme_id: &str,
        scope: Option<ThemeScope>,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let Some(graph) = self
            .installed_module_graph
            .as_ref()
            .filter(|graph| graph.theme_catalog().get(theme_id).is_some())
            .cloned()
        else {
            tracing::warn!(
                "cannot select theme '{theme_id}': it is not a graph-authorized catalog identity"
            );
            return Ok(VecDeque::new());
        };
        let theme_id = theme_id.to_owned();
        let recommended = graph
            .theme_catalog()
            .get(&theme_id)
            .map(|descriptor| self.recommended_resource_patch(&descriptor.recommends))
            .filter(|patch| !patch.as_object().is_some_and(serde_json::Map::is_empty));
        let settings_candidate = self.prepare_control_plane_settings(|shared, mut profile| {
            // Fonts and icons are written where an explicit pick would land, so
            // a profile's own choice is replaced rather than left shadowing the
            // shared one.
            if let Some(patch) = &recommended {
                match profile.as_deref_mut() {
                    Some(profile) => {
                        let target = profile
                            .settings
                            .entry(mesh_core_config::SHELL_NAMESPACE.to_string())
                            .or_insert_with(|| serde_json::json!({}));
                        mesh_core_config::merge_json(target, patch);
                    }
                    None => shared.merge_namespace(mesh_core_config::SHELL_NAMESPACE, patch),
                }
            }
            match theme_write_target(profile, scope) {
                Some(profile) => {
                    let target = profile
                        .settings
                        .entry(mesh_core_config::SHELL_NAMESPACE.to_string())
                        .or_insert_with(|| serde_json::json!({}));
                    set_profile_theme_selection(target, &theme_id);
                }
                None => {
                    shared.merge_namespace(
                        mesh_core_config::SHELL_NAMESPACE,
                        &serde_json::json!({ "theme": { "active": theme_id } }),
                    );
                    shared.unset_namespace_field(
                        mesh_core_config::SHELL_NAMESPACE,
                        "theme",
                        "mode",
                    );
                }
            }
            Ok(())
        })?;
        self.prepare_theme_selection(settings_candidate, graph)
    }

    fn prepare_theme_selection(
        &mut self,
        candidate: ControlPlaneSettingsCandidate,
        graph: InstalledModuleGraph,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let settings = mesh_core_config::resolve_shell_locale_settings(candidate.store.shell());
        let Some(tx) = self.file_watcher_tx.clone() else {
            let prepared = match prepare_theme_state_for_graph(&settings, &graph) {
                Ok(prepared) => prepared,
                Err(error) => {
                    tracing::warn!("cannot compose theme: {error}");
                    return Ok(VecDeque::new());
                }
            };
            let mut theme = prepared.engine;
            theme.update_active(|active| {
                crate::shell::discovery::apply_font_registry_tokens(active, &self.font_registry);
            });
            return self.commit_control_plane_settings(
                candidate, Some((theme, prepared.watch)), None, true, false,
            );
        };
        if self.pending_control_plane_commit.is_some() || self.pending_profile_write.is_some() {
            return Err(ShellRunError::Package(
                "settings mutation already pending".into(),
            ));
        }
        let guard = (
            graph.revision(),
            self.activation_generation,
            self.control_plane_revision,
            self.active_profile_id.clone(),
        );
        let wake = self.wake_handle.clone();
        let worker = std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let before = theme_source_fingerprint_for(&settings, &graph)
                    .map_err(|error| error.to_string())?;
                let prepared = prepare_theme_state_for_graph(&settings, &graph)
                    .map_err(|error| error.to_string())?;
                if prepared.watch.fingerprint != Some(before) {
                    return Err("theme source changed during preparation".to_string());
                }
                Ok((candidate, prepared))
            }))
            .unwrap_or_else(|_| Err("theme preparation worker panicked".to_string()));
            let _ = tx.send(ShellMessage::ThemePreparationFinished { result });
            if let Some(wake) = wake {
                wake.wake();
            }
        });
        self.pending_control_plane_commit = Some(PendingControlPlaneCommit {
            worker,
            theme: None,
            locale: None,
            theme_effect: true,
            locale_effect: false,
            call_ids: Vec::new(),
            preparation_guard: Some(guard),
        });
        Ok(VecDeque::new())
    }

    pub(in crate::shell) fn apply_set_theme_mode(
        &mut self,
        mode: &str,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let mode = mode.trim();
        if mode.is_empty() {
            tracing::warn!("ignoring empty theme mode request");
            return Ok(VecDeque::new());
        }
        let Some(graph) = self.installed_module_graph.as_ref().cloned() else {
            tracing::warn!("cannot select theme mode without an installed module graph");
            return Ok(VecDeque::new());
        };
        let settings_candidate = self.prepare_control_plane_settings(|shared, profile| {
            if let Some(profile) = theme_write_target(profile, None) {
                let target = profile
                    .settings
                    .entry(mesh_core_config::SHELL_NAMESPACE.to_string())
                    .or_insert_with(|| serde_json::json!({}));
                set_profile_theme_mode(target, mode);
            } else {
                shared.merge_namespace(
                    mesh_core_config::SHELL_NAMESPACE,
                    &serde_json::json!({ "theme": { "mode": mode } }),
                );
            }
            Ok(())
        })?;
        self.prepare_theme_selection(settings_candidate, graph)
    }

    /// Patch the selected token override layer where the active theme lives.
    /// Values are scalars, and `null` removes an override. An invalid entry
    /// rejects the entire patch.
    pub(in crate::shell) fn apply_set_theme_tokens(
        &mut self,
        tokens: serde_json::Map<String, serde_json::Value>,
        accessibility: bool,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        if tokens.is_empty() || tokens.len() > MAX_TOKEN_PATCH_ENTRIES {
            tracing::warn!(
                "ignoring theme token patch with {} entries (1-{MAX_TOKEN_PATCH_ENTRIES} allowed)",
                tokens.len()
            );
            return Ok(VecDeque::new());
        }
        if let Some((name, _)) = tokens.iter().find(|(name, value)| {
            name.trim().is_empty()
                || !matches!(
                    value,
                    serde_json::Value::Null
                        | serde_json::Value::String(_)
                        | serde_json::Value::Bool(_)
                        | serde_json::Value::Number(_)
                )
        }) {
            tracing::warn!("ignoring theme token patch: '{name}' is not a token override");
            return Ok(VecDeque::new());
        }
        let Some(graph) = self.installed_module_graph.as_ref().cloned() else {
            tracing::warn!("cannot set theme tokens without an installed module graph");
            return Ok(VecDeque::new());
        };
        let layer = if accessibility { "accessibility_tokens" } else { "tokens" };
        let settings_candidate = self.prepare_control_plane_settings(|shared, profile| {
            match theme_write_target(profile, None) {
                Some(profile) => {
                    let shell = profile
                        .settings
                        .entry(mesh_core_config::SHELL_NAMESPACE.to_string())
                        .or_insert_with(|| serde_json::json!({}));
                    patch_theme_tokens(shell, layer, &tokens);
                }
                None => {
                    let mut shell = shared.to_value()[mesh_core_config::SHELL_NAMESPACE].clone();
                    patch_theme_tokens(&mut shell, layer, &tokens);
                    shared.set_namespace(mesh_core_config::SHELL_NAMESPACE, shell);
                }
            }
            Ok(())
        })?;
        self.prepare_theme_selection(settings_candidate, graph)
    }

    fn icon_resource_available(&self, id: &str) -> bool {
        self.resource_snapshot
            .host_catalog
            .icon_themes
            .iter()
            .any(|theme| theme.id == id && !theme.hidden)
            || self
                .resource_explanation
                .base()
                .icons
                .available
                .iter()
                .any(|candidate| candidate == id)
    }

    fn font_family_available(&self, family: &str) -> bool {
        self.resource_snapshot
            .host_catalog
            .font_families
            .iter()
            .any(|candidate| candidate.name == family)
    }

    /// The `shell` settings patch that adopts a theme's recommended font and
    /// icon theme: the first installed candidate of each list. A list with no
    /// installed candidate leaves that setting as it is.
    fn recommended_resource_patch(
        &self,
        recommends: &mesh_core_theme::ThemeRecommendations,
    ) -> serde_json::Value {
        let mut patch = serde_json::Map::new();
        if let Some(family) = recommends
            .fonts
            .iter()
            .find(|family| self.font_family_available(family))
        {
            patch.insert("fonts".into(), serde_json::json!({ "ui_family": family }));
        }
        if let Some(icons) = recommends
            .icons
            .iter()
            .find(|id| self.icon_resource_available(id))
        {
            patch.insert("icons".into(), serde_json::json!({ "default_pack": icons }));
        }
        serde_json::Value::Object(patch)
    }

    pub(in crate::shell) fn apply_set_icon_theme(
        &mut self,
        theme_id: &str,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let theme_id = theme_id.trim();
        if !self.icon_resource_available(theme_id) {
            tracing::warn!("cannot select unavailable icon resource '{theme_id}'");
            return Ok(VecDeque::new());
        }
        let theme_id = theme_id.to_owned();
        let candidate = self.prepare_control_plane_settings(|shared, profile| {
            let patch = serde_json::json!({ "icons": { "default_pack": theme_id } });
            if let Some(profile) = profile {
                let target = profile
                    .settings
                    .entry(mesh_core_config::SHELL_NAMESPACE.to_string())
                    .or_insert_with(|| serde_json::json!({}));
                mesh_core_config::merge_json(target, &patch);
            } else {
                shared.merge_namespace(mesh_core_config::SHELL_NAMESPACE, &patch);
            }
            Ok(())
        })?;
        self.commit_control_plane_settings(candidate, None, None, true, false)
    }

    /// Select the user's sound theme. An empty id returns to the theme's and
    /// profile's choice.
    pub(in crate::shell) fn apply_set_sound_theme(
        &mut self,
        theme_id: &str,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let theme_id = theme_id.trim();
        if !theme_id.is_empty() && !self.resource_snapshot.sounds.contains(theme_id) {
            tracing::warn!("cannot select unavailable sound theme '{theme_id}'");
            return Ok(VecDeque::new());
        }
        // Sparse settings: following the desktop is the absent key.
        let write = |shell: &mut serde_json::Value| {
            if theme_id.is_empty() {
                if let Some(sounds) =
                    shell.get_mut("sounds").and_then(serde_json::Value::as_object_mut)
                {
                    sounds.remove("theme");
                }
            } else {
                mesh_core_config::merge_json(
                    shell,
                    &serde_json::json!({ "sounds": { "theme": theme_id } }),
                );
            }
        };
        let candidate = self.prepare_control_plane_settings(|shared, profile| {
            let has_profile = profile.is_some();
            if let Some(profile) = profile {
                write(
                    profile
                        .settings
                        .entry(mesh_core_config::SHELL_NAMESPACE.to_string())
                        .or_insert_with(|| serde_json::json!({})),
                );
            }
            // A shared pick would shadow the desktop's choice again.
            if !has_profile || theme_id.is_empty() {
                let mut shell = shared.namespace(mesh_core_config::SHELL_NAMESPACE);
                write(&mut shell);
                shared.set_namespace(mesh_core_config::SHELL_NAMESPACE, shell);
            }
            Ok(())
        })?;
        self.commit_control_plane_settings(candidate, None, None, false, false)
    }

    pub(in crate::shell) fn apply_set_font_size(
        &mut self,
        size: u32,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        if !(10..=32).contains(&size) {
            return Ok(VecDeque::new());
        }
        let candidate = self.prepare_control_plane_settings(|shared, profile| {
            let patch = serde_json::json!({ "fonts": { "base_size": size } });
            if let Some(profile) = profile {
                let target = profile
                    .settings
                    .entry(mesh_core_config::SHELL_NAMESPACE.to_string())
                    .or_insert_with(|| serde_json::json!({}));
                mesh_core_config::merge_json(target, &patch);
            } else {
                shared.merge_namespace(mesh_core_config::SHELL_NAMESPACE, &patch);
            }
            Ok(())
        })?;
        let mut theme = self.theme.clone();
        theme.update_active(|active| active.set_text_scale(size as f32 / 14.0));
        let mut watch = self.theme_watch.clone();
        watch.revision = theme.active_snapshot().revision;
        self.commit_control_plane_settings(candidate, Some((theme, watch)), None, true, false)
    }

    pub(in crate::shell) fn apply_set_shell_scale(
        &mut self,
        scale: u32,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        if !(70..=200).contains(&scale) {
            return Ok(VecDeque::new());
        }
        let candidate = self.prepare_control_plane_settings(|shared, profile| {
            let patch = serde_json::json!({ "fonts": { "shell_scale": scale } });
            if let Some(profile) = profile {
                let target = profile.settings.entry(mesh_core_config::SHELL_NAMESPACE.to_string())
                    .or_insert_with(|| serde_json::json!({}));
                mesh_core_config::merge_json(target, &patch);
            } else {
                shared.merge_namespace(mesh_core_config::SHELL_NAMESPACE, &patch);
            }
            Ok(())
        })?;
        let mut theme = self.theme.clone();
        theme.update_active(|active| active.set_ui_scale(scale as f32 / 100.0));
        let mut watch = self.theme_watch.clone();
        watch.revision = theme.active_snapshot().revision;
        self.commit_control_plane_settings(candidate, Some((theme, watch)), None, true, false)
    }

    pub(in crate::shell) fn apply_set_font_family(
        &mut self,
        family: &str,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let family = family.trim();
        if !self.font_family_available(family) {
            tracing::warn!("cannot select unavailable system font family '{family}'");
            return Ok(VecDeque::new());
        }
        let family = family.to_owned();
        let candidate = self.prepare_control_plane_settings(|shared, profile| {
            let patch = serde_json::json!({ "fonts": { "ui_family": family } });
            if let Some(profile) = profile {
                let target = profile
                    .settings
                    .entry(mesh_core_config::SHELL_NAMESPACE.to_string())
                    .or_insert_with(|| serde_json::json!({}));
                mesh_core_config::merge_json(target, &patch);
            } else {
                shared.merge_namespace(mesh_core_config::SHELL_NAMESPACE, &patch);
            }
            Ok(())
        })?;
        let mut theme = self.theme.clone();
        theme.update_active(|active| apply_font_family(active, Some(&family)));
        let mut watch = self.theme_watch.clone();
        watch.revision = theme.active_snapshot().revision;
        self.commit_control_plane_settings(candidate, Some((theme, watch)), None, true, false)
    }

    /// Select the image `refract()` samples and the glass wallpaper paints.
    /// The path must name a readable image file; the write lands where the
    /// other appearance settings do (the active profile, else shared).
    pub(in crate::shell) fn apply_set_backdrop_image(
        &mut self,
        path: &str,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let path = path.trim();
        let candidate = std::path::Path::new(path);
        let image_extension = candidate
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                matches!(
                    extension.to_ascii_lowercase().as_str(),
                    "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif"
                )
            });
        if !candidate.is_absolute() || !image_extension || !candidate.is_file() {
            tracing::warn!("cannot select backdrop '{path}': not an absolute image file path");
            return Ok(VecDeque::new());
        }
        let path = path.to_owned();
        let candidate = self.prepare_control_plane_settings(|shared, profile| {
            let patch = serde_json::json!({ "render": { "backdrop": { "image": path } } });
            if let Some(profile) = profile {
                let target = profile
                    .settings
                    .entry(mesh_core_config::SHELL_NAMESPACE.to_string())
                    .or_insert_with(|| serde_json::json!({}));
                mesh_core_config::merge_json(target, &patch);
            } else {
                shared.merge_namespace(mesh_core_config::SHELL_NAMESPACE, &patch);
            }
            Ok(())
        })?;
        // The backdrop is not part of any display list, so the theme effect's
        // full present is what repaints refracting surfaces with the new image.
        self.commit_control_plane_settings(candidate, None, None, true, false)
    }

    /// Build the only service state allowed to describe the rendered theme.
    /// Provider mirrors can carry no independent theme identity, mode, token,
    /// or color-scheme facts; those all come from the committed snapshot.
    /// Whether the active profile pins its own theme. Read from the profile
    /// document so the published scope can never lag a commit or a switch.
    fn active_theme_scope(&self) -> ThemeScope {
        let pinned = self.active_profile_id.as_ref().is_some_and(|profile_id| {
            mesh_core_module::package::ProfilePaths::from_root_graph(
                &self.installed_module_graph_path(),
            )
            .and_then(|paths| paths.load(profile_id))
            .is_ok_and(|profile| mesh_core_module::package::profile_pins_theme(&profile))
        });
        if pinned {
            ThemeScope::Profile
        } else {
            ThemeScope::User
        }
    }

    /// The active composition's declared relation to its theme, so Settings
    /// can say whether a theme pick restyles the shell's own surfaces.
    fn active_theme_binding(&self) -> mesh_core_module::package::ThemeBinding {
        let (Some(profile_id), Some(graph)) =
            (self.active_profile_id.as_ref(), self.installed_module_graph.as_ref())
        else {
            return Default::default();
        };
        mesh_core_module::package::ProfilePaths::from_root_graph(
            &self.installed_module_graph_path(),
        )
        .and_then(|paths| paths.load(profile_id))
        .and_then(|profile| crate::shell::discovery::resolve_profile(&profile, graph))
        .ok()
        .and_then(|profile| profile.resources.theme_binding)
        .unwrap_or_default()
    }

    pub(in crate::shell) fn authoritative_theme_service_payload(&self) -> serde_json::Value {
        mesh_core_theme::transport::bounded_snapshot(self.full_theme_service_payload())
    }

    fn theme_payload_inputs(&self) -> ThemePayloadInputs {
        let theme = self.theme.active();
        ThemePayloadInputs {
            theme: (theme.id.clone(), theme.revision()),
            graph_revision: self.installed_module_graph.as_ref().map(|graph| graph.revision()),
            durable_revision: self.control_plane_revision,
            source_fingerprint: self.theme_watch.fingerprint,
            active_profile: self.active_profile_id.clone(),
            resource_revision: self.resource_snapshot.host_catalog.revision,
            mode_policy: self.settings.theme.mode_policy.clone(),
            icon_pack: self.settings.icons.default_pack.clone(),
            font_family: self.settings.fonts.ui_family.clone(),
            backdrop: self.settings.render.backdrop.image.clone(),
            backdrop_ready: self.backdrop_ready,
            sound_theme: self.settings.sounds.theme.clone(),
        }
    }

    fn full_theme_service_payload(&self) -> mesh_core_theme::transport::SnapshotDocument<'_> {
        #[cfg(test)]
        THEME_PAYLOAD_BUILDS.with(|count| count.set(count.get() + 1));
        let snapshot = self.theme.active_snapshot();
        let theme_modes = |theme: &mesh_core_theme::Theme| {
            self.installed_module_graph
                .as_ref()
                .and_then(|graph| graph.theme_catalog().get(&theme.id))
                .map(|descriptor| {
                    descriptor
                        .modes
                        .values()
                        .map(|mode| {
                            serde_json::json!({
                                "name": mode.name,
                                "color_scheme": mode.metadata.color_scheme,
                                "contrast": mode.metadata.contrast,
                            })
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_else(|| {
                    vec![serde_json::json!({
                        "name": theme.metadata().mode,
                        "color_scheme": theme.metadata().color_scheme,
                        "contrast": theme.metadata().contrast,
                    })]
                })
        };
        let coverages = self
            .installed_module_graph
            .as_ref()
            .map(|graph| {
                let ids = self
                    .theme
                    .available_themes()
                    .iter()
                    .map(|theme| theme.id.as_str())
                    .collect::<Vec<_>>();
                graph.theme_coverages(&ids)
            })
            .unwrap_or_default();
        let theme_entry = |theme: &mesh_core_theme::Theme| {
            let coverage = coverages.get(&theme.id).map(|coverage| {
                serde_json::json!({
                    "tuned": coverage.tuned.len(),
                    "defaults": coverage.defaults.len(),
                    "independent": coverage.independent.len(),
                    "internal_selectors": coverage.internal_selectors.len(),
                    "absent_targets": coverage.absent_targets.len(),
                })
            });
            serde_json::json!({
                "id": theme.id,
                "label": theme.name,
                "modes": theme_modes(theme),
                "palette": theme_preview_palette(theme),
                "coverage": coverage,
                "recommends": self
                    .installed_module_graph
                    .as_ref()
                    .and_then(|graph| graph.theme_catalog().get(&theme.id))
                    .map(|descriptor| serde_json::json!({
                        "fonts": descriptor.recommends.fonts,
                        "icons": descriptor.recommends.icons,
                        "sounds": descriptor.recommends.sounds,
                        "composition": descriptor.recommends.composition,
                        "compositor_glass": descriptor.recommends.compositor_glass,
                    })),
            })
        };
        let mut themes = self
            .theme
            .available_themes()
            .iter()
            .map(theme_entry)
            .collect::<Vec<_>>();
        if !themes
            .iter()
            .any(|theme| theme["id"].as_str() == Some(snapshot.id.as_str()))
        {
            themes.push(theme_entry(self.theme.active()));
        }
        themes.sort_by(|left, right| {
            left["id"]
                .as_str()
                .unwrap_or_default()
                .cmp(right["id"].as_str().unwrap_or_default())
        });
        let available = themes
            .iter()
            .filter_map(|theme| theme["id"].as_str())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut state = serde_json::json!({
            "current": snapshot.id.clone(),
            "theme_id": snapshot.id.clone(),
            "mode": snapshot.mode.clone(),
            "mode_policy": self.settings.theme.mode_policy.clone(),
            "modes": theme_modes(self.theme.active()),
            "color_scheme": snapshot.color_scheme.clone(),
            "contrast": snapshot.contrast.clone(),
            "revision": format!("{:016x}", snapshot.revision),
            "durable_revision": self.control_plane_revision.as_string(),
            "fingerprint": self.theme_watch.fingerprint,
            "is_dark": snapshot.color_scheme.eq_ignore_ascii_case("dark"),
            "available": available,
            "scope": self.active_theme_scope().as_str(),
            "can_pin": self.active_profile_id.is_some(),
            "binding": self.active_theme_binding().as_str(),
            "system_resources": system_resources_json(
                &self.settings,
                &self.resource_snapshot.host_catalog,
                &self.resource_snapshot.sounds,
                &self.preferred_sound_themes(),
            ),
            "backdrop_image": self.settings.render.backdrop.image,
            "backdrop_ready": self.backdrop_ready,
            "compositor_glass": self
                .installed_module_graph
                .as_ref()
                .and_then(|graph| graph.theme_catalog().get(&snapshot.id))
                .and_then(|descriptor| descriptor.recommends.compositor_glass),
        });
        // `json!` would copy it.
        state["themes"] = serde_json::Value::Array(themes);
        mesh_core_theme::transport::SnapshotDocument { state, snapshot }
    }

    pub(in crate::shell) fn sync_theme_service_state(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        #[cfg(test)]
        let mut profile_started = std::time::Instant::now();
        #[cfg(test)]
        macro_rules! profile_theme_phase {
            ($phase:literal) => {
                if std::env::var_os("MESH_PROFILE_THEME_PUBLICATION").is_some() {
                    eprintln!("theme publication {}: {:.3}ms", $phase, profile_started.elapsed().as_secs_f64() * 1000.0);
                }
                profile_started = std::time::Instant::now();
            };
        }
        // The first publication reaches wallpaper components before paint.
        // Do not publish a transient failure while startup is decoding.
        self.finish_backdrop_load();
        let snapshot = Arc::clone(self.theme.active_snapshot());
        let previous_snapshot = self.last_published_theme_snapshot.clone();
        let full_payload = self.full_theme_service_payload();
        #[cfg(test)]
        profile_theme_phase!("build_payload");
        let modes = full_payload.state["modes"].clone();
        let (payload, prepared) = mesh_core_theme::transport::prepare_snapshot(full_payload);
        // Subscribers page through the details as soon as the state arrives.
        {
            let mut documents = self.theme_detail_documents.borrow_mut();
            remember_theme_details(&mut documents.snapshot, self.theme_payload_inputs(), &prepared);
            documents.published = documents
                .snapshot
                .as_ref()
                .map(|(_, retained)| retained.clone());
        }
        #[cfg(test)]
        profile_theme_phase!("bound_snapshot");
        let durable_revision = self.control_plane_revision.as_string();
        // The renderer owns this snapshot; a provider mirror is delivered
        // through the normal `mesh.theme` state channel below, not an
        // internal `"set-current"` command the contract never declared. A
        // module implementing `mesh.theme` would otherwise receive a
        // command outside its own contract's method set.
        let source_module = self.active_service_provider_or(
            "mesh.theme",
            self.core_service_providers
                .provider_id("mesh.theme")
                .unwrap_or("@mesh/shell"),
        );
        let source_module = source_module.to_owned();
        #[cfg(test)]
        let force_normalization = std::env::var_os("MESH_PROFILE_THEME_NORMALIZE").is_some();
        #[cfg(not(test))]
        let force_normalization = false;
        let mut requests = if force_normalization {
            self.broadcast_service_event(ServiceEvent::Updated {
                service: "mesh.theme".into(),
                source_module,
                payload,
            })?
        } else {
            self.broadcast_authoritative_theme_state(source_module, payload)?
        };
        #[cfg(test)]
        profile_theme_phase!("publish_snapshot");

        if let Some(previous_snapshot) = previous_snapshot.as_ref()
            && previous_snapshot != &snapshot
        {
            let change = ThemeChange {
                snapshot: Arc::clone(&snapshot),
                previous: Arc::clone(previous_snapshot),
                mode_policy: serde_json::json!(self.settings.theme.mode_policy),
                modes,
                durable_revision: durable_revision.clone(),
            };
            let theme_observed = self.has_interface_event_observers("mesh.theme", "ThemeChanged");
            #[cfg(test)]
            let theme_observed = theme_observed
                || std::env::var_os("MESH_PROFILE_FORCE_THEME_EVENT").is_some();
            let token_observed = self.has_interface_event_observers("mesh.theme", "TokenChanged");
            let details: ThemeChangeDetails = Arc::new(std::sync::LazyLock::new(Box::new({
                let change = change.clone();
                move || mesh_core_theme::transport::PreparedDetails::new(&change.document())
            })));
            self.last_theme_change_details = Some(Arc::clone(&details));
            let event = theme_observed.then(|| {
                mesh_core_theme::transport::bounded_event(change.document(), &details.descriptor())
            });
            if let Some(event) = event {
                requests.extend(self.broadcast_shell_interface_event(
                    "mesh.theme",
                    "ThemeChanged",
                    event,
                )?);
            }
            if token_observed {
                let details = &details.descriptor();
                let revision = change.revision();
                for name in snapshot.changed_token_names(&change.previous) {
                    requests.extend(self.broadcast_shell_interface_event(
                        "mesh.theme",
                        "TokenChanged",
                        mesh_core_theme::transport::bounded_event(
                            serde_json::json!({
                                "theme_id": snapshot.id.clone(),
                                "mode": snapshot.mode.clone(),
                                "name": name,
                                "value": snapshot.tokens.get(&name),
                                "provenance": snapshot.provenance.get(&name),
                                "revision": revision.clone(),
                                "durable_revision": durable_revision.clone(),
                            }),
                            details,
                        ),
                    )?);
                }
            }
        }
        self.last_published_theme_snapshot = Some(snapshot);
        #[cfg(test)]
        if std::env::var_os("MESH_PROFILE_THEME_PUBLICATION").is_some() {
            eprintln!(
                "theme publication change_event: {:.3}ms",
                profile_started.elapsed().as_secs_f64() * 1000.0
            );
        }
        Ok(requests)
    }

    pub(in crate::shell) fn reload_locale_if_settings_changed(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let requests = VecDeque::new();
        if self.pending_control_plane_commit.is_some() || self.pending_profile_write.is_some() {
            return Ok(requests);
        }
        let now = std::time::Instant::now();
        if now < self.next_shell_settings_reload_check {
            return Ok(requests);
        }
        // Keep the fallback bounded even while the managed watcher is healthy;
        // the watcher only reduces latency and must not become a blind spot.
        self.next_shell_settings_reload_check =
            self.next_reload_check(now, SHELL_SETTINGS_RELOAD_POLL_INTERVAL);

        let Ok(metadata) = std::fs::metadata(&self.settings_watch.path) else {
            return Ok(requests);
        };
        let Ok(modified_at) = metadata.modified() else {
            return Ok(requests);
        };

        if self.settings_watch.modified_at == Some(modified_at) {
            return Ok(requests);
        }

        let (store, profile_revision) = match SettingsStore::load_from(&self.settings_watch.path)
            .map_err(|error| error.to_string())
            .and_then(|shared| {
                // An active profile that cannot be read rejects the reload:
                // resolving without it would drop every value it holds from
                // the live shell until the next settings change.
                let profile = self
                    .active_profile_id
                    .as_ref()
                    .map(|profile_id| {
                        if let Some(draft) = self.composition_editor.visible(profile_id) {
                            return Ok(draft.clone());
                        }
                        mesh_core_module::package::ProfilePaths::from_root_graph(
                            &self.installed_module_graph_path(),
                        )
                        .and_then(|paths| paths.load(profile_id))
                        .map_err(|error| format!("active profile '{profile_id}': {error}"))
                    })
                    .transpose()?;
                let profile = profile
                    .map(|profile| {
                        let graph = self.installed_module_graph.as_ref().ok_or_else(|| {
                            "active profile has no committed module graph".to_string()
                        })?;
                        super::super::discovery::resolve_profile(&profile, graph)
                            .map_err(|error| error.to_string())
                    })
                    .transpose()?;
                let profile_revision = profile.as_ref().map(|profile| profile.revision);
                super::super::discovery::effective_profile_settings(shared, profile.as_ref())
                    .map(|store| (store, profile_revision))
                    .map_err(|error| error.to_string())
            }) {
            Ok((mut store, profile_revision)) => {
                if let Some(graph) = self.installed_module_graph.as_ref()
                    && let Err(error) =
                        super::super::discovery::register_graph_settings_schemas(&mut store, graph)
                {
                    tracing::warn!(
                        "failed to register settings schemas during reload; retaining previous snapshot: {error}"
                    );
                    return Ok(requests);
                }
                (store, profile_revision)
            }
            Err(e) => {
                tracing::warn!("failed to reload settings: {e}");
                return Ok(requests);
            }
        };
        mesh_core_config::log_settings_diagnostics(
            "settings reload",
            &mesh_core_config::new_settings_diagnostics(
                self.settings_store.diagnostics(),
                store.diagnostics(),
            ),
        );
        let new_settings = mesh_core_config::resolve_shell_locale_settings(store.shell());

        let old_theme = self.settings.theme.clone();
        let old_i18n = self.settings.i18n.clone();
        let old_icons = self.settings.icons.clone();
        let old_fonts = self.settings.fonts.clone();
        let new_i18n = &new_settings.i18n;
        let locale_changed = old_i18n.locale != new_i18n.locale
            || old_i18n.fallback_locale != new_i18n.fallback_locale
            || old_i18n.policy != new_i18n.policy;

        let prepared_locale = if locale_changed {
            // A settings-only locale selection does not change the installed
            // catalog graph. Reuse its immutable snapshot; graph/profile
            // activation remains responsible for preparing a replacement.
            let result = self.prepare_locale_selection_for_settings(&new_settings);
            match result {
                Ok(candidate) => Some(candidate),
                Err(error) => {
                    tracing::warn!(
                        "locale settings reload rejected; retaining prior snapshot: {error}"
                    );
                    self.diagnostics.record_lifecycle_error(
                        "@mesh/shell",
                        "locale_reload_rejected",
                        error.to_string(),
                    );
                    return Ok(requests);
                }
            }
        } else {
            None
        };

        let theme_changed = old_theme != new_settings.theme || old_fonts != new_settings.fonts;
        let context_only_change = old_fonts == new_settings.fonts
            && old_theme.active == new_settings.theme.active
            && old_theme.mode == new_settings.theme.mode
            && old_theme.tokens == new_settings.theme.tokens
            && old_theme.accessibility_tokens == new_settings.theme.accessibility_tokens
            && old_theme.stylesheet == new_settings.theme.stylesheet
            && old_theme.context != new_settings.theme.context
            && self.theme.active().id == new_settings.theme.active;
        let prepared_theme = if theme_changed {
            let Some(graph) = self.installed_module_graph.as_ref().filter(|graph| {
                let catalog = graph.theme_catalog();
                catalog.get(&new_settings.theme.active).is_some()
                    || (catalog.is_empty() && old_theme.active == new_settings.theme.active)
            }) else {
                self.record_theme_reload_failure(&mesh_core_theme::ThemeError::NotFound(
                    new_settings.theme.active.clone(),
                ));
                return Ok(requests);
            };
            if context_only_change && !graph.theme_catalog().is_empty() {
                let descriptor = graph
                    .theme_catalog()
                    .get(&new_settings.theme.active)
                    .expect("active theme verified above");
                let mut root_context = descriptor.context.clone();
                let (written, errors) = mesh_core_theme::ContextWrites::from_json(
                    &serde_json::Value::Object(new_settings.theme.context.clone()),
                );
                for error in errors {
                    tracing::warn!("skipped shell.theme.context entry: {error}");
                }
                root_context.layer(&written);
                let mut theme = self.theme.clone();
                theme.update_active(|active| active.set_root_context(&root_context));
                let mut theme_watch = self.theme_watch.clone();
                theme_watch.revision = theme.active_snapshot().revision;
                Some((theme, theme_watch))
            } else {
                let (theme, theme_watch) = match prepare_theme_state_for_graph(&new_settings, graph)
                {
                    Ok(candidate) => (candidate.engine, candidate.watch),
                    Err(error) => {
                        self.record_theme_reload_failure(&error);
                        return Ok(requests);
                    }
                };
                let mut theme = theme;
                theme.update_active(|active| {
                    crate::shell::discovery::apply_font_registry_tokens(
                        active,
                        &self.font_registry,
                    );
                });
                let active_theme_id = theme.active().id.clone();
                tracing::info!(
                    "active theme changed: {} -> {}",
                    old_theme.active,
                    active_theme_id
                );
                Some((theme, theme_watch))
            }
        } else {
            None
        };
        let icon_changed = old_icons != new_settings.icons;

        if locale_changed {
            tracing::info!(
                "locale changed: {} (fallback: {}) -> {} (fallback: {})",
                old_i18n.locale,
                old_i18n.fallback_locale,
                new_i18n.locale,
                new_i18n.fallback_locale,
            );
            // The locale candidate is committed together with settings below.
        }

        let shared_revision = store.revision();
        let commit = ControlPlaneSettingsCommit {
            store,
            revision: DurableControlPlaneRevision::new(shared_revision, profile_revision),
            profile_authoring: None,
        };
        let result = self.commit_control_plane_batch(
            commit,
            prepared_theme,
            prepared_locale,
            theme_changed || icon_changed,
            locale_changed,
        );
        if result.is_ok() {
            // Advance the watch only after the complete effective settings,
            // theme, and locale candidate has committed. A rejected or
            // partially prepared file must remain eligible for retry without
            // replacing the last-known-good runtime snapshot.
            self.settings_watch.modified_at = Some(modified_at);
        }
        result
    }

    /// Hand the reloaded store to every component.
    ///
    /// One file holds every namespace, so a single reload here serves every
    /// component: they all adopt the snapshot the shell just read. That runs
    /// no script, so a quarantined component adopts it too and recovers with
    /// the current placement and props; the theme and locale do the same.
    pub(in crate::shell) fn apply_settings_to_components(&mut self) -> Result<(), ShellRunError> {
        let store = self.settings_store.clone();
        let mut role_changes = Vec::new();
        for component_index in 0..self.components.len() {
            if self.components[component_index].pinned_theme.is_some() {
                continue;
            }
            let result = self.components[component_index]
                .component
                .apply_settings(&store);
            let changed = match result {
                Ok(changed) => changed,
                Err(error) => {
                    self.contain_component_failure(component_index, "settings", &error);
                    continue;
                }
            };
            if changed {
                tracing::info!(
                    "settings changed for component '{}'",
                    self.components[component_index].component.id()
                );
            }
            if let Some(role) = self.components[component_index]
                .component
                .pending_surface_role_change()
            {
                role_changes.push((self.components[component_index].surface_id.clone(), role));
            }
        }
        for (surface_id, role) in role_changes {
            // Settings-selected roles use the same transactional supervisor as
            // explicit promotion so child surfaces, focus, and cached
            // compositor state are torn down together.
            self.set_surface_role(surface_id, role)?;
        }
        Ok(())
    }

    pub(in crate::shell) fn mark_components_locale_changed(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let locale = self.locale.clone();
        let selection = locale.selection().clone();
        for component_index in 0..self.components.len() {
            // A retiring surface leaves in the language it was mounted with:
            // the new catalog may lack its module's strings, and a rebuild
            // would be thrown away with it.
            if self.components[component_index].pinned_theme.is_some() {
                continue;
            }
            match self.components[component_index]
                .component
                .locale_changed(&locale)
            {
                Ok(()) => self.components[component_index].parent.force_full_present = true,
                Err(error) => {
                    self.contain_component_failure(component_index, "locale", &error);
                }
            }
        }
        self.broadcast_core_event(CoreEvent::LocaleChanged { selection })
    }

    pub(in crate::shell) fn apply_set_locale(
        &mut self,
        locale: &str,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let locale = locale.trim();
        if locale.is_empty() {
            tracing::warn!("ignoring empty locale request");
            return Ok(VecDeque::new());
        }
        let candidate = match self.prepare_and_persist_locale_change(locale) {
            Ok(candidate) => candidate,
            Err(error) => {
                tracing::warn!(%error, "locale change transaction rejected");
                self.diagnostics.record_lifecycle_error(
                    "@mesh/shell",
                    "locale_change_rejected",
                    error.to_string(),
                );
                return self.sync_locale_service_state();
            }
        };
        let Some((candidate, locale)) = candidate else {
            return self.sync_locale_service_state();
        };

        tracing::info!("active locale changed to '{}'", locale.current());
        self.commit_control_plane_settings(candidate, None, Some(locale), false, true)
    }

    /// Persist the 12/24-hour preference where the locale lives (the active
    /// profile, else shared settings); `None` returns to the locale's own.
    pub(in crate::shell) fn apply_set_hour_cycle(
        &mut self,
        hour_cycle: Option<&str>,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let cycle = match hour_cycle {
            None => None,
            Some(value) => match mesh_core_locale::HourCycle::parse(value) {
                Some(cycle) => Some(cycle),
                None => {
                    tracing::warn!(value, "ignoring an unknown hour cycle");
                    return Ok(VecDeque::new());
                }
            },
        };
        if cycle == self.settings.i18n.hour_cycle {
            return Ok(VecDeque::new());
        }
        self.apply_calendar_preference("hour_cycle", cycle.map(mesh_core_locale::HourCycle::as_str))
    }

    /// Set the leading weekday in the active profile or, without one, in
    /// shared settings. Clearing the override restores the inherited value.
    pub(in crate::shell) fn apply_set_first_day(
        &mut self,
        first_day: Option<&str>,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let start = match first_day {
            None => None,
            Some(value) => match mesh_core_locale::WeekStart::parse(value) {
                Some(day) => Some(day.as_str()),
                None => {
                    tracing::warn!(value, "ignoring an unknown first weekday");
                    return self.sync_locale_service_state();
                }
            },
        };
        self.apply_calendar_preference("first_day", start)
    }

    fn apply_calendar_preference(
        &mut self,
        key: &str,
        value: Option<&str>,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let write = move |shell: &mut serde_json::Value| {
            if !shell.is_object() {
                *shell = serde_json::json!({});
            }
            let i18n = shell
                .as_object_mut()
                .expect("replaced by an object above")
                .entry("i18n")
                .or_insert_with(|| serde_json::json!({}));
            if let Some(i18n) = i18n.as_object_mut() {
                match value {
                    Some(value) => {
                        i18n.insert(key.into(), value.into());
                    }
                    None => {
                        i18n.remove(key);
                    }
                }
            }
        };
        let candidate = self.prepare_control_plane_settings(|shared, profile| {
            if let Some(profile) = profile {
                write(
                    profile
                        .settings
                        .entry(mesh_core_config::SHELL_NAMESPACE.to_string())
                        .or_insert_with(|| serde_json::json!({})),
                );
            } else {
                let mut shell = shared.namespace(mesh_core_config::SHELL_NAMESPACE);
                write(&mut shell);
                shared.set_namespace(mesh_core_config::SHELL_NAMESPACE, shell);
            }
            Ok(())
        });
        match candidate {
            Ok(candidate) => self.commit_control_plane_settings(candidate, None, None, false, true),
            Err(error) => {
                tracing::warn!(%error, key, "calendar preference change rejected");
                self.sync_locale_service_state()
            }
        }
    }

    /// Prepare the normalized locale and complete catalog before committing a
    /// durable shared-settings or active-profile write. The runtime remains
    /// unchanged when validation, catalog preparation, or revision checking
    /// rejects the candidate.
    fn prepare_and_persist_locale_change(
        &self,
        requested_locale: &str,
    ) -> Result<Option<(ControlPlaneSettingsCandidate, LocaleEngine)>, ShellRunError> {
        let normalized = mesh_core_locale::LocaleSelection::try_new(
            requested_locale,
            self.settings.i18n.fallback_locale.clone(),
            0,
        )
        .map_err(|error| ShellRunError::LocaleCatalog(error.to_string()))?;
        if normalized.active() == self.locale.current()
            && normalized.fallback() == self.locale.fallback_locale()
            && self.settings.i18n.policy == mesh_core_config::LocalePolicy::Manual
        {
            return Ok(None);
        }

        let active = normalized.active().to_owned();
        let fallback = normalized.fallback().to_owned();
        let candidate = self.prepare_control_plane_settings(|shared, profile| {
            let patch = serde_json::json!({
                "i18n": {
                    "policy": "manual",
                    "locale": active,
                    "fallback_locale": fallback,
                }
            });
            if let Some(profile) = profile {
                let target = profile
                    .settings
                    .entry(mesh_core_config::SHELL_NAMESPACE.to_string())
                    .or_insert_with(|| serde_json::json!({}));
                mesh_core_config::merge_json(target, &patch);
            } else {
                shared.merge_namespace(mesh_core_config::SHELL_NAMESPACE, &patch);
            }
            Ok(())
        })?;
        // The active graph and its immutable catalog snapshot are unchanged by
        // this selection write, so only the normalized selection is prepared.
        let locale = self.prepare_locale_selection_for_settings(candidate.store.shell())?;
        Ok(Some((candidate, locale)))
    }

    pub(in crate::shell) fn sync_locale_service_state(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let policy = self.settings.i18n.policy.as_str();
        let durable_revision = self.control_plane_revision.as_string();
        // As with theme, the shell supplies the host-derived snapshot while
        // the selected provider owns the interface state observed by modules.
        let source_module = self.active_service_provider_or("mesh.locale", "@mesh/shell");
        self.broadcast_service_event(ServiceEvent::Updated {
            service: "mesh.locale".into(),
            source_module,
            payload: crate::shell::locale_service_payload(
                &self.locale.snapshot(),
                Some(policy),
                Some(&durable_revision),
            ),
        })
    }
}

#[cfg(test)]
mod part_tests {
    use super::*;

    #[test]
    fn a_commit_without_a_theme_effect_keeps_the_published_details_readable() {
        let mut shell = Shell::new();
        shell.sync_theme_service_state().unwrap();
        let published = shell.latest_service_state["mesh.theme"].state["details"].clone();
        let read_all = |shell: &Shell| {
            let mut text = String::new();
            loop {
                let page = shell.read_theme_details(&serde_json::json!({
                    "revision": published["revision"], "offset": text.len()
                }));
                assert_eq!(page["ok"], true, "{page}");
                text.push_str(page["data"].as_str().unwrap());
                if page["next_offset"].is_null() {
                    return text;
                }
            }
        };
        let before = read_all(&shell);
        let builds = THEME_PAYLOAD_BUILDS.with(std::cell::Cell::get);

        shell
            .commit_control_plane_batch(
                ControlPlaneSettingsCommit {
                    store: SettingsStore::default(),
                    revision: DurableControlPlaneRevision::new(7, None),
                    profile_authoring: None,
                },
                None,
                None,
                false,
                false,
            )
            .unwrap();

        assert_eq!(
            shell.latest_service_state["mesh.theme"].state["details"],
            published,
            "a commit with no theme effect publishes no theme state"
        );
        assert_eq!(read_all(&shell), before);
        assert_eq!(THEME_PAYLOAD_BUILDS.with(std::cell::Cell::get), builds);

        shell.sync_theme_service_state().unwrap();
        assert_eq!(
            shell.read_theme_details(&serde_json::json!({ "revision": published["revision"] }))
                ["error"],
            "stale_revision",
            "the next publication retires the document"
        );
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn changing_wallpaper_schedules_reclaim_without_a_surface_transition() {
        let mut shell = Shell::new();
        shell.settings.render.backdrop.image = Some("previous.jpg".into());
        let commit = || ControlPlaneSettingsCommit {
            store: SettingsStore::default(),
            revision: DurableControlPlaneRevision::default(),
            profile_authoring: None,
        };
        shell.heap_reclaim_at = None;
        shell
            .commit_control_plane_batch(commit(), None, None, false, false)
            .unwrap();
        let scheduled = shell
            .heap_reclaim_at
            .expect("wallpaper change schedules release");
        shell
            .commit_control_plane_batch(commit(), None, None, false, false)
            .unwrap();
        assert_eq!(shell.heap_reclaim_at, Some(scheduled));
    }

    #[test]
    fn theme_detail_documents_retain_only_bounded_current_sources() {
        use mesh_core_theme::transport::PreparedDetails;
        let mut cached = None;
        let first = serde_json::json!({"tokens":{"test":"first"}});
        let prepared = prepared_theme_details(&mut cached, 1, || PreparedDetails::new(&first));
        prepared_theme_details(&mut cached, 1, || unreachable!("unchanged inputs reuse the document"));
        let changed = serde_json::json!({"tokens":{"test":"changed"}});
        let replacement = prepared_theme_details(&mut cached, 2, || PreparedDetails::new(&changed));
        assert_eq!(cached.as_ref().unwrap().0, 2);
        assert_eq!(
            replacement.read(&serde_json::json!({"revision":prepared.descriptor()["revision"]}))["error"],
            "stale_revision"
        );
        let oversized = serde_json::json!({"value":"x".repeat(THEME_DETAIL_CACHE_BYTES as usize)});
        let transient = prepared_theme_details(&mut cached, 3, || PreparedDetails::new(&oversized));
        assert!(cached.is_none());
        assert_eq!(
            transient.read(&serde_json::json!({"revision":transient.descriptor()["revision"]}))["ok"],
            true
        );
    }

    #[test]
    fn releasing_a_theme_pin_preserves_profile_stylesheet() {
        let mut profile = mesh_core_module::package::ShellProfile::new();
        profile.settings.insert("shell".into(), serde_json::json!({"theme":{"active":"pinned","stylesheet":"@mesh/bar::part(frame) { opacity: .5; }"}}));
        assert!(mesh_core_module::package::profile_pins_theme(&profile));
        release_profile_theme(&mut profile);
        assert!(!mesh_core_module::package::profile_pins_theme(&profile));
        assert!(
            profile.settings["shell"]["theme"]["stylesheet"]
                .as_str()
                .unwrap()
                .contains("::part")
        );
    }
}
