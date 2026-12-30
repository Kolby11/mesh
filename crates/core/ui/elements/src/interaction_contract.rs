//! Cross-consumer visibility, target eligibility, and node geometry.
//!
//! The widget tree is consumed by several independent crates. Keeping these
//! decisions beside [`WidgetNode`] prevents input, paint, and semantics from
//! quietly growing different interpretations of the same node.

use crate::layout::LayoutRect;
use crate::prop::Prop;
use crate::ShapeGeometry;
use crate::style::{CornerShape, CornerShapes, Corners, Display, Transform2D, Visibility};
use crate::tree::{NodeState, WidgetNode};

/// How long hover intent keeps a popover open after the pointer leaves its
/// trigger or its popup, so crossing the gap between them (or returning to
/// the trigger) does not close it under the cursor. One value serves the
/// shell's surface popovers and `<popover open-on="hover">` disclosures.
pub const HOVER_INTENT_CLOSE_DELAY: std::time::Duration = std::time::Duration::from_millis(400);

/// A two-dimensional affine transform in surface coordinates.
///
/// Points are represented as column vectors: `x' = m11*x + m21*y + tx` and
/// `y' = m12*x + m22*y + ty`. Keeping the matrix here lets every consumer use
/// the same composition and inverse instead of approximating transforms with
/// independent offsets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AffineTransform {
    pub m11: f32,
    pub m12: f32,
    pub m21: f32,
    pub m22: f32,
    pub tx: f32,
    pub ty: f32,
}

impl AffineTransform {
    pub const IDENTITY: Self = Self {
        m11: 1.0,
        m12: 0.0,
        m21: 0.0,
        m22: 1.0,
        tx: 0.0,
        ty: 0.0,
    };

    pub const fn translation(tx: f32, ty: f32) -> Self {
        Self {
            tx,
            ty,
            ..Self::IDENTITY
        }
    }

    pub const fn scale(sx: f32, sy: f32) -> Self {
        Self {
            m11: sx,
            m22: sy,
            ..Self::IDENTITY
        }
    }

    pub fn rotation(radians: f32) -> Self {
        let (sin, cos) = radians.sin_cos();
        Self {
            m11: cos,
            m12: sin,
            m21: -sin,
            m22: cos,
            ..Self::IDENTITY
        }
    }

    /// CSS `skew(ax, ay)`: `x' = x + tan(ax)*y`, `y' = tan(ay)*x + y`.
    pub fn skew(ax: f32, ay: f32) -> Self {
        Self {
            m12: ay.tan(),
            m21: ax.tan(),
            ..Self::IDENTITY
        }
    }

    /// Compose `local` after this transform.
    pub fn then(self, local: Self) -> Self {
        Self {
            m11: self.m11 * local.m11 + self.m21 * local.m12,
            m12: self.m12 * local.m11 + self.m22 * local.m12,
            m21: self.m11 * local.m21 + self.m21 * local.m22,
            m22: self.m12 * local.m21 + self.m22 * local.m22,
            tx: self.m11 * local.tx + self.m21 * local.ty + self.tx,
            ty: self.m12 * local.tx + self.m22 * local.ty + self.ty,
        }
    }

    pub fn transform_point(self, x: f32, y: f32) -> (f32, f32) {
        (
            self.m11 * x + self.m21 * y + self.tx,
            self.m12 * x + self.m22 * y + self.ty,
        )
    }

    pub fn transform_vector(self, x: f32, y: f32) -> (f32, f32) {
        (self.m11 * x + self.m21 * y, self.m12 * x + self.m22 * y)
    }

    fn determinant(self) -> f32 {
        self.m11 * self.m22 - self.m21 * self.m12
    }

    fn is_invertible(self) -> bool {
        let determinant = self.determinant();
        determinant.is_finite() && determinant.abs() > f32::EPSILON
    }

    pub fn inverse(self) -> Option<Self> {
        if !self.is_invertible() {
            return None;
        }
        let determinant = self.determinant();
        let inverse = 1.0 / determinant;
        Some(Self {
            m11: self.m22 * inverse,
            m12: -self.m12 * inverse,
            m21: -self.m21 * inverse,
            m22: self.m11 * inverse,
            tx: (self.m21 * self.ty - self.m22 * self.tx) * inverse,
            ty: (self.m12 * self.tx - self.m11 * self.ty) * inverse,
        })
    }

    /// Transform an axis-aligned local rectangle and return its surface AABB.
    pub fn transform_rect(self, rect: LayoutRect) -> LayoutRect {
        let points = self.transform_rect_corners(rect);
        let (mut min_x, mut max_x) = (points[0].0, points[0].0);
        let (mut min_y, mut max_y) = (points[0].1, points[0].1);
        for (x, y) in points.into_iter().skip(1) {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        LayoutRect {
            x: min_x,
            y: min_y,
            width: (max_x - min_x).max(0.0),
            height: (max_y - min_y).max(0.0),
        }
    }

    pub fn transform_rect_corners(self, rect: LayoutRect) -> [(f32, f32); 4] {
        [
            self.transform_point(rect.x, rect.y),
            self.transform_point(rect.x + rect.width, rect.y),
            self.transform_point(rect.x + rect.width, rect.y + rect.height),
            self.transform_point(rect.x, rect.y + rect.height),
        ]
    }
}

impl Default for AffineTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// One transformed overflow clip. Bounds are used by paint culling while
/// point membership uses the inverse matrix, so rotated clips do not become
/// larger hit regions merely because their AABB is larger.
#[derive(Debug, Clone, PartialEq)]
pub struct AffineClip {
    pub transform: AffineTransform,
    pub rect: LayoutRect,
    pub radii: Corners,
    pub shapes: CornerShapes,
    pub mask: Option<AffineClipMask>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AffineClipMask {
    Empty,
    Shape(ShapeGeometry),
}

impl AffineClip {
    pub fn bounds(&self) -> LayoutRect {
        self.transform.transform_rect(self.rect)
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.transform
            .inverse()
            .map(|inverse| {
                let (local_x, local_y) = inverse.transform_point(x, y);
                let inside = local_x >= self.rect.x
                    && local_x < self.rect.x + self.rect.width
                    && local_y >= self.rect.y
                    && local_y < self.rect.y + self.rect.height;
                if !inside {
                    return false;
                }
                match &self.mask {
                    Some(AffineClipMask::Empty) => return false,
                    Some(AffineClipMask::Shape(shape)) if !shape.contains_fill(local_x, local_y) => {
                        return false;
                    }
                    _ => {}
                }
                let r =
                    crate::style::normalize_corners(self.rect.width, self.rect.height, self.radii);
                let x = local_x - self.rect.x;
                let y = local_y - self.rect.y;
                let shapes = self.shapes;
                for (dx, dy, radius, shape) in [
                    (x, y, r.top_left, shapes.top_left),
                    (self.rect.width - x, y, r.top_right, shapes.top_right),
                    (
                        self.rect.width - x,
                        self.rect.height - y,
                        r.bottom_right,
                        shapes.bottom_right,
                    ),
                    (x, self.rect.height - y, r.bottom_left, shapes.bottom_left),
                ] {
                    if dx >= radius || dy >= radius {
                        continue;
                    }
                    // A round corner leaves the area outside its arc; a scoop
                    // removes the quarter disc centred on the corner point.
                    let outside = match shape {
                        CornerShape::Scoop => dx.powi(2) + dy.powi(2) < radius.powi(2),
                        _ => (dx - radius).powi(2) + (dy - radius).powi(2) > radius.powi(2),
                    };
                    if outside {
                        return false;
                    }
                }
                true
            })
            .unwrap_or(false)
    }

    pub fn intersects_rect(&self, transform: AffineTransform, rect: LayoutRect) -> bool {
        if matches!(self.mask, Some(AffineClipMask::Empty)) {
            return false;
        }
        convex_polygons_intersect(
            &self.transform.transform_rect_corners(self.rect),
            &transform.transform_rect_corners(rect),
        )
    }
}

#[derive(Debug, Clone, Default)]
pub struct AffineClipStack {
    // Shared so descending through a non-clipping node costs a refcount bump
    // rather than a copy of every ancestor clip.
    clips: std::sync::Arc<[AffineClip]>,
}

impl AffineClipStack {
    pub fn is_empty(&self) -> bool {
        self.clips.is_empty()
    }

    pub fn push(&self, clip: AffineClip) -> Self {
        Self {
            clips: self.clips.iter().cloned().chain([clip]).collect(),
        }
    }

    /// The clips in the order of [`Self::as_slice`], without copying them.
    pub fn shared(&self) -> std::sync::Arc<[AffineClip]> {
        std::sync::Arc::clone(&self.clips)
    }

    /// Return the ordered transformed clips accumulated from the surface root.
    /// Consumers that rasterize or serialize the shared geometry can use the
    /// same clip stack without reconstructing it from axis-aligned bounds.
    pub fn as_slice(&self) -> &[AffineClip] {
        &self.clips
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.clips.iter().all(|clip| clip.contains(x, y))
    }

    pub fn intersects_rect(&self, transform: AffineTransform, rect: LayoutRect) -> bool {
        self.clips
            .iter()
            .all(|clip| clip.intersects_rect(transform, rect))
    }

    pub fn bounds(&self) -> Option<LayoutRect> {
        let mut bounds = None;
        for clip in self.clips.iter() {
            bounds = intersect_layout_rect(bounds, clip.bounds());
            if bounds.is_none() {
                return None;
            }
        }
        bounds
    }
}

fn convex_polygons_intersect(left: &[(f32, f32); 4], right: &[(f32, f32); 4]) -> bool {
    if left.iter().any(|(x, y)| !x.is_finite() || !y.is_finite())
        || right.iter().any(|(x, y)| !x.is_finite() || !y.is_finite())
    {
        return false;
    }

    for polygon in [left, right] {
        for index in 0..polygon.len() {
            let (x1, y1) = polygon[index];
            let (x2, y2) = polygon[(index + 1) % polygon.len()];
            let axis = (y1 - y2, x2 - x1);
            let axis_length = axis.0 * axis.0 + axis.1 * axis.1;
            if axis_length <= f32::EPSILON {
                continue;
            }
            let (left_min, left_max) = project_polygon(left, axis);
            let (right_min, right_max) = project_polygon(right, axis);
            if left_max <= right_min || right_max <= left_min {
                return false;
            }
        }
    }
    true
}

fn project_polygon(polygon: &[(f32, f32); 4], axis: (f32, f32)) -> (f32, f32) {
    let first = polygon[0].0 * axis.0 + polygon[0].1 * axis.1;
    polygon
        .iter()
        .skip(1)
        .fold((first, first), |(min, max), point| {
            let projection = point.0 * axis.0 + point.1 * axis.1;
            (min.min(projection), max.max(projection))
        })
}

fn intersect_layout_rect(current: Option<LayoutRect>, next: LayoutRect) -> Option<LayoutRect> {
    let Some(current) = current else {
        return Some(next);
    };
    let left = current.x.max(next.x);
    let top = current.y.max(next.y);
    let right = (current.x + current.width).min(next.x + next.width);
    let bottom = (current.y + current.height).min(next.y + next.height);
    (right > left && bottom > top).then_some(LayoutRect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    })
}

/// A consumer-specific target policy derived from one node state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InteractionTarget {
    /// A node that contributes visual output.
    Paint,
    Pointer,
    Focus,
    Gesture,
    Scroll,
    Tooltip,
    /// A node exposed to accessibility and automation consumers. Disabled
    /// controls remain semantically exposed so their disabled state is useful
    /// to assistive technology; inert and aria-hidden content does not.
    Semantics,
}

/// The shared eligibility snapshot for one node during a tree walk.
///
/// `child` carries ancestor state into descendants. A zero-sized box is no
/// target itself, but its overflow still paints and takes input unless it
/// clips it. Semantic exposure intentionally does not depend on box size so
/// structural wrappers remain available to accessibility consumers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeEligibility {
    before_root: bool,
    visual_visible: bool,
    semantic_visible: bool,
    has_geometry: bool,
    /// No zero-sized box on the path, this node's included, clips its contents.
    shows_contents: bool,
    disabled: bool,
    inert: bool,
}

impl NodeEligibility {
    /// Eligibility before visiting a root node.
    pub const ROOT: Self = Self {
        before_root: true,
        visual_visible: true,
        semantic_visible: true,
        has_geometry: true,
        shows_contents: true,
        disabled: false,
        inert: false,
    };

    /// Resolve the local state of a node without ancestor state.
    pub fn local(node: &WidgetNode) -> Self {
        let attributes = LocalStateAttributes::read(node);
        let visual_visible = node.computed_style.display != Display::None
            && matches!(node.computed_style.visibility, Visibility::Visible)
            && !attributes.hidden
            && !node.is_render_target()
            && !node.is_closed_container();
        let has_geometry = node_has_geometry(node);
        Self {
            before_root: false,
            visual_visible,
            // A control's parts draw its value; the host carries the semantics.
            semantic_visible: visual_visible
                && !attributes.aria_hidden
                && !attributes.inert
                && node.control_part().is_none(),
            has_geometry,
            shows_contents: has_geometry
                || (node.layout.width.is_finite()
                    && node.layout.height.is_finite()
                    && !node_clips_children(node)),
            disabled: node.state.contains(NodeState::DISABLED)
                || attributes.disabled
                || attributes.aria_disabled,
            inert: attributes.inert,
        }
    }

    /// Resolve this node after applying the state inherited from its parent.
    pub fn for_node(node: &WidgetNode, parent: Self) -> Self {
        let local = Self::local(node);
        Self {
            before_root: false,
            visual_visible: parent.visual_visible && local.visual_visible,
            semantic_visible: parent.semantic_visible
                && local.semantic_visible,
            has_geometry: parent.shows_contents && local.has_geometry,
            shows_contents: parent.shows_contents && local.shows_contents,
            disabled: parent.disabled || local.disabled,
            inert: parent.inert || local.inert,
        }
    }

    /// Resolve the root node.
    pub fn for_root(node: &WidgetNode) -> Self {
        Self::for_node(node, Self::ROOT)
    }

    pub const fn is_visible(self) -> bool {
        self.visual_visible
    }

    pub const fn is_semantically_visible(self) -> bool {
        self.semantic_visible
    }

    pub const fn has_geometry(self) -> bool {
        self.has_geometry
    }

    pub const fn is_disabled(self) -> bool {
        self.disabled
    }

    pub const fn is_inert(self) -> bool {
        self.inert
    }

    pub const fn allows(self, target: InteractionTarget) -> bool {
        match target {
            InteractionTarget::Paint => self.visual_visible && self.shows_contents,
            InteractionTarget::Semantics => self.semantic_visible,
            InteractionTarget::Pointer
            | InteractionTarget::Focus
            | InteractionTarget::Gesture
            | InteractionTarget::Scroll => {
                self.visual_visible && self.has_geometry && !self.disabled && !self.inert
            }
            // Key-based tooltip metadata can be queried before layout has
            // produced a box. Pointer-derived tooltip targets are already
            // reached through the geometry-gated pointer walk.
            InteractionTarget::Tooltip => self.visual_visible && !self.disabled && !self.inert,
        }
    }

    /// Whether the node or anything beneath it can be `target`: a tree walk
    /// looking for one goes on into nodes that admit it.
    pub const fn admits(self, target: InteractionTarget) -> bool {
        Self {
            has_geometry: self.shows_contents,
            ..self
        }
        .allows(target)
    }

    /// Whether this node can be used as a geometry-backed interactive target.
    /// Tooltip metadata walks use their own policy because they may run before
    /// layout has produced a box.
    pub const fn can_target(self) -> bool {
        self.allows(InteractionTarget::Pointer)
    }

    /// Carry ancestor state into a child without requiring callers to inspect
    /// the internal fields of the snapshot.
    pub fn child(self, node: &WidgetNode) -> Self {
        Self::for_node(node, self)
    }

    /// Resolve a key-addressed target across child-surface boundaries.
    /// A popup owns its own clipping geometry. Visibility, disability and
    /// inertness still come from the entire ownership chain.
    pub fn target_child(mut self, node: &WidgetNode) -> Self {
        if node.is_popover() {
            // A standalone surface controls its own visibility. The same
            // template embedded in a host is governed by its disclosure.
            if !self.before_root && !node.is_surface_root() && !node.is_popover_open() {
                self.visual_visible = false;
                self.semantic_visible = false;
            }
            self.shows_contents = true;
        } else if node.is_promoted_window() {
            self.shows_contents = true;
        }
        if node.is_promoted_popover() || node.is_promoted_window() {
            return Self::promoted_surface_root(node, self);
        }
        self.child(node)
    }

    /// Resolve a node whose subtree is presented on its own child surface.
    /// Its `hidden` marker and collapsed box only exclude it from the parent
    /// surface's paint and hit testing; the child surface still delivers
    /// input to it, so its targets stay eligible.
    fn promoted_surface_root(node: &WidgetNode, parent: Self) -> Self {
        let attributes = LocalStateAttributes::read(node);
        let visual_visible = parent.visual_visible
            && node.computed_style.display != Display::None
            && !node.is_render_target()
            && matches!(node.computed_style.visibility, Visibility::Visible);
        Self {
            before_root: false,
            visual_visible,
            semantic_visible: parent.semantic_visible
                && visual_visible
                && !attributes.aria_hidden
                && !attributes.inert,
            has_geometry: parent.shows_contents,
            shows_contents: parent.shows_contents,
            disabled: parent.disabled
                || node.state.contains(NodeState::DISABLED)
                || attributes.disabled
                || attributes.aria_disabled,
            inert: parent.inert || attributes.inert,
        }
    }
}

/// Resolve the shared policy for a root node.
pub fn node_eligibility(node: &WidgetNode) -> NodeEligibility {
    NodeEligibility::for_root(node)
}

/// Resolve the shared policy for a node below a known parent policy.
pub fn child_eligibility(parent: NodeEligibility, node: &WidgetNode) -> NodeEligibility {
    parent.child(node)
}

/// Return whether a node can receive a target while retaining all ancestor
/// eligibility.  Target lookups that already walk through the tree naturally
/// inherit this policy; captured and key-addressed targets need this explicit
/// check because they can outlive a state change on the node or one of its
/// ancestors.
///
/// Nodes inside a promoted popover or promoted window are judged as their
/// child surface sees them, not by the parent surface's exclusion marker.
pub fn node_can_receive_target(
    root: &WidgetNode,
    target: crate::tree::NodeId,
    interaction: InteractionTarget,
) -> bool {
    node_can_receive_target_from(root, target, interaction, None)
}

/// [`node_can_receive_target`], stepping along the target's child-index path in
/// `last_frame` while that still leads to it and searching `root` otherwise.
pub fn node_can_receive_target_from(
    root: &WidgetNode,
    target: crate::tree::NodeId,
    interaction: InteractionTarget,
    last_frame: Option<&crate::FrameSnapshot>,
) -> bool {
    let along_path = |indexes: &[usize]| {
        let mut node = root;
        let mut eligibility = NodeEligibility::ROOT.target_child(node);
        for &index in indexes {
            node = node.children.get(index)?;
            eligibility = eligibility.target_child(node);
        }
        (node.id == target).then(|| eligibility.allows(interaction))
    };
    if let Some(allowed) = last_frame
        .and_then(|frame| frame.node_path(target))
        .and_then(along_path)
    {
        return allowed;
    }

    // Resolving a policy reads attributes and style, so only the target's own
    // ancestors get one; the search compares IDs.
    fn find<'t>(
        node: &'t WidgetNode,
        target: crate::tree::NodeId,
        path: &mut Vec<&'t WidgetNode>,
    ) -> bool {
        path.push(node);
        if node.id == target || node.children.iter().any(|child| find(child, target, path)) {
            return true;
        }
        path.pop();
        false
    }

    let mut path = Vec::new();
    if !find(root, target, &mut path) {
        return false;
    }
    path.into_iter()
        .fold(NodeEligibility::ROOT, NodeEligibility::target_child)
        .allows(interaction)
}

/// Apply the transform used by the retained painter to an incoming screen
/// offset. The offset already includes ancestor transforms; this adds only
/// this node's translation so descendants and interaction walks agree.
pub fn transformed_offset(node: &WidgetNode, offset_x: f32, offset_y: f32) -> (f32, f32) {
    let transform = node.computed_style.transform;
    (
        offset_x + transform.translate_x,
        offset_y + transform.translate_y,
    )
}

/// Build the transform from a node's local border-box coordinates into its
/// parent's coordinate space. Translation is applied in the parent space;
/// rotation, skew and scale (in that order) use the resolved CSS transform
/// origin in local space.
pub fn local_transform(node: &WidgetNode) -> AffineTransform {
    AffineTransform::translation(node.layout.x, node.layout.y)
        .then(node_transform_effect(node, node.layout))
}

/// The point `node` transforms about, in its own box. Popovers author it for
/// the placement they ask for; when the compositor flips or slides the popup,
/// the point stays where it was over the parent, which is at the trigger, as
/// far as the moved box reaches. The default centre belongs to the box, not to
/// the trigger, and does not move.
pub fn used_transform_origin(node: &WidgetNode, width: f32, height: f32) -> (f32, f32) {
    let origin = node.computed_style.transform_origin;
    let authored = (origin.x.resolve(width), origin.y.resolve(height));
    let displacement = match node.placed_popup() {
        Some(placement) if origin != crate::style::TransformOrigin::default() => {
            placement.displacement
        }
        _ => return authored,
    };
    follow_moved_popup(authored, displacement, width, height)
}

/// `origin` in the box of a popup the compositor moved by `displacement`.
fn follow_moved_popup(
    origin: (f32, f32),
    displacement: (i32, i32),
    width: f32,
    height: f32,
) -> (f32, f32) {
    let follow = |origin: f32, displacement: i32, size: f32| {
        // An origin outside the box keeps its distance on the other side.
        let overshoot = (-origin).max(origin - size).max(0.0);
        if displacement == 0 {
            origin
        } else {
            (origin - displacement as f32).clamp(-overshoot, size.max(0.0) + overshoot)
        }
    };
    (
        follow(origin.0, displacement.0, width),
        follow(origin.1, displacement.1, height),
    )
}

/// The transform of a node opening from its trigger, or closing into it.
fn open_motion_effect(
    node: &WidgetNode,
    motion: crate::OpenMotion,
    rect: LayoutRect,
) -> AffineTransform {
    let displacement = node
        .placed_popup()
        .map(|placed| placed.displacement)
        .unwrap_or_default();
    let (x, y) = follow_moved_popup(motion.origin(), displacement, rect.width, rect.height);
    let (dx, dy) = motion.offset();
    AffineTransform::translation(x + dx, y + dy)
        .then(AffineTransform::scale(motion.scale(), motion.scale_y()))
        .then(AffineTransform::translation(-x, -y))
}

fn node_transform_effect(node: &WidgetNode, rect: LayoutRect) -> AffineTransform {
    let transform = node.computed_style.transform;
    if transform.is_translation_only() {
        return AffineTransform::translation(transform.translate_x, transform.translate_y);
    }
    let (origin_x, origin_y) = used_transform_origin(node, rect.width, rect.height);
    let geometric = AffineTransform::translation(origin_x, origin_y)
        .then(AffineTransform::rotation(transform.rotation))
        .then(AffineTransform::skew(transform.skew_x, transform.skew_y))
        .then(AffineTransform::scale(
            transform.scale_x,
            transform.scale_y,
        ))
        .then(AffineTransform::translation(-origin_x, -origin_y));
    AffineTransform::translation(transform.translate_x, transform.translate_y).then(geometric)
}

fn paint_transform_effect(node: &WidgetNode, rect: LayoutRect) -> AffineTransform {
    let own = node_transform_effect(node, rect);
    match node.open_motion() {
        Some(motion) => open_motion_effect(node, motion, rect).then(own),
        None => own,
    }
}

/// Compose a node's local transform into a cumulative surface transform.
pub fn node_transform(parent: AffineTransform, node: &WidgetNode) -> AffineTransform {
    parent.then(local_transform(node))
}

/// [`node_transform`] for the box the node paints, which differs from its
/// layout while a layout animation or its opening moves it. Input goes to where
/// the box comes to rest.
pub fn paint_node_transform(parent: AffineTransform, node: &WidgetNode) -> AffineTransform {
    let rect = node.paint_layout();
    parent
        .then(AffineTransform::translation(rect.x, rect.y))
        .then(paint_transform_effect(node, rect))
}

/// Transform used for a tree root before visiting its local layout box.
pub const fn root_transform(offset_x: f32, offset_y: f32) -> AffineTransform {
    AffineTransform::translation(offset_x, offset_y)
}

/// Transform child layout coordinates through a scroll container's content
/// space. The scroll offset is expressed in the container's local space.
pub fn child_transform(
    node_world: AffineTransform,
    node: &WidgetNode,
    scroll_x: f32,
    scroll_y: f32,
) -> AffineTransform {
    let effect = node_transform_effect(node, node.layout);
    child_transform_for(node_world, node.layout, effect, scroll_x, scroll_y)
}

/// [`child_transform`] for a `node_world` built by [`paint_node_transform`].
/// A rigid translation rides on the parent, so descendants without their
/// own overrides paint at their final boxes in the translated space.
pub fn paint_child_transform(
    node_world: AffineTransform,
    node: &WidgetNode,
    scroll_x: f32,
    scroll_y: f32,
) -> AffineTransform {
    let rect = node.paint_layout();
    let effect = paint_transform_effect(node, rect);
    let space = child_transform_for(node_world, rect, effect, scroll_x, scroll_y);
    if node.translate_paint_children {
        let (dx, dy) = node.child_paint_offset();
        space.then(AffineTransform::translation(dx, dy))
    } else {
        space
    }
}

fn child_transform_for(
    node_world: AffineTransform,
    rect: LayoutRect,
    effect: AffineTransform,
    scroll_x: f32,
    scroll_y: f32,
) -> AffineTransform {
    // `node_world` already holds the box position and the effect. A collapsed
    // effect cannot be undone, so its children are placed from the surface origin.
    let content = if effect.is_invertible() {
        node_world
    } else {
        AffineTransform::translation(rect.x, rect.y).then(effect)
    };
    content.then(AffineTransform::translation(
        -rect.x - scroll_x,
        -rect.y - scroll_y,
    ))
}

fn local_box(rect: LayoutRect) -> LayoutRect {
    LayoutRect {
        x: 0.0,
        y: 0.0,
        width: rect.width.max(0.0),
        height: rect.height.max(0.0),
    }
}

/// The transformed border-box AABB for a node in surface coordinates.
pub fn node_layout_bounds(node: &WidgetNode, transform: AffineTransform) -> LayoutRect {
    transform.transform_rect(local_box(node.layout))
}

/// [`node_layout_bounds`] for the box the node paints.
pub fn paint_node_layout_bounds(node: &WidgetNode, transform: AffineTransform) -> LayoutRect {
    transform.transform_rect(local_box(node.paint_layout()))
}

/// A clip matching a node's overflow content box in surface coordinates.
pub fn node_clip(node: &WidgetNode, transform: AffineTransform) -> AffineClip {
    clip_for(node, transform, node.layout)
}

/// [`node_clip`] for the box the node paints.
pub fn paint_node_clip(node: &WidgetNode, transform: AffineTransform) -> AffineClip {
    clip_for(node, transform, node.paint_layout())
}

fn clip_for(node: &WidgetNode, transform: AffineTransform, rect: LayoutRect) -> AffineClip {
    AffineClip {
        transform,
        radii: node.computed_style.border_radius,
        shapes: node.computed_style.corner_shape,
        mask: ShapeGeometry::clips_children(node).then(|| {
            ShapeGeometry::from_node(node)
                .filter(ShapeGeometry::is_filled)
                .map_or(AffineClipMask::Empty, AffineClipMask::Shape)
        }),
        rect: local_box(rect),
    }
}

/// Return the node's transformed border-box AABB in surface coordinates.
pub fn transformed_layout_at(node: &WidgetNode, offset_x: f32, offset_y: f32) -> LayoutRect {
    node_layout_bounds(
        node,
        node_transform(root_transform(offset_x, offset_y), node),
    )
}

pub fn transformed_layout_for(
    layout: LayoutRect,
    transform: Transform2D,
    offset_x: f32,
    offset_y: f32,
) -> LayoutRect {
    let style_transform = transform;
    let origin_x = layout.width * 0.5;
    let origin_y = layout.height * 0.5;
    let geometric = AffineTransform::translation(origin_x, origin_y)
        .then(AffineTransform::rotation(style_transform.rotation))
        .then(AffineTransform::skew(
            style_transform.skew_x,
            style_transform.skew_y,
        ))
        .then(AffineTransform::scale(
            style_transform.scale_x,
            style_transform.scale_y,
        ))
        .then(AffineTransform::translation(-origin_x, -origin_y));
    let transform = AffineTransform::translation(offset_x + layout.x, offset_y + layout.y)
        .then(AffineTransform::translation(
            style_transform.translate_x,
            style_transform.translate_y,
        ))
        .then(geometric);
    transform.transform_rect(LayoutRect {
        x: 0.0,
        y: 0.0,
        width: layout.width.max(0.0),
        height: layout.height.max(0.0),
    })
}

/// The boolean attributes that decide a node's local eligibility.
///
/// Every display-list, damage, accessibility, and hit-test walk asks for a
/// node's eligibility, so these were seven binary searches per call, each a
/// chain of string compares — the top `memcmp` source in a scroll profile.
/// One pass over the attribute list reads all five.
#[derive(Default)]
struct LocalStateAttributes {
    aria_disabled: bool,
    aria_hidden: bool,
    disabled: bool,
    hidden: bool,
    inert: bool,
}

impl LocalStateAttributes {
    fn read(node: &WidgetNode) -> Self {
        let mut attributes = Self::default();
        for (key, value) in node.attributes.iter_values() {
            let slot = match key.prop() {
                Some(Prop::AriaDisabled) => &mut attributes.aria_disabled,
                Some(Prop::AriaHidden) => &mut attributes.aria_hidden,
                Some(Prop::Disabled) => &mut attributes.disabled,
                Some(Prop::Hidden) => &mut attributes.hidden,
                Some(Prop::Inert) => &mut attributes.inert,
                _ => continue,
            };
            *slot = value.legacy_bool();
        }
        attributes
    }
}

/// Whether nothing beneath `node` shows outside its box.
pub fn node_clips_children(node: &WidgetNode) -> bool {
    node.computed_style.overflow_x.clips_contents()
        || node.computed_style.overflow_y.clips_contents()
        || crate::ShapeGeometry::clips_children(node)
}

/// Whether the node's own box covers any area.
fn node_has_geometry(node: &WidgetNode) -> bool {
    let (width, height) = (node.layout.width, node.layout.height);
    width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{Display, Visibility};

    fn attr(node: &mut WidgetNode, name: &str, value: &str) {
        node.attributes
            .insert(crate::AttrKey::from(name), value.into());
    }

    #[test]
    fn local_eligibility_reads_each_state_attribute_among_unrelated_keys() {
        let base = || {
            let mut node = WidgetNode::new("box");
            node.layout.width = 10.0;
            node.layout.height = 10.0;
            node.set_mesh_key("root/0");
            for (name, value) in [
                ("aria-label", "x"),
                ("class", "a"),
                ("id", "n"),
                ("role", "button"),
                ("tooltip", "t"),
            ] {
                attr(&mut node, name, value);
            }
            node
        };
        let plain = NodeEligibility::local(&base());
        assert!(plain.is_visible() && plain.is_semantically_visible());
        assert!(!plain.is_disabled() && !plain.is_inert());

        let with = |name: &str, value: &str| {
            let mut node = base();
            attr(&mut node, name, value);
            NodeEligibility::local(&node)
        };
        assert!(!with("hidden", "").is_visible());
        assert!(!with("aria-hidden", "true").is_semantically_visible());
        assert!(with("aria-hidden", "true").is_visible());
        assert!(with("disabled", "1").is_disabled());
        assert!(with("aria-disabled", "true").is_disabled());
        let inert = with("inert", "true");
        assert!(inert.is_inert() && !inert.is_semantically_visible());
        for name in [
            "hidden",
            "aria-hidden",
            "disabled",
            "aria-disabled",
            "inert",
        ] {
            assert_eq!(with(name, "false"), plain, "{name}=false changes nothing");
        }
    }

    #[test]
    fn eligibility_propagates_visibility_disabled_and_inert_state() {
        let mut root = WidgetNode::new("box");
        root.layout.width = 100.0;
        root.layout.height = 100.0;
        let mut parent = WidgetNode::new("box");
        parent.layout.width = 50.0;
        parent.layout.height = 50.0;
        attr(&mut parent, "inert", "true");
        let mut child = WidgetNode::new("button");
        child.layout.width = 10.0;
        child.layout.height = 10.0;
        child.state.set(NodeState::DISABLED, true);
        parent.children.push(child);
        root.children.push(parent);

        let root_policy = node_eligibility(&root);
        let parent_policy = root_policy.child(&root.children[0]);
        let child_policy = parent_policy.child(&root.children[0].children[0]);
        assert!(root_policy.allows(InteractionTarget::Paint));
        assert!(!child_policy.can_target());
        assert!(child_policy.is_inert());
        assert!(child_policy.is_disabled());
        assert!(!child_policy.allows(InteractionTarget::Semantics));
    }

    #[test]
    fn aria_hidden_is_semantic_only_and_disabled_stays_exposed() {
        let mut root = WidgetNode::new("button");
        root.layout.width = 10.0;
        root.layout.height = 10.0;
        attr(&mut root, "aria-hidden", "true");
        let hidden = node_eligibility(&root);
        assert!(hidden.can_target());
        assert!(!hidden.allows(InteractionTarget::Semantics));

        attr(&mut root, "aria-hidden", "false");
        attr(&mut root, "aria-disabled", "true");
        let disabled = node_eligibility(&root);
        assert!(!disabled.can_target());
        assert!(disabled.allows(InteractionTarget::Semantics));
    }

    #[test]
    fn transformed_layout_is_the_painter_geometry() {
        let mut node = WidgetNode::new("box");
        node.layout = LayoutRect {
            x: 10.0,
            y: 20.0,
            width: 20.0,
            height: 10.0,
        };
        node.computed_style.transform.translate_x = 5.0;
        node.computed_style.transform.scale_x = 2.0;
        node.computed_style.transform.scale_y = 3.0;
        let translated = transformed_offset(&node, 7.0, 11.0);
        assert_eq!(translated, (12.0, 11.0));
        let rect = transformed_layout_at(&node, 7.0, 11.0);
        assert!((rect.x - 12.0).abs() < f32::EPSILON);
        assert!((rect.y - 21.0).abs() < f32::EPSILON);
        assert!((rect.width - 40.0).abs() < f32::EPSILON);
        assert!((rect.height - 30.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_negative_scale_mirrors_the_box_about_its_transform_origin() {
        let mut node = WidgetNode::new("box");
        node.layout = LayoutRect {
            x: 10.0,
            y: 20.0,
            width: 20.0,
            height: 10.0,
        };
        node.computed_style.transform.scale_y = -1.0;
        let world = node_transform(root_transform(0.0, 0.0), &node);
        assert_eq!(world.transform_point(0.0, 0.0), (10.0, 30.0));
        assert_eq!(world.transform_point(20.0, 10.0), (30.0, 20.0));
        assert_eq!(world.inverse().unwrap().transform_point(12.0, 29.0), (2.0, 1.0));
        assert_eq!(node_layout_bounds(&node, world), node.layout);
        assert_eq!(transformed_layout_at(&node, 0.0, 0.0), node.layout);
    }

    #[test]
    fn skew_pivots_on_the_transform_origin_and_inverts_for_hit_testing() {
        let mut node = WidgetNode::new("box");
        node.layout = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 40.0,
        };
        node.computed_style.transform.skew_x = std::f32::consts::FRAC_PI_4;
        let world = node_transform(root_transform(0.0, 0.0), &node);
        let (top_x, _) = world.transform_point(0.0, 0.0);
        let (centre_x, _) = world.transform_point(10.0, 20.0);
        let (bottom_x, _) = world.transform_point(0.0, 40.0);
        assert!((top_x + 20.0).abs() < 0.001);
        assert!((centre_x - 10.0).abs() < 0.001);
        assert!((bottom_x - 20.0).abs() < 0.001);
        let (local_x, local_y) = world.inverse().unwrap().transform_point(bottom_x, 40.0);
        assert!(local_x.abs() < 0.001);
        assert!((local_y - 40.0).abs() < 0.001);
    }

    /// Children of a transformed box are placed by undoing the box's own
    /// position and effect, applying them again and removing the box origin.
    #[test]
    fn child_transform_equals_the_undone_and_reapplied_box() {
        let rect = LayoutRect { x: 40.0, y: 25.0, width: 120.0, height: 60.0 };
        let position = AffineTransform::translation(rect.x, rect.y);
        let world = AffineTransform::translation(7.0, -3.0).then(AffineTransform::scale(1.5, 1.5));
        for effect in [
            AffineTransform::IDENTITY,
            AffineTransform::translation(12.5, -8.0),
            AffineTransform::rotation(0.4).then(AffineTransform::scale(0.5, 2.0)),
            AffineTransform::skew(0.2, 0.1),
            AffineTransform::scale(0.0, 1.0),
        ] {
            let node_world = world.then(position).then(effect);
            let undone = position
                .then(effect)
                .inverse()
                .map(|inverse| node_world.then(inverse))
                .unwrap_or_default();
            let expected = undone
                .then(position)
                .then(effect)
                .then(AffineTransform::translation(-rect.x, -rect.y))
                .then(AffineTransform::translation(-4.0, -90.0));
            let actual = child_transform_for(node_world, rect, effect, 4.0, 90.0);
            for (a, b) in [
                (actual.m11, expected.m11),
                (actual.m12, expected.m12),
                (actual.m21, expected.m21),
                (actual.m22, expected.m22),
                (actual.tx, expected.tx),
                (actual.ty, expected.ty),
            ] {
                assert!((a - b).abs() < 1e-3, "{effect:?}: {actual:?} != {expected:?}");
            }
        }
    }

    #[test]
    #[ignore = "release-only per-node walk cost"]
    fn node_walk_profile() {
        assert!(!cfg!(debug_assertions), "run with --release");
        let nodes: Vec<WidgetNode> = (0..2_000)
            .map(|index| {
                let mut node = WidgetNode::new(["box", "text", "button"][index % 3]);
                node.layout = LayoutRect { x: index as f32, y: 4.0, width: 80.0, height: 20.0 };
                for name in ["class", "aria-label", "role", "data-row", "text", "name"] {
                    attr(&mut node, name, "value");
                }
                if index % 5 == 0 {
                    attr(&mut node, "disabled", "true");
                }
                node
            })
            .collect();
        let time = |name: &str, step: &dyn Fn(&WidgetNode)| {
            let mut samples: Vec<f64> = (0..15)
                .map(|_| {
                    let start = std::time::Instant::now();
                    for _ in 0..200 {
                        nodes.iter().for_each(step);
                    }
                    start.elapsed().as_nanos() as f64 / (200.0 * nodes.len() as f64)
                })
                .collect();
            samples.sort_by(f64::total_cmp);
            eprintln!("{name}: median {:.1} ns, range {:.1}-{:.1} ns", samples[7], samples[0], samples[14]);
        };
        time("eligibility", &|node| {
            std::hint::black_box(NodeEligibility::local(std::hint::black_box(node)));
        });
        time("transforms", &|node| {
            let world = paint_node_transform(AffineTransform::translation(3.0, 5.0), std::hint::black_box(node));
            std::hint::black_box(paint_child_transform(world, node, 0.0, 12.0));
        });
    }

    #[test]
    fn affine_transform_uses_origin_and_inverse_for_rotated_geometry() {
        let mut node = WidgetNode::new("box");
        node.layout = LayoutRect {
            x: 10.0,
            y: 20.0,
            width: 20.0,
            height: 10.0,
        };
        node.computed_style.transform.rotation = std::f32::consts::FRAC_PI_2;
        let world = node_transform(root_transform(0.0, 0.0), &node);
        let bounds = node_layout_bounds(&node, world);
        assert!((bounds.x - 15.0).abs() < 0.001);
        assert!((bounds.y - 15.0).abs() < 0.001);
        assert!((bounds.width - 10.0).abs() < 0.001);
        assert!((bounds.height - 20.0).abs() < 0.001);

        let (center_x, center_y) = world.transform_point(10.0, 5.0);
        let (local_x, local_y) = world.inverse().unwrap().transform_point(center_x, center_y);
        assert!((local_x - 10.0).abs() < 0.001);
        assert!((local_y - 5.0).abs() < 0.001);
    }

    #[test]
    fn affine_clip_contains_rotated_shape_without_using_its_aabb() {
        let transform = AffineTransform::translation(50.0, 50.0)
            .then(AffineTransform::rotation(std::f32::consts::FRAC_PI_4));
        let clip = AffineClip {
            transform,
            mask: None,
            radii: Corners::zero(),
            shapes: CornerShapes::default(),
            rect: LayoutRect {
                x: 0.0,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            },
        };
        assert!(clip.contains(50.0, 50.0));
        assert!(!clip.contains(50.0 - 14.0, 50.0 + 14.0));
        assert!(clip.bounds().width > 20.0);
    }

    #[test]
    fn rounded_overflow_clip_membership_uses_normalized_local_radii() {
        let clip = AffineClip {
            transform: AffineTransform::translation(20.0, 30.0),
            mask: None,
            rect: LayoutRect {
                x: 0.0,
                y: 0.0,
                width: 40.0,
                height: 40.0,
            },
            radii: Corners::all(50.0),
            shapes: CornerShapes::default(),
        };
        assert!(!clip.contains(20.0, 30.0));
        assert!(clip.contains(40.0, 30.0));
        assert!(clip.contains(40.0, 50.0));
        assert!(!clip.contains(60.0, 50.0));
    }

    #[test]
    fn scooped_overflow_clip_excludes_the_quarter_disc_at_the_corner() {
        let clip = AffineClip {
            transform: AffineTransform::IDENTITY,
            mask: None,
            rect: LayoutRect {
                x: 0.0,
                y: 0.0,
                width: 40.0,
                height: 40.0,
            },
            radii: Corners::all(10.0),
            shapes: CornerShapes::from_css("scoop round round round"),
        };
        assert!(!clip.contains(2.0, 2.0), "inside the scoop");
        assert!(clip.contains(9.0, 9.0), "past the scoop's arc");
        assert!(!clip.contains(39.0, 1.0), "outside a round corner");
        assert!(clip.contains(20.0, 20.0));
    }

    #[test]
    fn affine_clip_intersection_does_not_use_conservative_aabb_overlap() {
        let clip = AffineClip {
            mask: None,
            radii: Corners::zero(),
            shapes: CornerShapes::default(),
            transform: AffineTransform::translation(50.0, 50.0)
                .then(AffineTransform::rotation(std::f32::consts::FRAC_PI_4)),
            rect: LayoutRect {
                x: 0.0,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            },
        };
        let outside = AffineTransform::translation(60.0, 50.0);
        let inside = AffineTransform::translation(50.0, 50.0);
        let target = LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 4.0,
            height: 4.0,
        };

        assert!(!clip.intersects_rect(outside, target));
        assert!(clip.intersects_rect(inside, target));
        assert!(AffineClipStack::default().intersects_rect(outside, target));
    }

    #[test]
    fn a_zero_sized_box_shows_its_contents_unless_it_clips_them() {
        let mut holder = WidgetNode::new("box");
        holder.layout.height = 40.0;
        let mut child = WidgetNode::new("button");
        child.layout.width = 10.0;
        child.layout.height = 10.0;
        holder.children.push(child);

        let policy = node_eligibility(&holder);
        let child = policy.child(&holder.children[0]);
        assert!(!policy.can_target());
        assert!(policy.allows(InteractionTarget::Paint));
        assert!(policy.admits(InteractionTarget::Pointer));
        assert!(child.can_target() && child.allows(InteractionTarget::Paint));

        holder.computed_style.overflow_y = crate::style::Overflow::Hidden;
        let policy = node_eligibility(&holder);
        let child = policy.child(&holder.children[0]);
        assert!(!policy.allows(InteractionTarget::Paint));
        assert!(!policy.admits(InteractionTarget::Focus));
        assert!(!child.can_target() && !child.allows(InteractionTarget::Paint));
    }

    #[test]
    fn hidden_style_and_zero_geometry_do_not_target() {
        let mut node = WidgetNode::new("button");
        node.layout.width = 10.0;
        node.layout.height = 10.0;
        node.computed_style.visibility = Visibility::Hidden;
        assert!(!node_eligibility(&node).can_target());
        assert!(!node_eligibility(&node).allows(InteractionTarget::Paint));

        node.computed_style.visibility = Visibility::Visible;
        node.computed_style.display = Display::Flex;
        node.layout.width = 0.0;
        assert!(!node_eligibility(&node).can_target());
    }

    #[test]
    fn keyed_target_eligibility_rechecks_disabled_and_inert_ancestors() {
        let mut root = WidgetNode::new("box");
        root.layout.width = 100.0;
        root.layout.height = 40.0;
        let mut parent = WidgetNode::new("box");
        parent.layout.width = 80.0;
        parent.layout.height = 30.0;
        let mut child = WidgetNode::new("button");
        child.layout.width = 40.0;
        child.layout.height = 20.0;
        let child_id = child.id;
        parent.children.push(child);
        root.children.push(parent);

        assert!(node_can_receive_target(
            &root,
            child_id,
            InteractionTarget::Pointer
        ));

        attr(&mut root.children[0], "inert", "true");
        assert!(!node_can_receive_target(
            &root,
            child_id,
            InteractionTarget::Pointer
        ));

        assert!(!node_can_receive_target(
            &root,
            crate::tree::NodeId::MAX,
            InteractionTarget::Pointer
        ));

        attr(&mut root.children[0], "inert", "false");
        attr(&mut root.children[0].children[0], "disabled", "true");
        assert!(!node_can_receive_target(
            &root,
            child_id,
            InteractionTarget::Pointer
        ));
    }

    #[test]
    fn a_popup_escapes_its_owners_empty_clip_but_keeps_its_interaction_policy() {
        let mut root = WidgetNode::new("box");
        root.computed_style.overflow_x = crate::style::Overflow::Hidden;
        let mut popup = WidgetNode::new("popover");
        attr(&mut popup, "open", "true");
        popup.layout.width = 100.0;
        popup.layout.height = 100.0;
        let mut button = WidgetNode::new("button");
        button.layout.width = 40.0;
        button.layout.height = 20.0;
        let id = button.id;
        popup.children.push(button);
        root.children.push(popup);
        for interaction in [InteractionTarget::Focus, InteractionTarget::Pointer] {
            assert!(node_can_receive_target(&root, id, interaction));
            attr(&mut root.children[0], "open", "false");
            assert!(!node_can_receive_target(&root, id, interaction));
            root.layout.width = 120.0;
            root.layout.height = 120.0;
            assert!(!node_can_receive_target(&root, id, interaction));
            root.layout.width = 0.0;
            root.layout.height = 0.0;
            attr(&mut root.children[0], "open", "true");
            for flag in ["hidden", "disabled", "inert"] {
                attr(&mut root, flag, "true");
                assert!(!node_can_receive_target(&root, id, interaction));
                attr(&mut root, flag, "false");
            }
        }
    }

    #[test]
    fn a_standalone_popup_takes_visibility_from_its_surface() {
        let mut popup = WidgetNode::new("popover");
        attr(&mut popup, "open", "false");
        popup.layout.width = 120.0;
        popup.layout.height = 120.0;
        let mut button = WidgetNode::new("button");
        button.layout.width = 40.0;
        button.layout.height = 20.0;
        let id = button.id;
        popup.children.push(button);
        let mut surface = WidgetNode::new("surface");
        surface.layout.width = 120.0;
        surface.layout.height = 120.0;
        surface.children.push(popup);
        for target in [
            InteractionTarget::Focus,
            InteractionTarget::Pointer,
            InteractionTarget::Semantics,
        ] {
            assert!(node_can_receive_target(&surface.children[0], id, target));
            surface.children[0].mark_surface_root();
            assert!(node_can_receive_target(&surface, id, target));
            surface.children[0].clear_surface_root();
            assert!(!node_can_receive_target(&surface, id, target));
        }
    }

    #[test]
    fn transform_origin_follows_the_trigger_of_a_moved_popup() {
        use crate::style::TransformOriginValue::{Percent, Px};
        let origin = |x, y, displacement| {
            let mut node = WidgetNode::new("box");
            node.computed_style.transform_origin = crate::style::TransformOrigin { x, y };
            node.set_placed_popup(Some(crate::PlacedPopup {
                position: (0, 0),
                displacement,
            }));
            used_transform_origin(&node, 200.0, 100.0)
        };
        assert_eq!(origin(Percent(50.0), Percent(0.0), (0, 0)), (100.0, 0.0));
        // Flipped from below a 30px trigger to above it.
        assert_eq!(
            origin(Percent(50.0), Percent(0.0), (0, -140)),
            (100.0, 100.0)
        );
        // Slid left, away from the output's edge.
        assert_eq!(origin(Percent(50.0), Percent(0.0), (-60, 0)), (160.0, 0.0));
        assert_eq!(origin(Percent(50.0), Percent(0.0), (-900, 0)), (200.0, 0.0));
        assert_eq!(origin(Px(20.0), Px(-8.0), (0, -140)), (20.0, 108.0));
        assert_eq!(
            origin(Percent(50.0), Percent(50.0), (-60, -140)),
            (100.0, 50.0)
        );
    }

    #[test]
    fn a_panel_opens_about_its_trigger_in_paint_only() {
        let mut node = WidgetNode::new("box");
        node.layout = LayoutRect {
            x: 100.0,
            y: 50.0,
            width: 200.0,
            height: 100.0,
        };
        let resting = node_transform(AffineTransform::default(), &node);
        node.set_open_motion(Some(crate::OpenMotion::new((20.0, -10.0), 0.5, 1.0)));

        assert_eq!(node_transform(AffineTransform::default(), &node), resting);
        let painted = paint_node_transform(AffineTransform::default(), &node);
        assert_eq!(painted.transform_point(20.0, -10.0), (120.0, 40.0));
        assert_eq!(painted.transform_point(120.0, 90.0), (170.0, 90.0));

        // The compositor flipped the popup above its trigger.
        node.set_placed_popup(Some(crate::PlacedPopup {
            position: (0, 0),
            displacement: (0, -120),
        }));
        let painted = paint_node_transform(AffineTransform::default(), &node);
        assert_eq!(painted.transform_point(20.0, 110.0), (120.0, 160.0));
    }
}
