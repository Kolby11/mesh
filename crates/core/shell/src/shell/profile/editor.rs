use super::*;
use crate::shell::types::{
    DurableProfileWriteResult, IpcProfileSwitchResponseSender, ProfileWriteOperation,
};
use mesh_core_module::package::{PackageOperation, PackageOwner};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Default)]
pub(in crate::shell) struct Editor {
    profile: String,
    generation: String,
    preview: Option<ShellProfile>,
    undo: VecDeque<ShellProfile>,
    redo: VecDeque<ShellProfile>,
    pending: Option<Transition>,
}

#[derive(Debug)]
pub(in crate::shell) struct PreparedEdit {
    transition: Transition,
    journal: Option<PackageTransaction>,
}

#[derive(Debug)]
struct Transition {
    id: String,
    action: Action,
    before: ShellProfile,
    after: ShellProfile,
    generation: String,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Action {
    Apply,
    Preview,
    Confirm,
    Cancel,
    Undo,
    Redo,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    profile_id: String,
    expected_generation: String,
    action: Action,
    edits: Option<Vec<Edit>>,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Edit {
    Root {
        instance: String,
        active: bool,
        anchor: Option<String>,
    },
    Duplicate {
        source: String,
        instance: String,
    },
    Replace {
        source: String,
        instance: String,
    },
    Slot {
        root_instance: String,
        slot: String,
        nodes: Option<Value>,
    },
    Prop {
        instance: String,
        name: String,
        value: Option<Value>,
    },
    Stylesheet {
        css: String,
        #[serde(default)]
        append: bool,
    },
}

fn invalid(message: impl Into<String>) -> ShellRunError {
    ShellRunError::Package(message.into())
}

impl Editor {
    pub(in crate::shell) fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    pub(super) fn candidate(&self, id: &str) -> Option<ShellProfile> {
        self.pending
            .as_ref()
            .filter(|t| t.id == id)
            .map(|t| t.after.clone())
    }

    pub(in crate::shell) fn visible(&self, id: &str) -> Option<&ShellProfile> {
        if self.profile != id {
            return None;
        }
        self.preview.as_ref()
    }

    pub(super) fn matches_preview_base(&self, id: &str, profile: &ShellProfile) -> bool {
        self.visible(id).is_some()
            && profile_generation(profile).is_ok_and(|generation| generation == self.generation)
    }

    pub(super) fn rejected(&mut self, id: &str) {
        if self.pending.as_ref().is_some_and(|t| t.id == id) {
            self.pending = None;
        }
    }

    pub(super) fn availability(&self, id: &str, generation: &str) -> (bool, bool) {
        let current = self.profile == id && self.generation == generation && !self.previewing();
        (
            current && !self.undo.is_empty(),
            current && !self.redo.is_empty(),
        )
    }

    pub(super) fn activated(&mut self, id: &str, authoring: Option<&Value>) {
        // A normal profile activation supersedes a draft. Never replay history
        // over another writer's profile, including a same-id hot reload.
        let Some(t) = self
            .pending
            .take()
            .filter(|t| t.id == id && serde_json::to_value(&t.after).ok().as_ref() == authoring)
        else {
            *self = Self::default();
            return;
        };
        if self.profile != t.id
            || profile_generation(&t.before).ok().as_ref() != Some(&self.generation)
        {
            self.undo.clear();
            self.redo.clear();
        }
        self.profile = t.id;
        self.preview = None;
        match t.action {
            Action::Preview => {
                self.generation = profile_generation(&t.before).unwrap_or_default();
                self.preview = Some(t.after);
                return;
            }
            Action::Cancel => {}
            Action::Undo => {
                self.undo.pop_back();
                self.redo.push_back(t.before);
            }
            Action::Redo => {
                self.redo.pop_back();
                self.undo.push_back(t.before);
            }
            Action::Apply | Action::Confirm => {
                self.redo.clear();
                self.undo.push_back(t.before);
                while self.undo.len() > 24 {
                    self.undo.pop_front();
                }
            }
        }
        self.generation = t.generation;
    }
}

impl Shell {
    pub(in crate::shell) fn composition_edit_request(
        &mut self,
        payload: &Value,
        call_id: u64,
    ) -> Value {
        let (ack, receiver) = tokio::sync::oneshot::channel();
        match self.start_composition_edit(payload, Some(ack)) {
            Ok(requests) => {
                self.enqueue_effects(requests);
                self.pending_profile_switch_calls.push((
                    call_id,
                    payload["profile_id"].as_str().unwrap_or_default().into(),
                    receiver,
                ));
                json!({"ok":true, "queued":true, "status":"queued"})
            }
            Err(error) => json!({"ok":false, "status":"refused", "error":error.to_string()}),
        }
    }

    pub(in crate::shell) fn start_composition_edit(
        &mut self,
        payload: &Value,
        ack: Option<crate::shell::types::IpcProfileSwitchResponseSender>,
    ) -> Result<VecDeque<SourcedRequest>, ShellRunError> {
        let Request {
            profile_id,
            expected_generation,
            action,
            edits,
        } = serde_json::from_value(payload.clone())
            .map_err(|e| invalid(format!("invalid composition edit: {e}")))?;
        if self.graph_reconciliation_blocked() || self.pending_graph_load.is_some() {
            return Err(invalid("activation already in progress"));
        }
        if self.active_profile_id.as_deref() != Some(&profile_id) {
            return Err(invalid("only the active profile can be edited live"));
        }
        let graph_path = self.installed_module_graph_path();
        let paths = ProfilePaths::from_root_graph(&graph_path)?;
        if paths.active_profile_id()?.as_deref() != Some(&profile_id) {
            return Err(invalid("active profile changed"));
        }
        let before = paths.load(&profile_id)?;
        let base = profile_generation(&before)?;
        let editor = &self.composition_editor;
        let draft = editor.visible(&profile_id);
        let visible = draft.unwrap_or(&before);
        if expected_generation != profile_generation(visible)?
            || (draft.is_some() && base != editor.generation && action != Action::Cancel)
        {
            return Err(invalid("composition_generation_conflict"));
        }
        let edits = edits.unwrap_or_default();
        let editing = matches!(action, Action::Apply | Action::Preview);
        if editing == edits.is_empty() || edits.len() > 128 {
            return Err(invalid(
                "apply and preview require 1 to 128 edits, other actions take none",
            ));
        }
        let (undo, redo) = editor.availability(&profile_id, &base);
        let mut after = match action {
            Action::Preview | Action::Apply => visible.clone(),
            Action::Confirm => draft.ok_or_else(|| invalid("no active preview"))?.clone(),
            Action::Cancel if draft.is_some() => before.clone(),
            Action::Undo if undo => editor.undo.back().unwrap().clone(),
            Action::Redo if redo => editor.redo.back().unwrap().clone(),
            _ => return Err(invalid("composition action unavailable")),
        };
        after.revision = before.revision;
        let mut props = Vec::new();
        if editing {
            let graph = self
                .installed_module_graph
                .as_ref()
                .ok_or_else(|| invalid("no installed graph"))?;
            apply_edits(
                &mut after,
                graph,
                edits,
                &mut props,
                &self.settings_store.shell().theme.stylesheet,
            )?;
        }
        after.validate()?;
        let candidate = self.load_profile_graph_candidate(&graph_path, &after)?;
        let catalog = FrontendCatalog::from_modules_reusing(
            &super::super::discovery::graph_module_instances(&candidate, &self.modules),
            Some(&candidate),
            Some(&self.frontend_catalog.snapshot().catalog),
        )?;
        let effective = super::super::discovery::resolve_profile(&after, &candidate)?;
        for (id, root) in &effective.roots {
            if root.is_active() && catalog.module(&root.module).is_none() {
                return Err(invalid(format!("unavailable root {id}")));
            }
        }

        for (instance, name, value) in props {
            let root = effective
                .roots
                .get(&instance)
                .filter(|r| r.is_active())
                .ok_or_else(|| invalid("missing prop target"))?;
            let prop = catalog
                .module(&root.module)
                .and_then(|entry| entry.compiled.component.props.as_ref())
                .and_then(|block| block.props.iter().find(|p| p.name == name && p.expose))
                .ok_or_else(|| invalid(format!("unknown or private prop {name}")))?;
            let normalized = value
                .as_ref()
                .map(|value| {
                    let parsed = mesh_core_component::json_to_prop_value_ref(value)
                        .map_err(|e| invalid(e.to_string()))?;
                    let checked = mesh_core_component::normalize_prop_value(prop, parsed)
                        .map_err(|e| invalid(e.to_string()))?;
                    Ok::<_, ShellRunError>(mesh_core_component::prop_value_to_json(&checked))
                })
                .transpose()?;
            let namespace = after.settings.entry(root.module.clone()).or_default();
            update_module_prop_override(namespace, Some(&instance), &name, normalized);
        }
        after.validate()?;
        // Reuse the activation journal so a failed mount, provider failure or
        // superseded transition restores both the file and the previous graph.
        let persistent = !matches!(action, Action::Preview | Action::Cancel);
        let id = profile_id.clone();
        let prepare = move || -> Result<PreparedEdit, ShellRunError> {
            let mut journal = None;
            if persistent {
                let mut tx = PackageTransaction::begin(
                    graph_path
                        .parent()
                        .ok_or_else(|| invalid("missing config directory"))?,
                    PackageOwner::Shell,
                    PackageOperation::Update,
                )?;
                if profile_generation(&paths.load(&id)?)? != base
                    || paths.active_profile_id()?.as_deref() != Some(&id)
                {
                    return Err(invalid("composition_generation_conflict"));
                }
                after = tx.save_profile_if_revision(&paths, &id, &after, before.revision)?;
                journal = Some(tx);
            }
            Ok(PreparedEdit {
                transition: Transition {
                    id,
                    action,
                    before,
                    generation: profile_generation(&after)?,
                    after,
                },
                journal,
            })
        };
        if persistent && self.file_watcher_tx.is_some() {
            self.start_profile_write(
                ProfileWriteOperation::Composition { profile_id, ack },
                move || {
                    prepare()
                        .map(|edit| DurableProfileWriteResult::Composition(Box::new(edit)))
                        .map_err(|error| error.to_string())
                },
            )?;
            return Ok(VecDeque::new());
        }
        Ok(self.activate_edit(prepare()?, ack))
    }

    pub(in crate::shell) fn finish_composition_write(
        &mut self,
        id: String,
        ack: Option<IpcProfileSwitchResponseSender>,
        result: Result<DurableProfileWriteResult, String>,
    ) -> VecDeque<SourcedRequest> {
        let reason = match result {
            Ok(DurableProfileWriteResult::Composition(edit)) => {
                return self.activate_edit(*edit, ack);
            }
            Ok(_) => "missing composition transaction".to_owned(),
            Err(error) => error,
        };
        self.reject_profile_switch_with_ack(&id, reason, ack);
        VecDeque::new()
    }

    fn activate_edit(
        &mut self,
        edit: PreparedEdit,
        ack: Option<IpcProfileSwitchResponseSender>,
    ) -> VecDeque<SourcedRequest> {
        let id = edit.transition.id.clone();
        self.composition_editor.pending = Some(edit.transition);
        self.begin_profile_activation_with_package_transaction_and_ack(
            &id,
            None,
            edit.journal,
            None,
            ack,
        )
    }
}

fn apply_edits(
    profile: &mut ShellProfile,
    graph: &InstalledModuleGraph,
    edits: Vec<Edit>,
    props: &mut Vec<(String, String, Option<Value>)>,
    current_stylesheet: &str,
) -> Result<(), ShellRunError> {
    let mut slots = Vec::new();
    for edit in edits {
        match edit {
            Edit::Root {
                instance,
                active,
                anchor,
            } => {
                apply_root_changes(
                    profile,
                    graph,
                    vec![RootEdit {
                        instance,
                        active,
                        anchor,
                    }],
                )?;
            }
            Edit::Duplicate {
                ref source,
                ref instance,
            }
            | Edit::Replace {
                ref source,
                ref instance,
            } => {
                let effective = super::super::discovery::resolve_profile(profile, graph)?;
                let original = effective
                    .roots
                    .get(source)
                    .filter(|r| r.is_active())
                    .ok_or_else(|| invalid("missing active source"))?;
                if effective.roots.contains_key(instance) || profile.roots.contains_key(instance) {
                    return Err(invalid("destination instance already exists"));
                }
                let duplicate = matches!(edit, Edit::Duplicate { .. });
                let same_module = instance
                    .rsplit_once('#')
                    .is_some_and(|(m, _)| m == original.module);
                if duplicate && !same_module {
                    return Err(invalid("duplicate must keep its module"));
                }
                let mut changes = vec![RootEdit {
                    instance: instance.clone(),
                    active: true,
                    anchor: original.surface.as_ref().and_then(|s| s.anchor.clone()),
                }];
                if !duplicate {
                    changes.push(RootEdit {
                        instance: source.clone(),
                        active: false,
                        anchor: None,
                    });
                }
                apply_root_changes(profile, graph, changes)?;
                if same_module {
                    if let Some(nodes) = effective.node_slots.get(source) {
                        profile.node_slots.insert(instance.clone(), nodes.clone());
                    }
                    if let Some(values) = effective
                        .settings
                        .get(&original.module)
                        .and_then(|s| s["props"]["instances"].get(source))
                        .and_then(Value::as_object)
                    {
                        let namespace =
                            profile.settings.entry(original.module.clone()).or_default();
                        for (name, value) in values {
                            update_module_prop_override(
                                namespace,
                                Some(instance),
                                name,
                                Some(value.clone()),
                            );
                        }
                    }
                }
            }
            Edit::Slot {
                root_instance,
                slot,
                nodes,
            } => slots.push((root_instance, slot, nodes)),
            Edit::Prop {
                instance,
                name,
                value,
            } => props.push((instance, name, value)),
            Edit::Stylesheet { css, append } => {
                let shell = profile.settings.entry("shell".into()).or_default();
                if (!shell.is_null() && !shell.is_object())
                    || (!shell["theme"].is_null() && !shell["theme"].is_object())
                {
                    return Err(invalid("invalid shell theme settings"));
                }
                let css = if append {
                    let current = shell["theme"]["stylesheet"]
                        .as_str()
                        .unwrap_or(current_stylesheet);
                    format!("{current}\n{css}")
                } else {
                    css
                };
                mesh_core_theme::parts::parse_user_stylesheet(&css).map_err(invalid)?;
                shell["theme"]["stylesheet"] = Value::String(css);
            }
        }
    }
    if !slots.is_empty() {
        apply_slot_changes(profile, slots)?;
    }
    Ok(())
}
