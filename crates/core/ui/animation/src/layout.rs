//! Layout animation: interpolates painted boxes toward a final layout.
//!
//! Layout runs once, at the final state. Each node whose laid-out rect
//! changed paints a rect that moves from its previous on-screen rect to the
//! new one, while hit testing, focus and semantics keep the final layout.
//! Rects are in the same surface coordinates as `WidgetNode::layout`, so each
//! node interpolates its own absolute box and children stay coherent with
//! their parents under one shared timing.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use mesh_core_elements::{LayoutChange, LayoutRect, NodeId};

use crate::easing::{Easing, apply_easing};

/// The timing one layout change animates with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutTiming {
    pub duration: Duration,
    pub delay: Duration,
    pub easing: Easing,
}

impl LayoutTiming {
    pub const fn new(duration: Duration, easing: Easing) -> Self {
        Self {
            duration,
            delay: Duration::ZERO,
            easing,
        }
    }

    fn is_instant(&self) -> bool {
        self.duration.is_zero()
    }
}

#[derive(Debug, Clone, Copy)]
struct GeometryTrack {
    from: LayoutRect,
    to: LayoutRect,
    started_at: Instant,
    timing: LayoutTiming,
}

impl GeometryTrack {
    fn progress(&self, now: Instant) -> f32 {
        let elapsed = now
            .saturating_duration_since(self.started_at)
            .saturating_sub(self.timing.delay);
        if self.timing.duration.is_zero() {
            return 1.0;
        }
        (elapsed.as_secs_f32() / self.timing.duration.as_secs_f32()).clamp(0.0, 1.0)
    }

    fn sample(&self, now: Instant) -> LayoutRect {
        let progress = self.progress(now);
        if progress >= 1.0 {
            return self.to;
        }
        lerp_rect(self.from, self.to, apply_easing(self.timing.easing, progress))
    }

    fn ends_at(&self) -> Instant {
        self.started_at + self.timing.delay + self.timing.duration
    }
}

fn lerp(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

fn lerp_rect(from: LayoutRect, to: LayoutRect, t: f32) -> LayoutRect {
    LayoutRect {
        x: lerp(from.x, to.x, t),
        y: lerp(from.y, to.y, t),
        width: lerp(from.width, to.width, t).max(0.0),
        height: lerp(from.height, to.height, t).max(0.0),
    }
}

/// One node's painted rect for a frame. `rect` is `None` once the node paints
/// its final layout again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeometrySample {
    pub id: NodeId,
    pub rect: Option<LayoutRect>,
}

/// In-flight painted-geometry animations keyed by retained node identity.
#[derive(Debug, Default)]
pub struct LayoutAnimator {
    tracks: HashMap<NodeId, GeometryTrack>,
    /// Nodes whose painted rect was overridden by the last [`Self::sample`]
    /// and must be cleared once their track ends.
    painted: Vec<NodeId>,
}

impl LayoutAnimator {
    pub fn new() -> Self {
        Self::default()
    }

    /// No node is animating or waiting for its override to be cleared.
    pub fn is_idle(&self) -> bool {
        self.tracks.is_empty() && self.painted.is_empty()
    }

    pub fn is_animating(&self) -> bool {
        !self.tracks.is_empty()
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.tracks.contains_key(&id)
    }

    /// The nodes animating now, each with an [`Self::envelope`].
    pub fn animating_ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.tracks.keys().copied()
    }

    /// The union of `id`'s start and end rects while it animates: every rect
    /// it paints on the way lies inside.
    pub fn envelope(&self, id: NodeId) -> Option<LayoutRect> {
        let track = self.tracks.get(&id)?;
        let (from, to) = (track.from, track.to);
        let left = from.x.min(to.x);
        let top = from.y.min(to.y);
        Some(LayoutRect {
            x: left,
            y: top,
            width: (from.x + from.width).max(to.x + to.width) - left,
            height: (from.y + from.height).max(to.y + to.height) - top,
        })
    }

    /// The rect `id` paints at `now`, when it is animating.
    pub fn current(&self, id: NodeId, now: Instant) -> Option<LayoutRect> {
        self.tracks.get(&id).map(|track| track.sample(now))
    }

    /// Start or retarget an animation for each change. A node already in
    /// flight starts from the rect it paints now, so a retarget never jumps.
    pub fn start(&mut self, changes: &[LayoutChange], timing: LayoutTiming, now: Instant) {
        for change in changes {
            let from = self.current(change.id, now).unwrap_or(change.before);
            if timing.is_instant() || from == change.after {
                self.tracks.remove(&change.id);
                continue;
            }
            self.tracks.insert(
                change.id,
                GeometryTrack {
                    from,
                    to: change.after,
                    started_at: now,
                    timing,
                },
            );
        }
    }

    /// Express an in-flight rect in a new surface coordinate system while
    /// preserving its progress and size.
    pub fn translate(&mut self, id: NodeId, (dx, dy): (f32, f32)) {
        if let Some(track) = self.tracks.get_mut(&id) {
            for rect in [&mut track.from, &mut track.to] {
                rect.x += dx;
                rect.y += dy;
            }
        }
    }

    /// Centre an animation's start and end on `centre`, keeping their sizes
    /// and its timing: a node whose final position follows the pointer keeps
    /// resizing in place and stops gliding, so it never lags behind it.
    pub fn recentre(&mut self, id: NodeId, (cx, cy): (f32, f32)) {
        if let Some(track) = self.tracks.get_mut(&id) {
            for rect in [&mut track.from, &mut track.to] {
                rect.x = cx - rect.width / 2.0;
                rect.y = cy - rect.height / 2.0;
            }
        }
    }

    /// Follow a final layout that moved again without an animated change, for
    /// example a compositor resize: the node lands on its new box at once.
    pub fn snap(&mut self, ids: impl IntoIterator<Item = NodeId>) {
        for id in ids {
            self.tracks.remove(&id);
        }
    }

    /// End every animation; the next [`Self::sample`] clears their overrides.
    pub fn snap_all(&mut self) {
        self.tracks.clear();
    }

    /// Forget all state, including overrides still painted. Used when the
    /// tree carrying those overrides is discarded.
    pub fn reset(&mut self) {
        self.tracks.clear();
        self.painted.clear();
    }

    /// The painted rect of every node whose override changes this frame.
    /// Finished tracks yield `None` once and leave the animator.
    pub fn sample(&mut self, now: Instant) -> Vec<GeometrySample> {
        let mut samples = Vec::with_capacity(self.tracks.len() + self.painted.len());
        let mut painted = Vec::with_capacity(self.tracks.len());
        self.tracks.retain(|&id, track| {
            if track.progress(now) >= 1.0 {
                return false;
            }
            samples.push(GeometrySample {
                id,
                rect: Some(track.sample(now)),
            });
            painted.push(id);
            true
        });
        for id in std::mem::take(&mut self.painted) {
            if !self.tracks.contains_key(&id) {
                samples.push(GeometrySample { id, rect: None });
            }
        }
        self.painted = painted;
        samples
    }

    /// When the next frame must be sampled, if any animation is running.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.tracks.values().map(GeometryTrack::ends_at).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, width: f32) -> LayoutRect {
        LayoutRect {
            x,
            y: 0.0,
            width,
            height: 10.0,
        }
    }

    fn change(id: u64, before: LayoutRect, after: LayoutRect) -> LayoutChange {
        LayoutChange {
            id: id,
            before,
            after,
        }
    }

    const LINEAR: LayoutTiming = LayoutTiming::new(Duration::from_millis(100), Easing::Linear);

    #[test]
    fn samples_interpolate_then_clear_the_override() {
        let now = Instant::now();
        let mut animator = LayoutAnimator::new();
        animator.start(&[change(1, rect(0.0, 100.0), rect(20.0, 200.0))], LINEAR, now);
        let mid = animator.sample(now + Duration::from_millis(50));
        assert_eq!(mid.len(), 1);
        assert_eq!(mid[0].rect, Some(rect(10.0, 150.0)));
        let end = animator.sample(now + Duration::from_millis(100));
        assert_eq!(end, vec![GeometrySample { id: 1, rect: None }]);
        assert!(animator.is_idle());
    }

    #[test]
    fn retarget_starts_from_the_painted_rect() {
        let now = Instant::now();
        let mut animator = LayoutAnimator::new();
        animator.start(&[change(1, rect(0.0, 100.0), rect(0.0, 200.0))], LINEAR, now);
        let later = now + Duration::from_millis(50);
        animator.start(&[change(1, rect(0.0, 200.0), rect(0.0, 100.0))], LINEAR, later);
        assert_eq!(animator.current(1, later), Some(rect(0.0, 150.0)));
    }

    #[test]
    fn instant_timing_snaps() {
        let now = Instant::now();
        let mut animator = LayoutAnimator::new();
        animator.start(
            &[change(1, rect(0.0, 100.0), rect(0.0, 200.0))],
            LayoutTiming::new(Duration::ZERO, Easing::Linear),
            now,
        );
        assert!(animator.is_idle());
    }
}
