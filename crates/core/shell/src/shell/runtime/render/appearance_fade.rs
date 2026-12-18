//! Crossfade between the frame a surface showed before an appearance change
//! (theme, mode, font family, icon pack) and the frames painted after it.

use super::*;
use mesh_core_animation::{Easing, apply_easing};
use mesh_core_render::CrossfadeSnapshot;
use std::time::{Duration, Instant};

const DURATION_TOKEN: &str = "animation.duration.appearance";
const FALLBACK_DURATION: Duration = Duration::from_millis(180);

/// A surface's retained pre-change frame and its fade clock.
pub(in crate::shell) struct AppearanceFade {
    snapshot: CrossfadeSnapshot,
    /// Started by the first frame that draws the fade, so a slow rebuild
    /// after the change does not consume the fade.
    clock: Option<(Instant, Duration, Easing)>,
}

impl AppearanceFade {
    #[cfg(test)]
    pub(in crate::shell) fn retained_bytes(&self) -> usize {
        self.snapshot.retained_bytes()
    }

    #[cfg(test)]
    pub(in crate::shell) fn rewind(&mut self, by: Duration) {
        if let Some((started, _, _)) = self.clock.as_mut() {
            *started -= by;
        }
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

impl Shell {
    /// Keep every visible, presented parent surface's current frame so the
    /// frames after an appearance change fade from it. Surfaces an outgoing
    /// profile pins to its own theme keep the instant swap. A fade already
    /// running is replaced by the frame it shows now.
    pub(in crate::shell) fn capture_appearance_fades(&mut self) {
        for index in 0..self.components.len() {
            let runtime = &self.components[index];
            if runtime.quarantined
                || runtime.pinned_theme.is_some()
                || runtime.parent.last_surface_config.is_none()
                || !self.surface_is_effectively_visible(&runtime.parent.surface_id)
            {
                continue;
            }
            let parent = &mut self.components[index].parent;
            parent.appearance_fade = parent
                .paint_buffer
                .as_mut()
                .and_then(|canvas| canvas.crossfade_snapshot())
                .map(|snapshot| AppearanceFade {
                    snapshot,
                    clock: None,
                });
        }
    }

    /// Mix the parent target's retained pre-change frame into the frame just
    /// painted and widen `damage` to the whole surface. While the fade runs,
    /// every frame repaints in full, because the mix overwrote retained
    /// pixels; the frame after it ends is the clean new frame.
    pub(super) fn draw_appearance_fade(
        &mut self,
        index: usize,
        target: TargetRef,
        width: u32,
        height: u32,
        damage: &mut Vec<DamageRect>,
    ) {
        if !matches!(target, TargetRef::Parent) {
            return;
        }
        let Some(mut fade) = self.components[index].parent.appearance_fade.take() else {
            return;
        };
        let now = Instant::now();
        let (started, duration, easing) = *fade.clock.get_or_insert_with(|| {
            let (duration, easing) = fade_timing(self.theme.active());
            (now, duration, easing)
        });
        let progress = if duration.is_zero() {
            1.0
        } else {
            now.saturating_duration_since(started).as_secs_f32() / duration.as_secs_f32()
        };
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
        let drawn = runtime
            .parent
            .paint_buffer
            .as_mut()
            .is_some_and(|canvas| canvas.draw_crossfade(&fade.snapshot, opacity));
        if !drawn {
            return;
        }
        *damage = vec![full];
        runtime.component.buffer_overlaid();
        runtime.component.request_paint();
        runtime.parent.appearance_fade = Some(fade);
    }

    /// Bytes held by running appearance fades.
    #[cfg(test)]
    pub(in crate::shell) fn appearance_fade_bytes(&self) -> usize {
        self.components
            .iter()
            .filter_map(|runtime| runtime.parent.appearance_fade.as_ref())
            .map(AppearanceFade::retained_bytes)
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
