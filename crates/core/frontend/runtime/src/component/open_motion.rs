//! Opening a surface out of the element that opened it, and closing it back
//! into that element.
//!
//! The panel is scaled about its trigger on top of whatever its own styles
//! say, so every module gets the motion without authoring it and its layout,
//! focus and semantics are final from the first frame. `open-origin: none`
//! opts a surface or popover out.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use mesh_core_animation::{Easing, easing::apply_easing};
use mesh_core_elements::style::{Display, OpenOrigin};
use mesh_core_elements::{LayoutRect, NodeId, OpenMotion, WidgetNode};
use mesh_core_interaction::{find_focusable_at, find_node_bounds_by_key, find_node_by_key};
use mesh_core_theme::Theme;

use super::layout_animation::theme_layout_timing;
use super::rendering::{lifecycle_node_by_id_mut, lifecycle_node_mut};
use super::{ComponentDirtyFlags, FrontendSurfaceComponent};

/// Leaving takes this share of the time arriving does.
const CLOSE_SHARE: f32 = 0.6;
/// Smallest and largest part of its size a panel starts from. A panel hardly
/// larger than its trigger still visibly grows.
const START_SCALE: std::ops::RangeInclusive<f32> = 0.1..=0.6;
/// The most one frame advances a panel. The first frames of a surface are its
/// slowest; counted in full, they would skip the part next to the trigger.
const LONGEST_STEP: Duration = Duration::from_millis(24);
/// Share of the way out of the trigger at which the panel is fully opaque.
const OPAQUE_AT: f32 = 0.4;
/// Share of the surface a box must span on both axes to be a backdrop that
/// holds the panel, rather than the panel.
const BACKDROP_SHARE: f32 = 0.9;

/// One panel on its way between its trigger (0) and its place (1).
#[derive(Debug, Clone, Copy)]
struct Track {
    from: f32,
    to: f32,
    /// The previous frame's time, unset until the first frame that may
    /// advance the panel.
    last_frame: Option<Instant>,
    elapsed: Duration,
    progress: f32,
}

impl Track {
    fn opening() -> Self {
        Self {
            from: 0.0,
            to: 1.0,
            last_frame: None,
            elapsed: Duration::ZERO,
            progress: 0.0,
        }
    }

    fn head_for(&mut self, to: f32) {
        if self.to != to {
            self.from = self.progress;
            self.to = to;
            self.elapsed = Duration::ZERO;
        }
    }

    /// Whether the panel rests in its place.
    fn at_rest(&self) -> bool {
        self.to == 1.0 && self.progress >= 1.0
    }

    fn arrived(&self) -> bool {
        self.progress == self.to
    }

    fn advance(&mut self, now: Instant, duration: Duration, easing: Easing) {
        let since_last = self
            .last_frame
            .replace(now)
            .map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        self.elapsed += since_last.min(LONGEST_STEP);
        let length = duration.as_secs_f32()
            * (self.to - self.from).abs()
            * if self.to < self.from { CLOSE_SHARE } else { 1.0 };
        let elapsed = self.elapsed.as_secs_f32();
        self.progress = if length <= 0.0 || elapsed >= length {
            self.to
        } else {
            self.from + (self.to - self.from) * apply_easing(easing, elapsed / length)
        };
    }
}

/// The trigger of a child popover, in the popover's own box.
#[derive(Debug, Clone, Copy)]
struct ChildMotion {
    track: Track,
    trigger: LayoutRect,
}

#[derive(Debug, Default)]
pub(super) struct OpenMotions {
    /// Bounds of the element the user last pressed or activated by key, in
    /// this surface's coordinates.
    activated: Option<LayoutRect>,
    pub(super) activated_key: Option<String>,
    pub(super) trigger_key: Option<String>,
    shared: HashMap<String, SharedBox>,
    transfers: HashMap<NodeId, ChildMotion>,
    /// What opened this surface, in its coordinates.
    trigger: Option<LayoutRect>,
    surface: Option<Track>,
    children: HashMap<String, ChildMotion>,
    /// Nodes that carry a pose from the previous frame.
    posed: HashSet<NodeId>,
}

impl OpenMotions {
    /// Whether a panel is on its way and needs another frame.
    pub(super) fn moving(&self) -> bool {
        !self.transfers.is_empty()
            || self.surface_moving()
            || self.children.values().any(|child| !child.track.arrived())
    }

    pub(super) fn needs_motion_keys(&self, layout_changed: bool) -> bool {
        (layout_changed && !self.shared.is_empty())
            || (self.surface.is_some() && self.trigger_key.is_some() && self.shared.is_empty())
    }

    pub(super) fn surface_moving(&self) -> bool {
        self.surface.is_some_and(|track| !track.arrived())
    }

    pub(super) fn child_moving(&self, node_key: &str) -> bool {
        self.children
            .get(node_key)
            .is_some_and(|child| !child.track.arrived())
    }

    pub(super) fn activated(&self) -> Option<LayoutRect> {
        self.activated
    }

    pub(super) fn moving_child_keys(&self) -> impl Iterator<Item = &str> {
        self.children
            .iter()
            .filter(|(_, child)| !child.track.at_rest())
            .map(|(key, _)| key.as_str())
    }

    pub(super) fn surface_hidden(&mut self) {
        self.surface = None;
        self.trigger = None;
        self.trigger_key = None;
        self.shared.clear();
        self.transfers.clear();
        self.children.clear();
    }
}

#[derive(Debug, Clone, Copy)]
struct SharedBox {
    id: NodeId,
    rect: LayoutRect,
}

fn motion_key(node: &WidgetNode) -> Option<&str> {
    node.attributes
        .get_by_name("data-motion-key")
        .map(String::as_str)
        .filter(|key| !key.is_empty() && key.len() <= 128)
}

// Only one visible destination is meaningful. Nested matches would apply
// the ancestor's transform twice, so the outermost participant owns its tree.
fn shared_boxes(tree: &WidgetNode) -> HashMap<String, SharedBox> {
    fn visit(node: &WidgetNode, found: &mut HashMap<String, Option<SharedBox>>) {
        if node.computed_style.display == Display::None || node.placed_popup().is_some() {
            return;
        }
        if let Some(key) = motion_key(node)
            && !hidden(node)
        {
            found
                .entry(key.to_owned())
                .and_modify(|entry| *entry = None)
                .or_insert(Some(SharedBox {
                    id: node.id,
                    rect: node.layout,
                }));
            return;
        }
        for child in &node.children {
            visit(child, found);
        }
    }
    let mut found = HashMap::new();
    visit(tree, &mut found);
    found
        .into_iter()
        .filter_map(|(key, value)| Some((key, value?)))
        .collect()
}

fn center(rect: LayoutRect) -> (f32, f32) {
    (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

/// The size a panel starts from, so that it is about as large as `trigger`.
fn start_scale(trigger: LayoutRect, panel: (f32, f32)) -> f32 {
    (trigger.width / panel.0.max(1.0))
        .max(trigger.height / panel.1.max(1.0))
        .clamp(*START_SCALE.start(), *START_SCALE.end())
}

fn opacity_at(progress: f32) -> f32 {
    (progress / OPAQUE_AT).clamp(0.0, 1.0)
}

fn root_opens_from_trigger(tree: &WidgetNode) -> bool {
    let root = if tree.tag == "surface" {
        tree.children.first()
    } else {
        Some(tree)
    };
    root.is_none_or(|root| root.computed_style.open_origin == OpenOrigin::Trigger)
}

fn hidden(node: &WidgetNode) -> bool {
    node.computed_style.display == Display::None
        || node.layout.width <= 0.0
        || node.layout.height <= 0.0
}

/// What moves when a surface opens.
#[derive(Debug, Default)]
struct Panels {
    /// Boxes that grow, with their untransformed bounds in the surface.
    grow: Vec<(NodeId, LayoutRect)>,
    /// Backdrops behind them, which fade where they are.
    fade: Vec<NodeId>,
}

impl Panels {
    /// The panels of a surface: its root, or the boxes inside the root when
    /// that spans the output only to place them and to catch clicks beside
    /// them.
    fn of(tree: &WidgetNode, fills_output: bool) -> Self {
        let mut panels = Self::default();
        let roots = if tree.tag == "surface" {
            tree.children.iter().collect::<Vec<_>>()
        } else {
            vec![tree]
        };
        for root in roots {
            panels.collect(root, fills_output.then_some((tree.layout.width, tree.layout.height)));
        }
        panels
    }

    fn collect(&mut self, node: &WidgetNode, output: Option<(f32, f32)>) {
        if hidden(node) || node.is_promoted_popover() || node.is_promoted_window() {
            return;
        }
        let backdrop = output.is_some_and(|(width, height)| {
            node.layout.width >= width * BACKDROP_SHARE
                && node.layout.height >= height * BACKDROP_SHARE
        });
        if !backdrop {
            self.grow.push((node.id, node.layout));
            return;
        }
        let paints = node.computed_style.background_color.a > 0
            || !matches!(
                node.computed_style.background_paint,
                mesh_core_elements::style::BackgroundPaint::None
            );
        if node.children.is_empty() || paints {
            self.fade.push(node.id);
        }
        for child in &node.children {
            self.collect(child, output);
        }
    }

    fn bounds(&self) -> Option<LayoutRect> {
        self.grow.iter().map(|(_, rect)| *rect).reduce(|a, b| {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            LayoutRect {
                x,
                y,
                width: (a.x + a.width).max(b.x + b.width) - x,
                height: (a.y + a.height).max(b.y + b.height) - y,
            }
        })
    }
}

impl FrontendSurfaceComponent {
    /// Remember what the user pressed or activated, for a surface it opens.
    pub(super) fn note_activated_element(&mut self, tree: &WidgetNode, at: Option<(f32, f32)>) {
        let key = match at {
            Some((x, y)) => find_focusable_at(tree, x, y),
            None => self.focused_key.clone(),
        };
        self.open_motions.activated_key = key
            .as_deref()
            .and_then(|key| find_node_by_key(tree, key))
            .and_then(|node| {
                let key = motion_key(node)?;
                (self.open_motions.shared.get(key)?.id == node.id).then(|| key.to_owned())
            });
        let bounds = key.and_then(|key| find_node_bounds_by_key(tree, &key, 0.0, 0.0));
        let mut rect = match (bounds, at) {
            (Some((left, top, right, bottom)), _) => LayoutRect {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            },
            (None, Some((x, y))) => LayoutRect {
                x,
                y,
                width: 1.0,
                height: 1.0,
            },
            (None, None) => {
                self.open_motions.activated = None;
                return;
            }
        };
        // Input of a promoted popover is in the coordinates of its place in
        // the retained tree; the popup is elsewhere on the surface.
        if let Some(placed) = tree.placed_popup() {
            rect.x += placed.position.0 as f32 - tree.layout.x;
            rect.y += placed.position.1 as f32 - tree.layout.y;
        }
        self.open_motions.activated = Some(rect);
    }

    pub(super) fn set_surface_open_trigger(&mut self, trigger: Option<LayoutRect>) {
        self.open_motions.trigger = trigger;
        if trigger.is_none() && self.open_motions.surface.take().is_some() {
            self.invalidate_interaction_restyle();
        }
    }

    fn surface_opens_from_trigger(&self) -> bool {
        !self.motion_policy.reduced_motion
            && !self.popup_promoted
            && !self.profile_exiting
            && self.open_motions.trigger.is_some()
            && self
                .last_tree
                .as_ref()
                .is_none_or(root_opens_from_trigger)
    }

    /// The surface starts to open, or turns back from closing.
    pub(super) fn open_surface_from_trigger(&mut self) {
        if !self.surface_opens_from_trigger() {
            return;
        }
        if let Some(track) = &mut self.open_motions.surface {
            track.head_for(1.0);
        } else {
            self.open_motions.surface = Some(Track::opening());
        }
    }

    pub(super) fn close_surface_into_trigger(&mut self) {
        if !self.surface_opens_from_trigger() {
            return;
        }
        self.open_motions
            .surface
            .get_or_insert(Track {
                progress: 1.0,
                from: 1.0,
                ..Track::opening()
            })
            .head_for(0.0);
    }

    fn popover_opens_from_trigger(&self, node_key: &str) -> bool {
        !self.motion_policy.reduced_motion
            && self
                .last_tree
                .as_ref()
                .and_then(|tree| find_node_by_key(tree, node_key))
                .is_some_and(|node| node.computed_style.open_origin == OpenOrigin::Trigger)
    }

    pub(super) fn open_popover_from_trigger(&mut self, node_key: &str, trigger: LayoutRect) {
        if self.popover_opens_from_trigger(node_key) {
            self.open_motions.children.insert(
                node_key.to_owned(),
                ChildMotion {
                    track: Track::opening(),
                    trigger,
                },
            );
        }
    }

    /// Point each popover at its trigger while it closes and at its place
    /// while it is open, and forget those that are gone.
    pub(super) fn retarget_popover_motions(&mut self) {
        let Some(tree) = self.last_tree.as_ref() else {
            return;
        };
        let closing = &self.closing_child_keys;
        self.open_motions.children.retain(|key, child| {
            if closing.contains(key) {
                child.track.head_for(0.0);
                return true;
            }
            child.track.head_for(1.0);
            find_node_by_key(tree, key).is_some_and(WidgetNode::is_popover_open)
        });
    }

    fn open_motion_timing(&self, theme: &Theme) -> (Duration, Easing) {
        let timing = theme_layout_timing(theme, "var(--animation-duration-long)");
        (timing.duration, timing.easing)
    }

    /// Longest time closing into a trigger can take, in milliseconds.
    pub(super) fn close_into_trigger_ms(&self) -> u64 {
        let (duration, _) = self.open_motion_timing(&self.active_theme.borrow());
        if duration.is_zero() {
            return 0;
        }
        // Frames slower than `LONGEST_STEP` stretch the motion.
        (duration.mul_f32(CLOSE_SHARE).as_millis() as u64).saturating_add(150)
    }

    pub(super) fn surface_closes_into_trigger_ms(&self) -> u64 {
        if self.surface_opens_from_trigger() {
            self.close_into_trigger_ms()
        } else {
            0
        }
    }

    pub(super) fn popover_closes_into_trigger_ms(&self, node_key: &str) -> u64 {
        if self.open_motions.children.contains_key(node_key)
            && self.popover_opens_from_trigger(node_key)
        {
            self.close_into_trigger_ms()
        } else {
            0
        }
    }

    /// Match across structural replacements only. Stable nodes already have
    /// layout tracks. The source of a reversal is the last painted pose.
    pub(super) fn reconcile_motion_keys(&mut self, tree: &WidgetNode) {
        let motions = &mut self.open_motions;
        let next = shared_boxes(tree);
        let previous = std::mem::replace(&mut motions.shared, next);
        if self.motion_policy.reduced_motion || motions.surface.is_some() {
            motions.transfers.clear();
            return;
        }
        let mut running = std::mem::take(&mut motions.transfers);
        for (key, destination) in &motions.shared {
            let Some(source) = previous.get(key) else {
                continue;
            };
            let old = running.remove(&source.id);
            if source.id == destination.id {
                if let Some(track) = old {
                    motions.transfers.insert(source.id, track);
                }
                continue;
            }
            let start = old.map_or(source.rect, |old| {
                let pose = OpenMotion::between(old.trigger, source.rect, old.track.progress);
                let (dx, dy) = pose.offset();
                LayoutRect {
                    x: source.rect.x + dx,
                    y: source.rect.y + dy,
                    width: source.rect.width * pose.scale(),
                    height: source.rect.height * pose.scale_y(),
                }
            });
            if start != destination.rect {
                motions.transfers.insert(
                    destination.id,
                    ChildMotion {
                        trigger: start,
                        track: Track::opening(),
                    },
                );
            }
        }
    }

    /// Write this frame's poses onto the laid-out `tree`. Returns the nodes
    /// whose pose changed.
    pub(super) fn advance_open_motions(
        &mut self,
        tree: &mut WidgetNode,
        theme: &Theme,
        now: Instant,
    ) -> Vec<NodeId> {
        if self.motion_policy.reduced_motion {
            self.open_motions.surface = None;
            self.open_motions.children.clear();
            self.open_motions.transfers.clear();
        }
        let resting = self.open_motions.transfers.is_empty()
            && self.open_motions.surface.is_none()
            && self.open_motions.children.values().all(|child| child.track.at_rest());
        if resting && self.open_motions.posed.is_empty() {
            return Vec::new();
        }
        let (duration, easing) = self.open_motion_timing(theme);
        let mut poses: Vec<(NodeId, OpenMotion)> = Vec::new();
        let mut motions = std::mem::take(&mut self.open_motions);
        // A surface shown for the first time had no tree to ask before.
        if motions.surface.is_some() && !root_opens_from_trigger(tree) {
            motions.surface = None;
        }

        if let (Some(track), Some(trigger)) = (&mut motions.surface, motions.trigger)
            && self.visible
        {
            track.advance(now, duration, easing);
            let target = motions
                .trigger_key
                .as_ref()
                .and_then(|key| motions.shared.get(key));
            if let Some(target) = target {
                poses.push((
                    target.id,
                    OpenMotion::between(trigger, target.rect, track.progress),
                ));
            } else {
                let panels = Panels::of(tree, self.surface_fills_output);
                if let Some(bounds) = panels.bounds() {
                    let start = start_scale(trigger, (bounds.width, bounds.height));
                    let scale = start + (1.0 - start) * track.progress;
                    let opacity = opacity_at(track.progress);
                    // A surface as large as its panel cannot paint outside it.
                    let (mut x, mut y) = center(trigger);
                    let (width, height) = (tree.layout.width, tree.layout.height);
                    x = x.clamp(0.0, width.max(0.0));
                    y = y.clamp(0.0, height.max(0.0));
                    poses.extend(panels.grow.iter().map(|(id, rect)| {
                        (*id, OpenMotion::new((x - rect.x, y - rect.y), scale, opacity))
                    }));
                    poses.extend(
                        panels
                            .fade
                            .iter()
                            .map(|id| (*id, OpenMotion::new((0.0, 0.0), 1.0, track.progress))),
                    );
                }
            }
        }
        if motions.surface.is_some_and(|track| track.at_rest()) {
            motions.surface = None;
            poses.clear();
        }

        motions.transfers.retain(|id, transfer| {
            transfer.track.advance(now, duration, easing);
            if transfer.track.at_rest() {
                return false;
            }
            let Some(node) = lifecycle_node_by_id_mut(tree, self.last_frame_snapshot.as_ref(), *id)
            else {
                return false;
            };
            if hidden(node) {
                return false;
            }
            poses.push((
                *id,
                OpenMotion::between(
                    transfer.trigger,
                    node.paint_layout(),
                    transfer.track.progress,
                ),
            ));
            true
        });
        for (key, child) in &mut motions.children {
            if child.track.at_rest() {
                continue;
            }
            let Some(node) = lifecycle_node_mut(tree, self.last_frame_snapshot.as_ref(), key)
            else {
                continue;
            };
            // An entering popover has no popup yet.
            if !self.entering_child_keys.contains(key) {
                child.track.advance(now, duration, easing);
            }
            if child.track.at_rest() {
                continue;
            }
            let (width, height) = (node.layout.width, node.layout.height);
            let (x, y) = center(child.trigger);
            let origin = (x.clamp(0.0, width.max(0.0)), y.clamp(0.0, height.max(0.0)));
            let start = start_scale(child.trigger, (width, height));
            poses.push((
                node.id,
                OpenMotion::new(
                    origin,
                    start + (1.0 - start) * child.track.progress,
                    opacity_at(child.track.progress),
                ),
            ));
        }

        let mut changed = Vec::new();
        let posed: HashSet<NodeId> = poses.iter().map(|(id, _)| *id).collect();
        for id in motions.posed.difference(&posed) {
            if let Some(node) =
                lifecycle_node_by_id_mut(tree, self.last_frame_snapshot.as_ref(), *id)
                && node.open_motion().is_some()
            {
                node.set_open_motion(None);
                changed.push(*id);
            }
        }
        for (id, pose) in poses {
            if let Some(node) =
                lifecycle_node_by_id_mut(tree, self.last_frame_snapshot.as_ref(), id)
                && node.open_motion() != Some(pose)
            {
                node.set_open_motion(Some(pose));
                changed.push(id);
            }
        }
        motions.posed = posed;
        self.open_motions = motions;
        if self.open_motions.moving() {
            self.invalidate_animation_style_path(ComponentDirtyFlags::VISUAL_REPAINT);
        }
        changed
    }
}
