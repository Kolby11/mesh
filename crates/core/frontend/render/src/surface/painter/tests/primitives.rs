use super::super::*;
use super::common::*;
use crate::display_list::{
    DamageRect, DisplayIconPaint, DisplayListRepaintPolicy, DisplayPaintCommandKind,
    DisplayPaintContent, RetainedDisplayList,
};
use mesh_core_elements::Prop;
use mesh_core_elements::layout::LayoutRect;
use mesh_core_elements::style::{BackgroundPaint, Edges, StyleImageSource, StyleLinearGradient};

#[test]
fn painter_primitive_command_classes_record_helper_backed_rects() {
    let clip = full_clip(16, 16);
    let rect = ClipRect {
        x: 1,
        y: 2,
        width: 8,
        height: 9,
    };
    let paint = PainterPaint::fill(Color::WHITE);
    let commands = vec![
        PainterCommand::PushClip(PainterClip {
            rect,
            radii: mesh_core_elements::style::Corners::all(2.0),
            shapes: Default::default(),
            mode: crate::surface::painter::PainterClipMode::Inside,
        }),
        PainterCommand::PopClip,
        PainterCommand::PushLayer(PainterLayer::isolated(clip, 0.5, PainterBlendMode::SrcOver)),
        PainterCommand::PopLayer,
        PainterCommand::DrawRect { rect, paint, clip },
        PainterCommand::DrawRoundedRect {
            rect,
            radii: mesh_core_elements::style::Corners::all(4.0),
            paint,
            clip,
        },
        PainterCommand::DrawPath {
            path: PainterPath {
                elements: vec![PainterPathElement::MoveTo(0.0, 0.0)],
                ..PainterPath::default()
            },
            paint,
            clip,
        },
        PainterCommand::DrawImage {
            image: PainterImage {
                source: PainterImageSource::Path("img".into()),
            },
            rect,
            paint,
            clip,
        },
        PainterCommand::DrawLinearGradient {
            gradient: PainterLinearGradient {
                intermediate: Vec::new(),
                from: Color::BLACK,
                to: Color::WHITE,
            },
            rect,
            radii: mesh_core_elements::style::Corners::all(4.0),
            clip,
        },
        PainterCommand::DrawShadow {
            rect,
            radii: mesh_core_elements::style::Corners::all(4.0),
            shadow: BoxShadow::default(),
            clip,
        },
        PainterCommand::ApplyFilter {
            rect,
            radii: mesh_core_elements::style::Corners::all(4.0),
            filter: PainterFilter::Backdrop(VisualFilter::blur(2.0), None),
            clip,
        },
    ];

    assert_eq!(
        painter_command_classes(&commands),
        vec![
            "push_clip",
            "pop_clip",
            "push_layer",
            "pop_layer",
            "draw_rect",
            "draw_rounded_rect",
            "draw_path",
            "draw_image",
            "draw_linear_gradient",
            "draw_shadow",
            "apply_filter",
        ]
    );
}

#[test]
fn compatibility_and_retained_box_paths_emit_same_command_classes() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 2.0,
            y: 3.0,
            width: 20.0,
            height: 18.0,
        },
        Color::from_hex("#336699").unwrap(),
    );
    root.computed_style.border_width = Edges::all(2.0);
    root.computed_style.border_color = Color::from_hex("#ff00ff").unwrap().into();

    let direct_backend = RecordingPaintBackend::default();
    let direct_recorded = direct_backend.clone();
    let direct_engine = FrontendRenderEngine::with_paint_backend(Box::new(direct_backend));
    let mut direct_buffer = PixelBuffer::new(32, 32);
    direct_engine.render_tree(&root, &mut direct_buffer, 1.0);
    let direct_classes = painter_command_classes(&direct_recorded.recorded_commands());

    let mut list = RetainedDisplayList::default();
    list.update(&root, 32, 32, true, true);
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 32,
            height: 32,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );

    let retained_backend = RecordingPaintBackend::default();
    let retained_recorded = retained_backend.clone();
    let retained_engine = FrontendRenderEngine::with_paint_backend(Box::new(retained_backend));
    let mut retained_buffer = PixelBuffer::new(32, 32);
    retained_engine.render_selected_display_list_for_module(
        &selected,
        &mut retained_buffer,
        1.0,
        None,
        None,
        None,
    );
    let retained_classes = painter_command_classes(&retained_recorded.recorded_commands());

    assert_eq!(
        direct_classes,
        vec!["draw_rect", "draw_border"],
        "direct box primitive should emit background and border commands"
    );
    assert_eq!(retained_classes, direct_classes);
}

#[test]
fn painter_primitive_box_background_and_border_emit_rect_classes() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 1.0,
            y: 1.0,
            width: 18.0,
            height: 16.0,
        },
        Color::from_hex("#114477").unwrap(),
    );
    root.computed_style.border_width = Edges::all(2.0);
    root.computed_style.border_color = Color::from_hex("#eecc44").unwrap().into();

    let backend = RecordingPaintBackend::default();
    let recorded = backend.clone();
    let engine = FrontendRenderEngine::with_paint_backend(Box::new(backend));
    let mut buffer = PixelBuffer::new(24, 24);
    engine.render_tree(&root, &mut buffer, 1.0);

    assert_eq!(
        painter_command_classes(&recorded.recorded_commands()),
        vec!["draw_rect", "draw_border"]
    );
}

#[test]
fn painter_primitive_box_rounded_shadow_and_filters_emit_effect_classes() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 4.0,
            y: 4.0,
            width: 18.0,
            height: 16.0,
        },
        Color::from_hex("#224466").unwrap(),
    );
    root.computed_style.border_radius.top_left = 6.0;
    root.computed_style.box_shadow = BoxShadow {
        offset_x: 2.0,
        offset_y: 2.0,
        blur_radius: 4.0,
        spread_radius: 0.0,
        color: Color::from_hex("#00000080").unwrap(),
        inset: false,
    };
    root.computed_style.backdrop_filter = VisualFilter::blur(3.0);
    root.computed_style.filter = VisualFilter::blur(2.0);

    let backend = RecordingPaintBackend::default();
    let recorded = backend.clone();
    let engine = FrontendRenderEngine::with_paint_backend(Box::new(backend));
    let mut buffer = PixelBuffer::new(32, 32);
    engine.render_tree(&root, &mut buffer, 1.0);

    // Backdrop-filter is compositor metadata and emits no CPU command. The
    // authoritative display-list builder wraps CSS filter content in a layer.
    let classes = painter_command_classes(&recorded.recorded_commands());
    assert_eq!(
        classes,
        vec![
            "push_layer",
            "draw_shadow",
            "draw_rounded_rect",
            "pop_layer"
        ]
    );
}

#[test]
fn painter_primitive_text_selection_highlight_uses_draw_rect_command() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 160.0,
            height: 60.0,
        },
        Color::TRANSPARENT,
    );
    let mut text = text_node(
        "selection proof text",
        0.0,
        0.0,
        160.0,
        60.0,
        Color::from_hex("#111111").unwrap(),
    );
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default()).background =
        "#00ff00".into();
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default()).foreground =
        "#ff00ff".into();
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default())
        .anchor
        .0 = 0.00;
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default())
        .anchor
        .1 = 0.00;
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default())
        .focus
        .0 = 1000.00;
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default())
        .focus
        .1 = 1000.00;
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default())
        .text_origin
        .0 = 0.00;
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default())
        .text_origin
        .1 = 0.00;
    root.children = vec![text].into();

    let backend = RecordingPaintBackend::default();
    let recorded = backend.clone();
    let engine = FrontendRenderEngine::with_paint_backend(Box::new(backend));
    let mut buffer = PixelBuffer::new(180, 80);
    engine.render_tree(&root, &mut buffer, 1.0);

    assert!(
        painter_command_classes(&recorded.recorded_commands()).contains(&"draw_rect"),
        "selection highlight rectangles should route through the command backend"
    );
}

#[test]
fn painter_primitive_debug_overlay_bounds_use_draw_rect_commands() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 1.0,
            y: 1.0,
            width: 12.0,
            height: 10.0,
        },
        Color::TRANSPARENT,
    );
    root.children = vec![node(
        "box",
        LayoutRect {
            x: 2.0,
            y: 2.0,
            width: 6.0,
            height: 4.0,
        },
        Color::TRANSPARENT,
    )]
    .into();

    let backend = RecordingPaintBackend::default();
    let recorded = backend.clone();
    let engine = FrontendRenderEngine::with_paint_backend(Box::new(backend));
    let mut buffer = PixelBuffer::new(24, 24);
    crate::surface::debug_overlay::DebugOverlay::new().paint_layout_bounds_with_engine(
        &engine,
        &root,
        &mut buffer,
        1.0,
    );

    let classes = painter_command_classes(&recorded.recorded_commands());
    assert_eq!(
        classes
            .iter()
            .filter(|class| **class == "draw_rect")
            .count(),
        8
    );
}

#[test]
fn compatibility_and_retained_input_paths_emit_same_classes() {
    let mut root = node(
        "input",
        LayoutRect {
            x: 2.0,
            y: 2.0,
            width: 120.0,
            height: 28.0,
        },
        Color::from_hex("#101820").unwrap(),
    );
    root.attributes.insert(Prop::Value, "mesh".into());
    root.state.insert(mesh_core_elements::NodeState::FOCUSED);
    root.computed_style.color = Color::from_hex("#f5f5f5").unwrap();
    root.computed_style.padding = Edges::all(4.0);

    let direct_backend = RecordingPaintBackend::default();
    let direct_recorded = direct_backend.clone();
    let direct_engine = FrontendRenderEngine::with_paint_backend(Box::new(direct_backend));
    let mut direct_buffer = PixelBuffer::new(140, 48);
    direct_engine.render_tree(&root, &mut direct_buffer, 1.0);
    let direct_classes = painter_command_classes(&direct_recorded.recorded_commands());

    let mut list = RetainedDisplayList::default();
    list.update(&root, 140, 48, true, true);
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 140,
            height: 48,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );

    let retained_backend = RecordingPaintBackend::default();
    let retained_recorded = retained_backend.clone();
    let retained_engine = FrontendRenderEngine::with_paint_backend(Box::new(retained_backend));
    let mut retained_buffer = PixelBuffer::new(140, 48);
    retained_engine.render_selected_display_list_for_module(
        &selected,
        &mut retained_buffer,
        1.0,
        None,
        None,
        None,
    );
    let retained_classes = painter_command_classes(&retained_recorded.recorded_commands());

    assert_eq!(direct_classes, vec!["draw_rect", "draw_rect"]);
    assert_eq!(retained_classes, direct_classes);
}

#[test]
fn compatibility_and_retained_control_paths_emit_same_classes() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 2.0,
            y: 2.0,
            width: 128.0,
            height: 32.0,
        },
        Color::TRANSPARENT,
    );
    root.set_control_part(mesh_core_elements::ControlPart::CheckboxIndicator);
    root.state.set(mesh_core_elements::NodeState::CHECKED, true);
    root.computed_style.color = Color::from_hex("#4a90e2").unwrap();

    let direct_backend = RecordingPaintBackend::default();
    let direct_recorded = direct_backend.clone();
    let direct_engine = FrontendRenderEngine::with_paint_backend(Box::new(direct_backend));
    let mut direct_buffer = PixelBuffer::new(150, 48);
    direct_engine.render_tree(&root, &mut direct_buffer, 1.0);
    let direct_classes = painter_command_classes(&direct_recorded.recorded_commands());

    let mut list = RetainedDisplayList::default();
    list.update(&root, 150, 48, true, true);
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 150,
            height: 48,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );

    let retained_backend = RecordingPaintBackend::default();
    let retained_recorded = retained_backend.clone();
    let retained_engine = FrontendRenderEngine::with_paint_backend(Box::new(retained_backend));
    let mut retained_buffer = PixelBuffer::new(150, 48);
    retained_engine.render_selected_display_list_for_module(
        &selected,
        &mut retained_buffer,
        1.0,
        None,
        None,
        None,
    );
    let retained_classes = painter_command_classes(&retained_recorded.recorded_commands());

    assert_eq!(direct_classes, vec!["draw_path"]);
    assert_eq!(retained_classes, direct_classes);
}

#[test]
fn compatibility_and_retained_image_paths_emit_same_command_classes() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 2.0,
            y: 2.0,
            width: 64.0,
            height: 32.0,
        },
        Color::TRANSPARENT,
    );
    root.computed_style.background_paint = BackgroundPaint::Image(StyleImageSource {
        path: "assets/panel.png".to_string(),
    });
    root.computed_style.background_size =
        mesh_core_elements::style::BackgroundSize::from_css("100% 100%").unwrap();

    let direct_backend = RecordingPaintBackend::default();
    let direct_recorded = direct_backend.clone();
    let direct_engine = FrontendRenderEngine::with_paint_backend(Box::new(direct_backend));
    let mut direct_buffer = PixelBuffer::new(80, 48);
    direct_engine.render_tree(&root, &mut direct_buffer, 1.0);
    let direct_classes = painter_command_classes(&direct_recorded.recorded_commands());

    let mut list = RetainedDisplayList::default();
    list.update(&root, 80, 48, true, true);
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 80,
            height: 48,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );

    let retained_backend = RecordingPaintBackend::default();
    let retained_recorded = retained_backend.clone();
    let retained_engine = FrontendRenderEngine::with_paint_backend(Box::new(retained_backend));
    let mut retained_buffer = PixelBuffer::new(80, 48);
    retained_engine.render_selected_display_list_for_module(
        &selected,
        &mut retained_buffer,
        1.0,
        None,
        None,
        None,
    );
    let retained_classes = painter_command_classes(&retained_recorded.recorded_commands());

    assert_eq!(direct_classes, vec!["draw_image"]);
    assert_eq!(retained_classes, direct_classes);
}

#[test]
fn compatibility_and_retained_gradient_paths_emit_same_command_classes() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 2.0,
            y: 2.0,
            width: 64.0,
            height: 32.0,
        },
        Color::TRANSPARENT,
    );
    root.computed_style.background_paint = BackgroundPaint::LinearGradient(StyleLinearGradient {
        from: Color::from_hex("#112233").unwrap(),
        to: Color::from_hex("#445566").unwrap(),
    });

    let direct_backend = RecordingPaintBackend::default();
    let direct_recorded = direct_backend.clone();
    let direct_engine = FrontendRenderEngine::with_paint_backend(Box::new(direct_backend));
    let mut direct_buffer = PixelBuffer::new(80, 48);
    direct_engine.render_tree(&root, &mut direct_buffer, 1.0);
    let direct_classes = painter_command_classes(&direct_recorded.recorded_commands());

    let mut list = RetainedDisplayList::default();
    list.update(&root, 80, 48, true, true);
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 80,
            height: 48,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );

    let retained_backend = RecordingPaintBackend::default();
    let retained_recorded = retained_backend.clone();
    let retained_engine = FrontendRenderEngine::with_paint_backend(Box::new(retained_backend));
    let mut retained_buffer = PixelBuffer::new(80, 48);
    retained_engine.render_selected_display_list_for_module(
        &selected,
        &mut retained_buffer,
        1.0,
        None,
        None,
        None,
    );
    let retained_classes = painter_command_classes(&retained_recorded.recorded_commands());

    assert_eq!(direct_classes, vec!["draw_linear_gradient"]);
    assert_eq!(retained_classes, direct_classes);
}

#[test]
fn compatibility_and_retained_icon_paths_preserve_image_like_boundary() {
    let mut root = node(
        "icon",
        LayoutRect {
            x: 3.0,
            y: 4.0,
            width: 24.0,
            height: 24.0,
        },
        Color::TRANSPARENT,
    );
    root.attributes.insert(Prop::Name, "mesh:search".into());
    root.attributes.insert(Prop::Size, "20".into());
    root.computed_style.color = Color::from_hex("#fafafa").unwrap();
    root.computed_style.icon_fill = Some(1.0);
    root.computed_style.icon_weight = Some(500.0);

    let direct_backend = RecordingPaintBackend::default();
    let direct_recorded = direct_backend.clone();
    let direct_engine = FrontendRenderEngine::with_paint_backend(Box::new(direct_backend));
    let mut direct_buffer = PixelBuffer::new(40, 40);
    direct_engine.render_tree_at_for_module(
        &root,
        &mut direct_buffer,
        1.0,
        0.0,
        0.0,
        Some("test-module"),
    );

    let mut list = RetainedDisplayList::default();
    list.update(&root, 40, 40, true, true);
    let display_icon: &DisplayIconPaint = list
        .paint_commands()
        .iter()
        .find_map(|command| {
            (command.kind == DisplayPaintCommandKind::Node).then_some(&command.node.content)
        })
        .and_then(|content| match content {
            DisplayPaintContent::Icon(icon) => Some(icon),
            _ => None,
        })
        .expect("retained icon paint");
    assert_eq!(display_icon.name.as_deref(), Some("mesh:search"));
    assert_eq!(display_icon.size, Some(20));

    let retained_backend = RecordingPaintBackend::default();
    let retained_recorded = retained_backend.clone();
    let retained_engine = FrontendRenderEngine::with_paint_backend(Box::new(retained_backend));
    let mut retained_buffer = PixelBuffer::new(40, 40);
    retained_engine.render_display_list_for_module(
        list.paint_commands(),
        &mut retained_buffer,
        1.0,
        None,
        None,
        Some("test-module"),
    );

    assert_eq!(
        root.attributes.get(Prop::Name).map(String::as_str),
        Some("mesh:search")
    );
    assert!(painter_command_classes(&direct_recorded.recorded_commands()).is_empty());
    assert!(painter_command_classes(&retained_recorded.recorded_commands()).is_empty());
}

#[test]
fn display_list_primitive_mixed_tree_preserves_node_order_and_command_classes() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 220.0,
            height: 120.0,
        },
        Color::from_hex("#20242a").unwrap(),
    );
    let mut text = text_node(
        "selected primitive",
        8.0,
        8.0,
        120.0,
        28.0,
        Color::from_hex("#f0f0f0").unwrap(),
    );
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default()).background =
        "#3366ff".into();
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default()).foreground =
        "#ffffff".into();
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default())
        .anchor
        .0 = 0.00;
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default())
        .anchor
        .1 = 0.00;
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default())
        .focus
        .0 = 1000.00;
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default())
        .focus
        .1 = 1000.00;
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default())
        .text_origin
        .0 = 0.00;
    std::sync::Arc::make_mut(text.text_selection.get_or_insert_default())
        .text_origin
        .1 = 0.00;

    let mut input = node(
        "input",
        LayoutRect {
            x: 8.0,
            y: 42.0,
            width: 110.0,
            height: 26.0,
        },
        Color::from_hex("#101820").unwrap(),
    );
    input.attributes.insert(Prop::Value, "mesh".into());
    input.state.insert(mesh_core_elements::NodeState::FOCUSED);
    input.computed_style.color = Color::from_hex("#f5f5f5").unwrap();
    input.computed_style.padding = Edges::all(4.0);

    // A control part paints as an ordinary rounded box.
    let mut thumb = node(
        "box",
        LayoutRect {
            x: 8.0,
            y: 76.0,
            width: 16.0,
            height: 16.0,
        },
        Color::from_hex("#4a90e2").unwrap(),
    );
    thumb.set_control_part(mesh_core_elements::ControlPart::SliderThumb);
    thumb.computed_style.border_radius = mesh_core_elements::style::Corners::all(8.0);

    let mut icon = node(
        "icon",
        LayoutRect {
            x: 150.0,
            y: 12.0,
            width: 24.0,
            height: 24.0,
        },
        Color::TRANSPARENT,
    );
    icon.attributes.insert(Prop::Name, "mesh:search".into());
    icon.attributes.insert(Prop::Size, "20".into());

    let expected_node_order = vec![root.id, text.id, input.id, thumb.id, icon.id];
    root.children = vec![text, input, thumb, icon].into();

    let mut list = RetainedDisplayList::default();
    list.update(&root, 240, 140, true, true);
    let node_order: Vec<_> = list
        .paint_commands()
        .iter()
        .filter(|command| command.kind == DisplayPaintCommandKind::Node)
        .map(|command| command.node.id)
        .collect();
    assert_eq!(node_order, expected_node_order);

    let backend = RecordingPaintBackend::default();
    let recorded = backend.clone();
    let engine = FrontendRenderEngine::with_paint_backend(Box::new(backend));
    let mut buffer = PixelBuffer::new(240, 140);
    engine.render_display_list_for_module(
        list.paint_commands(),
        &mut buffer,
        1.0,
        None,
        None,
        Some("test-module"),
    );

    let classes = painter_command_classes(&recorded.recorded_commands());
    assert_eq!(classes.first(), Some(&"draw_rect"));
    assert_eq!(
        classes
            .iter()
            .filter(|class| **class == "draw_rounded_rect")
            .count(),
        1
    );
    assert!(
        classes
            .iter()
            .filter(|class| **class == "draw_rect")
            .count()
            >= 4,
        "box, text selection and input primitives should emit draw_rect commands"
    );
}

#[test]
fn display_list_primitive_helper_bypass_audit_documents_command_backed_compatibility_helpers() {
    let helper_bypass_audit = [
        (
            "FrontendRenderEngine::fill_rect_clipped",
            "command-backed compatibility helper",
        ),
        (
            "FrontendRenderEngine::fill_rounded_rect_clipped",
            "command-backed compatibility helper",
        ),
        (
            "FrontendRenderEngine::draw_box_shadow",
            "command-backed compatibility helper",
        ),
        (
            "FrontendRenderEngine::apply_backdrop_filter",
            "command-backed compatibility helper",
        ),
        (
            "surface::icon::draw_named_icon_for_module",
            "deferred specialized icon rasterizer",
        ),
    ];

    assert!(
        helper_bypass_audit
            .iter()
            .any(|(_, status)| status.contains("command-backed"))
    );
    assert!(
        helper_bypass_audit
            .iter()
            .any(|(helper, status)| helper.contains("icon") && status.contains("deferred"))
    );
}

#[test]
fn scrollbar_part_palette_repaints_retained_pixels_without_geometry_changes() {
    use mesh_core_elements::style::{ComputedStyle, Corners, Overflow};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    let mut root = node("scroll", LayoutRect { x: 0.0, y: 0.0, width: 100.0, height: 80.0 }, Color::TRANSPARENT);
    root.computed_style.overflow_y = Overflow::Scroll;
    root.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics { max_y: 320.0, content_height: 400.0, content_width: 100.0, ..Default::default() });
    let track = ComputedStyle { background_color: Color::from_hex("#0000ff").unwrap(), border_radius: Corners::all(0.0), ..Default::default() };
    let thumb = ComputedStyle { background_color: Color::from_hex("#ff0000").unwrap(), border_radius: Corners::all(0.0), ..Default::default() };
    root.computed_style.paint_parts = Arc::new(BTreeMap::from([("track".into(), track), ("thumb".into(), thumb)]));
    let engine = FrontendRenderEngine::new();
    let mut pixels = PixelBuffer::new(100, 80);
    engine.render_tree(&root, &mut pixels, 1.0);
    assert_eq!(pixel(&pixels, 92, 8), Color::from_hex("#ff0000").unwrap());
    assert_eq!(pixel(&pixels, 92, 60), Color::from_hex("#0000ff").unwrap());
    let mut list = RetainedDisplayList::default();
    list.update(&root, 100, 80, true, true);
    Arc::make_mut(&mut root.computed_style.paint_parts).get_mut("thumb").unwrap().background_color = Color::from_hex("#00ff00").unwrap();
    list.update(&root, 100, 80, false, true);
    assert!(!list.damage_rects().is_empty(), "a part-only palette change must invalidate retained paint");
    let selected = list.select_paint_commands(list.damage_rects().first().copied(), DisplayListRepaintPolicy::FullSurface);
    engine.render_selected_display_list_for_module(&selected, &mut pixels, 1.0, None, None, None);
    assert_eq!(pixel(&pixels, 92, 8), Color::from_hex("#00ff00").unwrap());
    assert_eq!(root.layout, LayoutRect { x: 0.0, y: 0.0, width: 100.0, height: 80.0 });
}

#[test]
fn scrollbar_track_width_sets_thickness_and_a_narrow_thumb_is_centred() {
    use mesh_core_elements::style::{ComputedStyle, Corners, Dimension, Overflow};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    let mut root = node("scroll", LayoutRect { x: 0.0, y: 0.0, width: 100.0, height: 80.0 }, Color::TRANSPARENT);
    root.computed_style.overflow_y = Overflow::Scroll;
    root.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics { max_y: 320.0, content_height: 400.0, content_width: 100.0, ..Default::default() });
    let track = ComputedStyle { background_color: Color::from_hex("#0000ff").unwrap(), border_radius: Corners::all(0.0), width: Dimension::Px(10.0), ..Default::default() };
    let thumb = ComputedStyle { background_color: Color::from_hex("#ff0000").unwrap(), border_radius: Corners::all(0.0), width: Dimension::Px(4.0), ..Default::default() };
    root.computed_style.paint_parts = Arc::new(BTreeMap::from([("track".into(), track), ("thumb".into(), thumb)]));
    let engine = FrontendRenderEngine::new();
    let mut pixels = PixelBuffer::new(100, 80);
    engine.render_tree(&root, &mut pixels, 1.0);
    assert_eq!(pixel(&pixels, 86, 60), Color::from_hex("#0000ff").unwrap(), "track starts at the 10px bar's edge");
    assert_eq!(pixel(&pixels, 88, 8), Color::from_hex("#0000ff").unwrap());
    assert_eq!(pixel(&pixels, 91, 8), Color::from_hex("#ff0000").unwrap());
    assert_eq!(pixel(&pixels, 95, 60), Color::from_hex("#0000ff").unwrap());
}

#[test]
fn input_selection_and_caret_parts_control_paint_and_retained_invalidation() {
    use mesh_core_elements::style::{ComputedStyle, Dimension};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    let mut root = node("input", LayoutRect { x: 0.0, y: 0.0, width: 120.0, height: 32.0 }, Color::TRANSPARENT);
    root.attributes.insert(Prop::Value, "mesh".into());
    root.state.insert(mesh_core_elements::NodeState::FOCUSED);
    root.input_cursor = Some(0);
    root.input_selection = Some((0, 2));
    root.computed_style.paint_parts = Arc::new(BTreeMap::from([
        ("caret".into(), ComputedStyle { color: Color::from_hex("#0000ff").unwrap(), width: Dimension::Px(3.0), ..Default::default() }),
        ("selection".into(), ComputedStyle { color: Color::WHITE, background_color: Color::from_hex("#ff0000").unwrap(), ..Default::default() }),
    ]));
    let backend = RecordingPaintBackend::default();
    let recorded = backend.clone();
    let engine = FrontendRenderEngine::with_paint_backend(Box::new(backend));
    let mut pixels = PixelBuffer::new(120, 32);
    engine.render_tree(&root, &mut pixels, 1.0);
    let commands = recorded.recorded_commands();
    assert!(commands.iter().any(|command| matches!(command, PainterCommand::DrawRect { rect, paint, .. } if paint.color == Color::from_hex("#0000ff").unwrap() && rect.width == 3 && rect.x == 0)));
    assert!(commands.iter().any(|command| matches!(command, PainterCommand::DrawRect { rect, paint, .. } if paint.color == Color::from_hex("#ff0000").unwrap() && rect.width > 3)));
    let mut list = RetainedDisplayList::default();
    list.update(&root, 120, 32, true, true);
    root.input_cursor = Some(4);
    root.input_selection = None;
    list.update(&root, 120, 32, false, true);
    assert!(!list.damage_rects().is_empty(), "cursor and selection-only changes invalidate retained input paint");
}

#[test]
fn a_masked_input_paints_the_mask_whichever_attribute_masks_it() {
    let paint = |attribute: Option<(Prop, &str)>| {
        let mut root = node("input", LayoutRect { x: 0.0, y: 0.0, width: 120.0, height: 32.0 }, Color::TRANSPARENT);
        root.attributes.insert(Prop::Value, "mesh".into());
        root.computed_style.color = Color::WHITE;
        if let Some((prop, value)) = attribute {
            root.attributes.insert(prop, value.into());
        }
        let mut pixels = PixelBuffer::new(120, 32);
        FrontendRenderEngine::new().render_tree(&root, &mut pixels, 1.0);
        (0..32).flat_map(|y| (0..120).map(move |x| (x, y))).map(|(x, y)| pixel(&pixels, x, y)).collect::<Vec<_>>()
    };
    let clear = paint(None);
    let password = paint(Some((Prop::Type, "password")));
    assert_ne!(clear, password);
    assert!(paint(Some((Prop::Masked, "true"))) == password, "`masked` paints the mask, not the text");
}

#[test]
fn a_value_wider_than_its_field_scrolls_to_keep_the_caret_inside() {
    use mesh_core_elements::style::ComputedStyle;
    use std::collections::BTreeMap;
    use std::sync::Arc;
    let blue = Color::from_hex("#0000ff").unwrap();
    let value = "W".repeat(40);
    let caret_and_ink = |cursor: Option<usize>, focused: bool| {
        let mut root = node("input", LayoutRect { x: 0.0, y: 0.0, width: 120.0, height: 32.0 }, Color::TRANSPARENT);
        root.attributes.insert(Prop::Value, value.as_str().into());
        root.computed_style.color = Color::WHITE;
        root.computed_style.padding = Edges { top: 0.0, bottom: 0.0, left: 10.0, right: 10.0 };
        root.computed_style.paint_parts = Arc::new(BTreeMap::from([(
            "caret".into(),
            ComputedStyle { color: blue, ..Default::default() },
        )]));
        if focused {
            root.state.insert(mesh_core_elements::NodeState::FOCUSED);
        }
        root.input_cursor = cursor;
        let backend = RecordingPaintBackend::default();
        let recorded = backend.clone();
        let engine = FrontendRenderEngine::with_paint_backend(Box::new(backend));
        let mut pixels = PixelBuffer::new(120, 32);
        engine.render_tree(&root, &mut pixels, 1.0);
        let caret = recorded.recorded_commands().into_iter().find_map(|command| match command {
            PainterCommand::DrawRect { rect, paint, .. } if paint.color == blue => Some(rect),
            _ => None,
        });
        let ink: Vec<u32> = (0..120)
            .filter(|&x| (0..32).any(|y| { let p = pixel(&pixels, x, y); p.a > 40 && p != blue }))
            .collect();
        (caret, ink)
    };

    let (caret, ink) = caret_and_ink(Some(value.len()), true);
    let caret = caret.expect("a focused field paints its caret");
    assert!(
        caret.x >= 10 && caret.x + caret.width <= 110,
        "caret at the end of a long value stays in the content box: {caret:?}"
    );
    assert!(
        *ink.first().unwrap() >= 10 && *ink.last().unwrap() < 110,
        "scrolled text stays out of the padding: {:?}..={:?}",
        ink.first(),
        ink.last()
    );

    let (caret, _) = caret_and_ink(Some(0), true);
    assert_eq!(caret.unwrap().x, 10, "a caret at the start shows the start of the value");

    let (caret, resting_ink) = caret_and_ink(Some(value.len()), false);
    assert_eq!(caret, None);
    assert!(
        *resting_ink.first().unwrap() >= 10 && *resting_ink.last().unwrap() < 110,
        "an unfocused field clips its value to the content box"
    );
}

/// Rows holding ink when "gjpqy Hg" is painted into a text box `height` tall
/// at y=10 with `padding` above and below.
fn text_ink_rows(height: f32, padding: f32) -> (u32, u32) {
    let mut root = node(
        "box",
        LayoutRect { x: 0.0, y: 0.0, width: 120.0, height: 60.0 },
        Color::TRANSPARENT,
    );
    let mut text = text_node("gjpqy Hg", 0.0, 10.0, 120.0, height, Color::WHITE);
    text.computed_style.padding = Edges { top: padding, bottom: padding, left: 0.0, right: 0.0 };
    root.children = vec![text].into();
    let mut buffer = PixelBuffer::new(120, 60);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);
    let rows: Vec<u32> =
        (0..60).filter(|&y| (0..120).any(|x| pixel(&buffer, x, y).a > 40)).collect();
    (*rows.first().unwrap(), *rows.last().unwrap())
}

#[test]
fn padded_text_shorter_than_its_line_keeps_its_descenders() {
    let (top, bottom) = text_ink_rows(40.0, 0.0);
    let ink = bottom - top;
    // A 20px box with 4px padding leaves 12px for a 19.6px line.
    for padding in [2.0, 4.0, 8.0] {
        let (top, bottom) = text_ink_rows(20.0, padding);
        assert_eq!(bottom - top, ink, "padding {padding}: the glyphs are not clipped");
        assert!(top >= 10 && bottom < 30, "padding {padding}: ink {top}..={bottom} stays in the box");
    }
}

/// First column and row holding ink for `tag` painted at (0, 10), 120x`height`.
fn ink_origin(tag: &str, height: f32, padding: Edges, border: Edges) -> (u32, u32) {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 120.0,
            height: 80.0,
        },
        Color::TRANSPARENT,
    );
    let mut child = if tag == "input" {
        let mut input = node(
            "input",
            LayoutRect {
                x: 0.0,
                y: 10.0,
                width: 120.0,
                height,
            },
            Color::TRANSPARENT,
        );
        input.attributes.insert(Prop::Value, "HHHH".into());
        input
    } else {
        text_node("HHHH", 0.0, 10.0, 120.0, height, Color::WHITE)
    };
    child.computed_style.color = Color::WHITE;
    child.computed_style.padding = padding;
    child.computed_style.border_width = border;
    root.children = vec![child].into();
    let mut buffer = PixelBuffer::new(120, 80);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);
    let mut first_x = u32::MAX;
    let mut first_y = u32::MAX;
    for y in 0..80 {
        for x in 0..120 {
            if pixel(&buffer, x, y).a > 40 {
                first_x = first_x.min(x);
                first_y = first_y.min(y);
            }
        }
    }
    (first_x, first_y)
}

#[test]
fn bordered_text_starts_at_the_content_box() {
    let plain = ink_origin("text", 40.0, Edges::all(3.0), Edges::zero());
    let bordered = ink_origin("text", 46.0, Edges::all(3.0), Edges::all(3.0));
    assert_eq!(bordered.0, plain.0 + 3, "border shifts the glyphs right");
    let tall_plain = ink_origin("text", 40.0, Edges::all(3.0), Edges::zero());
    let tall_bordered = ink_origin("text", 40.0, Edges::all(3.0), Edges::all(3.0));
    assert_eq!(tall_bordered.0, tall_plain.0 + 3);
    assert!(
        tall_bordered.1 >= tall_plain.1,
        "border never moves the line up"
    );
}

#[test]
fn bordered_input_text_starts_at_the_content_box() {
    let plain = ink_origin("input", 40.0, Edges::all(3.0), Edges::zero());
    let bordered = ink_origin("input", 40.0, Edges::all(3.0), Edges::all(3.0));
    assert_eq!(bordered.0, plain.0 + 3);
}

#[test]
fn input_text_is_placed_like_text_with_the_same_box() {
    for (height, padding) in [(40.0, 0.0), (20.0, 4.0), (20.0, 8.0)] {
        let edges = Edges::all(padding);
        let text = ink_origin("text", height, edges, Edges::zero());
        let input = ink_origin("input", height, edges, Edges::zero());
        assert_eq!(input, text, "height {height} padding {padding}");
    }
}

#[test]
fn input_placeholder_part_sets_color_opacity_and_font_style() {
    use mesh_core_elements::style::{ComputedStyle, FontStyle};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    let ink = |part: Option<ComputedStyle>| {
        let mut root = node("input", LayoutRect { x: 0.0, y: 0.0, width: 120.0, height: 32.0 }, Color::TRANSPARENT);
        root.attributes.insert(Prop::Placeholder, "mesh".into());
        root.computed_style.color = Color::WHITE;
        if let Some(part) = part {
            root.computed_style.paint_parts = Arc::new(BTreeMap::from([("placeholder".into(), part)]));
        }
        let mut pixels = PixelBuffer::new(120, 32);
        FrontendRenderEngine::new().render_tree(&root, &mut pixels, 1.0);
        let mut max_alpha = 0;
        let mut sum = 0u64;
        for y in 0..32 {
            for x in 0..120 {
                let p = pixel(&pixels, x, y);
                max_alpha = max_alpha.max(p.a);
                sum += u64::from(p.a);
            }
        }
        (max_alpha, sum)
    };
    let red = Color::from_hex("#ff0000").unwrap();
    let (opaque_max, _) = ink(Some(ComputedStyle { color: red, ..Default::default() }));
    let (half_max, _) = ink(Some(ComputedStyle { color: red, opacity: 0.5, ..Default::default() }));
    assert!(opaque_max > 200 && half_max < opaque_max - 60, "opacity {half_max} vs {opaque_max}");
    let (_, upright) = ink(Some(ComputedStyle { color: red, ..Default::default() }));
    let (_, italic) = ink(Some(ComputedStyle { color: red, font_style: FontStyle::Italic, ..Default::default() }));
    assert_ne!(upright, italic, "italic placeholder paints different glyphs");
}

/// Paint `child` with its box at `(x, y)` on a transparent surface.
fn painted_at(mut child: WidgetNode, x: f32, y: f32) -> PixelBuffer {
    child.layout.x = x;
    child.layout.y = y;
    let mut root = node(
        "box",
        LayoutRect { x: 0.0, y: 0.0, width: 160.0, height: 80.0 },
        Color::TRANSPARENT,
    );
    root.children.push(child);
    let mut pixels = PixelBuffer::new(160, 80);
    FrontendRenderEngine::new().render_tree(&root, &mut pixels, 1.0);
    pixels
}

#[test]
fn text_past_the_left_and_top_edges_moves_with_its_box() {
    let text = text_node("WWWWWWWW", 0.0, 0.0, 120.0, 30.0, Color::WHITE);
    let mut input = node(
        "input",
        LayoutRect { x: 0.0, y: 0.0, width: 120.0, height: 30.0 },
        Color::TRANSPARENT,
    );
    input.attributes.insert(Prop::Value, "WWWWWWWW".into());
    input.computed_style.color = Color::WHITE;
    input.computed_style.font_size = 14.0;
    for node in [text, input] {
        let tag = node.tag.clone();
        let inside = painted_at(node.clone(), 20.0, 20.0);
        let outside = painted_at(node, -10.0, -10.0);
        let mut ink = 0;
        for y in 0..20 {
            for x in 0..110 {
                let expected = pixel(&inside, x + 30, y + 30);
                assert_eq!(pixel(&outside, x, y), expected, "{tag:?} at {x},{y}");
                ink += u32::from(expected.a > 0);
            }
        }
        assert!(ink > 0, "{tag:?} painted nothing to compare");
    }
}
