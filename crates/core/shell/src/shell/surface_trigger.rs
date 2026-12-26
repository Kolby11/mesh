//! Where on the output a surface was opened from, so that it can grow out of
//! that element and shrink back into it.

use mesh_core_elements::LayoutRect;

use super::{Shell, SurfaceId};

/// The element a surface was opened from.
#[derive(Debug, Clone)]
pub(in crate::shell) struct SurfaceTrigger {
    output: u32,
    output_size: (f32, f32),
    /// Bounds on that output, in logical pixels.
    bounds: LayoutRect,
    motion_key: Option<String>,
}

impl Shell {
    /// Remember what opens `surface_id`. A command that names no element
    /// keeps the last one, so a keyboard shortcut opens the surface from the
    /// button that also opens it. A surface nobody asked for has none.
    pub(in crate::shell) fn note_surface_trigger(
        &mut self,
        surface_id: &str,
        opener: Option<&Option<SurfaceId>>,
    ) {
        let trigger = match opener {
            Some(Some(source)) => self.activated_element(source),
            Some(None) => self.surface_triggers.remove(surface_id),
            None => None,
        };
        match trigger {
            Some(trigger) => {
                self.surface_triggers
                    .insert(surface_id.to_string(), trigger);
            }
            None => {
                self.surface_triggers.remove(surface_id);
            }
        }
        self.place_surface_trigger(surface_id);
    }

    /// Tell a surface where its trigger is, or that it has none it could
    /// reach: another output's, or any for a window, whose position only the
    /// compositor knows.
    pub(in crate::shell) fn place_surface_trigger(&mut self, surface_id: &str) {
        let trigger = self.trigger_in_surface(surface_id);
        if let Some(index) = self.component_index_for_surface(surface_id) {
            let key =
                trigger.and_then(|_| self.surface_triggers.get(surface_id)?.motion_key.as_deref());
            self.components[index].component.set_trigger_motion_key(key);
            self.components[index].component.set_open_trigger(trigger);
        }
    }

    fn activated_element(&mut self, source: &str) -> Option<SurfaceTrigger> {
        let index = self.component_index_for_surface(source)?;
        let bounds = self.components[index].component.activated_bounds()?;
        let output = self.presentation_engine.active_output_id(source)?;
        let (width, height) = self.presentation_engine.output_logical_size(source)?;
        let output_size = (width as f32, height as f32);
        let (x, y) = self.layer_position(source, output_size)?;
        Some(SurfaceTrigger {
            output,
            output_size,
            motion_key: self.components[index]
                .component
                .activated_motion_key()
                .map(str::to_owned),
            bounds: LayoutRect {
                x: bounds.x + x,
                y: bounds.y + y,
                ..bounds
            },
        })
    }

    fn trigger_in_surface(&self, surface_id: &str) -> Option<LayoutRect> {
        let trigger = self.surface_triggers.get(surface_id)?;
        if self
            .presentation_engine
            .active_output_id(surface_id)
            .is_some_and(|output| output != trigger.output)
        {
            return None;
        }
        let (x, y) = self.layer_position(surface_id, trigger.output_size)?;
        Some(LayoutRect {
            x: trigger.bounds.x - x,
            y: trigger.bounds.y - y,
            ..trigger.bounds
        })
    }

    fn layer_position(&self, surface_id: &str, output: (f32, f32)) -> Option<(f32, f32)> {
        let surface = self.surfaces.get(surface_id)?;
        (surface.role == mesh_core_wayland::SurfaceRole::Layer)
            .then(|| self.layer_origin(surface_id, surface, output))
    }
}
