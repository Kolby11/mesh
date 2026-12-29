use super::*;

use mesh_core_frontend_shell_adapter::PaintOverflow;

/// The compositor-facing size of a parent surface whose content measures
/// `width` x `height`, together with the [`SurfacePadding`] that size implies.
///
/// **Both halves come from here, and nothing else may inflate a surface.** A
/// parent surface reserves extra pixels for effects and tooltips outside its
/// content box. The compositor routes clicks over those pixels to MESH unless
/// the surface's input region says otherwise.
/// Returning the inflated size and the reserve as one value is what makes the
/// two impossible to change independently — the reserve is not an extra step
/// somebody can forget, it is the second half of the return type. `SurfaceEntry`
/// then derives the input region (and a window's `xdg_surface` geometry) from
/// the padding on every commit.
///
/// Two reserves combine. The tooltip reserve (only without `xdg_popup`
/// support) is trailing, as before. The paint reserve gives the root's
/// painted effects ([`PaintOverflow`]) room on every side; see
/// [`paint_reserve`] for how anchors and margins bound it.
pub(super) fn surface_geometry_with_overlay_reserve(
    surface_id: &str,
    surface: &SurfaceIntent,
    (width, height): (u32, u32),
    overflow: PaintOverflow,
    floating_window: bool,
    popup_supported: bool,
) -> (u32, u32, SurfacePadding) {
    let role = surface.role;
    let spans = (surface.width == 0, surface.height == 0);
    let (extra_w, extra_h) = if popup_supported
        || surface_id == DEBUG_INSPECTOR_SURFACE_ID
        || role == SurfaceRole::Window
    {
        (0, 0)
    } else {
        let (extra_w, extra_h) = component::tooltip_overlay_extra_for_content(width, height);
        let (extra_w, extra_h) = (
            if spans.0 { 0 } else { extra_w },
            if spans.1 { 0 } else { extra_h },
        );
        use mesh_core_wayland::Edge;
        match surface.edge {
            Some(Edge::BottomRight) => (0, 0),
            Some(Edge::Bottom | Edge::BottomLeft) => (extra_w, 0),
            Some(Edge::Right | Edge::TopRight) => (0, extra_h),
            _ => (extra_w, extra_h),
        }
    };
    let paint = if surface_id == DEBUG_INSPECTOR_SURFACE_ID {
        SurfacePadding::default()
    } else {
        paint_reserve(surface, overflow, floating_window)
    };
    let padding = SurfacePadding {
        left: paint.left,
        top: paint.top,
        right: paint.right.max(extra_w),
        bottom: paint.bottom.max(extra_h),
    };
    (
        width
            .saturating_add(padding.left)
            .saturating_add(padding.right),
        height
            .saturating_add(padding.top)
            .saturating_add(padding.bottom),
        padding,
    )
}

/// Which edges of the output a surface is pinned to, as (left, top, right,
/// bottom), mirroring the presentation layer's layer-shell anchor mapping.
pub(super) fn surface_anchors(surface: &SurfaceIntent) -> (bool, bool, bool, bool) {
    use mesh_core_wayland::Edge;
    let spans_height = surface.height == 0;
    match surface.edge {
        Some(Edge::Top | Edge::Bottom) if spans_height => (true, true, true, true),
        Some(Edge::Top) => (true, true, true, false),
        Some(Edge::Bottom) => (true, false, true, true),
        Some(Edge::Left) if spans_height || surface.center => (true, true, false, true),
        Some(Edge::Right) if spans_height || surface.center => (false, true, true, true),
        Some(Edge::Left) => (true, true, false, false),
        Some(Edge::Right) => (false, true, true, false),
        Some(Edge::TopLeft) => (true, true, false, false),
        Some(Edge::TopRight) => (false, true, true, false),
        Some(Edge::BottomLeft) => (true, false, false, true),
        Some(Edge::BottomRight) => (false, false, true, true),
        None => (false, false, false, false),
    }
}

/// Transparent room for a top-level surface's painted root effects.
///
/// - An axis the surface spans gets none: its size there is the output's.
/// - An axis pinned to both edges (or neither) centres the surface, so both
///   sides get the larger overshoot and the content stays where it was.
/// - A side pinned to one edge only takes room out of that side's margin
///   ([`margins_after_reserve`] gives the margin up), so the content stays
///   put and a surface flush with the output edge gets none there.
/// - A window has no anchors: its `xdg_surface` geometry names the content,
///   so every side is free. A maximized, fullscreen or tiled window gets no
///   reserve; it abuts the output or its neighbours.
pub(super) fn paint_reserve(
    surface: &SurfaceIntent,
    overflow: PaintOverflow,
    floating_window: bool,
) -> SurfacePadding {
    if overflow.is_zero() {
        return SurfacePadding::default();
    }
    match surface.role {
        SurfaceRole::Window => {
            return if floating_window {
                SurfacePadding {
                    left: overflow.left,
                    top: overflow.top,
                    right: overflow.right,
                    bottom: overflow.bottom,
                }
            } else {
                SurfacePadding::default()
            };
        }
        SurfaceRole::Layer => {}
        _ => return SurfacePadding::default(),
    }
    let (anchor_left, anchor_top, anchor_right, anchor_bottom) = surface_anchors(surface);
    let margin = |value: i32| u32::try_from(value).unwrap_or(0);
    let axis = |spans: bool,
                (lead_anchor, lead_overflow, lead_margin): (bool, u32, u32),
                (trail_anchor, trail_overflow, trail_margin): (bool, u32, u32)| {
        if spans {
            (0, 0)
        } else if lead_anchor == trail_anchor {
            let both = lead_overflow.max(trail_overflow);
            (both, both)
        } else if lead_anchor {
            (lead_overflow.min(lead_margin), trail_overflow)
        } else {
            (lead_overflow, trail_overflow.min(trail_margin))
        }
    };
    let (left, right) = axis(
        surface.width == 0,
        (anchor_left, overflow.left, margin(surface.margin_left)),
        (anchor_right, overflow.right, margin(surface.margin_right)),
    );
    let (top, bottom) = axis(
        surface.height == 0,
        (anchor_top, overflow.top, margin(surface.margin_top)),
        (anchor_bottom, overflow.bottom, margin(surface.margin_bottom)),
    );
    SurfacePadding {
        left,
        top,
        right,
        bottom,
    }
}

/// Layer-shell margins and exclusive zone once a paint reserve has been taken
/// out of anchored margins, as `([top, right, bottom, left], exclusive_zone)`.
/// A one-sided anchor absorbs its side's padding; a two-sided non-spanning
/// anchor absorbs the symmetric share out of both margins so the centered
/// content keeps its position while giving the compositor room on tight
/// outputs. The exclusive zone grows by what the anchored edge's margin gave
/// up, so the reserved strip of the output stays the same.
pub(super) fn margins_after_reserve(
    surface: &SurfaceIntent,
    padding: SurfacePadding,
) -> ([i32; 4], i32) {
    let mut margins = [
        surface.margin_top,
        surface.margin_right,
        surface.margin_bottom,
        surface.margin_left,
    ];
    if surface.role != SurfaceRole::Layer {
        return (margins, surface.exclusive_zone);
    }
    let (anchor_left, anchor_top, anchor_right, anchor_bottom) = surface_anchors(surface);
    let one_sided = |lead: bool, trail: bool| lead != trail;
    let give = |margin: &mut i32, taken: u32| {
        let taken = i32::try_from(taken).unwrap_or(i32::MAX).min((*margin).max(0));
        *margin -= taken;
        taken
    };
    let give_symmetric = |margins: &mut [i32; 4], first: usize, second: usize, pad_a: u32, pad_b: u32| {
        let taken = i32::try_from(pad_a.min(pad_b))
            .unwrap_or(i32::MAX)
            .min(margins[first].max(0))
            .min(margins[second].max(0));
        margins[first] -= taken;
        margins[second] -= taken;
        taken
    };
    let mut given = [0; 4];
    if surface.height != 0 {
        if one_sided(anchor_top, anchor_bottom) {
            if anchor_top {
                given[0] = give(&mut margins[0], padding.top);
            } else {
                given[2] = give(&mut margins[2], padding.bottom);
            }
        } else if anchor_top && anchor_bottom {
            let taken = give_symmetric(&mut margins, 0, 2, padding.top, padding.bottom);
            given[0] = taken;
            given[2] = taken;
        }
    }
    if surface.width != 0 {
        if one_sided(anchor_left, anchor_right) {
            if anchor_right {
                given[1] = give(&mut margins[1], padding.right);
            } else {
                given[3] = give(&mut margins[3], padding.left);
            }
        } else if anchor_left && anchor_right {
            let taken = give_symmetric(&mut margins, 3, 1, padding.left, padding.right);
            given[3] = taken;
            given[1] = taken;
        }
    }
    let exclusive_zone = if surface.exclusive_zone > 0 {
        let edge_given = match surface.edge {
            Some(mesh_core_wayland::Edge::Top) => given[0],
            Some(mesh_core_wayland::Edge::Right) => given[1],
            Some(mesh_core_wayland::Edge::Bottom) => given[2],
            Some(mesh_core_wayland::Edge::Left) => given[3],
            _ => 0,
        };
        surface.exclusive_zone.saturating_add(edge_given)
    } else {
        surface.exclusive_zone
    };
    (margins, exclusive_zone)
}

/// Shrink `padding` proportionally on each axis when the compositor configured
/// a layer buffer smaller than `content + padding`, so `content_origin` stays
/// inside the available `(buffer - content)` slack.
pub(super) fn clamp_padding_to_slack(
    padding: SurfacePadding,
    slack_x: u32,
    slack_y: u32,
) -> SurfacePadding {
    let clamp_axis = |lead: u32, trail: u32, slack: u32| {
        let total = lead.saturating_add(trail);
        if total <= slack {
            return (lead, trail);
        }
        if slack == 0 {
            return (0, 0);
        }
        let new_lead = ((u64::from(lead) * u64::from(slack)) / u64::from(total)) as u32;
        (new_lead, slack.saturating_sub(new_lead))
    };
    let (left, right) = clamp_axis(padding.left, padding.right, slack_x);
    let (top, bottom) = clamp_axis(padding.top, padding.bottom, slack_y);
    SurfacePadding {
        left,
        top,
        right,
        bottom,
    }
}

pub(super) fn map_popover_anchor(anchor: PopoverAnchor) -> PopupAnchor {
    match anchor {
        PopoverAnchor::Center => PopupAnchor::Center,
        PopoverAnchor::Top => PopupAnchor::Top,
        PopoverAnchor::Bottom => PopupAnchor::Bottom,
        PopoverAnchor::Left => PopupAnchor::Left,
        PopoverAnchor::Right => PopupAnchor::Right,
        PopoverAnchor::TopLeft => PopupAnchor::TopLeft,
        PopoverAnchor::TopRight => PopupAnchor::TopRight,
        PopoverAnchor::BottomLeft => PopupAnchor::BottomLeft,
        PopoverAnchor::BottomRight => PopupAnchor::BottomRight,
    }
}

pub(super) fn map_popover_gravity(gravity: PopoverGravity) -> PopupGravity {
    match gravity {
        PopoverGravity::Center => PopupGravity::Center,
        PopoverGravity::Top => PopupGravity::Top,
        PopoverGravity::Bottom => PopupGravity::Bottom,
        PopoverGravity::Left => PopupGravity::Left,
        PopoverGravity::Right => PopupGravity::Right,
        PopoverGravity::TopLeft => PopupGravity::TopLeft,
        PopoverGravity::TopRight => PopupGravity::TopRight,
        PopoverGravity::BottomLeft => PopupGravity::BottomLeft,
        PopoverGravity::BottomRight => PopupGravity::BottomRight,
    }
}

pub(super) fn map_popover_constraint(adjustment: PopoverConstraintAdjustment) -> PopupConstraint {
    PopupConstraint {
        flip_x: adjustment.flip_x,
        flip_y: adjustment.flip_y,
        slide_x: adjustment.slide_x,
        slide_y: adjustment.slide_y,
        resize_x: adjustment.resize_x,
        resize_y: adjustment.resize_y,
    }
}

/// Compute the logical-coordinate regions of all display list nodes
/// that have an active `backdrop-filter: blur(...)`.
///
/// Returns an empty vector when no nodes have `backdrop_filter.blur_radius > 0.0`,
/// which means no `kde_blur` protocol calls are emitted (BLUR-04).
#[cfg(test)]
pub(super) fn compute_blur_regions(commands: &[DisplayPaintCommand]) -> Vec<DamageRect> {
    mesh_core_render::display_list::backdrop_blur_regions(commands)
}

pub(super) fn compute_opaque_rect_for_root(
    commands: &[DisplayPaintCommand],
    surface_width: u32,
    surface_height: u32,
) -> Option<DamageRect> {
    let root = commands.first()?;
    let style = &root.node.style;

    if style.background_color.a != 255 {
        return None;
    }
    if style.background_paint != BackgroundPaint::None {
        return None;
    }
    if style.border_radius != mesh_core_elements::style::Corners::zero() {
        return None;
    }
    if !style.overflow_x.clips_contents() || !style.overflow_y.clips_contents() {
        return None;
    }

    // A paint reserve can place the root away from the buffer origin.
    Some(DamageRect {
        x: root.node.layout.x.max(0.0) as u32,
        y: root.node.layout.y.max(0.0) as u32,
        width: surface_width.max(1),
        height: surface_height.max(1),
    })
}

#[cfg(test)]
mod overlay_reserve_tests {
    use super::*;
    use mesh_core_wayland::{Edge, KeyboardMode, SurfaceIntent, WindowOptions};

    fn surface(role: SurfaceRole, edge: Option<Edge>, size: (u32, u32)) -> SurfaceIntent {
        SurfaceIntent {
            visible: true,
            width: size.0,
            height: size.1,
            edge,
            layer: None,
            exclusive_zone: 0,
            keyboard_mode: KeyboardMode::None,
            margin_top: 0,
            margin_right: 0,
            margin_bottom: 0,
            margin_left: 0,
            blur: false,
            center: false,
            role,
            window: WindowOptions::default(),
        }
    }

    fn overflow(left: u32, top: u32, right: u32, bottom: u32) -> PaintOverflow {
        PaintOverflow {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn reserve_is_dropped_on_the_axis_of_a_bottom_or_right_anchor() {
        let reserve = |edge| {
            let (w, h, padding) = surface_geometry_with_overlay_reserve(
                "@test/dock",
                &surface(SurfaceRole::Layer, edge, (120, 80)),
                (120, 80),
                PaintOverflow::default(),
                false,
                false,
            );
            (w, h, padding.right, padding.bottom)
        };
        let (_, top_h, _, top_bottom) = reserve(Some(Edge::Top));
        assert!(
            top_h > 80 && top_bottom > 0,
            "a top bar keeps room for tooltips below it"
        );

        let (_, bottom_h, bottom_right, bottom_bottom) = reserve(Some(Edge::Bottom));
        assert_eq!(
            (bottom_h, bottom_bottom),
            (80, 0),
            "a dock must sit on the bottom edge"
        );
        assert!(
            bottom_right > 0,
            "the width reserve is unaffected by a bottom anchor"
        );

        let (right_w, _, right_right, right_bottom) = reserve(Some(Edge::Right));
        assert_eq!(
            (right_w, right_right),
            (120, 0),
            "a right panel must sit on the right edge"
        );
        assert!(right_bottom > 0);
    }

    #[test]
    fn reserve_is_dropped_on_an_axis_the_surface_spans() {
        let (_, height, padding) = surface_geometry_with_overlay_reserve(
            "@test/dashboard",
            &surface(SurfaceRole::Layer, Some(Edge::Top), (0, 0)),
            (2880, 1800),
            overflow(20, 20, 20, 20),
            false,
            false,
        );
        assert_eq!(
            (height, padding.bottom, padding.left),
            (1800, 0, 0),
            "a full-output overlay keeps the whole configure for its content"
        );
        let (width, _, padding) = surface_geometry_with_overlay_reserve(
            "@test/narrow",
            &surface(SurfaceRole::Layer, Some(Edge::Top), (0, 40)),
            (100, 40),
            PaintOverflow::default(),
            false,
            false,
        );
        assert_eq!((width, padding.right), (100, 0));
        assert!(padding.bottom > 0, "a fixed height keeps its reserve");
    }

    #[test]
    fn desktop_visual_overflow_reserves_only_noninteractive_pixels() {
        let (width, height, padding) = surface_geometry_with_overlay_reserve(
            "@test/cards",
            &surface(SurfaceRole::Layer, Some(Edge::Top), (0, 248)),
            (1600, 248),
            overflow(0, 0, 0, 6),
            false,
            true,
        );
        assert_eq!((width, height), (1600, 254));
        assert_eq!(padding.bottom, 6);
        assert_eq!(padding.content_rect(width, height).unwrap().height, 248);
    }

    #[test]
    fn no_reserve_when_tooltips_can_be_popups() {
        let (width, height, padding) = surface_geometry_with_overlay_reserve(
            "@test/bar",
            &surface(SurfaceRole::Layer, Some(Edge::Top), (120, 48)),
            (120, 48),
            PaintOverflow::default(),
            false,
            true,
        );
        assert_eq!((width, height), (120, 48));
        assert_eq!((padding.right, padding.bottom), (0, 0));
    }

    #[test]
    fn root_shadow_gets_room_on_every_free_side_of_a_layer() {
        // Settings: pinned to the top-right corner with a 12px margin, and a
        // `0 24px 60px` card shadow.
        let mut settings = surface(SurfaceRole::Layer, Some(Edge::Right), (1280, 880));
        settings.margin_top = 12;
        settings.margin_right = 12;
        let shadow = overflow(60, 36, 60, 84);
        let (width, height, padding) = surface_geometry_with_overlay_reserve(
            "@test/settings",
            &settings,
            (1280, 880),
            shadow,
            false,
            true,
        );
        assert_eq!(
            padding,
            SurfacePadding {
                left: 60,
                top: 12,
                right: 12,
                bottom: 84,
            },
            "pinned sides take room only from their margin"
        );
        assert_eq!((width, height), (1280 + 72, 880 + 96));
        assert_eq!(
            padding.content_rect(width, height),
            Some(DamageRect {
                x: 60,
                y: 12,
                width: 1280,
                height: 880,
            }),
            "input and window geometry stay on the content"
        );
        let (margins, exclusive_zone) = margins_after_reserve(&settings, padding);
        assert_eq!(margins, [0, 0, 0, 0], "the content stays where it was");
        assert_eq!(exclusive_zone, 0);
    }

    #[test]
    fn a_centred_axis_reserves_both_sides_equally() {
        let mut centred = surface(SurfaceRole::Layer, Some(Edge::Right), (300, 200));
        centred.center = true;
        let padding = paint_reserve(&centred, overflow(4, 10, 0, 30), false);
        assert_eq!((padding.top, padding.bottom), (30, 30));
        assert_eq!((padding.left, padding.right), (4, 0));
    }

    #[test]
    fn an_exclusive_bar_keeps_its_reserved_strip() {
        let mut bar = surface(SurfaceRole::Layer, Some(Edge::Top), (0, 40));
        bar.margin_top = 8;
        bar.exclusive_zone = 48;
        let padding = paint_reserve(&bar, overflow(10, 5, 10, 20), false);
        assert_eq!(padding, SurfacePadding {
            left: 0,
            top: 5,
            right: 0,
            bottom: 20,
        });
        let (margins, exclusive_zone) = margins_after_reserve(&bar, padding);
        assert_eq!(margins[0], 3);
        assert_eq!(exclusive_zone, 53);
    }

    #[test]
    fn only_a_floating_window_gets_a_paint_reserve() {
        let window = surface(SurfaceRole::Window, None, (800, 600));
        let shadow = overflow(8, 8, 8, 16);
        assert_eq!(
            paint_reserve(&window, shadow, true),
            SurfacePadding {
                left: 8,
                top: 8,
                right: 8,
                bottom: 16,
            }
        );
        assert!(paint_reserve(&window, shadow, false).is_zero());
    }

    #[test]
    fn two_sided_anchor_absorbs_symmetric_padding_out_of_margins() {
        // Settings on a 1024x720 output: top-anchored (anchoring both left and
        // right) with non-spanning width, 12px margins, and a 60px shadow.
        let mut settings = surface(SurfaceRole::Layer, Some(Edge::Top), (1000, 680));
        settings.margin_top = 12;
        settings.margin_left = 12;
        settings.margin_right = 12;
        let padding = paint_reserve(&settings, overflow(60, 36, 60, 84), false);
        assert_eq!(padding, SurfacePadding { left: 60, top: 12, right: 60, bottom: 84 });
        let (margins, exclusive_zone) = margins_after_reserve(&settings, padding);
        assert_eq!(margins, [0, 0, 0, 0]);
        assert_eq!(exclusive_zone, 0);

        // Asymmetric margins (e.g. a side rail on the left) only give up their
        // shared minimum so the centered content's horizontal offset stays put.
        settings.margin_left = 80;
        settings.margin_right = 12;
        let (margins, _) = margins_after_reserve(&settings, padding);
        assert_eq!(margins[3], 68);
        assert_eq!(margins[1], 0);
        assert_eq!(margins[3] - margins[1], 80 - 12);
    }

    #[test]
    fn clamp_padding_to_slack_keeps_content_origin_inside_configured_buffer() {
        let padding = SurfacePadding {
            left: 60,
            top: 12,
            right: 60,
            bottom: 84,
        };
        assert_eq!(
            clamp_padding_to_slack(padding, 0, 0),
            SurfacePadding::default()
        );
        assert_eq!(
            clamp_padding_to_slack(padding, 24, 48),
            SurfacePadding {
                left: 12,
                top: 6,
                right: 12,
                bottom: 42,
            }
        );
        assert_eq!(clamp_padding_to_slack(padding, 120, 96), padding);
    }
}
