use super::super::super::*;
use super::super::common::*;
use crate::display_list::{
    BackdropBlurPolicy, DamageRect, DisplayListRepaintPolicy, RetainedDisplayList,
};
use mesh_core_elements::layout::LayoutRect;

/// Per-element routing (04 §10): with a compositor blur protocol, the
/// compositor blurs the desktop behind the surface, and MESH still blurs the
/// in-surface content beneath a frosted element. A frosted root over an empty
/// buffer — the navigation bar — leaves its pixels untouched.
#[test]
fn compositor_policy_blurs_only_in_surface_content() {
    let red = Color {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };
    let full = DamageRect {
        x: 0,
        y: 0,
        width: 32,
        height: 32,
    };
    let engine = FrontendRenderEngine::new();

    let mut list = RetainedDisplayList::default();
    list.update(&backdrop_blur_scene(red), 32, 32, true, true);
    assert_eq!(list.backdrop_filter_regions().len(), 1);
    let selected = list.select_paint_commands(Some(full), DisplayListRepaintPolicy::FullSurface);
    let mut buffer = PixelBuffer::new(32, 32);
    engine.render_selected_display_list_for_module(&selected, &mut buffer, 1.0, None, None, None);
    let outside = pixel(&buffer, 4, 16);
    assert!(
        outside.r > 247 && outside.b < 8,
        "pixels outside the frosted element stay unfiltered, got {outside:?}"
    );
    let inside = pixel(&buffer, 15, 16);
    assert!(
        inside.r > 0 && inside.b > 0 && inside.r < 255 && inside.b < 255,
        "in-surface content beneath the element is blurred, got {inside:?}"
    );

    let root = frosted_root_bar(Color {
        r: 40,
        g: 40,
        b: 40,
        a: 255,
    });
    let mut list = RetainedDisplayList::default();
    list.update(&root, 64, 24, true, true);
    assert!(list.backdrop_filter_regions().is_empty());
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 64,
            height: 24,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );
    let mut flat = PixelBuffer::new(64, 24);
    engine.render_selected_display_list_for_module(&selected, &mut flat, 1.0, None, None, None);
    let mut reference = RetainedDisplayList::default();
    reference.set_backdrop_blur_policy(BackdropBlurPolicy::Rejected);
    reference.update(&root, 64, 24, true, true);
    let selected = reference.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 64,
            height: 24,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );
    let mut unblurred = PixelBuffer::new(64, 24);
    engine.render_selected_display_list_for_module(
        &selected,
        &mut unblurred,
        1.0,
        None,
        None,
        None,
    );
    assert!(
        flat.data() == unblurred.data(),
        "a frosted root over an empty buffer paints exactly its unblurred pixels"
    );
}

#[test]
fn in_surface_blur_preserves_uniform_backdrop_alpha() {
    let mut root = backdrop_blur_scene(Color {
        r: 255,
        g: 0,
        b: 0,
        a: 128,
    });
    root.children[1].computed_style.background_color.a = 128;
    root.children[2].layout = root.layout;
    root.children[2].computed_style.border_radius = Corners::all(5.0);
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
    let engine = FrontendRenderEngine::new();
    let mut buffer = PixelBuffer::new(32, 32);
    engine.render_selected_display_list_for_module(&selected, &mut buffer, 1.0, None, None, None);
    let center = pixel(&buffer, 15, 16);
    assert!(center.r > 0 && center.b > 0, "{center:?}");
    for y in 0..32 {
        for x in 0..32 {
            assert!(
                pixel(&buffer, x, y).a.abs_diff(128) <= 1,
                "coverage at ({x}, {y}): {:?}",
                pixel(&buffer, x, y)
            );
        }
    }
}

#[test]
fn own_group_backdrop_blurs_parent_before_applying_opacity() {
    let engine = FrontendRenderEngine::new();
    let red = Color::from_hex("#ff0000").unwrap();
    let mut scene = backdrop_blur_scene(red);
    let mut child = node(
        "box",
        LayoutRect {
            x: 4.0,
            y: 8.0,
            width: 3.0,
            height: 8.0,
        },
        Color::WHITE,
    );
    child.id = 5;
    scene.children[2].children.push(child);
    for alpha in [128, 255] {
        scene.children[0].computed_style.background_color.a = alpha;
        scene.children[1].computed_style.background_color.a = alpha;
        for gpu in [false, true] {
            if gpu
                && !(cfg!(feature = "renderer-gpu")
                    && std::env::var_os("MESH_REQUIRE_GPU").is_some())
            {
                continue;
            }
            for scale in [1.0, 1.5, 2.0] {
                let mut flat = scene.clone();
                flat.children.pop();
                let (_, base) = affine_fixture_pixels(&engine, &flat, scale, false, gpu);
                for (radius, live) in [(0.0, false), (7.0, false), (7.0, true)] {
                    let pane = &mut scene.children[2].computed_style;
                    pane.backdrop_filter.refract = live;
                    pane.backdrop_filter.refract_depth = if live { 12.0 } else { 0.0 };
                    pane.backdrop_filter.refract_edge = if live { 6.0 } else { 0.0 };
                    pane.backdrop_filter.dispersion = if live { 4.0 } else { 0.0 };
                    scene.children[2].computed_style.border_radius = Corners::all(radius);
                    scene.children[2].computed_style.opacity = 1.0;
                    let (_, full) = affine_fixture_pixels(&engine, &scene, scale, false, gpu);
                    scene.children[2].computed_style.opacity = 0.5;
                    let (list, half) = affine_fixture_pixels(&engine, &scene, scale, false, gpu);
                    assert_eq!(list.backdrop_filter_regions().len(), 1);
                    for (i, ((a, b), actual)) in base
                        .data()
                        .iter()
                        .zip(full.data())
                        .zip(half.data())
                        .enumerate()
                    {
                        let expected = (u16::from(*a) + u16::from(*b)).div_ceil(2) as u8;
                        assert!(
                            actual.abs_diff(expected) <= 2,
                            "byte {i} scale {scale} gpu {gpu} radius {radius} alpha {alpha}: {actual}, expected {expected}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn nested_opacity_group_clamps_backdrop_blur_to_its_own_pixels() {
    let full = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 48.0,
        height: 48.0,
    };
    let inset = LayoutRect {
        x: 8.0,
        y: 8.0,
        width: 32.0,
        height: 32.0,
    };
    let mut root = node("box", full, Color::from_hex("#0000ff").unwrap());
    root.id = 1;
    let mut group = node("box", inset, Color::from_hex("#ff0000").unwrap());
    group.id = 2;
    group.computed_style.opacity = 0.5;
    let mut pane = node("box", inset, Color::TRANSPARENT);
    pane.id = 3;
    pane.computed_style.backdrop_filter = VisualFilter::blur(6.0);
    group.children.push(pane);
    root.children.push(group);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 48, 48, true, true);
    let [backdrop] = list.backdrop_filter_regions() else {
        panic!("expected one backdrop region")
    };
    assert_eq!(
        backdrop.region,
        DamageRect {
            x: 8,
            y: 8,
            width: 32,
            height: 32
        }
    );
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 48,
            height: 48,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );
    let mut buffer = PixelBuffer::new(48, 48);
    FrontendRenderEngine::new().render_selected_display_list_for_module(
        &selected,
        &mut buffer,
        1.0,
        None,
        None,
        None,
    );
    let center = pixel(&buffer, 24, 24);
    assert!(
        center.r.abs_diff(128) <= 1 && center.b.abs_diff(127) <= 1,
        "{center:?}"
    );
    for y in 8..40 {
        for x in 8..40 {
            assert_eq!(pixel(&buffer, x, y), center, "at ({x}, {y})");
        }
    }

    root.children[0].computed_style.background_color = Color::TRANSPARENT;
    list.update(&root, 48, 48, true, true);
    assert!(
        list.backdrop_filter_regions().is_empty(),
        "the outer blue surface must not supply a nested backdrop"
    );
}

#[test]
fn in_surface_backdrop_filter_uses_the_validated_renderer_fallback() {
    let red = Color {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };
    let root = backdrop_blur_scene(red);

    let mut list = RetainedDisplayList::default();
    list.set_backdrop_blur_policy(BackdropBlurPolicy::InSurfaceFilter);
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

    let engine = FrontendRenderEngine::new();
    let mut buffer = PixelBuffer::new(32, 32);
    engine.render_selected_display_list_for_module(&selected, &mut buffer, 1.0, None, None, None);

    let outside = pixel(&buffer, 4, 16);
    assert!(
        outside.r > 247 && outside.b < 8,
        "pixels outside the fallback region stay unfiltered, got {outside:?}"
    );
    let inside = pixel(&buffer, 12, 16);
    assert!(
        inside.r > 0 && inside.b > 0 && inside.r < 255 && inside.b < 255,
        "in-surface fallback should mix the painted backdrop, got {inside:?}"
    );
    assert!(engine.painter_diagnostics().is_empty());
}

fn recorded_backdrop_filters(root: &WidgetNode) -> usize {
    let mut list = RetainedDisplayList::default();
    list.set_backdrop_blur_policy(BackdropBlurPolicy::InSurfaceFilter);
    list.update(root, 32, 32, true, true);
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 32,
            height: 32,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );
    let backend = RecordingPaintBackend::with_backdrop_blur();
    let engine = FrontendRenderEngine::with_paint_backend(Box::new(backend.clone()));
    let mut buffer = PixelBuffer::new(32, 32);
    engine.render_selected_display_list_for_module(&selected, &mut buffer, 1.0, None, None, None);
    backend
        .recorded_commands()
        .iter()
        .filter(|command| {
            matches!(
                command,
                PainterCommand::ApplyFilter {
                    filter: PainterFilter::Backdrop(_, _),
                    ..
                }
            )
        })
        .count()
}

/// A backdrop with nothing painted beneath it in the surface is transparent,
/// and blurring transparent pixels changes nothing — e.g. a bar whose root
/// carries the `backdrop-filter`. The painter skips that pass.
#[test]
fn in_surface_backdrop_filter_skips_an_empty_backdrop() {
    let mut root = backdrop_blur_scene(Color::TRANSPARENT);
    // Drop the painted left/right boxes: only the frosted node remains.
    root.children.drain(..2);
    assert_eq!(recorded_backdrop_filters(&root), 0);

    let with_content = backdrop_blur_scene(Color {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    });
    assert_eq!(recorded_backdrop_filters(&with_content), 1);
}

#[test]
fn unsupported_in_surface_backdrop_filter_is_rejected_with_diagnostic() {
    let root = backdrop_blur_scene(Color {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    });
    let mut list = RetainedDisplayList::default();
    list.set_backdrop_blur_policy(BackdropBlurPolicy::InSurfaceFilter);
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

    let backend = RecordingPaintBackend::default();
    let engine = FrontendRenderEngine::with_paint_backend(Box::new(backend.clone()));
    let mut buffer = PixelBuffer::new(32, 32);
    engine.render_selected_display_list_for_module(&selected, &mut buffer, 1.0, None, None, None);

    assert!(engine.painter_diagnostics().iter().any(|diagnostic| {
        diagnostic.feature == UnsupportedPainterFeature::BackdropBlur
            && diagnostic.source.as_ref().and_then(|source| source.node_id) == Some(4)
    }));
    assert!(
        engine
            .paint_backend_snapshot()
            .capabilities
            .iter()
            .any(|capability| capability.feature == "backdrop_blur" && !capability.supported)
    );
    assert!(
        backend
            .recorded_commands()
            .iter()
            .all(|command| !matches!(command, PainterCommand::ApplyFilter { .. }))
    );
}

#[test]
fn rejected_backdrop_filter_is_flat_and_diagnostic() {
    let root = backdrop_blur_scene(Color {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    });
    let mut list = RetainedDisplayList::default();
    list.set_backdrop_blur_policy(BackdropBlurPolicy::Rejected);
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

    let engine = FrontendRenderEngine::new();
    let mut buffer = PixelBuffer::new(32, 32);
    engine.render_selected_display_list_for_module(&selected, &mut buffer, 1.0, None, None, None);

    let inside = pixel(&buffer, 12, 16);
    assert_eq!(inside.r, 255);
    assert_eq!(inside.g, 0);
    assert_eq!(inside.b, 0);
    assert!(engine.painter_diagnostics().iter().any(|diagnostic| {
        diagnostic.feature == UnsupportedPainterFeature::BackdropBlur
            && diagnostic.message.contains("rejected")
    }));
}

/// Changing content beneath a frosted panel and repainting only the expanded
/// sparse damage must produce the same pixels as a fresh full repaint.
/// The retained damage expansion remains deterministic for render backends
/// that can support an in-surface backdrop in the future.
#[test]
fn sparse_repaint_with_backdrop_damage_expansion_matches_full_repaint() {
    for opacity in [1.0, 0.5] {
        assert_sparse_backdrop_matches_full(opacity);
    }
}

fn assert_sparse_backdrop_matches_full(opacity: f32) {
    let red = Color {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };
    let green = Color {
        r: 0,
        g: 255,
        b: 0,
        a: 255,
    };
    let engine = FrontendRenderEngine::new();

    let mut list = RetainedDisplayList::default();
    list.set_backdrop_blur_policy(BackdropBlurPolicy::InSurfaceFilter);
    let mut first = backdrop_blur_scene(red);
    first.children[2].computed_style.opacity = opacity;
    list.update(&first, 32, 32, true, true);
    let mut buffer = PixelBuffer::new(32, 32);
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 32,
            height: 32,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );
    engine.render_selected_display_list_for_module(&selected, &mut buffer, 1.0, None, None, None);

    // Change the left half red → green and repaint only the expanded damage.
    let mut second = backdrop_blur_scene(green);
    second.children[2].computed_style.opacity = opacity;
    list.update(&second, 32, 32, false, true);
    let mut damage: Vec<DamageRect> = list.damage_rects().to_vec();
    assert!(
        !damage.is_empty(),
        "left-half color change must produce damage"
    );
    assert!(
        list.expand_damage_for_blur_regions(&mut damage),
        "damage touching the frosted panel's read region must expand"
    );
    let selected =
        list.select_paint_commands_for_rects(&damage, DisplayListRepaintPolicy::MinimalDamage);
    for rect in &damage {
        buffer.clear_rect(rect.x, rect.y, rect.width, rect.height, Color::TRANSPARENT);
        engine.render_selected_display_list_for_module(
            &selected,
            &mut buffer,
            1.0,
            Some((rect.x, rect.y, rect.width, rect.height)),
            None,
            None,
        );
    }

    let mut full_buffer = PixelBuffer::new(32, 32);
    let full = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 32,
            height: 32,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );
    engine.render_selected_display_list_for_module(&full, &mut full_buffer, 1.0, None, None, None);

    assert_eq!(
        buffer.data(),
        full_buffer.data(),
        "sparse repaint with backdrop damage expansion must match a full repaint"
    );
}

#[test]
fn wallpaper_backed_refraction_preserves_sparse_repaint_pixels() {
    let _guard = crate::resource_state_test_lock();
    let (_directory, engine, list, full) = wallpaper_lens();
    for factor in [0.75, 1.0, 1.25, 1.5, 2.0] {
        let scale = crate::FractionalScale::new(factor);
        let mut target = PixelBuffer::new(
            scale.physical_extent(full.width),
            scale.physical_extent(full.height),
        );
        let selected =
            list.select_paint_commands(Some(full), DisplayListRepaintPolicy::FullSurface);
        engine.render_selected_display_list_for_module(
            &selected,
            &mut target,
            factor,
            None,
            None,
            None,
        );
        let expected = target.data().to_vec();
        for (x, y) in [(8, 6), (140, 6), (8, 75), (140, 75), (77, 6)] {
            let clip = DamageRect {
                x,
                y,
                width: 11,
                height: 14,
            };
            let mut damage = [clip];
            list.expand_damage_for_blur_regions(&mut damage);
            let selected = list
                .select_paint_commands_for_rects(&damage, DisplayListRepaintPolicy::MinimalDamage);
            let expected_area = if x == 77 { clip.area() } else { 152 * 88 };
            assert_eq!(damage[0].area(), expected_area);
            let clip = scale.device_rect(damage[0]).to_damage_rect().unwrap();
            target.clear_rect(clip.x, clip.y, clip.width, clip.height, Color::TRANSPARENT);
            engine.render_selected_display_list_for_module(
                &selected,
                &mut target,
                factor,
                Some((clip.x, clip.y, clip.width, clip.height)),
                None,
                None,
            );
            let differences = expected
                .chunks_exact(4)
                .zip(target.data().chunks_exact(4))
                .filter(|(full, partial)| full != partial)
                .count();
            assert_eq!(differences, 0, "factor {factor}, inside {clip:?}");
        }
    }
    crate::set_backdrop_image(None).unwrap();
}

fn wallpaper_lens() -> (
    tempfile::TempDir,
    FrontendRenderEngine,
    RetainedDisplayList,
    DamageRect,
) {
    let (directory, path) = write_effect_test_image("sparse-wallpaper.png");
    crate::set_backdrop_image(Some(std::path::Path::new(&path))).unwrap();
    let engine = FrontendRenderEngine::new();
    engine.set_backdrop_frame(crate::BackdropFrame {
            compositor_glass: false,
        source_beneath: true,
        origin: (0.0, 0.0),
        output: (160.0, 96.0),
    });
    let rect = |x, y, width, height| LayoutRect {
        x,
        y,
        width,
        height,
    };
    let mut root = node(
        "box",
        rect(0.0, 0.0, 160.0, 96.0),
        Color::from_hex("#604020").unwrap(),
    );
    root.id = 1;
    let mut lens = node("box", rect(4.0, 4.0, 152.0, 88.0), Color::TRANSPARENT);
    lens.id = 2;
    lens.computed_style.border_radius = Corners::all(18.0);
    lens.computed_style.backdrop_filter = VisualFilter {
        blur_radius: 6.0,
        refract: true,
        refract_depth: 20.0,
        refract_edge: 8.0,
        dispersion: 3.0,
        grain: 0.05,
        ..VisualFilter::NONE
    };
    root.children.push(lens);
    let mut list = RetainedDisplayList::default();
    list.set_refraction_source(true);
    list.update(&root, 160, 96, true, true);
    let full = DamageRect {
        x: 0,
        y: 0,
        width: 160,
        height: 96,
    };
    (directory, engine, list, full)
}

#[test]
#[ignore = "release sparse wallpaper lens replay profile"]
fn wallpaper_lens_damage_profile() {
    assert!(!cfg!(debug_assertions));
    let _guard = crate::resource_state_test_lock();
    let (_directory, engine, list, full) = wallpaper_lens();
    let mut buffer = PixelBuffer::new(full.width, full.height);
    let time = |buffer: &mut PixelBuffer, damage: DamageRect, frames| {
        let start = std::time::Instant::now();
        for _ in 0..frames {
            let selected = list.select_paint_commands_for_rects(
                &[damage],
                DisplayListRepaintPolicy::MinimalDamage,
            );
            buffer.clear_rect(
                damage.x,
                damage.y,
                damage.width,
                damage.height,
                Color::TRANSPARENT,
            );
            engine.render_selected_display_list_for_module(
                &selected,
                buffer,
                1.0,
                Some((damage.x, damage.y, damage.width, damage.height)),
                None,
                None,
            );
        }
        start.elapsed()
    };
    let clip = DamageRect {
        x: 77,
        y: 6,
        width: 11,
        height: 14,
    };
    let mut optimized = [clip];
    list.expand_damage_for_blur_regions(&mut optimized);
    time(&mut buffer, full, 2);
    time(&mut buffer, optimized[0], 2);
    for run in 0..3 {
        for rect in if run % 2 == 0 {
            [full, optimized[0]]
        } else {
            [optimized[0], full]
        } {
            eprintln!(
                "wallpaper lens frames=20 area={} total={:?}",
                rect.area(),
                time(&mut buffer, rect, 20)
            );
        }
    }
    crate::set_backdrop_image(None).unwrap();
}

#[test]
fn overlapping_backdrops_repaint_the_complete_lower_input() {
    let rect = |x, width| LayoutRect {
        x,
        y: 0.0,
        width,
        height: 24.0,
    };
    let mut root = node("box", rect(0.0, 100.0), Color::from_hex("#0000ff").unwrap());
    root.id = 1;
    let mut stripe = node("box", rect(24.0, 5.0), Color::from_hex("#ff0000").unwrap());
    stripe.id = 2;
    root.children.push(stripe);
    for (id, x) in [(3, 12.0), (4, 40.0)] {
        let mut pane = node("box", rect(x, 28.0), Color::TRANSPARENT);
        pane.id = id;
        pane.computed_style.backdrop_filter = VisualFilter::blur(4.0);
        root.children.push(pane);
    }

    let engine = FrontendRenderEngine::new();
    let mut list = RetainedDisplayList::default();
    list.update(&root, 100, 24, true, true);
    let mut buffer = PixelBuffer::new(100, 24);
    let full = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 100,
            height: 24,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );
    engine.render_selected_display_list_for_module(&full, &mut buffer, 1.0, None, None, None);
    let expected = buffer.data().to_vec();

    let mut damage = [DamageRect {
        x: 65,
        y: 8,
        width: 1,
        height: 1,
    }];
    list.expand_damage_for_blur_regions(&mut damage);
    let selected =
        list.select_paint_commands_for_rects(&damage, DisplayListRepaintPolicy::MinimalDamage);
    let [area] = damage;
    buffer.clear_rect(area.x, area.y, area.width, area.height, Color::TRANSPARENT);
    engine.render_selected_display_list_for_module(
        &selected,
        &mut buffer,
        1.0,
        Some((area.x, area.y, area.width, area.height)),
        None,
        None,
    );
    let differences = expected
        .chunks_exact(4)
        .zip(buffer.data().chunks_exact(4))
        .filter(|(full, partial)| full != partial)
        .count();
    assert_eq!(differences, 0, "partial repaint of {area:?}");
}

/// Navigation-bar shape: the surface ROOT carries `backdrop-filter` with a
/// translucent background (its in-surface backdrop is empty — the compositor
/// blurs behind the surface), and a child button's background changes on
/// hover. The root contributes no backdrop region, so damage stays sparse;
/// the sparse repaint must still match a full repaint pixel-for-pixel.
fn frosted_root_bar(button_color: Color) -> WidgetNode {
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 64.0,
            height: 24.0,
        },
        Color {
            r: 10,
            g: 10,
            b: 14,
            a: 191,
        },
    );
    root.computed_style.backdrop_filter = VisualFilter::blur(20.0);
    let button = node(
        "box",
        LayoutRect {
            x: 40.0,
            y: 4.0,
            width: 16.0,
            height: 16.0,
        },
        button_color,
    );
    root.children.push(button);
    root.id = 1;
    root.children[0].id = 2;
    root
}

#[test]
fn sparse_hover_repaint_under_frosted_root_matches_full_repaint() {
    let idle = Color {
        r: 40,
        g: 40,
        b: 48,
        a: 255,
    };
    let hover = Color {
        r: 90,
        g: 90,
        b: 110,
        a: 255,
    };
    let engine = FrontendRenderEngine::new();

    let mut list = RetainedDisplayList::default();
    list.update(&frosted_root_bar(idle), 64, 24, true, true);
    let mut buffer = PixelBuffer::new(64, 24);
    let full = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 64,
            height: 24,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );
    engine.render_selected_display_list_for_module(&full, &mut buffer, 1.0, None, None, None);

    // Hover: only the button's background changes.
    list.update(&frosted_root_bar(hover), 64, 24, false, true);
    let mut damage: Vec<DamageRect> = list.damage_rects().to_vec();
    assert!(!damage.is_empty(), "hover change must produce damage");
    list.expand_damage_for_blur_regions(&mut damage);
    let selected =
        list.select_paint_commands_for_rects(&damage, DisplayListRepaintPolicy::MinimalDamage);
    for rect in &damage {
        buffer.clear_rect(rect.x, rect.y, rect.width, rect.height, Color::TRANSPARENT);
        engine.render_selected_display_list_for_module(
            &selected,
            &mut buffer,
            1.0,
            Some((rect.x, rect.y, rect.width, rect.height)),
            None,
            None,
        );
    }

    let mut full_buffer = PixelBuffer::new(64, 24);
    let full = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width: 64,
            height: 24,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );
    engine.render_selected_display_list_for_module(&full, &mut full_buffer, 1.0, None, None, None);

    for y in 0..24 {
        for x in 0..64 {
            let sparse = pixel(&buffer, x, y);
            let fresh = pixel(&full_buffer, x, y);
            assert_eq!(
                sparse, fresh,
                "sparse hover repaint diverged from full repaint at ({x},{y})"
            );
        }
    }
}

/// A red parent with `filter: blur()` and an opaque blue child inside it.
fn blurred_parent_with_child(blur_radius: f32) -> WidgetNode {
    let mut parent = node(
        "box",
        LayoutRect {
            x: 20.0,
            y: 20.0,
            width: 40.0,
            height: 40.0,
        },
        Color::from_hex("#ff0000").unwrap(),
    );
    parent.computed_style.filter = VisualFilter::blur(blur_radius);
    parent.children = vec![node(
        "box",
        LayoutRect {
            x: 30.0,
            y: 30.0,
            width: 20.0,
            height: 20.0,
        },
        Color::from_hex("#0000ff").unwrap(),
    )]
    .into();
    parent
}

fn painted_display_list(root: &WidgetNode, size: u32) -> PixelBuffer {
    let mut list = RetainedDisplayList::default();
    list.update(root, size, size, true, true);
    let engine = FrontendRenderEngine::new();
    let mut buffer = PixelBuffer::new(size, size);
    engine.render_display_list_for_module(
        list.paint_commands(),
        &mut buffer,
        1.0,
        None,
        None,
        None,
    );
    buffer
}

#[test]
fn filter_blur_softens_descendants_not_only_the_filtered_element() {
    let sharp = painted_display_list(&blurred_parent_with_child(0.0), 80);
    let blurred = painted_display_list(&blurred_parent_with_child(6.0), 80);

    // Inside the child, away from every edge, the sharp render is pure blue.
    let sharp_center = sharp.get_pixel(40, 40);
    assert_eq!(
        (sharp_center.r, sharp_center.g, sharp_center.b),
        (0, 0, 255)
    );

    // The child's own edge must soften: a subtree blur mixes the child's blue
    // with its parent's red across the boundary, which a blur applied only to
    // the filtered element's own shape cannot do.
    let sharp_edge = sharp.get_pixel(29, 40);
    let blurred_edge = blurred.get_pixel(29, 40);
    assert_eq!(
        (sharp_edge.r, sharp_edge.b),
        (255, 0),
        "without a filter the pixel left of the child is the parent's flat red"
    );
    assert!(
        blurred_edge.b > 20 && blurred_edge.r > 20,
        "blurred child edge must mix child blue into parent red, got {blurred_edge:?}"
    );
}

#[test]
fn filter_blur_spills_past_the_filtered_element_box() {
    let sharp = painted_display_list(&blurred_parent_with_child(6.0), 80);
    // Just outside the parent's 20..60 box: unfiltered content stops dead at
    // the edge, a blurred layer fades out past it.
    let outside = sharp.get_pixel(17, 40);
    assert!(
        outside.a > 0,
        "blur must spill outside the element box, got {outside:?}"
    );
}

#[test]
fn blur_quality_passes_are_configurable_and_clamped() {
    assert_eq!(BlurQuality::default().resolved_passes(), 1);
    assert_eq!(
        BlurQuality {
            passes: 2,
            max_radius: 96.0,
        }
        .resolved_passes(),
        2
    );
    // An out-of-range setting clamps instead of disabling the blur.
    assert_eq!(
        BlurQuality {
            passes: 9,
            max_radius: 96.0,
        }
        .resolved_passes(),
        MAX_BLUR_PASSES
    );
}

#[test]
fn configured_blur_quality_still_blurs_the_subtree() {
    let root = blurred_parent_with_child(6.0);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 80, 80, true, true);

    let mut painted = Vec::new();
    for quality in [
        BlurQuality {
            passes: 1,
            max_radius: 96.0,
        },
        BlurQuality {
            passes: 3,
            max_radius: 96.0,
        },
    ] {
        let engine = FrontendRenderEngine::new();
        engine.set_blur_quality(quality);
        let mut buffer = PixelBuffer::new(80, 80);
        engine.render_display_list_for_module(
            list.paint_commands(),
            &mut buffer,
            1.0,
            None,
            None,
            None,
        );
        painted.push(buffer);
    }

    // Both qualities blur the same subtree by the same requested radius, so
    // the softened child edge stays comparable — the setting buys frame time,
    // not a different look.
    for buffer in &painted {
        let edge = buffer.get_pixel(29, 40);
        assert!(
            edge.b > 10 && edge.r > 10,
            "every quality must still blur the child edge, got {edge:?}"
        );
    }
}

#[test]
fn blur_layers_deeper_than_the_cap_paint_unblurred_with_a_diagnostic() {
    let mut commands = Vec::new();
    for _ in 0..(MAX_BLUR_LAYER_DEPTH + 1) {
        commands.push(PainterCommand::PushLayer(PainterLayer::blurred(
            full_clip(32, 32),
            VisualFilter::blur(4.0),
            BlurQuality::default(),
        )));
    }
    commands.push(PainterCommand::DrawRect {
        rect: full_clip(8, 8),
        paint: PainterPaint::fill(Color::WHITE),
        clip: full_clip(32, 32),
    });
    for _ in 0..(MAX_BLUR_LAYER_DEPTH + 1) {
        commands.push(PainterCommand::PopLayer);
    }

    let mut buffer = PixelBuffer::new(32, 32);
    let mut diagnostics = Vec::new();
    SkiaPaintBackend.execute_commands(&mut buffer, &commands, &mut diagnostics);

    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("nested deeper than")),
        "a runaway nest must be reported, got {diagnostics:?}"
    );
    assert!(
        buffer.get_pixel(4, 4).a > 0,
        "the capped nest must still paint its content"
    );
}

// cargo test -p mesh-core-render --release -- blur_layer_pass_cost --ignored --nocapture
#[test]
#[ignore = "release-only blur quality microbenchmark"]
fn blur_layer_pass_cost() {
    let iterations = 200;
    let size = 512;
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: size as f32,
            height: size as f32,
        },
        Color::from_hex("#202020").unwrap(),
    );
    let mut blurred = node(
        "box",
        LayoutRect {
            x: 40.0,
            y: 40.0,
            width: 420.0,
            height: 420.0,
        },
        Color::from_hex("#ff0000").unwrap(),
    );
    blurred.computed_style.filter = VisualFilter::blur(32.0);
    blurred.children = (0..16)
        .map(|index| {
            node(
                "box",
                LayoutRect {
                    x: 60.0 + (index % 4) as f32 * 100.0,
                    y: 60.0 + (index / 4) as f32 * 100.0,
                    width: 80.0,
                    height: 80.0,
                },
                Color::from_hex("#0000ff").unwrap(),
            )
        })
        .collect::<Vec<_>>()
        .into();
    root.children = vec![blurred].into();

    let measure = |radius: f32, quality: BlurQuality| {
        let mut root = root.clone();
        let mut children = root.children.to_vec();
        children[0].computed_style.filter = VisualFilter::blur(radius);
        root.children = children.into();
        let mut list = RetainedDisplayList::default();
        list.update(&root, size, size, true, true);

        let engine = FrontendRenderEngine::new();
        engine.set_blur_quality(quality);
        let mut buffer = PixelBuffer::new(size, size);
        // Warm the first-frame allocations out of the measurement.
        engine.render_display_list_for_module(
            list.paint_commands(),
            &mut buffer,
            1.0,
            None,
            None,
            None,
        );
        let started = std::time::Instant::now();
        for _ in 0..iterations {
            engine.render_display_list_for_module(
                std::hint::black_box(list.paint_commands()),
                &mut buffer,
                1.0,
                None,
                None,
                None,
            );
        }
        started.elapsed()
    };

    let unfiltered = measure(
        0.0,
        BlurQuality {
            passes: 1,
            max_radius: 96.0,
        },
    );
    eprintln!("same tree with no filter, {iterations} frames: {unfiltered:?}");
    for radius in [8.0_f32, 32.0, 64.0] {
        let single = measure(
            radius,
            BlurQuality {
                passes: 1,
                max_radius: 96.0,
            },
        );
        let double = measure(
            radius,
            BlurQuality {
                passes: 2,
                max_radius: 96.0,
            },
        );
        eprintln!(
            "blur layer {size}x{size} radius {radius}, {iterations} frames: \
             1 pass {single:?}; 2 passes {double:?}; ratio {:.2}x",
            double.as_secs_f64() / single.as_secs_f64()
        );
        assert!(
            single < double,
            "the shipped default must be the cheapest option"
        );
    }
}

#[test]
fn raster_backdrop_reuse_matches_fresh_pixels_after_nearby_changes() {
    let pane = ClipRect::new(32, 24, 64, 40);
    let clip = ClipRect::new(0, 0, 128, 96);
    let mut buffer = PixelBuffer::new(128, 96);
    for (frame, (outside, radius)) in [(0, 8.0), (0, 8.0), (191, 8.0), (191, 12.0), (191, 12.0)]
        .into_iter()
        .enumerate()
    {
        for y in 0..96 {
            for x in 0..128 {
                let v = ((x * 7 + y * 5) % 121) as u8;
                let offset = (y * 128 + x) * 4;
                buffer.data_mut()[offset..offset + 4].copy_from_slice(&[v, v / 2, v, 192]);
            }
        }
        buffer.clear_rect(
            29,
            33,
            3,
            18,
            Color {
                r: outside,
                g: 85,
                b: 19,
                a: 192,
            },
        );
        let mut reference = buffer.clone();
        let draw = |target: &mut PixelBuffer| {
            SkiaPaintBackend.apply_backdrop_filter(
                target,
                pane,
                9.0,
                VisualFilter::blur(radius),
                clip,
            );
        };
        draw(&mut reference);
        draw(&mut buffer);
        assert!(
            reference.data() == buffer.data(),
            "backdrop differs on frame {frame}"
        );
    }
    let metrics = buffer.backdrop_cache_metrics();
    assert_eq!((metrics.hits, metrics.misses), (2, 3));
}

#[test]
fn large_changing_backdrop_reports_once_until_reuse_resumes() {
    for size in [255, 256] {
        let mut buffer = PixelBuffer::new(size, size);
        let bounds = ClipRect::new(0, 0, size as i32, size as i32);
        let command = PainterCommand::ApplyFilter {
            rect: bounds,
            radii: Corners::all(0.0),
            filter: PainterFilter::Backdrop(VisualFilter::blur(4.0), Some(42)),
            clip: bounds,
        };
        let mut diagnostics = Vec::new();
        let mut paint = |red, diagnostics: &mut Vec<_>| {
            buffer.clear(Color {
                r: red,
                g: 0,
                b: 0,
                a: 255,
            });
            SkiaPaintBackend.execute_commands(
                &mut buffer,
                std::slice::from_ref(&command),
                diagnostics,
            );
        };
        for red in 0..16 {
            paint(red, &mut diagnostics);
        }
        assert!(diagnostics.is_empty());
        for red in 16..40 {
            paint(red, &mut diagnostics);
        }
        let expected = usize::from(size == 256);
        assert_eq!(diagnostics.len(), expected);
        if let Some(first) = diagnostics.first() {
            assert_eq!(first.source.as_ref().unwrap().node_id, Some(42));
            assert_eq!(first.feature, UnsupportedPainterFeature::BackdropBlur);
        }
        for _ in 0..16 {
            paint(40, &mut diagnostics);
        }
        for red in 41..65 {
            paint(red, &mut diagnostics);
        }
        assert_eq!(diagnostics.len(), 2 * expected);
    }
}

#[test]
fn raster_backdrop_cache_evicts_within_each_target_budget() {
    let clip = ClipRect::new(0, 0, 1024, 768);
    let mut buffer = PixelBuffer::new(1024, 768);
    for corner in [4.0, 8.0, 8.0] {
        buffer.clear(Color::WHITE);
        SkiaPaintBackend.apply_backdrop_filter(
            &mut buffer,
            ClipRect::new(26, 22, 960, 720),
            corner,
            VisualFilter::blur(6.0),
            clip,
        );
    }
    let metrics = buffer.backdrop_cache_metrics();
    assert_eq!((metrics.hits, metrics.misses, metrics.evictions), (1, 2, 1));
    assert!((4 << 20..=8 << 20).contains(&metrics.bytes));
    assert_eq!(buffer.clone().backdrop_cache_metrics().bytes, 0);
}

#[test]
fn external_offscreen_layer_bypasses_the_root_backdrop_cache() {
    let mut buffer = PixelBuffer::new(80, 60);
    let command = PainterCommand::ApplyFilter {
        rect: ClipRect::new(10, 10, 60, 40),
        radii: Corners::all(4.0),
        filter: PainterFilter::Backdrop(VisualFilter::blur(4.0), None),
        clip: ClipRect::new(0, 0, 80, 60),
    };
    buffer.clear(Color::WHITE);
    SkiaPaintBackend.execute_commands(&mut buffer, std::slice::from_ref(&command), &mut Vec::new());
    let mut session = PixelCanvasSession::new(&mut buffer);
    let save = session
        .with_canvas(|canvas| {
            let save = canvas.save_layer(&skia_safe::canvas::SaveLayerRec::default());
            canvas.clear(skia_safe::Color::BLUE);
            save
        })
        .unwrap();
    SkiaPaintBackend.execute_commands_in_session(&mut session, &[command], &mut Vec::new());
    session.with_canvas(|canvas| {
        canvas.restore_to_count(save);
    });
    drop(session);
    let metrics = buffer.backdrop_cache_metrics();
    assert_eq!((metrics.hits, metrics.misses), (0, 1));
    assert_eq!(pixel(&buffer, 40, 30).b, 255);
    assert_eq!(pixel(&buffer, 40, 30).r, 0);
}

/// Two opaque halves (red left, blue right) with a transparent frosted panel
/// straddling the color boundary. In-surface backdrop blur must mix the two
/// colors inside the panel while pixels outside the panel stay pure.
fn backdrop_blur_scene(left_color: Color) -> WidgetNode {
    let blue = Color {
        r: 0,
        g: 0,
        b: 255,
        a: 255,
    };
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 32.0,
            height: 32.0,
        },
        Color::TRANSPARENT,
    );
    let left = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 32.0,
        },
        left_color,
    );
    let right = node(
        "box",
        LayoutRect {
            x: 16.0,
            y: 0.0,
            width: 16.0,
            height: 32.0,
        },
        blue,
    );
    let mut frosted = node(
        "box",
        LayoutRect {
            x: 8.0,
            y: 8.0,
            width: 16.0,
            height: 16.0,
        },
        Color::TRANSPARENT,
    );
    frosted.computed_style.backdrop_filter = VisualFilter::blur(4.0);
    root.children.push(left);
    root.children.push(right);
    root.children.push(frosted);
    let mut id = 1;
    root.id = id;
    for child in &mut root.children {
        id += 1;
        child.id = id;
    }
    root
}

/// Blur engine phase 0: a hover change *inside* a frosted panel over a
/// non-empty in-surface backdrop. The partial repaint must read the complete
/// backdrop, so its pixels equal a full repaint's, including near the clip
/// edge where a damage-clipped read would blur against transparency.
#[test]
fn hover_inside_in_surface_frosted_panel_matches_full_repaint() {
    fn scene(chip: Color) -> WidgetNode {
        let mut root = backdrop_blur_scene(Color {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        });
        let mut inner = node(
            "box",
            LayoutRect {
                x: 6.0,
                y: 6.0,
                width: 4.0,
                height: 4.0,
            },
            chip,
        );
        inner.id = 10;
        root.children[2].children.push(inner);
        root
    }
    let idle = Color {
        r: 40,
        g: 40,
        b: 40,
        a: 255,
    };
    let hover = Color {
        r: 200,
        g: 200,
        b: 40,
        a: 255,
    };
    let engine = FrontendRenderEngine::new();
    let surface = DamageRect {
        x: 0,
        y: 0,
        width: 32,
        height: 32,
    };
    let mut list = RetainedDisplayList::default();
    list.set_backdrop_blur_policy(BackdropBlurPolicy::InSurfaceFilter);
    list.update(&scene(idle), 32, 32, true, true);
    let mut buffer = PixelBuffer::new(32, 32);
    let selected = list.select_paint_commands(Some(surface), DisplayListRepaintPolicy::FullSurface);
    engine.render_selected_display_list_for_module(&selected, &mut buffer, 1.0, None, None, None);

    for (step, chip) in [hover, idle, hover].into_iter().enumerate() {
        let root = scene(chip);
        list.update(&root, 32, 32, false, true);
        let mut damage = list.damage_rects().to_vec();
        assert!(
            !damage.is_empty(),
            "step {step}: the chip change produces damage"
        );
        list.expand_damage_for_blur_regions(&mut damage);
        let selected =
            list.select_paint_commands_for_rects(&damage, DisplayListRepaintPolicy::MinimalDamage);
        for rect in &damage {
            buffer.clear_rect(rect.x, rect.y, rect.width, rect.height, Color::TRANSPARENT);
            engine.render_selected_display_list_for_module(
                &selected,
                &mut buffer,
                1.0,
                Some((rect.x, rect.y, rect.width, rect.height)),
                None,
                None,
            );
        }
        let mut full = PixelBuffer::new(32, 32);
        let all = list.select_paint_commands(Some(surface), DisplayListRepaintPolicy::FullSurface);
        engine.render_selected_display_list_for_module(&all, &mut full, 1.0, None, None, None);
        let mismatched = buffer
            .data()
            .chunks(4)
            .zip(full.data().chunks(4))
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(
            mismatched, 0,
            "step {step}: partial repaint differs from full in {mismatched} pixels (damage {damage:?})"
        );
    }
}

// cargo test -p mesh-core-render --release --lib -- in_surface_backdrop_workload_profile --ignored --nocapture
/// Blur engine phase 0 workloads on a 480×320 surface with real text beneath
/// an in-surface frosted element: (a) a chip inside a frosted panel toggling
/// on hover, (b) a text list scrolling beneath a frosted header.
#[test]
#[ignore = "release-only in-surface backdrop workload profile"]
fn in_surface_backdrop_workload_profile() {
    fn backdrop_text(root: &mut WidgetNode, next_id: &mut u64, rows: usize, offset: f32) {
        for row in 0..rows {
            let mut text = text_node(
                &format!("backdrop row {row} with some text"),
                8.0,
                8.0 + row as f32 * 18.0 - offset,
                300.0,
                16.0,
                Color::from_hex("#e0e8f0").unwrap(),
            );
            text.id = *next_id;
            *next_id += 1;
            root.children.push(text);
        }
    }
    fn panel_scene(chip: Color, offset: f32) -> WidgetNode {
        let mut root = node(
            "box",
            LayoutRect {
                x: 0.0,
                y: 0.0,
                width: 480.0,
                height: 320.0,
            },
            Color::from_hex("#203040").unwrap(),
        );
        root.id = 1;
        let mut next_id = 100;
        backdrop_text(&mut root, &mut next_id, 17, offset);
        let mut panel = node(
            "box",
            LayoutRect {
                x: 90.0,
                y: 60.0,
                width: 300.0,
                height: 200.0,
            },
            Color {
                r: 255,
                g: 255,
                b: 255,
                a: 40,
            },
        );
        panel.id = 2;
        panel.computed_style.backdrop_filter = VisualFilter::blur(8.0);
        let mut chip_node = node(
            "box",
            LayoutRect {
                x: 20.0,
                y: 20.0,
                width: 60.0,
                height: 24.0,
            },
            chip,
        );
        chip_node.id = 3;
        panel.children.push(chip_node);
        root.children.push(panel);
        root
    }
    fn header_scene(offset: f32) -> WidgetNode {
        let mut root = node(
            "box",
            LayoutRect {
                x: 0.0,
                y: 0.0,
                width: 480.0,
                height: 320.0,
            },
            Color::from_hex("#203040").unwrap(),
        );
        root.id = 1;
        let mut next_id = 100;
        backdrop_text(&mut root, &mut next_id, 24, offset);
        let mut header = node(
            "box",
            LayoutRect {
                x: 0.0,
                y: 0.0,
                width: 480.0,
                height: 48.0,
            },
            Color {
                r: 255,
                g: 255,
                b: 255,
                a: 40,
            },
        );
        header.id = 2;
        header.computed_style.backdrop_filter = VisualFilter::blur(8.0);
        root.children.push(header);
        root
    }
    fn run(
        label: &str,
        frames: u32,
        cache: bool,
        scene: impl Fn(u32) -> WidgetNode,
    ) -> std::time::Duration {
        let engine = FrontendRenderEngine::new();
        let mut list = RetainedDisplayList::default();
        list.set_backdrop_blur_policy(BackdropBlurPolicy::InSurfaceFilter);
        let first = scene(0);
        list.update(&first, 480, 320, true, true);
        let mut buffer = PixelBuffer::new(480, 320);
        buffer.disable_blur_cache = !cache;
        let all = list.select_paint_commands(
            Some(DamageRect {
                x: 0,
                y: 0,
                width: 480,
                height: 320,
            }),
            DisplayListRepaintPolicy::FullSurface,
        );
        engine.render_selected_display_list_for_module(&all, &mut buffer, 1.0, None, None, None);
        let mut painted = 0u64;
        let started = std::time::Instant::now();
        for frame in 1..=frames {
            let root = scene(frame);
            list.update(&root, 480, 320, false, true);
            let mut damage = list.damage_rects().to_vec();
            list.expand_damage_for_blur_regions(&mut damage);
            let selected = list
                .select_paint_commands_for_rects(&damage, DisplayListRepaintPolicy::MinimalDamage);
            let device = crate::DeviceDamage::from_logical(&damage, 1.0, 480, 320);
            let clips: Vec<_> = device
                .rects()
                .iter()
                .map(|r| (r.x, r.y, r.width, r.height))
                .collect();
            painted += device.area();
            for &(x, y, w, h) in &clips {
                buffer.clear_rect(x, y, w, h, Color::TRANSPARENT);
            }
            engine.render_selected_display_list_regions_for_module(
                &selected,
                &mut buffer,
                1.0,
                &clips,
                None,
                None,
            );
        }
        let elapsed = started.elapsed();
        eprintln!("blur cache {:?}", buffer.backdrop_cache_metrics());
        eprintln!(
            "{label} (reuse {cache}): {frames} frames {elapsed:?} ({:.1} us/frame), {:.0} px/frame",
            elapsed.as_secs_f64() * 1e6 / f64::from(frames),
            painted as f64 / f64::from(frames)
        );
        elapsed
    }
    let idle = Color {
        r: 40,
        g: 40,
        b: 40,
        a: 255,
    };
    let hover = Color {
        r: 200,
        g: 200,
        b: 40,
        a: 255,
    };
    let [uncached, cached] = [false, true].map(|cache| {
        let hover_elapsed = run("hover inside frosted panel", 200, cache, |frame| {
            panel_scene(if frame % 2 == 0 { idle } else { hover }, 0.0)
        });
        run(
            "list scrolling beneath frosted header",
            200,
            cache,
            |frame| header_scene((frame % 60) as f32 * 2.0),
        );
        run(
            "list scrolling beneath frosted panel",
            200,
            cache,
            |frame| panel_scene(idle, (frame % 60) as f32 * 2.0),
        );
        hover_elapsed
    });
    assert!(
        cached < uncached.mul_f64(0.8),
        "static backdrop reuse: {cached:?} against {uncached:?} uncached"
    );
}

fn affine_test_scales() -> impl Iterator<Item = (f32, bool)> {
    let gpu = cfg!(feature = "renderer-gpu") && std::env::var_os("MESH_REQUIRE_GPU").is_some();
    [1.0, 1.5, 2.0].into_iter().flat_map(move |scale|
        std::iter::once((scale, false)).chain(gpu.then_some((scale, true))))
}

fn affine_fixture_pixels(
    engine: &FrontendRenderEngine,
    tree: &WidgetNode,
    factor: f32,
    wallpaper: bool,
    gpu: bool,
) -> (RetainedDisplayList, PixelBuffer) {
    let full = DamageRect {
        x: 0,
        y: 0,
        width: tree.layout.width as u32,
        height: tree.layout.height as u32,
    };
    let mut list = RetainedDisplayList::default();
    list.set_refraction_source(wallpaper);
    list.set_backdrop_blur_policy(BackdropBlurPolicy::InSurfaceFilter);
    list.update(tree, full.width, full.height, true, true);
    let selected = list.select_paint_commands(Some(full), DisplayListRepaintPolicy::FullSurface);
    let scale = crate::FractionalScale::new(factor);
    let (width, height) = (scale.physical_extent(full.width), scale.physical_extent(full.height));
    #[cfg(feature = "renderer-gpu")]
    if gpu {
        let mut context = crate::gpu::GpuContext::headless().unwrap();
        let mut target = context.offscreen_target(width, height).unwrap();
        target.canvas().clear(skia_safe::Color::TRANSPARENT);
        engine.render_selected_display_list_for_module_in_session(
            &selected,
            &mut target.session(),
            factor,
            None,
            None,
            None,
        );
        return (list, target.read_back(&mut context).unwrap());
    }
    assert!(!gpu);
    let mut cpu = PixelBuffer::new(width, height);
    engine.render_selected_display_list_for_module(&selected, &mut cpu, factor, None, None, None);
    (list, cpu)
}

#[test]
fn transformed_box_and_wallpaper_lens_share_device_geometry() {
    let _guard = crate::resource_state_test_lock();
    let (_directory, path) = write_effect_test_image("affine-wallpaper.png");
    crate::set_backdrop_image(Some(std::path::Path::new(&path))).unwrap();
    let engine = FrontendRenderEngine::new();
    engine.set_backdrop_frame(crate::BackdropFrame {
            compositor_glass: false,
        source_beneath: true,
        origin: (3.0, 4.0),
        output: (100.0, 64.0),
    });
    let full = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 80.0,
        height: 56.0,
    };
    let mut root = node("box", full, Color::TRANSPARENT);
    root.id = 1;
    let mut pane = node(
        "box",
        LayoutRect {
            x: 15.0,
            y: 12.0,
            width: 42.0,
            height: 24.0,
        },
        Color::WHITE,
    );
    pane.id = 2;
    pane.computed_style.transform.rotation = 0.44;
    pane.computed_style.border_radius = Corners::all(5.0);
    let transform =
        mesh_core_elements::node_transform(mesh_core_elements::root_transform(0.0, 0.0), &pane);
    let outline = mesh_core_elements::node_clip(&pane, transform);
    root.children.push(pane);
    let glass = VisualFilter {
        refract: true,
        blur_radius: 2.0,
        ..Default::default()
    };
    let mut reference = node("box", full, Color::TRANSPARENT);
    reference.id = 3;
    reference.computed_style.backdrop_filter = glass;
    for (factor, gpu) in affine_test_scales() {
        let render = |tree: &WidgetNode| {
            let (list, mut buffer) = affine_fixture_pixels(&engine, tree, factor, true, gpu);
            if !gpu && tree
                .children
                .first()
                .is_some_and(|pane| pane.computed_style.backdrop_filter.has_refraction())
            {
                let mut damage = [DamageRect {
                    x: 24,
                    y: 8,
                    width: 5,
                    height: 7,
                }];
                list.expand_damage_for_blur_regions(&mut damage);
                let device = crate::FractionalScale::new(factor)
                    .device_rect(damage[0])
                    .to_damage_rect()
                    .unwrap();
                let full_pixels = buffer.data().to_vec();
                buffer.clear_rect(
                    device.x,
                    device.y,
                    device.width,
                    device.height,
                    Color::TRANSPARENT,
                );
                let partial = list.select_paint_commands_for_rects(
                    &damage,
                    DisplayListRepaintPolicy::MinimalDamage,
                );
                engine.render_selected_display_list_for_module(
                    &partial,
                    &mut buffer,
                    factor,
                    Some((device.x, device.y, device.width, device.height)),
                    None,
                    None,
                );
                let different = buffer
                    .data()
                    .chunks_exact(4)
                    .zip(full_pixels.chunks_exact(4))
                    .filter(|(a, b)| a != b)
                    .count();
                assert_eq!(different, 0, "sparse lens at scale {factor}");
            }
            buffer
        };
        let wallpaper = render(&reference);
        assert_eq!(pixel(&wallpaper, 15, 15).a, 255);
        for lens in [false, true] {
            let style = &mut root.children[0].computed_style;
            style.background_color = if lens {
                Color::TRANSPARENT
            } else {
                Color::WHITE
            };
            style.backdrop_filter = if lens { glass } else { VisualFilter::NONE };
            let buffer = render(&root);
            for y in 0..buffer.height() {
                for x in 0..buffer.width() {
                    let logical_x = (x as f32 + 0.5) / factor;
                    let logical_y = (y as f32 + 0.5) / factor;
                    let inside = outline.contains(logical_x, logical_y);
                    if [(-1.5, 0.0), (1.5, 0.0), (0.0, -1.5), (0.0, 1.5)]
                        .iter()
                        .any(|&(dx, dy)| outline.contains(logical_x + dx, logical_y + dy) != inside)
                    {
                        continue;
                    }
                    let actual = pixel(&buffer, x, y);
                    let expected = if !inside {
                        Color::TRANSPARENT
                    } else if lens {
                        pixel(&wallpaper, x, y)
                    } else {
                        Color::WHITE
                    };
                    assert!(
                        actual.a == expected.a
                            && actual.r.abs_diff(expected.r) <= 2
                            && actual.g.abs_diff(expected.g) <= 2,
                        "scale {factor}, lens {lens}, ({x},{y}): {actual:?} vs {expected:?}"
                    );
                }
            }
        }
    }
    crate::set_backdrop_image(None).unwrap();
}

#[test]
fn rotated_rim_and_in_surface_blur_stay_inside_the_pane() {
    let full = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 80.0,
        height: 56.0,
    };
    let mut scene = node("box", full, Color::WHITE);
    scene.id = 1;
    for i in 0..10 {
        let mut stripe = node(
            "box",
            LayoutRect {
                x: (8 * i) as f32,
                width: 4.0,
                ..full
            },
            Color::from_hex("#000000").unwrap(),
        );
        stripe.id = i + 2;
        scene.children.push(stripe);
    }
    let mut pane = node(
        "box",
        LayoutRect {
            x: 14.0,
            y: 14.0,
            width: 45.0,
            height: 21.0,
        },
        Color::TRANSPARENT,
    );
    pane.id = 13;
    pane.computed_style.transform.rotation = -0.5;
    pane.computed_style.border_radius = Corners::all(4.0);
    let outline = mesh_core_elements::node_clip(
        &pane,
        mesh_core_elements::node_transform(mesh_core_elements::root_transform(0.0, 0.0), &pane),
    );
    for (factor, gpu) in affine_test_scales() {
        let engine = FrontendRenderEngine::new();
        let render = |tree: &WidgetNode| affine_fixture_pixels(&engine, tree, factor, false, gpu).1;
        let plain = render(&scene);
        for rim in [false, true] {
            pane.computed_style.backdrop_filter = if rim {
                VisualFilter {
                    refract: true,
                    refract_depth: 10.0,
                    refract_edge: 5.0,
                    grain: 0.05,
                    ..VisualFilter::NONE
                }
            } else {
                VisualFilter::blur(4.0)
            };
            let mut frosted = scene.clone();
            frosted.children.push(pane.clone());
            let pixels = render(&frosted);
            let mut changed = 0;
            for y in 0..pixels.height() {
                for x in 0..pixels.width() {
                    if pixel(&pixels, x, y) == pixel(&plain, x, y) {
                        continue;
                    }
                    changed += 1;
                    let (lx, ly) = ((x as f32 + 0.5) / factor, (y as f32 + 0.5) / factor);
                    assert!(
                        [(0.0, 0.0), (-1.5, 0.0), (1.5, 0.0), (0.0, -1.5), (0.0, 1.5)]
                            .iter()
                            .any(|&(dx, dy)| outline.contains(lx + dx, ly + dy)),
                        "rim={rim}, scale={factor}, ({x},{y})"
                    );
                }
            }
            assert!(
                changed > 30,
                "rim={rim} at scale {factor} painted {changed} pixels"
            );
        }
    }
}

#[test]
fn single_fill_opacity_matches_an_isolated_group() {
    check_single_background_opacity(None);
}

#[test]
fn single_image_opacity_matches_an_isolated_group() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("alpha.png");
    image::RgbaImage::from_fn(24, 24, |x, y| {
        image::Rgba([(x * 10) as u8, (y * 9) as u8, 201, (x * 8) as u8])
    })
    .save(&path)
    .unwrap();
    check_single_background_opacity(path.to_str());
}

fn check_single_background_opacity(image_path: Option<&str>) {
    let engine = FrontendRenderEngine::new();
    let bounds = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 90.0,
        height: 54.0,
    };
    let mut root = node("box", bounds, Color::from_hex("#28405880").unwrap());
    root.id = 1;
    for (i, opacity) in [0.0, 0.25, 0.5, 0.625, 0.99].into_iter().enumerate() {
        for j in 0..3 {
            let rect = LayoutRect {
                x: (18 * i) as f32 + 0.25,
                y: (18 * j) as f32,
                width: 16.0,
                height: 17.0,
            };
            let mut cell = node(
                "box",
                rect,
                Color::from_hex(if j == 0 { "#e87849" } else { "#e87849d0" }).unwrap(),
            );
            if let Some(path) = image_path {
                cell.computed_style.background_paint =
                    mesh_core_elements::style::BackgroundPaint::Image(
                        mesh_core_elements::style::StyleImageSource { path: path.into() },
                    );
                cell.computed_style.background_color = Color::TRANSPARENT;
            }
            cell.id = (2 + 3 * i + j) as _;
            cell.computed_style.opacity = opacity;
            if j == 2 {
                cell.computed_style.border_radius = mesh_core_elements::style::Corners::all(7.0);
            }
            root.children.push(cell);
        }
    }
    let mut grouped = root.clone();
    for cell in &mut grouped.children {
        let mut child = node(
            "box",
            LayoutRect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            Color::TRANSPARENT,
        );
        child.id = cell.id + 100;
        cell.children.push(child);
    }
    for (scale, gpu) in affine_test_scales() {
        let (direct, output) = affine_fixture_pixels(&engine, &root, scale, false, gpu);
        let (isolated, reference) = affine_fixture_pixels(&engine, &grouped, scale, false, gpu);
        let groups = |list: &RetainedDisplayList| {
            list.paint_commands()
                .iter()
                .filter(|cmd| cmd.kind == crate::DisplayPaintCommandKind::PushCompositingLayer)
                .count()
        };
        assert_eq!(groups(&direct), 0);
        assert!(groups(&isolated) >= 12);
        let worst = output
            .data()
            .iter()
            .zip(reference.data())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(
            worst <= 2,
            "scale={scale} gpu={gpu} max channel delta={worst}"
        );
    }
}

#[test]
fn scooped_bezel_bends_wallpaper_and_lights_the_inward_arc() {
    let _guard = crate::resource_state_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("split.png");
    image::RgbImage::from_fn(96, 80, |x, _| {
        if x < 34 {
            image::Rgb([205, 15, 12])
        } else {
            image::Rgb([10, 25, 215])
        }
    })
    .save(&path)
    .unwrap();
    crate::set_backdrop_image(Some(&path)).unwrap();
    let engine = FrontendRenderEngine::new();
    engine.set_backdrop_frame(crate::BackdropFrame {
            compositor_glass: false,
        source_beneath: true,
        origin: (0.0, 0.0),
        output: (96.0, 80.0),
    });
    let ground = Color::from_hex("#242424").unwrap();
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 96.0,
            height: 80.0,
        },
        ground,
    );
    root.id = 1;
    let mut pane = node(
        "box",
        LayoutRect {
            x: 8.0,
            y: 8.0,
            width: 82.0,
            height: 61.0,
        },
        Color::TRANSPARENT,
    );
    pane.id = 2;
    pane.computed_style.corner_shape =
        mesh_core_elements::style::CornerShapes::from_css("scoop round round round");
    pane.computed_style.border_radius = Corners {
        top_left: 32.0,
        bottom_right: 8.0,
        ..Corners::zero()
    };
    pane.computed_style.backdrop_filter = VisualFilter {
        refract: true,
        refract_depth: 24.0,
        refract_edge: 20.0,
        ..VisualFilter::NONE
    };
    root.children.push(pane);
    for (scale, gpu) in affine_test_scales() {
        let (_, rim) = affine_fixture_pixels(&engine, &root, scale, false, gpu);
        let (_, lens) = affine_fixture_pixels(&engine, &root, scale, true, gpu);
        let sample = |buffer: &PixelBuffer, x: f32, y: f32| {
            buffer.get_pixel((x * scale) as u32, (y * scale) as u32)
        };
        assert_eq!(sample(&rim, 18.0, 18.0), ground);
        assert_eq!(sample(&lens, 18.0, 18.0), ground);
        assert_eq!(sample(&rim, 60.0, 44.0), ground);
        // The glint sits a few pixels inside the arc, past the edge line.
        let arc = (0..10)
            .map(|step| 31.0 + step as f32 * 0.5)
            .map(|at| sample(&rim, at, at).r)
            .max()
            .unwrap();
        assert!(arc > ground.r + 10, "scale={scale} gpu={gpu} rim={arc}");
        let arc = sample(&lens, 31.0, 31.0);
        assert!(
            arc.b > arc.r && arc.b > 230,
            "scale={scale} gpu={gpu} lens={arc:?}"
        );
    }
    crate::set_backdrop_image(None).unwrap();
}

/// `saturate()` and `brightness()` tone what in-surface glass shows through
/// its blur and through its lens, and leave the pixels around the pane alone.
#[test]
fn live_backdrop_tone_follows_saturate_and_brightness() {
    let engine = FrontendRenderEngine::new();
    let ground = Color::from_hex("#1133cc").unwrap();
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 128.0,
            height: 96.0,
        },
        ground,
    );
    root.id = 1;
    let mut pane = node(
        "box",
        LayoutRect {
            x: 24.0,
            y: 16.0,
            width: 80.0,
            height: 64.0,
        },
        Color::TRANSPARENT,
    );
    pane.id = 2;
    pane.computed_style.border_radius = Corners::all(12.0);
    root.children.push(pane);
    let blur = VisualFilter::blur(2.0);
    let lens = VisualFilter {
        refract: true,
        refract_depth: 12.0,
        refract_edge: 8.0,
        ..VisualFilter::NONE
    };
    for filter in [blur, lens] {
        for (scale, gpu) in affine_test_scales() {
            let mut paint = |saturate, brightness| {
                root.children[0].computed_style.backdrop_filter = VisualFilter {
                    saturate,
                    brightness,
                    ..filter
                };
                let (_, pixels) = affine_fixture_pixels(&engine, &root, scale, false, gpu);
                let at = |x: f32, y: f32| pixels.get_pixel((x * scale) as u32, (y * scale) as u32);
                (at(64.0, 48.0), at(8.0, 8.0))
            };
            let context = format!("scale={scale} gpu={gpu} filter={filter:?}");
            let near = |a: u8, b: u8| a.abs_diff(b) <= 2;
            let (plain, _) = paint(None, None);
            assert!(
                near(plain.r, ground.r) && near(plain.g, ground.g) && near(plain.b, ground.b),
                "{context}: {plain:?}"
            );
            let (grey, outside) = paint(Some(0.0), None);
            assert!(
                near(grey.r, 55) && near(grey.g, 55) && near(grey.b, 55),
                "{context}: {grey:?}"
            );
            assert_eq!(outside, ground, "{context}");
            let (dim, outside) = paint(None, Some(0.5));
            assert!(
                near(dim.r, ground.r / 2) && near(dim.g, ground.g / 2) && near(dim.b, ground.b / 2),
                "{context}: {dim:?}"
            );
            assert_eq!(outside, ground, "{context}");
        }
    }
}

#[test]
fn retained_live_glass_tracks_its_source_and_skips_an_empty_backdrop() {
    let engine = FrontendRenderEngine::new();
    let bounds = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 256.0,
        height: 128.0,
    };
    let mut root = node("box", bounds, Color::TRANSPARENT);
    root.id = 1;
    let mut pane = node(
        "box",
        LayoutRect {
            x: 40.0,
            y: 32.0,
            width: 80.0,
            height: 56.0,
        },
        Color::TRANSPARENT,
    );
    pane.id = 2;
    pane.computed_style.corner_shape =
        mesh_core_elements::style::CornerShapes::from_css("scoop round round round");
    pane.computed_style.border_radius = Corners::all(12.0);
    pane.computed_style.backdrop_filter = VisualFilter {
        refract: true,
        refract_depth: 24.0,
        refract_edge: 10.0,
        dispersion: 3.0,
        ..VisualFilter::NONE
    };
    root.children.push(pane);
    let (empty, _) = affine_fixture_pixels(&engine, &root, 1.0, false, false);
    assert!(empty.frame_paint_plan().effects.backdrop_regions.is_empty());
    let mut stripe = node(
        "box",
        LayoutRect {
            x: 48.0,
            y: 0.0,
            width: 128.0,
            height: 128.0,
        },
        Color::from_hex("#1133cc").unwrap(),
    );
    stripe.id = 3;
    root.children.insert(0, stripe);
    root.computed_style.background_color = Color::from_hex("#b21b09").unwrap();
    for blur in [0.0, 2.0] {
        root.children[1].computed_style.backdrop_filter.blur_radius = blur;
        for (scale, gpu) in affine_test_scales() {
            let (list, pixels) = affine_fixture_pixels(&engine, &root, scale, false, gpu);
            let at = |x, y| pixels.get_pixel((x as f32 * scale) as _, (y as f32 * scale) as _);
            assert!(
                at(41, 60).b > at(41, 60).r,
                "scale={scale} gpu={gpu} blur={blur} edge={:?}",
                at(41, 60)
            );
            assert_eq!(at(41, 33), root.computed_style.background_color);
            assert_eq!(at(85, 60), root.children[0].computed_style.background_color);
            let mut damage = [DamageRect {
                x: 48,
                y: 61,
                width: 1,
                height: 1,
            }];
            list.expand_damage_for_blur_regions(&mut damage);
            assert!(damage[0].x <= 40 && damage[0].right() >= 120 && damage[0].right() < 200);
                let mut changed = root.clone();
                changed.children[0].computed_style.background_color =
                    Color::from_hex("#23b547").unwrap();
                let (list, fresh) = affine_fixture_pixels(&engine, &changed, scale, false, gpu);
                let mut partial = pixels;
                let clip = crate::FractionalScale::new(scale)
                    .device_rect(damage[0])
                    .to_damage_rect()
                    .unwrap();
                partial.clear_rect(clip.x, clip.y, clip.width, clip.height, Color::TRANSPARENT);
                let cmds = list.select_paint_commands(
                    Some(damage[0]),
                    DisplayListRepaintPolicy::MinimalDamage,
                );
                let region = Some((clip.x, clip.y, clip.width, clip.height));
                if gpu {
                    #[cfg(feature = "renderer-gpu")]
                    {
                        let mut context = crate::gpu::GpuContext::headless().unwrap();
                        let mut target = context.offscreen_target(partial.width(), partial.height()).unwrap();
                        let info = skia_safe::ImageInfo::new_n32_premul((partial.width() as i32,partial.height() as i32), None);
                        assert!(target.canvas().write_pixels(&info,partial.data(),partial.width() as usize * 4,(0,0)));
                        engine.render_selected_display_list_for_module_in_session(&cmds,&mut target.session(),scale,region,None,None);
                        partial=target.read_back(&mut context).unwrap();
                    }
                } else {
                    engine.render_selected_display_list_for_module(&cmds,&mut partial,scale,region,None,None);
                }
                for y in clip.y..clip.bottom() {
                    let start = ((y * partial.width() + clip.x) * 4) as usize;
                    let end = start + (clip.width * 4) as usize;
                    assert!(
                        partial.data()[start..end] == fresh.data()[start..end],
                        "scale={scale} blur={blur} y={y}"
                    );
                }
        }
    }
}

#[test]
#[ignore = "release retained local lens workload"]
fn live_glass_frame_cost() {
    let rect = ClipRect::new(0, 0, 360, 240);
    for dispersion in [0.0, 4.0] {
        let filter = VisualFilter {
            refract: true,
            refract_depth: 24.0,
            refract_edge: 12.0,
            blur_radius: 4.0,
            dispersion,
            ..VisualFilter::NONE
        };
        let command = PainterCommand::ApplyFilter {
            rect,
            radii: Corners::all(12.0),
            filter: PainterFilter::Backdrop(filter, Some(12)),
            clip: rect,
        };
        let mut pixels = PixelBuffer::new(360, 240);
        for changing in [false, true] {
            for run in 0..4 {
                let t = std::time::Instant::now();
                for i in 0..12 {
                    pixels.clear(Color {
                        r: if changing { i * 9 } else { 45 },
                        g: 34,
                        b: 192,
                        a: 181,
                    });
                    SkiaPaintBackend.execute_commands(
                        &mut pixels,
                        std::slice::from_ref(&command),
                        &mut Vec::new(),
                    );
                }
                eprintln!(
                    "CPU live glass 12x360x240 dispersion={dispersion} changing={changing} run={run} {:?}",
                    t.elapsed()
                );
            }
        }
        #[cfg(feature = "renderer-gpu")]
        {
            let mut context = crate::gpu::GpuContext::headless().unwrap();
            let mut target = context.offscreen_target(360, 240).unwrap();
            for run in 0..4 {
                context.finish();
                let t = std::time::Instant::now();
                for i in 0..12 {
                    target
                        .canvas()
                        .clear(skia_safe::Color::from_argb(181, i * 9, 34, 192));
                    SkiaPaintBackend.execute_commands_in_session(
                        &mut target.session(),
                        std::slice::from_ref(&command),
                        &mut Vec::new(),
                    );
                    context.flush();
                }
                context.finish();
                eprintln!(
                    "{} live glass 12x360x240 dispersion={dispersion} run={run} {:?}",
                    context.renderer(),
                    t.elapsed()
                );
            }
        }
    }
}

#[test]
#[ignore = "release retained uniform backdrop workload"]
fn uniform_glass_repaint_cost() {
    let engine = FrontendRenderEngine::new();
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 640.0,
            height: 360.0,
        },
        Color::from_hex("#123456").unwrap(),
    );
    root.id = 1;
    let mut pane = node(
        "box",
        LayoutRect {
            x: 140.0,
            y: 95.0,
            width: 280.0,
            height: 112.0,
        },
        Color::TRANSPARENT,
    );
    pane.id = 2;
    pane.computed_style.backdrop_filter = VisualFilter {
        refract: true,
        refract_depth: 24.0,
        refract_edge: 12.0,
        dispersion: 4.0,
        blur_radius: 4.0,
        ..VisualFilter::NONE
    };
    root.children.push(pane);
    let (list, mut pixels) = affine_fixture_pixels(&engine, &root, 1.0, false, false);
    for _ in 0..5 {
        let start = std::time::Instant::now();
        for _ in 0..100 {
            let mut damage = [DamageRect {
                x: 200,
                y: 140,
                width: 8,
                height: 8,
            }];
            list.expand_damage_for_blur_regions(&mut damage);
            let d = damage[0];
            pixels.clear_rect(d.x, d.y, d.width, d.height, Color::TRANSPARENT);
            let selected =
                list.select_paint_commands(Some(d), DisplayListRepaintPolicy::MinimalDamage);
            engine.render_selected_display_list_for_module(
                &selected,
                &mut pixels,
                1.0,
                Some((d.x, d.y, d.width, d.height)),
                None,
                None,
            );
        }
        eprintln!(
            "uniform glass 100 repaints {:?}, {} local reads",
            start.elapsed(),
            list.frame_paint_plan().effects.backdrop_regions.len()
        );
    }
}

#[test]
fn uniform_local_glass_keeps_its_rim_and_detects_new_source_edges() {
    let engine = FrontendRenderEngine::new();
    let mut root = node(
        "box",
        LayoutRect {
            x: 0.0,
            y: 0.0,
            width: 256.0,
            height: 160.0,
        },
        Color::from_hex("#23456780").unwrap(),
    );
    root.id = 1;
    let mut pane = node(
        "box",
        LayoutRect {
            x: 72.0,
            y: 56.0,
            width: 96.0,
            height: 48.0,
        },
        Color::TRANSPARENT,
    );
    pane.id = 2;
    pane.computed_style.backdrop_filter = VisualFilter {
        refract: true,
        refract_depth: 16.0,
        refract_edge: 10.0,
        dispersion: 3.0,
        blur_radius: 3.0,
        ..VisualFilter::NONE
    };
    root.children.push(pane);
    for (scale, gpu) in affine_test_scales() {
        let (list, pixels) = affine_fixture_pixels(&engine, &root, scale, false, gpu);
        assert!(list.frame_paint_plan().effects.backdrop_regions.is_empty());
        let at =
            |x: u32, y: u32| pixels.get_pixel((x as f32 * scale) as u32, (y as f32 * scale) as u32);
        assert_eq!(at(112, 80), at(8, 8));
        assert_ne!(at(73, 80), at(8, 8));
    }
    let mut list = RetainedDisplayList::default();
    list.set_backdrop_blur_policy(BackdropBlurPolicy::CompositorRegion);
    list.update(&root, 256, 160, true, true);
    assert!(!list.blur_regions().is_empty());
    assert!(list.backdrop_filter_regions().is_empty());
    let mut damage = [DamageRect {
        x: 112,
        y: 80,
        width: 1,
        height: 1,
    }];
    assert!(!list.expand_damage_for_blur_regions(&mut damage));
    let mut patch = node(
        "box",
        LayoutRect {
            x: 60.0,
            y: 80.0,
            width: 1.0,
            height: 1.0,
        },
        Color::WHITE,
    );
    patch.id = 3;
    root.children.insert(0, patch);
    list.update(&root, 256, 160, true, true);
    assert_eq!(list.frame_paint_plan().effects.backdrop_regions.len(), 1);
    root.children[0].layout.x = 8.0;
    list.update(&root, 256, 160, true, true);
    assert!(list.frame_paint_plan().effects.backdrop_regions.is_empty());
}

#[test]
fn glass_blurs_pixels_generated_by_a_transparent_material_node() {
    use mesh_core_elements::Prop;
    let engine = FrontendRenderEngine::new();
    let bounds = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 80.0,
    };
    let mut root = node("box", bounds, Color::TRANSPARENT);
    root.id = 1;
    let mut pattern = node("box", bounds, Color::TRANSPARENT);
    pattern.id = 2;
    pattern.attributes.insert(
        Prop::Material,
        "return p.x < bounds.x + bounds.z * 0.5 ? half4(1,0,0,1) : half4(0,0,1,1);".into(),
    );
    let mut pane = node(
        "box",
        LayoutRect {
            x: 30.0,
            y: 28.0,
            width: 40.0,
            height: 24.0,
        },
        Color::TRANSPARENT,
    );
    pane.id = 3;
    pane.computed_style.backdrop_filter = VisualFilter::blur(3.0);
    root.children.extend([pattern, pane]);
    for (scale, gpu) in affine_test_scales() {
        let (list, pixels) = affine_fixture_pixels(&engine, &root, scale, false, gpu);
        assert_eq!(list.frame_paint_plan().effects.backdrop_regions.len(), 1);
        let edge = pixels.get_pixel((50.0 * scale) as u32, (40.0 * scale) as u32);
        assert!(
            edge.r > 40 && edge.b > 90 && edge.a == 255,
            "{scale} {gpu} {edge:?}"
        );
    }
}

fn shadowed_text(shadows: &[mesh_core_elements::TextShadow]) -> WidgetNode {
    let mut root = WidgetNode::new("box");
    root.id = 1;
    root.layout = LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 120.0,
        height: 100.0,
    };
    let mut text = WidgetNode::new("text");
    text.id = 2;
    text.layout = LayoutRect {
        x: 10.0,
        y: 10.0,
        width: 50.0,
        height: 30.0,
    };
    text.attributes
        .insert(mesh_core_elements::Prop::Content, "HHH".into());
    text.computed_style.color = Color::WHITE;
    text.computed_style.font_size = 20.0;
    text.computed_style.text_shadows = shadows.into();
    root.children.push(text);
    root
}

fn ink_in(
    buffer: &PixelBuffer,
    x: std::ops::Range<u32>,
    y: std::ops::Range<u32>,
    test: impl Fn(Color) -> bool,
) -> usize {
    x.flat_map(|x| y.clone().map(move |y| (x, y)))
        .filter(|&(x, y)| test(pixel(buffer, x, y)))
        .count()
}

#[test]
fn text_shadow_paints_offset_copies_beneath_the_glyphs_and_past_the_box() {
    let green = Color::from_hex("#00ff00").unwrap();
    let red = Color::from_hex("#ff0000").unwrap();
    let shadow = |offset_x, offset_y, blur_radius, color| mesh_core_elements::TextShadow {
        offset_x,
        offset_y,
        blur_radius,
        color,
        follows_color: false,
    };
    let paint = |root: &WidgetNode| {
        let mut buffer = PixelBuffer::new(120, 100);
        FrontendRenderEngine::new().render_tree(root, &mut buffer, 1.0);
        buffer
    };
    let is_green = |pixel: Color| pixel.g > 200 && pixel.r < 60 && pixel.b < 60;
    let is_red = |pixel: Color| pixel.r > 30 && pixel.g < 30 && pixel.b < 30;

    let plain = paint(&shadowed_text(&[]));
    assert!(ink_in(&plain, 10..60, 10..40, |pixel| pixel.a > 0) > 20, "glyphs paint");
    assert_eq!(ink_in(&plain, 0..120, 45..100, |pixel| pixel.a > 0), 0);

    // Wholly outside the text box: the shadow is not clipped to it.
    let sharp = paint(&shadowed_text(&[shadow(55.0, 50.0, 0.0, green)]));
    let shadow_ink = ink_in(&sharp, 65..115, 60..90, is_green);
    let glyph_ink = ink_in(&plain, 10..60, 10..40, |pixel| pixel.r > 200);
    assert!(shadow_ink > 20, "{shadow_ink} shadow pixels");
    assert!(shadow_ink.abs_diff(glyph_ink) * 5 <= glyph_ink, "{shadow_ink} vs {glyph_ink}");
    let overlapped = paint(&shadowed_text(&[shadow(2.0, 2.0, 0.0, green)]));
    let white = |pixel: Color| pixel.r > 200 && pixel.g > 200 && pixel.b > 200;
    assert!(ink_in(&overlapped, 10..62, 10..42, white) > 10, "the glyphs stay on top");
    assert!(ink_in(&overlapped, 10..62, 10..42, is_green) > 0);

    let blurred = paint(&shadowed_text(&[
        shadow(0.0, 50.0, 4.0, red),
        shadow(55.0, 50.0, 0.0, green),
    ]));
    assert!(ink_in(&blurred, 65..115, 60..90, is_green) > 20);
    let soft = ink_in(&blurred, 5..65, 55..95, |pixel| is_red(pixel) && pixel.a < 200);
    assert!(soft > 20, "a blurred shadow has a soft edge: {soft}");

    let transparent = paint(&shadowed_text(&[shadow(55.0, 50.0, 0.0, Color::TRANSPARENT)]));
    assert_eq!(ink_in(&transparent, 0..120, 45..100, |pixel| pixel.a > 0), 0);
}

/// A moving or fading node whose own box is much smaller than what its
/// children paint: retained partial repaints must match a full paint.
#[test]
fn animated_small_boxes_repaint_their_overflowing_descendants() {
    let rect = |x, y, width, height| LayoutRect { x, y, width, height };
    let engine = FrontendRenderEngine::new();
    for (width, height) in [(0.0, 0.0), (0.0, 30.0), (6.0, 6.0)] {
        for skewed in [false, true] {
            let mut root = node("box", rect(0.0, 0.0, 96.0, 64.0), Color::BLACK);
            root.id = 1;
            let mut mover = node("box", rect(30.0, 16.0, width, height), Color::TRANSPARENT);
            mover.id = 2;
            let mut card = node(
                "box",
                rect(38.0, 10.0, 24.0, 28.0),
                Color::from_hex("#ff8800").unwrap(),
            );
            card.id = 3;
            if skewed {
                card.computed_style.transform.skew_y = 0.35;
                card.computed_style.transform.rotation = 0.2;
            }
            mover.children.push(card);
            root.children.push(mover);
            let mut list = RetainedDisplayList::default();
            let mut buffer = PixelBuffer::new(96, 64);
            for (step, (shift, opacity)) in [
                (0.0, 1.0),
                (7.0, 1.0),
                (-20.0, 1.0),
                (-20.0, 0.5),
                (4.0, 0.25),
                (4.0, 0.0),
                (10.0, 0.6),
                (0.0, 1.0),
            ]
            .into_iter()
            .enumerate()
            {
                let mover = &mut root.children[0].computed_style;
                // An empty box has no display entry of its own, so a caller
                // without a dirty summary sees its change only if it moves.
                let nudge = if width * height == 0.0 { step as f32 } else { 0.0 };
                mover.transform.translate_x = shift + nudge;
                mover.opacity = opacity;
                list.update(&root, 96, 64, step == 0, true);
                for damage in list.damage_rects().to_vec() {
                    let selected = list
                        .select_paint_commands(Some(damage), DisplayListRepaintPolicy::MinimalDamage);
                    engine.render_selected_display_list_for_module(
                        &selected,
                        &mut buffer,
                        1.0,
                        Some((damage.x, damage.y, damage.width, damage.height)),
                        None,
                        None,
                    );
                }
                let (_, full) = affine_fixture_pixels(&engine, &root, 1.0, false, false);
                let differing = buffer
                    .data()
                    .iter()
                    .zip(full.data())
                    .filter(|(a, b)| a.abs_diff(**b) > 2)
                    .count();
                assert_eq!(
                    differing, 0,
                    "{width}x{height} skewed {skewed} step {step}: stale or missing pixels"
                );
                let lit = full.data().chunks(4).filter(|p| p[1] > 8 || p[2] > 8).count();
                assert_eq!(lit > 400, opacity > 0.0, "step {step}: {lit} card pixels drawn");
            }
        }
    }
}
