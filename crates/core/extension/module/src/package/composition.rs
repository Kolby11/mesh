//! Composition modules — an installable, versionable shell composition.
//!
//! A profile alone is a config file: no version, no dependencies, no lock
//! entry, no capability review. A **composition module** is a profile that is
//! also a module, so a whole shell family can be installed, published, pinned,
//! updated, rolled back, and forked with the machinery modules already have.
//!
//! Layering, most general to most specific:
//!
//! ```text
//! host preset  ⊕  extends chain (base → derived)  ⊕  profile deltas
//! ```
//!
//! A composition **binds**; it never **owns**. It selects a provider, it does
//! not contain one — backends are effectively machine singletons while
//! compositions are swappable, and durable service data stays shared.

mod host;

use super::{
    ModuleKind, ModuleManifest, ModuleManifestError, ProfileResources, ProfileRootInstance,
    ShellProfile,
};
#[cfg(test)]
use super::ThemeBinding;
use crate::manifest::SurfaceLayoutSection;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// The `mesh.compose` block: what a composition selects.
///
/// Structurally the same decisions a profile holds, plus extension point
/// overrides, so one merge function serves both layers.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompositionSpec {
    /// Fallback for roots without a machine host. It is never a mandatory
    /// package dependency when the root has selected a different host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_host: Option<String>,
    #[serde(default)]
    pub roots: BTreeMap<String, ProfileRootInstance>,
    #[serde(default)]
    pub background_services: BTreeSet<String>,
    #[serde(default)]
    pub providers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub remove_background_services: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub remove_providers: BTreeSet<String>,
    #[serde(default)]
    pub resources: ProfileResources,
    /// Per-extension-point overrides: how this composition rearranges the UI
    /// its members contribute, without editing any member.
    #[serde(default)]
    pub slots: BTreeMap<String, SlotOverride>,
    /// Sparse ordered component placements for named customizable slots,
    /// keyed by root instance and then component-local slot name.
    #[serde(default)]
    pub node_slots: BTreeMap<String, BTreeMap<String, NodeSlotOverride>>,
    #[serde(default)]
    pub settings: BTreeMap<String, serde_json::Value>,
    /// Context keys this layout writes at every surface root, over the
    /// design language and the user's `shell.theme.context`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub context: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeSlotOverride {
    #[serde(default)]
    pub nodes: Vec<ComponentPlacement>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComponentPlacement {
    pub id: String,
    #[serde(rename = "use")]
    pub contribution: String,
    #[serde(default)]
    pub props: serde_json::Map<String, serde_json::Value>,
}

/// A composition's authority over one extension point.
///
/// This is what makes a shell family a *family*: it can replace `@mesh/audio`'s
/// settings page with its own, hide a page it does not want, and fix the order
/// — all without touching the audio module.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SlotOverride {
    /// Contributing module id → replacement module id.
    #[serde(default)]
    pub replace: BTreeMap<String, String>,
    /// Contributing module ids whose contributions are not rendered.
    #[serde(default)]
    pub suppress: BTreeSet<String>,
    /// Explicit render order by contributing module id. Modules not listed keep
    /// their declared order after the listed ones.
    #[serde(default)]
    pub order: Vec<String>,
}

impl SlotOverride {
    fn merge_from(&mut self, other: &Self) {
        for (from, to) in &other.replace {
            self.replace.insert(from.clone(), to.clone());
        }
        self.suppress.extend(other.suppress.iter().cloned());
        if !other.order.is_empty() {
            self.order = other.order.clone();
        }
    }
}

/// A composition resolved through its `extends` chain and the user's profile.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EffectiveComposition {
    pub spec: CompositionSpec,
    pub dependency_forks: BTreeMap<String, String>,
    /// The composition module this was resolved from, if any. A profile with no
    /// `from` is a hand-built composition — the pre-composition behavior, still
    /// fully supported.
    pub source_module: Option<String>,
    /// Effective host preset, separate from the profile's shell provenance.
    pub host: Option<String>,
    /// The selected source version is part of profile provenance. A module id
    /// alone is not enough to reproduce which installed composition supplied
    /// the effective roots and bindings.
    pub source_version: Option<String>,
    /// User overrides that no longer match anything the composition declares.
    ///
    /// Retained rather than dropped: discarding them would lose the user's work
    /// on every upstream rename. `mesh profile prune` clears them on request.
    pub orphaned_overrides: Vec<String>,
    /// The composition's active roots as designed, for layout preferences.
    /// Empty for a hand-built profile, whose placements are all the user's.
    pub layout: super::ProfileLayoutDesign,
}

impl EffectiveComposition {
    /// Project back into a [`ShellProfile`] so the existing activation closure,
    /// root-graph application, and transactional switch work unchanged.
    pub fn to_profile(&self) -> ShellProfile {
        let is_orphaned = |instance_id: &str| {
            self.orphaned_overrides.iter().any(|orphan| {
                orphan == instance_id || orphan == &format!("nodeSlots.{instance_id}")
            })
        };
        let roots = self
            .spec
            .roots
            .iter()
            .filter(|(instance_id, _)| !is_orphaned(instance_id))
            .map(|(instance_id, instance)| (instance_id.clone(), instance.clone()))
            .collect();
        let node_slots = self
            .spec
            .node_slots
            .iter()
            .filter(|(instance_id, _)| {
                !is_orphaned(instance_id)
                    && self
                        .spec
                        .roots
                        .get(*instance_id)
                        .is_some_and(ProfileRootInstance::is_active)
            })
            .map(|(instance_id, slots)| (instance_id.clone(), slots.clone()))
            .collect();
        ShellProfile {
            schema_version: super::PROFILE_SCHEMA_VERSION,
            revision: 0,
            from: self.source_module.as_ref().map(|module| CompositionRef {
                module: module.clone(),
                version: self.source_version.clone(),
            }),
            roots,
            background_services: self.spec.background_services.clone(),
            providers: self.spec.providers.clone(),
            dependency_forks: self.dependency_forks.clone(),
            remove_background_services: self.spec.remove_background_services.clone(),
            remove_providers: self.spec.remove_providers.clone(),
            slots: self.spec.slots.clone(),
            resources: self.spec.resources.clone(),
            node_slots,
            settings: self.spec.settings.clone(),
            context: self.spec.context.clone(),
            layout: self.layout.clone(),
        }
    }
}

impl ModuleManifest {
    /// A host preset supplies only service defaults across its entire
    /// inheritance chain. A shell can inherit its layout from a base.
    pub(super) fn is_host_preset(&self, manifests: &[ModuleManifest]) -> bool {
        let Some(spec) = self.mesh.compose.as_ref() else {
            return false;
        };
        if self.mesh.kind != ModuleKind::Composition || !host::is_wiring_only(self, spec) {
            return false;
        }
        let has_defaults = |spec: &CompositionSpec| {
            !spec.providers.is_empty() || !spec.background_services.is_empty()
        };
        let Some(parent) = self.mesh.extends.as_deref() else {
            return has_defaults(spec);
        };
        let compositions = manifests
            .iter()
            .filter(|m| m.mesh.kind == ModuleKind::Composition)
            .map(|m| (m.name.as_str(), m))
            .collect();
        host::defaults(parent, &compositions)
            .is_ok_and(|base| has_defaults(spec) || has_defaults(&base))
    }
}

/// Identifies the composition module a profile instantiates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompositionRef {
    pub module: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// Resolve a shell with its fallback host when no machine root is available.
pub fn resolve_composition<'a>(
    profile: &ShellProfile,
    manifests: impl IntoIterator<Item = &'a ModuleManifest>,
) -> Result<EffectiveComposition, ModuleManifestError> {
    resolve_composition_with_host(profile, None, manifests)
}

/// Resolve the machine host, shell inheritance and profile overrides in order.
/// An explicit host replaces the shell's fallback without loading that fallback.
pub fn resolve_composition_with_host<'a>(
    profile: &ShellProfile,
    machine_host: Option<&str>,
    manifests: impl IntoIterator<Item = &'a ModuleManifest>,
) -> Result<EffectiveComposition, ModuleManifestError> {
    resolve_layers(profile, manifests, |fallback| machine_host.or(fallback).map(str::to_owned))
}

/// Roots and theme pins are independent of machine wiring. Package inspection
/// can read them before a host is selected or even installed.
pub(super) fn resolve_layout<'a>(
    profile: &ShellProfile,
    manifests: impl IntoIterator<Item = &'a ModuleManifest>,
) -> Result<EffectiveComposition, ModuleManifestError> {
    resolve_layers(profile, manifests, |_| None)
}

fn resolve_layers<'a>(
    profile: &ShellProfile,
    manifests: impl IntoIterator<Item = &'a ModuleManifest>,
    choose_host: impl FnOnce(Option<&str>) -> Option<String>,
) -> Result<EffectiveComposition, ModuleManifestError> {
    let manifests = manifests.into_iter().collect::<Vec<_>>();
    let compositions: HashMap<&str, &ModuleManifest> = manifests
        .iter()
        .filter(|manifest| manifest.mesh.kind == ModuleKind::Composition)
        .map(|manifest| (manifest.name.as_str(), *manifest))
        .collect();
    let mountable = |module_id: &str| {
        manifests
            .iter()
            .any(|manifest| manifest.name == module_id && manifest.mesh.kind.is_mountable_root())
    };

    let chain = profile
        .from
        .as_ref()
        .map(|from| composition_chain(&from.module, &compositions))
        .transpose()?
        .unwrap_or_default();
    let host = choose_host(chain.iter().find_map(|id| {
        compositions[id.as_str()].mesh.compose.as_ref()?.default_host.as_deref()
    }));
    let mut spec = CompositionSpec::default();
    let source_module = profile.from.as_ref().map(|from| from.module.clone());
    let source_version = profile.from.as_ref().and_then(|from| from.version.clone());

    if let Some(from) = &profile.from {
        let selected = compositions
            .get(from.module.as_str())
            .expect("composition chain already validated the selected module");
        if let Some(requested) = &from.version {
            if mesh_core_service::parse_contract_version(requested).is_none() {
                return Err(ModuleManifestError::Validation(format!(
                    "profile composition version pin '{}' is not a valid semantic version",
                    requested
                )));
            }
            if selected.version != *requested {
                return Err(ModuleManifestError::Validation(format!(
                    "profile selects composition {} version {}, but installed version is {}",
                    from.module, requested, selected.version
                )));
            }
        }
        // Base first, so a derived composition wins where they disagree.
        for module_id in chain.iter().rev() {
            let manifest = compositions[module_id.as_str()];
            if let Some(compose) = &manifest.mesh.compose {
                merge_spec(&mut spec, compose);
            }
        }
    }

    let mut orphaned_overrides = Vec::new();
    let profile_spec = profile.as_composition_spec();
    // A root the composition does not declare is the user's own when the
    // profile explicitly activates an installed UI module (as `profile add`
    // does); otherwise it overrides a root the composition dropped and is
    // reported as orphaned.
    for (instance_id, root) in &profile_spec.roots {
        let added = root.active == Some(true) && mountable(&root.module);
        if profile.from.is_some() && !spec.roots.contains_key(instance_id) && !added {
            orphaned_overrides.push(instance_id.clone());
        }
    }
    for instance_id in profile_spec.node_slots.keys() {
        if profile.from.is_some() && !spec.roots.contains_key(instance_id) {
            orphaned_overrides.push(format!("nodeSlots.{instance_id}"));
        }
    }
    let composed = profile.from.is_some().then(|| spec.clone());
    merge_spec(&mut spec, &profile_spec);
    if let Some(id) = host.as_deref() {
        host::supply_defaults(id, &mut spec, &compositions, &manifests)?;
    }
    let layout = composed
        .map(|composed| design_layout(&composed, &spec, profile, &manifests))
        .unwrap_or_default();

    Ok(EffectiveComposition {
        host,
        layout,
        spec,
        dependency_forks: profile.dependency_forks.clone(),
        source_module,
        source_version,
        orphaned_overrides,
    })
}

/// The active roots of `effective` as `composed` (the composition before the
/// profile's own deltas) placed them, and which of them the profile pins.
fn design_layout(
    composed: &CompositionSpec,
    effective: &CompositionSpec,
    profile: &ShellProfile,
    manifests: &[&ModuleManifest],
) -> super::ProfileLayoutDesign {
    fn settings_field<'a>(
        settings: &'a BTreeMap<String, serde_json::Value>,
        instance_id: &str,
        field: &str,
    ) -> Option<&'a str> {
        settings
            .get(instance_id)?
            .get("surface")?
            .get(field)?
            .as_str()
    }

    let mut design = super::ProfileLayoutDesign::default();
    for (instance_id, root) in effective.roots.iter().filter(|(_, root)| root.is_active()) {
        let module_surface = manifests
            .iter()
            .find(|manifest| manifest.name == root.module)
            .and_then(|manifest| {
                manifest
                    .mesh
                    .surface_layout
                    .as_ref()
                    .or(manifest.mesh.surface.as_ref())
            });
        let composed_surface = composed
            .roots
            .get(instance_id)
            .and_then(|root| root.surface.as_ref());
        let composed_anchor = composed_surface
            .and_then(|surface| surface.anchor.as_deref())
            .or_else(|| settings_field(&composed.settings, instance_id, "anchor"));
        let protocol_role = composed_surface
            .and_then(|surface| surface.role.as_deref())
            .or_else(|| settings_field(&composed.settings, instance_id, "role"))
            .or_else(|| module_surface.and_then(|surface| surface.role.as_deref()))
            .and_then(crate::manifest::canonical_surface_role)
            .unwrap_or("layer");
        let anchor = (protocol_role == "layer").then(|| {
            composed_anchor
                .or_else(|| module_surface.and_then(|surface| surface.anchor.as_deref()))
                .and_then(crate::manifest::canonical_surface_edge)
                .unwrap_or("top")
        });
        if composed_anchor.is_none() {
            design.module_anchored.insert(instance_id.clone());
        }
        let pinned = profile
            .roots
            .get(instance_id)
            .and_then(|root| root.surface.as_ref())
            .is_some_and(|surface| surface.anchor.is_some())
            || settings_field(&profile.settings, instance_id, "anchor").is_some();
        design.roots.push(super::LayoutRoot {
            id: instance_id.clone(),
            role: root
                .role
                .or_else(|| module_surface.and_then(|surface| surface.shell_role)),
            anchor,
            pinned,
        });
    }
    design
}

/// The `extends` chain from `module_id` upward, most derived first.
pub(crate) fn composition_chain(
    module_id: &str,
    compositions: &HashMap<&str, &ModuleManifest>,
) -> Result<Vec<String>, ModuleManifestError> {
    let mut chain = Vec::new();
    let mut seen = HashSet::new();
    let mut current = module_id.to_string();
    loop {
        let manifest = compositions.get(current.as_str()).ok_or_else(|| {
            ModuleManifestError::Validation(format!(
                "composition {current} is not an installed composition module"
            ))
        })?;
        if !seen.insert(current.clone()) {
            chain.push(current.clone());
            return Err(ModuleManifestError::Validation(format!(
                "composition extends cycle: {}",
                chain.join(" → ")
            )));
        }
        chain.push(current.clone());
        match &manifest.mesh.extends {
            Some(parent) => current = parent.clone(),
            None => break,
        }
    }
    Ok(chain)
}

/// Layer `overlay` onto `base`. More specific wins, per field.
fn merge_spec(base: &mut CompositionSpec, overlay: &CompositionSpec) {
    for (instance_id, instance) in &overlay.roots {
        match base.roots.get_mut(instance_id) {
            Some(existing) => merge_root(existing, instance),
            None => {
                base.roots.insert(instance_id.clone(), instance.clone());
            }
        }
    }
    base.remove_background_services
        .extend(overlay.remove_background_services.iter().cloned());
    base.remove_providers
        .extend(overlay.remove_providers.iter().cloned());
    base.remove_background_services
        .retain(|id| !overlay.background_services.contains(id));
    base.remove_providers
        .retain(|id| !overlay.providers.contains_key(id));
    base.background_services
        .retain(|service| !overlay.remove_background_services.contains(service));
    base.providers
        .retain(|interface, _| !overlay.remove_providers.contains(interface));
    base.background_services
        .extend(overlay.background_services.iter().cloned());
    for (interface, provider) in &overlay.providers {
        base.providers.insert(interface.clone(), provider.clone());
    }

    for (key, value) in &overlay.context {
        base.context.insert(key.clone(), value.clone());
    }

    if overlay.resources.theme.is_some() {
        base.resources.theme = overlay.resources.theme.clone();
    }
    if overlay.resources.theme_binding.is_some() {
        base.resources.theme_binding = overlay.resources.theme_binding;
    }
    // Ordered chains replace rather than merge: an icon or font chain is an
    // ordered fallback list, and interleaving two orderings has no meaning.
    // A present chain replaces even when empty, which selects no packs.
    for (target, chain) in [
        (&mut base.resources.icons, &overlay.resources.icons),
        (&mut base.resources.fonts, &overlay.resources.fonts),
        (&mut base.resources.languages, &overlay.resources.languages),
        (&mut base.resources.sounds, &overlay.resources.sounds),
    ] {
        if chain.is_some() {
            target.clone_from(chain);
        }
    }

    for (point, over) in &overlay.slots {
        base.slots
            .entry(point.clone())
            .or_default()
            .merge_from(over);
    }
    for (instance, slots) in &overlay.node_slots {
        let target = base.node_slots.entry(instance.clone()).or_default();
        for (slot, over) in slots {
            target.insert(slot.clone(), over.clone());
        }
    }

    for (namespace, value) in &overlay.settings {
        match base.settings.get_mut(namespace) {
            Some(existing) => mesh_core_config::merge_json(existing, value),
            None => {
                base.settings.insert(namespace.clone(), value.clone());
            }
        }
    }
}

/// A root instance layers per field, so a user changing one surface field does
/// not discard the composition's other placement decisions.
fn merge_root(base: &mut ProfileRootInstance, overlay: &ProfileRootInstance) {
    if !overlay.module.is_empty() {
        base.module = overlay.module.clone();
    }
    if overlay.active.is_some() {
        base.active = overlay.active;
    }
    if overlay.role.is_some() {
        base.role = overlay.role;
    }
    if let Some(surface) = &overlay.surface {
        base.surface = Some(match base.surface.take() {
            Some(existing) => merge_surface(existing, surface),
            None => surface.clone(),
        });
    }
}

macro_rules! merge_surface_fields {
    ($base:expr, $overlay:expr, $($field:ident),+ $(,)?) => {
        $(if $overlay.$field.is_some() {
            $base.$field = $overlay.$field.clone();
        })+
    };
}

fn merge_surface(
    mut base: SurfaceLayoutSection,
    overlay: &SurfaceLayoutSection,
) -> SurfaceLayoutSection {
    merge_surface_fields!(
        base,
        overlay,
        role,
        shell_role,
        promotable,
        anchor,
        layer,
        keyboard_mode,
        visible_on_start,
        center,
        blur,
        output,
        title,
        app_id,
        resizable,
        decorations,
    );
    base
}

/// Apply a composition's extension point overrides to the graph's resolved
/// contributions for one host.
///
/// Precedence, most specific first: composition override, module-provided
/// contribution, then whatever the host falls back to.
pub fn apply_slot_override<T>(
    contributions: &mut Vec<T>,
    over: &SlotOverride,
    source_module_id: impl Fn(&T) -> String,
    set_source_module_id: impl Fn(&mut T, String),
) {
    contributions.retain(|contribution| !over.suppress.contains(&source_module_id(contribution)));
    for contribution in contributions.iter_mut() {
        if let Some(replacement) = over.replace.get(&source_module_id(contribution)) {
            set_source_module_id(contribution, replacement.clone());
        }
    }
    if over.order.is_empty() {
        return;
    }
    let rank = |contribution: &T| {
        over.order
            .iter()
            .position(|module_id| *module_id == source_module_id(contribution))
            .unwrap_or(usize::MAX)
    };
    contributions.sort_by_key(rank);
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_config::SettingsStore;

    fn manifest(json: &str) -> ModuleManifest {
        ModuleManifest::from_json_str(json).unwrap()
    }

    fn composition(name: &str, extends: Option<&str>, compose: &str) -> ModuleManifest {
        let extends = extends
            .map(|parent| format!(r#""extends":"{parent}","#))
            .unwrap_or_default();
        manifest(&format!(
            r#"{{"name":"{name}","version":"1.0.0","mesh":{{"apiVersion":"0.1",
               "kind":"composition",{extends}"compose":{compose}}}}}"#
        ))
    }

    fn profile(json: &str) -> ShellProfile {
        ShellProfile::from_json_str(json).unwrap()
    }

    fn side_layout() -> Vec<ModuleManifest> {
        let ui = |name: &str, surface: &str| {
            manifest(&format!(
                r#"{{"name":"{name}","version":"1.0.0","mesh":{{"apiVersion":"0.1","kind":"ui",
                   "entry":"main.mesh","surface":{surface}}}}}"#
            ))
        };
        vec![
            ui("@me/rail", r#"{"anchor":"left","shell_role":"dock"}"#),
            ui("@me/notes", r#"{"anchor":"top"}"#),
            ui("@me/bar", r#"{"anchor":"top","shell_role":"panel"}"#),
            ui("@me/app", r#"{"role":"window"}"#),
            composition(
                "@me/desk",
                None,
                r#"{"roots":{
                     "@me/rail#default":{"module":"@me/rail"},
                     "@me/notes#default":{"module":"@me/notes","role":"notifications"},
                     "@me/bar#default":{"module":"@me/bar"},
                     "@me/app#default":{"module":"@me/app"}},
                   "settings":{"@me/notes#default":{"surface":{"anchor":"right"}}}}"#,
            ),
        ]
    }

    fn placed(manifests: &[ModuleManifest], profile: &str, shared: serde_json::Value) -> SettingsStore {
        let resolved = resolve_composition(&profile_from(profile), manifests.iter())
            .unwrap()
            .to_profile();
        crate::package::effective_profile_settings(
            SettingsStore::from_value("settings.json", shared).unwrap(),
            Some(&resolved),
        )
        .unwrap()
    }

    fn profile_from(json: &str) -> ShellProfile {
        let mut document: serde_json::Value = serde_json::from_str(json).unwrap();
        document["schemaVersion"] = 3.into();
        document["from"] = serde_json::json!({ "module": "@me/desk" });
        profile(&document.to_string())
    }

    fn anchor(store: &SettingsStore, instance: &str) -> Option<String> {
        store
            .namespace(instance)
            .get("surface")
            .and_then(|surface| surface.get("anchor"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    }

    #[test]
    fn wallpaper_is_declared_per_root_without_changing_placement() {
        let manifests = [
            manifest(
                r#"{"name":"@me/scenery","version":"1.0.0","mesh":{"apiVersion":"0.1",
                    "kind":"ui","entry":"main.mesh","minRuntime":5,
                    "surface":{"shell_role":"wallpaper","anchor":"top","layer":"background"}}}"#,
            ),
            composition(
                "@me/desk",
                None,
                r#"{"roots":{
                     "@me/scenery#desktop":{"module":"@me/scenery"},
                     "@me/scenery#tools":{"module":"@me/scenery","role":"panel",
                        "surface":{"anchor":"bottom","layer":"top"}}}}"#,
            ),
        ];
        let design = resolve_composition(&profile_from("{}"), manifests.iter())
            .unwrap()
            .layout;
        let roles = design
            .roots
            .iter()
            .map(|root| (root.role.unwrap().as_str(), root.anchor))
            .collect::<Vec<_>>();
        assert_eq!(roles, [("wallpaper", Some("top")), ("panel", Some("bottom"))]);
    }

    #[test]
    fn designed_layout_reads_roles_and_anchors_through_the_composition() {
        let manifests = side_layout();
        let design = resolve_composition(&profile_from("{}"), manifests.iter())
            .unwrap()
            .layout;
        let summary = design
            .roots
            .iter()
            .map(|root| (root.id.as_str(), root.role, root.anchor, root.pinned))
            .collect::<Vec<_>>();
        use crate::package::ShellRole::{Dock, Notifications, Panel};
        assert_eq!(
            summary,
            [
                ("@me/app#default", None, None, false),
                ("@me/bar#default", Some(Panel), Some("top"), false),
                ("@me/notes#default", Some(Notifications), Some("right"), false),
                ("@me/rail#default", Some(Dock), Some("left"), false),
            ]
        );
        assert!(design.module_anchored.contains("@me/rail#default"));
        assert!(!design.module_anchored.contains("@me/notes#default"));

        let hand_built = resolve_composition(
            &profile(r#"{"schemaVersion":3,"roots":{"@me/rail#default":{"module":"@me/rail"}}}"#),
            manifests.iter(),
        )
        .unwrap();
        assert!(hand_built.layout.roots.is_empty());
    }

    #[test]
    fn dock_side_resolves_layout_then_global_then_profile() {
        let manifests = side_layout();
        let global_right = serde_json::json!({"shell":{"layout":{"dock_side":"right"}}});

        let designed = placed(&manifests, "{}", serde_json::json!({}));
        assert_eq!(anchor(&designed, "@me/rail#default"), None);
        assert_eq!(anchor(&designed, "@me/notes#default").as_deref(), Some("right"));

        let mirrored = placed(&manifests, "{}", global_right.clone());
        assert_eq!(anchor(&mirrored, "@me/rail#default").as_deref(), Some("right"));
        assert_eq!(anchor(&mirrored, "@me/notes#default").as_deref(), Some("left"));
        assert_eq!(anchor(&mirrored, "@me/bar#default"), None);
        assert_eq!(anchor(&mirrored, "@me/app#default"), None);
        assert_eq!(
            mirrored.shell().layout.dock_side,
            mesh_core_config::DockSide::Right
        );

        let as_designed = placed(
            &manifests,
            r#"{"settings":{"shell":{"layout":{"dock_side":"layout"}}}}"#,
            global_right.clone(),
        );
        assert_eq!(anchor(&as_designed, "@me/rail#default"), None);
        assert_eq!(anchor(&as_designed, "@me/notes#default").as_deref(), Some("right"));

        let profile_right = placed(
            &manifests,
            r#"{"settings":{"shell":{"layout":{"dock_side":"right"}}}}"#,
            serde_json::json!({"shell":{"layout":{"dock_side":"left"}}}),
        );
        assert_eq!(anchor(&profile_right, "@me/rail#default").as_deref(), Some("right"));
    }

    #[test]
    fn banner_position_respects_profile_values_and_explicit_surface_anchors() {
        let manifests = side_layout();
        let global = serde_json::json!({"shell":{"layout":{"banner_position":"bottom-left"}}});
        for (profile, expected) in [
            ("{}", "bottom-left"),
            (r#"{"settings":{"shell":{"layout":{"banner_position":"layout"}}}}"#, "right"),
            (r#"{"settings":{"shell":{"layout":{"banner_position":"top-right"}}}}"#, "top-right"),
            (r#"{"roots":{"@me/notes#default":{"surface":{"anchor":"bottom-right"}}}}"#, "bottom-right"),
            (r#"{"settings":{"@me/notes#default":{"surface":{"anchor":"top"}}}}"#, "top"),
        ] {
            let settings = placed(&manifests, profile, global.clone());
            assert_eq!(anchor(&settings, "@me/notes#default").as_deref(), Some(expected));
            assert_eq!(anchor(&settings, "@me/rail#default"), None);
        }
    }

    #[test]
    fn a_placement_the_user_wrote_survives_mirroring() {
        let manifests = side_layout();
        let global_right = serde_json::json!({"shell":{"layout":{"dock_side":"right"}}});
        let pinned_root = placed(
            &manifests,
            r#"{"roots":{"@me/notes#default":{"surface":{"anchor":"right"}}}}"#,
            global_right.clone(),
        );
        assert_eq!(anchor(&pinned_root, "@me/rail#default").as_deref(), Some("right"));
        assert_eq!(anchor(&pinned_root, "@me/notes#default").as_deref(), Some("right"));

        let pinned_setting = placed(
            &manifests,
            r#"{"settings":{"@me/notes#default":{"surface":{"anchor":"bottom"}}}}"#,
            global_right.clone(),
        );
        assert_eq!(anchor(&pinned_setting, "@me/notes#default").as_deref(), Some("bottom"));

        let mut shared = global_right;
        shared["@me/rail#default"] = serde_json::json!({"surface":{"anchor":"left"}});
        let shared_placement = placed(&manifests, "{}", shared);
        assert_eq!(anchor(&shared_placement, "@me/rail#default").as_deref(), Some("left"));
        assert_eq!(anchor(&shared_placement, "@me/notes#default").as_deref(), Some("left"));
    }

    #[test]
    fn docks_on_both_sides_keep_the_design_and_report_it() {
        let mut manifests = side_layout();
        manifests.push(manifest(
            r#"{"name":"@me/shelf","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui",
               "entry":"main.mesh","surface":{"anchor":"right","shell_role":"dock"}}}"#,
        ));
        let store = placed(
            &manifests,
            r#"{"roots":{"@me/shelf#default":{"module":"@me/shelf","active":true}}}"#,
            serde_json::json!({"shell":{"layout":{"dock_side":"right"}}}),
        );
        assert_eq!(anchor(&store, "@me/rail#default"), None);
        let diagnostic = store
            .diagnostics()
            .iter()
            .find(|diagnostic| diagnostic.key_path == "layout.dock_side")
            .expect("ambiguous dock sides are reported");
        assert!(diagnostic.message.contains("docks on both sides"));
    }

    #[test]
    fn compose_context_layers_over_the_users_and_is_not_a_theme_pin() {
        let mut manifests = side_layout();
        manifests.push(composition(
            "@me/dense",
            Some("@me/desk"),
            r#"{"context":{"density":"compact","glyphs":["ascii","label"]}}"#,
        ));
        let mut document: serde_json::Value = serde_json::json!({
            "schemaVersion": 3,
            "from": { "module": "@me/dense" },
            "settings": { "shell": { "theme": { "context": { "motion": "reduced" } } } },
        });
        let authored = profile(&document.to_string());
        assert!(!crate::package::profile_pins_theme(&authored));
        let resolved = resolve_composition(&authored, manifests.iter())
            .unwrap()
            .to_profile();
        let store = crate::package::effective_profile_settings(
            SettingsStore::from_value(
                "settings.json",
                serde_json::json!({"shell":{"theme":{"context":{"density":"spacious","form":"compact"}}}}),
            )
            .unwrap(),
            Some(&resolved),
        )
        .unwrap();
        assert_eq!(
            serde_json::json!(store.shell().theme.context),
            serde_json::json!({
                "density": "compact", "form": "compact", "motion": "reduced",
                "glyphs": ["ascii", "label"],
            })
        );

        document["settings"]["shell"]["theme"]["active"] = "@me/pack:pack".into();
        assert!(crate::package::profile_pins_theme(&profile(&document.to_string())));

        let error = ModuleManifest::from_json_str(
            r#"{"name":"@me/desk","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"composition",
               "compose":{"context":{"density":"tiny"}}}}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("mesh.compose.context") && error.contains("tiny"), "{error}");
    }

    #[test]
    fn a_composition_may_not_set_layout_preferences_and_roles_are_closed() {
        let error = ModuleManifest::from_json_str(
            r#"{"name":"@me/desk","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"composition",
               "compose":{"settings":{"shell":{"layout":{"dock_side":"left"}}}}}}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("must not set shell.layout"), "{error}");

        let error = ModuleManifest::from_json_str(
            r#"{"name":"@me/desk","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"composition",
               "compose":{"roots":{"@me/rail#default":{"module":"@me/rail","role":"sidebar"}}}}}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("sidebar"), "{error}");
    }

    #[test]
    fn a_profile_without_provenance_stays_a_hand_built_composition() {
        let resolved = resolve_composition(
            &profile(r#"{"schemaVersion":3,"roots":{"@me/panel#default":{"module":"@me/panel"}}}"#),
            [],
        )
        .unwrap();
        assert!(resolved.source_module.is_none());
        assert_eq!(resolved.spec.roots.len(), 1);
    }

    #[test]
    fn a_derived_composition_wins_over_its_base() {
        let base = composition(
            "@mesh/base",
            None,
            r#"{"providers":{"mesh.audio":"@mesh/pipewire"},
                "resources":{"theme":"@mesh/dark","icons":["@mesh/a","@mesh/b"]}}"#,
        );
        let derived = composition(
            "@alice/desk",
            Some("@mesh/base"),
            r#"{"providers":{"mesh.audio":"@mesh/pulseaudio"},
                "resources":{"icons":["@alice/icons"]}}"#,
        );

        let resolved = resolve_composition(
            &profile(r#"{"schemaVersion":3,"from":{"module":"@alice/desk"}}"#),
            [&base, &derived],
        )
        .unwrap();

        assert_eq!(resolved.spec.providers["mesh.audio"], "@mesh/pulseaudio");
        // Scalar selections inherit; ordered chains replace wholesale.
        assert_eq!(resolved.spec.resources.theme.as_deref(), Some("@mesh/dark"));
        assert_eq!(resolved.spec.resources.icons(), ["@alice/icons"]);
    }

    #[test]
    fn a_paired_theme_binding_is_inherited_by_derived_compositions() {
        let base = composition(
            "@mesh/tapedeck",
            None,
            r#"{"resources":{"theme":"@mesh/tapedeck-theme","themeBinding":"paired"}}"#,
        );
        let derived = composition("@alice/deck", Some("@mesh/tapedeck"), r#"{}"#);
        let resolved = resolve_composition(
            &profile(r#"{"schemaVersion":3,"from":{"module":"@alice/deck"}}"#),
            [&base, &derived],
        )
        .unwrap();
        assert_eq!(resolved.spec.resources.theme_binding, Some(ThemeBinding::Paired));
        assert!(
            ModuleManifest::from_json_str(
                r#"{"name":"@x/y","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"composition",
                   "compose":{"resources":{"themeBinding":"owned"}}}}"#
            )
            .is_err(),
            "unknown bindings are rejected"
        );
    }

    #[test]
    fn a_surface_only_overlay_keeps_an_inactive_root_inactive() {
        let desk = composition(
            "@alice/desk",
            None,
            r#"{"roots":{"@mesh/panel#top":{"module":"@mesh/panel","active":false}}}"#,
        );
        let surface_only = resolve_composition(
            &profile(
                r#"{"schemaVersion":3,"from":{"module":"@alice/desk"},
                    "roots":{"@mesh/panel#top":{"surface":{"anchor":"bottom"}}}}"#,
            ),
            [&desk],
        )
        .unwrap();
        assert!(!surface_only.spec.roots["@mesh/panel#top"].is_active());

        let reenabled = resolve_composition(
            &profile(
                r#"{"schemaVersion":3,"from":{"module":"@alice/desk"},
                    "roots":{"@mesh/panel#top":{"active":true}}}"#,
            ),
            [&desk],
        )
        .unwrap();
        assert!(reenabled.spec.roots["@mesh/panel#top"].is_active());
    }

    #[test]
    fn an_explicit_empty_chain_clears_an_inherited_one() {
        let desk = composition(
            "@alice/desk",
            None,
            r#"{"resources":{"icons":["@mesh/icons"],"fonts":["@mesh/fonts"],
                "languages":["@mesh/sk"]}}"#,
        );
        let cleared = resolve_composition(
            &profile(
                r#"{"schemaVersion":3,"from":{"module":"@alice/desk"},
                    "resources":{"icons":[],"fonts":[],"languages":[]}}"#,
            ),
            [&desk],
        )
        .unwrap();
        assert!(cleared.spec.resources.icons().is_empty());
        assert!(cleared.spec.resources.fonts().is_empty());
        assert!(cleared.spec.resources.languages().is_empty());

        let inherited = resolve_composition(
            &profile(r#"{"schemaVersion":3,"from":{"module":"@alice/desk"}}"#),
            [&desk],
        )
        .unwrap();
        assert_eq!(inherited.spec.resources.icons(), ["@mesh/icons"]);
        assert_eq!(inherited.spec.resources.fonts(), ["@mesh/fonts"]);
        assert_eq!(inherited.spec.resources.languages(), ["@mesh/sk"]);
    }

    #[test]
    fn selected_composition_version_is_preserved_and_mismatches_are_rejected() {
        let desk = manifest(
            r#"{"name":"@alice/desk","version":"2.1.0","mesh":{"apiVersion":"0.1","kind":"composition","compose":{}}}"#,
        );
        let selected = resolve_composition(
            &profile(r#"{"schemaVersion":3,"from":{"module":"@alice/desk","version":"2.1.0"}}"#),
            [&desk],
        )
        .unwrap();
        assert_eq!(selected.source_version.as_deref(), Some("2.1.0"));
        assert_eq!(
            selected.to_profile().from.unwrap().version.as_deref(),
            Some("2.1.0")
        );

        let error = resolve_composition(
            &profile(r#"{"schemaVersion":3,"from":{"module":"@alice/desk","version":"2.0.0"}}"#),
            [&desk],
        )
        .unwrap_err();
        assert!(format!("{error}").contains("installed version is 2.1.0"));
    }

    #[test]
    fn user_deltas_beat_the_composition() {
        let desk = composition(
            "@alice/desk",
            None,
            r#"{"roots":{"@mesh/panel#top":{"module":"@mesh/panel",
                 "surface":{"anchor":"top","layer":"top"}}},
                "settings":{"shell":{"i18n":{"locale":"en-US"},"render":{"blur":{"passes":2}}}}}"#,
        );
        let resolved = resolve_composition(
            &profile(
                r#"{"schemaVersion":3,"from":{"module":"@alice/desk"},
                    "roots":{"@mesh/panel#top":{"module":"@mesh/panel","active":false,
                      "surface":{"anchor":"bottom"}}},
                    "settings":{"shell":{"i18n":{"locale":"sk-SK"}}}}"#,
            ),
            [&desk],
        )
        .unwrap();

        let root = &resolved.spec.roots["@mesh/panel#top"];
        assert!(!root.is_active());
        let surface = root.surface.as_ref().unwrap();
        assert_eq!(surface.anchor.as_deref(), Some("bottom"));
        // A per-field surface merge keeps the composition's other placement.
        assert_eq!(surface.layer.as_deref(), Some("top"));
        // Settings merge per key, not per section.
        assert_eq!(resolved.spec.settings["shell"]["i18n"]["locale"], "sk-SK");
        assert_eq!(
            resolved.spec.settings["shell"]["render"]["blur"]["passes"],
            2
        );
    }

    #[test]
    fn an_override_for_a_root_the_composition_dropped_is_retained_and_reported() {
        let desk = composition("@alice/desk", None, r#"{"roots":{}}"#);
        let resolved = resolve_composition(
            &profile(
                r#"{"schemaVersion":3,"from":{"module":"@alice/desk"},
                    "roots":{"@mesh/gone#default":{"module":"@mesh/gone"}}}"#,
            ),
            [&desk],
        )
        .unwrap();

        assert_eq!(resolved.orphaned_overrides, vec!["@mesh/gone#default"]);
        assert!(resolved.spec.roots.contains_key("@mesh/gone#default"));
    }

    #[test]
    fn an_explicitly_added_root_in_a_composition_backed_profile_is_not_orphaned() {
        let desk = composition(
            "@alice/desk",
            None,
            r#"{"roots":{"@mesh/panel#top":{"module":"@mesh/panel"}}}"#,
        );
        let mut profile = profile(r#"{"schemaVersion":3,"from":{"module":"@alice/desk"}}"#);
        let clock = manifest(
            r#"{"name":"@me/clock","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui",
               "entry":"src/main.mesh","surface":{"anchor":"top"}}}"#,
        );
        let instance = profile.add_root(&clock).unwrap();

        let resolved = resolve_composition(&profile, [&desk, &clock]).unwrap();
        assert!(resolved.orphaned_overrides.is_empty(), "{:?}", resolved.orphaned_overrides);
        let runtime = resolved.to_profile();
        assert!(runtime.roots[&instance].is_active());
        assert!(runtime.roots.contains_key("@mesh/panel#top"));
    }

    #[test]
    fn pruning_orphans_removes_roots_settings_and_node_slots() {
        let desk = composition(
            "@alice/desk",
            None,
            r#"{"roots":{"@mesh/panel#top":{"module":"@mesh/panel"}}}"#,
        );
        let slot = r#"{"bar":{"nodes":[{"id":"clock","use":"@mesh/clock:widget"}]}}"#;
        let mut profile = profile(&format!(
            r#"{{"schemaVersion":3,"from":{{"module":"@alice/desk"}},
                "roots":{{"@mesh/gone#default":{{"module":"@mesh/gone"}}}},
                "settings":{{"@mesh/gone#default":{{"x":1}}}},
                "nodeSlots":{{"@mesh/gone#default":{slot},"@mesh/old#side":{slot},
                    "@mesh/panel#top":{slot}}}}}"#
        ));
        let resolved = resolve_composition(&profile, [&desk]).unwrap();
        assert_eq!(
            resolved.orphaned_overrides,
            vec![
                "@mesh/gone#default",
                "nodeSlots.@mesh/gone#default",
                "nodeSlots.@mesh/old#side"
            ]
        );

        for orphan in &resolved.orphaned_overrides {
            profile.prune_orphaned_override(orphan);
        }

        assert!(profile.roots.is_empty());
        assert!(profile.settings.is_empty());
        assert_eq!(
            profile.node_slots.keys().collect::<Vec<_>>(),
            vec!["@mesh/panel#top"]
        );
        assert!(
            resolve_composition(&profile, [&desk])
                .unwrap()
                .orphaned_overrides
                .is_empty()
        );
    }

    #[test]
    fn profile_settings_merge_objects_and_replace_arrays_scalars_and_nulls() {
        let desk = composition(
            "@alice/desk",
            None,
            r#"{"settings":{"shell":{"a":{"keep":1,"swap":[1,2]},"b":"x","c":{"d":1}}}}"#,
        );
        let resolved = resolve_composition(
            &profile(
                r#"{"schemaVersion":3,"from":{"module":"@alice/desk"},
                    "settings":{"shell":{"a":{"swap":[3]},"b":null,"c":5}}}"#,
            ),
            [&desk],
        )
        .unwrap();

        assert_eq!(
            resolved.spec.settings["shell"],
            serde_json::json!({ "a": { "keep": 1, "swap": [3] }, "b": null, "c": 5 })
        );
    }

    #[test]
    fn an_extends_cycle_is_rejected() {
        let a = composition("@me/a", Some("@me/b"), "{}");
        let b = composition("@me/b", Some("@me/a"), "{}");
        let error = resolve_composition(
            &profile(r#"{"schemaVersion":3,"from":{"module":"@me/a"}}"#),
            [&a, &b],
        )
        .unwrap_err();
        assert!(format!("{error}").contains("extends cycle"));
    }

    #[test]
    fn slot_overrides_layer_through_the_extends_chain() {
        let base = composition(
            "@mesh/base",
            None,
            r#"{"slots":{"mesh.settings.page":{"suppress":["@mesh/noisy"],
                 "order":["@mesh/a","@mesh/b"]}}}"#,
        );
        let derived = composition(
            "@alice/desk",
            Some("@mesh/base"),
            r#"{"slots":{"mesh.settings.page":{"replace":{"@mesh/audio":"@alice/audio-page"},
                 "suppress":["@mesh/other"]}}}"#,
        );
        let resolved = resolve_composition(
            &profile(r#"{"schemaVersion":3,"from":{"module":"@alice/desk"}}"#),
            [&base, &derived],
        )
        .unwrap();

        let over = &resolved.spec.slots["mesh.settings.page"];
        assert_eq!(over.replace["@mesh/audio"], "@alice/audio-page");
        assert!(over.suppress.contains("@mesh/noisy"));
        assert!(over.suppress.contains("@mesh/other"));
        assert_eq!(over.order, vec!["@mesh/a", "@mesh/b"]);
    }

    #[test]
    fn node_slot_lists_replace_wholesale_and_an_empty_list_is_explicit() {
        let base = composition(
            "@mesh/base",
            None,
            r#"{"roots":{"@mesh/panel#top":{"module":"@mesh/panel"}},
                "nodeSlots":{"@mesh/panel#top":{"start":{"nodes":[
                  {"id":"clock","use":"@mesh/items:clock","props":{}}
                ]}}}}"#,
        );
        let resolved = resolve_composition(
            &profile(
                r#"{"schemaVersion":3,"from":{"module":"@mesh/base"},
                    "nodeSlots":{"@mesh/panel#top":{"start":{"nodes":[]}}}}"#,
            ),
            [&base],
        )
        .unwrap();
        assert!(
            resolved.spec.node_slots["@mesh/panel#top"]["start"]
                .nodes
                .is_empty()
        );
    }

    #[test]
    fn applying_a_slot_override_suppresses_replaces_and_reorders() {
        let mut contributions = vec![
            "@mesh/audio".to_string(),
            "@mesh/noisy".to_string(),
            "@mesh/network".to_string(),
        ];
        let over = SlotOverride {
            replace: BTreeMap::from([("@mesh/audio".to_string(), "@alice/audio".to_string())]),
            suppress: BTreeSet::from(["@mesh/noisy".to_string()]),
            order: vec!["@mesh/network".to_string(), "@alice/audio".to_string()],
        };
        apply_slot_override(
            &mut contributions,
            &over,
            |entry| entry.clone(),
            |entry, id| *entry = id,
        );
        assert_eq!(contributions, vec!["@mesh/network", "@alice/audio"]);
    }

    /// The Stage 2 gate: composing through an installed composition module and
    /// writing the same decisions by hand produce the same running shell.
    #[test]
    fn a_composition_backed_profile_matches_the_equivalent_hand_written_one() {
        let compose = r#"{"roots":{"@mesh/panel#top":{"module":"@mesh/panel",
              "surface":{"anchor":"top"}}},
             "providers":{"mesh.audio":"@mesh/pipewire"},
             "resources":{"icons":["@mesh/icons-default"]},
             "settings":{"shell":{"i18n":{"locale":"en-US"}}}}"#;
        let desk = composition("@mesh/desk", None, compose);

        let from_composition = resolve_composition(
            &profile(r#"{"schemaVersion":3,"from":{"module":"@mesh/desk"}}"#),
            [&desk],
        )
        .unwrap();
        let hand_written = resolve_composition(
            &profile(&format!(
                r#"{{"schemaVersion":3,{}}}"#,
                &compose[1..compose.len() - 1]
            )),
            [&desk],
        )
        .unwrap();

        assert_eq!(from_composition.spec, hand_written.spec);
        // Only the provenance differs, which is what makes one updatable.
        assert_eq!(
            from_composition.source_module.as_deref(),
            Some("@mesh/desk")
        );
        assert!(hand_written.source_module.is_none());
    }

    #[test]
    fn inactive_and_orphaned_node_slots_are_not_projected_into_runtime_profile() {
        let desk = composition(
            "@mesh/desk",
            None,
            r#"{"roots":{"@mesh/panel#top":{"module":"@mesh/panel"}},
                "nodeSlots":{"@mesh/panel#top":{"start":{"nodes":[
                  {"id":"clock","use":"@mesh/items:clock"}
                ]}}}}"#,
        );
        let resolved = resolve_composition(
            &profile(
                r#"{"schemaVersion":3,"from":{"module":"@mesh/desk"},
                    "roots":{"@mesh/panel#top":{"active":false},"@mesh/gone#default":{"active":true}},
                    "nodeSlots":{"@mesh/gone#default":{"start":{"nodes":[{"id":"gone","use":"@mesh/items:clock"}]}}}}"#,
            ),
            [&desk],
        )
        .unwrap();
        let runtime = resolved.to_profile();
        assert!(runtime.node_slots.is_empty());
        assert!(!runtime.roots.contains_key("@mesh/gone#default"));
    }

    #[test]
    fn a_composition_may_not_request_capabilities() {
        let error = ModuleManifest::from_json_str(
            r#"{"name":"@me/desk","version":"1","mesh":{"apiVersion":"0.1","kind":"composition",
                "uses":{"capabilities":["exec.command"]}}}"#,
        )
        .unwrap_err();
        assert!(format!("{error}").contains("capabilit"));
    }

    #[test]
    fn a_composition_declares_no_surface_and_no_entry() {
        for field in [
            r#""entry":"src/main.mesh""#,
            r#""surface":{"anchor":"top"}"#,
        ] {
            assert!(
                ModuleManifest::from_json_str(&format!(
                    r#"{{"name":"@me/desk","version":"1","mesh":{{"apiVersion":"0.1",
                       "kind":"composition",{field}}}}}"#
                ))
                .is_err(),
                "composition accepted {field}"
            );
        }
    }
}

#[cfg(test)]
mod removal_tests {
    use super::*;

    #[test]
    fn disabling_an_inherited_service_writes_subtraction_deltas() {
        let desk = ModuleManifest::from_json_str(r#"{"name":"@me/desk","version":"1","mesh":{"apiVersion":"0.1","kind":"composition","compose":{"backgroundServices":["@me/audio"],"providers":{"me.audio":"@me/audio"}}}}"#).unwrap();
        let mut profile =
            ShellProfile::from_json_str(r#"{"schemaVersion":3,"from":{"module":"@me/desk"}}"#)
                .unwrap();
        profile
            .set_background_service_enabled("@me/audio", false, [&desk])
            .unwrap();
        let resolved = resolve_composition(&profile, [&desk]).unwrap();
        assert!(resolved.spec.background_services.is_empty());
        assert!(resolved.spec.providers.is_empty());
        profile
            .set_background_service_enabled("@me/audio", true, [&desk])
            .unwrap();
        assert!(
            resolve_composition(&profile, [&desk])
                .unwrap()
                .spec
                .background_services
                .contains("@me/audio")
        );
    }

    #[test]
    fn service_and_provider_removals_survive_projection_and_more_specific_additions() {
        let manifest = |name: &str, extends: Option<&str>, compose: serde_json::Value| {
            let mut mesh =
                serde_json::json!({"apiVersion":"0.1","kind":"composition","compose":compose});
            if let Some(parent) = extends {
                mesh["extends"] = parent.into();
            }
            ModuleManifest::from_json_str(
                &serde_json::json!({"name":name,"version":"1.0.0","mesh":mesh}).to_string(),
            )
            .unwrap()
        };
        let base = manifest(
            "@me/base",
            None,
            serde_json::json!({"backgroundServices":["@me/audio"],"providers":{"me.audio":"@me/audio"}}),
        );
        let derived = manifest(
            "@me/desk",
            Some("@me/base"),
            serde_json::json!({"removeBackgroundServices":["@me/audio"],"removeProviders":["me.audio"]}),
        );
        let mut profile =
            ShellProfile::from_json_str(r#"{"schemaVersion":3,"from":{"module":"@me/desk"}}"#)
                .unwrap();
        let resolved = resolve_composition(&profile, [&base, &derived]).unwrap();
        assert!(resolved.spec.background_services.is_empty());
        assert!(resolved.spec.providers.is_empty());
        let projected = resolve_composition(&resolved.to_profile(), [&base, &derived]).unwrap();
        assert!(projected.spec.background_services.is_empty());
        assert!(projected.spec.providers.is_empty());
        profile.background_services.insert("@me/audio".into());
        profile
            .providers
            .insert("me.audio".into(), "@me/audio".into());
        let restored = resolve_composition(&profile, [&base, &derived]).unwrap();
        assert!(restored.spec.background_services.contains("@me/audio"));
        assert_eq!(restored.spec.providers["me.audio"], "@me/audio");
        assert!(restored.spec.remove_background_services.is_empty());
        assert!(restored.spec.remove_providers.is_empty());
    }
}
