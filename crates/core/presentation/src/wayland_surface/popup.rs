//! `xdg_popup` promotion primitive for the layer-shell backend.
//!
//! A MESH `<popover>` is authored inline as a child of its trigger component but
//! is *promoted* at runtime into its own compositor surface so it can paint
//! outside the host surface's fixed buffer. On wlr-layer-shell the intended
//! anchored-menu primitive is an `xdg_popup` created as a child of the parent
//! layer surface via `zwlr_layer_surface_v1.get_popup` plus an `xdg_positioner`.
//!
//! This module owns the presentation-level placement description and its pure
//! mapping onto the Wayland `xdg_positioner` enums. It deliberately mirrors the
//! shell-side `mesh_core_elements::PopoverPlacement` field-for-field but stays
//! independent of that crate: the shell (which depends on both) translates the
//! element-model placement into this presentation type, so the presentation
//! backend never needs to know about the element model.

use mesh_core_render::DamageRect;
use wayland_protocols::xdg::shell::client::xdg_positioner;

use super::SurfacePadding;
use crate::PointerButtonIdentity;

/// Edge/corner of the anchor rectangle the popup is positioned against.
///
/// Mirrors `xdg_positioner.anchor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PopupAnchor {
    Center,
    Top,
    #[default]
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Direction the popup grows away from the anchor point.
///
/// Mirrors `xdg_positioner.gravity`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PopupGravity {
    Center,
    Top,
    #[default]
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// How the compositor may adjust placement to keep the popup on-screen.
///
/// Mirrors `xdg_positioner.constraint_adjustment`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopupConstraint {
    pub flip_x: bool,
    pub flip_y: bool,
    pub slide_x: bool,
    pub slide_y: bool,
    pub resize_x: bool,
    pub resize_y: bool,
}

impl Default for PopupConstraint {
    fn default() -> Self {
        Self {
            flip_x: true,
            flip_y: true,
            slide_x: true,
            slide_y: true,
            resize_x: false,
            resize_y: false,
        }
    }
}

/// Fully resolved placement handed to the presentation backend when promoting a
/// `<popover>` into an `xdg_popup`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopupPlacement {
    /// Anchor rectangle in the parent surface's window-geometry-local logical
    /// coordinates: `(x, y, width, height)`. The popup is positioned relative to
    /// this rectangle (typically the trigger element's layout box).
    pub anchor_rect: (i32, i32, i32, i32),
    /// Requested buffer size in logical pixels, including paint padding.
    pub size: (u32, u32),
    pub anchor: PopupAnchor,
    pub gravity: PopupGravity,
    pub constraint: PopupConstraint,
    /// Extra content-geometry offset, in logical pixels; excludes paint padding.
    pub offset: (i32, i32),
    /// Logical pixels of the padding reserve that stay inside the window
    /// geometry, so constraint adjustment keeps the content this far from the
    /// output edge. Capped by the padding on each side. The anchor rectangle
    /// must account for it.
    pub constraint_margin: u32,
}

impl PopupPlacement {
    // The positioner, configure reply and every subsequent commit describe
    // the same window geometry. Only the reserve outside it grows the buffer.
    fn outside_geometry(&self, padding: SurfacePadding) -> SurfacePadding {
        SurfacePadding {
            left: padding.left.saturating_sub(self.constraint_margin),
            top: padding.top.saturating_sub(self.constraint_margin),
            right: padding.right.saturating_sub(self.constraint_margin),
            bottom: padding.bottom.saturating_sub(self.constraint_margin),
        }
    }

    pub(super) fn geometry_for_extent(
        &self,
        padding: SurfacePadding,
        extent: (u32, u32),
    ) -> DamageRect {
        self.outside_geometry(padding)
            .content_rect(extent.0, extent.1)
            .unwrap_or(DamageRect {
                x: 0,
                y: 0,
                width: extent.0.max(1),
                height: extent.1.max(1),
            })
    }

    pub(super) fn extent_for_geometry(
        &self,
        padding: SurfacePadding,
        size: (u32, u32),
    ) -> (u32, u32) {
        let outside = self.outside_geometry(padding);
        (
            size.0
                .saturating_add(outside.left)
                .saturating_add(outside.right),
            size.1
                .saturating_add(outside.top)
                .saturating_add(outside.bottom),
        )
    }

    /// The same placement with the offset from an edge of the anchor rectangle
    /// moved into the rectangle. Compositors flip the edge but not the offset,
    /// which would put a popup flipped above its trigger over the trigger.
    fn with_mirrored_offset(mut self) -> Self {
        use PopupAnchor as A;
        let edge_x = match self.anchor {
            A::Left | A::TopLeft | A::BottomLeft => -1,
            A::Right | A::TopRight | A::BottomRight => 1,
            A::Center | A::Top | A::Bottom => 0,
        };
        let edge_y = match self.anchor {
            A::Top | A::TopLeft | A::TopRight => -1,
            A::Bottom | A::BottomLeft | A::BottomRight => 1,
            A::Center | A::Left | A::Right => 0,
        };
        let fold = |start: &mut i32, extent: &mut i32, offset: &mut i32, edge: i32| {
            let gap = edge * *offset;
            let widened = (*extent).max(1) + 2 * gap;
            if edge != 0 && widened >= 1 {
                *start -= gap;
                *extent = widened;
                *offset = 0;
            }
        };
        let (x, y, width, height) = &mut self.anchor_rect;
        if self.constraint.flip_x {
            fold(x, width, &mut self.offset.0, edge_x);
        }
        if self.constraint.flip_y {
            fold(y, height, &mut self.offset.1, edge_y);
        }
        self
    }

    /// Position of a `size` window geometry before constraint adjustment, by
    /// the `xdg_positioner` rules.
    pub fn unconstrained_position(&self, size: (i32, i32)) -> (i32, i32) {
        self.position_before_slide(size, false)
    }

    fn position_before_slide(&self, size: (i32, i32), flipped: bool) -> (i32, i32) {
        use {PopupAnchor as A, PopupGravity as G};
        let (x, y, width, height) = self.anchor_rect;
        let (width, height) = (width.max(1), height.max(1));
        let near = |span| if flipped { span } else { 0 };
        let far = |span| if flipped { 0 } else { span };
        let anchor_x = match self.anchor {
            A::Left | A::TopLeft | A::BottomLeft => x + near(width),
            A::Right | A::TopRight | A::BottomRight => x + far(width),
            A::Center | A::Top | A::Bottom => x + width / 2,
        };
        let anchor_y = match self.anchor {
            A::Top | A::TopLeft | A::TopRight => y + near(height),
            A::Bottom | A::BottomLeft | A::BottomRight => y + far(height),
            A::Center | A::Left | A::Right => y + height / 2,
        };
        let grow_x = match self.gravity {
            G::Left | G::TopLeft | G::BottomLeft => far(size.0),
            G::Right | G::TopRight | G::BottomRight => near(size.0),
            G::Center | G::Top | G::Bottom => size.0 / 2,
        };
        let grow_y = match self.gravity {
            G::Top | G::TopLeft | G::TopRight => far(size.1),
            G::Bottom | G::BottomLeft | G::BottomRight => near(size.1),
            G::Center | G::Left | G::Right => size.1 / 2,
        };
        (
            anchor_x - grow_x + self.offset.0,
            anchor_y - grow_y + self.offset.1,
        )
    }

    /// Constrain a wire positioner to the known axes of a layer. An
    /// unconstrained or oversized axis stays under compositor control.
    pub(super) fn constrain_spanning_axes(&mut self, width: Option<u32>, height: Option<u32>) {
        let size = (self.size.0 as i32, self.size.1 as i32);
        let origin = self.unconstrained_position(size);
        let flipped = self.position_before_slide(size, true);
        let shift = |span: Option<u32>, length, start: i32, reverse: i32, flip, slide| {
            let Some(limit) = span.and_then(|total| total.checked_sub(length)) else {
                return 0;
            };
            let limit = limit.min(i32::MAX as u32) as i32;
            if (0..=limit).contains(&start) {
                0
            } else if flip && (0..=limit).contains(&reverse) {
                reverse.saturating_sub(start)
            } else if slide {
                start.clamp(0, limit).saturating_sub(start)
            } else {
                0
            }
        };
        self.offset.0 = self.offset.0.saturating_add(shift(
            width,
            self.size.0,
            origin.0,
            flipped.0,
            self.constraint.flip_x,
            self.constraint.slide_x,
        ));
        self.offset.1 = self.offset.1.saturating_add(shift(
            height,
            self.size.1,
            origin.1,
            flipped.1,
            self.constraint.flip_y,
            self.constraint.slide_y,
        ));
    }
}

impl Default for PopupPlacement {
    fn default() -> Self {
        Self {
            anchor_rect: (0, 0, 0, 0),
            size: (1, 1),
            anchor: PopupAnchor::default(),
            gravity: PopupGravity::default(),
            constraint: PopupConstraint::default(),
            offset: (0, 0),
            constraint_margin: 0,
        }
    }
}

/// Request to promote a component into an `xdg_popup` child of an existing
/// (layer) surface owned by the backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupConfig {
    /// `surface_id` of the parent surface (must be a layer surface owned by the
    /// backend). The popup is a Wayland child of this surface.
    pub parent_surface_id: String,
    pub placement: PopupPlacement,
    /// Which part of `placement.size` is reserve for descendant
    /// `box-shadow`/`filter` overshoot rather than visible popover content.
    /// See [`SurfacePadding`](super::SurfacePadding): it is what keeps clicks
    /// over the transparent ring falling through to whatever is behind it.
    /// The same rectangle defines window geometry so the compositor constrains
    /// the content instead of keeping transparent shadow reserves on-screen.
    pub padding: SurfacePadding,
    /// Commit an empty input region, so pointer input over the popup reaches
    /// whatever is beneath it. Tooltips use this: they describe what is under
    /// the pointer and must never take hover from it.
    pub input_passthrough: bool,
    /// Take a compositor input grab (click-to-dismiss-outside + keyboard).
    /// Requires a recent input serial; when no identity is available the
    /// backend opens without a grab and emits a downgrade diagnostic.
    pub grab: bool,
    /// The exact seat and input serial that triggered this popup. An
    /// `xdg_popup` grab is only valid in response to a recent click, so a
    /// pure-hover popover passes `grab = false` / `None` and relies on the core
    /// hover-bridge. The shell consumes this identity once when creating the
    /// popup; it is not retained for later reposition transactions.
    pub grab_identity: Option<PointerButtonIdentity>,
}

/// Where a popup's content is on its parent surface, in logical pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlacedPopup {
    /// Top-left corner of the content, without the paint reserve, in the
    /// coordinates [`PopupPlacement::anchor_rect`] is given in.
    pub position: (i32, i32),
    /// How far constraint adjustment moved the content from where its anchor,
    /// gravity and offset put it.
    pub displacement: (i32, i32),
}

impl PopupConfig {
    /// Where the content is, given the window-geometry position the compositor
    /// configured, or by the anchor, gravity and offset alone.
    pub(crate) fn placed(&self, configured: Option<(i32, i32)>) -> PlacedPopup {
        let geometry = self.window_geometry();
        let requested = self
            .placement
            .unconstrained_position((geometry.width as i32, geometry.height as i32));
        let configured = configured.unwrap_or(requested);
        // Compositors round the halves of a centred placement differently.
        let moved = |configured: i32, requested: i32| match configured - requested {
            -1..=1 => 0,
            moved => moved,
        };
        PlacedPopup {
            position: (
                configured.0 + self.padding.left as i32 - geometry.x as i32,
                configured.1 + self.padding.top as i32 - geometry.y as i32,
            ),
            displacement: (
                moved(configured.0, requested.0),
                moved(configured.1, requested.1),
            ),
        }
    }

    /// Window geometry in buffer-local logical coordinates: the content plus
    /// `constraint_margin` of the reserve. The rest of the shadow/filter
    /// reserve paints outside it and does not constrain placement.
    pub fn window_geometry(&self) -> DamageRect {
        self.placement
            .geometry_for_extent(self.padding, self.placement.size)
    }

    pub(super) fn positioner_placement(&self) -> PopupPlacement {
        let geometry = self.window_geometry();
        PopupPlacement {
            size: (geometry.width, geometry.height),
            ..self.placement.with_mirrored_offset()
        }
    }
}

pub(super) fn map_anchor(anchor: PopupAnchor) -> xdg_positioner::Anchor {
    use xdg_positioner::Anchor;
    match anchor {
        PopupAnchor::Center => Anchor::None,
        PopupAnchor::Top => Anchor::Top,
        PopupAnchor::Bottom => Anchor::Bottom,
        PopupAnchor::Left => Anchor::Left,
        PopupAnchor::Right => Anchor::Right,
        PopupAnchor::TopLeft => Anchor::TopLeft,
        PopupAnchor::TopRight => Anchor::TopRight,
        PopupAnchor::BottomLeft => Anchor::BottomLeft,
        PopupAnchor::BottomRight => Anchor::BottomRight,
    }
}

pub(super) fn map_gravity(gravity: PopupGravity) -> xdg_positioner::Gravity {
    use xdg_positioner::Gravity;
    match gravity {
        PopupGravity::Center => Gravity::None,
        PopupGravity::Top => Gravity::Top,
        PopupGravity::Bottom => Gravity::Bottom,
        PopupGravity::Left => Gravity::Left,
        PopupGravity::Right => Gravity::Right,
        PopupGravity::TopLeft => Gravity::TopLeft,
        PopupGravity::TopRight => Gravity::TopRight,
        PopupGravity::BottomLeft => Gravity::BottomLeft,
        PopupGravity::BottomRight => Gravity::BottomRight,
    }
}

pub(super) fn map_constraint(constraint: PopupConstraint) -> xdg_positioner::ConstraintAdjustment {
    use xdg_positioner::ConstraintAdjustment;
    let mut adjustment = ConstraintAdjustment::None;
    if constraint.slide_x {
        adjustment |= ConstraintAdjustment::SlideX;
    }
    if constraint.slide_y {
        adjustment |= ConstraintAdjustment::SlideY;
    }
    if constraint.flip_x {
        adjustment |= ConstraintAdjustment::FlipX;
    }
    if constraint.flip_y {
        adjustment |= ConstraintAdjustment::FlipY;
    }
    if constraint.resize_x {
        adjustment |= ConstraintAdjustment::ResizeX;
    }
    if constraint.resize_y {
        adjustment |= ConstraintAdjustment::ResizeY;
    }
    adjustment
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_positioner_constrains_content_instead_of_shadow_reserve() {
        for gravity in [
            PopupGravity::Top,
            PopupGravity::Bottom,
            PopupGravity::Left,
            PopupGravity::Right,
            PopupGravity::Center,
            PopupGravity::TopLeft,
            PopupGravity::TopRight,
            PopupGravity::BottomLeft,
            PopupGravity::BottomRight,
        ] {
            let config = PopupConfig {
                parent_surface_id: "bar".into(),
                placement: PopupPlacement {
                    anchor_rect: (2844, 6, 36, 36),
                    size: (772, 835),
                    gravity,
                    offset: (0, 12),
                    ..Default::default()
                },
                padding: super::super::SurfacePadding {
                    left: 188,
                    top: 170,
                    right: 188,
                    bottom: 206,
                },
                input_passthrough: false,
                grab: false,
                grab_identity: None,
            };
            let positioner = config.positioner_placement();
            assert_eq!(positioner.size, (396, 459));
            assert_eq!(
                positioner.unconstrained_position((396, 459)),
                config.placement.unconstrained_position((396, 459))
            );
            assert_eq!(positioner.gravity, gravity);
            let geometry = config.window_geometry();
            assert_eq!((geometry.x, geometry.y), (188, 170));
        }
    }

    #[test]
    fn constraint_margin_keeps_part_of_the_reserve_in_the_window_geometry() {
        let config = PopupConfig {
            parent_surface_id: "bar".into(),
            placement: PopupPlacement {
                size: (150, 70),
                constraint_margin: 8,
                ..Default::default()
            },
            padding: super::super::SurfacePadding {
                left: 22,
                top: 22,
                right: 22,
                bottom: 3,
            },
            input_passthrough: true,
            grab: false,
            grab_identity: None,
        };
        let geometry = config.window_geometry();
        assert_eq!((geometry.x, geometry.y), (14, 14));
        assert_eq!((geometry.width, geometry.height), (150 - 28, 70 - 14 - 0));
        assert_eq!(config.positioner_placement().size, (122, 56));
        let configured = config
            .placement
            .extent_for_geometry(config.padding, config.positioner_placement().size);
        assert_eq!(configured, (150, 70));
        assert_eq!(
            config
                .placement
                .geometry_for_extent(config.padding, configured),
            geometry
        );
    }

    #[test]
    fn constrained_popup_replies_keep_the_compositor_size_after_a_reserve_change() {
        let placement = PopupPlacement {
            size: (187, 78),
            constraint_margin: 8,
            ..Default::default()
        };
        let padding = SurfacePadding {
            left: 26,
            top: 26,
            right: 26,
            bottom: 26,
        };
        let extent = placement.extent_for_geometry(padding, (116, 35));
        assert_eq!(extent, (152, 71));
        let geometry = placement.geometry_for_extent(padding, extent);
        assert_eq!((geometry.width, geometry.height), (116, 35));
        let changed = SurfacePadding {
            left: 6,
            top: 8,
            right: 0,
            bottom: 20,
        };
        let extent = placement.extent_for_geometry(changed, (geometry.width, geometry.height));
        assert_eq!(extent, (116, 47));
        let geometry = placement.geometry_for_extent(changed, extent);
        assert_eq!((geometry.x, geometry.y), (0, 0));
        assert_eq!((geometry.width, geometry.height), (116, 35));
    }

    #[test]
    fn a_repositioned_layer_popup_flips_before_sliding_on_known_axes() {
        let mut placement = PopupPlacement {
            anchor_rect: (780, 80, 16, 20),
            size: (140, 50),
            anchor: PopupAnchor::BottomRight,
            gravity: PopupGravity::BottomRight,
            offset: (6, 8),
            ..Default::default()
        }
        .with_mirrored_offset();
        let position =
            |p: &PopupPlacement| p.unconstrained_position((p.size.0 as i32, p.size.1 as i32));
        let authored = placement;
        assert_eq!(position(&placement), (802, 108));
        placement.constrain_spanning_axes(Some(800), None);
        assert_eq!(position(&placement), (634, 108));
        placement.constrain_spanning_axes(None, Some(120));
        assert_eq!(position(&placement), (634, 22));
        let mut grown = PopupPlacement {
            size: (360, 132),
            ..authored
        };
        grown.constrain_spanning_axes(Some(800), Some(120));
        assert_eq!(position(&grown), (414, 108));
    }

    #[test]
    fn layer_reposition_respects_disabled_constraints_and_fixed_axes() {
        let mut placement = PopupPlacement {
            anchor_rect: (0, 0, 36, 36),
            size: (396, 459),
            anchor: PopupAnchor::Center,
            gravity: PopupGravity::Center,
            ..Default::default()
        };
        let position = |p: &PopupPlacement| p.unconstrained_position((396, 459));
        assert_eq!(position(&placement), (-180, -211));
        placement.constraint.slide_x = false;
        placement.constrain_spanning_axes(Some(1280), None);
        assert_eq!(position(&placement), (-180, -211));
        placement.constraint.slide_x = true;
        placement.constrain_spanning_axes(Some(1280), None);
        assert_eq!(position(&placement), (0, -211));
        placement.constrain_spanning_axes(None, Some(720));
        assert_eq!(position(&placement), (0, 0));
    }

    #[test]
    fn a_gap_from_the_trigger_is_kept_on_the_side_the_popup_flips_to() {
        let positioner = |anchor, offset| {
            PopupConfig {
                parent_surface_id: "bar".into(),
                placement: PopupPlacement {
                    anchor_rect: (100, 50, 60, 30),
                    size: (200, 120),
                    anchor,
                    offset,
                    ..Default::default()
                },
                padding: super::super::SurfacePadding::default(),
                input_passthrough: false,
                grab: false,
                grab_identity: None,
            }
            .positioner_placement()
        };
        let below = positioner(PopupAnchor::Bottom, (0, 8));
        assert_eq!(below.anchor_rect, (100, 42, 60, 46));
        assert_eq!(below.offset, (0, 0));
        let left = positioner(PopupAnchor::Left, (-8, 3));
        assert_eq!(left.anchor_rect, (92, 50, 76, 30));
        assert_eq!(left.offset, (0, 3), "no edge to mirror the offset about");
        let inset = positioner(PopupAnchor::BottomLeft, (5, -4));
        assert_eq!(inset.anchor_rect, (105, 54, 50, 22));
        assert_eq!(inset.offset, (0, 0));
        // Nothing of the trigger would be left to anchor to.
        let overlap = positioner(PopupAnchor::Bottom, (0, -20));
        assert_eq!(overlap.anchor_rect, (100, 50, 60, 30));
        assert_eq!(overlap.offset, (0, -20));
    }

    #[test]
    fn a_placed_popup_reports_its_content_and_what_the_compositor_moved() {
        let config = PopupConfig {
            parent_surface_id: "bar".into(),
            placement: PopupPlacement {
                anchor_rect: (900, 6, 40, 30),
                size: (240, 140),
                offset: (0, 8),
                ..Default::default()
            },
            padding: super::super::SurfacePadding {
                left: 20,
                top: 10,
                right: 20,
                bottom: 30,
            },
            input_passthrough: false,
            grab: false,
            grab_identity: None,
        };
        // 200x100 content centred below the trigger.
        assert_eq!(
            config.placed(None),
            PlacedPopup {
                position: (820, 44),
                displacement: (0, 0),
            }
        );
        assert_eq!(config.placed(Some((821, 44))).displacement, (0, 0));
        // Slid left and flipped above the trigger.
        assert_eq!(
            config.placed(Some((760, -102))),
            PlacedPopup {
                position: (760, -102),
                displacement: (-60, -146),
            }
        );
        // A margin kept in the window geometry is not content.
        let mut margin = config.clone();
        margin.placement.constraint_margin = 8;
        assert_eq!(margin.placed(Some((752, 30))).position, (760, 38));
    }

    /// An opening animation grows only the transparent envelope; the positioner
    /// the compositor places must not change, so no reposition is sent.
    #[test]
    fn growing_the_paint_envelope_keeps_the_positioner() {
        let resting = PopupConfig {
            parent_surface_id: "bar".into(),
            placement: PopupPlacement {
                anchor_rect: (14, 16, 600, 64),
                size: (596, 512),
                offset: (0, 12),
                ..Default::default()
            },
            padding: super::super::SurfacePadding::default(),
            input_passthrough: false,
            grab: false,
            grab_identity: None,
        };
        let animating = PopupConfig {
            placement: PopupPlacement {
                size: (596 + 40, 512 + 64),
                ..resting.placement
            },
            padding: super::super::SurfacePadding {
                left: 20,
                top: 24,
                right: 20,
                bottom: 40,
            },
            ..resting.clone()
        };
        assert_eq!(
            animating.positioner_placement(),
            resting.positioner_placement()
        );
        assert_ne!(animating.window_geometry(), resting.window_geometry());
    }

    #[test]
    fn anchor_maps_to_wayland_enum() {
        assert_eq!(
            map_anchor(PopupAnchor::Bottom),
            xdg_positioner::Anchor::Bottom
        );
        assert_eq!(
            map_anchor(PopupAnchor::Center),
            xdg_positioner::Anchor::None
        );
        assert_eq!(
            map_anchor(PopupAnchor::TopRight),
            xdg_positioner::Anchor::TopRight
        );
    }

    #[test]
    fn gravity_maps_to_wayland_enum() {
        assert_eq!(
            map_gravity(PopupGravity::Bottom),
            xdg_positioner::Gravity::Bottom
        );
        assert_eq!(
            map_gravity(PopupGravity::Center),
            xdg_positioner::Gravity::None
        );
    }

    #[test]
    fn default_constraint_enables_flip_and_slide_both_axes() {
        let flags = map_constraint(PopupConstraint::default());
        use xdg_positioner::ConstraintAdjustment as CA;
        assert!(flags.contains(CA::FlipX));
        assert!(flags.contains(CA::FlipY));
        assert!(flags.contains(CA::SlideX));
        assert!(flags.contains(CA::SlideY));
        assert!(!flags.contains(CA::ResizeX));
        assert!(!flags.contains(CA::ResizeY));
    }

    #[test]
    fn empty_constraint_maps_to_none() {
        let none = PopupConstraint {
            flip_x: false,
            flip_y: false,
            slide_x: false,
            slide_y: false,
            resize_x: false,
            resize_y: false,
        };
        assert_eq!(
            map_constraint(none),
            xdg_positioner::ConstraintAdjustment::None
        );
    }
}
