//! The read methods (docs/spec/11-automation-ipc.md §3).

use super::protocol::{self, RpcError};
use super::tree::{MAX_NODES, Query, SurfaceTree};
use super::{SETTINGS_SECTION, events};
use crate::shell::runtime::module_graph_entry_json;
use crate::shell::types::ComponentRuntime;
use crate::shell::{Shell, resolve_manifest_text};
use mesh_core_wayland::SurfaceRole;
use serde_json::{Value, json};

impl Shell {
    pub(super) fn run_automation_read(
        &mut self,
        connection: u64,
        method: &str,
        params: &Value,
    ) -> Result<Value, RpcError> {
        match method {
            "tree.snapshot" => self.automation_tree_snapshot(params),
            "tree.find" => self.automation_tree_find(params),
            "surfaces.list" => {
                protocol::only(params, &[])?;
                Ok(json!({ "surfaces": self.automation_surfaces() }))
            }
            "settings.get" => self.automation_settings_get(params),
            "modules.graph" => {
                protocol::only(params, &["module"])?;
                self.automation_module_graph(protocol::optional_text(params, "module")?)
            }
            "action.list" => self.automation_action_list(params),
            "subscribe" => self.automation_subscribe(connection, params, true),
            _ => self.automation_subscribe(connection, params, false),
        }
    }

    fn automation_tree_snapshot(&mut self, params: &Value) -> Result<Value, RpcError> {
        protocol::only(params, &["surface", "include_geometry", "compact"])?;
        let geometry = protocol::flag(params, "include_geometry")?;
        let compact = protocol::flag(params, "compact")?;
        let trees = self.automation_trees(protocol::optional_text(params, "surface")?)?;
        let mut budget = MAX_NODES;
        let surfaces: Vec<Value> = trees
            .iter()
            .map(|tree| tree.to_json(geometry, compact, &mut budget))
            .collect();
        Ok(json!({ "surfaces": surfaces, "truncated": budget == 0 }))
    }

    fn automation_tree_find(&mut self, params: &Value) -> Result<Value, RpcError> {
        protocol::only(params, &["query", "include_geometry"])?;
        let query = Query::parse(protocol::text(params, "query")?)?;
        let geometry = protocol::flag(params, "include_geometry")?;
        let mut nodes = Vec::new();
        let mut complete = true;
        for tree in self.automation_trees(None)? {
            if complete && query.matches_surface(&tree.surface, &tree.module) {
                complete = query.collect(&tree, geometry, &mut nodes);
            }
        }
        Ok(json!({ "nodes": nodes, "truncated": !complete }))
    }

    /// The trees of the surfaces on screen, or of those `name` identifies.
    fn automation_trees(&mut self, name: Option<&str>) -> Result<Vec<SurfaceTree>, RpcError> {
        self.remember_masked_fields();
        let indices: Vec<usize> = match name {
            None => (0..self.components.len()).collect(),
            Some(name) => {
                let named = self.automation_surface_indices(name)?;
                if !named.iter().any(|index| self.automation_sees(*index)) {
                    return Err(RpcError::refused(
                        "not_visible",
                        format!("\"{name}\" is not on screen; it has no tree until it is shown"),
                    ));
                }
                named
            }
        };
        Ok(indices
            .into_iter()
            .filter(|index| self.automation_sees(*index))
            .filter_map(|index| self.surface_tree(index))
            .collect())
    }

    /// The active surfaces `name` identifies, by instance id, module id or
    /// alias, with their copies on other outputs.
    pub(super) fn automation_surface_indices(&self, name: &str) -> Result<Vec<usize>, RpcError> {
        let targets = self.resolve_surface_targets(name.to_string());
        let indices: Vec<usize> = (0..self.components.len())
            .filter(|index| {
                let runtime = &self.components[*index];
                targets.contains(&runtime.surface_id)
                    || runtime
                        .output_root
                        .as_ref()
                        .is_some_and(|root| targets.contains(root))
            })
            .collect();
        if indices.is_empty() {
            return Err(RpcError::refused(
                "not_found",
                format!("no active surface is named \"{name}\""),
            ));
        }
        if indices
            .iter()
            .any(|index| self.is_protected_surface(*index))
        {
            return Err(RpcError::refused(
                "protected_surface",
                format!("\"{name}\" is reserved for the user"),
            ));
        }
        Ok(indices)
    }

    fn automation_surfaces(&self) -> Vec<Value> {
        (0..self.components.len())
            .filter(|index| self.components[*index].mounted)
            .map(|index| self.automation_surface_json(index))
            .collect()
    }

    fn automation_surface_json(&self, index: usize) -> Value {
        let runtime = &self.components[index];
        let id = runtime.surface_id.as_str();
        let mut entry = json!({
            "id": id,
            "module": runtime.component.id(),
            "instance": id.split_once('#').map(|(_, instance)| instance),
            "visible": self.surface_is_effectively_visible(id),
            "protected": self.is_protected_surface(index),
        });
        if let Some(output) = &runtime.output {
            entry["output"] = output.clone().into();
        }
        if let Some(surface) = self.surfaces.get(id) {
            entry["role"] = match surface.role {
                SurfaceRole::Layer => "layer",
                SurfaceRole::Window => "window",
                SurfaceRole::Lock => "lock",
            }
            .into();
            entry["layer"] = lowercase(surface.layer.as_ref());
            entry["anchor"] = lowercase(surface.edge.as_ref());
            entry["geometry"] = json!({ "width": surface.width, "height": surface.height });
        }
        entry
    }

    /// Every module in short, or one module's `mesh.debug` graph record
    /// without its setting values: `settings.get` answers those with secrets
    /// withheld.
    fn automation_module_graph(&mut self, module: Option<&str>) -> Result<Value, RpcError> {
        let entries = self.module_graph_entries();
        let Some(module) = module else {
            let modules: Vec<Value> = entries
                .iter()
                .map(|entry| {
                    json!({
                        "module_id": entry.module_id,
                        "kind": entry.kind,
                        "enabled": entry.enabled,
                        "interfaces": entry.provides_interfaces,
                        "active_providers": entry.active_providers,
                        "health": entry.health,
                        "diagnostics": entry.diagnostics,
                    })
                })
                .collect();
            return Ok(json!({ "modules": modules }));
        };
        let mut record = entries
            .iter()
            .find(|entry| entry.module_id == module)
            .map(module_graph_entry_json)
            .ok_or_else(|| {
                RpcError::refused("not_found", format!("\"{module}\" is not installed"))
            })?;
        if let Some(provides) = record["provides"].as_object_mut() {
            provides.remove("settings_values");
            provides.remove("settings_instance_values");
        }
        Ok(json!({ "modules": [record] }))
    }

    fn automation_action_list(&self, params: &Value) -> Result<Value, RpcError> {
        protocol::only(params, &["surface"])?;
        let indices = match protocol::optional_text(params, "surface")? {
            Some(name) => self.automation_surface_indices(name)?,
            None => (0..self.components.len()).collect(),
        };
        let catalog = self.frontend_catalog.snapshot().catalog;
        let locale = self.locale.snapshot();
        let mut actions = Vec::new();
        for index in indices {
            let runtime: &ComponentRuntime = &self.components[index];
            if !runtime.mounted || runtime.output_root.is_some() || self.is_protected_surface(index)
            {
                continue;
            }
            let module = runtime.component.id();
            let declared = catalog
                .module(module)
                .map(|entry| &entry.compiled.manifest.actions);
            for action in runtime.component.module_actions() {
                let declaration = declared.and_then(|declared| declared.get(&action));
                let text = |field: &str, text: &mesh_core_module::LocalizedText| {
                    resolve_manifest_text(&locale, module, field, text).text
                };
                actions.push(json!({
                    "surface": runtime.surface_id,
                    "action": action,
                    "label": declaration
                        .map(|declared| text("mesh.contributes.actions.label", &declared.label)),
                    "description": declaration
                        .and_then(|declared| declared.description.as_ref())
                        .map(|description| {
                            text("mesh.contributes.actions.description", description)
                        }),
                }));
            }
        }
        Ok(json!({ "actions": actions }))
    }

    fn automation_subscribe(
        &mut self,
        connection: u64,
        params: &Value,
        subscribe: bool,
    ) -> Result<Value, RpcError> {
        protocol::only(params, &["channels"])?;
        let wanted = params
            .get("channels")
            .and_then(Value::as_array)
            .ok_or_else(|| RpcError::params("\"channels\" must be a list"))?;
        let mut channels = Vec::new();
        for channel in wanted {
            let channel = channel
                .as_str()
                .filter(|channel| events::is_channel(channel))
                .ok_or_else(|| {
                    RpcError::params(format!(
                        "unknown channel {channel}; known: {}",
                        events::CHANNELS.join(", ")
                    ))
                })?;
            channels.push(channel.to_string());
        }
        let state = self
            .automation
            .connections
            .get_mut(&connection)
            .ok_or_else(RpcError::shutting_down)?;
        if subscribe {
            if state.channels.len() + channels.len() > events::MAX_CHANNELS {
                return Err(RpcError::params("too many channels"));
            }
            state.channels.extend(channels);
        } else {
            for channel in &channels {
                state.channels.remove(channel);
            }
        }
        Ok(json!({ "channels": state.channels }))
    }

    /// Shell preferences a client may see: everything but the grants.
    pub(super) fn readable_shell_settings(&self) -> Value {
        let mut shell = serde_json::to_value(&self.settings).unwrap_or_else(|_| json!({}));
        if let Some(sections) = shell.as_object_mut() {
            sections.remove(SETTINGS_SECTION);
        }
        shell
    }
}

fn lowercase(value: Option<&impl std::fmt::Debug>) -> Value {
    value.map_or(Value::Null, |value| {
        format!("{value:?}").to_ascii_lowercase().into()
    })
}
