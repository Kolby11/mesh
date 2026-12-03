use std::collections::HashMap;

use super::Shell;

pub(super) const INTERFACE: &str = "mesh.surface-geometry";

#[derive(Debug, Default, PartialEq)]
pub(super) struct LayerOrigins {
    outputs: HashMap<String, HashMap<String, Option<(i32, i32)>>>,
}

impl LayerOrigins {
    pub(super) fn from_snapshot(state: &serde_json::Value) -> Self {
        let mut result = Self::default();
        if state["available"].as_bool() != Some(true) {
            return result;
        }
        let Some(surfaces) = state["surfaces"].as_array() else {
            return result;
        };
        for surface in surfaces {
            let integer = |key: &str| {
                let v = surface[key].as_f64()?;
                (v.fract() == 0.0 && v >= i32::MIN as f64 && v <= i32::MAX as f64)
                    .then_some(v as i32)
            };
            if integer("pid").and_then(|v| u32::try_from(v).ok()) != Some(std::process::id()) {
                continue;
            }
            let (Some(output), Some(namespace)) =
                (surface["output"].as_str(), surface["namespace"].as_str())
            else {
                continue;
            };
            let origin = integer("x").zip(integer("y")).filter(|_| {
                integer("width").is_some_and(|v| v > 0) && integer("height").is_some_and(|v| v > 0)
            });
            // Two live surfaces can share a namespace. Neither origin identifies
            // our Wayland object uniquely in that case.
            result
                .outputs
                .entry(output.to_owned())
                .or_default()
                .entry(namespace.to_owned())
                .and_modify(|previous| *previous = None)
                .or_insert(origin);
        }
        result
    }

    fn lookup(&self, output: &str, namespace: &str) -> Option<(f32, f32)> {
        let (x, y) = (*self.outputs.get(output)?.get(namespace)?)?;
        Some((x as f32, y as f32))
    }
}

impl Shell {
    pub(in crate::shell) fn request_layer_geometry_refresh(&mut self) {
        if !self.backend_runtimes.contains_key(INTERFACE) {
            return;
        }
        let Some(grants) = self.installed_module_graph.as_ref().and_then(|graph| {
            graph
                .capability_catalog()
                .capability_set(["service.surface-geometry.read"])
                .ok()
        }) else {
            return;
        };
        self.dispatch_service_command(
            INTERFACE,
            "refresh",
            &serde_json::json!({}),
            "@mesh/shell",
            &grants,
        );
    }

    pub(in crate::shell) fn reported_layer_origin(&self, surface_id: &str) -> Option<(f32, f32)> {
        let snapshot = self.latest_service_state.get(INTERFACE)?;
        let origins = snapshot.layer_origins.as_ref()?;
        let origin = self
            .presentation_engine
            .with_layer_placement_identity(surface_id, |output, namespace| {
                origins.lookup(output, namespace)
            })?;
        self.backend_provider_is_active_at_identity(
            INTERFACE,
            &snapshot.provider_id,
            snapshot.identity,
        )
        .then_some(origin)
    }
}
