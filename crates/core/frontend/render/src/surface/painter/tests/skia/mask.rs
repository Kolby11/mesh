use super::super::super::*;
use super::super::common::*;
use crate::display_list::{DamageRect, DisplayListRepaintPolicy, RetainedDisplayList};
use crate::{FractionalScale, RenderObjectTree};
use mesh_core_elements::layout::LayoutRect;
use mesh_core_elements::style::{Overflow, parse_mask_image};
use std::sync::Arc;

const EDGE_FADE: &str =
    "linear-gradient(to bottom, transparent, black 20px, black calc(100% - 20px), transparent)";

fn rect(x: f32, y: f32, width: f32, height: f32) -> LayoutRect {
    LayoutRect {
        x,
        y,
        width,
        height,
    }
}

fn mask(value: &str) -> Option<Arc<mesh_core_elements::style::MaskImage>> {
    parse_mask_image(value).unwrap().map(Arc::new)
}

fn full_paint(root: &WidgetNode, factor: f32, gpu: bool) -> PixelBuffer {
    let (width, height) = (root.layout.width as u32, root.layout.height as u32);
    let mut list = RetainedDisplayList::default();
    list.update(root, width, height, true, true);
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 0,
            y: 0,
            width,
            height,
        }),
        DisplayListRepaintPolicy::FullSurface,
    );
    let scale = FractionalScale::new(factor);
    let (width, height) = (scale.physical_extent(width), scale.physical_extent(height));
    let engine = FrontendRenderEngine::new();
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
        return target.read_back(&mut context).unwrap();
    }
    assert!(!gpu);
    let mut cpu = PixelBuffer::new(width, height);
    engine.render_selected_display_list_for_module(&selected, &mut cpu, factor, None, None, None);
    cpu
}

fn gpu_runs() -> Vec<bool> {
    let mut runs = vec![false];
    if cfg!(feature = "renderer-gpu") && std::env::var_os("MESH_REQUIRE_GPU").is_some() {
        runs.push(true);
    }
    runs
}

/// A white panel (with a child spilling past its box) masked by an edge fade
/// over a blue backdrop.
fn masked_scene() -> WidgetNode {
    let mut root = node(
        "box",
        rect(0.0, 0.0, 60.0, 120.0),
        Color::from_hex("#0000ff").unwrap(),
    );
    root.id = 1;
    let mut panel = node("box", rect(10.0, 10.0, 40.0, 100.0), Color::TRANSPARENT);
    panel.id = 2;
    panel.computed_style.mask_image = mask(EDGE_FADE);
    let mut fill = node("box", rect(10.0, 10.0, 40.0, 100.0), Color::WHITE);
    fill.id = 3;
    let mut spill = node("box", rect(50.0, 50.0, 10.0, 10.0), Color::WHITE);
    spill.id = 4;
    panel.children.extend([fill, spill]);
    root.children.push(panel);
    root
}

#[test]
fn mask_image_fades_the_subtree_and_masks_out_paint_past_the_box() {
    for gpu in gpu_runs() {
        for factor in [1.0, 2.0] {
            let at = |buffer: &PixelBuffer, x: f32, y: f32| {
                pixel(buffer, (x * factor) as u32, (y * factor) as u32)
            };
            let mut scene = masked_scene();
            let masked = full_paint(&scene, factor, gpu);
            let blue = Color::from_hex("#0000ff").unwrap();
            // The first and last device rows of the box are almost fully masked.
            for y in [10.0, 109.5] {
                let edge = at(&masked, 30.0, y);
                assert!(
                    edge.r < 16 && edge.b > 240,
                    "gpu={gpu} factor={factor} y={y}: {edge:?}"
                );
            }
            // Halfway through each 20px ramp the panel shows at half strength.
            for y in [20.0, 99.5] {
                let mid = at(&masked, 30.0, y);
                assert!(
                    (112..=144).contains(&mid.r) && mid.b == 255,
                    "gpu={gpu} factor={factor} y={y}: {mid:?}"
                );
            }
            assert_eq!(at(&masked, 30.0, 60.0), Color::WHITE);
            // Paint past the border box is masked out (`mask-clip: border-box`).
            assert_eq!(at(&masked, 55.0, 55.0), blue, "gpu={gpu} factor={factor}");

            // Opacity composes with the mask in the same group.
            scene.children[0].computed_style.opacity = 0.5;
            let faded = full_paint(&scene, factor, gpu);
            let middle = at(&faded, 30.0, 60.0);
            assert!((120..=136).contains(&middle.r), "gpu={gpu}: {middle:?}");
            let ramp = at(&faded, 30.0, 20.0);
            assert!((56..=72).contains(&ramp.r), "gpu={gpu}: {ramp:?}");

            // An angled mask fades across instead of down.
            scene.children[0].computed_style.opacity = 1.0;
            scene.children[0].computed_style.mask_image =
                mask("linear-gradient(90deg, transparent, black)");
            let across = full_paint(&scene, factor, gpu);
            assert!(at(&across, 11.0, 60.0).r < 32);
            assert!(at(&across, 49.0, 60.0).r > 220);
        }
    }
}

fn scroll_scene(masked_owner: bool) -> WidgetNode {
    let mut root = node(
        "box",
        rect(0.0, 0.0, 120.0, 100.0),
        Color::from_hex("#203040").unwrap(),
    );
    root.id = 1;
    let mut area = node(
        "scroll-area",
        rect(10.0, 10.0, 100.0, 80.0),
        Color::TRANSPARENT,
    );
    area.id = 2;
    area.computed_style.overflow_y = Overflow::Hidden;
    area.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
        max_y: 320.0,
        content_width: 100.0,
        content_height: 400.0,
        ..Default::default()
    });
    if masked_owner {
        area.computed_style.mask_image = mask(EDGE_FADE);
    }
    for index in 0..20 {
        let mut row = text_node(
            &format!("row {index}"),
            14.0,
            12.0 + index as f32 * 20.0,
            90.0,
            18.0,
            Color::from_hex("#d0e0f0").unwrap(),
        );
        row.id = 10 + index;
        row.computed_style.background_color = Color::from_hex("#a04060").unwrap();
        area.children.push(row);
    }
    root.children.push(area);
    root
}

/// Scrolls `root`'s scroll area through `offsets`, repainting only the
/// retained list's damage each step, and compares every frame with a fresh
/// full paint. With `painted_base`, each frame marks the list painted, which
/// lets it plan an in-place pixel shift; the scopes here must not plan one.
fn assert_incremental_scroll_matches_fresh(
    mut root: WidgetNode,
    offsets: &[f32],
    painted_base: bool,
    mut each: impl FnMut(&mut WidgetNode, usize),
) {
    for factor in [1.0, 1.25, 2.0] {
        let scaling = FractionalScale::new(factor);
        let (width, height) = (scaling.physical_extent(120), scaling.physical_extent(100));
        let engine = FrontendRenderEngine::new();
        let mut objects = RenderObjectTree::default();
        objects.update(&root);
        let mut list = RetainedDisplayList::default();
        list.update(&root, 120, 100, true, true);
        if painted_base {
            list.mark_painted();
        }
        let mut buffer = PixelBuffer::new(width, height);
        engine.render_tree(&root, &mut buffer, factor);
        for (step, offset) in offsets.iter().copied().enumerate() {
            root.children[0].scroll_metrics.as_mut().unwrap().y = offset;
            each(&mut root, step);
            let dirty = objects.update(&root);
            list.update_with_dirty_nodes(
                &root,
                dirty,
                objects.dirty_node_ids(),
                120,
                100,
                false,
                true,
            );
            assert!(
                list.scroll_shifts().is_empty(),
                "factor={factor} step={step}: a mask stays with the viewport, so pixels cannot shift"
            );
            let damage = list.damage_rects().to_vec();
            let selected = list
                .select_paint_commands_for_rects(&damage, DisplayListRepaintPolicy::MinimalDamage);
            for rect in damage {
                let rect = scaling.clip_damage_rect(rect, width, height).unwrap();
                buffer.clear_rect(rect.x, rect.y, rect.width, rect.height, Color::TRANSPARENT);
                engine.render_selected_display_list_for_module(
                    &selected,
                    &mut buffer,
                    factor,
                    Some((rect.x, rect.y, rect.width, rect.height)),
                    None,
                    None,
                );
            }
            if painted_base {
                list.mark_painted();
            }
            let mut fresh = PixelBuffer::new(width, height);
            engine.render_tree(&root, &mut fresh, factor);
            assert!(buffer.data() == fresh.data(), "factor={factor} step={step}");
        }
    }
}

#[test]
fn scrolling_inside_a_masked_scroll_repaints_through_the_mask() {
    // Control: the same unmasked scope over a solid backdrop shifts its pixels.
    let mut objects = RenderObjectTree::default();
    let mut plain = scroll_scene(false);
    objects.update(&plain);
    let mut list = RetainedDisplayList::default();
    list.update(&plain, 120, 100, true, true);
    list.mark_painted();
    plain.children[0].scroll_metrics.as_mut().unwrap().y = 8.0;
    let dirty = objects.update(&plain);
    list.update_with_dirty_nodes(
        &plain,
        dirty,
        objects.dirty_node_ids(),
        120,
        100,
        false,
        true,
    );
    assert_eq!(list.scroll_shifts().len(), 1);

    let offsets = [8.0, 24.5, 4.0, 0.0, 120.0, 320.0, 300.0];
    assert_incremental_scroll_matches_fresh(scroll_scene(true), &offsets, true, |_, _| {});

    // A scroll fade changes with the offset, so every frame repaints it.
    let mut faded = scroll_scene(false);
    faded.children[0].computed_style.scroll_fade = 24.0;
    assert_incremental_scroll_matches_fresh(faded, &offsets, true, |_, _| {});

    // A masked row inside the scrolled content moves with it, and a content
    // edit under its mask repaints through the mask.
    let mut inner = scroll_scene(false);
    inner.children[0].children[3].computed_style.mask_image =
        mask("linear-gradient(90deg, black, transparent)");
    assert_incremental_scroll_matches_fresh(inner, &offsets, false, |root, step| {
        if step == 2 {
            root.children[0].children[3]
                .attributes
                .insert(mesh_core_elements::Prop::Content, "edited row".into());
        }
    });
}

#[test]
fn scroll_fade_masks_only_edges_with_content_beyond_them() {
    let mut root = scroll_scene(false);
    root.children[0].computed_style.scroll_fade = 24.0;
    let row = Color::from_hex("#a04060").unwrap();
    let alpha_at = |root: &WidgetNode, y: u32| {
        let buffer = full_paint(root, 1.0, false);
        // Row backgrounds span x 14..104; sample right of the text.
        let sample = pixel(&buffer, 100, y);
        let backdrop = Color::from_hex("#203040").unwrap();
        (f32::from(sample.r) - f32::from(backdrop.r)) / (f32::from(row.r) - f32::from(backdrop.r))
    };
    // At the top nothing is scrolled past the top edge: rows paint fully
    // there, while the bottom edge fades.
    assert!(alpha_at(&root, 13) > 0.97);
    assert!(alpha_at(&root, 89) < 0.1);
    // Scrolled 8px, the top fade is 8px long.
    root.children[0].scroll_metrics.as_mut().unwrap().y = 8.0;
    let top = alpha_at(&root, 14);
    assert!((0.3..0.7).contains(&top), "{top}");
    assert!(alpha_at(&root, 26) > 0.97);
    // At the end only the top fades.
    root.children[0].scroll_metrics.as_mut().unwrap().y = 320.0;
    assert!(alpha_at(&root, 13) < 0.2);
    assert!(alpha_at(&root, 86) > 0.97);
}
