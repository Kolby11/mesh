use super::super::{types::IpcActionResponse, *};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct GlobalActions {
    revision: Option<(u64, u64, u64, u64, bool)>,
    targets: BTreeMap<String, (String, String)>,
}

impl GlobalActions {
    pub(super) fn dispatch(
        &mut self,
        shell: &mut Shell,
        pending: &mut VecDeque<SourcedRequest>,
    ) -> Result<(), ShellRunError> {
        if !shell.presentation_engine.supports_global_shortcuts() {
            return Ok(());
        }
        let locked = shell.session_lock.phase().is_held();
        let revision = (
            shell.graph_epoch,
            shell.activation_generation,
            shell.frontend_catalog.snapshot().version,
            shell.locale.revision(),
            locked,
        );
        if self.revision != Some(revision) {
            self.revision = Some(revision);
            let names = self.refresh(shell, locked);
            shell.presentation_engine.replace_global_shortcuts(names);
        }
        for id in shell.presentation_engine.take_global_shortcut_presses() {
            let Some((surface, action)) = self.targets.get(&id) else {
                continue;
            };
            let (response, requests) = shell.apply_ipc_action(surface, action)?;
            if let IpcActionResponse::Refused { reason } = response {
                tracing::warn!(shortcut = id, %reason, "global action refused");
            }
            pending.extend(requests);
        }
        Ok(())
    }

    fn refresh(&mut self, shell: &Shell, locked: bool) -> BTreeMap<String, String> {
        self.targets.clear();
        let mut labels = BTreeMap::new();
        if locked {
            return labels;
        }
        let catalog = shell.frontend_catalog.snapshot().catalog;
        let locale = shell.locale.snapshot();
        let mut unique = BTreeMap::new();
        // A retiring root is still mounted for its exit animation, but the
        // new profile already owns the shortcuts for this generation.
        let retiring = shell
            .profile_handoff
            .as_ref()
            .map_or(&[][..], |handoff| handoff.retiring());
        for (index, runtime) in shell.components.iter().enumerate() {
            if !runtime.mounted
                || runtime.output_root.is_some()
                || runtime.parent.popup_parent_surface.is_some()
                || retiring.contains(&runtime.surface_id)
                || shell.is_protected_surface(index)
            {
                continue;
            }
            let module = runtime.component.id();
            for action in runtime.component.module_actions() {
                let id = format!("{}.{}", runtime.surface_id, action);
                let label = catalog
                    .module(module)
                    .and_then(|entry| entry.compiled.manifest.actions.get(&action))
                    .map(|decl| {
                        resolve_manifest_text(
                            &locale,
                            module,
                            "mesh.contributes.actions.label",
                            &decl.label,
                        )
                        .text
                    })
                    .unwrap_or_else(|| action.clone());
                // Never let registration order resolve an ambiguous short id.
                unique
                    .entry(action.clone())
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(id.clone()));
                self.targets
                    .insert(id.clone(), (runtime.surface_id.clone(), action));
                labels.insert(id, label);
            }
        }
        for (name, qualified) in unique {
            if let Some(id) = qualified {
                self.targets.insert(name.clone(), self.targets[&id].clone());
                labels.insert(name, labels[&id].clone());
            }
        }
        labels
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_frontend_runtime::component::testing::glass::GlassCatalog;

    #[test]
    fn shortcut_names_follow_action_ownership_and_lock_state() {
        let catalog = GlassCatalog::with_extra_modules(&["dynamic-island"]);
        let mut shell = Shell::new();
        shell.presentation_engine =
            mesh_core_presentation::PresentationEngine::testing_with_popup_support(false);
        let mut shortcuts = GlobalActions::default();
        for suffix in ["a", "b"] {
            let instance = format!("@island/dynamic-island#{suffix}");
            shell.register_mounted_component(Box::new(
                catalog.mount_instance("dynamic-island", &instance),
            ));
            let labels = shortcuts.refresh(&shell, false);
            assert_eq!(labels.contains_key("search"), suffix == "a");
            assert!(labels.contains_key(&format!("{instance}.search")));
            assert!(!labels.contains_key("togglePanel"));
        }
        shell.profile_handoff = Some(crate::shell::profile::ProfileHandoff::retiring_only(
            "@island/dynamic-island#a",
        ));
        let names = shortcuts.refresh(&shell, false);
        assert!(!names.contains_key("@island/dynamic-island#a.search"));
        assert_eq!(shortcuts.targets["search"].0, "@island/dynamic-island#b");
        assert!(shortcuts.refresh(&shell, true).is_empty());
        assert!(shortcuts.targets.is_empty());
    }
}
