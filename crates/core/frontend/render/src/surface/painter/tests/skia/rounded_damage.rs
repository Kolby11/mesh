use super::super::super::*;
use super::super::common::*;
use mesh_core_elements::style::{Corners, Overflow};
use mesh_core_elements::{LayoutRect, WidgetScrollMetrics};

fn bounds() -> ClipRect {
    ClipRect {
        x: 8,
        y: 7,
        width: 80,
        height: 54,
    }
}

fn effect_commands(case: usize, clip: ClipRect, image: &str) -> Vec<PainterCommand> {
    if case == 5 {
        let mut commands = effect_commands(2, clip, image);
        commands.extend(effect_commands(3, clip, image).into_iter().skip(1));
        return commands;
    }
    let rect = bounds();
    let radii = Corners {
        top_left: 17.5,
        top_right: 9.0,
        bottom_right: 21.0,
        bottom_left: 4.25,
    };
    let mut commands = vec![PainterCommand::DrawRect {
        rect: full_clip(104, 80),
        paint: PainterPaint::fill(Color::from_hex("#263447").unwrap()),
        clip,
    }];
    match case {
        0 | 4 => commands.push(PainterCommand::DrawLinearGradient {
            gradient: PainterLinearGradient {
                intermediate: if case == 4 {
                    vec![
                        Color::from_css("lime").unwrap(),
                        Color::from_css("rgba(255, 255, 0, 0.5)").unwrap(),
                    ]
                } else {
                    Vec::new()
                },
                from: Color {
                    r: 240,
                    g: 100,
                    b: 40,
                    a: 130,
                },
                to: Color {
                    r: 30,
                    g: 100,
                    b: 240,
                    a: 220,
                },
            },
            rect,
            radii,
            clip,
        }),
        1 => {
            commands.push(PainterCommand::PushClip(PainterClip::shape(rect, radii, Default::default())));
            commands.push(PainterCommand::PushClip(PainterClip {
                rect: ClipRect {
                    x: 12,
                    y: 10,
                    width: 70,
                    height: 44,
                },
                radii: Corners::all(16.0),
                shapes: Default::default(),
                mode: crate::surface::painter::PainterClipMode::Inside,
            }));
            commands.push(PainterCommand::DrawImage {
                image: PainterImage {
                    source: PainterImageSource::Path(image.into()),
                },
                rect,
                paint: PainterPaint::fill(Color {
                    a: 190,
                    ..Color::WHITE
                }),
                clip,
            });
            commands.push(PainterCommand::PopClip);
            commands.push(PainterCommand::PopClip);
        }
        _ => commands.push(PainterCommand::DrawShadow {
            rect,
            radii,
            shadow: mesh_core_elements::BoxShadow {
                offset_x: -2.5,
                offset_y: 3.0,
                spread_radius: 1.5,
                blur_radius: if matches!(case, 2 | 6) { 5.0 } else { 0.0 },
                color: Color {
                    r: 90,
                    g: 190,
                    b: 240,
                    a: 170,
                },
                inset: matches!(case, 6 | 7),
            },
            clip,
        }),
    }
    commands
}

#[test]
fn rounded_gradient_repaints_identically_under_damage_clips() {
    assert_effect_repaint(0);
}
#[test]
fn rounded_image_repaints_identically_under_damage_clips() {
    assert_effect_repaint(1);
}
#[test]
fn blurred_shadow_repaints_identically_under_damage_clips() {
    assert_effect_repaint(2);
}
#[test]
fn sharp_shadow_repaints_identically_under_damage_clips() {
    assert_effect_repaint(3);
}

#[test]
fn inset_shadows_repaint_identically_under_damage_clips() {
    assert_effect_repaint(6);
    assert_effect_repaint(7);
}

fn assert_effect_repaint(case: usize) {
    let (_fixture, path) = write_effect_test_image("rounded-damage.png");
    let outside = Color::from_hex("#982675").unwrap();
    {
        let paint = |clip: ClipRect| {
            let mut buffer = PixelBuffer::new(104, 80);
            buffer.clear(outside);
            let mut diagnostics = Vec::new();
            SkiaPaintBackend.execute_commands(
                &mut buffer,
                &effect_commands(case, clip, &path),
                &mut diagnostics,
            );
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
            buffer
        };
        let full = paint(full_clip(104, 80));
        for start in [0, 7, 8, 11, 16, 22, 31, 46, 60, 72] {
            for end in [12, 23, 38, 57, 69, 80, 104] {
                if end <= start {
                    continue;
                }
                for clip in [
                    ClipRect {
                        x: start,
                        y: 0,
                        width: end - start,
                        height: 80,
                    },
                    ClipRect {
                        x: 0,
                        y: start,
                        width: 104,
                        height: end - start,
                    },
                    ClipRect {
                        x: start,
                        y: start,
                        width: end - start,
                        height: end - start,
                    },
                ] {
                    let partial = paint(clip);
                    for y in 0..80 {
                        for x in 0..104 {
                            let inside = x >= clip.x
                                && x < clip.x + clip.width
                                && y >= clip.y
                                && y < clip.y + clip.height;
                            let expected = if inside {
                                pixel(&full, x as u32, y as u32)
                            } else {
                                outside
                            };
                            assert_eq!(
                                pixel(&partial, x as u32, y as u32),
                                expected,
                                "case {case}, ({x},{y}), clip {clip:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn rounded_overflow_and_background_images_clip_retained_content() {
    let (_fixture, path) = write_effect_test_image("rounded-overflow.png");
    for scale in [1.0, 1.25, 2.0] {
        for scroll in [false, true] {
            let mut root = node(
                "box",
                LayoutRect {
                    x: 0.0,
                    y: 0.0,
                    width: 104.0,
                    height: 80.0,
                },
                Color::TRANSPARENT,
            );
            let mut parent = node(
                "box",
                LayoutRect {
                    x: 8.0,
                    y: 8.0,
                    width: 80.0,
                    height: 56.0,
                },
                Color::TRANSPARENT,
            );
            parent.computed_style.border_radius = Corners::all(20.0);
            parent.computed_style.overflow_y = Overflow::Hidden;
            if scroll {
                parent.scroll_metrics = Some(WidgetScrollMetrics {
                    y: 5.0,
                    max_y: 30.0,
                    content_height: 86.0,
                    content_width: 80.0,
                    ..Default::default()
                });
            }
            let mut child = node(
                "box",
                LayoutRect {
                    x: 8.0,
                    y: 8.0,
                    width: 80.0,
                    height: 86.0,
                },
                Color::WHITE,
            );
            child.computed_style.background_paint =
                mesh_core_elements::style::BackgroundPaint::Image(
                    mesh_core_elements::style::StyleImageSource { path: path.clone() },
                );
            child.computed_style.border_radius = Corners::all(8.0);
            parent.children.push(child);
            root.children.push(parent);
            let engine = FrontendRenderEngine::new();
            let (width, height) = ((104.0 * scale) as u32, (80.0 * scale) as u32);
            let mut full = PixelBuffer::new(width, height);
            engine.render_tree(&root, &mut full, scale);
            assert_eq!(
                pixel(&full, (8.0 * scale) as u32, (8.0 * scale) as u32),
                Color::TRANSPARENT
            );
            assert!(pixel(&full, (40.0 * scale) as u32, (30.0 * scale) as u32).a > 0);
            for (x, y, w, h) in [(0, 0, 23, 80), (12, 9, 80, 12), (0, 42, 104, 15)] {
                let clip = (
                    (x as f32 * scale) as u32,
                    (y as f32 * scale) as u32,
                    (w as f32 * scale) as u32,
                    (h as f32 * scale) as u32,
                );
                let mut partial = PixelBuffer::new(width, height);
                engine.render_tree_at_for_module_clipped(
                    &root,
                    &mut partial,
                    scale,
                    0.0,
                    0.0,
                    clip,
                    None,
                );
                for py in 0..height {
                    for px in 0..width {
                        let inside = px >= clip.0
                            && px < clip.0 + clip.2
                            && py >= clip.1
                            && py < clip.1 + clip.3;
                        let expected = if inside {
                            pixel(&full, px, py)
                        } else {
                            Color::TRANSPARENT
                        };
                        assert_eq!(
                            pixel(&partial, px, py),
                            expected,
                            "scroll={scroll} scale={scale} ({px},{py})"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn rounded_overflow_radius_changes_refresh_clean_descendant_clips() {
    use crate::display_list::{DisplayListRepaintPolicy, RetainedDisplayList};
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 80.0,
            height: 60.0,
        },
        Color::TRANSPARENT,
    );
    root.computed_style.overflow_y = Overflow::Hidden;
    root.computed_style.border_radius = Corners::all(20.0);
    root.children.push(node("box", root.layout, Color::WHITE));
    let mut objects = crate::RenderObjectTree::default();
    let mut list = RetainedDisplayList::default();
    let engine = FrontendRenderEngine::new();
    objects.update(&root);
    list.update(&root, 80, 60, false, true);
    for radius in [8.0, 0.0, 20.0] {
        root.computed_style.border_radius = Corners::all(radius);
        let dirty = objects.update(&root);
        assert!(dirty.clip > 0);
        list.update_with_dirty_nodes(&root, dirty, objects.dirty_node_ids(), 80, 60, false, true);
        let selected = list.select_paint_commands(
            Some(crate::display_list::DamageRect {
                x: 0,
                y: 0,
                width: 80,
                height: 60,
            }),
            DisplayListRepaintPolicy::FullSurface,
        );
        let mut retained = PixelBuffer::new(80, 60);
        engine.render_selected_display_list_for_module(
            &selected,
            &mut retained,
            1.0,
            None,
            None,
            None,
        );
        let mut fresh = PixelBuffer::new(80, 60);
        engine.render_tree(&root, &mut fresh, 1.0);
        assert!(retained.data() == fresh.data(), "radius={radius}");
    }
}

#[test]
#[ignore = "release rounded-effect raster cost comparison"]
fn rounded_effect_raster_cost_workload() {
    use skia_safe::gradient as gradient_api;
    use skia_safe::{BlurStyle, Color4f, MaskFilter, Paint, Point, RRect, Rect, TileMode, Vector};
    use std::time::Instant;
    let rects: Vec<_> = (0..140)
        .map(|i| ClipRect {
            x: 12 + (i % 10) * 90,
            y: 12 + (i / 10) * 62,
            width: 80,
            height: 54,
        })
        .collect();
    let radii = Corners::all(12.0);
    let from = Color {
        r: 240,
        g: 100,
        b: 40,
        a: 170,
    };
    let to = Color {
        r: 30,
        g: 100,
        b: 240,
        a: 220,
    };
    let colors = [
        Color4f::from(crate::surface::buffer::skia_color(from)),
        Color4f::from(crate::surface::buffer::skia_color(to)),
    ];
    let shader = gradient_api::shaders::linear_gradient(
        (Point::new(0.0, 0.0), Point::new(0.0, 54.0)),
        &gradient_api::Gradient::new(
            gradient_api::Colors::new_evenly_spaced(colors.as_slice(), TileMode::Clamp, None),
            gradient_api::Interpolation::default(),
        ),
        None,
    )
    .unwrap();
    let mut buffer = PixelBuffer::new(920, 900);
    for shadow in [false, true] {
        let commands: Vec<_> = rects
            .iter()
            .map(|rect| {
                if shadow {
                    PainterCommand::DrawShadow {
                        rect: *rect,
                        radii,
                        shadow: mesh_core_elements::BoxShadow {
                            blur_radius: 5.0,
                            color: from,
                            ..Default::default()
                        },
                        clip: full_clip(920, 900),
                    }
                } else {
                    PainterCommand::DrawLinearGradient {
                        rect: *rect,
                        radii,
                        gradient: PainterLinearGradient {
                            intermediate: Vec::new(),
                            from,
                            to,
                        },
                        clip: full_clip(920, 900),
                    }
                }
            })
            .collect();
        let mut diagnostics = Vec::new();
        SkiaPaintBackend.execute_commands(&mut buffer, &commands, &mut diagnostics);
        for sample in 0..4 {
            let start = Instant::now();
            for _ in 0..20 {
                let _ = buffer.with_skia_canvas(|canvas| {
                    for rect in &rects {
                        let save = canvas.save();
                        canvas.clip_rect(Rect::from_xywh(0.0, 0.0, 920.0, 900.0), None, false);
                        canvas.translate((rect.x as f32, rect.y as f32));
                        let mut paint = Paint::default();
                        paint.set_anti_alias(true);
                        if shadow {
                            paint.set_color(crate::surface::buffer::skia_color(from));
                            paint.set_mask_filter(MaskFilter::blur(
                                BlurStyle::Normal,
                                5.0 * 0.57735 + 0.5,
                                Some(false),
                            ));
                        } else {
                            paint.set_shader(shader.clone());
                        }
                        canvas.draw_rrect(
                            RRect::new_rect_radii(
                                Rect::from_wh(80.0, 54.0),
                                &[Vector::new(12.0, 12.0); 4],
                            ),
                            &paint,
                        );
                        canvas.restore_to_count(save);
                    }
                });
            }
            let direct = start.elapsed();
            let start = Instant::now();
            for _ in 0..20 {
                SkiaPaintBackend.execute_commands(&mut buffer, &commands, &mut diagnostics);
            }
            eprintln!(
                "rounded_effect shadow={shadow} sample={sample} shapes=140 frames=20 direct_reference={direct:?} stable={:?}",
                start.elapsed()
            );
            assert!(diagnostics.is_empty());
        }
    }
}

#[test]
fn css_profile_rounded_multistop_gradient_repaints_exactly_under_damage_clips() {
    assert_effect_repaint(4);
}

#[test]
fn css_profile_multiple_shadows_repaint_exactly_under_damage_clips() {
    assert_effect_repaint(5);
}

#[test]
fn wide_backdrop_blur_reaches_the_visible_edge() {
    let clip = full_clip(48, 32);
    let paint = |width| {
        let mut buffer = PixelBuffer::new(48, 32);
        buffer.clear(Color::WHITE);
        let mut diagnostics = Vec::new();
        SkiaPaintBackend.execute_commands(
            &mut buffer,
            &[
                PainterCommand::DrawRect {
                    rect: ClipRect::new(24, 0, 24, 32),
                    paint: PainterPaint::fill(Color::BLACK),
                    clip,
                },
                PainterCommand::ApplyFilter {
                    rect: ClipRect::new(-8, 0, width, 32),
                    radii: Corners::zero(),
                    filter: PainterFilter::Backdrop(VisualFilter::blur(6.0), None),
                    clip,
                },
                PainterCommand::DrawShadow {
                    rect: ClipRect::new(i32::MIN, 0, 10, 10),
                    radii: Corners::zero(),
                    shadow: mesh_core_elements::BoxShadow {
                        blur_radius: 8.0,
                        color: Color::WHITE,
                        ..Default::default()
                    },
                    clip,
                },
            ],
            &mut diagnostics,
        );
        assert!(diagnostics.is_empty());
        buffer
    };
    let reference = paint(100);
    assert!((1..255).contains(&reference.get_pixel(24, 16).r));
    assert_eq!(paint(i32::MAX).data(), reference.data());
}

fn oversized_effect(case: usize, clip: ClipRect) -> PainterCommand {
    let rect = ClipRect::new(8, 8, 4096, 2160);
    let radii = Corners::all(24.0);
    let from = Color::from_hex("#d56842a0").unwrap();
    let to = Color::from_hex("#268cf8e0").unwrap();
    if case == 0 {
        PainterCommand::DrawShadow {
            rect,
            radii,
            shadow: mesh_core_elements::BoxShadow {
                color: from,
                blur_radius: 8.0,
                ..Default::default()
            },
            clip,
        }
    } else if case == 1 {
        PainterCommand::DrawLinearGradient {
            rect,
            radii,
            gradient: PainterLinearGradient {
                from,
                to,
                intermediate: Vec::new(),
            },
            clip,
        }
    } else {
        use mesh_core_elements::style::{GradientGeometry, GradientStop, StyleGradient};
        PainterCommand::DrawGradient {
            rect,
            radii,
            clip,
            gradient: StyleGradient {
                geometry: GradientGeometry::Linear {
                    angle_degrees: 90.0,
                },
                stops: vec![
                    GradientStop {
                        color: from,
                        position: 0.0,
                    },
                    GradientStop {
                        color: to,
                        position: 0.02,
                    },
                ],
                interpolation: None,
            },
        }
    }
}

#[test]
#[ignore = "release oversize rounded-effect repaint workload"]
fn oversized_effect_repaint_cost() {
    let mut buffer = PixelBuffer::new(160, 120);
    for case in 0..2 {
        let command = oversized_effect(case, ClipRect::new(8, 8, 32, 32));
        let mut diagnostics = Vec::new();
        let mut draw = || {
            SkiaPaintBackend.execute_commands(
                &mut buffer,
                std::slice::from_ref(&command),
                &mut diagnostics,
            )
        };
        draw();
        for _ in 0..3 {
            let start = std::time::Instant::now();
            for _ in 0..5 {
                draw();
            }
            eprintln!(
                "4096x2160 case={case} 32x32 clip 5 draws {:?}",
                start.elapsed()
            );
        }
        assert!(diagnostics.is_empty());
    }
}

#[test]
fn oversized_rounded_effects_match_full_paint_under_partial_clips() {
    #[cfg(feature = "renderer-gpu")]
    let mut gpu = std::env::var_os("MESH_REQUIRE_GPU").map(|_| {
        let mut context = crate::gpu::GpuContext::headless().unwrap();
        let target = context.offscreen_target(96, 80).unwrap();
        (context, target)
    });
    let outside = Color::from_hex("#26344780").unwrap();
    let mut render = |case, clip, hardware: bool| {
        let command = oversized_effect(case, clip);
        #[cfg(feature = "renderer-gpu")]
        if hardware {
            let (context, target) = gpu.as_mut().unwrap();
            target
                .canvas()
                .clear(crate::surface::buffer::skia_color(outside));
            SkiaPaintBackend.execute_commands_in_session(
                &mut target.session(),
                &[command],
                &mut Vec::new(),
            );
            return target.read_back(context).unwrap();
        }
        assert!(!hardware);
        let mut buffer = PixelBuffer::new(96, 80);
        buffer.clear(outside);
        SkiaPaintBackend.execute_commands(&mut buffer, &[command], &mut Vec::new());
        buffer
    };
    let hardware = cfg!(feature = "renderer-gpu") && std::env::var_os("MESH_REQUIRE_GPU").is_some();
    for (case, gpu) in (0..3)
        .flat_map(|case| std::iter::once((case, false)).chain(hardware.then_some((case, true))))
    {
        let full = render(case, full_clip(96, 80), gpu);
        for clip in [
            ClipRect::new(15, 13, 7, 37),
            ClipRect::new(21, 9, 65, 17),
            ClipRect::new(68, 61, 8, 7),
        ] {
            let partial = render(case, clip, gpu);
            for y in clip.y..clip.bottom() {
                for x in clip.x..clip.right() {
                    assert_eq!(
                        partial.get_pixel(x as _, y as _),
                        full.get_pixel(x as _, y as _),
                        "case={case} x={x} y={y}"
                    );
                }
            }
        }
    }
}

#[test]
fn oversized_analytic_effect_matches_cacheable_corner() {
    for case in [0, 2] {
        let render = |height| {
            let mut buffer = PixelBuffer::new(96, 80);
            buffer.clear(Color::from_hex("#26344780").unwrap());
            let mut cmd = oversized_effect(case, full_clip(96, 80));
            match &mut cmd {
                PainterCommand::DrawGradient { rect, .. }
                | PainterCommand::DrawShadow { rect, .. } => rect.height = height,
                _ => unreachable!(),
            }
            SkiaPaintBackend.execute_commands(&mut buffer, &[cmd], &mut Vec::new());
            buffer
        };
        let raster = render(160);
        let direct = render(2160);
        let worst = direct
            .data()
            .iter()
            .zip(raster.data())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 2, "case={case} max channel delta={worst}");
    }
}

#[test]
#[ignore = "release measurement of sparse large-pane clip coverage"]
fn oversized_clip_mask_repaint_cost() {
    let mut surface = skia_safe::surfaces::raster_n32_premul((128, 96)).unwrap();
    let canvas = surface.canvas();
    let radii = Corners::all(40.0);
    for scoop in [false, true] {
        let shapes = if scoop {
            mesh_core_elements::style::CornerShapes::from_css("scoop")
        } else {
            Default::default()
        };
        let draw = || {
            let restore = canvas.save();
            canvas.clip_rect(
                skia_safe::Rect::from_xywh(8.0, 8.0, 32.0, 32.0),
                None,
                false,
            );
            rounded::clip(canvas, ClipRect::new(0, 0, 4096, 2160), radii, shapes);
            canvas.draw_paint(&skia_safe::Paint::default());
            canvas.restore_to_count(restore);
        };
        draw();
        for _ in 0..3 {
            let start = std::time::Instant::now();
            for _ in 0..10 {
                draw();
            }
            eprintln!(
                "4096x2160 clip mask scoop={scoop} 10 sparse paints {:?}",
                start.elapsed()
            );
        }
    }
}

#[test]
fn oversized_clip_mask_matches_reference_corners_and_sparse_paint() {
    let radii = Corners {
        top_left: 40.0,
        top_right: 31.5,
        bottom_right: 22.75,
        bottom_left: 13.0,
    };
    #[cfg(feature = "renderer-gpu")]
    let mut gpu = std::env::var_os("MESH_REQUIRE_GPU").map(|_| {
        let mut context = crate::gpu::GpuContext::headless().unwrap();
        let target = context.offscreen_target(64, 64).unwrap();
        (context, target)
    });
    let enabled_gpu =
        cfg!(feature = "renderer-gpu") && std::env::var_os("MESH_REQUIRE_GPU").is_some();
    for hardware in std::iter::once(false).chain(enabled_gpu.then_some(true)) {
        for shapes in ["round", "scoop round scoop round"] {
            let shapes = mesh_core_elements::style::CornerShapes::from_css(shapes);
            for (right, bottom) in [(false, false), (true, false), (false, true), (true, true)] {
                let mut render = |w: i32, h: i32, scale: f32, sparse: bool, hardware: bool| {
                    let x = if right { 49 - w } else { 6 };
                    let y = if bottom { 49 - h } else { 6 };
                    let draw = |canvas: &skia_safe::Canvas| {
                        canvas.clear(skia_safe::Color::TRANSPARENT);
                        let save = canvas.save();
                        if sparse {
                            canvas.clip_rect(skia_safe::Rect::new(9., 7., 52., 55.), None, false);
                        }
                        canvas.translate((0.25, 0.375));
                        canvas.scale((scale, scale));
                        if w == 160 {
                            // Rasterize the entire reference silhouette at device density
                            // and translate its filtered alpha image into the target.
                            let mut reference = skia_safe::surfaces::raster_n32_premul((
                                (w as f32 * scale) as i32,
                                (h as f32 * scale) as i32,
                            ))
                            .unwrap();
                            reference.canvas().scale((scale, scale));
                            let mut paint = skia_safe::Paint::default();
                            paint.set_anti_alias(true);
                            let bounds = skia_safe::Rect::from_wh(w as f32, h as f32);
                            if shapes.scoops(radii) {
                                reference.canvas().draw_path(
                                    &crate::shape_geometry::scooped_path(bounds, radii, shapes),
                                    &paint,
                                );
                            } else {
                                let corners = [
                                    radii.top_left,
                                    radii.top_right,
                                    radii.bottom_right,
                                    radii.bottom_left,
                                ]
                                .map(|r| skia_safe::Vector::new(r, r));
                                reference.canvas().draw_rrect(
                                    skia_safe::RRect::new_rect_radii(bounds, &corners),
                                    &paint,
                                );
                            }
                            let image = reference.image_snapshot();
                            canvas.translate((x as f32, y as f32));
                            canvas.scale((1.0 / scale, 1.0 / scale));
                            paint.set_shader(
                                image
                                    .to_shader(
                                        (skia_safe::TileMode::Decal, skia_safe::TileMode::Decal),
                                        skia_safe::SamplingOptions::new(
                                            skia_safe::FilterMode::Linear,
                                            skia_safe::MipmapMode::None,
                                        ),
                                        None,
                                    )
                                    .unwrap(),
                            );
                            canvas.draw_paint(&paint);
                        } else {
                            rounded::clip(canvas, ClipRect::new(x, y, w, h), radii, shapes);
                            canvas.draw_paint(&skia_safe::Paint::default());
                        }
                        canvas.restore_to_count(save);
                    };
                    #[cfg(feature = "renderer-gpu")]
                    if hardware {
                        let (context, target) = gpu.as_mut().unwrap();
                        draw(target.canvas());
                        return target.read_back(context).unwrap();
                    }
                    assert!(!hardware);
                    let mut pixels = PixelBuffer::new(64, 64);
                    PixelCanvasSession::new(&mut pixels).with_canvas(draw);
                    pixels
                };
                for scale in [1.0, 1.25, 1.5, 2.0] {
                    let reference = render(160, 120, scale, false, false);
                    let full = render(4096, 2160, scale, false, hardware);
                    let sparse = render(4096, 2160, scale, true, hardware);
                    let (idx, worst) = full
                        .data()
                        .iter()
                        .zip(reference.data())
                        .enumerate()
                        .map(|(i, (a, b))| (i, a.abs_diff(*b)))
                        .max_by_key(|(_, d)| *d)
                        .unwrap();
                    assert!(
                        worst <= 2,
                        "corner ({right},{bottom}) scale {scale} shapes {shapes:?} gpu {hardware} delta {worst} x={} y={} actual={} expected={}",
                        idx / 4 % 64,
                        idx / 256,
                        full.data()[idx],
                        reference.data()[idx]
                    );
                    for y in 7..55 {
                        for x in 9..52 {
                            assert_eq!(full.get_pixel(x, y), sparse.get_pixel(x, y));
                        }
                    }
                }
            }
        }
    }
}

#[cfg(feature = "renderer-gpu")]
#[test]
fn gpu_rounded_fills_match_raster_coverage_at_damage_edges() {
    if std::env::var_os("MESH_REQUIRE_GPU").is_none() {
        return;
    }
    let mut context = crate::gpu::GpuContext::headless().unwrap();
    let mut target = context.offscreen_target(104, 80).unwrap();
    let full = full_clip(104, 80);
    for radii in [
        Corners::all(13.0),
        Corners {
            top_left: 33.25,
            top_right: 4.5,
            bottom_right: 18.0,
            bottom_left: 1.75,
        },
    ] {
        for phase in [(0.0, 0.0), (0.25, 0.75)] {
            let draw = |session: &mut PixelCanvasSession<'_>, clip| {
                let save = session
                    .with_canvas(|canvas| {
                        canvas.clear(skia_safe::Color::TRANSPARENT);
                        let save = canvas.save();
                        canvas.translate(phase);
                        save
                    })
                    .unwrap();
                SkiaPaintBackend.execute_commands_in_session(
                    session,
                    &[PainterCommand::DrawRoundedRect {
                        rect: bounds(),
                        radii,
                        paint: PainterPaint::fill(Color {
                            r: 32,
                            g: 155,
                            b: 200,
                            a: 192,
                        }),
                        clip,
                    }],
                    &mut Vec::new(),
                );
                session.with_canvas(|canvas| {
                    canvas.restore_to_count(save);
                });
            };
            let mut reference = PixelBuffer::new(104, 80);
            draw(&mut PixelCanvasSession::new(&mut reference), full);
            draw(&mut target.session(), full);
            let all = target.read_back(&mut context).unwrap();
            let delta = all
                .data()
                .iter()
                .zip(reference.data())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(
                delta <= 2,
                "{radii:?} phase {phase:?}: worst channel delta {delta}"
            );
            for clip in [ClipRect::new(11, 8, 15, 25), ClipRect::new(66, 43, 8, 18)] {
                draw(&mut target.session(), clip);
                let sparse = target.read_back(&mut context).unwrap();
                for y in
                    clip.y + i32::from(phase.1 >= 0.5)..clip.bottom() + i32::from(phase.1 >= 0.5)
                {
                    for x in
                        clip.x + i32::from(phase.0 >= 0.5)..clip.right() + i32::from(phase.0 >= 0.5)
                    {
                        assert_eq!(
                            all.get_pixel(x as _, y as _),
                            sparse.get_pixel(x as _, y as _)
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn phased_rounded_shapes_at_signed_extents_reach_the_visible_canvas() {
    let mut buffer = PixelBuffer::new(32, 32);
    let mut session = PixelCanvasSession::new(&mut buffer);
    session.with_canvas(|canvas| {
        canvas.translate((0.25, 0.25));
    });
    SkiaPaintBackend.execute_commands_in_session(
        &mut session,
        &[PainterCommand::DrawRoundedRect {
            rect: ClipRect::new(0, 0, i32::MAX, 32),
            radii: Corners::all(8.0),
            paint: PainterPaint::fill(Color::WHITE),
            clip: full_clip(32, 32),
        }],
        &mut Vec::new(),
    );
    drop(session);
    assert_eq!(buffer.get_pixel(10, 10), Color::WHITE);
    assert_eq!(buffer.get_pixel(0, 0).a, 0);
}

#[test]
fn oversized_rounded_fill_and_ring_match_circle_area_under_sparse_damage() {
    #[cfg(feature = "renderer-gpu")]
    let mut gpu = std::env::var_os("MESH_REQUIRE_GPU").map(|_| {
        let mut context = crate::gpu::GpuContext::headless().unwrap();
        let target = context.offscreen_target(64, 64).unwrap();
        (context, target)
    });
    let enabled = cfg!(feature = "renderer-gpu") && std::env::var_os("MESH_REQUIRE_GPU").is_some();
    for hardware in std::iter::once(false).chain(enabled.then_some(true)) {
        for ring in [false, true] {
            let ink = if ring {
                Color {
                    r: 44,
                    g: 180,
                    b: 223,
                    a: 177,
                }
            } else {
                Color::WHITE
            };
            let paint = PainterPaint::fill(ink);
            let rect = ClipRect::new(-415, -415, 4096, 4096);
            let radii = Corners {
                top_left: 1536.0,
                ..Corners::zero()
            };
            let mut draw = |clip| {
                let cmd = if ring {
                    PainterCommand::DrawBorder {
                        rect,
                        radii,
                        widths: mesh_core_elements::style::Edges::all(7.5),
                        paint,
                        clip,
                    }
                } else {
                    PainterCommand::DrawRoundedRect {
                        rect,
                        radii,
                        paint,
                        clip,
                    }
                };
                #[cfg(feature = "renderer-gpu")]
                if hardware {
                    let (context, target) = gpu.as_mut().unwrap();
                    target.canvas().clear(skia_safe::Color::TRANSPARENT);
                    SkiaPaintBackend.execute_commands_in_session(
                        &mut target.session(),
                        &[cmd],
                        &mut Vec::new(),
                    );
                    return target.read_back(context).unwrap();
                }
                let mut pixels = PixelBuffer::new(64, 64);
                SkiaPaintBackend.execute_commands(&mut pixels, &[cmd], &mut Vec::new());
                pixels
            };
            let full = draw(full_clip(64, 64));
            let clip = ClipRect::new(25, 30, 20, 19);
            let sparse = draw(clip);
            for y in 0..64 {
                for x in 0..64 {
                    let center = 1536.0 - 415.0;
                    let distance = (f64::from(x) + 0.5 - center).hypot(f64::from(y) + 0.5 - center);
                    let inside = |d: f64| d <= 1536.0 && (!ring || d >= 1528.5);
                    let mut expected = u8::from(inside(distance)) * 255;
                    if (distance - 1536.0).abs() < 1.0 || (ring && (distance - 1528.5).abs() < 1.0)
                    {
                        let mut covered = 0;
                        for sy in 0..32 {
                            for sx in 0..32 {
                                let dx = f64::from(x) + (f64::from(sx) + 0.5) / 32.0 - center;
                                let dy = f64::from(y) + (f64::from(sy) + 0.5) / 32.0 - center;
                                covered += u32::from(inside(dx.hypot(dy)));
                            }
                        }
                        expected = ((covered * 255 + 512) / 1024) as u8;
                    }
                    let expected = ((u16::from(expected) * u16::from(ink.a) + 127) / 255) as u8;
                    let alpha = full.get_pixel(x, y).a;
                    assert!(
                        alpha.abs_diff(expected) <= 4,
                        "hardware={hardware} ring={ring} ({x},{y}) alpha {alpha}, expected {expected}"
                    );
                    let in_clip = (25..45).contains(&x) && (30..49).contains(&y);
                    assert_eq!(
                        sparse.get_pixel(x, y),
                        if in_clip {
                            full.get_pixel(x, y)
                        } else {
                            Color::TRANSPARENT
                        }
                    );
                }
            }
        }
    }
}

#[test]
#[ignore = "release sparse oversized rounded fill workload"]
fn oversized_corner_repaint_cost() {
    let mut buffer = PixelBuffer::new(64, 64);
    let mut radius = 1536.0;
    let mut draw = |radius| {
        let cmd = PainterCommand::DrawRoundedRect {
            rect: ClipRect::new(-415, -415, 4096, 4096),
            radii: Corners {
                top_left: radius,
                ..Corners::zero()
            },
            paint: PainterPaint::fill(Color::WHITE),
            clip: ClipRect::new(18, 19, 32, 32),
        };
        SkiaPaintBackend.execute_commands(&mut buffer, &[cmd], &mut Vec::new());
    };
    for changing in [false, true] {
        draw(radius);
        for _ in 0..5 {
            let start = std::time::Instant::now();
            for _ in 0..5 {
                if changing {
                    radius += 0.125;
                }
                draw(radius);
            }
            eprintln!(
                "five 32x32 repaints on a 4096x4096 rounded box, changing radius={changing}: {:?}",
                start.elapsed()
            );
        }
    }
}
