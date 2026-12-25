use super::super::super::*;
use super::super::common::*;
use mesh_core_elements::layout::LayoutRect;
use mesh_core_elements::style::{Corners, Edges, Overflow};
use std::path::PathBuf;

#[test]
fn skia_shape_rect_fill_uses_command_clip() {
    let mut buffer = PixelBuffer::new(16, 16);
    let mut diagnostics = Vec::new();
    let rect = ClipRect {
        x: 2,
        y: 2,
        width: 10,
        height: 10,
    };
    let clip = ClipRect {
        x: 4,
        y: 4,
        width: 4,
        height: 4,
    };

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawRect {
            rect,
            paint: PainterPaint::fill(Color::from_hex("#ff0000").unwrap()),
            clip,
        }],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(pixel(&buffer, 3, 3), Color::TRANSPARENT);
    assert_eq!(pixel(&buffer, 4, 4), Color::from_hex("#ff0000").unwrap());
    assert_eq!(pixel(&buffer, 7, 7), Color::from_hex("#ff0000").unwrap());
    assert_eq!(pixel(&buffer, 8, 8), Color::TRANSPARENT);
}

#[test]
fn skia_shape_rect_fill_respects_transparency() {
    let mut buffer = PixelBuffer::new(12, 12);
    let mut diagnostics = Vec::new();
    let color = Color {
        r: 20,
        g: 40,
        b: 60,
        a: 128,
    };

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawRect {
            rect: ClipRect {
                x: 2,
                y: 2,
                width: 6,
                height: 6,
            },
            paint: PainterPaint::fill(color),
            clip: full_clip(12, 12),
        }],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(pixel(&buffer, 4, 4), color);
    assert_eq!(pixel(&buffer, 1, 1), Color::TRANSPARENT);
}

#[test]
fn skia_effect_layer_opacity_isolates_child_pixels() {
    let mut buffer = PixelBuffer::new(12, 12);
    let mut diagnostics = Vec::new();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[
            PainterCommand::PushLayer(PainterLayer::isolated(
                full_clip(12, 12),
                0.5,
                PainterBlendMode::SrcOver,
            )),
            PainterCommand::DrawRect {
                rect: ClipRect {
                    x: 2,
                    y: 2,
                    width: 6,
                    height: 6,
                },
                paint: PainterPaint::fill(Color::from_hex("#ff0000").unwrap()),
                clip: full_clip(12, 12),
            },
            PainterCommand::PopLayer,
        ],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let color = pixel(&buffer, 4, 4);
    assert_eq!(color.r, 255);
    assert!((120..=136).contains(&color.a), "{color:?}");
}

#[test]
fn skia_effect_layer_at_zero_opacity_paints_nothing_and_stays_balanced() {
    let mut buffer = PixelBuffer::new(12, 12);
    let mut diagnostics = Vec::new();
    let draw = |x| PainterCommand::DrawRect {
        rect: ClipRect {
            x,
            y: 2,
            width: 3,
            height: 3,
        },
        paint: PainterPaint::fill(Color::from_hex("#ff0000").unwrap()),
        clip: full_clip(12, 12),
    };

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[
            PainterCommand::PushLayer(PainterLayer::isolated(
                full_clip(12, 12),
                0.0,
                PainterBlendMode::SrcOver,
            )),
            draw(2),
            PainterCommand::PopLayer,
            draw(7),
        ],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(pixel(&buffer, 3, 3), Color::TRANSPARENT);
    assert_eq!(pixel(&buffer, 8, 3).r, 255);
}

#[test]
fn skia_effect_layer_blur_expands_painted_pixels() {
    let mut buffer = PixelBuffer::new(24, 24);
    let mut diagnostics = Vec::new();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[
            PainterCommand::PushLayer(PainterLayer::blurred(
                full_clip(24, 24),
                VisualFilter::blur(3.0),
                BlurQuality::default(),
            )),
            PainterCommand::DrawRect {
                rect: ClipRect {
                    x: 8,
                    y: 8,
                    width: 8,
                    height: 8,
                },
                paint: PainterPaint::fill(Color::from_hex("#00ff00").unwrap()),
                clip: full_clip(24, 24),
            },
            PainterCommand::PopLayer,
        ],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(pixel(&buffer, 6, 12).a > 0);
    assert_eq!(pixel(&buffer, 0, 0), Color::TRANSPARENT);
}

#[test]
fn tooltip_chrome_is_drawn_inside_painter_layer() {
    let backend = RecordingPaintBackend::default();
    let recorded = backend.clone();
    let engine = FrontendRenderEngine::with_paint_backend(Box::new(backend));
    let mut buffer = PixelBuffer::new(96, 48);

    engine.render_tooltip("Audio", 20.0, 10.0, &mut buffer, 1.0);

    let commands = recorded.recorded_commands();
    let classes = painter_command_classes(&commands);
    assert!(
        classes.windows(4).any(|window| window
            == [
                "push_layer",
                "draw_rounded_rect",
                "draw_border",
                "pop_layer",
            ]),
        "{classes:?}"
    );
}

#[test]
fn tooltip_geometry_uses_the_configured_font_family() {
    let mut database = fontdb::Database::new();
    database.load_system_fonts();
    SharedTextMeasurer.set_font_database(database);

    let backend = RecordingPaintBackend::default();
    let recorded = backend.clone();
    let engine = FrontendRenderEngine::with_paint_backend(Box::new(backend));
    let font_family = "monospace";
    let text = "mmmmmmmmmmmmmmmmmmmm";
    let mut buffer = PixelBuffer::new(360, 48);

    engine.set_tooltip_font_family(font_family);
    engine.render_tooltip(text, 20.0, 10.0, &mut buffer, 1.0);

    let (text_width, _) =
        SharedTextMeasurer.measure_styled(text, font_family, 12.0, 400, 1.3, Some(320.0));
    let expected_width = text_width.ceil() as i32 + 16;
    let painted_width = recorded
        .recorded_commands()
        .into_iter()
        .find_map(|command| match command {
            PainterCommand::DrawRoundedRect { rect, .. } => Some(rect.width),
            _ => None,
        })
        .expect("tooltip background command");

    assert_eq!(painted_width, expected_width);
}

#[test]
fn tooltip_rounded_corner_outside_shape_stays_transparent_to_underlay() {
    let engine = FrontendRenderEngine::new();
    let mut buffer = PixelBuffer::new(96, 48);
    buffer.clear(Color::WHITE);

    engine.render_tooltip("Audio", 20.0, 10.0, &mut buffer, 1.0);

    assert_eq!(
        pixel(&buffer, 19, 9),
        Color::WHITE,
        "tooltip chrome layer must not prefill pixels outside the rounded corner"
    );
}

#[test]
fn long_tooltip_paints_past_legacy_width_cap() {
    let engine = FrontendRenderEngine::new();
    let mut buffer = PixelBuffer::new(360, 72);
    let underlay = Color::from_hex("#224466").unwrap();
    buffer.clear(underlay);

    engine.render_tooltip(
        "Audio output volume is controlled by the system mixer device",
        8.0,
        10.0,
        &mut buffer,
        1.0,
    );

    assert_ne!(
        pixel(&buffer, 300, 20),
        underlay,
        "long tooltip chrome should extend beyond the old 240px overlay width"
    );
}

#[test]
fn tooltip_clipped_repaint_does_not_mutate_pixels_outside_damage() {
    let engine = FrontendRenderEngine::new();
    let mut buffer = PixelBuffer::new(96, 48);
    let underlay = Color::from_hex("#224466").unwrap();
    buffer.clear(underlay);

    engine.render_tooltip_clipped("Audio", 20.0, 10.0, &mut buffer, 1.0, Some((24, 12, 8, 8)));

    assert_eq!(
        pixel(&buffer, 23, 16),
        underlay,
        "tooltip paint must not touch pixels left of the clipped damage rect"
    );
    assert_eq!(
        pixel(&buffer, 40, 16),
        underlay,
        "tooltip paint must not touch pixels right of the clipped damage rect"
    );
}

/// Pixels outside `clip` that differ between two paints of the same size.
fn changed_outside(before: &PixelBuffer, after: &PixelBuffer, clip: (u32, u32, u32, u32)) -> usize {
    let (x, y, width, height) = clip;
    (0..before.height())
        .flat_map(|py| (0..before.width()).map(move |px| (px, py)))
        .filter(|&(px, py)| !(x..x + width).contains(&px) || !(y..y + height).contains(&py))
        .filter(|&(px, py)| pixel(before, px, py) != pixel(after, px, py))
        .count()
}

#[test]
fn partial_tooltip_and_key_hint_repaints_keep_text_inside_the_clip() {
    let engine = FrontendRenderEngine::new();
    let underlay = Color::from_hex("#224466").unwrap();

    let mut before = PixelBuffer::new(160, 60);
    before.clear(underlay);
    engine.render_tooltip_clipped("Audio volume", 20.0, 10.0, &mut before, 1.0, None);
    let mut after = before.clone();
    let clip = (22, 12, 30, 20);
    engine.render_tooltip_clipped("Audio volume", 20.0, 10.0, &mut after, 1.0, Some(clip));
    assert_eq!(changed_outside(&before, &after, clip), 0, "tooltip text");

    let hints = [KeyHint {
        label: "WWWWWWWW".into(),
        x: 20.0,
        y: 10.0,
        width: 120.0,
        height: 40.0,
    }];
    let paint = |buffer: &mut PixelBuffer, clip| {
        let mut session = PixelCanvasSession::new(buffer);
        engine.render_key_hints_in_session(&hints, KeyHintCorner::TopLeft, &mut session, 1.0, clip);
    };
    let mut before = PixelBuffer::new(160, 60);
    before.clear(underlay);
    paint(&mut before, None);
    let mut after = before.clone();
    let clip = (22, 12, 20, 6);
    paint(&mut after, Some(clip));
    assert_eq!(changed_outside(&before, &after, clip), 0, "key hint text");
}

#[test]
fn skia_effect_linear_gradient_draws_top_and_bottom_colors() {
    let mut buffer = PixelBuffer::new(8, 12);
    let mut diagnostics = Vec::new();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawLinearGradient {
            gradient: PainterLinearGradient {
                intermediate: Vec::new(),
                from: Color::from_hex("#ff0000").unwrap(),
                to: Color::from_hex("#0000ff").unwrap(),
            },
            rect: ClipRect {
                x: 0,
                y: 0,
                width: 8,
                height: 12,
            },
            radii: mesh_core_elements::style::Corners::zero(),
            clip: full_clip(8, 12),
        }],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let top = pixel(&buffer, 4, 1);
    let bottom = pixel(&buffer, 4, 10);
    assert!(top.r > top.b, "{top:?}");
    assert!(bottom.b > bottom.r, "{bottom:?}");
}

#[test]
fn skia_effect_linear_gradient_reuses_shader_for_moving_same_size_rects() {
    super::super::super::backend::reset_gradient_shader_cache_for_tests();
    let mut buffer = PixelBuffer::new(24, 20);
    let mut diagnostics = Vec::new();
    let gradient = PainterLinearGradient {
        intermediate: Vec::new(),
        from: Color::from_hex("#ff0000").unwrap(),
        to: Color::from_hex("#0000ff").unwrap(),
    };

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[
            PainterCommand::DrawLinearGradient {
                gradient: gradient.clone(),
                rect: ClipRect {
                    x: 0,
                    y: 0,
                    width: 8,
                    height: 12,
                },
                radii: mesh_core_elements::style::Corners::zero(),
                clip: full_clip(24, 20),
            },
            PainterCommand::DrawLinearGradient {
                gradient: gradient.clone(),
                rect: ClipRect {
                    x: 12,
                    y: 4,
                    width: 8,
                    height: 12,
                },
                radii: mesh_core_elements::style::Corners::zero(),
                clip: full_clip(24, 20),
            },
        ],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let moved_top = pixel(&buffer, 16, 5);
    let moved_bottom = pixel(&buffer, 16, 14);
    assert!(moved_top.r > moved_top.b, "{moved_top:?}");
    assert!(moved_bottom.b > moved_bottom.r, "{moved_bottom:?}");
    assert_eq!(
        super::super::super::backend::gradient_shader_creations_for_tests(),
        1
    );
}

fn style_gradient(
    geometry: mesh_core_elements::style::GradientGeometry,
    stops: &[(Color, f32)],
) -> mesh_core_elements::style::StyleGradient {
    mesh_core_elements::style::StyleGradient {
        geometry,
        stops: stops
            .iter()
            .map(|(color, position)| mesh_core_elements::style::GradientStop {
                color: *color,
                position: *position,
            })
            .collect(),
        interpolation: None,
    }
}

#[test]
fn skia_effect_gradient_horizontal_angle_ramps_left_to_right() {
    let mut buffer = PixelBuffer::new(12, 8);
    let mut diagnostics = Vec::new();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawGradient {
            gradient: style_gradient(
                mesh_core_elements::style::GradientGeometry::Linear { angle_degrees: 90.0 },
                &[
                    (Color::from_hex("#ff0000").unwrap(), 0.0),
                    (Color::from_hex("#0000ff").unwrap(), 1.0),
                ],
            ),
            rect: ClipRect {
                x: 0,
                y: 0,
                width: 12,
                height: 8,
            },
            radii: mesh_core_elements::style::Corners::zero(),
            clip: full_clip(12, 8),
        }],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let left = pixel(&buffer, 1, 4);
    let right = pixel(&buffer, 10, 4);
    assert!(left.r > left.b, "{left:?}");
    assert!(right.b > right.r, "{right:?}");
    assert_eq!(pixel(&buffer, 1, 1), pixel(&buffer, 1, 7));
}

#[test]
fn skia_effect_gradient_positioned_stops_hold_bands() {
    let mut buffer = PixelBuffer::new(10, 20);
    let mut diagnostics = Vec::new();
    let white = Color::from_hex("#ffffff").unwrap();
    let red = Color::from_hex("#ff0000").unwrap();
    let blue = Color::from_hex("#0000ff").unwrap();

    // Vertical with a hard band: red through 40%, blue from 40%.
    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawGradient {
            gradient: style_gradient(
                mesh_core_elements::style::GradientGeometry::Linear { angle_degrees: 180.0 },
                &[(red, 0.0), (red, 0.4), (blue, 0.4), (blue, 1.0)],
            ),
            rect: ClipRect {
                x: 0,
                y: 0,
                width: 10,
                height: 20,
            },
            radii: mesh_core_elements::style::Corners::zero(),
            clip: full_clip(10, 20),
        }],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(pixel(&buffer, 5, 2), red);
    assert_eq!(pixel(&buffer, 5, 7), red);
    assert_eq!(pixel(&buffer, 5, 13), blue);
    assert_eq!(pixel(&buffer, 5, 18), blue);

    // A mid positioned stop changes the mid colour, not the ends.
    let mut second = PixelBuffer::new(10, 20);
    let mut second_diagnostics = Vec::new();
    SkiaPaintBackend.execute_commands(
        &mut second,
        &[PainterCommand::DrawGradient {
            gradient: style_gradient(
                mesh_core_elements::style::GradientGeometry::Linear { angle_degrees: 180.0 },
                &[(red, 0.0), (white, 0.5), (blue, 1.0)],
            ),
            rect: ClipRect {
                x: 0,
                y: 0,
                width: 10,
                height: 20,
            },
            radii: mesh_core_elements::style::Corners::zero(),
            clip: full_clip(10, 20),
        }],
        &mut second_diagnostics,
    );
    assert!(second_diagnostics.is_empty(), "{second_diagnostics:?}");
    let near_top = pixel(&second, 5, 0);
    assert!(near_top.r == 255 && near_top.g < 25, "{near_top:?}");
    let mid = pixel(&second, 5, 10);
    assert!(
        mid.r > 235 && mid.g > 235 && mid.b == 255,
        "{mid:?} should be near-white at the 50% stop"
    );
    let near_bottom = pixel(&second, 5, 19);
    assert!(near_bottom.b == 255 && near_bottom.r < 25, "{near_bottom:?}");
}

#[test]
fn skia_effect_gradient_radial_paints_center_and_edge_colors() {
    let mut buffer = PixelBuffer::new(20, 20);
    let mut diagnostics = Vec::new();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawGradient {
            gradient: style_gradient(
                mesh_core_elements::style::GradientGeometry::Radial {
                    shape: mesh_core_elements::style::RadialShape::Circle,
                    extent: mesh_core_elements::style::RadialExtent::FarthestCorner,
                    center: (0.5, 0.5),
                },
                &[
                    (Color::from_hex("#ffffff").unwrap(), 0.0),
                    (Color::from_hex("#000000").unwrap(), 1.0),
                ],
            ),
            rect: ClipRect {
                x: 0,
                y: 0,
                width: 20,
                height: 20,
            },
            radii: mesh_core_elements::style::Corners::zero(),
            clip: full_clip(20, 20),
        }],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let center = pixel(&buffer, 10, 10);
    let corner = pixel(&buffer, 1, 1);
    let edge_mid = pixel(&buffer, 19, 10);
    assert!(center.r > 200, "{center:?}");
    assert!(corner.r < 60, "{corner:?}");
    assert!(edge_mid.r > corner.r && edge_mid.r < center.r, "{edge_mid:?}");
    assert_eq!(pixel(&buffer, 10, 19), edge_mid);
}

#[test]
fn skia_effect_gradient_ellipse_radial_scales_per_axis() {
    let mut buffer = PixelBuffer::new(24, 12);
    let mut diagnostics = Vec::new();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawGradient {
            gradient: style_gradient(
                mesh_core_elements::style::GradientGeometry::Radial {
                    shape: mesh_core_elements::style::RadialShape::Ellipse,
                    extent: mesh_core_elements::style::RadialExtent::FarthestSide,
                    center: (0.5, 0.5),
                },
                &[
                    (Color::from_hex("#ffffff").unwrap(), 0.0),
                    (Color::from_hex("#000000").unwrap(), 1.0),
                ],
            ),
            rect: ClipRect {
                x: 0,
                y: 0,
                width: 24,
                height: 12,
            },
            radii: mesh_core_elements::style::Corners::zero(),
            clip: full_clip(24, 12),
        }],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let center = pixel(&buffer, 12, 6);
    let side = pixel(&buffer, 23, 6);
    let top = pixel(&buffer, 12, 11);
    assert!(center.r > 200, "{center:?}");
    assert!(side.r < 40, "{side:?}");
    assert!(top.r < 40, "{top:?}");
    // A quarter out along the wide axis is dimmer than a quarter out along
    // the short axis: the ellipse is not a circle.
    let quarter_x = pixel(&buffer, 18, 6);
    let quarter_y = pixel(&buffer, 12, 3);
    assert!(quarter_x.r < quarter_y.r, "{quarter_x:?} vs {quarter_y:?}");
}

#[test]
fn skia_effect_gradient_with_rounded_radii_paints_clipped_shape() {
    let mut buffer = PixelBuffer::new(20, 16);
    let mut diagnostics = Vec::new();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawGradient {
            gradient: style_gradient(
                mesh_core_elements::style::GradientGeometry::Linear { angle_degrees: 45.0 },
                &[
                    (Color::from_hex("#ff0000").unwrap(), 0.0),
                    (Color::from_hex("#0000ff").unwrap(), 1.0),
                ],
            ),
            rect: ClipRect {
                x: 0,
                y: 0,
                width: 20,
                height: 16,
            },
            radii: mesh_core_elements::style::Corners::all(5.0),
            clip: full_clip(20, 16),
        }],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(pixel(&buffer, 0, 0), Color::TRANSPARENT);
    assert!(pixel(&buffer, 10, 8).a > 0);
    assert!(pixel(&buffer, 17, 13).a > 0);
}

#[test]
fn skia_effect_gradient_reuses_shader_for_moving_same_size_rects() {
    super::super::super::backend::reset_gradient_shader_cache_for_tests();
    let mut buffer = PixelBuffer::new(24, 20);
    let mut diagnostics = Vec::new();
    let gradient = style_gradient(
        mesh_core_elements::style::GradientGeometry::Linear { angle_degrees: 90.0 },
        &[
            (Color::from_hex("#ff0000").unwrap(), 0.0),
            (Color::from_hex("#0000ff").unwrap(), 1.0),
        ],
    );

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[
            PainterCommand::DrawGradient {
                gradient: gradient.clone(),
                rect: ClipRect {
                    x: 0,
                    y: 0,
                    width: 8,
                    height: 12,
                },
                radii: mesh_core_elements::style::Corners::zero(),
                clip: full_clip(24, 20),
            },
            PainterCommand::DrawGradient {
                gradient: gradient.clone(),
                rect: ClipRect {
                    x: 12,
                    y: 4,
                    width: 8,
                    height: 12,
                },
                radii: mesh_core_elements::style::Corners::zero(),
                clip: full_clip(24, 20),
            },
        ],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let moved_left = pixel(&buffer, 13, 10);
    let moved_right = pixel(&buffer, 19, 10);
    assert!(moved_left.r > moved_left.b, "{moved_left:?}");
    assert!(moved_right.b > moved_right.r, "{moved_right:?}");
    assert_eq!(
        super::super::super::backend::gradient_shader_creations_for_tests(),
        1
    );
}

#[test]
fn skia_effect_image_draws_source_pixels() {
    let (_fixture, path) = write_effect_test_image("phase55-image-source.png");
    let mut buffer = PixelBuffer::new(20, 10);
    let mut diagnostics = Vec::new();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawImage {
            image: PainterImage {
                source: PainterImageSource::Path(path.clone()),
            },
            rect: ClipRect {
                x: 0,
                y: 0,
                width: 20,
                height: 10,
            },
            paint: PainterPaint::fill(Color::WHITE),
            clip: full_clip(20, 10),
        }],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(pixel(&buffer, 4, 5).r > pixel(&buffer, 4, 5).g);
    assert!(pixel(&buffer, 15, 5).g > pixel(&buffer, 15, 5).r);
}

#[test]
fn skia_effect_image_respects_command_clip() {
    let (_fixture, path) = write_effect_test_image("phase55-image-clip.png");
    let mut buffer = PixelBuffer::new(20, 10);
    let mut diagnostics = Vec::new();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawImage {
            image: PainterImage {
                source: PainterImageSource::Path(path),
            },
            rect: ClipRect {
                x: 0,
                y: 0,
                width: 20,
                height: 10,
            },
            paint: PainterPaint::fill(Color::WHITE),
            clip: ClipRect {
                x: 0,
                y: 0,
                width: 10,
                height: 10,
            },
        }],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(pixel(&buffer, 4, 5).a > 0);
    assert_eq!(pixel(&buffer, 15, 5), Color::TRANSPARENT);
}

#[test]
fn skia_effect_image_gradient_suite_runs_supported_cases() {
    skia_effect_linear_gradient_draws_top_and_bottom_colors();
    skia_effect_image_draws_source_pixels();
    skia_effect_image_respects_command_clip();
}

#[test]
fn painter_effect_clipped_shadow_stays_inside_clip() {
    let mut buffer = PixelBuffer::new(32, 32);
    let mut diagnostics = Vec::new();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawShadow {
            rect: ClipRect {
                x: 8,
                y: 8,
                width: 10,
                height: 10,
            },
            radii: mesh_core_elements::style::Corners::zero(),
            shadow: BoxShadow {
                offset_x: 1.0,
                offset_y: 1.0,
                blur_radius: 0.0,
                spread_radius: 0.0,
                color: Color::from_hex("#000000ff").unwrap(),
                inset: false,
            },
            clip: ClipRect {
                x: 10,
                y: 10,
                width: 4,
                height: 4,
            },
        }],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(pixel(&buffer, 9, 9), Color::TRANSPARENT);
    assert_eq!(
        pixel(&buffer, 10, 10),
        Color::from_hex("#000000ff").unwrap()
    );
    assert_eq!(pixel(&buffer, 14, 14), Color::TRANSPARENT);
}

#[test]
fn painter_effect_gradient_respects_rounded_clip() {
    let mut buffer = PixelBuffer::new(24, 24);
    let mut diagnostics = Vec::new();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawLinearGradient {
            gradient: PainterLinearGradient {
                intermediate: Vec::new(),
                from: Color::from_hex("#ff0000").unwrap(),
                to: Color::from_hex("#0000ff").unwrap(),
            },
            rect: ClipRect {
                x: 4,
                y: 4,
                width: 16,
                height: 16,
            },
            radii: mesh_core_elements::style::Corners::all(8.0),
            clip: full_clip(24, 24),
        }],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(pixel(&buffer, 4, 4), Color::TRANSPARENT);
    assert!(pixel(&buffer, 12, 12).a > 0);
}

#[test]
fn skia_shape_push_clip_intersects_command_clip() {
    let mut buffer = PixelBuffer::new(16, 16);
    let mut diagnostics = Vec::new();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[
            PainterCommand::PushClip(PainterClip {
                rect: ClipRect {
                    x: 4,
                    y: 4,
                    width: 4,
                    height: 4,
                },
                radii: mesh_core_elements::style::Corners::zero(),
                shapes: Default::default(),
                mode: crate::surface::painter::PainterClipMode::Inside,
            }),
            PainterCommand::DrawRect {
                rect: ClipRect {
                    x: 2,
                    y: 2,
                    width: 10,
                    height: 10,
                },
                paint: PainterPaint::fill(Color::from_hex("#ff0000").unwrap()),
                clip: full_clip(16, 16),
            },
            PainterCommand::PopClip,
            PainterCommand::DrawRect {
                rect: ClipRect {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 2,
                },
                paint: PainterPaint::fill(Color::from_hex("#0000ff").unwrap()),
                clip: full_clip(16, 16),
            },
        ],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(pixel(&buffer, 3, 3), Color::TRANSPARENT);
    assert_eq!(pixel(&buffer, 4, 4), Color::from_hex("#ff0000").unwrap());
    assert_eq!(pixel(&buffer, 0, 0), Color::from_hex("#0000ff").unwrap());
}

#[test]
fn skia_border_square_border_matches_existing_pixels() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
        },
        Color::TRANSPARENT,
    );
    root.computed_style.border_width = Edges::all(2.0);
    root.computed_style.border_color = Color::from_hex("#ff0000").unwrap().into();

    let mut buffer = PixelBuffer::new(24, 24);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    assert_eq!(pixel(&buffer, 1, 1), Color::from_hex("#ff0000").unwrap());
    assert_eq!(pixel(&buffer, 10, 10), Color::TRANSPARENT);
}

#[test]
fn skia_border_rounded_border_keeps_corners_clear() {
    let border = Color::from_hex("#ff0000").unwrap();
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
        },
        Color::TRANSPARENT,
    );
    root.computed_style.border_width = Edges::all(2.0);
    root.computed_style.border_color = border.into();
    root.computed_style.border_radius.top_left = 8.0;

    let mut buffer = PixelBuffer::new(24, 24);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    assert_eq!(pixel(&buffer, 0, 0), Color::TRANSPARENT);
    assert!(pixel(&buffer, 10, 0).a > 0);
    assert!(pixel(&buffer, 0, 10).a > 0);
    assert_eq!(pixel(&buffer, 10, 10), Color::TRANSPARENT);
}

#[test]
fn skia_border_lowering_uses_all_edges_and_corner_radii() {
    let border = Color::from_hex("#ff0000").unwrap();
    let corners = Corners {
        top_left: 5.0,
        top_right: 6.0,
        bottom_right: 7.0,
        bottom_left: 8.0,
    };
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 32.0,
            height: 24.0,
        },
        Color::TRANSPARENT,
    );
    root.computed_style.border_width = Edges {
        top: 1.0,
        right: 2.0,
        bottom: 3.0,
        left: 4.0,
    };
    root.computed_style.border_radius = corners;
    root.computed_style.border_color = border.into();

    let mut buffer = PixelBuffer::new(32, 24);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    for (x, y) in [(16, 0), (31, 12), (16, 23), (0, 12)] {
        assert!(pixel(&buffer, x, y).a > 0, "missing border at ({x}, {y})");
    }
    for (x, y) in [(16, 1), (29, 12), (16, 20), (4, 12)] {
        assert_eq!(
            pixel(&buffer, x, y),
            Color::TRANSPARENT,
            "border width was not lowered at ({x}, {y})"
        );
    }
    for (x, y) in [(0, 0), (31, 0), (31, 23), (0, 23)] {
        assert_eq!(
            pixel(&buffer, x, y),
            Color::TRANSPARENT,
            "corner radius was not lowered at ({x}, {y})"
        );
    }
}

fn side_colored_box(width: f32, height: f32) -> (WidgetNode, [Color; 4]) {
    let sides = ["#ff0000", "#00ff00", "#0000ff", "#ffff00"].map(|hex| Color::from_hex(hex).unwrap());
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
    root.computed_style.border_width = Edges::all(4.0);
    root.computed_style.border_color = mesh_core_elements::style::BorderColors {
        top: sides[0],
        right: sides[1],
        bottom: sides[2],
        left: sides[3],
    };
    (root, sides)
}

#[test]
fn skia_border_paints_each_side_in_its_own_color() {
    let (root, [top, right, bottom, left]) = side_colored_box(40.0, 30.0);

    let mut buffer = PixelBuffer::new(40, 30);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    assert_eq!(pixel(&buffer, 20, 1), top);
    assert_eq!(pixel(&buffer, 38, 15), right);
    assert_eq!(pixel(&buffer, 20, 28), bottom);
    assert_eq!(pixel(&buffer, 1, 15), left);
    assert_eq!(pixel(&buffer, 20, 15), Color::TRANSPARENT);
    for (x, y, color, corner) in [
        (3, 1, top, "top-left"),
        (1, 3, left, "top-left"),
        (36, 1, top, "top-right"),
        (38, 3, right, "top-right"),
        (38, 26, right, "bottom-right"),
        (36, 28, bottom, "bottom-right"),
        (3, 28, bottom, "bottom-left"),
        (1, 26, left, "bottom-left"),
    ] {
        assert_eq!(pixel(&buffer, x, y), color, "{corner} mitre at ({x}, {y})");
    }
}

#[test]
fn skia_border_splits_rounded_corners_between_side_colors() {
    let (mut root, [top, right, bottom, left]) = side_colored_box(40.0, 40.0);
    root.computed_style.border_radius = Corners::all(12.0);

    let mut buffer = PixelBuffer::new(40, 40);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    assert_eq!(pixel(&buffer, 20, 1), top);
    assert_eq!(pixel(&buffer, 38, 20), right);
    assert_eq!(pixel(&buffer, 20, 38), bottom);
    assert_eq!(pixel(&buffer, 1, 20), left);
    assert_eq!(pixel(&buffer, 0, 0), Color::TRANSPARENT);
    assert_eq!(pixel(&buffer, 12, 12), Color::TRANSPARENT);
    for (x, y, color) in [
        (7, 3, top),
        (3, 7, left),
        (32, 3, top),
        (36, 7, right),
        (36, 32, right),
        (32, 36, bottom),
        (7, 36, bottom),
        (3, 32, left),
    ] {
        assert_eq!(pixel(&buffer, x, y), color, "corner arc at ({x}, {y})");
    }
}

#[test]
fn skia_border_skips_zero_width_and_transparent_sides() {
    let (mut root, [top, _, bottom, _]) = side_colored_box(40.0, 30.0);
    root.computed_style.border_width.left = 0.0;
    root.computed_style.border_color.right = Color::TRANSPARENT;

    let mut buffer = PixelBuffer::new(40, 30);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    assert_eq!(pixel(&buffer, 20, 1), top);
    assert_eq!(pixel(&buffer, 20, 28), bottom);
    assert_eq!(pixel(&buffer, 0, 15), Color::TRANSPARENT, "zero-width left side");
    assert_eq!(pixel(&buffer, 38, 15), Color::TRANSPARENT, "transparent right side");
    assert_eq!(pixel(&buffer, 0, 3), top, "top fills the corner of a missing side");
    assert_eq!(pixel(&buffer, 0, 26), bottom);
}

#[test]
fn skia_border_with_one_color_matches_the_single_ring_draw() {
    let color = Color {
        a: 170,
        ..Color::from_hex("#3366cc").unwrap()
    };
    let layout = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 48.0,
        height: 36.0,
    };
    let widths = Edges {
        top: 1.5,
        right: 3.0,
        bottom: 2.25,
        left: 1.0,
    };
    let radii = Corners {
        top_left: 14.0,
        top_right: 6.5,
        bottom_right: 0.0,
        bottom_left: 9.25,
    };
    let mut root = node("box", layout, Color::TRANSPARENT);
    root.computed_style.border_width = widths;
    root.computed_style.border_radius = radii;
    root.computed_style.border_color = mesh_core_elements::style::BorderColors {
        top: color,
        right: color,
        bottom: color,
        left: color,
    };
    let mut painted = PixelBuffer::new(48, 36);
    FrontendRenderEngine::new().render_tree(&root, &mut painted, 1.0);

    let mut expected = PixelBuffer::new(48, 36);
    let mut diagnostics = Vec::new();
    SkiaPaintBackend.execute_commands(
        &mut expected,
        &[PainterCommand::DrawBorder {
            rect: full_clip(48, 36),
            radii,
            widths,
            paint: PainterPaint::fill(color),
            clip: full_clip(48, 36),
        }],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(pixel(&expected, 24, 0).a > 0);
    for y in 0..36 {
        for x in 0..48 {
            assert_eq!(pixel(&painted, x, y), pixel(&expected, x, y), "({x}, {y})");
        }
    }
}

#[test]
fn skia_paint_uses_cumulative_affine_transform_instead_of_aabb_fill() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 80.0,
        },
        Color::TRANSPARENT,
    );
    let mut child = node(
        "box",
        LayoutRect {
            x: 30.0,
            y: 25.0,
            width: 20.0,
            height: 10.0,
        },
        Color::from_hex("#ff0000").unwrap(),
    );
    child.computed_style.transform.rotation = std::f32::consts::FRAC_PI_4;
    root.children.push(child);

    let mut buffer = PixelBuffer::new(100, 80);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    // The center is painted, while the corners of the transformed AABB are
    // outside the rotated rectangle and must remain transparent.
    assert!(pixel(&buffer, 40, 30).a > 0);
    assert_eq!(pixel(&buffer, 30, 24), Color::TRANSPARENT);
    assert_eq!(pixel(&buffer, 50, 24), Color::TRANSPARENT);
    assert_eq!(pixel(&buffer, 30, 45), Color::TRANSPARENT);
    assert_eq!(pixel(&buffer, 50, 45), Color::TRANSPARENT);
}

#[test]
fn skia_skewed_overflow_clips_to_a_parallelogram_and_counter_skew_keeps_content_upright() {
    let skew = 20f32.to_radians();
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 80.0,
        },
        Color::TRANSPARENT,
    );
    // 40x60 card centred on (50, 40); skewX(-20deg) shifts its top edge
    // right and its bottom edge left by 30 * tan(20deg) ~ 10.9px.
    let mut card = node(
        "box",
        LayoutRect {
            x: 30.0,
            y: 10.0,
            width: 40.0,
            height: 60.0,
        },
        Color::TRANSPARENT,
    );
    card.computed_style.transform.skew_x = -skew;
    card.computed_style.overflow_x = Overflow::Hidden;
    card.computed_style.overflow_y = Overflow::Hidden;
    // Wide enough to cover the slanted corners and sharing the card's centre,
    // so its opposite skew cancels the card's and it paints axis-aligned.
    let mut picture = node(
        "box",
        LayoutRect {
            x: 18.0,
            y: 10.0,
            width: 64.0,
            height: 60.0,
        },
        Color::from_hex("#00ff00").unwrap(),
    );
    picture.computed_style.transform.skew_x = skew;
    picture.children.push(node(
        "box",
        LayoutRect {
            x: 48.0,
            y: 10.0,
            width: 4.0,
            height: 60.0,
        },
        Color::from_hex("#ff0000").unwrap(),
    ));
    card.children.push(picture);
    root.children.push(card);

    let mut buffer = PixelBuffer::new(100, 80);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    let green = Color::from_hex("#00ff00").unwrap();
    let red = Color::from_hex("#ff0000").unwrap();
    assert_eq!(pixel(&buffer, 78, 12), green, "top edge is shifted right");
    assert_eq!(pixel(&buffer, 22, 68), green, "bottom edge is shifted left");
    assert_eq!(pixel(&buffer, 32, 12), Color::TRANSPARENT, "slanted top-left is clipped");
    assert_eq!(pixel(&buffer, 68, 68), Color::TRANSPARENT, "slanted bottom-right is clipped");
    assert_eq!(pixel(&buffer, 49, 15), red, "stripe stays vertical at the top");
    assert_eq!(pixel(&buffer, 49, 65), red, "stripe stays vertical at the bottom");
}

#[test]
fn skia_counter_skewed_image_paints_inside_a_skewed_card() {
    let (_fixture, path) = write_effect_test_image("skewed-card.png");
    let skew = 20f32.to_radians();
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 80.0,
        },
        Color::TRANSPARENT,
    );
    let mut card = node(
        "button",
        LayoutRect {
            x: 30.0,
            y: 10.0,
            width: 40.0,
            height: 60.0,
        },
        Color::TRANSPARENT,
    );
    card.computed_style.transform.skew_x = -skew;
    card.computed_style.overflow_x = Overflow::Hidden;
    card.computed_style.overflow_y = Overflow::Hidden;
    let mut picture = node(
        "image",
        LayoutRect {
            x: 18.0,
            y: 10.0,
            width: 64.0,
            height: 60.0,
        },
        Color::TRANSPARENT,
    );
    picture.computed_style.transform.skew_x = skew;
    picture
        .attributes
        .insert(mesh_core_elements::Prop::Src, path.clone());
    card.children.push(picture);
    root.children.push(card);

    let mut buffer = PixelBuffer::new(100, 80);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    assert!(pixel(&buffer, 78, 12).a > 200, "picture fills the slanted top");
    assert!(pixel(&buffer, 22, 68).a > 200, "picture fills the slanted bottom");
    assert_eq!(pixel(&buffer, 32, 12), Color::TRANSPARENT);
    assert_eq!(pixel(&buffer, 68, 68), Color::TRANSPARENT);
}

#[test]
fn skia_path_fill_triangle_paints_expected_pixels() {
    let mut buffer = PixelBuffer::new(18, 14);
    let mut diagnostics = Vec::new();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawPath {
            path: PainterPath {
                elements: vec![
                    PainterPathElement::MoveTo(2.0, 11.0),
                    PainterPathElement::LineTo(9.0, 2.0),
                    PainterPathElement::LineTo(16.0, 11.0),
                    PainterPathElement::Close,
                ],
                ..PainterPath::default()
            },
            paint: PainterPaint::fill(Color::from_hex("#00ff00").unwrap()),
            clip: full_clip(18, 14),
        }],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(pixel(&buffer, 9, 7), Color::from_hex("#00ff00").unwrap());
    assert_eq!(pixel(&buffer, 1, 1), Color::TRANSPARENT);
}

#[test]
fn skia_path_stroke_line_paints_expected_pixels() {
    let mut buffer = PixelBuffer::new(18, 8);
    let mut diagnostics = Vec::new();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawPath {
            path: PainterPath {
                elements: vec![
                    PainterPathElement::MoveTo(2.0, 4.0),
                    PainterPathElement::LineTo(16.0, 4.0),
                ],
                ..PainterPath::default()
            },
            paint: PainterPaint::stroke(Color::from_hex("#0000ff").unwrap(), 2.0),
            clip: full_clip(18, 8),
        }],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(pixel(&buffer, 9, 4).a > 0);
    assert_eq!(pixel(&buffer, 9, 0), Color::TRANSPARENT);
}

#[test]
fn skia_text_highlight_selection_background_uses_theme_color() {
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

    let mut buffer = PixelBuffer::new(180, 80);
    FrontendRenderEngine::new().render_tree(&root, &mut buffer, 1.0);

    let saw_selection_background = buffer.data().chunks_exact(4).any(|px| {
        Color {
            b: px[0],
            g: px[1],
            r: px[2],
            a: px[3],
        } == Color::from_hex("#00ff00").unwrap()
    });
    assert!(saw_selection_background);
}

#[test]
fn skia_text_highlight_does_not_change_glyph_handoff() {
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

    let classes = painter_command_classes(&recorded.recorded_commands());
    assert!(classes.contains(&"draw_rect"));
    assert!(!classes.contains(&"draw_text"));
}

#[test]
fn painter_command_contract_keeps_retained_structures_free_of_skia_types() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut sources = vec![manifest_dir.join("src/render_object.rs")];
    sources.extend(
        std::fs::read_dir(manifest_dir.join("src/display_list"))
            .expect("display_list module directory")
            .map(|entry| entry.expect("directory entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "rs")),
    );

    for path in sources {
        let contents = std::fs::read_to_string(&path).unwrap();
        assert!(
            !contents.contains("skia_safe"),
            "{} must stay backend-neutral",
            path.display()
        );
    }
}

#[test]
fn rounded_shapes_repaint_identically_under_any_clip() {
    let (width, height) = (96, 72);
    let rect = ClipRect {
        x: 6,
        y: 5,
        width: 80,
        height: 60,
    };
    let pill = ClipRect {
        x: 10,
        y: 30,
        width: 61,
        height: 21,
    };
    let translucent = Color {
        a: 170,
        ..Color::from_hex("#3366cc").unwrap()
    };
    let shapes = |clip: ClipRect| {
        vec![
            PainterCommand::DrawRect {
                rect: full_clip(width, height),
                paint: PainterPaint::fill(Color::from_hex("#202020").unwrap()),
                clip,
            },
            PainterCommand::DrawRoundedRect {
                rect,
                radii: Corners {
                    top_left: 14.0,
                    top_right: 6.5,
                    bottom_right: 0.0,
                    bottom_left: 20.25,
                },
                paint: PainterPaint::fill(translucent),
                clip,
            },
            PainterCommand::DrawBorder {
                rect,
                radii: Corners::all(14.0),
                widths: Edges {
                    top: 1.5,
                    right: 3.0,
                    bottom: 2.25,
                    left: 1.0,
                },
                paint: PainterPaint::fill(Color::from_hex("#e0e0e0").unwrap()),
                clip,
            },
            PainterCommand::DrawRoundedRect {
                rect: pill,
                radii: Corners::all(10.5),
                paint: PainterPaint::fill(translucent),
                clip,
            },
            PainterCommand::DrawRoundedRect {
                rect: pill,
                radii: Corners::all(10.5),
                paint: PainterPaint::stroke(Color::from_hex("#ffcc00").unwrap(), 2.0),
                clip,
            },
        ]
    };
    let paint = |clip: ClipRect| {
        let mut buffer = PixelBuffer::new(width as u32, height as u32);
        let mut diagnostics = Vec::new();
        SkiaPaintBackend.execute_commands(&mut buffer, &shapes(clip), &mut diagnostics);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        buffer
    };
    let full = paint(full_clip(width, height));
    let edges = [
        0, 3, 6, 7, 9, 12, 15, 19, 22, 26, 31, 33, 40, 47, 52, 58, 62, 66, 71,
    ];
    for &start in &edges {
        for &end in &edges {
            if end <= start {
                continue;
            }
            for clip in [
                ClipRect {
                    x: start,
                    y: 0,
                    width: end - start,
                    height,
                },
                ClipRect {
                    x: 0,
                    y: start,
                    width,
                    height: end - start,
                },
                ClipRect {
                    x: start,
                    y: start,
                    width: end - start + 9,
                    height: end - start,
                },
            ] {
                let partial = paint(clip);
                for y in clip.y..(clip.y + clip.height).min(height) {
                    for x in clip.x..(clip.x + clip.width).min(width) {
                        assert_eq!(
                            pixel(&partial, x as u32, y as u32),
                            pixel(&full, x as u32, y as u32),
                            "pixel ({x}, {y}) under clip {clip:?}"
                        );
                    }
                }
            }
        }
    }
}

fn scooped_top_left() -> mesh_core_elements::CornerShapes {
    mesh_core_elements::CornerShapes::from_css("scoop round round round")
}

#[test]
fn skia_scoop_clip_removes_the_disc_centred_on_the_corner() {
    let mut buffer = PixelBuffer::new(24, 24);
    let mut diagnostics = Vec::new();
    let rect = ClipRect {
        x: 2,
        y: 2,
        width: 20,
        height: 20,
    };
    let red = Color::from_hex("#ff0000").unwrap();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[
            PainterCommand::PushClip(PainterClip::shape(
                rect,
                Corners {
                    top_left: 12.0,
                    ..Corners::zero()
                },
                scooped_top_left(),
            )),
            PainterCommand::DrawRect {
                rect,
                paint: PainterPaint::fill(red),
                clip: full_clip(24, 24),
            },
            PainterCommand::PopClip,
        ],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    // Inside the disc of radius 12 around (2, 2): transparent.
    assert_eq!(pixel(&buffer, 3, 3), Color::TRANSPARENT);
    assert_eq!(pixel(&buffer, 9, 9), Color::TRANSPARENT);
    // Beyond the disc, on both edges and in the far corners: painted.
    assert_eq!(pixel(&buffer, 16, 3), red);
    assert_eq!(pixel(&buffer, 3, 16), red);
    assert_eq!(pixel(&buffer, 20, 20), red);
    assert_eq!(pixel(&buffer, 20, 3), red);
}

#[test]
fn skia_outside_scoops_clip_keeps_everything_but_the_scoops() {
    let mut buffer = PixelBuffer::new(24, 24);
    let mut diagnostics = Vec::new();
    let rect = ClipRect {
        x: 6,
        y: 6,
        width: 12,
        height: 12,
    };
    let red = Color::from_hex("#ff0000").unwrap();

    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[
            PainterCommand::PushClip(PainterClip {
                mode: crate::surface::painter::PainterClipMode::OutsideScoops,
                ..PainterClip::shape(
                    rect,
                    Corners {
                        top_left: 8.0,
                        ..Corners::zero()
                    },
                    scooped_top_left(),
                )
            }),
            PainterCommand::DrawRect {
                rect: full_clip(24, 24),
                paint: PainterPaint::fill(red),
                clip: full_clip(24, 24),
            },
            PainterCommand::PopClip,
        ],
        &mut diagnostics,
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(pixel(&buffer, 7, 7), Color::TRANSPARENT);
    assert_eq!(pixel(&buffer, 1, 20), red);
    assert_eq!(pixel(&buffer, 16, 16), red);
}

fn write_checker_image(dir: &tempfile::TempDir, size: u32) -> String {
    let path = dir.path().join("checker.png");
    let image = image::RgbaImage::from_fn(size, size, |x, y| {
        let on = (x + y) % 2 == 0;
        image::Rgba(if on { [255, 255, 255, 255] } else { [0, 0, 0, 255] })
    });
    image.save(&path).unwrap();
    path.to_string_lossy().into_owned()
}

#[test]
fn skia_downscaled_image_is_filtered_not_point_sampled() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_checker_image(&dir, 64);
    let mut buffer = PixelBuffer::new(16, 16);
    let mut diagnostics = Vec::new();
    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[PainterCommand::DrawImage {
            image: PainterImage {
                source: PainterImageSource::Path(path),
            },
            rect: full_clip(16, 16),
            paint: PainterPaint::fill(Color::WHITE),
            clip: full_clip(16, 16),
        }],
        &mut diagnostics,
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    // A one-pixel checkerboard shrunk four times averages to mid grey;
    // point sampling would pick pure black or white.
    for (x, y) in [(3, 3), (8, 8), (12, 5)] {
        let color = pixel(&buffer, x, y);
        assert!((90..=170).contains(&color.r), "pixel {x},{y}: {color:?}");
    }
}

#[test]
fn skia_rotated_image_edges_are_antialiased() {
    let dir = tempfile::tempdir().unwrap();
    let path = write_checker_image(&dir, 2);
    let mut buffer = PixelBuffer::new(48, 48);
    let mut diagnostics = Vec::new();
    let angle = 12f32.to_radians();
    let (sin, cos) = angle.sin_cos();
    let rotation = mesh_core_elements::AffineTransform {
        m11: cos,
        m12: sin,
        m21: -sin,
        m22: cos,
        tx: 24.0,
        ty: 4.0,
    };
    let mut session = PixelCanvasSession::new(&mut buffer);
    let save = SkiaPaintBackend.begin_affine_node(&mut session, rotation, &[], 1.0, full_clip(48, 48));
    SkiaPaintBackend.execute_commands_in_session(
        &mut session,
        &[PainterCommand::DrawImage {
            image: PainterImage {
                source: PainterImageSource::Path(path),
            },
            rect: ClipRect {
                x: -16,
                y: 0,
                width: 32,
                height: 32,
            },
            paint: PainterPaint::fill(Color::WHITE),
            clip: ClipRect {
                x: -16,
                y: 0,
                width: 32,
                height: 32,
            },
        }],
        &mut diagnostics,
    );
    SkiaPaintBackend.end_affine_node(&mut session, save);
    drop(session);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let partial = (0..48)
        .flat_map(|y| (0..48).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let alpha = pixel(&buffer, x, y).a;
            alpha > 0 && alpha < 255
        })
        .count();
    assert!(
        partial > 20,
        "a rotated image's edges get partial coverage, found {partial} edge pixels"
    );
}

#[test]
fn skia_minifies_image_detail_along_the_compressed_axis() {
    let dir = tempfile::tempdir().unwrap();
    for vertical in [false, true] {
        let path = dir.path().join(format!("stripe-{vertical}.png"));
        let (w, h) = if vertical { (16, 128) } else { (128, 16) };
        let raster = image::RgbaImage::from_fn(w, h, |x, y| {
            let v = if (if vertical { y } else { x }) % 8 < 2 {
                0
            } else {
                255
            };
            image::Rgba([v, v, v, 255])
        });
        raster.save(&path).unwrap();
        let bounds = full_clip(w as i32, h as i32);
        let command = PainterCommand::DrawImage {
            image: PainterImage {
                source: PainterImageSource::Path(path.to_string_lossy().into_owned()),
            },
            rect: bounds,
            paint: PainterPaint::fill(Color::WHITE),
            clip: bounds,
        };
        let render = |session: &mut PixelCanvasSession<'_>, rotated: bool| {
            let saved = session
                .with_canvas(|canvas| {
                    let saved = canvas.save();
                    if rotated {
                        canvas.translate((if vertical { 16.0 } else { 32.0 }, 0.0));
                        canvas.rotate(90.0, None);
                    }
                    canvas.scale(if vertical { (2.0, 0.125) } else { (0.125, 2.0) });
                    saved
                })
                .unwrap();
            let mut diagnostics = Vec::new();
            SkiaPaintBackend.execute_commands_in_session(
                session,
                std::slice::from_ref(&command),
                &mut diagnostics,
            );
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
            session.with_canvas(|c| {
                c.restore_to_count(saved);
            });
        };
        let check = |pixels: &PixelBuffer| {
            for y in 4..12 {
                for x in 4..12 {
                    let p = pixels.get_pixel(x, y);
                    assert!(
                        p.r.abs_diff(191) <= 3 && p.a == 255,
                        "vertical={vertical} at {x},{y}: {p:?}"
                    );
                }
            }
        };
        for rotated in [false, true] {
            let mut pixels = PixelBuffer::new(32, 32);
            render(&mut PixelCanvasSession::new(&mut pixels), rotated);
            check(&pixels);
            #[cfg(feature = "renderer-gpu")]
            if std::env::var_os("MESH_REQUIRE_GPU").is_some() {
                let mut ctx = crate::gpu::GpuContext::headless().unwrap();
                let mut target = ctx.offscreen_target(32, 32).unwrap();
                render(&mut target.session(), rotated);
                check(&target.read_back(&mut ctx).unwrap());
            }
        }
    }
}
