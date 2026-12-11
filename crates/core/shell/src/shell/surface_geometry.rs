use std::collections::HashMap;

use super::Shell;

pub(super) const INTERFACE: &str = "mesh.surface-geometry";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::shell) struct LayerBox {
    pub(in crate::shell) x: i32,
    pub(in crate::shell) y: i32,
    pub(in crate::shell) width: i32,
    pub(in crate::shell) height: i32,
    /// Layer-shell level (0 background to 3 overlay) and position within it,
    /// back to front; `None` when the provider did not report both.
    pub(in crate::shell) depth: Option<(u8, i32)>,
}

impl LayerBox {
    fn intersects(self, other: Self) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }

    fn contains(self, other: Self) -> bool {
        self.x <= other.x
            && self.y <= other.y
            && self.x + self.width >= other.x + other.width
            && self.y + self.height >= other.y + other.height
    }
}

#[derive(Debug, PartialEq)]
struct LayerRow {
    namespace: String,
    own: bool,
    bounds: LayerBox,
}

#[derive(Debug, Default, PartialEq)]
pub(in crate::shell) struct LayerOrigins {
    outputs: HashMap<String, HashMap<String, Option<LayerBox>>>,
    rows: HashMap<String, Vec<LayerRow>>,
    pub(in crate::shell) compositor_refraction: bool,
}

impl LayerOrigins {
    pub(super) fn from_snapshot(state: &serde_json::Value) -> Self {
        let mut result = Self::default();
        if state["available"].as_bool() != Some(true) {
            return result;
        }
        result.compositor_refraction = state["compositor_refraction"].as_bool() == Some(true);
        let Some(surfaces) = state["surfaces"].as_array() else {
            return result;
        };
        for surface in surfaces {
            let integer = |key: &str| {
                let v = surface[key].as_f64()?;
                (v.fract() == 0.0 && v >= i32::MIN as f64 && v <= i32::MAX as f64)
                    .then_some(v as i32)
            };
            let (Some(output), Some(namespace)) =
                (surface["output"].as_str(), surface["namespace"].as_str())
            else {
                continue;
            };
            let bounds = (|| {
                let (width, height) = (integer("width")?, integer("height")?);
                (width > 0 && height > 0).then_some(LayerBox {
                    x: integer("x")?,
                    y: integer("y")?,
                    width,
                    height,
                    depth: match surface["layer"].as_str() {
                        Some("background") => Some(0),
                        Some("bottom") => Some(1),
                        Some("top") => Some(2),
                        Some("overlay") => Some(3),
                        _ => None,
                    }
                    .zip(integer("stack")),
                })
            })();
            let own = integer("pid").and_then(|v| u32::try_from(v).ok()) == Some(std::process::id());
            if let Some(bounds) = bounds {
                result.rows.entry(output.to_owned()).or_default().push(LayerRow {
                    namespace: namespace.to_owned(),
                    own,
                    bounds,
                });
            }
            if !own {
                continue;
            }
            // Two live surfaces can share a namespace. Neither origin identifies
            // our Wayland object uniquely in that case.
            result
                .outputs
                .entry(output.to_owned())
                .or_default()
                .entry(namespace.to_owned())
                .and_modify(|previous| *previous = None)
                .or_insert(bounds);
        }
        result
    }

    fn lookup(&self, output: &str, namespace: &str) -> Option<LayerBox> {
        *self.outputs.get(output)?.get(namespace)?
    }

    /// The namespace of the frontmost layer behind `pane` among those under
    /// the windows, when it is ours and covers the pane; anything it hides is
    /// irrelevant. A layer of unknown depth there makes the answer `None`.
    pub(in crate::shell) fn visible_layer_beneath(
        &self,
        output: &str,
        pane: LayerBox,
    ) -> Option<&str> {
        let pane_depth = pane.depth?;
        let mut front: Option<(&LayerRow, (u8, i32))> = None;
        for row in self.rows.get(output)? {
            if !row.bounds.intersects(pane) {
                continue;
            }
            let depth = row.bounds.depth?;
            if depth.0 < 2 && depth < pane_depth && front.is_none_or(|(_, best)| depth > best) {
                front = Some((row, depth));
            }
        }
        front
            .filter(|(row, _)| row.own && row.bounds.contains(pane))
            .map(|(row, _)| row.namespace.as_str())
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

    pub(in crate::shell) fn compositor_draws_glass(&self) -> bool {
        self.latest_service_state
            .get(INTERFACE)
            .is_some_and(|snapshot| {
                snapshot
                    .layer_origins
                    .as_ref()
                    .is_some_and(|layers| layers.compositor_refraction)
                    && self.backend_provider_is_active_at_identity(
                        INTERFACE,
                        &snapshot.provider_id,
                        snapshot.identity,
                    )
            })
    }

    pub(in crate::shell) fn reported_layer_origin(&self, surface_id: &str) -> Option<(f32, f32)> {
        let (_, bounds) = self.reported_layer_bounds(surface_id)?;
        Some((bounds.x as f32, bounds.y as f32))
    }

    pub(in crate::shell) fn reported_layer_bounds(
        &self,
        surface_id: &str,
    ) -> Option<(&LayerOrigins, LayerBox)> {
        let snapshot = self.latest_service_state.get(INTERFACE)?;
        let origins = snapshot.layer_origins.as_deref()?;
        let bounds = self
            .presentation_engine
            .with_layer_placement_identity(surface_id, |output, namespace| {
                origins.lookup(output, namespace)
            })?;
        self.backend_provider_is_active_at_identity(
            INTERFACE,
            &snapshot.provider_id,
            snapshot.identity,
        )
        .then_some((origins, bounds))
    }
}
