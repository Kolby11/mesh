use super::super::*;
use mesh_core_elements::HOVER_INTENT_CLOSE_DELAY;
use std::time::Instant;

type Point = (f32, f32);

pub(in crate::shell) struct HoverBridge {
    source: SurfaceId,
    start: Point,
    pub(super) target: SurfaceId,
    pub(super) inside: bool,
}

// A point is in the convex hull of the activation point and the rectangle
// if continuing the ray through that point still intersects the rectangle.
fn in_bridge(start: Point, point: Point, min: Point, max: Point) -> bool {
    let mut near = 1.0_f32;
    let mut far = f32::INFINITY;
    for (a, p, lo, hi) in [
        (start.0, point.0, min.0, max.0),
        (start.1, point.1, min.1, max.1),
    ] {
        if p == a {
            if a < lo || a > hi {
                return point == start;
            }
        } else {
            let t0 = (lo - a) / (p - a);
            let t1 = (hi - a) / (p - a);
            near = near.max(t0.min(t1));
            far = far.min(t0.max(t1));
        }
    }
    near <= far
}

impl Shell {
    pub(in crate::shell) fn forget_hover_bridge(&mut self, id: &str) {
        if self
            .hover_bridge
            .as_ref()
            .is_some_and(|b| b.source == id || b.target == id)
        {
            self.hover_bridge = None;
        }
    }

    pub(super) fn leave_hover_target(&mut self, id: &str) {
        if let Some(bridge) = &mut self.hover_bridge
            && bridge.target == id
        {
            bridge.inside = false;
        }
    }

    pub(super) fn track_hover_bridge(&mut self, id: &str, point: Point, effects: &[CoreRequest]) {
        for effect in effects {
            if let CoreRequest::ShowSurface { surface_id } = effect {
                let target = self.resolve_root_surface_id(surface_id.clone());
                if target != id && self.surfaces.contains_key(&target) {
                    self.cancel_pending_popover_hide(&target);
                    self.hover_bridge = Some(HoverBridge {
                        source: id.to_owned(),
                        start: point,
                        target,
                        inside: false,
                    });
                }
            }
        }
        let Some(bridge) = &mut self.hover_bridge else {
            return;
        };
        bridge.inside = bridge.target == id;
        if bridge.inside || !self.pending_popover_hides.contains_key(&bridge.target) {
            return;
        }
        if let Some(bridge) = &self.hover_bridge
            && self.pointer_in_bridge(bridge, id, point) == Some(true)
            && let Some(deadline) = self.pending_popover_hides.get_mut(&bridge.target)
        {
            *deadline = Instant::now() + HOVER_INTENT_CLOSE_DELAY;
        }
    }

    fn pointer_in_bridge(&self, bridge: &HoverBridge, id: &str, point: Point) -> Option<bool> {
        let engine = &self.presentation_engine;
        let output = engine.active_output_id(id);
        if output != engine.active_output_id(&bridge.source)
            || output != engine.active_output_id(&bridge.target)
        {
            return None;
        }
        let (w, h) = engine.output_logical_size(id)?;
        let origin = |surface: &str| {
            Some(self.layer_origin(surface, self.surfaces.get(surface)?, (w as f32, h as f32)))
        };
        let a = origin(&bridge.source)?;
        let p = if id == bridge.source { a } else { origin(id)? };
        let t = origin(&bridge.target)?;
        let (x, y, width, height) = if let Some(rect) = engine.input_region(&bridge.target) {
            (rect.x, rect.y, rect.width, rect.height)
        } else {
            let (w, h) = engine.surface_size_if_known(&bridge.target)?;
            (0, 0, w, h)
        };
        let left = t.0 + x as f32;
        let top = t.1 + y as f32;
        Some(in_bridge(
            (a.0 + bridge.start.0, a.1 + bridge.start.1),
            (p.0 + point.0, p.1 + point.1),
            (left - 1.0, top - 1.0),
            (left + width as f32 + 1.0, top + height as f32 + 1.0),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_bridge_fans_out_to_both_corners_but_stops_at_the_far_edge() {
        let inside = |point| in_bridge((50., 0.), point, (0., 10.), (100., 60.));
        for point in [(50., 0.), (25., 5.), (75., 5.), (50., 2.), (100., 60.)] {
            assert!(inside(point), "{point:?}");
        }
        for point in [(24., 5.), (76., 5.), (50., -1.), (101., 30.), (50., 61.)] {
            assert!(!inside(point), "{point:?}");
        }
        assert!(in_bridge((0., 0.), (5., 8.), (10., 10.), (20., 20.)));
        assert!(!in_bridge((0., 0.), (5., 11.), (10., 10.), (20., 20.)));
    }
}
