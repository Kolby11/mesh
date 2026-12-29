use super::super::distribution::{ReadOnlyInventory, ReadOnlySource};
use super::super::trust::TrustAssessment;
use super::super::{
    InterfaceRelationship, ModuleKind, ModuleManifest, ModuleManifestDiagnostic,
    ModuleManifestError, NodeSlotOverride, ResolutionOutcome, RootModuleGraphManifest,
    RuntimeHold, RuntimeIncompatibility, SlotOverride, TrustPolicy, TrustTier, apply_slot_override, parse_module_entrypoint,
};
use super::scan::{scan_mesh_files_recursive, scan_mesh_source, scan_mesh_sources};
use super::*;
use crate::manifest;
use mesh_core_service::{InterfaceContract, parse_interface_contract};
use mesh_core_theme::{ThemeCatalog, ThemeMetadata, ThemePackDescriptor};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

fn validate_declaration_namespace(
    module: &InstalledModuleNode,
    name: &str,
) -> Result<(), ModuleManifestError> {
    if name.starts_with("mesh.") {
        if module.trust != TrustTier::Core {
            return Err(ModuleManifestError::Validation(format!(
                "module {} cannot declare '{name}': mesh.* is reserved for distribution contracts with core provenance (found {:?})",
                module.id, module.trust
            )));
        }
        return Ok(());
    }
    let publisher = module
        .id
        .strip_prefix('@')
        .and_then(|id| id.split_once('/'))
        .map(|(scope, _)| scope)
        .unwrap_or(&module.id);
    if !name.starts_with(&format!("{publisher}.")) {
        return Err(ModuleManifestError::Validation(format!(
            "module {} cannot declare '{name}': declarations must use its publisher namespace '{publisher}.'",
            module.id
        )));
    }
    Ok(())
}

fn validate_unique_graph_identities(
    modules: &HashMap<String, InstalledModuleNode>,
) -> Result<(), ModuleManifestError> {
    let mut ordered_modules = modules
        .values()
        .filter(|module| module.enabled)
        .collect::<Vec<_>>();
    ordered_modules.sort_by(|left, right| left.id.cmp(&right.id));
    let mut interfaces = Vec::new();
    for module in &ordered_modules {
        for declaration in module
            .manifest
            .mesh
            .interface
            .iter()
            .chain(&module.manifest.mesh.interfaces)
        {
            let name = mesh_core_service::canonical_interface_name(&declaration.name);
            validate_declaration_namespace(module, &name)?;
            interfaces.push((name, module.id.clone()));
        }
        for name in module.manifest.mesh.extension_points.keys() {
            validate_declaration_namespace(module, name)?;
        }
    }
    interfaces.sort();
    for pair in interfaces.windows(2) {
        if pair[0].0 == pair[1].0 {
            return Err(ModuleManifestError::Validation(format!(
                "duplicate active interface declaration '{}' in modules {} and {}",
                pair[0].0, pair[0].1, pair[1].1
            )));
        }
    }

    let mut extension_points = modules
        .values()
        .filter(|module| module.enabled && module.kind == ModuleKind::Interface)
        .flat_map(|module| {
            module
                .manifest
                .mesh
                .extension_points
                .keys()
                .map(|name| (name.clone(), module.id.clone()))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    extension_points.sort();
    for pair in extension_points.windows(2) {
        if pair[0].0 == pair[1].0 {
            return Err(ModuleManifestError::Validation(format!(
                "duplicate active extension point declaration '{}' in modules {} and {}",
                pair[0].0, pair[0].1, pair[1].1
            )));
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct LoadedModuleManifest {
    pub manifest: Arc<ModuleManifest>,
    pub path: PathBuf,
    pub source: ModuleManifestSource,
    pub diagnostics: Vec<ModuleManifestDiagnostic>,
    /// Digest of the module's other files when the loader took it while
    /// checking the tree; graph construction computes a missing one.
    pub source_digest: Option<String>,
}

/// Select providers only after the graph has parsed interface contracts. A
/// provider is eligible for an interface when its offered version and the
/// interface contract version both satisfy the consumer's requested range.
/// Required consumers participate in one shared selection decision; optional
/// consumers receive a degradation diagnostic when the selected provider does
/// not match their range.
fn resolve_active_providers(
    requested: &HashMap<String, String>,
    providers: &HashMap<String, Vec<BackendProviderNode>>,
    disabled_provider_interfaces: &BTreeSet<String>,
    requirements: &HashMap<String, FrontendRequirementSet>,
    declarations: &HashMap<String, InterfaceDeclarationNode>,
    contracts: &HashMap<String, InterfaceContract>,
) -> (
    HashMap<String, String>,
    Vec<ModuleGraphDiagnostic>,
    BTreeSet<String>,
) {
    let mut interfaces = BTreeSet::new();
    interfaces.extend(providers.keys().cloned());
    interfaces.extend(declarations.keys().cloned());
    interfaces.extend(requirements.values().flat_map(|requirements| {
        requirements
            .backend
            .keys()
            .chain(requirements.optional_backend.keys())
            .cloned()
    }));
    interfaces.extend(requested.keys().cloned());

    let mut active = HashMap::new();
    let mut diagnostics = Vec::new();
    let mut blocked_frontends = BTreeSet::new();
    let no_providers = Vec::new();

    for interface in interfaces {
        // Core-provided interfaces are registered by the shell after graph
        // construction. Without a graph declaration or graph provider there is
        // no module-owned version to validate here, so leave that decision to
        // the core registry rather than disabling every shipped frontend.
        if !providers.contains_key(&interface) && !declarations.contains_key(&interface) {
            continue;
        }

        let required_consumers = requirements
            .values()
            .filter(|requirements| requirements.backend.contains_key(&interface))
            .collect::<Vec<_>>();
        let optional_consumers = requirements
            .values()
            .filter(|requirements| requirements.optional_backend.contains_key(&interface))
            .collect::<Vec<_>>();
        // Every runnable service has an explicit typed contract. A provider
        // of an interface with no valid contract is never a candidate.
        let contract = contracts.get(&interface);
        let interface_providers = providers.get(&interface).unwrap_or(&no_providers);
        if contract.is_none() {
            for provider in interface_providers {
                diagnostics.push(ModuleGraphDiagnostic {
                    module_id: provider.module_id.clone(),
                    contribution_id: Some(format!(
                        "{}:provider:{interface}",
                        provider.module_id
                    )),
                    status: "missing_interface_contract".into(),
                    message: format!(
                        "provider {} implements {interface}, which has no valid typed contract; declare one in mesh.interfaces or an interface module",
                        provider.module_id
                    ),
                });
            }
        }
        if let Some(contract) = contract {
            for provider in interface_providers {
                for feature in &provider.features {
                    if !contract.capabilities.features.contains_key(feature) {
                        diagnostics.push(ModuleGraphDiagnostic {
                            module_id: provider.module_id.clone(),
                            contribution_id: Some(format!(
                                "{}:provider:{interface}:feature:{feature}",
                                provider.module_id
                            )),
                            status: "unknown_provider_feature".into(),
                            message: format!(
                                "provider {} advertises feature '{feature}', which the {interface} contract does not declare; consumers never see it",
                                provider.module_id
                            ),
                        });
                    }
                }
            }
        }
        let provider_candidates = contract
            .map(|contract| {
                interface_providers
                    .iter()
                    .filter(|provider| {
                        provider_satisfies_requirement(provider, "*", contract)
                            && required_consumers.iter().all(|consumer| {
                                consumer.backend.get(&interface).is_some_and(|requirement| {
                                    provider_satisfies_requirement(provider, requirement, contract)
                                })
                            })
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let has_graph_provider = providers
            .get(&interface)
            .is_some_and(|list| !list.is_empty())
            || disabled_provider_interfaces.contains(&interface);

        let selected = if let Some(requested_module) = requested.get(&interface) {
            provider_candidates
                .iter()
                .copied()
                .find(|provider| provider.module_id == *requested_module)
        } else if provider_candidates.len() == 1 {
            provider_candidates.first().copied()
        } else {
            None
        };

        if let Some(provider) = selected {
            active.insert(interface.clone(), provider.module_id.clone());
        }

        for consumer in required_consumers {
            let Some(requirement) = consumer.backend.get(&interface) else {
                continue;
            };
            match (selected, contract) {
                (Some(provider), Some(contract))
                    if provider_satisfies_requirement(provider, requirement, contract) => {}
                _ => {
                    let status = if contract.is_none() {
                        "missing_interface_contract"
                    } else if provider_candidates.is_empty() {
                        "required_interface_version_mismatch"
                    } else {
                        "required_interface_unavailable"
                    };
                    diagnostics.push(ModuleGraphDiagnostic {
                        module_id: consumer.module_id.clone(),
                        contribution_id: Some(format!(
                            "{}:interface:{}",
                            consumer.module_id, interface
                        )),
                        status: status.into(),
                        message: format!(
                            "module {} requires {interface} {requirement}, but no selected provider satisfies the contract and provider versions",
                            consumer.module_id
                        ),
                    });
                    if has_graph_provider {
                        blocked_frontends.insert(consumer.module_id.clone());
                    }
                }
            }
        }

        for consumer in optional_consumers {
            let Some(requirement) = consumer.optional_backend.get(&interface) else {
                continue;
            };
            let (status, message) = match selected.zip(contract) {
                None => (
                    "optional_interface_unavailable",
                    format!(
                        "module {} optionally uses {interface} {requirement}, but no compatible provider is active",
                        consumer.module_id
                    ),
                ),
                Some((provider, contract))
                    if provider_satisfies_requirement(provider, requirement, contract) =>
                {
                    continue;
                }
                Some((provider, _)) => (
                    "optional_interface_version_mismatch",
                    format!(
                        "module {} optionally uses {interface} {requirement}, but provider {} is incompatible",
                        consumer.module_id, provider.module_id
                    ),
                ),
            };
            diagnostics.push(ModuleGraphDiagnostic {
                module_id: consumer.module_id.clone(),
                contribution_id: Some(format!(
                    "{}:optional-interface:{}",
                    consumer.module_id, interface
                )),
                status: status.into(),
                message,
            });
        }
    }

    (active, diagnostics, blocked_frontends)
}

fn provider_satisfies_requirement(
    provider: &BackendProviderNode,
    requirement: &str,
    contract: &InterfaceContract,
) -> bool {
    super::super::resolution::provider_eligible(
        provider.version.as_deref(),
        requirement,
        &contract.version.to_string(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleManifestSource {
    CanonicalModuleJson,
}

impl std::fmt::Display for ModuleManifestSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CanonicalModuleJson => write!(f, "module.json"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct InstalledModuleGraph {
    /// Stable identity of this normalized graph and its canonical module
    /// inputs. Runtime and authoring consumers use it to avoid mixing data
    /// from different graph generations.
    revision: u64,
    diagnostics: Arc<Vec<ModuleGraphDiagnostic>>,
    /// Modules on disk that need a newer runtime than this binary. Each also
    /// has a `module_runtime_*` entry in `diagnostics`.
    runtime_incompatibilities: Arc<Vec<RuntimeIncompatibility>>,
    inventory: Arc<InstalledInventory>,
    distributions: Arc<ReadOnlyInventory>,
}

#[derive(Debug)]
struct InstalledInventory {
    machine_host: Option<String>,
    capability_approvals: BTreeMap<String, Vec<String>>,
    dependency_forks: std::collections::BTreeMap<String, String>,
    modules: HashMap<String, InstalledModuleNode>,
    trust_policy: TrustPolicy,
    backend_providers: HashMap<String, Vec<BackendProviderNode>>,
    active_providers: HashMap<String, String>,
    frontend_requirements: HashMap<String, FrontendRequirementSet>,
    interface_declarations: HashMap<String, InterfaceDeclarationNode>,
    /// Typed contracts parsed once from the declarations' contract JSON.
    interface_contracts: HashMap<String, InterfaceContract>,
    interface_guidance: Vec<InterfaceGuidanceRecord>,
    health: Vec<ModuleGraphHealthRecord>,
    contributions: ModuleContributionIndex,
    theme_catalog: ThemeCatalog,
    resolution: ResolutionOutcome,
    /// Host↔contribution matching for every declared extension point, keyed by
    /// `(host module id, point contract name)`.
    extension_points: HashMap<(String, String), Vec<ResolvedExtensionPointContribution>>,
    /// Effective explicit placements for named customizable slots.
    node_slots:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, NodeSlotOverride>>,
    layout_entrypoint: Option<ResolvedLayoutEntrypoint>,
    icon_pack_chain: Vec<String>,
    font_pack_chain: Vec<String>,
    sound_pack_chain: Vec<String>,
    language_pack_chain: Vec<String>,
    /// The closed host catalog plus the service permissions valid interface
    /// contracts declare. Activation resolves grants against this.
    capability_catalog: mesh_core_capability::CapabilityCatalog,
}

/// The normalized, user-facing change set between two resolved graphs.
/// Package planning and dry-run output use this rather than comparing raw
/// manifests, so disabled modules and provider selections are included in the
/// same decision surface as module additions and removals.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleGraphDiff {
    pub added_modules: Vec<String>,
    pub removed_modules: Vec<String>,
    pub updated_modules: Vec<String>,
    pub enabled_modules: Vec<String>,
    pub disabled_modules: Vec<String>,
    pub provider_changes: Vec<ProviderChange>,
    pub profile_effects: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderChange {
    pub interface: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

impl ModuleGraphDiff {
    pub fn is_empty(&self) -> bool {
        self.added_modules.is_empty()
            && self.removed_modules.is_empty()
            && self.updated_modules.is_empty()
            && self.enabled_modules.is_empty()
            && self.disabled_modules.is_empty()
            && self.provider_changes.is_empty()
            && self.profile_effects.is_empty()
    }
}

/// What the active composition contributes to graph resolution beyond the
/// module set: how it arranges extension points, and which user overrides it no
/// longer has a home for.
#[derive(Debug, Clone, Default)]
pub struct CompositionContext {
    pub dependency_forks: std::collections::BTreeMap<String, String>,
    pub slots: std::collections::BTreeMap<String, SlotOverride>,
    pub node_slots:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, NodeSlotOverride>>,
    pub orphaned_overrides: Vec<String>,
    /// Ordered resource-pack module ids selected by the active profile. `None`
    /// means legacy/no-profile operation, where enabled packs are sorted by
    /// module id for deterministic behavior; `Some(empty)` intentionally
    /// selects no packs.
    pub icon_pack_chain: Option<Vec<String>>,
    pub font_pack_chain: Option<Vec<String>>,
    pub sound_pack_chain: Option<Vec<String>>,
    pub language_pack_chain: Option<Vec<String>>,
    /// The composition module the active profile instantiates. Its closure
    /// must contain a module able to switch profiles.
    pub composition_module: Option<String>,
}

/// The capability that lets a module switch the active profile.
const PROFILE_SWITCH_CAPABILITY: &str = "service.packages.control";

fn select_resource_chain(
    configured: Option<Vec<String>>,
    modules: &HashMap<String, InstalledModuleNode>,
    kind: ModuleKind,
    label: &str,
) -> Result<Vec<String>, ModuleManifestError> {
    let Some(configured) = configured else {
        let mut defaults = modules
            .values()
            .filter(|module| module.enabled && module.kind == kind)
            .map(|module| module.id.clone())
            .collect::<Vec<_>>();
        defaults.sort();
        return Ok(defaults);
    };

    let mut seen = BTreeSet::new();
    for module_id in &configured {
        if !seen.insert(module_id) {
            return Err(ModuleManifestError::Validation(format!(
                "{label} chain contains duplicate module '{module_id}', which would make precedence ambiguous"
            )));
        }
        let Some(module) = modules.get(module_id) else {
            return Err(ModuleManifestError::Validation(format!(
                "{label} chain references missing module {module_id}"
            )));
        };
        if module.kind != kind {
            return Err(ModuleManifestError::Validation(format!(
                "{label} chain entry {module_id} is {:?}, not a {label}",
                module.kind
            )));
        }
        if !module.enabled {
            return Err(ModuleManifestError::Validation(format!(
                "{label} chain entry {module_id} is not active"
            )));
        }
    }
    Ok(configured)
}

impl InstalledModuleGraph {
    /// Ownership outside the writable package tree. A module held out by
    /// the runtime gate still reserves its distribution ID.
    pub fn read_only_source(&self, id: &str) -> Option<&ReadOnlySource> {
        self.distributions.sources.get(id)
    }

    /// Bundle requirements resolved from the explicit distribution roots.
    pub fn read_only_bundles(&self) -> &BTreeMap<String, super::super::LockedBundle> {
        &self.distributions.bundles
    }

    fn read_only_bundle(&self, id: &str) -> Option<&super::super::LockedBundle> {
        let bundle = self.read_only_source(id)?.bundle.as_deref()?;
        self.read_only_bundles().get(bundle)
    }

    pub(super) fn with_distributions(mut self, inventory: ReadOnlyInventory) -> Self {
        if !inventory.sources.is_empty() {
            let mut hasher = Sha256::new();
            hasher.update(self.revision.to_be_bytes());
            hasher
                .update(serde_json::to_vec(&inventory).expect("distribution inventory serializes"));
            let digest = hasher.finalize();
            self.revision = u64::from_be_bytes(digest[..8].try_into().unwrap()).max(1);
            self.distributions = Arc::new(inventory);
        }
        self
    }

    /// Host selected by the machine, before any shell-specific fallback.
    pub fn machine_host(&self) -> Option<&str> {
        self.inventory.machine_host.as_deref()
    }

    /// Compose a draft or installed profile using this graph's host and inventory.
    pub fn resolve_composition(
        &self,
        profile: &super::super::ShellProfile,
    ) -> Result<super::super::EffectiveComposition, ModuleManifestError> {
        super::super::resolve_composition_with_host(
            profile,
            self.machine_host(),
            self.inventory.modules.values().map(|node| node.manifest.as_ref()),
        )
    }

    pub fn from_parts(
        root: RootModuleGraphManifest,
        modules: Vec<LoadedModuleManifest>,
    ) -> Result<Self, ModuleManifestError> {
        Self::from_parts_with_composition(root, modules, CompositionContext::default())
    }

    pub fn from_parts_with_composition(
        root: RootModuleGraphManifest,
        modules: Vec<LoadedModuleManifest>,
        composition: CompositionContext,
    ) -> Result<Self, ModuleManifestError> {
        Self::from_parts_with_trust(root, modules, composition, BTreeMap::new())
    }

    pub(in crate::package) fn from_parts_with_trust(
        root: RootModuleGraphManifest,
        modules: Vec<LoadedModuleManifest>,
        composition: CompositionContext,
        trust_by_module: BTreeMap<String, TrustTier>,
    ) -> Result<Self, ModuleManifestError> {
        let provenance_by_module = trust_by_module
            .into_iter()
            .map(|(module_id, trust)| (module_id, TrustAssessment::accepted(trust)))
            .collect();
        Self::from_parts_with_provenance(root, modules, composition, provenance_by_module, None)
    }

    pub(in crate::package) fn from_parts_with_provenance(
        mut root: RootModuleGraphManifest,
        modules: Vec<LoadedModuleManifest>,
        composition: CompositionContext,
        provenance_by_module: BTreeMap<String, TrustAssessment>,
        activation: Option<&super::super::profile::ProfileActivation>,
    ) -> Result<Self, ModuleManifestError> {
        root.validate()?;
        let trust_policy = root.trust_policy.clone();
        let mut loaded_by_id = HashMap::new();
        for loaded in modules {
            ModuleManifest::validate_loaded(&loaded.path, &loaded.manifest)?;
            if loaded_by_id
                .insert(loaded.manifest.name.clone(), loaded)
                .is_some()
            {
                return Err(ModuleManifestError::Validation(
                    "duplicate loaded module package".into(),
                ));
            }
        }

        if activation.is_none() && root.host.is_some() {
            // Legacy roots select from their enabled inventory directly. An
            // explicit root binding still wins over the machine defaults.
            let profile = super::super::ShellProfile {
                providers: root.providers.clone().into_iter().collect(),
                ..Default::default()
            };
            let resolved = super::super::resolve_composition_with_host(
                &profile,
                root.host.as_deref(),
                loaded_by_id.values().map(|loaded| loaded.manifest.as_ref()),
            )?;
            root.providers = resolved.spec.providers.into_iter().collect();
        }

        let mut graph_modules = HashMap::new();
        let mut contributions = ModuleContributionIndex::default();
        let mut manual_diagnostics: Vec<ModuleGraphDiagnostic> = Vec::new();
        let mut trust_ineligible = std::collections::BTreeMap::new();

        let mut source_digests = {
            use rayon::prelude::*;
            loaded_by_id
                .par_iter()
                .map(|(module_id, loaded)| {
                    let digest = loaded.source_digest.clone().or_else(|| {
                        let root = loaded.path.parent()?;
                        super::super::lock::module_source_digest(root).ok()
                    });
                    (module_id.clone(), digest)
                })
                .collect::<HashMap<_, _>>()
        };
        for (module_id, entry) in &root.modules {
            let loaded = loaded_by_id.get(module_id).ok_or_else(|| {
                ModuleManifestError::Validation(format!(
                    "root package references module {module_id} but no module package was loaded"
                ))
            })?;
            if loaded.manifest.mesh.kind != entry.kind {
                return Err(ModuleManifestError::Validation(format!(
                    "module {module_id} kind mismatch: root has {:?}, package has {:?}",
                    entry.kind, loaded.manifest.mesh.kind
                )));
            }

            let assessment = provenance_by_module
                .get(module_id)
                .cloned()
                .unwrap_or_else(|| {
                    TrustAssessment::accepted(TrustTier::for_unlocked_module(module_id))
                });
            let trust_allowed = assessment.signature_valid && trust_policy.allows(assessment.tier);
            if !assessment.signature_valid {
                trust_ineligible.insert(
                    module_id.clone(),
                    format!("module {module_id} has an invalid provenance signature"),
                );
            } else if !trust_allowed {
                trust_ineligible.insert(
                    module_id.clone(),
                    format!(
                        "module {module_id} has {:?} provenance, below the {:?} trust minimum",
                        assessment.tier, trust_policy.minimum
                    ),
                );
            }
            if entry.enabled && !assessment.signature_valid {
                manual_diagnostics.push(ModuleGraphDiagnostic {
                    module_id: module_id.clone(),
                    contribution_id: Some(format!("{module_id}:signature")),
                    status: "signature_invalid".into(),
                    message: format!(
                        "module {module_id} provenance signature is invalid: {}",
                        assessment.error.as_deref().unwrap_or("verification failed")
                    ),
                });
            } else if entry.enabled && !trust_allowed {
                manual_diagnostics.push(ModuleGraphDiagnostic {
                    module_id: module_id.clone(),
                    contribution_id: Some(format!("{module_id}:trust")),
                    status: "trust_policy_blocked".into(),
                    message: format!(
                        "module {module_id} has {:?} provenance, below the configured {:?} trust minimum",
                        assessment.tier,
                        trust_policy.minimum
                    ),
                });
            }

            let node = InstalledModuleNode {
                id: module_id.clone(),
                kind: entry.kind,
                path: if root
                    .read_only_roots
                    .iter()
                    .any(|dir| loaded.path.starts_with(dir))
                {
                    loaded
                        .path
                        .parent()
                        .unwrap_or(&loaded.path)
                        .to_string_lossy()
                        .into_owned()
                } else {
                    entry.path.clone()
                },
                enabled: entry.enabled && trust_allowed,
                trust_allowed,
                trust: assessment.tier,
                manifest_path: loaded.path.clone(),
                manifest_source: loaded.source,
                manifest: Arc::clone(&loaded.manifest),
                source_digest: source_digests.remove(module_id).flatten(),
            };

            graph_modules.insert(module_id.clone(), node);
        }

        // Resolve module edges before indexing any contributions. A required
        // dependency failure disables only the affected module closure; an
        // optional edge is retained as a degraded record and never blocks its
        // requester. A mountable root whose required interface has no
        // compatible provider becomes ineligible and the closure is resolved
        // again, so modules requiring it are blocked as well. Every repeated
        // pass blocks at least one more module, so the loop terminates.
        let enabled_ids = graph_modules
            .values()
            .filter(|module| module.enabled)
            .map(|module| module.id.clone())
            .collect::<Vec<_>>();
        let mut interface_blocked = BTreeSet::<String>::new();
        let mut interface_block_reasons = Vec::new();
        let (
            resolution,
            active_module_ids,
            frontend_requirements,
            interface_declarations,
            backend_providers,
            interface_contracts,
            capability_catalog,
            active_providers,
            pass_diagnostics,
        ) = loop {
            let mut manual_diagnostics = Vec::new();
            let mut backend_providers: HashMap<String, Vec<BackendProviderNode>> = HashMap::new();
            let mut frontend_requirements = HashMap::new();
            let mut interface_declarations = HashMap::new();
            let mut ineligible = trust_ineligible.clone();
            for module_id in &interface_blocked {
                ineligible.insert(
                    module_id.clone(),
                    "a required interface has no compatible provider".to_string(),
                );
            }
            let resolution = super::super::resolution::resolve_closure_with_ineligible(
                enabled_ids.iter().map(String::as_str),
                graph_modules.values().map(|module| &*module.manifest),
                &composition.dependency_forks,
                &ineligible,
            );
            let mut active_module_ids = resolution.active_modules(enabled_ids.iter());
            if let Some(plan) = activation
                && !ineligible.is_empty()
            {
                plan.retain_reachable(&mut active_module_ids);
            }
            let is_active = |module_id: &str| active_module_ids.contains(module_id);
            for (module_id, reasons) in &resolution.blocked {
                if interface_blocked.contains(module_id) {
                    continue;
                }
                manual_diagnostics.push(ModuleGraphDiagnostic {
                    module_id: module_id.clone(),
                    contribution_id: Some(format!("{module_id}:dependencies")),
                    status: "module_dependency_blocked".into(),
                    message: format!(
                        "module {module_id} is not activated because {}",
                        reasons.iter().cloned().collect::<Vec<_>>().join("; ")
                    ),
                });
            }
            for conflict in &resolution.conflicts {
                manual_diagnostics.push(ModuleGraphDiagnostic {
                    module_id: conflict.module_id.clone(),
                    contribution_id: Some(format!("{}:version", conflict.module_id)),
                    status: "module_version_conflict".into(),
                    message: conflict.message(),
                });
            }
            for (dependency_id, requirers) in &resolution.missing {
                for requester in requirers {
                    manual_diagnostics.push(ModuleGraphDiagnostic {
                    module_id: requester.clone(),
                    contribution_id: Some(format!("{requester}:dependency:{dependency_id}")),
                    status: "missing_required_module_dependency".into(),
                    message: format!(
                        "module {requester} requires module {dependency_id}, but it is not installed"
                    ),
                });
                }
            }
            for optional in &resolution.optional {
                manual_diagnostics.push(ModuleGraphDiagnostic {
                    module_id: optional.module_id.clone(),
                    contribution_id: Some(format!(
                        "{}:dependency:{}",
                        optional.module_id, optional.dependency_id
                    )),
                    status: optional.status.clone(),
                    message: format!("{} (requested {})", optional.message, optional.requirement),
                });
            }
            for node in graph_modules.values().filter(|node| is_active(&node.id)) {
                for (dependency_id, spec) in &node.manifest.mesh.dependencies.modules {
                    if !spec.is_optional() {
                        continue;
                    }
                    let resolved = composition
                        .dependency_forks
                        .get(dependency_id)
                        .unwrap_or(dependency_id);
                    if graph_modules.contains_key(resolved) && !is_active(resolved) {
                        manual_diagnostics.push(ModuleGraphDiagnostic {
                        module_id: node.id.clone(),
                        contribution_id: Some(format!(
                            "{}:dependency:{}",
                            node.id, dependency_id
                        )),
                        status: "optional_module_dependency_disabled".into(),
                        message: format!(
                            "optional module {dependency_id} is installed but disabled; module {} continues without it",
                            node.id
                        ),
                    });
                    }
                }
            }

            for node in graph_modules.values() {
                if !is_active(&node.id) {
                    continue;
                }
                if node.kind.is_mountable_root() {
                    frontend_requirements.insert(
                        node.id.clone(),
                        FrontendRequirementSet::from_manifest(&node.id, &node.manifest),
                    );
                }
                if node.kind == ModuleKind::Interface
                    && let Some(interface) = &node.manifest.mesh.interface
                {
                    let name = mesh_core_service::canonical_interface_name(&interface.name);
                    let declaration = InterfaceDeclarationNode {
                        source: ContributionSource::new(node, &name),
                        module_id: node.id.clone(),
                        name: name.clone(),
                        version: interface.version.clone(),
                        contract: interface.contract.clone(),
                        domain: interface.domain.clone(),
                        extends: interface
                            .extends
                            .as_deref()
                            .map(mesh_core_service::canonical_interface_name),
                        relationship: interface.effective_relationship(),
                        reason: interface.reason.clone(),
                    };
                    interface_declarations.insert(name, declaration);
                }
                if node.kind == ModuleKind::Backend {
                    for provided in node.manifest.mesh.implementations() {
                        let interface =
                            mesh_core_service::canonical_interface_name(&provided.interface);
                        let provider = BackendProviderNode {
                            source: ContributionSource::new(
                                node,
                                provided.provider.as_deref().unwrap_or(&interface),
                            ),
                            module_id: node.id.clone(),
                            interface: interface.clone(),
                            version: provided.version.clone(),
                            base_module: provided.base_module.clone(),
                            provider: provided.provider.clone(),
                            label: provided.label.clone(),
                            priority: provided.priority,
                            features: provided.features.clone(),
                            demand: provided.demand,
                            required_capabilities: node.manifest.mesh.capabilities.required.clone(),
                            optional_capabilities: node.manifest.mesh.capabilities.optional.clone(),
                        };
                        backend_providers
                            .entry(interface)
                            .or_default()
                            .push(provider);
                    }
                }
            }

            for providers in backend_providers.values_mut() {
                providers.sort_by(|a, b| {
                    b.priority
                        .cmp(&a.priority)
                        .then_with(|| a.module_id.cmp(&b.module_id))
                });
            }

            for node in graph_modules.values().filter(|node| is_active(&node.id)) {
                for interface in &node.manifest.mesh.interfaces {
                    let name = mesh_core_service::canonical_interface_name(&interface.name);
                    interface_declarations.insert(
                        name.clone(),
                        InterfaceDeclarationNode {
                            source: ContributionSource::new(node, &name),
                            module_id: node.id.clone(),
                            name,
                            version: interface.version.clone(),
                            contract: interface.contract.clone(),
                            domain: interface.domain.clone(),
                            extends: interface
                                .extends
                                .as_deref()
                                .map(mesh_core_service::canonical_interface_name),
                            relationship: interface.effective_relationship(),
                            reason: interface.reason.clone(),
                        },
                    );
                }
            }

            for (interface, module_id) in &root.providers {
                let Some(node) = graph_modules.get(module_id) else {
                    return Err(ModuleManifestError::Validation(format!(
                        "active provider {module_id} for {interface} is not installed"
                    )));
                };
                if !is_active(module_id) {
                    manual_diagnostics.push(ModuleGraphDiagnostic {
                    module_id: module_id.clone(),
                    contribution_id: Some(format!("{module_id}:provider:{interface}")),
                    status: "active_provider_disabled".into(),
                    message: format!(
                        "active provider {module_id} for {interface} is disabled and cannot be activated"
                    ),
                });
                    continue;
                }
                if node.kind != ModuleKind::Backend {
                    return Err(ModuleManifestError::Validation(format!(
                        "active provider {module_id} for {interface} is not a backend module"
                    )));
                }
                let provides_interface = backend_providers
                    .get(interface)
                    .map(|providers| {
                        providers
                            .iter()
                            .any(|provider| provider.module_id == *module_id)
                    })
                    .unwrap_or(false);
                if !provides_interface {
                    return Err(ModuleManifestError::Validation(format!(
                        "active provider {module_id} does not provide {interface}"
                    )));
                }
            }

            // Parse every declared contract once. Invalid contracts become
            // diagnostics and the interface simply has no typed contract.
            let mut interface_contracts: HashMap<String, InterfaceContract> = HashMap::new();
            for declaration in interface_declarations.values() {
                let Some(value) = &declaration.contract else {
                    continue;
                };
                let version = declaration.version.as_deref().unwrap_or("1.0");
                match parse_interface_contract(&declaration.name, version, value) {
                    Ok(contract) => {
                        interface_contracts.insert(contract.interface.clone(), contract);
                    }
                    Err(err) => manual_diagnostics.push(ModuleGraphDiagnostic {
                        module_id: declaration.module_id.clone(),
                        contribution_id: Some(format!(
                            "{}:interface:{}",
                            declaration.module_id, declaration.name
                        )),
                        status: "invalid_interface_contract".into(),
                        message: format!(
                            "interface {} declares an invalid contract: {err}",
                            declaration.name
                        ),
                    }),
                }
            }

            // Interface-declared service permissions. Interfaces are visited in
            // name order so ownership conflicts resolve the same way every build.
            let mut permission_declarations = interface_contracts
                .values()
                .flat_map(|contract| {
                    contract
                        .capabilities
                        .permissions
                        .iter()
                        .map(|(permission, level)| {
                            mesh_core_capability::ServicePermissionDeclaration {
                                interface: contract.interface.clone(),
                                permission: permission.clone(),
                                level: level.clone(),
                            }
                        })
                })
                .collect::<Vec<_>>();
            permission_declarations.sort_by(|left, right| {
                (&left.interface, &left.permission).cmp(&(&right.interface, &right.permission))
            });
            let (capability_catalog, permission_errors) =
                mesh_core_capability::CapabilityCatalog::builtin()
                    .with_service_permissions(permission_declarations);
            for error in permission_errors {
                let module_id = interface_declarations
                    .get(&error.interface)
                    .map(|declaration| declaration.module_id.clone())
                    .unwrap_or_default();
                manual_diagnostics.push(ModuleGraphDiagnostic {
                    contribution_id: Some(format!("{module_id}:permission:{}", error.permission)),
                    module_id,
                    status: "invalid_service_permission".into(),
                    message: error.to_string(),
                });
            }

            let disabled_provider_interfaces = graph_modules
                .values()
                .filter(|node| !is_active(&node.id) && node.kind == ModuleKind::Backend)
                .flat_map(|node| {
                    node.manifest.mesh.implementations().map(|implementation| {
                        mesh_core_service::canonical_interface_name(&implementation.interface)
                    })
                })
                .collect::<BTreeSet<_>>();
            let requested_providers = root
                .providers
                .iter()
                .map(|(interface, module_id)| {
                    (
                        mesh_core_service::canonical_interface_name(interface),
                        module_id.clone(),
                    )
                })
                .collect::<HashMap<_, _>>();
            let (active_providers, compatibility_diagnostics, blocked_frontends) =
                resolve_active_providers(
                    &requested_providers,
                    &backend_providers,
                    &disabled_provider_interfaces,
                    &frontend_requirements,
                    &interface_declarations,
                    &interface_contracts,
                );
            if blocked_frontends.is_empty() {
                manual_diagnostics.extend(compatibility_diagnostics);
                break (
                    resolution,
                    active_module_ids,
                    frontend_requirements,
                    interface_declarations,
                    backend_providers,
                    interface_contracts,
                    capability_catalog,
                    active_providers,
                    manual_diagnostics,
                );
            }
            interface_block_reasons.extend(
                compatibility_diagnostics
                    .into_iter()
                    .filter(|diagnostic| blocked_frontends.contains(&diagnostic.module_id)),
            );
            interface_blocked.extend(blocked_frontends);
        };
        for node in graph_modules.values_mut() {
            node.enabled = active_module_ids.contains(&node.id);
        }
        validate_unique_graph_identities(&graph_modules)?;
        manual_diagnostics.extend(pass_diagnostics);
        manual_diagnostics.extend(interface_block_reasons);
        for module_id in &interface_blocked {
            manual_diagnostics.push(ModuleGraphDiagnostic {
                module_id: module_id.clone(),
                contribution_id: Some(format!("{module_id}:interfaces")),
                status: "interface_dependency_blocked".into(),
                message: format!(
                    "module {module_id} is not activated because a required interface has no compatible provider"
                ),
            });
        }

        // Contributions are indexed only after module and interface/provider
        // compatibility has made its activation decisions.
        let mut derived_props_schemas = {
            use rayon::prelude::*;
            graph_modules
                .par_iter()
                .filter(|(_, node)| node.enabled)
                .map(|(module_id, node)| {
                    (
                        module_id.clone(),
                        super::contributions::derived_props_schema(node),
                    )
                })
                .collect::<HashMap<_, _>>()
        };
        for node in graph_modules.values() {
            if node.enabled {
                let schema = derived_props_schemas.remove(&node.id).flatten();
                contributions.index_module(node, schema)?;
            }
        }

        let icon_pack_chain = select_resource_chain(
            composition.icon_pack_chain,
            &graph_modules,
            ModuleKind::IconPack,
            "icon-pack",
        )?;
        let font_pack_chain = select_resource_chain(
            composition.font_pack_chain,
            &graph_modules,
            ModuleKind::FontPack,
            "font-pack",
        )?;
        let sound_pack_chain = select_resource_chain(
            composition.sound_pack_chain,
            &graph_modules,
            ModuleKind::SoundPack,
            "sound-pack",
        )?;
        let language_pack_chain = select_resource_chain(
            composition.language_pack_chain,
            &graph_modules,
            ModuleKind::LanguagePack,
            "language-pack",
        )?;

        for contribution in &contributions.i18n {
            if contribution.target_module_id == contribution.module_id {
                continue;
            }
            if !graph_modules
                .get(&contribution.target_module_id)
                .is_some_and(|module| module.enabled)
            {
                manual_diagnostics.push(ModuleGraphDiagnostic {
                    module_id: contribution.module_id.clone(),
                    contribution_id: Some(contribution.source.scoped_id.clone()),
                    status: "i18n_target_unavailable".into(),
                    message: format!(
                        "language-pack catalog {} targets {}, but that module is not active",
                        contribution.source.scoped_id, contribution.target_module_id
                    ),
                });
            }
        }

        let theme_descriptors = contributions
            .themes
            .iter()
            .map(|theme| {
                let module_root = theme.source.manifest_path.parent().ok_or_else(|| {
                    ModuleManifestError::Validation(format!(
                        "theme {} has no owning module root",
                        theme.source.scoped_id
                    ))
                })?;
                ThemePackDescriptor::new(
                    theme.source.scoped_id.clone(),
                    theme.module_id.clone(),
                    theme.id.clone(),
                    theme.label_text().map(str::to_owned),
                    module_root.to_path_buf(),
                    theme.modes.clone(),
                    theme.default_mode.clone(),
                )
                .and_then(|descriptor| {
                    descriptor.with_mode_metadata(theme.mode_metadata.iter().map(
                        |(mode, metadata): (&String, &super::super::ThemeModeMetadata)| {
                            (
                                mode.clone(),
                                ThemeMetadata::new(
                                    mode.clone(),
                                    metadata.color_scheme.clone(),
                                    metadata.contrast.clone(),
                                ),
                            )
                        },
                    ))
                })
                .and_then(|descriptor| descriptor.with_recommendations(theme.recommends.clone()))
                .and_then(|descriptor| descriptor.with_extends(theme.extends.clone()))
                .map(|descriptor| descriptor.with_context(theme.context.as_ref()))
                .map_err(ModuleManifestError::Validation)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let theme_catalog = ThemeCatalog::from_descriptors(theme_descriptors)
            .map_err(ModuleManifestError::Validation)?;
        manual_diagnostics.extend(theme_extends_diagnostics(&theme_catalog, &graph_modules));

        let layout_entrypoint = match root.layout {
            Some(layout) => {
                let (module_id, entrypoint_id) = parse_module_entrypoint(&layout.entrypoint)
                    .ok_or_else(|| {
                        ModuleManifestError::Validation(format!(
                            "invalid layout entrypoint {}",
                            layout.entrypoint
                        ))
                    })?;
                let node = graph_modules.get(module_id).ok_or_else(|| {
                    ModuleManifestError::Validation(format!(
                        "layout entrypoint module {module_id} is not installed"
                    ))
                })?;
                if !node.manifest.mesh.has_default_placement() {
                    return Err(ModuleManifestError::Validation(format!(
                        "layout entrypoint module {module_id} must be a ui module with mesh.surface placement"
                    )));
                }
                if !node.enabled {
                    manual_diagnostics.push(ModuleGraphDiagnostic {
                        module_id: module_id.into(),
                        contribution_id: Some(layout.entrypoint.clone()),
                        status: "layout_entrypoint_blocked".into(),
                        message: format!(
                            "layout entrypoint {} is unavailable because its module was not activated",
                            layout.entrypoint
                        ),
                    });
                    None
                } else {
                    let contribution = contributions
                        .layout
                        .iter()
                        .find(|item| item.module_id == module_id && item.id == entrypoint_id)
                        .ok_or_else(|| {
                            ModuleManifestError::Validation(format!(
                                "layout contribution {} not found",
                                layout.entrypoint
                            ))
                        })?;
                    Some(ResolvedLayoutEntrypoint {
                        module_id: module_id.into(),
                        entrypoint_id: entrypoint_id.into(),
                        path: contribution.path.clone(),
                    })
                }
            }
            None => None,
        };

        let (mut extension_points, extension_point_diagnostics) =
            resolve_extension_points(&contributions);
        manual_diagnostics.extend(extension_point_diagnostics);

        // The composition has the last word on the UI its members contribute:
        // it may replace a page, hide one, or fix the order without editing any
        // member module.
        //
        // A replacement takes over the replaced entry's position with the
        // target module's own contribution at that point — its id, entry and
        // validated props — and any separate entry of that same contribution
        // is folded into it. A target with no contribution there is reported
        // and the position is dropped.
        let own_contributions = extension_points
            .iter()
            .flat_map(|((_, point), entries)| {
                entries.iter().map(move |entry| {
                    (
                        (point.clone(), entry.source_module_id.clone()),
                        entry.clone(),
                    )
                })
            })
            .fold(HashMap::new(), |mut own, (key, entry)| {
                own.entry(key).or_insert(entry);
                own
            });
        for ((host_module_id, point), entries) in extension_points.iter_mut() {
            let Some(over) = composition.slots.get(point.as_str()) else {
                continue;
            };
            let replaced_from = std::cell::RefCell::new(Vec::new());
            apply_slot_override(
                entries,
                over,
                |entry| entry.source_module_id.clone(),
                |entry, module_id| {
                    match own_contributions.get(&(point.clone(), module_id.clone())) {
                        Some(target) => {
                            entry.contribution_id = target.contribution_id.clone();
                            entry.entry = target.entry.clone();
                            entry.props = target.props.clone();
                        }
                        None => {
                            replaced_from
                                .borrow_mut()
                                .push((entry.source_module_id.clone(), module_id.clone()));
                            entry.contribution_id.clear();
                        }
                    }
                    entry.source_module_id = module_id;
                },
            );
            for (source, target) in replaced_from.into_inner() {
                manual_diagnostics.push(ModuleGraphDiagnostic {
                    module_id: host_module_id.clone(),
                    contribution_id: Some(format!("{host_module_id}:hosts:{point}")),
                    status: "slot_replacement_missing".into(),
                    message: format!(
                        "the composition replaces {source} with {target} at {point}, but {target} contributes nothing there"
                    ),
                });
            }
            let mut seen = std::collections::HashSet::new();
            entries.retain(|entry| {
                !entry.contribution_id.is_empty()
                    && seen.insert((
                        entry.source_module_id.clone(),
                        entry.contribution_id.clone(),
                    ))
            });
        }
        manual_diagnostics.extend(enforce_single_contributions(
            &contributions,
            &mut extension_points,
        ));
        // A user override with no matching root is retained, never dropped: an
        // upstream rename must not silently discard the user's work.
        for instance_id in &composition.orphaned_overrides {
            manual_diagnostics.push(ModuleGraphDiagnostic {
                module_id: instance_id
                    .split('#')
                    .next()
                    .unwrap_or(instance_id)
                    .to_string(),
                contribution_id: Some(instance_id.clone()),
                status: "orphaned_profile_override".into(),
                message: format!(
                    "profile override for {instance_id} has no matching root in the active composition; it is retained. Clear it with `mesh profile prune`"
                ),
            });
        }

        if let Some(composition_module) = &composition.composition_module
            && !graph_modules.values().any(|node| {
                node.enabled
                    && node
                        .manifest
                        .mesh
                        .capabilities
                        .required
                        .iter()
                        .chain(&node.manifest.mesh.capabilities.optional)
                        .any(|capability| capability == PROFILE_SWITCH_CAPABILITY)
            })
        {
            manual_diagnostics.push(ModuleGraphDiagnostic {
                module_id: composition_module.clone(),
                contribution_id: Some(format!("{composition_module}:profile-switcher")),
                status: "composition_without_profile_switcher".into(),
                message: format!(
                    "composition {composition_module} activates no module holding {PROFILE_SWITCH_CAPABILITY}, so it offers no profile switcher; only the shell keybind can leave it"
                ),
            });
        }

        let interface_guidance = build_interface_guidance(&interface_declarations);
        let diagnostics = build_graph_diagnostics(
            &graph_modules,
            &frontend_requirements,
            &backend_providers,
            &contributions,
            &interface_contracts,
            manual_diagnostics,
        );
        let mut diagnostics = diagnostics;
        if authoring_diagnostics_enabled() {
            diagnostics.extend(build_authoring_diagnostics(
                &graph_modules,
                &composition.dependency_forks,
            ));
            sort_diagnostics(&mut diagnostics);
        }
        let health = build_graph_health(
            &backend_providers,
            &active_providers,
            &frontend_requirements,
            &diagnostics,
        );
        let revision = graph_revision(
            &graph_modules,
            &diagnostics,
            &composition.dependency_forks,
            &root.capability_approvals,
        );

        Ok(Self {
            revision,
            diagnostics: Arc::new(diagnostics),
            runtime_incompatibilities: Arc::default(),
            distributions: Arc::default(),
            inventory: Arc::new(InstalledInventory {
                machine_host: root.host,
                capability_approvals: root.capability_approvals,
                dependency_forks: composition.dependency_forks,
                modules: graph_modules,
                trust_policy,
                backend_providers,
                active_providers,
                frontend_requirements,
                interface_declarations,
                interface_contracts,
                interface_guidance,
                health,
                contributions,
                theme_catalog,
                resolution,
                extension_points,
                node_slots: composition.node_slots,
                layout_entrypoint,
                icon_pack_chain,
                font_pack_chain,
                sound_pack_chain,
                language_pack_chain,
                capability_catalog,
            }),
        })
    }

    /// Public style parts declared by native elements in a module's components.
    pub fn style_parts(&self, module_id: &str) -> BTreeSet<String> {
        let Some(module) = self.inventory.modules.get(module_id) else {
            return BTreeSet::new();
        };
        let Some(dir) = module.manifest_path.parent() else {
            return BTreeSet::new();
        };
        scan_mesh_files_recursive(dir)
            .into_iter()
            .filter_map(|(_, source)| mesh_core_component::parse_component_shared(&source).ok())
            .flat_map(|component| mesh_core_component::style_parts(&component))
            .collect()
    }

    /// Warn about stale public targets without discarding user customization.
    pub fn user_stylesheet_diagnostics(&self, source: &str) -> Vec<String> {
        let rules = match mesh_core_theme::parts::parse_user_stylesheet(source) {
            Ok(rules) => rules,
            Err(error) => return vec![error],
        };
        let mut catalogs = BTreeMap::new();
        let mut diagnostics = BTreeSet::new();
        for rule in rules {
            if !self.inventory.modules.contains_key(&rule.module) {
                diagnostics.insert(format!(
                    "style target {}::part({}) has no installed module; rule retained",
                    rule.module, rule.part
                ));
                continue;
            }
            let parts = catalogs
                .entry(rule.module.clone())
                .or_insert_with(|| self.style_parts(&rule.module));
            if !parts.contains(&rule.part) {
                diagnostics.insert(format!(
                    "{} no longer exposes style part '{}'; update the user stylesheet",
                    rule.module, rule.part
                ));
            }
        }
        diagnostics.into_iter().collect()
    }

    pub fn module(&self, id: &str) -> Option<&InstalledModuleNode> {
        self.inventory.modules.get(id)
    }

    /// Enabled modules whose declared theme tokens `module_id` reads as shared
    /// families: the `mesh.uses.modules` entries that declare `mesh.theme.tokens`.
    pub fn theme_token_families(&self, module_id: &str) -> Vec<String> {
        self.inventory
            .modules
            .get(module_id)
            .map(|module| {
                super::token_diagnostics::token_families(
                    &self.inventory.modules,
                    module,
                    &self.inventory.dependency_forks,
                )
            })
            .unwrap_or_default()
    }

    /// Dotted names `module_id` may read beyond the semantic contract: its
    /// own declared tokens and those of its token families.
    pub fn visible_theme_tokens(&self, module_id: &str) -> Vec<String> {
        self.inventory
            .modules
            .get(module_id)
            .map(|module| {
                super::token_diagnostics::visible_module_tokens(
                    &self.inventory.modules,
                    module,
                    &self.inventory.dependency_forks,
                )
                .into_iter()
                .collect()
            })
            .unwrap_or_default()
    }

    /// How completely the catalogued theme `theme_id` tunes the enabled
    /// modules' styling hooks, or `None` when the catalog has no such theme.
    pub fn theme_coverage(&self, theme_id: &str) -> Option<super::ThemeCoverage> {
        self.theme_coverages(&[theme_id]).remove(theme_id)
    }

    /// [`theme_coverage`](Self::theme_coverage) of each of `theme_ids` the
    /// catalog has. Each parses its stylesheets, so they run side by side.
    pub fn theme_coverages(&self, theme_ids: &[&str]) -> HashMap<String, super::ThemeCoverage> {
        use rayon::prelude::*;
        let catalog = &self.inventory.theme_catalog;
        let hooks = super::token_diagnostics::StylingHooks::of(&self.inventory.modules);
        theme_ids
            .par_iter()
            .filter_map(|theme_id| {
                let descriptor = catalog.get(theme_id)?;
                let coverage = super::token_diagnostics::theme_coverage(
                    &self.inventory.modules,
                    &hooks,
                    descriptor,
                    &catalog.lineage(&descriptor.id),
                );
                Some(((*theme_id).to_string(), coverage))
            })
            .collect()
    }

    /// Stable content identity for this normalized graph snapshot.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Digest of the graph and of every module's files. [`Self::revision`]
    /// leaves the files out, so an edited script changes only this one.
    pub fn content_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.revision.hash(&mut hasher);
        for module in self.modules() {
            module.id.hash(&mut hasher);
            module.source_digest.hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Resolve an authored dependency ID within this graph generation.
    pub fn resolve_dependency<'a>(&'a self, id: &'a str) -> &'a str {
        self.inventory
            .dependency_forks
            .get(id)
            .map(String::as_str)
            .unwrap_or(id)
    }

    pub fn dependency_forks(&self) -> &std::collections::BTreeMap<String, String> {
        &self.inventory.dependency_forks
    }

    /// Record modules that discovery or manifest loading had to leave out.
    /// They are part of the graph's identity, so a module that disappears
    /// because it became unreadable changes the revision visibly instead of
    /// looking like a deliberate removal.
    pub(crate) fn with_isolated_modules(mut self, isolated: Vec<ModuleGraphDiagnostic>) -> Self {
        if isolated.is_empty() {
            return self;
        }
        Arc::make_mut(&mut self.diagnostics).extend(isolated);
        self.revision = graph_revision(
            &self.inventory.modules,
            &self.diagnostics,
            &self.inventory.dependency_forks,
            &self.inventory.capability_approvals,
        );
        self
    }

    /// Record the modules held back or left out for needing a newer runtime.
    /// Their diagnostics join the graph's identity like isolated modules do.
    pub(crate) fn with_runtime_incompatibilities(
        mut self,
        mut incompatibilities: Vec<RuntimeIncompatibility>,
    ) -> Self {
        if incompatibilities.is_empty() {
            return self;
        }
        incompatibilities.sort_by(|left, right| left.module_id.cmp(&right.module_id));
        let diagnostics = incompatibilities
            .iter()
            .map(|incompatibility| ModuleGraphDiagnostic {
                module_id: incompatibility.module_id.clone(),
                contribution_id: None,
                status: incompatibility.status().into(),
                message: incompatibility.message(),
            })
            .collect();
        self.runtime_incompatibilities = Arc::new(incompatibilities);
        self.with_isolated_modules(diagnostics)
    }

    /// Modules on disk that need a newer runtime than this binary, by id.
    pub fn runtime_incompatibilities(&self) -> &[RuntimeIncompatibility] {
        &self.runtime_incompatibilities
    }

    /// The module's pending incompatible update, when this graph holds its
    /// earlier version. Its source on disk may already be the new version, so
    /// nothing may compile or start it from disk.
    pub fn runtime_hold(&self, module_id: &str) -> Option<&RuntimeIncompatibility> {
        self.runtime_incompatibilities
            .iter()
            .find(|held| held.module_id == module_id && held.hold == RuntimeHold::Held)
    }

    pub(crate) fn with_revision(mut self, revision: u64) -> Self {
        self.revision = revision.max(1);
        self
    }

    pub fn trust_policy(&self) -> &TrustPolicy {
        &self.inventory.trust_policy
    }

    /// Compare two already-validated graphs after dependency, provider, and
    /// profile resolution. This keeps dry-run output tied to the same
    /// normalized inventory the runtime will activate.
    pub fn diff(&self, next: &Self) -> ModuleGraphDiff {
        let before_ids = self
            .inventory
            .modules
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>();
        let after_ids = next
            .inventory
            .modules
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>();
        let mut diff = ModuleGraphDiff {
            added_modules: after_ids.difference(&before_ids).cloned().collect(),
            removed_modules: before_ids.difference(&after_ids).cloned().collect(),
            ..ModuleGraphDiff::default()
        };
        if self.inventory.dependency_forks != next.inventory.dependency_forks {
            diff.profile_effects
                .push("dependency fork selections changed".into());
        }

        for module_id in before_ids.intersection(&after_ids) {
            let before = &self.inventory.modules[module_id];
            let after = &next.inventory.modules[module_id];
            let approvals = self.inventory.capability_approvals.get(module_id);
            let next_approvals = next.inventory.capability_approvals.get(module_id);
            let approvals_changed = approvals != next_approvals
                && approvals.into_iter().flatten().collect::<BTreeSet<_>>()
                    != next_approvals
                        .into_iter()
                        .flatten()
                        .collect::<BTreeSet<_>>();
            if approvals_changed
                || before.kind != after.kind
                || before.path != after.path
                || self.read_only_source(module_id) != next.read_only_source(module_id)
                || (self.read_only_source(module_id).is_some()
                    && (before.source_digest != after.source_digest
                        || self.read_only_bundle(module_id) != next.read_only_bundle(module_id)))
                || before.manifest.version != after.manifest.version
                || before.trust != after.trust
                || before.trust_allowed != after.trust_allowed
                || ModuleManifest::identity(&before.manifest_path, &before.manifest)
                    != ModuleManifest::identity(&after.manifest_path, &after.manifest)
            {
                diff.updated_modules.push(module_id.clone());
            }
            match (before.enabled, after.enabled) {
                (false, true) => diff.enabled_modules.push(module_id.clone()),
                (true, false) => diff.disabled_modules.push(module_id.clone()),
                _ => {}
            }
        }

        let mut interfaces = self
            .inventory
            .active_providers
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>();
        interfaces.extend(next.inventory.active_providers.keys().cloned());
        for interface in interfaces {
            let before = self
                .active_provider(&interface)
                .map(|provider| provider.module_id.clone());
            let after = next
                .active_provider(&interface)
                .map(|provider| provider.module_id.clone());
            if before != after {
                diff.provider_changes.push(ProviderChange {
                    interface,
                    before,
                    after,
                });
            }
        }

        let before_layout = self
            .inventory
            .layout_entrypoint
            .as_ref()
            .map(|layout| format!("{}:{}", layout.module_id, layout.entrypoint_id));
        let after_layout = next
            .inventory
            .layout_entrypoint
            .as_ref()
            .map(|layout| format!("{}:{}", layout.module_id, layout.entrypoint_id));
        if before_layout != after_layout {
            diff.profile_effects.push(format!(
                "layout: {} -> {}",
                before_layout.as_deref().unwrap_or("none"),
                after_layout.as_deref().unwrap_or("none")
            ));
        }
        if self.inventory.icon_pack_chain != next.inventory.icon_pack_chain {
            diff.profile_effects.push(format!(
                "icons: {} -> {}",
                self.inventory.icon_pack_chain.join(","),
                next.inventory.icon_pack_chain.join(",")
            ));
        }
        if self.inventory.font_pack_chain != next.inventory.font_pack_chain {
            diff.profile_effects.push(format!(
                "fonts: {} -> {}",
                self.inventory.font_pack_chain.join(","),
                next.inventory.font_pack_chain.join(",")
            ));
        }
        if self.inventory.sound_pack_chain != next.inventory.sound_pack_chain {
            diff.profile_effects.push(format!(
                "sounds: {} -> {}",
                self.inventory.sound_pack_chain.join(","),
                next.inventory.sound_pack_chain.join(",")
            ));
        }
        if self.inventory.language_pack_chain != next.inventory.language_pack_chain {
            diff.profile_effects.push(format!(
                "languages: {} -> {}",
                self.inventory.language_pack_chain.join(","),
                next.inventory.language_pack_chain.join(",")
            ));
        }
        if self.inventory.theme_catalog != next.inventory.theme_catalog {
            diff.profile_effects.push("themes changed".into());
        }

        let mut slots = BTreeSet::new();
        slots.extend(self.inventory.node_slots.iter().flat_map(|(root, values)| {
            values.keys().map(move |slot| (root.clone(), slot.clone()))
        }));
        slots.extend(next.inventory.node_slots.iter().flat_map(|(root, values)| {
            values.keys().map(move |slot| (root.clone(), slot.clone()))
        }));
        for (root, slot) in slots {
            if self
                .inventory
                .node_slots
                .get(&root)
                .and_then(|values| values.get(&slot))
                != next
                    .inventory
                    .node_slots
                    .get(&root)
                    .and_then(|values| values.get(&slot))
            {
                diff.profile_effects
                    .push(format!("node slot {root}:{slot} changed"));
            }
        }

        diff.updated_modules.sort();
        diff.provider_changes
            .sort_by(|left, right| left.interface.cmp(&right.interface));
        diff.profile_effects.sort();
        diff
    }

    /// Whether `next` changes anything the running composition uses: a module
    /// in either graph's activation closure, provider selection, a resource
    /// chain, layout or node slot, or a theme owned by an active module.
    /// Installed modules outside both closures only matter to a later
    /// activation, which reads the graph again.
    pub fn affects_active_composition(&self, next: &Self) -> bool {
        let diff = self.diff(next);
        let active = |id: &str| {
            [self, next].iter().any(|graph| {
                graph
                    .inventory
                    .modules
                    .get(id)
                    .is_some_and(|module| module.enabled)
            })
        };
        if !diff.enabled_modules.is_empty()
            || !diff.disabled_modules.is_empty()
            || !diff.provider_changes.is_empty()
            || diff
                .added_modules
                .iter()
                .chain(&diff.removed_modules)
                .chain(&diff.updated_modules)
                .any(|id| active(id))
        {
            return true;
        }
        let themes_changed = self.inventory.theme_catalog != next.inventory.theme_catalog;
        if diff.profile_effects.len() > usize::from(themes_changed) {
            return true;
        }
        themes_changed
            && !self
                .inventory
                .theme_catalog
                .iter()
                .filter(|theme| active(&theme.owner_module))
                .eq(next
                    .inventory
                    .theme_catalog
                    .iter()
                    .filter(|theme| active(&theme.owner_module)))
    }

    pub fn enabled_modules(&self) -> Vec<&InstalledModuleNode> {
        self.inventory
            .modules
            .values()
            .filter(|module| module.enabled)
            .collect()
    }

    pub fn modules(&self) -> Vec<&InstalledModuleNode> {
        let mut modules = self.inventory.modules.values().collect::<Vec<_>>();
        modules.sort_by(|left, right| left.id.cmp(&right.id));
        modules
    }

    pub fn modules_by_kind(&self, kind: ModuleKind) -> Vec<&InstalledModuleNode> {
        self.inventory
            .modules
            .values()
            .filter(|module| module.enabled && module.kind == kind)
            .collect()
    }

    /// Enabled `ui` modules that declare default surface placement.
    pub fn frontend_modules(&self) -> Vec<&InstalledModuleNode> {
        self.inventory
            .modules
            .values()
            .filter(|module| module.enabled && module.manifest.mesh.has_default_placement())
            .collect()
    }

    pub fn backend_modules(&self) -> Vec<&InstalledModuleNode> {
        self.modules_by_kind(ModuleKind::Backend)
    }

    pub fn interface_modules(&self) -> Vec<&InstalledModuleNode> {
        self.modules_by_kind(ModuleKind::Interface)
    }

    pub fn theme_modules(&self) -> Vec<&InstalledModuleNode> {
        self.modules_by_kind(ModuleKind::Theme)
    }

    pub fn icon_modules(&self) -> Vec<&InstalledModuleNode> {
        self.modules_by_kind(ModuleKind::IconPack)
    }

    pub fn font_modules(&self) -> Vec<&InstalledModuleNode> {
        self.modules_by_kind(ModuleKind::FontPack)
    }

    pub fn language_modules(&self) -> Vec<&InstalledModuleNode> {
        self.modules_by_kind(ModuleKind::LanguagePack)
    }

    pub fn library_modules(&self) -> Vec<&InstalledModuleNode> {
        self.modules_by_kind(ModuleKind::Library)
    }

    pub fn requirements_for_frontend(&self, module_id: &str) -> Option<&FrontendRequirementSet> {
        self.inventory.frontend_requirements.get(module_id)
    }

    pub fn declared_interface(&self, interface: &str) -> Option<&InterfaceDeclarationNode> {
        self.inventory
            .interface_declarations
            .get(&mesh_core_service::canonical_interface_name(interface))
    }

    pub fn interface_guidance(&self) -> &[InterfaceGuidanceRecord] {
        &self.inventory.interface_guidance
    }

    pub fn diagnostics(&self) -> &[ModuleGraphDiagnostic] {
        &self.diagnostics
    }

    /// Static authoring feedback that is intentionally excluded from normal
    /// graph construction. It parses module source, so callers should invoke
    /// it from explicit tooling such as `mesh-shell config doctor`.
    pub fn authoring_diagnostics(&self) -> Vec<ModuleGraphDiagnostic> {
        build_authoring_diagnostics(&self.inventory.modules, &self.inventory.dependency_forks)
    }

    /// The `accessibility_*` part of [`Self::authoring_diagnostics`] for every
    /// installed module, including those the active profile leaves out.
    pub fn accessibility_diagnostics(&self) -> Vec<ModuleGraphDiagnostic> {
        build_accessibility_diagnostics(&self.inventory.modules)
    }

    pub fn health(&self) -> &[ModuleGraphHealthRecord] {
        &self.inventory.health
    }

    pub fn backend_providers_for_interface(&self, interface: &str) -> &[BackendProviderNode] {
        let interface = mesh_core_service::canonical_interface_name(interface);
        self.inventory
            .backend_providers
            .get(&interface)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn active_provider(&self, interface: &str) -> Option<&BackendProviderNode> {
        let interface = mesh_core_service::canonical_interface_name(interface);
        let module_id = self.inventory.active_providers.get(&interface)?;
        self.backend_providers_for_interface(&interface)
            .iter()
            .find(|provider| &provider.module_id == module_id)
    }

    pub fn fallback_provider(&self, interface: &str) -> Option<&BackendProviderNode> {
        self.backend_providers_for_interface(interface).first()
    }

    pub fn unresolved_backend_requirements(&self) -> Vec<UnresolvedModuleRequirement> {
        let mut unresolved = Vec::new();
        for requirements in self.inventory.frontend_requirements.values() {
            for interface in requirements.backend.keys() {
                if self.backend_providers_for_interface(interface).is_empty() {
                    unresolved.push(UnresolvedModuleRequirement {
                        module_id: requirements.module_id.clone(),
                        requirement: interface.clone(),
                    });
                }
            }
        }
        unresolved.sort_by(|a, b| {
            a.module_id
                .cmp(&b.module_id)
                .then_with(|| a.requirement.cmp(&b.requirement))
        });
        unresolved
    }

    pub fn layout_entrypoint(&self) -> Option<&ResolvedLayoutEntrypoint> {
        self.inventory.layout_entrypoint.as_ref()
    }

    pub fn contributed_themes(&self) -> &[ContributedTheme] {
        &self.inventory.contributions.themes
    }

    pub fn theme_catalog(&self) -> &ThemeCatalog {
        &self.inventory.theme_catalog
    }

    pub fn contributed_icons(&self) -> &[ContributedPathResource] {
        &self.inventory.contributions.icons
    }

    pub fn contributed_fonts(&self) -> &[ContributedPathResource] {
        &self.inventory.contributions.fonts
    }

    pub fn contributed_i18n(&self) -> &[ContributedI18n] {
        &self.inventory.contributions.i18n
    }

    /// Return the graph-authorized catalog inputs in the same order used by
    /// the shell. Tooling must consume this read model instead of scanning
    /// conventional directories: modules may place catalogs anywhere under
    /// their contained root, and profiles choose the language-pack chain.
    pub fn locale_catalog_sources(
        &self,
    ) -> Result<
        (
            Vec<mesh_core_locale::CatalogSource>,
            HashMap<String, String>,
        ),
        String,
    > {
        let selected_packs = self
            .inventory
            .language_pack_chain
            .iter()
            .cloned()
            .collect::<HashSet<_>>();
        let mut bundled = self
            .inventory
            .contributions
            .i18n
            .iter()
            .filter(|catalog| {
                catalog.target_module_id == catalog.module_id
                    && !self
                        .module(&catalog.module_id)
                        .is_some_and(|module| module.kind == ModuleKind::LanguagePack)
            })
            .collect::<Vec<_>>();
        bundled.sort_by(|left, right| {
            left.target_module_id
                .cmp(&right.target_module_id)
                .then_with(|| left.locale.cmp(&right.locale))
                .then_with(|| left.id.cmp(&right.id))
        });

        let mut sources = Vec::with_capacity(self.inventory.contributions.i18n.len());
        for catalog in bundled {
            sources.push(catalog_source(catalog, false)?);
        }

        for pack_module_id in &self.inventory.language_pack_chain {
            let mut pack_catalogs = self
                .inventory
                .contributions
                .i18n
                .iter()
                .filter(|catalog| {
                    catalog.module_id == *pack_module_id
                        && selected_packs.contains(&catalog.module_id)
                        && catalog.target_module_id != catalog.module_id
                        && self
                            .module(&catalog.target_module_id)
                            .is_some_and(|module| module.enabled)
                })
                .collect::<Vec<_>>();
            pack_catalogs.sort_by(|left, right| left.id.cmp(&right.id));
            for catalog in pack_catalogs {
                sources.push(catalog_source(catalog, true)?);
            }
        }

        let defaults = self
            .modules()
            .into_iter()
            .filter(|module| module.enabled)
            .filter_map(|module| {
                module
                    .manifest
                    .mesh
                    .i18n
                    .default_locale
                    .clone()
                    .map(|locale| (module.id.clone(), locale))
            })
            .collect();

        Ok((sources, defaults))
    }

    /// Extract statically provable translation keys from one enabled module's
    /// canonical graph inputs. This includes Luau/template calls, localized
    /// component props, manifest metadata, and generated/declared settings
    /// schemas. Dynamic keys are intentionally absent: callers can report only
    /// what the authoring model can prove, while runtime misses cover the rest.
    pub fn localized_keys(&self, module_id: &str) -> Vec<String> {
        let Some(module) = self.module(module_id) else {
            return Vec::new();
        };
        if !module.enabled {
            return Vec::new();
        }
        let module_dir = module
            .manifest_path
            .parent()
            .unwrap_or(std::path::Path::new("."));
        let src_dir = module_dir.join("src");
        let scan_root = if src_dir.is_dir() {
            src_dir.as_path()
        } else {
            module_dir
        };
        let mut keys = scan_mesh_files_recursive(scan_root)
            .into_iter()
            .flat_map(|(_, content)| scan_mesh_source(&content).static_calls.t_keys)
            .collect::<Vec<_>>();

        let localized_text_key = |text: Option<&manifest::LocalizedText>| {
            text.and_then(manifest::LocalizedText::translation_key)
                .map(str::to_owned)
        };
        for provided in module.manifest.mesh.implementations() {
            if let Some(key) = localized_text_key(provided.label.as_ref()) {
                keys.push(key);
            }
        }
        if let Some(layout) = &module.manifest.mesh.surface_layout
            && let Some(key) = localized_text_key(layout.title.as_ref())
        {
            keys.push(key);
        }
        for contribution in &self.inventory.contributions.layout {
            if contribution.module_id == module_id
                && let Some(key) = localized_text_key(contribution.label.as_ref())
            {
                keys.push(key);
            }
        }
        for contribution in &self.inventory.contributions.themes {
            if contribution.module_id == module_id
                && let Some(key) = localized_text_key(contribution.label.as_ref())
            {
                keys.push(key);
            }
        }
        for contribution in &self.inventory.contributions.icons {
            if contribution.module_id == module_id
                && let Some(key) = localized_text_key(contribution.label.as_ref())
            {
                keys.push(key);
            }
        }
        for contribution in &self.inventory.contributions.fonts {
            if contribution.module_id == module_id
                && let Some(key) = localized_text_key(contribution.label.as_ref())
            {
                keys.push(key);
            }
        }
        for contribution in &self.inventory.contributions.keybinds {
            if contribution.module_id != module_id {
                continue;
            }
            for text in [
                contribution.label.as_ref(),
                contribution.description.as_ref(),
                contribution.category.as_ref(),
            ] {
                if let Some(key) = localized_text_key(text) {
                    keys.push(key);
                }
            }
        }
        for schema in &self.inventory.contributions.settings {
            if schema.module_id == module_id {
                collect_localized_schema_keys(&schema.schema, &mut keys);
            }
        }
        keys.sort();
        keys.dedup();
        keys
    }

    /// Return source-located component parse failures for graph-authorized
    /// module files. This lets doctor and authoring tools report rejected
    /// blocks such as inline `<i18n>` instead of silently dropping the file.
    pub fn component_source_errors(&self, module_id: &str) -> Vec<(PathBuf, String)> {
        let Some(module) = self.module(module_id) else {
            return Vec::new();
        };
        let module_dir = module
            .manifest_path
            .parent()
            .unwrap_or(std::path::Path::new("."));
        let src_dir = module_dir.join("src");
        let scan_root = if src_dir.is_dir() {
            src_dir.as_path()
        } else {
            module_dir
        };
        let scanned = scan_mesh_sources(scan_root);
        scanned
            .files
            .into_iter()
            .filter_map(|(path, content)| {
                mesh_core_component::parse_component_shared(&content)
                    .err()
                    .map(|error| (path, error.to_string()))
            })
            .chain(scanned.rejected)
            .collect()
    }

    /// The effective ordered language-pack chain for the active graph.
    pub fn language_pack_chain(&self) -> &[String] {
        &self.inventory.language_pack_chain
    }

    pub fn icon_pack_chain(&self) -> &[String] {
        &self.inventory.icon_pack_chain
    }

    pub fn font_pack_chain(&self) -> &[String] {
        &self.inventory.font_pack_chain
    }

    pub fn sound_pack_chain(&self) -> &[String] {
        &self.inventory.sound_pack_chain
    }

    pub fn contributed_libraries(&self) -> &[ContributedLibrary] {
        &self.inventory.contributions.libraries
    }

    pub fn settings_schemas(&self) -> &[ContributedSettingsSchema] {
        &self.inventory.contributions.settings
    }

    pub fn frontend_entrypoints(&self) -> &[ContributedFrontendEntrypoint] {
        &self.inventory.contributions.frontend_entrypoints
    }

    pub fn frontend_surfaces(&self) -> &[ContributedFrontendSurface] {
        &self.inventory.contributions.frontend_surfaces
    }

    pub fn contributed_layouts(&self) -> &[ContributedLayout] {
        &self.inventory.contributions.layout
    }

    pub fn keybind_actions(&self) -> &[ContributedKeybindAction] {
        &self.inventory.contributions.keybinds
    }

    pub fn icon_requirements(&self) -> &[ContributedIconRequirement] {
        &self.inventory.contributions.icon_requirements
    }

    pub fn icon_pack_contributions(&self) -> &[ContributedIconPack] {
        &self.inventory.contributions.icon_packs
    }

    /// Version resolution over the enabled closure: shared versions, conflicts,
    /// and required modules that are not installed.
    pub fn resolution(&self) -> &ResolutionOutcome {
        &self.inventory.resolution
    }

    pub fn declared_extension_points(&self) -> &[DeclaredExtensionPoint] {
        &self.inventory.contributions.extension_points
    }

    pub fn extension_point_hosts(&self) -> &[ExtensionPointHost] {
        &self.inventory.contributions.extension_point_hosts
    }

    /// Contributions this host should render at `point`, in render order.
    pub fn extension_point_contributions(
        &self,
        host_module_id: &str,
        point: &str,
    ) -> &[ResolvedExtensionPointContribution] {
        self.inventory
            .extension_points
            .get(&(host_module_id.to_string(), point.to_string()))
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// The entry `module_id` actually renders at `point`, after composition
    /// overrides. `None` means it contributes nothing there — either it never
    /// did, or a composition suppressed it.
    pub fn resolved_contribution_entry(&self, module_id: &str, point: &str) -> Option<&str> {
        self.inventory
            .extension_points
            .iter()
            .filter(|((_, resolved_point), _)| resolved_point == point)
            .flat_map(|(_, contributions)| contributions.iter())
            .find(|contribution| contribution.source_module_id == module_id)
            .map(|contribution| contribution.entry.as_str())
    }

    /// Every resolved contribution, for catalog compilation and change diffing.
    pub fn all_extension_point_contributions(
        &self,
    ) -> &HashMap<(String, String), Vec<ResolvedExtensionPointContribution>> {
        &self.inventory.extension_points
    }

    pub fn node_slot_overrides(
        &self,
    ) -> &std::collections::BTreeMap<String, std::collections::BTreeMap<String, NodeSlotOverride>>
    {
        &self.inventory.node_slots
    }

    /// Typed contracts parsed from declared interface contract JSON, keyed by
    /// interface name.
    pub fn interface_contracts(&self) -> &HashMap<String, InterfaceContract> {
        &self.inventory.interface_contracts
    }

    /// Resolve against the approvals read with this graph's module inventory.
    pub fn capability_policy(&self) -> mesh_core_capability::CapabilityPolicy {
        mesh_core_capability::CapabilityPolicy::from_approvals(
            self.inventory.capability_approvals.clone(),
        )
    }

    /// Capability catalog for this graph: the closed host catalog plus every
    /// valid interface-declared service permission.
    pub fn capability_catalog(&self) -> &mesh_core_capability::CapabilityCatalog {
        &self.inventory.capability_catalog
    }

    pub fn interface_contract(&self, interface: &str) -> Option<&InterfaceContract> {
        self.inventory
            .interface_contracts
            .get(&mesh_core_service::canonical_interface_name(interface))
    }

    pub fn declared_interfaces(&self) -> Vec<&InterfaceDeclarationNode> {
        let mut interfaces = self
            .inventory
            .interface_declarations
            .values()
            .collect::<Vec<_>>();
        interfaces.sort_by(|a, b| {
            a.name
                .cmp(&b.name)
                .then_with(|| a.module_id.cmp(&b.module_id))
        });
        interfaces
    }

    pub fn backend_provider_contributions(&self) -> Vec<&BackendProviderNode> {
        let mut providers = self
            .inventory
            .backend_providers
            .values()
            .flat_map(|providers| providers.iter())
            .collect::<Vec<_>>();
        providers.sort_by(|a, b| {
            a.interface
                .cmp(&b.interface)
                .then_with(|| a.module_id.cmp(&b.module_id))
        });
        providers
    }
}

fn graph_revision(
    modules: &HashMap<String, InstalledModuleNode>,
    diagnostics: &[ModuleGraphDiagnostic],
    dependency_forks: &std::collections::BTreeMap<String, String>,
    approvals: &BTreeMap<String, Vec<String>>,
) -> u64 {
    let mut hasher = Sha256::new();
    hasher.update(serde_json::to_vec(approvals).expect("capability approvals serialize"));
    hasher.update(serde_json::to_vec(dependency_forks).expect("fork mappings serialize"));
    let mut module_ids = modules.keys().collect::<Vec<_>>();
    module_ids.sort();
    for module_id in module_ids {
        let module = &modules[module_id];
        hasher.update(module.id.as_bytes());
        hasher.update(format!("{:?}", module.kind).as_bytes());
        hasher.update(module.path.as_bytes());
        hasher.update([module.enabled as u8]);
        hasher.update(format!("{:?}", module.trust).as_bytes());
        hasher.update(module.manifest_path.to_string_lossy().as_bytes());
        hasher.update(ModuleManifest::identity(
            &module.manifest_path,
            &module.manifest,
        ));
    }
    for diagnostic in diagnostics {
        hasher.update(diagnostic.module_id.as_bytes());
        hasher.update(diagnostic.status.as_bytes());
        hasher.update(diagnostic.message.as_bytes());
    }
    let digest = hasher.finalize();
    u64::from_be_bytes(digest[..8].try_into().expect("sha256 has enough bytes")).max(1)
}

fn collect_localized_schema_keys(value: &serde_json::Value, keys: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(object) => {
            if let Some(serde_json::Value::String(key)) = object.get("t") {
                keys.push(key.clone());
            }
            for value in object.values() {
                collect_localized_schema_keys(value, keys);
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                collect_localized_schema_keys(value, keys);
            }
        }
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_) => {}
    }
}

fn catalog_source(
    catalog: &ContributedI18n,
    language_pack: bool,
) -> Result<mesh_core_locale::CatalogSource, String> {
    let module_dir = catalog.source.manifest_path.parent().ok_or_else(|| {
        format!(
            "i18n catalog {} has no module root: {}",
            catalog.id,
            catalog.source.manifest_path.display()
        )
    })?;
    let result = if language_pack {
        mesh_core_locale::CatalogSource::language_pack_from_root(
            catalog.module_id.clone(),
            catalog.target_module_id.clone(),
            catalog.id.clone(),
            catalog.locale.clone(),
            module_dir.to_path_buf(),
            &catalog.path,
        )
    } else {
        mesh_core_locale::CatalogSource::module_from_root(
            catalog.module_id.clone(),
            catalog.id.clone(),
            catalog.locale.clone(),
            module_dir.to_path_buf(),
            &catalog.path,
        )
    };
    result.map_err(|reason| format!("invalid i18n catalog {}: {reason}", catalog.id))
}

#[derive(Debug, Clone)]
pub struct InstalledModuleNode {
    pub id: String,
    pub kind: ModuleKind,
    /// Relative to the configured modulesDir or installDir, or absolute
    /// for an external distribution. Resolve files from `manifest_path`.
    pub path: String,
    pub enabled: bool,
    pub trust: TrustTier,
    pub(crate) trust_allowed: bool,
    pub manifest_path: PathBuf,
    pub manifest_source: ModuleManifestSource,
    /// Boxed behind a shared pointer so graph tables hold small nodes and
    /// later graph generations can reuse an unchanged manifest.
    pub manifest: Arc<ModuleManifest>,
    pub(crate) source_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContributionSource {
    pub module_id: String,
    pub module_kind: ModuleKind,
    pub module_path: String,
    pub manifest_path: PathBuf,
    pub manifest_source: ModuleManifestSource,
    pub local_id: String,
    pub scoped_id: String,
}

impl ContributionSource {
    pub(in crate::package) fn new(module: &InstalledModuleNode, local_id: &str) -> Self {
        Self {
            module_id: module.id.clone(),
            module_kind: module.kind,
            module_path: module.path.clone(),
            manifest_path: module.manifest_path.clone(),
            manifest_source: module.manifest_source,
            local_id: local_id.into(),
            scoped_id: format!("{}:{local_id}", module.id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendProviderNode {
    pub source: ContributionSource,
    pub module_id: String,
    pub interface: String,
    pub version: Option<String>,
    pub base_module: Option<String>,
    pub provider: Option<String>,
    pub label: Option<manifest::LocalizedText>,
    pub priority: u32,
    /// Contract features the provider advertises, as declared.
    pub features: Vec<String>,
    pub demand: manifest::ProviderDemand,
    pub required_capabilities: Vec<String>,
    pub optional_capabilities: Vec<String>,
}

impl BackendProviderNode {
    pub fn label_text(&self) -> Option<&str> {
        self.label
            .as_ref()
            .map(manifest::LocalizedText::fallback_text)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceDeclarationNode {
    pub source: ContributionSource,
    pub module_id: String,
    pub name: String,
    pub version: Option<String>,
    /// Contract JSON declared in the module manifest. Parsed into a typed
    /// [`InterfaceContract`] during graph construction.
    pub contract: Option<serde_json::Value>,
    pub domain: Option<String>,
    pub extends: Option<String>,
    pub relationship: InterfaceRelationship,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceGuidanceRecord {
    pub module_id: String,
    pub interface: String,
    pub domain: String,
    pub recommended_base: String,
    pub status: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleGraphDiagnostic {
    pub module_id: String,
    pub contribution_id: Option<String>,
    pub status: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleGraphHealthRecord {
    pub module_id: String,
    pub interface: Option<String>,
    pub provider_id: Option<String>,
    pub status: String,
    pub message: String,
}

fn build_interface_guidance(
    declarations: &HashMap<String, InterfaceDeclarationNode>,
) -> Vec<InterfaceGuidanceRecord> {
    let mut base_by_domain: HashMap<String, String> = HashMap::new();
    for declaration in declarations.values() {
        if declaration.relationship != InterfaceRelationship::Base {
            continue;
        }
        let Some(domain) = &declaration.domain else {
            continue;
        };
        let replace = base_by_domain.get(domain).map_or(true, |current| {
            !current.starts_with("mesh.") && declaration.name.starts_with("mesh.")
        });
        if replace {
            base_by_domain.insert(domain.clone(), declaration.name.clone());
        }
    }

    let mut guidance = Vec::new();
    for declaration in declarations.values() {
        if declaration.relationship != InterfaceRelationship::Independent
            || declaration.extends.is_some()
        {
            continue;
        }
        let Some(domain) = &declaration.domain else {
            continue;
        };
        let Some(base) = base_by_domain.get(domain) else {
            continue;
        };
        if base == &declaration.name {
            continue;
        }
        guidance.push(InterfaceGuidanceRecord {
            module_id: declaration.module_id.clone(),
            interface: declaration.name.clone(),
            domain: domain.clone(),
            recommended_base: base.clone(),
            status: "consider_extending_base_interface".into(),
            message: format!(
                "interface {} is an independent {domain} interface; prefer extending {base} when it can share normal {domain} state or commands",
                declaration.name
            ),
        });
    }
    guidance.sort_by(|a, b| {
        a.domain
            .cmp(&b.domain)
            .then_with(|| a.interface.cmp(&b.interface))
            .then_with(|| a.module_id.cmp(&b.module_id))
    });
    guidance
}

/// Diagnostics for theme `extends` chains: a base that is not installed, a
/// cycle, and a base in another module the theme module does not list in
/// `mesh.uses.modules`. Each theme still loads with the part of its chain
/// that resolves.
fn theme_extends_diagnostics(
    catalog: &ThemeCatalog,
    modules: &HashMap<String, InstalledModuleNode>,
) -> Vec<ModuleGraphDiagnostic> {
    let mut diagnostics = Vec::new();
    for descriptor in catalog.iter() {
        let Some(parent) = &descriptor.extends else {
            continue;
        };
        let diagnostic = |status: &str, message: String| ModuleGraphDiagnostic {
            module_id: descriptor.owner_module.clone(),
            contribution_id: Some(descriptor.id.clone()),
            status: status.into(),
            message,
        };
        let Some(base) = catalog.get(parent).filter(|base| &base.id == parent) else {
            diagnostics.push(diagnostic(
                "theme_extends_missing",
                format!(
                    "theme {} extends {parent}, which is not installed; it loads without that base",
                    descriptor.id
                ),
            ));
            continue;
        };
        let lineage = catalog.lineage(&descriptor.id);
        if lineage.first().and_then(|root| root.extends.as_ref()).is_some_and(|root_parent| {
            lineage.iter().any(|member| &member.id == root_parent)
        }) {
            let chain = lineage
                .iter()
                .rev()
                .map(|member| member.id.as_str())
                .collect::<Vec<_>>()
                .join(" -> ");
            diagnostics.push(diagnostic(
                "theme_extends_cycle",
                format!("theme {} is part of an extends cycle: {chain} -> {}", descriptor.id, descriptor.id),
            ));
            continue;
        }
        if base.owner_module != descriptor.owner_module
            && !modules.get(&descriptor.owner_module).is_some_and(|owner| {
                let mesh = &owner.manifest.mesh;
                mesh.uses.modules.contains_key(&base.owner_module)
                    || mesh.dependencies.modules.contains_key(&base.owner_module)
            })
        {
            diagnostics.push(diagnostic(
                "theme_extends_undeclared_module",
                format!(
                    "theme {} extends {parent}; add \"{}\" to mesh.uses.modules of {} so installs and removals see the dependency",
                    descriptor.id, base.owner_module, descriptor.owner_module
                ),
            ));
        }
    }
    diagnostics
}
