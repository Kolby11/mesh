mod jobs;
use super::profile::PackageRuntimeRollback;
use super::*;
pub(in crate::shell) use jobs::PackageJobs;
use mesh_core_frontend_runtime::catalog::FrontendCatalog;
use mesh_core_module::package::{InstallApproval, ModuleId, PackageOperation, PackageTransaction};
use std::collections::VecDeque;

/// The journal stays open until live activation accepts the candidate.
/// Dropping a late completion rolls back its changes.
pub(super) enum PreparedPackage {
    Install(
        PackageTransaction,
        Box<mesh_core_module::package::InstalledPackage>,
        bool,
    ),
    Uninstall(
        PackageTransaction,
        Box<mesh_core_module::package::UninstalledPackage>,
        String,
    ),
}

impl std::fmt::Debug for PreparedPackage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Install(_, package, _) => f
                .debug_tuple("Install")
                .field(&package.manifest.name)
                .finish(),
            Self::Uninstall(_, _, id) => f.debug_tuple("Uninstall").field(id).finish(),
        }
    }
}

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
        let inputs = self.packages_state_inputs();
        self.packages_state_inputs = Some(inputs);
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
        let mut payload = serde_json::json!({
            "profiles": profiles,
            "active_profile": self.active_profile_id.as_deref().unwrap_or_default(),
            "providers": providers,
            "operations": self.package_jobs.snapshot(),
            "runtime": self.runtime_compatibility_json(inputs.2),
        });
        // `json!` would copy these.
        payload["profile_details"] = profile_details;
        payload["modules"] = serde_json::Value::Array(modules);
        self.broadcast_service_event(ServiceEvent::Updated {
            service: mesh_core_frontend_shell_adapter::PACKAGES_INTERFACE.into(),
            source_module: "@mesh/shell".into(),
            payload,
        })
    }

    fn profile_details(
        &mut self,
        paths: &mesh_core_module::package::ProfilePaths,
        profiles: &[String],
    ) -> serde_json::Value {
        let Some(graph) = self.installed_module_graph.as_ref() else {
            return serde_json::json!({});
        };
        let shared = SettingsStore::load_from(self.settings_store.path()).unwrap_or_default();
        let shell_settings = shared.namespace(mesh_core_config::SHELL_NAMESPACE);
        let mut details = serde_json::Map::new();
        self.profile_summaries
            .refresh(paths, profiles, graph, &shared);
        for id in profiles {
            // Keep broken presets selectable so switching can explain the failure.
            let Some(profile) = self.profile_summaries.get(id) else {
                continue;
            };
            let theme = profile
                .theme
                .as_deref()
                .or_else(|| shell_settings["theme"]["active"].as_str())
                .or(profile.recommended_theme.as_deref());
            let theme = if self.active_profile_id.as_ref() == Some(id) {
                Some(self.theme.active().id.as_str())
            } else {
                theme
            };
            let descriptor = theme.and_then(|id| graph.theme_catalog().get(id));
            details.insert(
                id.clone(),
                serde_json::json!({
                    "composition": profile.composition,
                    "roots": profile.roots,
                    "theme": descriptor.map(|item| item.id.as_str()).or(theme),
                    "theme_label": descriptor.and_then(|item| item.label.as_deref()),
                }),
            );
        }
        serde_json::Value::Object(details)
    }

    /// Republish `mesh.packages` after a graph commit or locale change that
    /// did not publish it itself, such as a hot-reloaded manifest.
    pub(in crate::shell) fn refresh_packages_service_state(
        &mut self,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let inputs = self.packages_state_inputs();
        if self.packages_state_inputs == Some(inputs) && !self.package_jobs.changed() {
            return Ok(VecDeque::new());
        }
        self.sync_packages_service_state()
    }

    /// Graph epoch, locale revision, and the runtime revision of the MESH
    /// binary on disk, which decides each waiting module's remedy.
    fn packages_state_inputs(&mut self) -> (u64, u64, Option<u32>) {
        (
            self.graph_epoch,
            self.locale.revision(),
            self.installed_runtime_revision(),
        )
    }

    pub(in crate::shell) fn apply_install_module(
        &mut self,
        source: &str,
        profile_id: Option<&str>,
        available_only: bool,
        allow_elevated: bool,
        allow_high: bool,
        review_id: Option<String>,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        if source.trim().is_empty() {
            return Err(package_error("module source cannot be empty"));
        }
        if source.starts_with('@') {
            mesh_core_module::package::parse_registry_request(source)?;
            if self.file_watcher_tx.is_none() {
                return Err(package_error("the library needs the shell package worker"));
            }
        }
        let source = source.to_owned();
        let profile_id = profile_id.map(str::to_owned);
        self.stage_package("install", move |path, job| {
            let (mut transaction, staged, _) = jobs::stage_sources(path, &source, job)?;
            if let Some(expected) = review_id {
                let (_, actual) = jobs::reviewed_steps(&transaction, path, &staged)?;
                if expected != actual {
                    return Err("package plan changed; review it again before installing".into());
                }
            }
            job.check()?;
            let installed = transaction
                .install_staged(
                    path,
                    staged,
                    profile_id.as_deref(),
                    available_only,
                    InstallApproval {
                        allow_elevated,
                        allow_high,
                    },
                )
                .map_err(|error| error.to_string())?;
            Ok(PreparedPackage::Install(
                transaction,
                Box::new(installed),
                available_only,
            ))
        })
    }

    fn stage_package(
        &mut self,
        operation: &'static str,
        prepare: impl FnOnce(&std::path::Path, &jobs::Progress) -> Result<PreparedPackage, String>
        + Send
        + 'static,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        self.require_settled_activation()?;
        let path = self.installed_module_graph_path();
        let job = Arc::new(jobs::Progress::new(operation, self.wake_handle.clone()));
        if self.file_watcher_tx.is_none() {
            return self.publish_package(prepare(&path, &job).map_err(package_error)?);
        }
        let worker = Arc::clone(&job);
        self.start_profile_write(super::types::ProfileWriteOperation::Package, move || {
            worker.check()?;
            let result = prepare(&path, &worker)?;
            worker.check()?;
            Ok(super::types::DurableProfileWriteResult::Package(Box::new(
                result,
            )))
        })?;
        self.package_jobs.write = Some(job);
        Ok(VecDeque::new())
    }

    pub(in crate::shell) fn publish_package(
        &mut self,
        change: PreparedPackage,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        self.require_settled_activation()?;
        match change {
            PreparedPackage::Install(transaction, installed, available_only) => {
                self.publish_install(transaction, *installed, available_only)
            }
            PreparedPackage::Uninstall(transaction, removed, module_id) => {
                self.publish_uninstall(transaction, *removed, &module_id)
            }
        }
    }

    fn publish_install(
        &mut self,
        transaction: PackageTransaction,
        installed: mesh_core_module::package::InstalledPackage,
        available_only: bool,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let package_rollback = PackageRuntimeRollback::capture(self);
        let available_only = available_only || installed.bundle.as_ref().is_some_and(|b| b.locked.shell.is_none());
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
        self.rediscover_modules(Some(manifest.name.as_str()));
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

    /// Discover modules again after a package operation. Modules it did not
    /// change keep their lifecycle record: state, errors, health and
    /// quarantine. `installed` starts afresh even at an unchanged version.
    pub(super) fn rediscover_modules(&mut self, installed: Option<&str>) {
        let mut previous = self.modules.clone();
        self.discover_modules();
        previous.retain(|id, module| {
            installed != Some(id.as_str())
                && self.modules.get(id).is_some_and(|current| {
                    current.manifest.package.version == module.manifest.package.version
                })
        });
        if let Some(graph) = self.installed_module_graph.as_ref() {
            self.modules = super::discovery::graph_module_instances(graph, &previous);
        }
    }

    /// Installing and uninstalling replace the live graph and then activate it,
    /// which must not happen under a transition that was prepared against the
    /// graph being replaced.
    fn require_settled_activation(&self) -> Result<(), ShellRunError> {
        if self.graph_reconciliation_blocked() {
            return Err(package_error(
                "another profile, provider or settings change is still being applied; try again when it has finished",
            ));
        }
        Ok(())
    }

    pub(in crate::shell) fn apply_uninstall_module(
        &mut self,
        module_id: &str,
        force: bool,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        ModuleId::parse(module_id).map_err(|error| package_error(error.to_string()))?;
        let module_id = module_id.to_owned();
        self.stage_package("uninstall", move |path, job| {
            let mut transaction = job.begin_package(path, PackageOperation::Uninstall)?;
            let removed = transaction
                .uninstall_package(path, &module_id, force)
                .map_err(|error| error.to_string())?;
            Ok(PreparedPackage::Uninstall(
                transaction,
                Box::new(removed),
                module_id,
            ))
        })
    }

    fn publish_uninstall(
        &mut self,
        transaction: PackageTransaction,
        removed: mesh_core_module::package::UninstalledPackage,
        module_id: &str,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let package_rollback = PackageRuntimeRollback::capture(self);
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
        self.rediscover_modules(None);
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
