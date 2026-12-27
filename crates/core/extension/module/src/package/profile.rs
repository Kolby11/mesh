use super::{
    ModuleId, ModuleKind, ModuleManifest, ModuleManifestError, RootLayoutSelection,
    RootModuleGraphManifest, RootThemeSelection,
};
use crate::manifest::SurfaceLayoutSection;
use mesh_core_service::{canonical_interface_name, parse_contract_version, parse_version_req};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

mod portable;
pub use portable::{
    ProfileTransfer, bundle_profile, export_portable_profile, import_portable_profile,
};

pub const PROFILE_SCHEMA_VERSION: u32 = 3;
pub const DEFAULT_PROFILE_ID: &str = "default";

static PROFILE_TEMP_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Keep profile choices distinct from inferred modules. A provider can become
/// ineligible after profile validation, when the graph checks provenance.
#[derive(Default)]
pub(super) struct ProfileActivation {
    roots: Vec<String>,
    dependencies: HashMap<String, Vec<String>>,
}

impl ProfileActivation {
    pub(super) fn retain_reachable(&self, active: &mut BTreeSet<String>) {
        let mut pending = self.roots.iter().collect::<Vec<_>>();
        let mut reachable = HashSet::new();
        while let Some(module) = pending.pop() {
            if active.contains(module) && reachable.insert(module.as_str()) {
                pending.extend(self.dependencies.get(module).into_iter().flatten());
            }
        }
        active.retain(|module| reachable.contains(module.as_str()));
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShellProfile {
    #[serde(default = "default_profile_schema_version")]
    pub schema_version: u32,
    /// Monotonic durable revision used by profile-scoped transactions.
    /// Legacy profiles omit it and begin at zero.
    #[serde(default, skip_serializing_if = "is_zero_revision")]
    pub revision: u64,
    /// The composition module this profile instantiates. Absent means a
    /// hand-built composition: every field below is the whole decision rather
    /// than a delta over an installed composition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<super::CompositionRef>,
    #[serde(default)]
    pub roots: BTreeMap<String, ProfileRootInstance>,
    #[serde(default)]
    pub background_services: BTreeSet<String>,
    #[serde(default)]
    pub providers: BTreeMap<String, String>,
    /// Profile-local substitutions for declared module dependency edges.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dependency_forks: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub remove_background_services: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub remove_providers: BTreeSet<String>,
    #[serde(default)]
    pub resources: ProfileResources,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub slots: BTreeMap<String, super::SlotOverride>,
    /// Sparse ordered placements for author-declared customizable slots.
    #[serde(default)]
    pub node_slots: BTreeMap<String, BTreeMap<String, super::NodeSlotOverride>>,
    /// Sparse preference overrides layered over the shared settings store.
    /// Keys use the same namespaces as `settings.json`; durable module data is
    /// deliberately not stored here.
    #[serde(default)]
    pub settings: BTreeMap<String, serde_json::Value>,
    /// Context keys written at every surface root (`compose.context`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub context: BTreeMap<String, serde_json::Value>,
    /// The composition's roots as designed, filled when a profile is resolved
    /// against its composition. Layout preferences are applied to it.
    #[serde(skip)]
    pub layout: super::ProfileLayoutDesign,
}

/// What [`ShellProfile::remove_root`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootRemoval {
    /// The profile's own root was deleted.
    Removed,
    /// The profile's override was deleted; the composition's root remains.
    ResetToInherited,
    /// An inherited root now has an `active: false` override.
    DeactivatedInherited,
    /// Neither the profile nor its composition has the root.
    Missing,
}

/// The roots a profile inherits from its composition, before its own deltas.
pub fn inherited_roots<'a>(
    profile: &ShellProfile,
    manifests: impl IntoIterator<Item = &'a ModuleManifest>,
) -> Result<BTreeMap<String, ProfileRootInstance>, ModuleManifestError> {
    if profile.from.is_none() {
        return Ok(BTreeMap::new());
    }
    let mut base = profile.clone();
    base.roots.clear();
    base.node_slots.clear();
    Ok(super::composition::resolve_layout(&base, manifests)?.spec.roots)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileRootInstance {
    /// Omitted in a sparse override; the profile key supplies the module id
    /// during load.  Keeping the field optional on input lets `{ "active":
    /// false }` deactivate an inherited root without repeating its identity.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub module: String,
    #[serde(default = "default_entrypoint")]
    pub entrypoint: String,
    /// `None` in a sparse overlay means "inherit"; an effective root with no
    /// decision anywhere is active. Read the effective value with
    /// [`ProfileRootInstance::is_active`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    /// Sparse per-instance placement override. Omission inherits `mesh.surface`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<SurfaceLayoutSection>,
    /// What this root is to the user; omission inherits the module's
    /// `mesh.surface.shell_role`. Layout preferences key on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<super::ShellRole>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileResources {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// Ordered pack chains. `None` inherits the base composition's chain;
    /// `Some(empty)` explicitly selects no packs. Read the effective chain
    /// with the accessor of the same name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icons: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fonts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub languages: Option<Vec<String>>,
    /// Sound-pack modules, most preferred first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sounds: Option<Vec<String>>,
    /// How the shell relates to `theme`; `None` means `recommended`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_binding: Option<ThemeBinding>,
}

/// Whether a composition's chrome follows the user's theme.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThemeBinding {
    /// A standard shell: every surface draws from the contract tokens, so
    /// any theme restyles all of it. The composition's theme is a suggestion.
    #[default]
    Recommended,
    /// An art-directed shell: its own surfaces keep the look designed with
    /// its theme under any theme; the user's theme styles Settings, menus and
    /// popups. Profiles created from it pin that theme.
    Paired,
}

impl ThemeBinding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Recommended => "recommended",
            Self::Paired => "paired",
        }
    }
}

impl ProfileRootInstance {
    /// Effective activation: a root no layer decided about is active.
    pub fn is_active(&self) -> bool {
        self.active.unwrap_or(true)
    }
}

impl ProfileResources {
    pub fn icons(&self) -> &[String] {
        self.icons.as_deref().unwrap_or_default()
    }

    pub fn fonts(&self) -> &[String] {
        self.fonts.as_deref().unwrap_or_default()
    }

    pub fn languages(&self) -> &[String] {
        self.languages.as_deref().unwrap_or_default()
    }

    pub fn sounds(&self) -> &[String] {
        self.sounds.as_deref().unwrap_or_default()
    }

    fn chains_mut(&mut self) -> [&mut Option<Vec<String>>; 4] {
        [
            &mut self.icons,
            &mut self.fonts,
            &mut self.languages,
            &mut self.sounds,
        ]
    }
}

fn default_profile_schema_version() -> u32 {
    PROFILE_SCHEMA_VERSION
}

fn is_zero_revision(revision: &u64) -> bool {
    *revision == 0
}

fn default_entrypoint() -> String {
    "main".into()
}

/// The source module of a `module-id:contribution-id` placement reference,
/// parsed the same way activation queues it.
fn placement_module(contribution: &str) -> Option<&str> {
    contribution
        .rsplit_once(':')
        .map(|(module_id, _)| module_id)
}

fn validate_unique_ordered_ids(field: &str, values: &[String]) -> Result<(), ModuleManifestError> {
    let mut seen = HashSet::new();
    for value in values {
        if !seen.insert(value) {
            return Err(ModuleManifestError::Validation(format!(
                "{field} contains duplicate module '{value}', which would make precedence ambiguous"
            )));
        }
    }
    Ok(())
}

fn version_satisfies_requirement(requirement: &str, version: &str) -> bool {
    parse_version_req(requirement)
        .zip(parse_contract_version(version))
        .is_some_and(|(requirement, version)| requirement.matches(&version))
}

impl Default for ProfileRootInstance {
    fn default() -> Self {
        Self {
            module: String::new(),
            entrypoint: default_entrypoint(),
            active: Some(true),
            surface: None,
            role: None,
        }
    }
}

impl ShellProfile {
    pub fn new() -> Self {
        Self {
            schema_version: PROFILE_SCHEMA_VERSION,
            revision: 0,
            ..Self::default()
        }
    }

    pub fn from_json_str(input: &str) -> Result<Self, ModuleManifestError> {
        let mut profile: Self =
            serde_json::from_str(input).map_err(|source| ModuleManifestError::Json {
                path: PathBuf::from("<profile>"),
                source,
            })?;
        profile.normalize_sparse_roots();
        profile.validate()?;
        Ok(profile)
    }

    pub fn from_path(path: &Path) -> Result<Self, ModuleManifestError> {
        super::validate_regular_file(path, "shell profile")?;
        let content = fs::read_to_string(path).map_err(|source| ModuleManifestError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let mut profile: Self =
            serde_json::from_str(&content).map_err(|source| ModuleManifestError::Json {
                path: path.to_path_buf(),
                source,
            })?;
        profile.normalize_sparse_roots();
        profile.validate()?;
        Ok(profile)
    }

    fn normalize_sparse_roots(&mut self) {
        for (instance_id, instance) in &mut self.roots {
            if instance.module.is_empty()
                && let Some((module, _)) = instance_id.rsplit_once('#')
            {
                instance.module = module.to_string();
            }
        }
    }

    /// This profile's own decisions, as a composition layer.
    pub fn as_composition_spec(&self) -> super::CompositionSpec {
        super::CompositionSpec {
            default_host: None,
            roots: self.roots.clone(),
            background_services: self.background_services.clone(),
            providers: self.providers.clone(),
            remove_background_services: self.remove_background_services.clone(),
            remove_providers: self.remove_providers.clone(),
            resources: self.resources.clone(),
            slots: self.slots.clone(),
            node_slots: self.node_slots.clone(),
            settings: self.settings.clone(),
            context: self.context.clone(),
        }
    }

    pub fn validate(&self) -> Result<(), ModuleManifestError> {
        if self.schema_version != PROFILE_SCHEMA_VERSION {
            return Err(ModuleManifestError::Validation(format!(
                "unsupported profile schemaVersion {}; supported version is {PROFILE_SCHEMA_VERSION}. \
                 Schema 3 adds sparse nodeSlots; set \"schemaVersion\": {PROFILE_SCHEMA_VERSION} to migrate an otherwise valid profile",
                self.schema_version
            )));
        }
        let mut destinations = BTreeSet::new();
        for (upstream, fork) in &self.dependency_forks {
            ModuleId::parse(upstream)?;
            ModuleId::parse(fork)?;
            if upstream == fork
                || self.dependency_forks.contains_key(fork)
                || !destinations.insert(fork)
            {
                return Err(ModuleManifestError::Validation(format!(
                    "profile dependency fork {upstream} -> {fork} forms a chain or ambiguous mapping"
                )));
            }
        }
        for (instance_id, instance) in &self.roots {
            validate_instance_id(instance_id, &instance.module)?;
            if instance.entrypoint.trim().is_empty() {
                return Err(ModuleManifestError::Validation(format!(
                    "profile root {instance_id} has an empty entrypoint"
                )));
            }
            if instance.entrypoint != "main" {
                return Err(ModuleManifestError::Validation(format!(
                    "profile root {instance_id} requests entrypoint '{}', but a module exposes only \
                     its primary component and multiple entrypoints per module are not implemented; \
                     the shell would silently mount 'main' instead, so this value is rejected rather \
                     than honored",
                    instance.entrypoint
                )));
            }
        }
        if let Some(from) = &self.from {
            validate_module_ids([&from.module].into_iter(), "from")?;
            if let Some(version) = &from.version
                && parse_contract_version(version).is_none()
            {
                return Err(ModuleManifestError::Validation(format!(
                    "profile composition version pin '{}' is not a valid semantic version",
                    version
                )));
            }
        }
        validate_module_ids(self.background_services.iter(), "backgroundServices")?;
        validate_module_ids(
            self.remove_background_services.iter(),
            "removeBackgroundServices",
        )?;
        for interface in self.providers.keys().chain(self.remove_providers.iter()) {
            if interface.trim().is_empty() || canonical_interface_name(interface) != *interface {
                return Err(ModuleManifestError::Validation(format!(
                    "invalid provider interface '{interface}'"
                )));
            }
        }
        validate_module_ids(self.providers.values(), "providers")?;
        validate_module_ids(
            self.resources
                .theme
                .iter()
                .chain(self.resources.icons())
                .chain(self.resources.fonts())
                .chain(self.resources.languages())
                .chain(self.resources.sounds()),
            "resources",
        )?;
        validate_unique_ordered_ids("resources.languages", self.resources.languages())?;
        validate_unique_ordered_ids("resources.sounds", self.resources.sounds())?;
        for (instance_id, slots) in &self.node_slots {
            if instance_id.trim().is_empty() {
                return Err(ModuleManifestError::Validation(
                    "nodeSlots cannot contain an empty root instance id".into(),
                ));
            }
            for (slot_name, slot) in slots {
                if slot_name.trim().is_empty() {
                    return Err(ModuleManifestError::Validation(format!(
                        "nodeSlots.{instance_id} cannot contain an empty slot name"
                    )));
                }
                let mut ids = HashSet::new();
                for node in &slot.nodes {
                    if node.id.trim().is_empty() || !ids.insert(node.id.as_str()) {
                        return Err(ModuleManifestError::Validation(format!(
                            "nodeSlots.{instance_id}.{slot_name} has an empty or duplicate placement id '{}'",
                            node.id
                        )));
                    }
                    let Some((module, contribution)) = node.contribution.rsplit_once(':') else {
                        return Err(ModuleManifestError::Validation(format!(
                            "node placement '{}' must use module-id:contribution-id",
                            node.contribution
                        )));
                    };
                    let module = module.to_string();
                    validate_module_ids([&module].into_iter(), "nodeSlots")?;
                    if contribution.trim().is_empty() {
                        return Err(ModuleManifestError::Validation(format!(
                            "node placement '{}' has an empty contribution id",
                            node.contribution
                        )));
                    }
                }
            }
        }
        for (namespace, value) in &self.settings {
            if namespace != "shell" && !namespace.starts_with('@') && !namespace.contains('.') {
                return Err(ModuleManifestError::Validation(format!(
                    "profile settings key '{namespace}' is not a shell, module, instance, or interface namespace"
                )));
            }
            if !value.is_object() {
                return Err(ModuleManifestError::Validation(format!(
                    "profile settings namespace '{namespace}' must contain an object"
                )));
            }
        }
        Ok(())
    }

    /// Mount a module's primary component as the `#default` root instance.
    /// Frontend and component modules share one UI model; a component root
    /// has no declared `mesh.surface`, so its placement comes from core
    /// defaults plus the instance's sparse `surface` override.
    pub fn add_root(&mut self, manifest: &ModuleManifest) -> Result<String, ModuleManifestError> {
        if !manifest.mesh.kind.is_mountable_root() {
            return Err(ModuleManifestError::Validation(format!(
                "{} is {:?}; only ui modules create profile root instances",
                manifest.name, manifest.mesh.kind
            )));
        }
        let instance_id = format!("{}#default", manifest.name);
        self.roots
            .entry(instance_id.clone())
            .and_modify(|instance| instance.active = Some(true))
            .or_insert_with(|| ProfileRootInstance {
                module: manifest.name.clone(),
                entrypoint: "main".into(),
                active: Some(true),
                surface: None,
                role: None,
            });
        Ok(instance_id)
    }

    /// Activate or deactivate a root, writing a sparse `active` override when
    /// the root is inherited from the profile's composition (`inherited`, see
    /// [`inherited_roots`]) rather than declared by the profile itself.
    pub fn set_root_active(
        &mut self,
        instance_id: &str,
        active: bool,
        inherited: &BTreeMap<String, ProfileRootInstance>,
    ) -> Result<(), ModuleManifestError> {
        if let Some(instance) = self.roots.get_mut(instance_id) {
            instance.active = Some(active);
            return Ok(());
        }
        let Some(base) = inherited.get(instance_id) else {
            return Err(ModuleManifestError::Validation(format!(
                "profile has no root instance {instance_id}"
            )));
        };
        self.roots.insert(
            instance_id.to_string(),
            ProfileRootInstance {
                module: base.module.clone(),
                entrypoint: base.entrypoint.clone(),
                active: Some(active),
                surface: None,
                role: None,
            },
        );
        Ok(())
    }

    /// Remove a root from the profile's effective composition. A root the
    /// profile added is deleted; an override of an inherited root is reset to
    /// the composition's version; an inherited root without an override is
    /// deactivated, because the composition would otherwise bring it back.
    pub fn remove_root(
        &mut self,
        instance_id: &str,
        inherited: &BTreeMap<String, ProfileRootInstance>,
    ) -> RootRemoval {
        match (self.roots.remove(instance_id), inherited.get(instance_id)) {
            (Some(_), None) => RootRemoval::Removed,
            (Some(_), Some(_)) => RootRemoval::ResetToInherited,
            (None, Some(base)) => {
                self.roots.insert(
                    instance_id.to_string(),
                    ProfileRootInstance {
                        module: base.module.clone(),
                        entrypoint: base.entrypoint.clone(),
                        active: Some(false),
                        surface: None,
                        role: None,
                    },
                );
                RootRemoval::DeactivatedInherited
            }
            (None, None) => RootRemoval::Missing,
        }
    }

    /// Whether any profile-owned root, provider, service, resource, node-slot
    /// placement, or composition reference points at a module.
    pub fn references_module(&self, module_id: &str) -> bool {
        self.from
            .as_ref()
            .is_some_and(|from| from.module == module_id)
            || self.roots.values().any(|root| root.module == module_id)
            || self
                .dependency_forks
                .iter()
                .any(|(upstream, fork)| upstream == module_id || fork == module_id)
            || self.background_services.contains(module_id)
            || self
                .providers
                .values()
                .any(|provider| provider == module_id)
            || self.slots.values().any(|slot| {
                slot.replace
                    .iter()
                    .any(|(source, target)| source == module_id || target == module_id)
                    || slot.suppress.contains(module_id)
                    || slot.order.iter().any(|id| id == module_id)
            })
            || self.resources.theme.as_deref() == Some(module_id)
            || self.resources.icons().iter().any(|id| id == module_id)
            || self.resources.fonts().iter().any(|id| id == module_id)
            || self.resources.languages().iter().any(|id| id == module_id)
            || self.resources.sounds().iter().any(|id| id == module_id)
            || self
                .node_slots
                .values()
                .flat_map(|slots| slots.values())
                .flat_map(|slot| slot.nodes.iter())
                .any(|node| placement_module(&node.contribution) == Some(module_id))
    }

    /// Removes one entry of [`EffectiveComposition::orphaned_overrides`]:
    /// `nodeSlots.<instance>` drops that instance's slot map, and a root
    /// instance id drops the root together with its settings and slot map.
    ///
    /// [`EffectiveComposition::orphaned_overrides`]: super::EffectiveComposition::orphaned_overrides
    pub fn prune_orphaned_override(&mut self, orphan: &str) {
        if let Some(instance_id) = orphan.strip_prefix("nodeSlots.") {
            self.node_slots.remove(instance_id);
            return;
        }
        self.roots.remove(orphan);
        self.settings.remove(orphan);
        self.node_slots.remove(orphan);
    }

    /// Remove all profile-owned references to a forcibly uninstalled module,
    /// including tracked-fork mappings on either side and the node-slot maps
    /// of the roots it removes.
    pub fn remove_module_references(&mut self, module_id: &str) {
        self.dependency_forks
            .retain(|upstream, fork| upstream != module_id && fork != module_id);
        let removed_roots = self
            .roots
            .iter()
            .filter(|(_, root)| root.module == module_id)
            .map(|(instance_id, _)| instance_id.clone())
            .collect::<Vec<_>>();
        for instance_id in removed_roots {
            self.node_slots.remove(&instance_id);
        }
        if self
            .from
            .as_ref()
            .is_some_and(|from| from.module == module_id)
        {
            self.from = None;
        }
        self.roots.retain(|_, root| root.module != module_id);
        self.background_services.remove(module_id);
        self.providers.retain(|_, provider| provider != module_id);
        if self.resources.theme.as_deref() == Some(module_id) {
            self.resources.theme = None;
        }
        for chain in self.resources.chains_mut().into_iter().flatten() {
            chain.retain(|id| id != module_id);
        }
        for slot in self.slots.values_mut() {
            slot.replace
                .retain(|source, target| source != module_id && target != module_id);
            slot.suppress.remove(module_id);
            slot.order.retain(|id| id != module_id);
        }
        for slots in self.node_slots.values_mut() {
            for slot in slots.values_mut() {
                slot.nodes
                    .retain(|node| placement_module(&node.contribution) != Some(module_id));
            }
        }
    }

    /// Toggle an explicit background service without rewriting composition
    /// defaults. Disabling also subtracts inherited bindings to that provider;
    /// required service inference remains independent of this root decision.
    pub fn set_background_service_enabled<'a>(
        &mut self,
        module_id: &str,
        enabled: bool,
        manifests: impl IntoIterator<Item = &'a ModuleManifest>,
    ) -> Result<(), ModuleManifestError> {
        self.set_background_service_enabled_with_host(module_id, enabled, None, manifests)
    }

    /// Edit one background service in a profile layered over a machine host.
    pub fn set_background_service_enabled_with_host<'a>(
        &mut self,
        module_id: &str,
        enabled: bool,
        machine_host: Option<&str>,
        manifests: impl IntoIterator<Item = &'a ModuleManifest>,
    ) -> Result<(), ModuleManifestError> {
        ModuleId::parse(module_id)?;
        if enabled {
            self.remove_background_services.remove(module_id);
            self.background_services.insert(module_id.to_string());
        } else {
            let resolved = super::resolve_composition_with_host(self, machine_host, manifests)?;
            self.background_services.remove(module_id);
            self.remove_background_services
                .insert(module_id.to_string());
            self.remove_providers.extend(
                resolved
                    .spec
                    .providers
                    .iter()
                    .filter(|(_, provider)| provider.as_str() == module_id)
                    .map(|(interface, _)| interface.clone()),
            );
            self.providers.retain(|_, provider| provider != module_id);
        }
        Ok(())
    }

    /// Resolve the modules needed by this profile. Roots are explicit; declared
    /// module/resource dependencies and sole interface providers are inferred.
    pub fn active_module_ids<'a>(
        &self,
        manifests: impl IntoIterator<Item = &'a ModuleManifest>,
    ) -> Result<HashSet<String>, ModuleManifestError> {
        self.active_module_ids_with_host(None, manifests)
    }

    /// Resolve activation with the same machine host as the target root graph.
    pub fn active_module_ids_with_host<'a>(
        &self,
        machine_host: Option<&str>,
        manifests: impl IntoIterator<Item = &'a ModuleManifest>,
    ) -> Result<HashSet<String>, ModuleManifestError> {
        let list = manifests.into_iter().collect::<Vec<_>>();
        let resolved = super::resolve_composition_with_host(self, machine_host, list.iter().copied())?;
        self.resolve_activation(&list, &resolved, None)
    }

    fn resolve_activation(
        &self,
        manifest_list: &[&ModuleManifest],
        effective: &super::EffectiveComposition,
        mut activation: Option<&mut ProfileActivation>,
    ) -> Result<HashSet<String>, ModuleManifestError> {
        self.validate()?;
        let mut manifests = HashMap::new();
        for manifest in manifest_list.iter().copied() {
            if manifests.insert(manifest.name.as_str(), manifest).is_some() {
                return Err(ModuleManifestError::Validation(format!(
                    "duplicate installed module manifest '{}'",
                    manifest.name
                )));
            }
        }
        for (upstream, fork) in &self.dependency_forks {
            let source = manifests.get(upstream.as_str()).ok_or_else(|| {
                ModuleManifestError::Validation(format!(
                    "fork upstream {upstream} is not installed"
                ))
            })?;
            let target = manifests.get(fork.as_str()).ok_or_else(|| {
                ModuleManifestError::Validation(format!("fork {fork} is not installed"))
            })?;
            if source.mesh.kind != target.mesh.kind {
                return Err(ModuleManifestError::Validation(format!(
                    "fork {fork} has a different kind from {upstream}"
                )));
            }
            for library in &source.mesh.contributes.libraries {
                if !target
                    .mesh
                    .contributes
                    .libraries
                    .iter()
                    .any(|candidate| candidate.namespace == library.namespace)
                {
                    return Err(ModuleManifestError::Validation(format!(
                        "fork {fork} does not provide library namespace {} from {upstream}",
                        library.namespace
                    )));
                }
            }
        }
        let mut active = HashSet::new();
        let mut queue = VecDeque::new();

        let activation_spec = &effective.spec;
        let mut declared_interface_versions = HashMap::<String, Vec<String>>::new();
        for manifest in manifest_list {
            if let Some(declaration) = &manifest.mesh.interface
                && let Some(version) = &declaration.version
            {
                declared_interface_versions
                    .entry(canonical_interface_name(&declaration.name))
                    .or_default()
                    .push(version.clone());
            }
            for declaration in &manifest.mesh.interfaces {
                if let Some(version) = &declaration.version {
                    declared_interface_versions
                        .entry(canonical_interface_name(&declaration.name))
                        .or_default()
                        .push(version.clone());
                }
            }
        }
        let mut requested_providers = HashMap::new();
        for (interface, module_id) in &activation_spec.providers {
            let interface = canonical_interface_name(interface);
            if let Some(previous) = requested_providers.insert(interface.clone(), module_id)
                && previous != module_id
            {
                return Err(ModuleManifestError::Validation(format!(
                    "profile declares conflicting providers for interface {interface}: {previous} and {module_id}"
                )));
            }
        }
        for language_pack in activation_spec.resources.languages() {
            let manifest = manifests.get(language_pack.as_str()).ok_or_else(|| {
                ModuleManifestError::Validation(format!(
                    "profile references language pack {language_pack}, but it is not installed"
                ))
            })?;
            if manifest.mesh.kind != ModuleKind::LanguagePack {
                return Err(ModuleManifestError::Validation(format!(
                    "profile resource {language_pack} is {:?}; resources.languages requires a language-pack module",
                    manifest.mesh.kind
                )));
            }
        }
        let orphaned = &effective.orphaned_overrides;
        let is_active_host = |instance_id: &str| {
            activation_spec
                .roots
                .get(instance_id)
                .is_some_and(ProfileRootInstance::is_active)
                && !orphaned.iter().any(|orphan| {
                    orphan == instance_id || orphan == &format!("nodeSlots.{instance_id}")
                })
        };

        for (instance_id, instance) in &activation_spec.roots {
            if !instance.is_active() || !is_active_host(instance_id) {
                continue;
            }
            queue.push_back(instance.module.clone());
        }
        queue.extend(effective.host.iter().cloned());
        queue.extend(activation_spec.background_services.iter().cloned());
        queue.extend(activation_spec.providers.values().cloned());
        if let Some(theme) = &activation_spec.resources.theme {
            queue.push_back(theme.clone());
        }
        // The selected theme and sound theme are the user's shared choices and
        // follow them across shells (spec 08 §1.1), so every installed one stays
        // selectable regardless of what this composition recommends.
        queue.extend(
            manifest_list
                .iter()
                .filter(|manifest| {
                    matches!(
                        manifest.mesh.kind,
                        ModuleKind::Theme | ModuleKind::SoundPack
                    )
                })
                .map(|manifest| manifest.name.clone()),
        );
        queue.extend(activation_spec.resources.icons().iter().cloned());
        queue.extend(activation_spec.resources.fonts().iter().cloned());
        queue.extend(activation_spec.resources.languages().iter().cloned());
        queue.extend(activation_spec.resources.sounds().iter().cloned());
        if let Some(from) = &self.from {
            let compositions = manifest_list
                .iter()
                .copied()
                .filter(|manifest| manifest.mesh.kind == ModuleKind::Composition)
                .map(|manifest| (manifest.name.as_str(), manifest))
                .collect::<HashMap<_, _>>();
            for composition_id in super::composition_chain(&from.module, &compositions)? {
                queue.push_back(composition_id);
            }
        }

        if let Some(plan) = &mut activation {
            plan.roots.extend(queue.iter().cloned());
        }
        for (instance_id, slots) in &activation_spec.node_slots {
            if !is_active_host(instance_id) {
                continue;
            }
            for slot in slots.values() {
                for node in &slot.nodes {
                    if let Some(module_id) = placement_module(&node.contribution) {
                        if let Some(plan) = &mut activation {
                            let host = &activation_spec.roots[instance_id].module;
                            plan.dependencies
                                .entry(host.clone())
                                .or_default()
                                .push(module_id.to_owned());
                        }
                        queue.push_back(module_id.to_string());
                    }
                }
            }
        }

        while let Some(module_id) = queue.pop_front() {
            if !active.insert(module_id.clone()) {
                continue;
            }
            let manifest = manifests.get(module_id.as_str()).ok_or_else(|| {
                ModuleManifestError::Validation(format!(
                    "active profile references module {module_id}, but it is not installed"
                ))
            })?;

            let previous_len = queue.len();
            queue.extend(
                manifest
                    .mesh
                    .dependencies
                    .modules
                    .iter()
                    .filter(|(_, dependency)| !dependency.is_optional())
                    .map(|(module_id, _)| {
                        self.dependency_forks
                            .get(module_id)
                            .unwrap_or(module_id)
                            .clone()
                    }),
            );
            if manifest.mesh.kind == ModuleKind::Composition
                && let Some(parent) = &manifest.mesh.extends
            {
                queue.push_back(parent.clone());
            }
            queue.extend(manifest.mesh.uses.resources.icons.iter().cloned());
            queue.extend(manifest.mesh.uses.resources.fonts.iter().cloned());
            queue.extend(manifest.mesh.uses.resources.i18n.iter().cloned());
            queue.extend(manifest.mesh.uses.resources.themes.iter().cloned());

            let mut interface_requirements = manifest
                .mesh
                .dependencies
                .backend
                .iter()
                .chain(manifest.mesh.uses.interfaces.iter())
                .map(|(interface, requirement)| {
                    (canonical_interface_name(interface), (requirement.as_str(), false))
                })
                .collect::<BTreeMap<_, _>>();
            // Only a shell declaring its own host fallback requests optional
            // startup. Older compositions and every UI reader remain passive.
            if manifest.mesh.kind == ModuleKind::Composition
                && manifest.mesh.compose.as_ref().is_some_and(|spec| spec.default_host.is_some())
            {
                for (interface, requirement) in &manifest.mesh.uses.optional_interfaces {
                    let interface = canonical_interface_name(interface);
                    if !requested_providers.contains_key(&interface)
                        && !activation_spec.remove_providers.contains(&interface)
                    {
                        interface_requirements.entry(interface).or_insert((requirement.as_str(), true));
                    }
                }
            }
            for (interface, (requirement, optional)) in interface_requirements {
                let compatible_provider = |candidate: &ModuleManifest| {
                    candidate.mesh.kind == ModuleKind::Backend
                        && candidate.mesh.implementations().any(|implementation| {
                            canonical_interface_name(&implementation.interface) == interface
                                && declared_interface_versions.get(&interface).is_some_and(
                                    |versions| {
                                        versions.iter().any(|version| {
                                            super::resolution::provider_eligible(
                                                implementation.version.as_deref(),
                                                requirement,
                                                version,
                                            )
                                        })
                                    },
                                )
                        })
                };
                if optional {
                    let mut eligible = manifests.values().filter(|item| compatible_provider(item));
                    let Some(provider) = eligible.next() else {
                        continue;
                    };
                    if eligible.next().is_some()
                        || activation_spec.remove_background_services.contains(&provider.name)
                    {
                        continue;
                    }
                    queue.push_back(provider.name.clone());
                }
                for candidate in manifests.values().filter(|candidate| {
                    candidate.mesh.kind == ModuleKind::Interface
                        && candidate
                            .mesh
                            .interface
                            .as_ref()
                            .is_some_and(|declaration| {
                                canonical_interface_name(&declaration.name) == interface
                                    && declaration.version.as_deref().is_some_and(|version| {
                                        version_satisfies_requirement(requirement, version)
                                    })
                            })
                }) {
                    queue.push_back(candidate.name.clone());
                }

                if optional {
                    continue;
                }
                if let Some(provider) = requested_providers.get(&interface) {
                    let candidate = manifests.get(provider.as_str()).ok_or_else(|| {
                        ModuleManifestError::Validation(format!(
                            "profile selects provider {provider} for {interface}, but it is not installed"
                        ))
                    })?;
                    if !compatible_provider(candidate) {
                        return Err(ModuleManifestError::Validation(format!(
                            "profile selects provider {provider} for {interface} {requirement}, but it does not provide a compatible version"
                        )));
                    }
                    queue.push_back((*provider).clone());
                    continue;
                }
                let providers = manifests
                    .values()
                    .filter(|candidate| compatible_provider(candidate))
                    .collect::<Vec<_>>();
                let mut providers = providers;
                providers.sort_by(|left, right| left.name.cmp(&right.name));
                if providers.len() == 1 {
                    queue.push_back(providers[0].name.clone());
                } else if providers.len() > 1 {
                    return Err(ModuleManifestError::Validation(format!(
                        "profile requires {interface} {requirement}, but compatible providers are ambiguous: {}",
                        providers
                            .iter()
                            .map(|provider| provider.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )));
                } else if manifests.values().any(|candidate| {
                    candidate.mesh.kind == ModuleKind::Backend
                        && candidate.mesh.implementations().any(|implementation| {
                            canonical_interface_name(&implementation.interface) == interface
                        })
                }) || declared_interface_versions.contains_key(&interface)
                {
                    return Err(ModuleManifestError::Validation(format!(
                        "profile requires {interface} {requirement}, but no installed provider satisfies that version"
                    )));
                }
            }

            if manifest.mesh.kind == ModuleKind::Backend {
                for implementation in manifest.mesh.implementations() {
                    if let Some(base_module) = &implementation.base_module {
                        queue.push_back(base_module.clone());
                    }
                }
            }
            if let Some(plan) = &mut activation
                && queue.len() > previous_len
            {
                plan.dependencies
                    .entry(module_id)
                    .or_default()
                    .extend(queue.range(previous_len..).cloned());
            }
        }
        if !self.dependency_forks.is_empty() {
            fn visit<'a>(
                id: &'a str,
                manifests: &HashMap<&'a str, &'a ModuleManifest>,
                forks: &'a BTreeMap<String, String>,
                visiting: &mut HashSet<&'a str>,
                visited: &mut HashSet<&'a str>,
            ) -> Result<(), ModuleManifestError> {
                if visiting.contains(id) {
                    return Err(ModuleManifestError::Validation(format!(
                        "profile dependency fork creates a dependency cycle at {id}"
                    )));
                }
                if !visited.insert(id) {
                    return Ok(());
                }
                visiting.insert(id);
                if let Some(manifest) = manifests.get(id) {
                    for (dependency, spec) in &manifest.mesh.dependencies.modules {
                        let target = forks.get(dependency).unwrap_or(dependency).as_str();
                        if !spec.is_optional() && manifests.contains_key(target) {
                            visit(target, manifests, forks, visiting, visited)?;
                        }
                    }
                }
                visiting.remove(id);
                Ok(())
            }
            let mut visiting = HashSet::new();
            let mut visited = HashSet::new();
            for id in &active {
                visit(
                    id,
                    &manifests,
                    &self.dependency_forks,
                    &mut visiting,
                    &mut visited,
                )?;
            }
        }
        let resolution = super::resolution::resolve_closure_with_forks(
            active.iter().map(String::as_str),
            manifest_list.iter().copied(),
            &self.dependency_forks,
        );
        if !resolution.is_satisfiable() {
            if let Some(conflict) = resolution.conflicts.first() {
                return Err(ModuleManifestError::Validation(format!(
                    "profile activation rejected: {}",
                    conflict.message()
                )));
            }
            if let Some((dependency, requirers)) = resolution.missing.iter().next() {
                return Err(ModuleManifestError::Validation(format!(
                    "profile activation rejected: required module {dependency} is missing (requested by {})",
                    requirers.iter().cloned().collect::<Vec<_>>().join(", ")
                )));
            }
            if let Some((module_id, reasons)) = resolution
                .blocked
                .iter()
                .find(|(module_id, _)| resolution.required_closure.contains(*module_id))
            {
                return Err(ModuleManifestError::Validation(format!(
                    "profile activation rejected: module {module_id} is blocked because {}",
                    reasons.iter().cloned().collect::<Vec<_>>().join("; ")
                )));
            }
        }
        Ok(active)
    }

    pub fn apply_to_root(
        &self,
        root: &mut RootModuleGraphManifest,
        manifests: &[&ModuleManifest],
    ) -> Result<(), ModuleManifestError> {
        self.apply_activation(root, manifests, None)
    }

    pub(super) fn apply_activation(
        &self,
        root: &mut RootModuleGraphManifest,
        manifests: &[&ModuleManifest],
        activation: Option<&mut ProfileActivation>,
    ) -> Result<(), ModuleManifestError> {
        let resolved = super::resolve_composition_with_host(
            self,
            root.host.as_deref(),
            manifests.iter().copied(),
        )?;
        resolved
            .to_profile()
            .apply_resolved_activation(root, manifests, &resolved, activation)
    }

    pub(super) fn apply_resolved_activation(
        &self,
        root: &mut RootModuleGraphManifest,
        manifests: &[&ModuleManifest],
        resolved: &super::EffectiveComposition,
        activation: Option<&mut ProfileActivation>,
    ) -> Result<(), ModuleManifestError> {
        let active = self.resolve_activation(manifests, resolved, activation)?;
        for (module_id, entry) in &mut root.modules {
            entry.enabled = active.contains(module_id);
        }
        root.disabled.clear();
        root.providers = self.providers.clone().into_iter().collect();
        root.theme = self
            .resources
            .theme
            .as_ref()
            .map(|active| RootThemeSelection {
                active: active.clone(),
                mode: None,
            });
        // The legacy layout entrypoint names a surface; component modules
        // mount as roots too but carry no placement of their own.
        root.layout = self
            .roots
            .values()
            .filter(|instance| instance.is_active())
            .find(|instance| {
                manifests.iter().any(|manifest| {
                    manifest.name == instance.module && manifest.mesh.has_default_placement()
                })
            })
            .map(|instance| RootLayoutSelection {
                entrypoint: format!("{}:{}", instance.module, instance.entrypoint),
            });
        root.validate()
    }
}

impl Default for ShellProfile {
    fn default() -> Self {
        Self {
            schema_version: PROFILE_SCHEMA_VERSION,
            revision: 0,
            from: None,
            roots: BTreeMap::new(),
            background_services: BTreeSet::new(),
            providers: BTreeMap::new(),
            dependency_forks: BTreeMap::new(),
            remove_background_services: BTreeSet::new(),
            remove_providers: BTreeSet::new(),
            slots: BTreeMap::new(),
            resources: ProfileResources::default(),
            node_slots: BTreeMap::new(),
            settings: BTreeMap::new(),
            context: BTreeMap::new(),
            layout: super::ProfileLayoutDesign::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProfilePaths {
    config_dir: PathBuf,
}

impl ProfilePaths {
    pub fn from_root_graph(root_graph_path: &Path) -> Result<Self, ModuleManifestError> {
        let config_dir = root_graph_path.parent().ok_or_else(|| {
            ModuleManifestError::Validation(format!(
                "root module graph has no parent directory: {}",
                root_graph_path.display()
            ))
        })?;
        Ok(Self {
            config_dir: if config_dir.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                config_dir.to_path_buf()
            },
        })
    }

    pub fn profiles_dir(&self) -> PathBuf {
        self.config_dir.join("profiles")
    }

    pub fn active_profile_path(&self) -> PathBuf {
        self.config_dir.join("active-profile")
    }

    pub fn profile_path(&self, profile_id: &str) -> Result<PathBuf, ModuleManifestError> {
        validate_profile_id(profile_id)?;
        Ok(self.profiles_dir().join(format!("{profile_id}.json")))
    }

    pub fn active_profile_id(&self) -> Result<Option<String>, ModuleManifestError> {
        let path = self.active_profile_path();
        // Inspect the link itself: `exists()` follows it, so a dangling or
        // redirected pointer would silently read as "no profile".
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(ModuleManifestError::Io { path, source }),
            Ok(_) => {}
        }
        super::validate_regular_file(&path, "active profile pointer")?;
        let profile_id =
            fs::read_to_string(&path).map_err(|source| ModuleManifestError::Io { path, source })?;
        let profile_id = profile_id.trim();
        validate_profile_id(profile_id)?;
        Ok(Some(profile_id.to_string()))
    }

    pub fn load(&self, profile_id: &str) -> Result<ShellProfile, ModuleManifestError> {
        ShellProfile::from_path(&self.profile_path(profile_id)?)
    }

    pub fn load_or_default(&self, profile_id: &str) -> Result<ShellProfile, ModuleManifestError> {
        let path = self.profile_path(profile_id)?;
        if fs::symlink_metadata(&path)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err(ModuleManifestError::Validation(format!(
                "shell profile {} must not be a symlink",
                path.display()
            )));
        }
        if path.exists() {
            ShellProfile::from_path(&path)
        } else {
            Ok(ShellProfile::new())
        }
    }

    pub fn load_active(&self) -> Result<Option<(String, ShellProfile)>, ModuleManifestError> {
        let Some(profile_id) = self.active_profile_id()? else {
            return Ok(None);
        };
        let profile = self.load(&profile_id)?;
        Ok(Some((profile_id, profile)))
    }

    pub fn save(
        &self,
        profile_id: &str,
        profile: &ShellProfile,
    ) -> Result<(), ModuleManifestError> {
        let lock = self.acquire_control_plane_lock()?;
        self.save_locked(profile_id, profile, &lock)
    }

    pub(super) fn save_locked(
        &self,
        profile_id: &str,
        profile: &ShellProfile,
        _lock: &ControlPlaneLock,
    ) -> Result<(), ModuleManifestError> {
        profile.validate()?;
        self.save_unlocked(&self.profile_path(profile_id)?, profile)
    }

    fn save_unlocked(
        &self,
        path: &Path,
        profile: &ShellProfile,
    ) -> Result<(), ModuleManifestError> {
        let mut content =
            serde_json::to_string_pretty(profile).map_err(|source| ModuleManifestError::Json {
                path: path.to_path_buf(),
                source,
            })?;
        content.push('\n');
        atomic_write_unlocked(path, content.as_bytes())
    }

    /// Persist a profile candidate only if the on-disk profile still has the
    /// expected revision. The returned profile carries the newly committed
    /// revision for callers that keep the candidate in memory.
    pub fn save_if_revision(
        &self,
        profile_id: &str,
        profile: &ShellProfile,
        expected_revision: u64,
    ) -> Result<ShellProfile, ModuleManifestError> {
        let lock = self.acquire_control_plane_lock()?;
        self.save_if_revision_locked(profile_id, profile, expected_revision, &lock)
    }

    pub(super) fn save_if_revision_locked(
        &self,
        profile_id: &str,
        profile: &ShellProfile,
        expected_revision: u64,
        _lock: &ControlPlaneLock,
    ) -> Result<ShellProfile, ModuleManifestError> {
        profile.validate()?;
        if profile.revision != expected_revision {
            return Err(ModuleManifestError::Validation(format!(
                "profile revision conflict: expected {expected_revision}, found {}",
                profile.revision
            )));
        }

        let current_revision = match self.load(profile_id) {
            Ok(current) => current.revision,
            Err(ModuleManifestError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                0
            }
            Err(error) => return Err(error),
        };
        if current_revision != expected_revision {
            return Err(ModuleManifestError::Validation(format!(
                "profile revision conflict: expected {expected_revision}, found {current_revision}"
            )));
        }

        let mut committed = profile.clone();
        committed.revision =
            expected_revision
                .checked_add(1)
                .ok_or(ModuleManifestError::RevisionExhausted {
                    current: expected_revision,
                })?;
        let path = self.profile_path(profile_id)?;
        self.save_unlocked(&path, &committed)?;
        Ok(committed)
    }

    pub(super) fn acquire_control_plane_lock(
        &self,
    ) -> Result<ControlPlaneLock, ModuleManifestError> {
        acquire_control_plane_lock(&self.config_dir)
    }

    /// Restore the active-profile pointer to a previously observed value.
    /// Used to roll back a partially-committed profile switch when a later
    /// transaction step fails after the pointer was already advanced to the
    /// candidate: `None` restores the pre-switch legacy/no-profile state by
    /// removing the pointer file rather than leaving it pointed at a
    /// candidate the running shell never actually adopted.
    pub fn restore_active(&self, profile_id: Option<&str>) -> Result<(), ModuleManifestError> {
        let lock = self.acquire_control_plane_lock()?;
        match profile_id {
            Some(profile_id) => self.set_active_locked(profile_id, &lock),
            None => {
                let path = self.active_profile_path();
                match fs::remove_file(&path) {
                    Ok(()) => Ok(()),
                    Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(source) => Err(ModuleManifestError::Io { path, source }),
                }
            }
        }
    }

    /// Update the pointer only if it still names the profile observed by the caller.
    /// Returns false when another cooperating writer changed it.
    pub fn set_active_if_current(
        &self,
        expected: Option<&str>,
        profile_id: &str,
    ) -> Result<bool, ModuleManifestError> {
        let lock = self.acquire_control_plane_lock()?;
        self.set_active_if_current_locked(expected, profile_id, &lock)
    }

    pub(super) fn set_active_if_current_locked(
        &self,
        expected: Option<&str>,
        profile_id: &str,
        lock: &ControlPlaneLock,
    ) -> Result<bool, ModuleManifestError> {
        if self.active_profile_id()?.as_deref() != expected {
            return Ok(false);
        }
        self.set_active_locked(profile_id, lock)?;
        Ok(true)
    }

    pub fn set_active(&self, profile_id: &str) -> Result<(), ModuleManifestError> {
        let lock = self.acquire_control_plane_lock()?;
        self.set_active_locked(profile_id, &lock)
    }

    pub(super) fn set_active_locked(
        &self,
        profile_id: &str,
        _lock: &ControlPlaneLock,
    ) -> Result<(), ModuleManifestError> {
        let profile_path = self.profile_path(profile_id)?;
        if !profile_path.exists() {
            return Err(ModuleManifestError::Validation(format!(
                "profile {profile_id} does not exist at {}",
                profile_path.display()
            )));
        }
        atomic_write_unlocked(
            &self.active_profile_path(),
            format!("{profile_id}\n").as_bytes(),
        )
    }

    pub fn list(&self) -> Result<Vec<String>, ModuleManifestError> {
        let directory = self.profiles_dir();
        if !directory.exists() {
            return Ok(Vec::new());
        }
        if fs::symlink_metadata(&directory)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err(ModuleManifestError::Validation(format!(
                "profiles directory {} must not be a symlink",
                directory.display()
            )));
        }
        let mut ids = fs::read_dir(&directory)
            .map_err(|source| ModuleManifestError::Io {
                path: directory.clone(),
                source,
            })?
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let path = entry.path();
                (path.extension().and_then(|value| value.to_str()) == Some("json"))
                    .then(|| path.file_stem()?.to_str().map(str::to_string))
                    .flatten()
            })
            .collect::<Vec<_>>();
        ids.sort();
        Ok(ids)
    }
}

fn validate_instance_id(instance_id: &str, module_id: &str) -> Result<(), ModuleManifestError> {
    ModuleId::parse(module_id)?;
    let expected_prefix = format!("{module_id}#");
    let suffix = instance_id
        .strip_prefix(&expected_prefix)
        .unwrap_or_default();
    if !instance_id.starts_with(&expected_prefix)
        || suffix.is_empty()
        || !suffix
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        return Err(ModuleManifestError::Validation(format!(
            "profile root key {instance_id} must use {module_id}#<instance-id>"
        )));
    }
    Ok(())
}

fn validate_module_ids<'a>(
    ids: impl IntoIterator<Item = &'a String>,
    field: &str,
) -> Result<(), ModuleManifestError> {
    for id in ids {
        ModuleId::parse(id).map_err(|_| {
            ModuleManifestError::Validation(format!(
                "profile {field} entry '{id}' must be a module id such as @scope/name"
            ))
        })?;
    }
    Ok(())
}

fn validate_profile_id(profile_id: &str) -> Result<(), ModuleManifestError> {
    if profile_id.is_empty()
        || !profile_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        return Err(ModuleManifestError::Validation(format!(
            "profile id '{profile_id}' must contain only ASCII letters, digits, '-' or '_'"
        )));
    }
    Ok(())
}

pub(super) use mesh_core_config::ControlPlaneLock;

pub(super) fn acquire_control_plane_lock(
    directory: &Path,
) -> Result<ControlPlaneLock, ModuleManifestError> {
    ControlPlaneLock::acquire(directory).map_err(|source| ModuleManifestError::Io {
        path: directory.join(".mesh-control-plane.lock"),
        source,
    })
}

pub(super) fn atomic_write(path: &Path, content: &[u8]) -> Result<(), ModuleManifestError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let _lock = acquire_control_plane_lock(parent)?;
    atomic_write_unlocked(path, content)
}

pub(super) fn atomic_write_unlocked(
    path: &Path,
    content: &[u8],
) -> Result<(), ModuleManifestError> {
    write_atomically(path, content, true)
}

fn write_atomically(path: &Path, content: &[u8], replace: bool) -> Result<(), ModuleManifestError> {
    super::validate_no_symlink_path(path, "package write target")?;
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|source| ModuleManifestError::Io {
        path: parent.to_path_buf(),
        source,
    })?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("profile.json");
    super::transaction::maybe_inject_failure("package.write.before")?;

    for _ in 0..128 {
        let sequence = PROFILE_TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temporary = parent.join(format!(
            ".{file_name}.tmp-{}-{sequence}",
            std::process::id()
        ));
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        if !replace {
            options.mode(0o600);
        }
        let file = match options.open(&temporary) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(source) => {
                return Err(ModuleManifestError::Io {
                    path: temporary,
                    source,
                });
            }
        };
        let result = (|| {
            let mut file = file;
            file.write_all(content)?;
            file.sync_all()?;
            drop(file);
            if replace {
                fs::rename(&temporary, path)?;
            } else {
                // Link only a fully synced file into place. A concurrent
                // creator, even outside the control-plane lock, wins.
                fs::hard_link(&temporary, path)?;
                fs::remove_file(&temporary)?;
            }
            let directory = OpenOptions::new().read(true).open(parent)?;
            directory.sync_all()
        })();
        if let Err(source) = result {
            let _ = fs::remove_file(&temporary);
            return Err(ModuleManifestError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
        super::transaction::maybe_inject_failure("package.write.after")?;
        return Ok(());
    }

    Err(ModuleManifestError::Validation(format!(
        "could not allocate a unique temporary profile file beside {}",
        path.display()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(json: &str) -> ModuleManifest {
        ModuleManifest::from_json_str(json).unwrap()
    }

    #[test]
    fn frontend_install_adds_active_instance_without_copying_surface_defaults() {
        let module = manifest(
            r#"{"name":"@me/weather","version":"1","mesh":{"apiVersion":"0.1","kind":"ui","entry":"src/main.mesh","surface":{"anchor":"top"}}}"#,
        );
        let mut profile = ShellProfile::new();
        let instance_id = profile.add_root(&module).unwrap();
        let instance = &profile.roots[&instance_id];
        assert!(instance.is_active());
        assert!(instance.surface.is_none());
    }

    #[test]
    fn a_symlinked_active_profile_pointer_fails_closed() {
        let root = std::env::temp_dir().join(format!(
            "mesh-active-profile-pointer-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let paths = ProfilePaths::from_root_graph(&root.join("module.json")).unwrap();
        assert_eq!(
            paths.active_profile_id().unwrap(),
            None,
            "a missing pointer is no profile"
        );

        let outside = root.join("outside-pointer");
        std::os::unix::fs::symlink(&outside, paths.active_profile_path()).unwrap();
        assert!(
            paths.active_profile_id().is_err(),
            "a dangling pointer must not read as no profile"
        );
        fs::write(&outside, "desktop\n").unwrap();
        assert!(
            paths.active_profile_id().is_err(),
            "a pointer redirected through a symlink must not be followed"
        );

        fs::remove_file(paths.active_profile_path()).unwrap();
        fs::write(paths.active_profile_path(), "desktop\n").unwrap();
        assert_eq!(
            paths.active_profile_id().unwrap().as_deref(),
            Some("desktop")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn node_slot_placements_are_module_references() {
        let mut profile = ShellProfile::from_json_str(
            r#"{"schemaVersion":3,
                "roots":{"@me/panel#top":{"module":"@me/panel","active":false}},
                "nodeSlots":{"@me/panel#top":{"start":{"nodes":[
                  {"id":"clock","use":"@me/items:clock"},
                  {"id":"tray","use":"@me/tray:tray"}]}}}}"#,
        )
        .unwrap();
        // Referenced even though the host root is inactive: removal would
        // leave a dangling placement that fails when it is re-enabled.
        assert!(profile.references_module("@me/items"));

        profile.remove_module_references("@me/items");
        assert!(!profile.references_module("@me/items"));
        let nodes = &profile.node_slots["@me/panel#top"]["start"].nodes;
        assert_eq!(
            nodes
                .iter()
                .map(|node| node.id.as_str())
                .collect::<Vec<_>>(),
            ["tray"]
        );
        assert!(profile.references_module("@me/tray"));
    }

    #[test]
    fn component_modules_mount_as_roots_and_other_kinds_do_not() {
        let component = manifest(
            r#"{"name":"@me/clock","version":"1","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}"#,
        );
        let backend = manifest(
            r#"{"name":"@me/audio","version":"1","mesh":{"apiVersion":"0.1","kind":"backend","entry":"main.luau"}}"#,
        );
        let mut profile = ShellProfile::new();
        let instance_id = profile.add_root(&component).unwrap();
        assert_eq!(instance_id, "@me/clock#default");
        assert!(profile.roots[&instance_id].is_active());

        let active = profile
            .active_module_ids([&component, &backend])
            .expect("a component root activates");
        assert_eq!(active, HashSet::from(["@me/clock".to_string()]));

        let error = profile.add_root(&backend).unwrap_err().to_string();
        assert!(error.contains("only ui modules"), "{error}");
    }

    #[test]
    fn every_installed_theme_is_active_beside_the_recommended_one() {
        let component = manifest(
            r#"{"name":"@me/clock","version":"1","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}"#,
        );
        let theme = |name: &str| {
            manifest(&format!(
                r#"{{"name":"{name}","version":"1","mesh":{{"apiVersion":"0.1","kind":"theme","contributes":{{"themes":[{{"id":"t","modes":{{"dark":"theme.css"}},"default_mode":"dark"}}]}}}}}}"#
            ))
        };
        let recommended = theme("@me/recommended");
        let chosen = theme("@me/chosen");
        let mut profile = ShellProfile::new();
        profile.add_root(&component).unwrap();
        profile.resources.theme = Some("@me/recommended".into());

        let active = profile
            .active_module_ids([&component, &recommended, &chosen])
            .unwrap();
        assert!(active.contains("@me/recommended"));
        assert!(active.contains("@me/chosen"));
    }

    #[test]
    fn a_component_root_mounts_without_naming_a_layout_entrypoint() {
        let component = manifest(
            r#"{"name":"@me/widget","version":"1","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}"#,
        );
        let mut profile = ShellProfile::new();
        profile.add_root(&component).unwrap();
        let mut root = RootModuleGraphManifest {
            schema_version: 1,
            host: None,
            read_only_roots: Vec::new(),
            install_dir: None,
            modules_dir: "modules".into(),
            capability_approvals: Default::default(),
            trust_policy: Default::default(),
            modules: [(
                "@me/widget".to_string(),
                super::super::InstalledModuleEntry {
                    kind: ModuleKind::Ui,
                    path: "widget".into(),
                    enabled: true,
                },
            )]
            .into_iter()
            .collect(),
            disabled: Vec::new(),
            providers: HashMap::new(),
            layout: None,
            theme: None,
        };
        profile.apply_to_root(&mut root, &[&component]).unwrap();
        assert!(root.modules["@me/widget"].enabled);
        assert!(root.layout.is_none());
    }

    #[test]
    fn activation_infers_declared_dependencies_and_sole_provider() {
        let frontend = manifest(
            r#"{"name":"@me/panel","version":"1","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh","surface":{"anchor":"top"},"uses":{"modules":{"@me/component":"1"},"interfaces":{"mesh.audio":">=1"}}}}"#,
        );
        let component = manifest(
            r#"{"name":"@me/component","version":"1","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}"#,
        );
        let backend = manifest(
            r#"{"name":"@me/audio","version":"1","mesh":{"apiVersion":"0.1","kind":"backend","entry":"main.luau","interfaces":[{"name":"mesh.audio","version":"1","contract":{}}],"implements":[{"interface":"mesh.audio","version":"1"}]}}"#,
        );
        let mut profile = ShellProfile::new();
        profile.add_root(&frontend).unwrap();
        let active = profile
            .active_module_ids([&frontend, &component, &backend])
            .unwrap();
        assert_eq!(
            active,
            HashSet::from([
                "@me/panel".to_string(),
                "@me/component".to_string(),
                "@me/audio".to_string(),
            ])
        );

        let mut root = RootModuleGraphManifest {
            schema_version: 1,
            host: None,
            read_only_roots: Vec::new(),
            install_dir: None,
            modules_dir: "../modules".into(),
            capability_approvals: Default::default(),
            trust_policy: Default::default(),
            modules: [
                ("@me/panel", ModuleKind::Ui),
                ("@me/component", ModuleKind::Ui),
                ("@me/audio", ModuleKind::Backend),
                ("@me/unrelated", ModuleKind::Library),
            ]
            .into_iter()
            .map(|(id, kind)| {
                (
                    id.to_string(),
                    super::super::InstalledModuleEntry {
                        kind,
                        path: id.trim_start_matches("@me/").into(),
                        enabled: true,
                    },
                )
            })
            .collect(),
            disabled: Vec::new(),
            providers: HashMap::new(),
            layout: None,
            theme: None,
        };
        let unrelated = manifest(
            r#"{"name":"@me/unrelated","version":"1","mesh":{"apiVersion":"0.1","kind":"library"}}"#,
        );
        profile
            .apply_to_root(&mut root, &[&frontend, &component, &backend, &unrelated])
            .unwrap();
        assert!(root.modules["@me/panel"].enabled);
        assert!(root.modules["@me/component"].enabled);
        assert!(root.modules["@me/audio"].enabled);
        assert!(!root.modules["@me/unrelated"].enabled);
        assert_eq!(
            root.layout.unwrap().entrypoint,
            "@me/panel:main".to_string()
        );
    }

    #[test]
    fn dependency_fork_is_profile_scoped_and_checks_version() {
        let frontend = manifest(
            r#"{"name":"@me/panel","version":"1","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh","uses":{"modules":{"@me/component":"^1"}}}}"#,
        );
        let upstream = manifest(
            r#"{"name":"@me/component","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}"#,
        );
        let fork = manifest(
            r#"{"name":"@local/component","version":"1.1.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}"#,
        );
        let incompatible = manifest(
            r#"{"name":"@local/component","version":"2.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}"#,
        );
        let mut profile = ShellProfile::new();
        profile.add_root(&frontend).unwrap();
        let original = profile
            .active_module_ids([&frontend, &upstream, &fork])
            .unwrap();
        assert!(original.contains("@me/component"));
        profile
            .dependency_forks
            .insert("@me/component".into(), "@local/component".into());
        let selected = profile
            .active_module_ids([&frontend, &upstream, &fork])
            .unwrap();
        assert!(selected.contains("@local/component"));
        assert!(!selected.contains("@me/component"));
        assert!(
            profile
                .active_module_ids([&frontend, &upstream, &incompatible])
                .is_err()
        );
        let cyclic_fork = manifest(
            r#"{"name":"@local/component","version":"1.1.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh","uses":{"modules":{"@me/panel":"*"}}}}"#,
        );
        assert!(
            profile
                .active_module_ids([&frontend, &upstream, &cyclic_fork])
                .unwrap_err()
                .to_string()
                .contains("cycle")
        );
        let serialized = serde_json::to_string(&profile).unwrap();
        assert_eq!(
            ShellProfile::from_json_str(&serialized)
                .unwrap()
                .dependency_forks,
            profile.dependency_forks
        );
        profile
            .dependency_forks
            .insert("@local/component".into(), "@me/component".into());
        assert!(profile.validate().is_err());
    }

    #[test]
    fn activation_rejects_a_required_module_version_mismatch() {
        let frontend = manifest(
            r#"{"name":"@me/panel","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh","uses":{"modules":{"@me/helpers":"^2.0.0"}}}}"#,
        );
        let helpers = manifest(
            r#"{"name":"@me/helpers","version":"1.5.0","mesh":{"apiVersion":"0.1","kind":"library"}}"#,
        );
        let mut profile = ShellProfile::new();
        profile.add_root(&frontend).unwrap();

        let error = profile
            .active_module_ids([&frontend, &helpers])
            .unwrap_err()
            .to_string();
        assert!(error.contains("@me/helpers"), "{error}");
        assert!(error.contains("^2.0.0"), "{error}");
    }

    #[test]
    fn activation_keeps_an_optional_module_version_mismatch_degraded() {
        let frontend = manifest(
            r#"{"name":"@me/panel","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh","uses":{"modules":{"@me/helpers":{"version":"^2.0.0","optional":true}}}}}"#,
        );
        let helpers = manifest(
            r#"{"name":"@me/helpers","version":"1.5.0","mesh":{"apiVersion":"0.1","kind":"library"}}"#,
        );
        let mut profile = ShellProfile::new();
        profile.add_root(&frontend).unwrap();

        let active = profile.active_module_ids([&frontend, &helpers]).unwrap();
        assert_eq!(active, HashSet::from(["@me/panel".to_string()]));
    }

    #[test]
    fn activation_rejects_an_incompatible_required_interface_provider() {
        let frontend = manifest(
            r#"{"name":"@me/panel","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh","uses":{"interfaces":{"mesh.audio":">=2.0.0"}}}}"#,
        );
        let interface = manifest(
            r#"{"name":"@me/audio-interface","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"interface","interface":{"name":"mesh.audio","version":"1.0.0","contract":{}}}}"#,
        );
        let backend = manifest(
            r#"{"name":"@me/audio","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"backend","implements":[{"interface":"mesh.audio","version":"1.0.0"}]}}"#,
        );
        let mut profile = ShellProfile::new();
        profile.add_root(&frontend).unwrap();

        let error = profile
            .active_module_ids([&frontend, &interface, &backend])
            .unwrap_err()
            .to_string();
        assert!(error.contains("mesh.audio"), "{error}");
        assert!(error.contains("no installed provider"), "{error}");
    }

    #[test]
    fn activation_includes_required_composition_extends_ancestors() {
        let base = manifest(
            r#"{"name":"@me/base","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"composition","compose":{}}}"#,
        );
        let derived = manifest(
            r#"{"name":"@me/derived","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"composition","extends":"@me/base","compose":{"roots":{"@me/panel#top":{"module":"@me/panel"}}}}}"#,
        );
        let panel = manifest(
            r#"{"name":"@me/panel","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}"#,
        );
        let profile = ShellProfile::from_json_str(
            r#"{"schemaVersion":3,"from":{"module":"@me/derived","version":"1.0.0"}}"#,
        )
        .unwrap();

        let active = profile
            .active_module_ids([&base, &derived, &panel])
            .unwrap();
        assert!(active.contains("@me/base"));
        assert!(active.contains("@me/derived"));
        assert!(active.contains("@me/panel"));
    }

    #[test]
    fn composition_version_pins_must_be_semantic_versions() {
        let error = ShellProfile::from_json_str(
            r#"{"schemaVersion":3,"from":{"module":"@me/desk","version":"not-a-version"}}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("not a valid semantic version"), "{error}");
    }

    #[test]
    fn sparse_root_overrides_inherit_the_module_from_the_instance_key() {
        let profile = ShellProfile::from_json_str(
            r#"{"schemaVersion":3,"roots":{"@me/panel#top":{"active":false}}}"#,
        )
        .unwrap();
        let root = &profile.roots["@me/panel#top"];
        assert_eq!(root.module, "@me/panel");
        assert!(!root.is_active());
    }

    #[test]
    fn profile_root_with_a_non_main_entrypoint_is_rejected_rather_than_silently_ignored() {
        let error = ShellProfile::from_json_str(
            r#"{"schemaVersion":3,"roots":{"@me/panel#top":{"module":"@me/panel","entrypoint":"sidebar"}}}"#,
        )
        .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("entrypoint 'sidebar'"), "{message}");
        assert!(message.contains("not implemented"), "{message}");

        // The default entrypoint still loads.
        ShellProfile::from_json_str(
            r#"{"schemaVersion":3,"roots":{"@me/panel#top":{"module":"@me/panel","entrypoint":"main"}}}"#,
        )
        .unwrap();
    }

    #[test]
    fn composition_activation_includes_the_composition_and_its_dependency_closure() {
        let composition = manifest(
            r#"{"name":"@me/desk","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"composition","uses":{"modules":{"@me/helpers":"^1.0.0"}},"compose":{"roots":{"@me/panel#top":{"module":"@me/panel"}}}}}"#,
        );
        let panel = manifest(
            r#"{"name":"@me/panel","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}"#,
        );
        let helpers = manifest(
            r#"{"name":"@me/helpers","version":"1.2.0","mesh":{"apiVersion":"0.1","kind":"library"}}"#,
        );
        let profile = ShellProfile::from_json_str(
            r#"{"schemaVersion":3,"from":{"module":"@me/desk","version":"1.0.0"}}"#,
        )
        .unwrap();
        let active = profile
            .active_module_ids([&composition, &panel, &helpers])
            .unwrap();
        assert!(active.contains("@me/desk"));
        assert!(active.contains("@me/panel"));
        assert!(active.contains("@me/helpers"));
    }

    #[test]
    fn inactive_root_node_slots_do_not_activate_their_contributions() {
        let composition = manifest(
            r#"{"name":"@me/desk","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"composition","compose":{"roots":{"@me/panel#top":{"module":"@me/panel"}},"nodeSlots":{"@me/panel#top":{"start":{"nodes":[{"id":"clock","use":"@me/items:clock"}]}}}}}}"#,
        );
        let panel = manifest(
            r#"{"name":"@me/panel","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}"#,
        );
        let items = manifest(
            r#"{"name":"@me/items","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}"#,
        );
        let profile = ShellProfile::from_json_str(
            r#"{"schemaVersion":3,"from":{"module":"@me/desk","version":"1.0.0"},"roots":{"@me/panel#top":{"active":false},"@me/gone#default":{"active":true}}}"#,
        )
        .unwrap();
        let active = profile
            .active_module_ids([&composition, &panel, &items])
            .unwrap();
        assert!(active.contains("@me/desk"));
        assert!(!active.contains("@me/panel"));
        assert!(!active.contains("@me/items"));
        assert!(!active.contains("@me/gone"));
    }

    #[test]
    fn profile_paths_reject_traversal() {
        let paths = ProfilePaths::from_root_graph(Path::new("/tmp/mesh/module.json")).unwrap();
        assert!(paths.profile_path("../outside").is_err());
    }

    #[test]
    fn profile_settings_are_sparse_namespaced_objects() {
        let profile = ShellProfile::from_json_str(
            r#"{
                "schemaVersion": 3,
                "settings": {
                    "shell": { "i18n": { "locale": "sk-SK" } },
                    "@me/panel#work": { "props": { "global": { "dense": true } } }
                }
            }"#,
        )
        .unwrap();
        assert_eq!(profile.settings["shell"]["i18n"]["locale"], "sk-SK");
        assert!(
            ShellProfile::from_json_str(
                r#"{"schemaVersion":3,"settings":{"shell":"not-an-object"}}"#
            )
            .is_err()
        );
    }

    #[test]
    fn schema_two_profiles_receive_a_focused_node_slots_migration_diagnostic() {
        let error = ShellProfile::from_json_str(r#"{"schemaVersion":2,"roots":{}}"#)
            .expect_err("schema 2 must not be accepted as a compatibility input")
            .to_string();
        assert!(error.contains("Schema 3 adds sparse nodeSlots"), "{error}");
        assert!(error.contains("\"schemaVersion\": 3"), "{error}");
    }

    #[test]
    fn node_slot_placements_reject_duplicate_ids_and_invalid_references() {
        let duplicate = ShellProfile::from_json_str(
            r#"{
                "schemaVersion": 3,
                "nodeSlots": {"@me/panel#top":{"start":{"nodes":[
                    {"id":"clock","use":"@me/clock:small"},
                    {"id":"clock","use":"@me/clock:large"}
                ]}}}
            }"#,
        )
        .expect_err("placement ids are slot-local stable identities")
        .to_string();
        assert!(duplicate.contains("duplicate placement id"), "{duplicate}");

        let invalid = ShellProfile::from_json_str(
            r#"{
                "schemaVersion": 3,
                "nodeSlots": {"@me/panel#top":{"start":{"nodes":[
                    {"id":"clock","use":"not-a-contribution"}
                ]}}}
            }"#,
        )
        .expect_err("placements must reference public contributions")
        .to_string();
        assert!(invalid.contains("module-id:contribution-id"), "{invalid}");
    }

    #[test]
    fn language_pack_chains_reject_duplicate_order_and_non_pack_resources() {
        let duplicate = ShellProfile::from_json_str(
            r#"{
                "schemaVersion": 3,
                "resources": { "languages": ["@me/cs", "@me/cs"] }
            }"#,
        )
        .expect_err("duplicate pack entries have ambiguous precedence")
        .to_string();
        assert!(duplicate.contains("resources.languages"), "{duplicate}");
        assert!(duplicate.contains("ambiguous"), "{duplicate}");

        let profile = ShellProfile::from_json_str(
            r#"{
                "schemaVersion": 3,
                "resources": { "languages": ["@me/not-a-pack"] }
            }"#,
        )
        .unwrap();
        let frontend = manifest(
            r#"{"name":"@me/not-a-pack","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui"}}"#,
        );
        let error = profile
            .active_module_ids([&frontend])
            .expect_err("resources.languages must name language-pack modules")
            .to_string();
        assert!(error.contains("requires a language-pack"), "{error}");
    }

    #[test]
    fn revision_checked_profile_save_rejects_a_stale_locale_candidate() {
        let root = std::env::temp_dir().join(format!(
            "mesh-profile-revision-{}-{}",
            std::process::id(),
            line!()
        ));
        let graph_path = root.join("module.json");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&graph_path, "{}").unwrap();
        let paths = ProfilePaths::from_root_graph(&graph_path).unwrap();

        let initial = ShellProfile::new();
        let committed = paths
            .save_if_revision("work", &initial, 0)
            .expect("initial profile revision commits");
        assert_eq!(committed.revision, 1);

        let stale = paths.load("work").unwrap();
        let mut current = stale.clone();
        current.settings.insert(
            "shell".into(),
            serde_json::json!({ "i18n": { "locale": "cs" } }),
        );
        let committed = paths
            .save_if_revision("work", &current, 1)
            .expect("current profile revision commits");
        assert_eq!(committed.revision, 2);

        let mut stale = stale;
        stale.settings.insert(
            "shell".into(),
            serde_json::json!({ "i18n": { "locale": "de" } }),
        );
        let error = paths
            .save_if_revision("work", &stale, 1)
            .expect_err("stale profile locale writes must not overwrite a newer choice");
        assert!(error.to_string().contains("profile revision conflict"));
        assert_eq!(paths.load("work").unwrap().revision, 2);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn revision_checked_profile_save_rejects_an_invalid_candidate() {
        let root = std::env::temp_dir().join(format!(
            "mesh-profile-invalid-{}-{}",
            std::process::id(),
            line!()
        ));
        let graph_path = root.join("module.json");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&graph_path, "{}").unwrap();
        let paths = ProfilePaths::from_root_graph(&graph_path).unwrap();
        paths.save_if_revision("work", &ShellProfile::new(), 0).unwrap();
        let before = std::fs::read(paths.profile_path("work").unwrap()).unwrap();

        let mut namespace = paths.load("work").unwrap();
        namespace
            .settings
            .insert("bogus".into(), serde_json::json!({ "x": 1 }));
        let mut schema = paths.load("work").unwrap();
        schema.schema_version = PROFILE_SCHEMA_VERSION + 1;
        for candidate in [namespace, schema] {
            paths
                .save_if_revision("work", &candidate, 1)
                .expect_err("an invalid candidate must not be persisted");
        }

        assert_eq!(std::fs::read(paths.profile_path("work").unwrap()).unwrap(), before);
        assert_eq!(paths.load("work").unwrap().revision, 1);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn concurrent_revision_checked_profile_writers_have_one_winner() {
        let root = std::env::temp_dir().join(format!(
            "mesh-profile-cas-{}-{}",
            std::process::id(),
            line!()
        ));
        fs::create_dir_all(&root).unwrap();
        let graph_path = root.join("module.json");
        fs::write(&graph_path, "{}").unwrap();
        let paths = ProfilePaths::from_root_graph(&graph_path).unwrap();
        paths
            .save_if_revision("work", &ShellProfile::new(), 0)
            .unwrap();

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let workers = ["cs", "de"].into_iter().map(|locale| {
            let paths = paths.clone();
            let barrier = barrier.clone();
            let mut candidate = paths.load("work").unwrap();
            candidate.settings.insert(
                "shell".into(),
                serde_json::json!({ "i18n": { "locale": locale } }),
            );
            std::thread::spawn(move || {
                barrier.wait();
                paths.save_if_revision("work", &candidate, 1)
            })
        });
        let workers = workers.collect::<Vec<_>>();
        let results = workers
            .into_iter()
            .map(|worker| worker.join().expect("profile CAS writer must not panic"))
            .collect::<Vec<_>>();
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|result| {
                    result
                        .as_ref()
                        .is_err_and(|error| error.to_string().contains("profile revision conflict"))
                })
                .count(),
            1
        );
        let committed = paths.load("work").unwrap();
        assert_eq!(committed.revision, 2);
        assert!(matches!(
            committed.settings["shell"]["i18n"]["locale"].as_str(),
            Some("cs" | "de")
        ));
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn profile_revision_cannot_wrap() {
        let root = std::env::temp_dir().join(format!(
            "mesh-profile-revision-exhausted-{}-{}",
            std::process::id(),
            line!()
        ));
        fs::create_dir_all(&root).unwrap();
        let graph_path = root.join("module.json");
        fs::write(&graph_path, "{}").unwrap();
        let paths = ProfilePaths::from_root_graph(&graph_path).unwrap();
        let profile =
            ShellProfile::from_json_str(&format!("{{\"revision\":{}}}", u64::MAX)).unwrap();
        paths.save("work", &profile).unwrap();
        let error = paths
            .save_if_revision("work", &profile, u64::MAX)
            .unwrap_err();
        assert!(matches!(
            error,
            ModuleManifestError::RevisionExhausted { .. }
        ));
        assert_eq!(paths.load("work").unwrap().revision, u64::MAX);
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn active_profile_compare_and_set_rejects_stale_pointer() {
        let root = std::env::temp_dir().join(format!(
            "mesh-profile-cas-{}-{}",
            std::process::id(),
            line!()
        ));
        fs::create_dir_all(&root).unwrap();
        let graph_path = root.join("module.json");
        fs::write(&graph_path, "{}").unwrap();
        let paths = ProfilePaths::from_root_graph(&graph_path).unwrap();
        paths
            .save_if_revision("old", &ShellProfile::new(), 0)
            .unwrap();
        paths
            .save_if_revision("new", &ShellProfile::new(), 0)
            .unwrap();
        assert!(paths.set_active_if_current(None, "old").unwrap());
        assert!(!paths.set_active_if_current(None, "new").unwrap());
        assert_eq!(paths.active_profile_id().unwrap().as_deref(), Some("old"));
        assert!(paths.set_active_if_current(Some("old"), "new").unwrap());
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn restore_active_reverts_to_a_previous_profile() {
        let root = std::env::temp_dir().join(format!(
            "mesh-profile-restore-{}-{}",
            std::process::id(),
            line!()
        ));
        let graph_path = root.join("module.json");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&graph_path, "{}").unwrap();
        let paths = ProfilePaths::from_root_graph(&graph_path).unwrap();

        paths
            .save_if_revision("old", &ShellProfile::new(), 0)
            .unwrap();
        paths
            .save_if_revision("new", &ShellProfile::new(), 0)
            .unwrap();
        paths.set_active("old").unwrap();
        assert_eq!(paths.active_profile_id().unwrap().as_deref(), Some("old"));

        paths.set_active("new").unwrap();
        assert_eq!(paths.active_profile_id().unwrap().as_deref(), Some("new"));

        paths.restore_active(Some("old")).unwrap();
        assert_eq!(paths.active_profile_id().unwrap().as_deref(), Some("old"));

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn restore_active_clears_the_pointer_when_there_was_no_prior_profile() {
        let root = std::env::temp_dir().join(format!(
            "mesh-profile-restore-none-{}-{}",
            std::process::id(),
            line!()
        ));
        let graph_path = root.join("module.json");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&graph_path, "{}").unwrap();
        let paths = ProfilePaths::from_root_graph(&graph_path).unwrap();

        // Restoring `None` before any pointer exists must not error.
        paths.restore_active(None).unwrap();
        assert_eq!(paths.active_profile_id().unwrap(), None);

        paths
            .save_if_revision("new", &ShellProfile::new(), 0)
            .unwrap();
        paths.set_active("new").unwrap();
        assert_eq!(paths.active_profile_id().unwrap().as_deref(), Some("new"));

        paths.restore_active(None).unwrap();
        assert_eq!(paths.active_profile_id().unwrap(), None);

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn module_reference_cleanup_covers_all_profile_owned_state() {
        let mut profile = ShellProfile::new();
        profile.from = Some(crate::package::CompositionRef {
            module: "@mesh/desktop".into(),
            version: None,
        });
        profile.roots.insert(
            "@mesh/panel#default".into(),
            ProfileRootInstance {
                module: "@mesh/panel".into(),
                ..Default::default()
            },
        );
        profile.background_services.insert("@mesh/audio".into());
        profile
            .providers
            .insert("mesh.audio".into(), "@mesh/audio".into());
        profile.resources.theme = Some("@mesh/theme".into());
        profile
            .resources
            .icons
            .get_or_insert_default()
            .push("@mesh/icons".into());

        assert!(profile.references_module("@mesh/audio"));
        profile.remove_module_references("@mesh/audio");
        assert!(!profile.references_module("@mesh/audio"));
        assert!(profile.references_module("@mesh/desktop"));
    }

    #[test]
    fn inherited_roots_can_be_deactivated_reset_and_removed() {
        let desk = ModuleManifest::from_json_str(
            r#"{"name":"@me/desk","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"composition",
                "compose":{"roots":{"@me/panel#top":{"module":"@me/panel"}}}}}"#,
        )
        .unwrap();
        let clock = ModuleManifest::from_json_str(
            r#"{"name":"@me/clock","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh"}}"#,
        )
        .unwrap();
        let mut profile = ShellProfile::from_json_str(
            r#"{"schemaVersion":3,"from":{"module":"@me/desk"}}"#,
        )
        .unwrap();
        let inherited = inherited_roots(&profile, [&desk, &clock]).unwrap();
        assert_eq!(inherited.keys().collect::<Vec<_>>(), ["@me/panel#top"]);

        profile.set_root_active("@me/panel#top", false, &inherited).unwrap();
        assert_eq!(profile.roots["@me/panel#top"].active, Some(false));
        let effective = crate::package::resolve_composition(&profile, [&desk, &clock])
            .unwrap()
            .to_profile();
        assert!(!effective.roots["@me/panel#top"].is_active());

        assert_eq!(
            profile.remove_root("@me/panel#top", &inherited),
            RootRemoval::ResetToInherited
        );
        assert!(profile.roots.is_empty());
        assert_eq!(
            profile.remove_root("@me/panel#top", &inherited),
            RootRemoval::DeactivatedInherited
        );
        assert_eq!(profile.roots["@me/panel#top"].active, Some(false));

        let added = profile.add_root(&clock).unwrap();
        assert_eq!(profile.remove_root(&added, &inherited), RootRemoval::Removed);
        assert_eq!(profile.remove_root(&added, &inherited), RootRemoval::Missing);
        assert!(profile.set_root_active("@me/none#x", true, &inherited).is_err());
        profile.validate().unwrap();
    }

    #[test]
    fn fork_mappings_and_removed_root_slots_count_as_module_references() {
        let mut profile = ShellProfile::new();
        profile
            .dependency_forks
            .insert("@mesh/clock".into(), "@me/clock".into());
        profile.roots.insert(
            "@mesh/panel#default".into(),
            ProfileRootInstance {
                module: "@mesh/panel".into(),
                ..Default::default()
            },
        );
        profile.node_slots.insert(
            "@mesh/panel#default".into(),
            BTreeMap::from([("bar".to_string(), Default::default())]),
        );

        assert!(profile.references_module("@mesh/clock"));
        assert!(profile.references_module("@me/clock"));
        let mut upstream_removed = profile.clone();
        upstream_removed.remove_module_references("@mesh/clock");
        assert!(upstream_removed.dependency_forks.is_empty());
        let mut fork_removed = profile.clone();
        fork_removed.remove_module_references("@me/clock");
        assert!(fork_removed.dependency_forks.is_empty());

        profile.remove_module_references("@mesh/panel");
        assert!(profile.roots.is_empty());
        assert!(profile.node_slots.is_empty());
        profile.validate().unwrap();
    }
}

#[cfg(test)]
mod provider_eligibility_tests {
    use super::*;
    #[test]
    fn activation_requires_the_offered_version_to_equal_the_declared_contract() {
        let frontend = ModuleManifest::from_json_str(r#"{"name":"@me/panel","version":"1","mesh":{"apiVersion":"0.1","kind":"ui","entry":"main.mesh","uses":{"interfaces":{"me.audio":"^1"}}}}"#).unwrap();
        let mut profile = ShellProfile::new();
        profile.add_root(&frontend).unwrap();
        for offer in [Some("1.1"), Some("1.0"), None] {
            let implementation = match offer {
                Some(version) => serde_json::json!({"interface":"me.audio","version":version}),
                None => serde_json::json!({"interface":"me.audio"}),
            };
            let backend = ModuleManifest::from_json_str(&serde_json::json!({"name":"@me/audio","version":"1","mesh":{"apiVersion":"0.1","kind":"backend","interfaces":[{"name":"me.audio","version":"1.0","contract":{}}],"implements":[implementation]}}).to_string()).unwrap();
            assert_eq!(
                profile.active_module_ids([&frontend, &backend]).is_ok(),
                offer != Some("1.1")
            );
        }
    }
}
