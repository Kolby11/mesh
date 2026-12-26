use super::*;
use mesh_core_render::DamageRect;
use mesh_core_surface_policy::{SurfacePolicyChange, SurfacePolicyDiff};

// ---------------------------------------------------------------------------
// layer-surface config tests
// ---------------------------------------------------------------------------

fn base_cfg() -> SurfaceConfig {
    let mut cfg = SurfaceConfig {
        role: SurfaceRole::Layer,
        window: WindowOptions::default(),
        edge: Some(Edge::Left),
        layer: MeshLayer::Overlay,
        size_policy: LayerSurfaceSizePolicy::Fixed,
        ..SurfaceConfig::default()
    };
    set_requested_size(&mut cfg, (280, 164), SurfacePadding::default());
    SurfaceConfig {
        exclusive_zone: 0,
        keyboard_mode: KeyboardMode::OnDemand,
        namespace: "@mesh/audio-popover".into(),
        margin_top: 24,
        margin_right: 0,
        margin_bottom: 0,
        margin_left: 24,
        blur: false,
        ..cfg
    }
}

fn window_cfg() -> SurfaceConfig {
    let mut cfg = SurfaceConfig {
        role: SurfaceRole::Window,
        window: WindowOptions {
            title: "Settings".into(),
            app_id: "mesh.settings".into(),
            resizable: false,
            decorations: WindowDecorations::Client,
        },
        namespace: "@mesh/settings".into(),
        ..SurfaceConfig::default()
    };
    set_requested_size(&mut cfg, (920, 700), SurfacePadding::default());
    cfg
}

fn set_requested_size(cfg: &mut SurfaceConfig, requested: (u32, u32), padding: SurfacePadding) {
    let current = cfg.surface_size();
    let surface_size = (
        if requested.0 == 0 {
            current.0
        } else {
            requested.0
        },
        if requested.1 == 0 {
            current.1
        } else {
            requested.1
        },
    );
    let surface = ContentExtent::from_size(surface_size).expect("test surface is positive");
    cfg.extent = SurfaceExtent::from_surface_and_padding(surface, padding)
        .expect("test padding fits surface");
    cfg.wire_size = LayerWireSize::from_requested(requested, cfg.extent.surface())
        .expect("test wire size is positive");
}

#[test]
fn window_config_is_not_clamped_to_an_output() {
    // A window is placed by the compositor and may legitimately exceed one
    // output's size or live on another; clamping it would fight the WM.
    // The same numbers on a layer surface *are* clamped.
    let mut layer = base_cfg();
    layer.edge = Some(Edge::Top);
    set_requested_size(&mut layer, (3000, 2000), SurfacePadding::default());
    let clamped_layer = clamp_surface_config_to_output(layer, Some((1920, 1080)));
    assert_eq!(clamped_layer.surface_size(), (1920, 1080));
    assert_eq!(layer_protocol_size(&clamped_layer), (1920, 1080));

    let window = window_cfg();
    let clamped_window = clamp_surface_config_to_output(window, Some((640, 480)));
    assert_eq!(
        clamped_window.surface_size(),
        (920, 700),
        "window surfaces must keep their requested size regardless of output geometry"
    );
}

#[test]
fn window_identity_and_role_have_typed_change_kinds() {
    let cfg = window_cfg();

    let mut retitled = cfg.clone();
    retitled.window.title = "Settings — Audio".into();
    assert_eq!(
        cfg.semantic_diff(KeyboardMode::None, &retitled, KeyboardMode::None).change,
        SurfacePolicyChange::WindowLive,
        "a title change must reach the toplevel without requiring a fresh configure"
    );

    let mut resizable = cfg.clone();
    resizable.window.resizable = true;
    assert_eq!(
        cfg.semantic_diff(KeyboardMode::None, &resizable, KeyboardMode::None).change,
        SurfacePolicyChange::WindowLive
    );

    let mut as_layer = cfg.clone();
    as_layer.role = SurfaceRole::Layer;
    assert_eq!(
        cfg.semantic_diff(KeyboardMode::None, &as_layer, KeyboardMode::None).change,
        SurfacePolicyChange::RoleTransition,
        "a role change must replace the compositor object"
    );

    let mut server_decorations = cfg.clone();
    server_decorations.window.decorations = WindowDecorations::Server;
    assert_eq!(
        cfg.semantic_diff(
            KeyboardMode::None,
            &server_decorations,
            KeyboardMode::None,
        )
        .change,
        SurfacePolicyChange::WindowRecreate,
        "decoration negotiation is a creation-time window property"
    );
}

#[test]
fn keyboard_mode_only_change_is_live() {
    let previous = base_cfg();
    let mut next = previous.clone();
    next.keyboard_mode = KeyboardMode::Exclusive;

    assert_eq!(
        previous.semantic_diff(previous.keyboard_mode, &next, next.keyboard_mode,).change,
        SurfacePolicyChange::InputRegionOnly,
        "keyboard interactivity-only changes must not force a fresh configure for an already-visible surface"
    );
}

#[test]
fn layer_diff_ignores_toplevel_only_fields() {
    let previous = base_cfg();
    let mut next = previous.clone();
    next.window.title = "ignored for layer surfaces".into();
    next.window.app_id = "ignored.layer".into();
    next.window.resizable = !next.window.resizable;
    next.size_policy = LayerSurfaceSizePolicy::Flexible;
    next.keyboard_mode = KeyboardMode::Exclusive;

    assert_eq!(
        previous.semantic_diff(
            previous.keyboard_mode,
            &next,
            previous.keyboard_mode,
        )
        .change,
        SurfacePolicyChange::Noop,
        "layer diffs must not react to toplevel-only or desired keyboard fields"
    );
}

#[test]
fn window_diff_ignores_layer_only_fields() {
    let previous = window_cfg();
    let mut next = previous.clone();
    next.edge = Some(Edge::Bottom);
    next.layer = MeshLayer::Background;
    next.size_policy = LayerSurfaceSizePolicy::Flexible;
    next.exclusive_zone = 48;
    next.margin_top = 12;
    next.margin_right = 8;
    next.margin_bottom = 4;
    next.margin_left = 16;
    next.namespace = "ignored.window.namespace".into();
    next.blur = !next.blur;
    next.keyboard_mode = KeyboardMode::Exclusive;

    assert_eq!(
        previous.semantic_diff(KeyboardMode::None, &next, KeyboardMode::None).change,
        SurfacePolicyChange::Noop,
        "window diffs must not react to layer-only placement fields"
    );
}

#[test]
fn layer_geometry_change_requires_fresh_configure() {
    let previous = base_cfg();
    let mut next = previous.clone();
    set_requested_size(&mut next, (320, 164), SurfacePadding::default());

    assert_eq!(
        previous.semantic_diff(previous.keyboard_mode, &next, next.keyboard_mode,).change,
        SurfacePolicyChange::LayerConfigure
    );
}

#[test]
fn corner_layers_keep_fixed_geometry_and_reconfigure_at_each_anchor() {
    let mut previous = base_cfg();
    previous.center = true;
    for (edge, anchor) in [
        (Edge::TopLeft, Anchor::TOP | Anchor::LEFT),
        (Edge::TopRight, Anchor::TOP | Anchor::RIGHT),
        (Edge::BottomRight, Anchor::BOTTOM | Anchor::RIGHT),
        (Edge::BottomLeft, Anchor::BOTTOM | Anchor::LEFT),
    ] {
        let mut next = previous.clone();
        next.edge = Some(edge);
        next.margin_bottom = 30;
        next.margin_right = 42;
        assert_eq!(protocol::map_anchor(&next), anchor);
        assert_eq!(layer_protocol_size(&next), (280, 164));
        let diff = previous.semantic_diff(previous.keyboard_mode, &next, next.keyboard_mode);
        assert_eq!(diff.change, SurfacePolicyChange::LayerConfigure);
        let clamped = clamp_surface_config_to_output(next.clone(), Some((292, 169)));
        assert_eq!((clamped.margin_left, clamped.margin_right), (12, 12));
        if anchor.contains(Anchor::BOTTOM) {
            assert_eq!(clamped.margin_bottom, 5);
        } else {
            assert_eq!(clamped.margin_top, 5);
        }
        previous = next;
    }
}

#[test]
fn centered_fixed_rail_reconfigures_without_recreating_the_role() {
    for edge in [Edge::Left, Edge::Right] {
        let mut previous = base_cfg();
        previous.edge = Some(edge);
        let mut next = previous.clone();
        next.center = true;
        let diff = previous.semantic_diff(previous.keyboard_mode, &next, next.keyboard_mode);
        assert_eq!(diff.change, SurfacePolicyChange::LayerConfigure);
        assert!(diff.requires_fresh_configure());
        assert!(!diff.requires_recreation());
        assert_ne!(protocol::map_anchor(&previous), protocol::map_anchor(&next));
    }
    let mut previous = base_cfg();
    previous.edge = Some(Edge::Top);
    let mut next = previous.clone();
    next.center = true;
    assert_eq!(
        previous.semantic_diff(previous.keyboard_mode, &next, next.keyboard_mode).change,
        SurfacePolicyChange::Noop
    );
    let mut previous = base_cfg();
    set_requested_size(&mut previous, (280, 0), SurfacePadding::default());
    let mut next = previous.clone();
    next.center = true;
    assert_eq!(
        previous.semantic_diff(previous.keyboard_mode, &next, next.keyboard_mode).change,
        SurfacePolicyChange::Noop
    );
}

#[test]
fn unchanged_config_has_no_semantic_diff() {
    let previous = base_cfg();
    let next = previous.clone();

    assert_eq!(
        previous.semantic_diff(previous.keyboard_mode, &next, next.keyboard_mode,).change,
        SurfacePolicyChange::Noop
    );
    assert!(
        !SurfacePolicyDiff {
            change: SurfacePolicyChange::Noop,
            from_revision: None,
            to_revision: 0,
        }
        .requires_fresh_configure()
    );
}

#[test]
fn semantic_diff_carries_accepted_policy_revisions() {
    let mut previous = base_cfg();
    previous.policy_revision = 7;
    let mut next = previous.clone();
    next.policy_revision = 8;
    next.margin_top += 1;

    let diff = previous.semantic_diff(previous.keyboard_mode, &next, next.keyboard_mode);
    assert_eq!(diff.change, SurfacePolicyChange::LayerConfigure);
    assert_eq!(diff.from_revision, Some(7));
    assert_eq!(diff.to_revision, 8);
}

#[test]
fn layer_namespace_and_blur_require_surface_recreation() {
    let cfg = base_cfg();

    assert_eq!(cfg.wayland_namespace(""), "@mesh/audio-popover");

    let mut renamed = cfg.clone();
    renamed.namespace = "@mesh/other-popover".into();
    assert_eq!(
        cfg.semantic_diff(cfg.keyboard_mode, &renamed, renamed.keyboard_mode).change,
        SurfacePolicyChange::LayerRecreate
    );

    let mut blurred = cfg.clone();
    blurred.blur = true;
    assert_eq!(blurred.wayland_namespace(""), "@mesh/audio-popover:blur");
    assert_eq!(
        blurred.wayland_namespace(".replay"),
        "@mesh/audio-popover.replay:blur"
    );
    assert_eq!(
        cfg.semantic_diff(cfg.keyboard_mode, &blurred, blurred.keyboard_mode).change,
        SurfacePolicyChange::LayerRecreate
    );
}

#[test]
fn dynamic_top_surface_uses_output_width_when_configure_width_is_unspecified() {
    let mut cfg = base_cfg();
    cfg.edge = Some(Edge::Top);
    set_requested_size(&mut cfg, (0, 50), SurfacePadding::default());

    assert_eq!(
        resolved_surface_size_for_config(&cfg, 1, 50, (false, true), Some((1920, 1080))),
        (1920, 50),
        "top bars with width=0 must paint across the output even when the compositor leaves configure width unspecified"
    );
}

#[test]
fn dynamic_top_surface_keeps_a_configured_width_narrower_than_the_output() {
    let mut cfg = base_cfg();
    cfg.edge = Some(Edge::Top);
    cfg.margin_left = 8;
    cfg.margin_right = 8;
    set_requested_size(&mut cfg, (0, 50), SurfacePadding::default());

    assert_eq!(
        resolved_surface_size_for_config(&cfg, 1904, 50, (true, true), Some((1920, 1080))),
        (1904, 50),
        "a margin-8 top bar is configured 16px narrower than its output and must paint at that width"
    );
}

#[test]
fn dynamic_left_surface_uses_output_height_when_configure_height_is_unspecified() {
    let mut cfg = base_cfg();
    cfg.edge = Some(Edge::Left);
    set_requested_size(&mut cfg, (56, 0), SurfacePadding::default());

    assert_eq!(
        resolved_surface_size_for_config(&cfg, 56, 1, (true, false), Some((1920, 1080))),
        (56, 1080),
        "left rails with height=0 must paint across the output height when the compositor leaves configure height unspecified"
    );
}

#[test]
fn dynamic_surface_padding_uses_the_resolved_extent() {
    let mut cfg = base_cfg();
    cfg.edge = Some(Edge::Top);
    set_requested_size(&mut cfg, (0, 50), SurfacePadding::trailing(0, 12));

    let extent = resolved_surface_size_for_config(&cfg, 1, 50, (false, true), Some((1920, 1080)));
    assert_eq!(extent, (1920, 50));
    assert_eq!(
        cfg.padding().content_rect(extent.0, extent.1),
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 38,
        })
    );
}

#[test]
fn clamp_skips_when_surface_output_is_unknown() {
    // Multi-monitor regression: `wl_surface::enter` for a freshly-mapped
    // layer surface arrives *after* the compositor's own `configure`, so
    // at clamp time on a surface's first couple configures the real
    // output is still unknown. A compositor-verified width (already
    // resolved against the surface's real output) must pass through
    // unclamped rather than being shrunk to an unrelated guessed output.
    let mut cfg = base_cfg();
    cfg.edge = Some(Edge::Top);
    set_requested_size(&mut cfg, (3840, 136), SurfacePadding::default());
    cfg.margin_left = 0;
    cfg.margin_right = 0;

    let clamped = clamp_surface_config_to_output(cfg.clone(), None);
    assert_eq!(
        clamped.surface_size().0,
        3840,
        "width must pass through unclamped when the surface's own output isn't known yet"
    );
    assert_eq!(clamped.margin_left, 0);
    assert_eq!(clamped.margin_right, 0);
    assert_eq!(layer_protocol_size(&clamped), (3840, 136));
}

#[test]
fn clamp_does_not_shrink_top_surface_to_a_smaller_unrelated_output() {
    // Same scenario as above, but exercising what used to happen when the
    // clamp fell back to "whatever output is first in the registry"
    // instead of skipping: a bar living on a 3840-wide external monitor
    // must never be clamped down to a smaller 2880-wide laptop panel just
    // because that happened to enumerate first. This shipped as a real
    // bug — the bar rendered narrower than its output and got centered
    // with dead space on both sides.
    let mut cfg = base_cfg();
    cfg.edge = Some(Edge::Top);
    set_requested_size(&mut cfg, (3840, 136), SurfacePadding::default());

    let wrong_smaller_output = Some((2880, 1800));
    let clamped = clamp_surface_config_to_output(cfg.clone(), wrong_smaller_output);
    assert_eq!(
        clamped.surface_size().0,
        2880,
        "sanity check: clamping against a smaller output does shrink width (this is the behavior that must never fire for an output the surface isn't actually on)"
    );

    let real_matching_output = Some((3840, 2160));
    let clamped = clamp_surface_config_to_output(cfg, real_matching_output);
    assert_eq!(
        clamped.surface_size().0,
        3840,
        "clamping against the surface's real, matching output must leave a spanning width untouched"
    );
    assert_eq!(clamped.margin_left, 0);
    assert_eq!(clamped.margin_right, 0);
}

#[test]
fn top_surface_protocol_size_keeps_only_spanning_width_dynamic() {
    let mut cfg = base_cfg();
    cfg.edge = Some(Edge::Top);
    set_requested_size(&mut cfg, (0, 40), SurfacePadding::default());
    cfg.exclusive_zone = 56;

    assert_eq!(
        layer_protocol_size(&cfg),
        (0, 40),
        "top surfaces are left+right anchored, so a spanning width is sent as zero while a fixed height is sent unchanged"
    );
}

#[test]
fn bottom_surface_protocol_size_keeps_only_spanning_width_dynamic() {
    let mut cfg = base_cfg();
    cfg.edge = Some(Edge::Bottom);
    set_requested_size(&mut cfg, (0, 40), SurfacePadding::default());
    cfg.exclusive_zone = 56;

    assert_eq!(
        layer_protocol_size(&cfg),
        (0, 40),
        "bottom surfaces are left+right anchored, so a spanning width is sent as zero while a fixed height is sent unchanged"
    );
}

#[test]
fn left_surface_protocol_size_keeps_only_spanning_height_dynamic() {
    let mut cfg = base_cfg();
    cfg.edge = Some(Edge::Left);
    set_requested_size(&mut cfg, (0, 0), SurfacePadding::default());
    cfg.exclusive_zone = 48;

    assert_eq!(
        layer_protocol_size(&cfg),
        (48, 0),
        "left surfaces with dynamic height are top+bottom anchored, so only height may be sent as zero; width falls back to the exclusive zone"
    );
}

#[test]
fn undocked_side_surface_never_spans_the_output() {
    // Regression guard: a floating (exclusive_zone == 0) left/right
    // surface whose content is not measured yet must NOT map as an
    // output-height-spanning surface — that shipped twice as an invisible
    // full-height overlay swallowing all pointer/keyboard input.
    let mut cfg = base_cfg();
    cfg.edge = Some(Edge::Left);
    set_requested_size(&mut cfg, (0, 0), SurfacePadding::default());
    cfg.exclusive_zone = 0;

    assert_eq!(
        layer_protocol_size(&cfg),
        (1, 1),
        "an unmeasured popover-style side surface must map tiny, never output-spanning"
    );
}

#[test]
fn unanchored_surface_protocol_size_replaces_dynamic_axes() {
    let mut cfg = base_cfg();
    cfg.edge = None;
    set_requested_size(&mut cfg, (0, 0), SurfacePadding::default());

    assert_eq!(
        layer_protocol_size(&cfg),
        (1, 1),
        "unanchored surfaces cannot use zero size on either axis"
    );
}

#[test]
fn overlay_surface_without_exclusive_zone_uses_minimal_protocol_fallback() {
    let mut cfg = base_cfg();
    cfg.edge = Some(Edge::Left);
    set_requested_size(&mut cfg, (0, 0), SurfacePadding::default());
    cfg.exclusive_zone = 0;

    assert_eq!(layer_protocol_size(&cfg), (1, 1));
}

// ---------------------------------------------------------------------------
// input region / surface padding
//
// A MESH surface is routinely larger than its content — a bar reserves room
// below itself for tooltips, a popover reserves a ring for shadow overshoot
// — and the compositor hands MESH every click over that reserve unless the
// input region excludes it. These pin the derivation that excludes it.
// ---------------------------------------------------------------------------

#[test]
fn trailing_padding_confines_input_to_the_content_rect() {
    // A 56px bar inflated by the 200px tooltip overlay reserve.
    let padding = SurfacePadding::trailing(0, 200);
    assert_eq!(
        padding.content_rect(1920, 256),
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 56,
        }),
        "the 200px strip below the bar must fall through to the windows under it"
    );
}

#[test]
fn ring_padding_confines_input_to_the_inset_content_rect() {
    // A popover whose buffer is padded on all sides for shadow overshoot.
    let padding = SurfacePadding {
        left: 24,
        top: 8,
        right: 24,
        bottom: 40,
    };
    assert_eq!(
        padding.content_rect(348, 212),
        Some(DamageRect {
            x: 24,
            y: 8,
            width: 300,
            height: 164,
        }),
    );
}

#[test]
fn zero_padding_leaves_the_whole_surface_taking_input() {
    assert!(SurfacePadding::default().is_zero());
    assert_eq!(SurfacePadding::default().content_rect(640, 480), None);
}

#[test]
fn typed_extents_keep_unmeasured_axes_out_of_content_and_wire_values() {
    let measured = UnmeasuredSize::from_optional(Some(0), Some(56));
    assert_eq!(measured.width(), None);
    assert_eq!(measured.height(), Some(56));
    assert!(!measured.is_complete());
    assert_eq!(measured.content(), Err(SurfaceExtentError::UnmeasuredWidth));

    let content = ContentExtent::from_size((1920, 56)).expect("positive content extent");
    let padding = SurfacePadding::trailing(0, 200);
    let extent = SurfaceExtent::from_content_and_padding(content, padding)
        .expect("padding can inflate a positive content extent");
    assert_eq!(extent.content_size(), (1920, 56));
    assert_eq!(extent.surface_size(), (1920, 256));
    assert_eq!(extent.padding(), padding);

    let wire = LayerWireSize::from_requested((0, 56), extent.surface())
        .expect("spanning and fixed axes are both representable");
    assert!(wire.width.is_span());
    assert_eq!(wire.height.protocol_value(), 256);
    assert_eq!(
        LayerWireExtent::fixed(0),
        Err(SurfaceExtentError::InvalidWireExtent)
    );
}

#[test]
fn typed_surface_extent_round_trips_surface_padding() {
    let surface = ContentExtent::from_size((348, 212)).expect("positive surface extent");
    let padding = SurfacePadding {
        left: 24,
        top: 8,
        right: 24,
        bottom: 40,
    };
    let extent = SurfaceExtent::from_surface_and_padding(surface, padding)
        .expect("surface is larger than its padding");

    assert_eq!(extent.content_size(), (300, 164));
    assert_eq!(extent.surface_size(), (348, 212));
    assert_eq!(
        SurfaceExtent::from_content_and_padding(extent.content(), extent.padding())
            .expect("content and padding reconstruct the surface")
            .surface_size(),
        extent.surface_size()
    );
}

/// A zero-area input region makes a surface completely unclickable, which is
/// a worse failure than an oversized one and can legitimately happen for a
/// frame while a surface is still being measured. Degrade to whole-surface
/// input instead of collapsing.
#[test]
fn padding_larger_than_the_surface_does_not_collapse_the_region() {
    let padding = SurfacePadding::trailing(0, 200);
    assert_eq!(padding.content_rect(1920, 200), None);
    assert_eq!(padding.content_rect(1920, 120), None);
}

/// The reserve carries no protocol request of its own, so `apply_config` is
/// the only thing that copies it onto the live surface — and it only runs
/// when the typed diff says the config changed.
#[test]
fn changing_only_the_padding_still_counts_as_a_config_change() {
    let cfg = base_cfg();
    let mut padded = cfg.clone();
    set_requested_size(&mut padded, (280, 164), SurfacePadding::trailing(0, 200));
    assert_eq!(
        cfg.semantic_diff(
            KeyboardMode::OnDemand,
            &padded,
            KeyboardMode::OnDemand,
        )
        .change,
        SurfacePolicyChange::InputRegionOnly,
    );
}

#[test]
fn lock_config_preserves_output_and_recreates_on_output_change() {
    let mut first = SurfaceConfig {
        role: SurfaceRole::Lock,
        output: Some("DP-1".into()),
        namespace: "@mesh/lock-screen".into(),
        ..SurfaceConfig::default()
    };
    set_requested_size(&mut first, (1920, 1080), SurfacePadding::default());
    assert_eq!(
        first.policy_snapshot(KeyboardMode::Exclusive).output.as_deref(),
        Some("DP-1")
    );

    let mut moved = first.clone();
    moved.output = Some("DP-2".into());
    let diff = first.semantic_diff(KeyboardMode::Exclusive, &moved, KeyboardMode::Exclusive);
    assert_eq!(diff.change, SurfacePolicyChange::LayerRecreate);
    assert!(diff.requires_recreation());
}

#[test]
fn clamped_1024x720_layer_config_stays_configured_and_aligns_input_region() {
    let make_settings_cfg = |content: (u32, u32), padding: SurfacePadding, margin_top: i32| {
        let extent = SurfaceExtent::from_content_and_padding(
            ContentExtent::from_size(content).expect("positive content"),
            padding,
        )
        .expect("padded settings extent");
        let surface_size = extent.surface_size();
        SurfaceConfig {
            role: SurfaceRole::Layer,
            edge: Some(Edge::Top),
            layer: MeshLayer::Overlay,
            size_policy: LayerSurfaceSizePolicy::Fixed,
            extent,
            wire_size: LayerWireSize::fixed(surface_size.0, surface_size.1)
                .expect("fixed wire size"),
            exclusive_zone: 0,
            keyboard_mode: KeyboardMode::OnDemand,
            namespace: "@mesh/settings".into(),
            margin_top,
            margin_right: 0,
            margin_bottom: 0,
            margin_left: 0,
            ..SurfaceConfig::default()
        }
    };

    let output = Some((1024, 720));
    let shadow = SurfacePadding {
        left: 48,
        top: 12,
        right: 48,
        bottom: 72,
    };

    // Unclamped first configure (before wl_surface::enter) vs clamped follow-up
    // once sway has already configured 1024x720: must not clear `configured`.
    let initial_unclamped = make_settings_cfg((1280, 880), SurfacePadding::default(), 0);
    let clamped_full = clamp_surface_config_to_output(
        make_settings_cfg((1280, 880), shadow, 12),
        output,
    );
    assert_eq!(clamped_full.surface_size(), (1024, 720));
    assert_eq!(clamped_full.content_size(), (1024, 720));
    assert_eq!(clamped_full.margin_top, 0);
    assert!(
        !layer_config_invalidates_configured(
            &initial_unclamped,
            KeyboardMode::OnDemand,
            &clamped_full,
            KeyboardMode::OnDemand,
            true,
            (1024, 720),
            (true, true),
        ),
        "clamping down to the already-configured 1024x720 geometry must not clear configured"
    );
    assert_eq!(
        content_input_region((1024, 720), clamped_full.content_size(), clamped_full.padding(), false),
        None,
        "a surface whose content fills the clamped 1024x720 extent must accept input everywhere"
    );

    // Settings sized to 1000x632 with shadow reserve -> clamped to 1024x716.
    // The reserve gives way before content shrinks, and input origin clamps
    // from left=48 to x=24 to match the shell's clamped `content_origin`.
    let clamped_with_reserve = clamp_surface_config_to_output(
        make_settings_cfg((1000, 632), shadow, 0),
        output,
    );
    assert_eq!(clamped_with_reserve.surface_size(), (1024, 716));
    assert_eq!(clamped_with_reserve.content_size(), (1000, 632));
    assert_eq!(
        content_input_region(
            (1024, 716),
            clamped_with_reserve.content_size(),
            clamped_with_reserve.padding(),
            false,
        ),
        Some(DamageRect {
            x: 24,
            y: 12,
            width: 1000,
            height: 632,
        })
    );

    // Under a 56px top bar, sway clamps usable height to 664. Changing the
    // requested height from 720 to 716 still exceeds 664, so sway skips a new
    // configure and `configured` must remain true.
    assert!(!layer_config_invalidates_configured(
        &clamped_full,
        KeyboardMode::OnDemand,
        &clamped_with_reserve,
        KeyboardMode::OnDemand,
        true,
        (1024, 664),
        (true, true),
    ));

    // Actually shrinking below the compositor-configured height still requires
    // a fresh configure.
    let smaller = clamp_surface_config_to_output(
        make_settings_cfg((1000, 500), SurfacePadding::default(), 0),
        output,
    );
    assert!(layer_config_invalidates_configured(
        &clamped_with_reserve,
        KeyboardMode::OnDemand,
        &smaller,
        KeyboardMode::OnDemand,
        true,
        (1024, 664),
        (true, true),
    ));

    // Normal unconstrained growth still requires a fresh configure.
    let grown = make_settings_cfg((480, 56), SurfacePadding::default(), 0);
    let small = make_settings_cfg((320, 56), SurfacePadding::default(), 0);
    assert!(layer_config_invalidates_configured(
        &small,
        KeyboardMode::OnDemand,
        &grown,
        KeyboardMode::OnDemand,
        true,
        (320, 56),
        (true, true),
    ));
}

#[test]
fn moving_a_layer_without_resizing_it_does_not_wait_for_a_configure() {
    let mut rail = base_cfg();
    rail.edge = Some(Edge::Left);
    set_requested_size(&mut rail, (74, 0), SurfacePadding::default());
    let waits = |next: &SurfaceConfig| {
        assert_ne!(
            protocol::layer_protocol_geometry(&rail),
            protocol::layer_protocol_geometry(next),
            "the change reaches the compositor"
        );
        layer_config_invalidates_configured(
            &rail,
            rail.keyboard_mode,
            next,
            next.keyboard_mode,
            true,
            (74, 1048),
            (true, true),
        )
    };

    let mut opposite = rail.clone();
    opposite.edge = Some(Edge::Right);
    assert!(!waits(&opposite), "Hyprland answers no configure of the same size");

    let mut inset = rail.clone();
    inset.margin_left += 16;
    assert!(!waits(&inset));

    let mut wider = opposite.clone();
    set_requested_size(&mut wider, (96, 0), SurfacePadding::default());
    assert!(waits(&wider), "a new size is still granted by the compositor");
}
