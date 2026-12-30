//! Crossfade between the frame a surface showed before an appearance change
//! (theme, mode, font family, icon pack) and the frames painted after it.

use super::*;
use mesh_core_animation::{Easing, apply_easing};
use mesh_core_render::CrossfadeSnapshot;
use std::time::{Duration, Instant};

const DURATION_TOKEN: &str = "animation.duration.appearance";
const FALLBACK_DURATION: Duration = Duration::from_millis(180);
/// The longest the old frame stays up while the new one waits for resources.
const RESOURCE_HOLD: Duration = Duration::from_millis(250);

/// A surface's retained pre-change frame and its fade clock.
pub(in crate::shell) struct AppearanceFade {
    snapshot: CrossfadeSnapshot,
    /// When the first frame drew the fade.
    first_drawn: Option<Instant>,
    /// Started by the first frame that draws the fade with every resource it
    /// asked for, so neither a slow rebuild after the change nor an icon
    /// rastered for the new appearance consumes the fade: one that arrived
    /// after it would appear at once on the settled frame.
    clock: Option<(Instant, Duration, Easing)>,
}

impl AppearanceFade {
    #[cfg(test)]
    pub(in crate::shell) fn retained_bytes(&self) -> usize {
        self.snapshot.retained_bytes()
    }

    #[cfg(test)]
    pub(in crate::shell) fn rewind(&mut self, by: Duration) {
        if let Some(first_drawn) = self.first_drawn.as_mut() {
            *first_drawn -= by;
        }
        if let Some((started, _, _)) = self.clock.as_mut() {
            *started -= by;
        }
    }

    #[cfg(test)]
    pub(in crate::shell) fn started(&self) -> bool {
        self.clock.is_some()
    }
}

/// The active theme's appearance-fade duration and the standard curve.
fn fade_timing(theme: &mesh_core_theme::Theme) -> (Duration, Easing) {
    let duration = match theme.resolve_token_value(DURATION_TOKEN) {
        Ok(Some(mesh_core_theme::TokenValue::Number(ms))) => duration_ms(ms as f32),
        Ok(Some(mesh_core_theme::TokenValue::String(raw))) => parse_duration(&raw),
        _ => None,
    }
    .unwrap_or(FALLBACK_DURATION);
    let easing = theme
        .resolve_token_references("var(--animation-curves-bezier-standard)")
        .ok()
        .and_then(|value| mesh_core_component::style::parse_easing(&value))
        .map_or(Easing::EaseOut, Easing::from);
    (duration, easing)
}

fn duration_ms(ms: f32) -> Option<Duration> {
    (ms.is_finite() && ms >= 0.0).then(|| Duration::from_micros((ms * 1000.0).round() as u64))
}

fn parse_duration(raw: &str) -> Option<Duration> {
    let raw = raw.trim();
    if let Some(ms) = raw.strip_suffix("ms") {
        duration_ms(ms.trim().parse().ok()?)
    } else if let Some(seconds) = raw.strip_suffix('s') {
        duration_ms(seconds.trim().parse::<f32>().ok()? * 1000.0)
    } else {
        duration_ms(raw.parse().ok()?)
    }
}

fn captured(target: &mut SurfaceTarget) -> Option<AppearanceFade> {
    if (target.last_surface_config.is_none() && target.popup_config.is_none())
        || !target.pending_present_damage.is_empty()
    {
        return None;
    }
    Some(AppearanceFade {
        snapshot: target.paint_buffer.as_mut()?.crossfade_snapshot()?,
        first_drawn: None,
        clock: None,
    })
}

fn snapshot_offset(
    surface: Option<&SurfaceIntent>,
    popup: Option<&PopupConfig>,
    old: (u32, u32),
    new: (u32, u32),
) -> (i32, i32) {
    if old == new {
        return (0, 0);
    }
    if let Some(popup) = popup {
        // Only the delta matters. Holding the trigger fixed lets the
        // positioner apply its growth direction in physical pixels.
        let (x, y) = popup
            .placement
            .unconstrained_position((old.0 as i32, old.1 as i32));
        let (nx, ny) = popup
            .placement
            .unconstrained_position((new.0 as i32, new.1 as i32));
        return (x - nx, y - ny);
    }
    let (left, top, right, bottom) = surface.map(surface_anchors).unwrap_or_default();
    let shift = |before: u32, after: u32, near, far| match (near, far) {
        (true, false) => 0,
        (false, true) => after as i32 - before as i32,
        _ => (after / 2) as i32 - (before / 2) as i32,
    };
    (
        shift(old.0, new.0, left, right),
        shift(old.1, new.1, top, bottom),
    )
}

impl Shell {
    /// Keep a visible target's last frame before changing appearance.
    /// An outgoing profile pinned to its own theme keeps the instant swap.
    pub(in crate::shell) fn capture_appearance_fades(&mut self) {
        for index in 0..self.components.len() {
            let runtime = &self.components[index];
            if runtime.quarantined
                || runtime.pinned_theme.is_some()
                || !self.surface_is_effectively_visible(&runtime.parent.surface_id)
            {
                continue;
            }
            let parent = &mut self.components[index].parent;
            parent.appearance_fade = captured(parent);
            for child_index in 0..self.components[index].children.len() {
                let child = &self.components[index].children[child_index];
                if child.closing_until.is_some()
                    || child.present_deferred
                    || !self.surface_is_effectively_visible(&child.target.surface_id)
                {
                    continue;
                }
                let child = &mut self.components[index].children[child_index];
                child.target.appearance_fade = captured(&mut child.target);
                child.paint_deferred |= child.target.appearance_fade.is_some();
            }
        }
    }

    /// The mix replaces retained pixels. Repaint in full until the first
    /// clean frame so the last mixed pixels cannot leak into partial damage.
    pub(super) fn draw_appearance_fade(
        &mut self,
        index: usize,
        target: TargetRef,
        width: u32,
        height: u32,
        damage: &mut Vec<DamageRect>,
    ) {
        let Some(mut fade) = self.components[index]
            .target_mut(target)
            .appearance_fade
            .take()
        else {
            return;
        };
        let now = Instant::now();
        let first_drawn = *fade.first_drawn.get_or_insert(now);
        if fade.clock.is_none() {
            let (duration, easing) = fade_timing(self.theme.active());
            let instant = duration.is_zero() || self.settings.motion.reduced;
            let waiting = self.components[index]
                .target_mut(target)
                .resource_paints
                .pending_requests()
                .is_some_and(|pending| pending > 0)
                && now.saturating_duration_since(first_drawn) < RESOURCE_HOLD;
            if instant || !waiting {
                fade.clock = Some((now, duration, easing));
            }
        }
        let progress = match fade.clock {
            None => 0.0,
            Some((_, duration, _)) if duration.is_zero() || self.settings.motion.reduced => 1.0,
            Some((started, duration, _)) => {
                now.saturating_duration_since(started).as_secs_f32() / duration.as_secs_f32()
            }
        };
        let easing = fade.clock.map_or(Easing::Linear, |(_, _, easing)| easing);
        let full = DamageRect {
            x: 0,
            y: 0,
            width: width.max(1),
            height: height.max(1),
        };
        if progress >= 1.0 {
            // The component painted this frame in full; present all of it so
            // no mixed pixels outside its own damage stay on screen.
            *damage = vec![full];
            // The old frame pinned the previous theme's rasters and images.
            self.schedule_heap_reclaim();
            return;
        }
        let opacity = 1.0 - apply_easing(easing, progress);
        let runtime = &mut self.components[index];
        let slot = runtime.target_mut(target);
        let Some(canvas) = slot.paint_buffer.as_mut() else {
            return;
        };
        let offset = snapshot_offset(
            self.surfaces.get(slot.surface_id.as_str()),
            slot.popup_config.as_ref(),
            fade.snapshot.size(),
            (canvas.width(), canvas.height()),
        );
        if !canvas.draw_crossfade_at(&fade.snapshot, opacity, offset) {
            return;
        }
        *damage = vec![full];
        slot.appearance_fade = Some(fade);
        match target {
            TargetRef::Parent => {
                runtime.component.buffer_overlaid();
                runtime.component.request_paint();
            }
            TargetRef::Child(child_index) => {
                let child = &mut runtime.children[child_index];
                child.paint_deferred = true;
                child.last_paint_generation = None;
                runtime
                    .component
                    .request_resource_paint(Some(&child.node_key));
            }
        }
    }

    /// Bytes held by running appearance fades.
    #[cfg(test)]
    pub(in crate::shell) fn appearance_fade_bytes(&self) -> usize {
        self.components
            .iter()
            .flat_map(|runtime| runtime.targets())
            .filter_map(|target| target.appearance_fade.as_ref())
            .map(AppearanceFade::retained_bytes)
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_changes_keep_the_pinned_edge_or_popup_trigger_stationary() {
        use mesh_core_wayland::Edge;
        let mut layer = SurfaceIntent {
            edge: Some(Edge::Bottom),
            height: 38,
            ..Default::default()
        };
        assert_eq!(
            snapshot_offset(Some(&layer), None, (320, 40), (360, 38)),
            (20, -2)
        );
        layer.edge = Some(Edge::Right);
        assert_eq!(
            snapshot_offset(Some(&layer), None, (72, 81), (60, 120)),
            (-12, 0)
        );
        layer.center = true;
        assert_eq!(
            snapshot_offset(Some(&layer), None, (72, 81), (60, 120)),
            (-12, 20)
        );

        let mut popup = PopupConfig {
            parent_surface_id: "bar".into(),
            placement: PopupPlacement {
                gravity: PopupGravity::TopLeft,
                ..Default::default()
            },
            padding: SurfacePadding::default(),
            input_passthrough: false,
            grab: false,
            grab_identity: None,
        };
        assert_eq!(
            snapshot_offset(None, Some(&popup), (100, 50), (82, 72)),
            (-18, 22)
        );
        popup.placement.gravity = PopupGravity::Bottom;
        assert_eq!(
            snapshot_offset(None, Some(&popup), (100, 50), (82, 72)),
            (-9, 0)
        );
    }

    #[test]
    fn durations_parse_numbers_and_units() {
        assert_eq!(parse_duration("180"), Some(Duration::from_millis(180)));
        assert_eq!(parse_duration("90ms"), Some(Duration::from_millis(90)));
        assert_eq!(parse_duration("0.2s"), Some(Duration::from_millis(200)));
        assert_eq!(parse_duration("0"), Some(Duration::ZERO));
        assert_eq!(parse_duration("-1"), None);
        assert_eq!(parse_duration("fast"), None);
    }
}
