use super::super::super::*;
use super::super::common::*;
use crate::display_list::{DamageRect, DisplayListRepaintPolicy, RetainedDisplayList};
use mesh_core_elements::Prop;
use mesh_core_elements::layout::LayoutRect;
use mesh_core_elements::style::Edges;

#[test]
fn painter_helper_lowering_routes_rect_helper_through_command_backend() {
    let backend = RecordingPaintBackend::default();
    let recorded = backend.clone();
    let engine = FrontendRenderEngine::with_paint_backend(Box::new(backend));
    let mut buffer = PixelBuffer::new(16, 16);
    let rect = ClipRect {
        x: 1,
        y: 2,
        width: 8,
        height: 9,
    };

    engine.fill_rect_clipped(&mut buffer, rect, Color::WHITE, full_clip(16, 16));

    let commands = recorded.recorded_commands();
    assert_eq!(commands.len(), 1);
    assert!(matches!(
        commands[0],
        PainterCommand::DrawRect {
            rect: recorded_rect,
            paint: PainterPaint {
                style: PainterPaintStyle::Fill,
                ..
            },
            ..
        } if recorded_rect == rect
    ));
}

#[test]
fn painter_places_preedit_caret_inside_decorated_composition() {
    let mut input = node(
        "input",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 180.0,
            height: 40.0,
        },
        Color::TRANSPARENT,
    );
    input.computed_style.color = Color::WHITE;
    input.computed_style.font_size = 14.0;
    input.computed_style.line_height = 1.4;
    input.computed_style.padding = Edges::zero();
    input.attributes.insert(Prop::Value, "A🙂候選B".into());
    input.input_preedit.get_or_insert_default().start = 5;
    input.input_preedit.get_or_insert_default().end = 11;
    input.input_preedit.get_or_insert_default().cursor_begin = 5;
    input.input_preedit.get_or_insert_default().cursor_end = 8;
    input.state.insert(mesh_core_elements::NodeState::FOCUSED);

    let backend = RecordingPaintBackend::default();
    let recorded = backend.clone();
    let engine = FrontendRenderEngine::with_paint_backend(Box::new(backend));
    let mut buffer = PixelBuffer::new(180, 40);
    engine.render_tree(&input, &mut buffer, 1.0);

    let rects: Vec<_> = recorded
        .recorded_commands()
        .into_iter()
        .filter_map(|command| match command {
            PainterCommand::DrawRect { rect, .. } => Some(rect),
            _ => None,
        })
        .collect();
    let underline = rects
        .iter()
        .find(|rect| rect.height == 1)
        .expect("preedit underline command");
    let caret = rects
        .iter()
        .find(|rect| rect.width == 2 && rect.height > 1)
        .expect("focused input caret command");
    assert!(caret.x > underline.x);
    assert!(caret.x < underline.x + underline.width);
}

#[test]
fn painter_helper_lowering_routes_effect_helpers_through_command_backend() {
    let backend = RecordingPaintBackend::default();
    let recorded = backend.clone();
    let engine = FrontendRenderEngine::with_paint_backend(Box::new(backend));
    let mut buffer = PixelBuffer::new(32, 32);
    let rect = ClipRect {
        x: 4,
        y: 4,
        width: 12,
        height: 12,
    };
    let clip = full_clip(32, 32);

    engine.fill_rounded_rect_clipped(&mut buffer, rect, 6.0, Color::WHITE, clip);
    engine.execute_painter_commands(
        &mut buffer,
        &[PainterCommand::DrawShadow {
            rect,
            radii: mesh_core_elements::style::Corners::all(6.0),
            shadow: BoxShadow {
                offset_x: 2.0,
                offset_y: 2.0,
                blur_radius: 4.0,
                spread_radius: 1.0,
                color: Color::BLACK,
                inset: false,
            },
            clip,
        }],
    );

    let commands = recorded.recorded_commands();
    assert_eq!(commands.len(), 2);
    assert!(matches!(
        commands[0],
        PainterCommand::DrawRoundedRect { .. }
    ));
    assert!(matches!(commands[1], PainterCommand::DrawShadow { .. }));
}

#[test]
fn painter_backend_diagnostics_are_observable_on_frontend_render_engine() {
    let engine = FrontendRenderEngine::new();
    let mut buffer = PixelBuffer::new(16, 16);
    engine.execute_painter_commands(
        &mut buffer,
        &[PainterCommand::DrawImage {
            image: PainterImage {
                source: PainterImageSource::Path("img".into()),
            },
            rect: full_clip(8, 8),
            paint: PainterPaint::fill(Color::WHITE),
            clip: full_clip(16, 16),
        }],
    );

    let diagnostics = engine.painter_diagnostics();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].backend_id, "skia");
    assert_eq!(diagnostics[0].feature, UnsupportedPainterFeature::Image);

    let snapshot = engine.paint_backend_snapshot();
    assert_eq!(snapshot.backend_id, "skia");
    assert_eq!(snapshot.rollback_authority, "mesh-software-renderer");
    assert!(
        snapshot
            .capabilities
            .iter()
            .any(|capability| capability.feature == "images" && capability.supported)
    );
    assert!(
        snapshot
            .capabilities
            .iter()
            .any(|capability| capability.feature == "text" && !capability.supported)
    );
    assert_eq!(snapshot.recent_diagnostics.len(), 1);
    assert_eq!(snapshot.recent_diagnostics[0].feature, "image");

    engine.clear_painter_diagnostics();
    assert!(engine.painter_diagnostics().is_empty());
    assert!(
        engine
            .paint_backend_snapshot()
            .recent_diagnostics
            .is_empty()
    );
}

#[test]
fn painter_applies_opacity_to_skia_filled_background() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
        },
        Color::WHITE,
    );
    root.computed_style.opacity = 0.5;

    let mut buffer = PixelBuffer::new(24, 24);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    let center = pixel(&buffer, 10, 10);
    assert_eq!(
        center,
        Color {
            r: 255,
            g: 255,
            b: 255,
            a: 128,
        }
    );
}

#[test]
fn painter_draws_box_shadow_outside_node_bounds() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 8.0,
            y: 8.0,
            width: 16.0,
            height: 16.0,
        },
        Color::from_hex("#ffffff").unwrap(),
    );
    root.computed_style.box_shadow = BoxShadow {
        offset_x: 8.0,
        offset_y: 0.0,
        blur_radius: 0.0,
        spread_radius: 0.0,
        color: Color::from_hex("#000000ff").unwrap(),
        inset: false,
    };

    let mut buffer = PixelBuffer::new(40, 32);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    assert_eq!(pixel(&buffer, 12, 12), Color::from_hex("#ffffff").unwrap());
    assert_eq!(pixel(&buffer, 28, 12), Color::from_hex("#000000").unwrap());
}

#[test]
fn painter_blurs_background_fill_beyond_node_bounds() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 12.0,
            y: 12.0,
            width: 16.0,
            height: 16.0,
        },
        Color::from_hex("#000000ff").unwrap(),
    );
    root.computed_style.filter = VisualFilter::blur(4.0);

    let mut buffer = PixelBuffer::new(40, 40);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    assert!(pixel(&buffer, 10, 20).a > 0);
    assert!(pixel(&buffer, 10, 20).a < 255);
    assert_eq!(pixel(&buffer, 0, 0), Color::TRANSPARENT);
}

#[test]
fn retained_display_list_paints_opacity_through_skia_path() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
        },
        Color::WHITE,
    );
    root.computed_style.opacity = 0.5;

    let mut list = RetainedDisplayList::default();
    list.update(&root, 24, 24, false, true);
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 24,
            height: 24,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );

    let mut buffer = PixelBuffer::new(24, 24);
    FrontendRenderEngine::new().render_selected_display_list_for_module(
        &selected,
        &mut buffer,
        1.0,
        None,
        None,
        None,
    );

    let center = pixel(&buffer, 10, 10);
    assert_eq!(
        center,
        Color {
            r: 255,
            g: 255,
            b: 255,
            a: 128,
        }
    );
}

#[test]
fn painter_clips_children_when_overflow_hidden() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        },
        Color::TRANSPARENT,
    );
    root.computed_style.overflow_x = Overflow::Hidden;
    root.computed_style.overflow_y = Overflow::Hidden;
    root.children = vec![node(
        "box",
        LayoutRect {
            x: 8.0,
            y: 0.0,
            width: 8.0,
            height: 10.0,
        },
        Color::from_hex("#00ff00").unwrap(),
    )]
    .into();

    let mut buffer = PixelBuffer::new(20, 12);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    assert_eq!(pixel(&buffer, 9, 5), Color::from_hex("#00ff00").unwrap());
    assert_eq!(pixel(&buffer, 11, 5), Color::TRANSPARENT);
}

#[test]
fn compatibility_tree_painter_omits_explicitly_hidden_descendants() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 24.0,
            height: 24.0,
        },
        Color::TRANSPARENT,
    );
    let mut hidden = node(
        "box",
        LayoutRect {
            x: 4.0,
            y: 4.0,
            width: 12.0,
            height: 12.0,
        },
        Color::from_hex("#00ff00").unwrap(),
    );
    hidden.attributes.insert(Prop::Hidden, "true".into());
    root.children.push(hidden);

    let mut buffer = PixelBuffer::new(24, 24);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    assert_eq!(pixel(&buffer, 8, 8), Color::TRANSPARENT);
}

#[test]
fn painter_orders_children_by_z_index() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 16.0,
        },
        Color::TRANSPARENT,
    );

    let mut bottom = node(
        "box",
        LayoutRect {
            x: 2.0,
            y: 2.0,
            width: 10.0,
            height: 10.0,
        },
        Color::from_hex("#ff0000").unwrap(),
    );
    bottom.computed_style.z_index = 0;
    let mut top = node(
        "box",
        LayoutRect {
            x: 2.0,
            y: 2.0,
            width: 10.0,
            height: 10.0,
        },
        Color::from_hex("#0000ff").unwrap(),
    );
    top.computed_style.z_index = 1;
    root.children = vec![top, bottom].into();

    let mut buffer = PixelBuffer::new(20, 20);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    assert_eq!(pixel(&buffer, 5, 5), Color::from_hex("#0000ff").unwrap());
}

#[test]
fn css_profile_multiple_shadows_paint_first_on_top_and_all_extents() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 8.0,
            y: 8.0,
            width: 16.0,
            height: 16.0,
        },
        Color::WHITE,
    );
    root.computed_style.box_shadow = BoxShadow {
        offset_x: 8.0,
        color: Color::from_css("red").unwrap(),
        ..BoxShadow::NONE
    };
    root.computed_style.additional_box_shadows = vec![BoxShadow {
        offset_x: 16.0,
        color: Color::from_css("blue").unwrap(),
        ..BoxShadow::NONE
    }];
    let mut buffer = PixelBuffer::new(48, 32);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);
    assert_eq!(pixel(&buffer, 12, 12), Color::WHITE);
    assert_eq!(pixel(&buffer, 28, 12), Color::from_css("red").unwrap());
    assert_eq!(pixel(&buffer, 36, 12), Color::from_css("blue").unwrap());
}

#[test]
fn css_profile_multistop_gradient_paints_middle_and_invalidates_cache() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 12.0,
            height: 21.0,
        },
        Color::TRANSPARENT,
    );
    let engine = FrontendRenderEngine::new();
    for middle in ["lime", "yellow"] {
        root.computed_style.background_paint =
            mesh_core_elements::style::BackgroundPaint::MultiStopLinearGradient(vec![
                Color::from_css("red").unwrap(),
                Color::from_css(middle).unwrap(),
                Color::from_css("blue").unwrap(),
            ]);
        let mut buffer = PixelBuffer::new(12, 21);
        engine.render_tree(&root, &mut buffer, 1.0);
        assert_eq!(pixel(&buffer, 6, 10), Color::from_css(middle).unwrap());
    }
}

fn scooped_box(width: f32, height: f32) -> WidgetNode {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        },
        Color::TRANSPARENT,
    );
    root.computed_style.border_radius = mesh_core_elements::style::Corners {
        top_left: 12.0,
        ..mesh_core_elements::style::Corners::zero()
    };
    root.computed_style.corner_shape =
        mesh_core_elements::CornerShapes::from_css("scoop round round round");
    root
}

/// 04 §12.1: a scooped corner's border follows the inward arc.
#[test]
fn painter_strokes_the_border_along_a_scooped_corner() {
    let red = Color::from_hex("#ff0000").unwrap();
    let mut root = scooped_box(40.0, 40.0);
    root.computed_style.border_width = mesh_core_elements::style::Edges::all(2.0);
    root.computed_style.border_color = red.into();

    let mut buffer = PixelBuffer::new(40, 40);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    // In the 12–14px band around the corner point.
    assert_eq!(pixel(&buffer, 12, 4), red);
    assert_eq!(pixel(&buffer, 4, 12), red);
    // Inside the scoop and inside the box: nothing.
    assert_eq!(pixel(&buffer, 5, 5), Color::TRANSPARENT);
    assert_eq!(pixel(&buffer, 20, 20), Color::TRANSPARENT);
    // The straight edges still carry the border past the scoop.
    assert_eq!(pixel(&buffer, 30, 0), red);
    assert_eq!(pixel(&buffer, 0, 30), red);
}

/// `overflow: hidden` clips descendants to the scooped shape. (1, 9) lies
/// inside a round 12px corner but inside the scoop's quarter disc.
#[test]
fn painter_clips_overflow_to_a_scooped_corner() {
    let green = Color::from_hex("#00ff00").unwrap();
    let mut root = scooped_box(40.0, 40.0);
    root.computed_style.overflow_x = Overflow::Hidden;
    root.computed_style.overflow_y = Overflow::Hidden;
    root.children = vec![node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 40.0,
            height: 40.0,
        },
        green,
    )]
    .into();

    let mut buffer = PixelBuffer::new(40, 40);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    assert_eq!(pixel(&buffer, 1, 9).a, 0, "inside the scoop");
    assert_eq!(pixel(&buffer, 9, 1).a, 0, "inside the scoop");
    assert_eq!(pixel(&buffer, 10, 10), green);
    assert_eq!(pixel(&buffer, 39, 0), green);
}

#[test]
fn inset_shadows_paint_over_fill_inside_border_first_on_top() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 8.0,
            y: 8.0,
            width: 32.0,
            height: 32.0,
        },
        Color::WHITE,
    );
    let red = Color::from_css("red").unwrap();
    let blue = Color::from_css("blue").unwrap();
    let style = &mut root.computed_style;
    style.border_radius = Corners::all(8.0);
    style.border_width = Edges::all(2.0);
    style.border_color = Color::BLACK.into();
    style.box_shadow = BoxShadow {
        inset: true,
        offset_x: 4.0,
        color: red,
        ..BoxShadow::NONE
    };
    style.additional_box_shadows = vec![
        BoxShadow {
            inset: true,
            spread_radius: 2.0,
            color: blue,
            ..BoxShadow::NONE
        },
        BoxShadow {
            offset_y: 4.0,
            color: Color::BLACK,
            ..BoxShadow::NONE
        },
    ];
    let mut buffer = PixelBuffer::new(48, 48);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);
    assert_eq!(pixel(&buffer, 7, 24), Color::TRANSPARENT);
    assert_eq!(pixel(&buffer, 9, 24), Color::BLACK);
    assert_eq!(pixel(&buffer, 10, 11), Color::BLACK);
    assert_eq!(pixel(&buffer, 10, 24), red);
    assert_eq!(pixel(&buffer, 13, 24), red);
    assert_eq!(pixel(&buffer, 14, 24), Color::WHITE);
    assert_eq!(pixel(&buffer, 37, 24), blue);
    assert_eq!(pixel(&buffer, 24, 42), Color::BLACK);
}

#[test]
fn inset_shadow_blur_and_spread_change_the_displaced_hole() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 8.0,
            y: 8.0,
            width: 32.0,
            height: 32.0,
        },
        Color::WHITE,
    );
    let engine = FrontendRenderEngine::new();
    let mut paint = |offset_x, spread_radius, blur_radius| {
        root.computed_style.box_shadow = BoxShadow {
            inset: true,
            offset_x,
            offset_y: 0.0,
            spread_radius,
            blur_radius,
            color: Color::BLACK,
        };
        let mut buffer = PixelBuffer::new(48, 48);
        engine.render_tree(&root, &mut buffer, 1.0);
        buffer
    };
    let blurred = paint(0.0, 0.0, 4.0);
    assert_eq!(pixel(&blurred, 7, 24), Color::TRANSPARENT);
    assert!((1..255).contains(&pixel(&blurred, 8, 24).r));
    assert!(pixel(&blurred, 8, 24).r < pixel(&blurred, 11, 24).r);
    assert_eq!(pixel(&blurred, 24, 24), Color::WHITE);
    assert_eq!(pixel(&paint(4.0, -2.0, 0.0), 9, 24), Color::BLACK);
    assert_eq!(pixel(&paint(-4.0, -2.0, 0.0), 9, 24), Color::WHITE);
    assert_eq!(pixel(&paint(0.0, 18.0, 0.0), 24, 24), Color::BLACK);
}

#[test]
fn scaled_inset_and_outer_shadows_match_recorded_scene_geometry() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 8.0,
            y: 8.0,
            width: 16.0,
            height: 16.0,
        },
        Color::WHITE,
    );
    root.computed_style.box_shadow = BoxShadow {
        inset: true,
        offset_x: 2.0,
        color: Color::BLACK,
        ..BoxShadow::NONE
    };
    root.computed_style.additional_box_shadows = vec![BoxShadow {
        offset_x: 2.0,
        color: Color::BLACK,
        ..BoxShadow::NONE
    }];
    crate::prepared_scene::with_images(&Default::default(), || {
        let mut buffer = PixelBuffer::new(64, 64);
        FrontendRenderEngine::new().render_tree(&root, &mut buffer, 2.0);
        assert_eq!(pixel(&buffer, 19, 28), Color::BLACK);
        assert_eq!(pixel(&buffer, 20, 28), Color::WHITE);
        assert_eq!(pixel(&buffer, 51, 28), Color::BLACK);
        assert_eq!(pixel(&buffer, 52, 28), Color::TRANSPARENT);
    });
}

#[test]
fn tooltip_inset_is_inside_the_border_and_fades_with_the_chrome() {
    let backend = RecordingPaintBackend::default();
    let recorded = backend.clone();
    let engine = FrontendRenderEngine::with_paint_backend(Box::new(backend));
    let mut style = TooltipPaintStyle::DEFAULT_DARK;
    style.shadows[0] = BoxShadow {
        inset: true,
        offset_y: 1.0,
        color: Color::WHITE,
        ..BoxShadow::NONE
    };
    engine.set_tooltip_style(style);
    engine.set_tooltip_opacity(0.5);
    let mut buffer = PixelBuffer::new(192, 96);
    engine.render_tooltip("Audio", 20.0, 10.0, &mut buffer, 2.0);
    assert!(recorded.recorded_commands().windows(3).any(|commands| matches!(
        commands,
        [
            PainterCommand::DrawRoundedRect { rect: fill, .. },
            PainterCommand::DrawShadow { rect, shadow, .. },
            PainterCommand::DrawBorder { .. },
        ] if fill == rect && shadow.inset && shadow.offset_y == 2.0 && shadow.color.a == 127
    )));
}
