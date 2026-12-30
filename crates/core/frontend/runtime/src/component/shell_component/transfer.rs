use super::*;
use mesh_core_frontend_shell_adapter::TransferPoint;
use mesh_core_wayland::{DragIcon, DragSource, DropTarget, Transfer, TransferKind};

fn semantic_icon(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !name.starts_with('.')
}

impl FrontendSurfaceComponent {
    fn transfer_node(
        &self,
        point: TransferPoint<'_>,
        capability: &str,
        matches: impl Fn(&WidgetNode) -> bool,
    ) -> Option<WidgetNode> {
        let child;
        let tree = if let Some((key, padding)) = point.child {
            child = self.child_surface_debug_tree(key, padding)?;
            &child
        } else {
            self.last_tree.as_ref()?
        };
        // Follow the topmost hit path. Looking for a matching handler alone
        // would leak drops through an unrelated overlay to a covered target.
        let path = mesh_core_interaction::find_node_path_at(tree, point.x, point.y)?;
        let keys = path.iter().map(String::as_str).collect();
        let nodes = mesh_core_interaction::find_nodes_by_keys(tree, &keys);
        let mut target = None;
        for key in path.iter().rev() {
            let Some(&(node, (left, top, right, bottom))) = nodes.get(key.as_str()) else {
                continue;
            };
            if node.attributes.flag(Prop::Masked) || node_is_source(node, &["password"]) {
                return None;
            }
            if target.is_none()
                && matches(node)
                && point.x >= left
                && point.y >= top
                && point.x < right
                && point.y < bottom
            {
                target = Some(node);
            }
        }
        let node = target?;
        if let Some(modal) = mesh_core_interaction::active_modal_scope(tree)
            && !mesh_core_interaction::scope_contains(modal, node.mesh_key()?)
        {
            return None;
        }
        let grants = self.effective_capabilities.get(node.module_id()?)?;
        grants
            .granted_ids()
            .any(|id| id == capability)
            .then(|| node.clone())
    }

    pub(super) fn outgoing_transfer(&self, point: TransferPoint<'_>) -> Option<DragSource> {
        if !self.has_drag_source
            || self.active_slider_id.is_some()
            || self.active_scrollbar_drag.is_some()
        {
            return None;
        }
        let node = self.transfer_node(point, "shell.drag.send", |node| {
            node.attributes.contains_key(Prop::DragText)
                || node.attributes.contains_key(Prop::DragUris)
        })?;
        let data = match (
            node.attributes.text(Prop::DragText),
            node.attributes.text(Prop::DragUris),
        ) {
            (Some(text), None) => Transfer::decode(TransferKind::Text, text),
            (None, Some(uris)) => Transfer::decode(TransferKind::Files, uris),
            _ => None,
        }?;
        let color = node.computed_style.color;
        let module_id = node.module_id()?;
        let icon = node
            .attributes
            .text(Prop::DragIcon)
            .filter(|name| semantic_icon(name))
            .map(|name| DragIcon {
                module_id: module_id.to_owned(),
                name: name.to_owned(),
                tint: [color.r, color.g, color.b, color.a],
            });
        Some(DragSource { data, icon })
    }

    pub(super) fn resolve_drop_target(
        &self,
        point: TransferPoint<'_>,
    ) -> Option<(DropTarget, WidgetNode)> {
        let node = self.transfer_node(point, "shell.drag.receive", |node| {
            node.event_handlers.contains_key("drop")
        })?;
        let kind = match node.attributes.text(Prop::DropType)? {
            "text" => TransferKind::Text,
            "files" => TransferKind::Files,
            _ => return None,
        };
        let module = node.module_id()?;
        let handler = node
            .event_handler_calls
            .get("drop")
            .map(|call| &call.handler)
            .or_else(|| node.event_handlers.get("drop"))?;
        let instance = handler
            .instance_key()
            .unwrap_or_else(|| self.root_instance_key());
        let runtimes = self.runtimes.lock().unwrap();
        let receiver = runtimes.get(instance)?;
        if receiver.package_id != module {
            return None;
        }
        let target = DropTarget {
            module: module.to_owned(),
            key: node.mesh_key()?.to_owned(),
            node: node.id,
            generation: receiver.script_ctx.generation,
            kind,
        };
        Some((target, node))
    }

    pub(super) fn deliver_drop(
        &mut self,
        point: TransferPoint<'_>,
        target: &DropTarget,
        data: Transfer,
    ) -> Result<Option<Vec<CoreRequest>>, ComponentError> {
        let Some((current, node)) = self.resolve_drop_target(point) else {
            return Ok(None);
        };
        if &current != target || current.kind != data.kind() {
            return Ok(None);
        }
        let mut event = serde_json::json!({
            "type": "drop",
            "pointer": { "x": point.x, "y": point.y },
            "current": { "key": current.key, "tag": node.tag },
        });
        match data {
            Transfer::Text(text) => event["text"] = text.into(),
            Transfer::Files(uris) => event["uris"] = uris.into(),
        }
        self.last_user_input = Some(mesh_core_scripting::clock::now());
        let requests = self.call_resolved_node_handler(&node, "drop", &[event])?;
        Ok(Some(self.record_frontend_host_effects(requests)))
    }
}

#[test]
fn transfer_preview_accepts_only_semantic_names() {
    assert!(semantic_icon("document-open"));
    for name in [
        "",
        "/tmp/file.png",
        "../icon",
        "blob:icon",
        "file:///icon",
        ".",
    ] {
        assert!(!semantic_icon(name));
    }
}
