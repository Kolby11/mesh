use super::super::*;
use super::common::*;
use crate::PaintCommandClass;
use crate::display_list::{DamageRect, DisplayListRepaintPolicy, RetainedDisplayList};
use mesh_core_elements::layout::LayoutRect;

#[test]
fn signed_device_clips_keep_only_visible_pixels() {
    assert_eq!(clip_to_tuple(ClipRect::new(-4, -2, 10, 5)), (0, 0, 6, 3));
    assert_eq!(clip_to_tuple(ClipRect::new(-10, 3, 5, 5)), (0, 0, 0, 0));
    let right = ClipRect::new(i32::MAX - 4, 1, 16, 5);
    assert_eq!(
        intersect_clip(right, right),
        ClipRect::new(i32::MAX - 4, 1, 4, 5)
    );
    assert!(right.intersect(ClipRect::new(i32::MIN, 1, 3, 5)).is_none());
}

#[test]
fn multi_region_selected_paint_matches_repeated_single_region_replay() {
    let (list, clips) = multi_region_fixture();
    let damages: Vec<_> = clips
        .iter()
        .map(|&(x, y, width, height)| DamageRect {
            x,
            y,
            width,
            height,
        })
        .collect();
    let selected =
        list.select_paint_commands_for_rects(&damages, DisplayListRepaintPolicy::MinimalDamage);
    let engine = FrontendRenderEngine::new();
    let mut repeated = PixelBuffer::new(512, 512);
    let mut batched = PixelBuffer::new(512, 512);
    let mut attributed = PixelBuffer::new(512, 512);

    for &clip in &clips {
        engine.render_selected_display_list_for_module(
            &selected,
            &mut repeated,
            1.0,
            Some(clip),
            None,
            None,
        );
    }
    engine.render_selected_display_list_regions_for_module(
        &selected,
        &mut batched,
        1.0,
        &clips,
        None,
        None,
    );
    let attribution = engine.render_selected_display_list_regions_for_module_with_attribution(
        &selected,
        &mut attributed,
        1.0,
        &clips,
        None,
        None,
    );

    assert_eq!(batched.data(), repeated.data());
    assert_eq!(attributed.data(), repeated.data());
    assert!(attribution.get(PaintCommandClass::Primitive).command_count > 0);
}

fn opacity_grid() -> RetainedDisplayList {
    let mut group = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 512.0,
            height: 512.0,
        },
        Color::from_hex("#204060a0").unwrap(),
    );
    group.id = 1;
    group.computed_style.opacity = 0.7;
    for row in 0..16 {
        for col in 0..16 {
            let mut cell = node(
                "box",
                LayoutRect {
                    x: (col * 32) as f32,
                    y: (row * 32) as f32,
                    width: 30.0,
                    height: 30.0,
                },
                Color::from_hex("#ee6040c0").unwrap(),
            );
            cell.id = 2 + row * 16 + col;
            cell.computed_style.border_radius = mesh_core_elements::style::Corners::all(7.0);
            group.children.push(cell);
        }
    }
    let mut list = RetainedDisplayList::default();
    list.update(&group, 512, 512, true, true);
    list
}

#[test]
fn disjoint_region_clips_preserve_pixels_inside_and_outside_an_opacity_group() {
    let list = opacity_grid();
    let regions = [(1, 1, 46, 31), (6, 40, 28, 17), (36, 40, 35, 38)];
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 512,
            height: 512,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );
    let engine = FrontendRenderEngine::new();
    let mut reference = PixelBuffer::new(512, 512);
    reference.clear(Color::WHITE);
    for clip in regions {
        engine.render_selected_display_list_for_module(
            &selected,
            &mut reference,
            1.0,
            Some(clip),
            None,
            None,
        );
    }
    for attributed in [false, true] {
        let mut actual = PixelBuffer::new(512, 512);
        actual.clear(Color::WHITE);
        if attributed {
            engine.render_selected_display_list_regions_for_module_with_attribution(
                &selected,
                &mut actual,
                1.0,
                &regions,
                None,
                None,
            );
        } else {
            engine.render_selected_display_list_regions_for_module(
                &selected,
                &mut actual,
                1.0,
                &regions,
                None,
                None,
            );
        }
        let diff = actual
            .data()
            .chunks_exact(4)
            .zip(reference.data().chunks_exact(4))
            .filter(|(left, right)| left != right)
            .count();
        assert_eq!(diff, 0, "attributed={attributed}");
    }
}

#[test]
#[ignore = "release opacity group multi-rect profile"]
fn opacity_group_multi_rect_profile() {
    assert!(!cfg!(debug_assertions));
    let list = opacity_grid();
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 512,
            height: 512,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );
    let engine = FrontendRenderEngine::new();
    let mut target = PixelBuffer::new(512, 512);
    #[cfg(feature = "renderer-gpu")]
    let mut gpu = std::env::var_os("MESH_REQUIRE_GPU").map(|_| {
        let mut context = crate::gpu::GpuContext::headless().unwrap();
        let target = context.offscreen_target(512, 512).unwrap();
        (context, target)
    });
    for (count, stride) in [(2, 16), (2, 256), (8, 24), (16, 32)] {
        let clips: Vec<_> = (0..count)
            .map(|i| (i * stride, i * stride, 12, 12))
            .collect();
        let paint = |session: &mut PixelCanvasSession<'_>, batched| {
            if batched {
                engine.render_selected_display_list_regions_for_module_in_session(
                    &selected, session, 1.0, &clips, None, None,
                );
            } else {
                for &clip in &clips {
                    engine.render_selected_display_list_for_module_in_session(
                        &selected,
                        session,
                        1.0,
                        Some(clip),
                        None,
                        None,
                    );
                }
            }
        };
        let measure = |device, time: &mut dyn FnMut(bool, u32) -> std::time::Duration| {
            time(false, 2);
            time(true, 2);
            for run in 0..3 {
                for batched in [run % 2 == 0, run % 2 != 0] {
                    eprintln!(
                        "{device} layer clips count={count} stride={stride} batched={batched} frames=20 total={:?}",
                        time(batched, 20)
                    );
                }
            }
        };
        measure("CPU", &mut |batched, frames| {
            let start = std::time::Instant::now();
            let mut session = PixelCanvasSession::new(&mut target);
            for _ in 0..frames {
                paint(&mut session, batched);
            }
            start.elapsed()
        });
        #[cfg(feature = "renderer-gpu")]
        if let Some((context, target)) = gpu.as_mut() {
            let mut render = |batched| {
                target.canvas().clear(skia_safe::Color::WHITE);
                paint(&mut target.session(), batched);
                target.read_back(context).unwrap()
            };
            let reference = render(false);
            let batched = render(true);
            let worst = reference
                .data()
                .iter()
                .zip(batched.data())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(
                worst <= 1,
                "GPU clip pixels count={count} stride={stride} worst={worst}"
            );
            measure("GPU", &mut |batched, frames| {
                context.finish();
                let start = std::time::Instant::now();
                for _ in 0..frames {
                    paint(&mut target.session(), batched);
                    context.flush();
                }
                context.finish();
                start.elapsed()
            });
        }
    }
}

#[test]
fn overlapping_multi_region_paint_preserves_region_major_replay() {
    let (list, _) = multi_region_fixture();
    let clips = [(0, 0, 48, 32), (24, 0, 48, 32)];
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 72,
            height: 32,
        }),
        DisplayListRepaintPolicy::MinimalDamage,
    );
    let engine = FrontendRenderEngine::new();
    let mut repeated = PixelBuffer::new(512, 512);
    let mut batched = PixelBuffer::new(512, 512);

    for &clip in &clips {
        engine.render_selected_display_list_for_module(
            &selected,
            &mut repeated,
            1.0,
            Some(clip),
            None,
            None,
        );
    }
    engine.render_selected_display_list_regions_for_module(
        &selected,
        &mut batched,
        1.0,
        &clips,
        None,
        None,
    );

    assert_eq!(batched.data(), repeated.data());
}

#[test]
fn attributed_selected_paint_preserves_pixels_and_classifies_commands() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 96.0,
            height: 32.0,
        },
        Color {
            r: 20,
            g: 30,
            b: 40,
            a: 255,
        },
    );
    root.children
        .push(text_node("profile me", 4.0, 4.0, 80.0, 20.0, Color::WHITE));

    let mut list = RetainedDisplayList::default();
    list.update(&root, 96, 32, true, true);
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 96,
            height: 32,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );
    let engine = FrontendRenderEngine::new();
    let mut normal = PixelBuffer::new(96, 32);
    engine.render_selected_display_list_for_module(&selected, &mut normal, 1.0, None, None, None);
    let mut attributed = PixelBuffer::new(96, 32);
    let metrics = engine.render_selected_display_list_for_module_with_attribution(
        &selected,
        &mut attributed,
        1.0,
        None,
        None,
        None,
    );

    assert_eq!(attributed.data(), normal.data());
    assert!(
        metrics.get(PaintCommandClass::Primitive).command_count > 0,
        "the root's batched self paint must be attributed as a primitive"
    );
    assert!(
        metrics.get(PaintCommandClass::Text).command_count > 0,
        "the text node must be attributed as text"
    );
}

#[test]
fn blend_mode_multiply_and_screen_composite_with_backdrop() {
    let red = Color {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };
    let blue = Color {
        r: 0,
        g: 0,
        b: 255,
        a: 255,
    };
    let clip = full_clip(8, 8);
    let rect = clip;

    // Multiply: red (255,0,0) * blue (0,0,255) / 255 = black on every channel.
    let mut buffer = PixelBuffer::new(8, 8);
    let mut diagnostics = Vec::new();
    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[
            PainterCommand::DrawRect {
                rect,
                paint: PainterPaint::fill(red),
                clip,
            },
            PainterCommand::DrawRect {
                rect,
                paint: PainterPaint::fill(blue).with_blend_mode(PainterBlendMode::Multiply),
                clip,
            },
        ],
        &mut diagnostics,
    );
    assert!(diagnostics.is_empty(), "blend modes must not diagnose");
    let p = pixel(&buffer, 4, 4);
    assert!(
        p.r < 8 && p.g < 8 && p.b < 8,
        "multiply over red should be black, got {p:?}"
    );

    // Screen: 255 - (255-dst)*(255-src)/255 → red over blue yields magenta.
    let mut buffer = PixelBuffer::new(8, 8);
    SkiaPaintBackend.execute_commands(
        &mut buffer,
        &[
            PainterCommand::DrawRect {
                rect,
                paint: PainterPaint::fill(red),
                clip,
            },
            PainterCommand::DrawRect {
                rect,
                paint: PainterPaint::fill(blue).with_blend_mode(PainterBlendMode::Screen),
                clip,
            },
        ],
        &mut Vec::new(),
    );
    let p = pixel(&buffer, 4, 4);
    assert!(
        p.r > 247 && p.g < 8 && p.b > 247,
        "screen of red and blue should be magenta, got {p:?}"
    );
}

#[test]
fn node_opacity_isolated_from_descendant_primitives() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 16.0,
        },
        Color::WHITE,
    );
    let mut group = node(
        "box",
        LayoutRect {
            x: 2.0,
            y: 2.0,
            width: 12.0,
            height: 12.0,
        },
        Color::from_hex("#ff0000").unwrap(),
    );
    group.computed_style.opacity = 0.5;
    group.children.push(node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 12.0,
            height: 12.0,
        },
        Color::from_hex("#0000ff").unwrap(),
    ));
    root.children.push(group);

    let engine = FrontendRenderEngine::new();
    let mut buffer = PixelBuffer::new(16, 16);
    engine.render_tree(&root, &mut buffer, 1.0);

    // The child covers the group's red background before the group is
    // composited. Applying opacity per primitive would leave an opaque blue
    // child; an isolated group produces blue at half opacity over white.
    let color = pixel(&buffer, 8, 8);
    assert!((120..=136).contains(&color.r), "{color:?}");
    assert!((120..=136).contains(&color.g), "{color:?}");
    assert!(color.b > 247, "{color:?}");
}

#[test]
fn node_blend_mode_isolated_from_descendant_primitives() {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 16.0,
        },
        Color::from_hex("#ff0000").unwrap(),
    );
    let mut group = node(
        "box",
        LayoutRect {
            x: 2.0,
            y: 2.0,
            width: 12.0,
            height: 12.0,
        },
        Color::from_hex("#00ff00").unwrap(),
    );
    group.computed_style.mix_blend_mode = mesh_core_elements::BlendMode::Multiply;
    group.children.push(node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 12.0,
            height: 12.0,
        },
        Color::from_hex("#0000ff").unwrap(),
    ));
    root.children.push(group);

    let engine = FrontendRenderEngine::new();
    let mut buffer = PixelBuffer::new(16, 16);
    engine.render_tree(&root, &mut buffer, 1.0);

    // The group's source is blue after its child paints over its green
    // background. Multiplying that complete group with the red backdrop is
    // black; per-primitive blend mode would leave the child blue.
    let color = pixel(&buffer, 8, 8);
    assert!(color.r < 8 && color.g < 8 && color.b < 8, "{color:?}");
}

#[test]
fn checked_checkbox_indicator_rasterizes_checkmark_glyph() {
    let layout = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 24.0,
        height: 24.0,
    };
    let bg = Color {
        r: 10,
        g: 20,
        b: 30,
        a: 255,
    };
    let white = Color {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };

    let count_light_pixels = |node: &WidgetNode| {
        let engine = FrontendRenderEngine::new();
        let mut buffer = PixelBuffer::new(24, 24);
        engine.render_tree(node, &mut buffer, 1.0);
        let mut light = 0;
        for y in 0..24 {
            for x in 0..24 {
                let p = pixel(&buffer, x, y);
                if p.r > 180 && p.g > 180 && p.b > 180 {
                    light += 1;
                }
            }
        }
        light
    };

    let indicator = |checked: bool| {
        let mut indicator = node("box", layout, bg);
        indicator.set_control_part(mesh_core_elements::ControlPart::CheckboxIndicator);
        indicator
            .state
            .set(mesh_core_elements::NodeState::CHECKED, checked);
        indicator.computed_style.color = white;
        indicator
    };
    let checked = indicator(true);
    assert!(
        count_light_pixels(&checked) > 0,
        "a checked checkbox must rasterize a light checkmark over its dark box"
    );

    let unchecked = indicator(false);
    assert_eq!(
        count_light_pixels(&unchecked),
        0,
        "an unchecked checkbox paints no checkmark"
    );
}

#[test]
fn damage_that_overlaps_after_device_rounding_repaints_translucent_content_once() {
    // RND-01: at 1.5x, logical rects ending at 11 and starting at 10 round
    // out to device columns 0..17 and 15..30, which share two columns. The
    // final damage stage makes them disjoint, so the translucent children
    // are composited once, exactly as a full repaint draws them.
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 64.0,
            height: 32.0,
        },
        mesh_core_elements::style::Color {
            r: 30,
            g: 30,
            b: 30,
            a: 160,
        },
    );
    root.id = 1;
    let mut list = RetainedDisplayList::default();
    list.update(&root, 64, 32, true, true);
    let scale = 1.5;
    let size = 96;
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 64,
            height: 32,
        }),
        DisplayListRepaintPolicy::MinimalDamage,
    );
    let engine = FrontendRenderEngine::new();
    let mut full = PixelBuffer::new(size, size);
    engine.render_selected_display_list_for_module(&selected, &mut full, scale, None, None, None);

    let logical = [
        DamageRect {
            x: 0,
            y: 0,
            width: 11,
            height: 20,
        },
        DamageRect {
            x: 10,
            y: 0,
            width: 10,
            height: 20,
        },
    ];
    let device = crate::DeviceDamage::from_logical(&logical, scale, size, size);
    let mut partial = full.clone();
    let mut regions = Vec::new();
    for rect in device.rects() {
        partial.clear_rect(
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            mesh_core_elements::style::Color::TRANSPARENT,
        );
        regions.push((rect.x, rect.y, rect.width, rect.height));
    }
    engine.render_selected_display_list_regions_for_module(
        &selected,
        &mut partial,
        scale,
        &regions,
        None,
        None,
    );

    assert_eq!(partial.data(), full.data());
}

#[test]
#[ignore = "release retained leaf opacity workload"]
fn leaf_fill_opacity_cost() {
    measure_leaf_opacity(None);
}

#[test]
#[ignore = "release retained image opacity workload"]
fn leaf_image_opacity_cost() {
    let (_directory, path) = opacity_tile_image();
    measure_leaf_opacity(path.to_str());
}

fn opacity_tile_image() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tile.png");
    image::RgbaImage::from_fn(48, 48, |x, y| {
        image::Rgba([(x * 5) as u8, (y * 3) as u8, 120, (x * 2 + 128) as u8])
    })
    .save(&path)
    .unwrap();
    (dir, path)
}

fn measure_leaf_opacity(image_path: Option<&str>) {
    let engine = FrontendRenderEngine::new();
    let mut buffer = PixelBuffer::new(512, 512);
    for corner in [0.0, 7.0] {
        let root = leaf_opacity_grid(image_path, corner);
        let mut list = RetainedDisplayList::default();
        list.update(&root, 512, 512, true, true);
        let selected = list.select_paint_commands(
            Some(DamageRect {
                x: 0,
                y: 0,
                width: 512,
                height: 512,
            }),
            DisplayListRepaintPolicy::FullSurface,
        );
        let layers = list
            .paint_commands()
            .iter()
            .filter(|cmd| cmd.kind == crate::DisplayPaintCommandKind::PushCompositingLayer)
            .count();
        let mut sample = |frames| {
            let now = std::time::Instant::now();
            for _ in 0..frames {
                engine.render_selected_display_list_for_module(
                    &selected,
                    &mut buffer,
                    1.0,
                    None,
                    None,
                    None,
                );
            }
            now.elapsed()
        };
        sample(2);
        for _ in 0..3 {
            eprintln!(
                "256 leaves radius={corner} group_layers={layers} 30 frames {:?}",
                sample(30)
            );
        }
    }
}

fn leaf_opacity_grid(image_path: Option<&str>, corner: f32) -> mesh_core_elements::WidgetNode {
    let bounds = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 512.0,
        height: 512.0,
    };
    let mut root = node("box", bounds, Color::from_hex("#203040").unwrap());
    root.id = 1;
    for i in 0..256 {
        let rect = LayoutRect {
            x: ((i % 16) * 32) as f32,
            y: ((i / 16) * 32) as f32,
            width: 30.0,
            height: 30.0,
        };
        let mut cell = node("box", rect, Color::from_hex("#e87849d0").unwrap());
        if let Some(path) = image_path {
            cell.computed_style.background_color = Color::TRANSPARENT;
            cell.computed_style.background_paint =
                mesh_core_elements::style::BackgroundPaint::Image(
                    mesh_core_elements::style::StyleImageSource { path: path.into() },
                );
        }
        cell.id = i + 2;
        cell.computed_style.opacity = 0.625;
        cell.computed_style.border_radius = mesh_core_elements::style::Corners::all(corner);
        root.children.push(cell);
    }
    root
}

#[cfg(feature = "renderer-gpu")]
#[test]
#[ignore = "release synchronized GPU image opacity workload"]
fn gpu_image_leaf_opacity_cost() {
    let (_directory, path) = opacity_tile_image();
    let engine = FrontendRenderEngine::new();
    let mut context = crate::gpu::GpuContext::headless().unwrap();
    let mut target = context.offscreen_target(512, 512).unwrap();
    for corner in [0.0, 7.0] {
        let direct = leaf_opacity_grid(path.to_str(), corner);
        let mut grouped = direct.clone();
        for cell in &mut grouped.children {
            let mut child = node("box", LayoutRect::default(), Color::TRANSPARENT);
            child.id = cell.id + 256;
            cell.children.push(child);
        }
        let lists = [direct, grouped].map(|root| {
            let mut list = RetainedDisplayList::default();
            list.update(&root, 512, 512, true, true);
            list
        });
        let selections = lists.each_ref().map(|list| {
            list.select_paint_commands(
                Some(DamageRect {
                    x: 0,
                    y: 0,
                    width: 512,
                    height: 512,
                }),
                DisplayListRepaintPolicy::FullSurface,
            )
        });
        for trial in 0..3 {
            for grouped in [trial % 2 == 0, trial % 2 != 0] {
                let mut frame = || {
                    engine.render_selected_display_list_for_module_in_session(
                        &selections[grouped as usize],
                        &mut target.session(),
                        1.0,
                        None,
                        None,
                        None,
                    );
                    context.finish();
                };
                frame();
                let start = std::time::Instant::now();
                for _ in 0..30 {
                    frame();
                }
                eprintln!(
                    "{} radius={corner} grouped={grouped} 30 frames {:?}",
                    context.renderer(),
                    start.elapsed()
                );
            }
        }
    }
}
