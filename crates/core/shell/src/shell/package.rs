use mesh_core_frontend_runtime::catalog::FrontendCatalog;
use super::profile::PackageRuntimeRollback;
use super::*;
use mesh_core_module::package::{
    InstallApproval, ModuleId, PackageOperation, PackageOwner, PackageTransaction,
};
use std::collections::VecDeque;

/// The package service starts the on-disk transaction, while the activation
/// coordinator owns it until the candidate is live. The CLI uses the same
/// manifest, graph, profile, and lock types, but a running shell must be able
/// to perform these operations without shelling out to a privileged
/// management process.
impl Shell {
    /// Publish the installed modules with what each one uses, provides and
    /// reports, so management UIs never depend on `mesh.debug`. Built when
    /// the graph, profile, packages or locale change, never per frame.
    pub(in crate::shell) fn sync_packages_service_state(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        self.packages_state_inputs = Some(self.packages_state_inputs());
        let paths = mesh_core_module::package::ProfilePaths::from_root_graph(
            &self.installed_module_graph_path(),
        )?;
        let profiles = paths.list().unwrap_or_else(|error| {
            tracing::warn!("failed to list installed profiles: {error}");
            Vec::new()
        });
        let profile_details = self.profile_details(&paths, &profiles);
        let kinds = self
            .installed_module_graph
            .iter()
            .flat_map(|graph| graph.modules())
            .map(|module| (module.id.clone(), module.kind))
            .collect::<HashMap<_, _>>();
        let modules = self
            .module_graph_entries()
            .iter()
            .map(|entry| package_module_json(entry, kinds.get(&entry.module_id)))
            .collect::<Vec<_>>();
        let providers = self
            .backend_runtimes
            .iter()
            .map(|(interface, slot)| (interface, &slot.provider_id))
            .collect::<std::collections::BTreeMap<_, _>>();
        let payload = serde_json::json!({
            "profiles": profiles,
            "profile_details": profile_details,
            "active_profile": self.active_profile_id.as_deref().unwrap_or_default(),
            "modules": modules,
            "providers": providers,
        });
        self.broadcast_service_event(ServiceEvent::Updated {
            service: mesh_core_frontend_shell_adapter::PACKAGES_INTERFACE.into(),
            source_module: "@mesh/shell".into(),
            payload,
        })
    }

    /// Republish `mesh.packages` after a graph commit or locale change that
    /// did not publish it itself, such as a hot-reloaded manifest.
    pub(in crate::shell) fn refresh_packages_service_state(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        if self.packages_state_inputs == Some(self.packages_state_inputs()) {
            return Ok(VecDeque::new());
        }
        self.sync_packages_service_state()
    }

    fn packages_state_inputs(&self) -> PackagesStateInputs {
        PackagesStateInputs {
            graph_epoch: self.graph_epoch,
            locale_revision: self.locale.revision(),
            theme: self.settings.theme.active.clone(),
            layout: self.settings.layout.clone(),
        }
    }

    /// What each installed profile would show if it were active: its theme
    /// and the edge every root surface sits on. A profile that does not
    /// resolve is left out; activating it reports why.
    fn profile_details(
        &self,
        paths: &mesh_core_module::package::ProfilePaths,
        profiles: &[String],
    ) -> Vec<serde_json::Value> {
        let Some(graph) = &self.installed_module_graph else {
            return Vec::new();
        };
        let shared = match SettingsStore::load_from(&self.settings_watch.path) {
            Ok(shared) => shared,
            Err(error) => {
                tracing::warn!("profile details need the shared settings: {error}");
                return Vec::new();
            }
        };
        profiles
            .iter()
            .filter_map(|id| {
                let stored = paths.load(id).ok()?;
                let profile = super::discovery::resolve_profile(&stored, graph).ok()?;
                let settings =
                    super::discovery::effective_profile_settings(shared.clone(), Some(&profile))
                        .ok()?;
                Some(profile_details_json(
                    id, &stored, &profile, &settings, graph,
                ))
            })
            .collect()
    }

    pub(in crate::shell) fn apply_install_module(
        &mut self,
        source: &str,
        profile_id: Option<&str>,
        available_only: bool,
        allow_elevated: bool,
        allow_high: bool,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        if source.trim().is_empty() {
            return Err(package_error("module source cannot be empty"));
        }

        let graph_path = self.installed_module_graph_path();
        let config_dir = graph_path
            .parent()
            .ok_or_else(|| package_error("root module graph has no parent directory"))?;
        let mut transaction =
            PackageTransaction::begin(config_dir, PackageOwner::Shell, PackageOperation::Install)
                .map_err(|error| package_error(error.to_string()))?;
        let package_rollback = PackageRuntimeRollback::capture(self);
        let installed = transaction
            .install_package(
                &graph_path,
                source,
                profile_id,
                available_only,
                InstallApproval {
                    allow_elevated,
                    allow_high,
                },
            )
            .map_err(|error| package_error(error.to_string()))?;
        let mesh_core_module::package::InstalledPackage {
            manifest,
            modules_dir,
            graph,
            plan,
            ..
        } = installed;

        if !self
            .module_dirs
            .iter()
            .any(|directory| directory == &modules_dir)
        {
            self.module_dirs.push(modules_dir.clone());
        }
        if let Err(error) = self.commit_installed_module_graph(graph) {
            super::profile::abort_package_transaction(
                Some(transaction),
                Some(package_rollback),
                self,
            );
            return Err(error);
        }
        self.discover_modules();
        if let Err(error) = self.resolve_modules() {
            super::profile::abort_package_transaction(
                Some(transaction),
                Some(package_rollback),
                self,
            );
            return Err(error);
        }

        let requests = self.configure_install_activation(
            plan.profile.as_ref().map(|(id, _)| id.as_str()),
            available_only,
            transaction,
            package_rollback,
        )?;
        tracing::info!(module_id = %manifest.name, "installed module through mesh.packages");
        Ok(requests)
    }

    pub(in crate::shell) fn apply_uninstall_module(
        &mut self,
        module_id: &str,
        force: bool,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        ModuleId::parse(module_id).map_err(|error| package_error(error.to_string()))?;

        let graph_path = self.installed_module_graph_path();
        let config_dir = graph_path
            .parent()
            .ok_or_else(|| package_error("root module graph has no parent directory"))?;
        let mut transaction =
            PackageTransaction::begin(config_dir, PackageOwner::Shell, PackageOperation::Uninstall)
                .map_err(|error| package_error(error.to_string()))?;
        let package_rollback = PackageRuntimeRollback::capture(self);
        let removed = transaction
            .uninstall_package(&graph_path, module_id, force)
            .map_err(|error| package_error(error.to_string()))?;
        let active_profile = removed.active_profile_id;
        let active_profile_changed = removed.active_profile_changed;
        let new_graph = removed.graph;
        let mut requests = VecDeque::new();
        let mut transaction = Some(transaction);
        let mut package_rollback = Some(package_rollback);
        // Do not remove the in-memory module or its live runtime until the
        // replacement graph has loaded successfully. A broken on-disk
        // candidate must leave the last-known-good activation coherent.
        if let Err(error) = self.commit_installed_module_graph(new_graph.clone()) {
            super::profile::abort_package_transaction(
                transaction.take(),
                package_rollback.take(),
                self,
            );
            return Err(error);
        }
        self.modules.remove(module_id);
        self.discover_modules();
        if let Err(error) = self.resolve_modules() {
            super::profile::abort_package_transaction(
                transaction.take(),
                package_rollback.take(),
                self,
            );
            return Err(error);
        }
        self.register_interfaces_from_graph(&new_graph);

        if active_profile_changed {
            let activation_generation = self.activation_generation;
            let package_transaction = transaction.take();
            let package_runtime_rollback = package_rollback.take();
            let package_transaction_requested = package_transaction.is_some();
            requests.extend(self.begin_profile_activation_with_package_transaction(
                active_profile.as_deref().unwrap_or_default(),
                None,
                package_transaction,
                package_runtime_rollback,
            ));
            if package_transaction_requested
                && !self.profile_transition_pending()
                && self.activation_generation == activation_generation
            {
                super::profile::abort_package_transaction(
                    transaction.take(),
                    package_rollback.take(),
                    self,
                );
                return Err(package_error(
                    "package activation was rejected before reaching the runtime commit",
                ));
            }
        } else if active_profile.is_none() {
            // Uninstall changes the resolved graph even when the removed
            // module was not a frontend. Reconcile the complete legacy graph
            // so backend providers, resources, contributions, and surfaces
            // all retire through the same activation coordinator.
            let activation_generation = self.activation_generation;
            let package_transaction = transaction.take();
            let package_runtime_rollback = package_rollback.take();
            let package_transaction_requested = package_transaction.is_some();
            requests.extend(self.activate_graph_candidate_with_package_transaction(
                new_graph.clone(),
                package_transaction,
                package_runtime_rollback,
            ));
            if package_transaction_requested
                && !self.profile_transition_pending()
                && self.activation_generation == activation_generation
            {
                super::profile::abort_package_transaction(
                    transaction.take(),
                    package_rollback.take(),
                    self,
                );
                return Err(package_error(
                    "package activation was rejected before reaching the runtime commit",
                ));
            }
        } else {
            let previous_catalog = self.frontend_catalog.snapshot().catalog;
            let catalog = match FrontendCatalog::from_modules_reusing(
                &self.modules,
                Some(&new_graph),
                Some(&previous_catalog),
            ) {
                Ok(catalog) => catalog,
                Err(error) => {
                    super::profile::abort_package_transaction(
                        transaction.take(),
                        package_rollback.take(),
                        self,
                    );
                    return Err(error.into());
                }
            };
            self.frontend_catalog
                .replace_with_graph(catalog, None, &new_graph);
            self.sync_frontend_catalog_components();
        }

        tracing::info!(module_id, "uninstalled module through mesh.packages");
        if let Some(transaction) = transaction {
            if let Some(package_rollback) = package_rollback {
                self.commit_package_transaction(transaction, package_rollback)?;
            } else {
                transaction
                    .commit()
                    .map_err(|error| package_error(error.to_string()))?;
            }
            requests.extend(self.sync_packages_service_state()?);
        }
        Ok(requests)
    }

    fn commit_package_transaction(
        &mut self,
        transaction: PackageTransaction,
        package_rollback: PackageRuntimeRollback,
    ) -> Result<(), ShellRunError> {
        if let Err(error) = transaction.commit() {
            // `PackageTransaction` restores durable state from its Drop
            // guard when commit fails before the journal reaches the
            // committed phase. Restore the live package-derived mirrors as
            // well, so a failed finalization cannot leave the shell ahead of
            // the durable graph.
            super::profile::abort_package_transaction(None, Some(package_rollback), self);
            return Err(package_error(error.to_string()));
        }
        Ok(())
    }

    fn configure_install_activation(
        &mut self,
        target_profile: Option<&str>,
        available_only: bool,
        transaction: PackageTransaction,
        package_rollback: PackageRuntimeRollback,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        if available_only {
            self.commit_package_transaction(transaction, package_rollback)?;
            return self.sync_packages_service_state();
        }
        let generation = self.activation_generation;
        let requests = if let Some(id) = target_profile {
            if self
                .active_profile_id
                .as_deref()
                .is_some_and(|active| active != id)
            {
                self.commit_package_transaction(transaction, package_rollback)?;
                return self.sync_packages_service_state();
            }
            self.begin_profile_activation_with_package_transaction(
                id,
                None,
                Some(transaction),
                Some(package_rollback),
            )
        } else if self.active_profile_id.is_none() {
            let graph = match self.load_installed_module_graph_cached() {
                Ok(graph) => graph.clone(),
                Err(error) => {
                    super::profile::abort_package_transaction(
                        Some(transaction),
                        Some(package_rollback),
                        self,
                    );
                    return Err(package_error(error.to_string()));
                }
            };
            self.activate_graph_candidate_with_package_transaction(
                graph,
                Some(transaction),
                Some(package_rollback),
            )
        } else {
            self.commit_package_transaction(transaction, package_rollback)?;
            return self.sync_packages_service_state();
        };
        if !self.profile_transition_pending() && self.activation_generation == generation {
            return Err(package_error(
                "package activation was rejected before reaching the runtime commit",
            ));
        }
        Ok(requests)
    }
}

fn package_error(message: impl Into<String>) -> ShellRunError {
    ShellRunError::Package(message.into())
}

/// What the published package state was built from.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::shell) struct PackagesStateInputs {
    graph_epoch: u64,
    locale_revision: u64,
    theme: String,
    layout: mesh_core_config::LayoutSettings,
}

fn profile_details_json(
    id: &str,
    stored: &mesh_core_module::package::ShellProfile,
    profile: &mesh_core_module::package::ShellProfile,
    settings: &SettingsStore,
    graph: &InstalledModuleGraph,
) -> serde_json::Value {
    let theme = &settings.shell().theme.active;
    let surfaces = profile
        .roots
        .iter()
        .filter(|(_, root)| root.is_active())
        .filter_map(|(instance, root)| {
            let declared = graph
                .module(&root.module)
                .and_then(|module| {
                    let mesh = &module.manifest.mesh;
                    mesh.surface_layout.clone().or_else(|| mesh.surface.clone())
                })
                .and_then(|surface| serde_json::to_value(surface).ok())
                .unwrap_or_default();
            let chosen = settings.namespace(instance);
            let field = |name: &str| {
                [&chosen["surface"][name], &declared[name]]
                    .into_iter()
                    .find(|value| !value.is_null())
                    .cloned()
            };
            let role = field("role").unwrap_or_else(|| "layer".into());
            // Windows and lock surfaces are placed by the compositor.
            (role == "layer").then(|| {
                serde_json::json!({
                    "id": instance,
                    "module": root.module,
                    "anchor": field("anchor").unwrap_or_else(|| "top".into()),
                    "layer": field("layer").unwrap_or_else(|| "top".into()),
                    "visible": field("visible_on_start").unwrap_or_else(|| false.into()),
                })
            })
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "id": id,
        "composition": stored.from.as_ref().map(|from| from.module.as_str()),
        "theme": graph.theme_catalog().get(theme).map_or(theme.as_str(), |found| found.id.as_str()),
        "theme_pinned": mesh_core_module::package::profile_pins_theme(profile),
        "surfaces": surfaces,
    })
}

/// One `mesh.packages.modules` entry. Prop values are not repeated here:
/// they live in `mesh.settings.namespaces`, which republishes on every write.
fn package_module_json(
    entry: &mesh_core_debug::ModuleGraphEntry,
    kind: Option<&mesh_core_module::package::ModuleKind>,
) -> serde_json::Value {
    serde_json::json!({
        "id": entry.module_id,
        "kind": kind.map_or_else(|| serde_json::json!(entry.kind), |kind| serde_json::json!(kind)),
        "enabled": entry.enabled,
        "root_layout": entry.root_layout,
        "path": entry.path,
        "uses": {
            "modules": entry.uses_modules,
            "interfaces": entry.uses_interfaces,
            "optional_interfaces": entry.uses_optional_interfaces,
            "active_providers": entry.active_providers,
            "icon_packs": entry.uses_icon_packs,
            "i18n_packs": entry.uses_i18n_packs,
            "theme_packs": entry.uses_theme_packs,
            "font_packs": entry.uses_font_packs,
            "keybinds": entry.keybind_actions,
            "native_binaries": entry.native_binaries.iter().map(|binary| serde_json::json!({
                "name": binary.name,
                "optional": binary.optional,
                "available": binary.available,
            })).collect::<Vec<_>>(),
            "capabilities": entry.capabilities,
            "optional_capabilities": entry.optional_capabilities,
        },
        "provides": {
            "interfaces": entry.provides_interfaces.iter().zip(&entry.provides_interface_labels)
                .map(|(interface, label)| serde_json::json!({ "interface": interface, "label": label }))
                .collect::<Vec<_>>(),
            "themes": entry.provides_themes.iter().zip(&entry.provides_theme_labels)
                .map(|(id, label)| serde_json::json!({ "id": id, "label": label }))
                .collect::<Vec<_>>(),
            "settings": entry.provides_settings,
            "settings_schema": entry.settings_schema,
            "settings_instances": entry.settings_instances,
            "settings_page": entry.settings_page,
            "i18n": entry.provides_i18n,
            "required_icons": entry.required_icons,
            "optional_icons": entry.optional_icons,
        },
        "diagnostics": entry.diagnostics,
        "health": entry.health,
    })
}
