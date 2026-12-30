//! A settings window: a sidebar beside a scrolled page of cards and rows.
use super::super::*;
use super::common::*;
use crate::{RenderObjectDirtySummary, RenderObjectTree};
use mesh_core_elements::style::{BlendMode, Color, Overflow};
use std::sync::Arc;

use mesh_core_elements::{NodeId, Prop, WidgetNode, WidgetScrollMetrics};

const WIDTH: u32 = 1200;
const HEIGHT: u32 = 900;
const ROW: f32 = 52.0;

struct Ids(NodeId);

impl Ids {
    fn node(&mut self, tag: &str, x: f32, y: f32, width: f32, height: f32) -> WidgetNode {
        self.0 += 1;
        let mut built = node(self.0, tag, x, y, width, height);
        if tag != "box" {
            built.computed_style.background_color = Color::TRANSPARENT;
        }
        built
    }

    fn text(&mut self, content: String, x: f32, y: f32, width: f32) -> WidgetNode {
        let mut text = self.node("text", x, y, width, 18.0);
        text.attributes.insert(Prop::Content, content);
        text
    }

    fn page(&mut self, page: usize, cards: usize, rows: usize) -> Vec<WidgetNode> {
        (0..cards)
            .map(|card| {
                let top = 24.0 + card as f32 * (rows as f32 * ROW + 24.0);
                let mut frame = self.node("box", 320.0, top, 840.0, rows as f32 * ROW);
                frame.computed_style.background_color.r = 40;
                for row in 0..rows {
                    let y = top + row as f32 * ROW;
                    let mut line = self.node("row", 320.0, y, 840.0, ROW);
                    line.children.push(self.node("icon", 332.0, y + 16.0, 20.0, 20.0));
                    let mut labels = self.node("column", 364.0, y + 6.0, 500.0, 40.0);
                    labels
                        .children
                        .push(self.text(format!("page {page} row {row}"), 364.0, y + 6.0, 300.0));
                    labels
                        .children
                        .push(self.text(format!("hint {card}.{row}"), 364.0, y + 26.0, 420.0));
                    line.children.push(labels);
                    let mut control = self.node("box", 1090.0, y + 14.0, 44.0, 24.0);
                    control
                        .children
                        .push(self.node("box", 1092.0, y + 16.0, 20.0, 20.0));
                    line.children.push(control);
                    frame.children.push(line);
                }
                frame
            })
            .collect()
    }

    fn window(&mut self, cards: usize, rows: usize) -> WidgetNode {
        let mut root = self.node("box", 0.0, 0.0, WIDTH as f32, HEIGHT as f32);
        let mut sidebar = self.node("column", 0.0, 0.0, 296.0, HEIGHT as f32);
        for item in 0..18 {
            let y = 24.0 + item as f32 * 40.0;
            let mut entry = self.node("box", 12.0, y, 272.0, 36.0);
            entry
                .children
                .push(self.node("icon", 22.0, y + 8.0, 20.0, 20.0));
            entry
                .children
                .push(self.text(format!("section {item}"), 52.0, y + 9.0, 200.0));
            sidebar.children.push(entry);
        }
        root.children.push(sidebar);
        let mut pane = self.node("scroll", 296.0, 0.0, 904.0, HEIGHT as f32);
        pane.computed_style.overflow_y = Overflow::Auto;
        pane.children = self.page(0, cards, rows).into();
        resize_content(&mut pane);
        root.children.push(pane);
        root
    }
}

fn resize_content(pane: &mut WidgetNode) {
    let bottom = pane
        .children
        .iter()
        .map(|card| card.layout.y + card.layout.height)
        .fold(0.0, f32::max)
        + 24.0;
    pane.scroll_metrics = Some(WidgetScrollMetrics {
        max_y: (bottom - pane.layout.height).max(0.0),
        content_width: pane.layout.width,
        content_height: bottom,
        ..Default::default()
    });
}

fn shift(node: &mut WidgetNode, dy: f32) {
    node.layout.y += dy;
    for child in &mut node.children {
        shift(child, dy);
    }
}

fn update(
    list: &mut RetainedDisplayList,
    objects: &mut RenderObjectTree,
    root: &WidgetNode,
) -> std::time::Duration {
    let summary: RenderObjectDirtySummary = objects.update(root);
    let start = std::time::Instant::now();
    list.update_with_dirty_nodes(
        root,
        summary,
        objects.dirty_node_ids(),
        WIDTH,
        HEIGHT,
        false,
        true,
    );
    start.elapsed()
}

fn descendant<'t>(node: &'t mut WidgetNode, path: &[usize]) -> &'t mut WidgetNode {
    path.iter().fold(node, |node, pick| {
        if node.children.is_empty() {
            node
        } else {
            let index = pick % node.children.len();
            &mut node.children[index]
        }
    })
}

/// Random changes to a scrolled page, one or two per frame. Every retained
/// update has to end where a list built from the same tree does, and damage
/// each entry that differs from the previous frame's.
#[test]
fn page_changes_match_a_fresh_list() {
    for seed in 1..=24u64 {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut pick = move |limit: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 33) as usize % limit
        };
        let mut ids = Ids(0);
        let mut root = ids.window(4, 3);
        let mut list = RetainedDisplayList::default();
        let mut objects = RenderObjectTree::default();
        update(&mut list, &mut objects, &root);
        let mut previous = RetainedDisplayList::default();
        previous.update(&root, WIDTH, HEIGHT, false, true);
        for turn in 0..60 {
            let mut steps = Vec::new();
            for _ in 0..=pick(2) {
                let step = pick(19);
                steps.push(step);
                let path: Vec<usize> = (0..1 + pick(5)).map(|_| pick(64)).collect();
                match step {
                    0 => {
                        root.children[1].children = ids.page(turn, 1 + pick(5), 3).into();
                        resize_content(&mut root.children[1]);
                    }
                    1 => {
                        let card = pick(root.children[1].children.len());
                        root.children[1].children.remove(card);
                        if root.children[1].children.is_empty() {
                            root.children[1].children = ids.page(turn, 2, 3).into();
                        }
                    }
                    2 => {
                        let metrics = root.children[1].scroll_metrics.as_mut().unwrap();
                        metrics.y = pick(1 + metrics.max_y as usize) as f32;
                    }
                    3 => {
                        let pane = &mut root.children[1];
                        for card in pane.children.iter_mut().skip(1) {
                            shift(card, 4.0);
                        }
                        resize_content(pane);
                    }
                    _ => {
                        let node = descendant(&mut root, &path);
                        let style = &mut node.computed_style;
                        match step {
                            4 | 5 => style.background_color.g ^= 64,
                            6 => style.background_color.a ^= 255,
                            7 => style.opacity = [1.0, 0.5][pick(2)],
                            8 => {
                                style.mix_blend_mode =
                                    [BlendMode::Normal, BlendMode::Multiply][pick(2)]
                            }
                            9 => style.filter.blur_radius = [0.0, 3.0][pick(2)],
                            10 => {
                                style.overflow_y =
                                    [Overflow::Visible, Overflow::Hidden, Overflow::Auto][pick(3)]
                            }
                            11 => style.transform.translate_x = pick(3) as f32,
                            12 => style.transform.scale_x = [1.0, 0.9][pick(2)],
                            13 => style.z_index = pick(3) as i32,
                            14 => {
                                style.border_radius =
                                    mesh_core_elements::style::Corners::all([0.0, 6.0][pick(2)])
                            }
                            15 => style.backdrop_filter.blur_radius = [0.0, 4.0][pick(2)],
                            16 => style.box_shadow.blur_radius = [0.0, 5.0][pick(2)],
                            17 => node.layout.width += [4.0, -4.0][pick(2)],
                            _ => {
                                let hidden = ["true", "false"][pick(2)];
                                node.attributes.insert(Prop::Hidden, hidden.to_string());
                            }
                        }
                    }
                }
            }
            root.children[1].computed_style.overflow_y = Overflow::Auto;
            update(&mut list, &mut objects, &root);
            let mut fresh = RetainedDisplayList::default();
            fresh.update(&root, WIDTH, HEIGHT, false, true);
            let at = format!("seed {seed}, turn {turn}, steps {steps:?}");
            assert_eq!(list.entries, fresh.entries, "{at}");
            let (retained, rebuilt) = (list.paint_commands(), fresh.paint_commands());
            for (index, (retained, rebuilt)) in retained.iter().zip(rebuilt).enumerate() {
                assert_eq!(format!("{retained:?}"), format!("{rebuilt:?}"), "{at}, command {index}");
            }
            assert_eq!(retained.len(), rebuilt.len(), "{at}");
            let batches = |list: &RetainedDisplayList| {
                let metrics = list.last_metrics();
                (metrics.batch_count, metrics.batched_primitives, metrics.barriers)
            };
            assert_eq!(batches(&list), batches(&fresh), "{at}");
            let surface = DamageRect { x: 0, y: 0, width: WIDTH, height: HEIGHT };
            let changed = previous
                .entries
                .iter()
                .filter(|(key, entry)| fresh.entries.get(key) != Some(entry))
                .chain(
                    fresh
                        .entries
                        .iter()
                        .filter(|(key, entry)| previous.entries.get(key) != Some(entry)),
                );
            for (key, entry) in changed {
                let Some(bounds) = clip_rect(entry.bounds, surface) else {
                    continue;
                };
                assert!(
                    list.damage_rects().iter().any(|rect| rect.union(bounds) == *rect),
                    "{at}: {key:?} {bounds:?} outside {:?}",
                    list.damage_rects()
                );
            }
            previous = fresh;
        }
    }
}

/// A row that only widens leaves its labels where they were.
#[test]
fn resizing_a_box_keeps_its_unmoved_subtrees() {
    let mut ids = Ids(0);
    let mut root = ids.window(2, 3);
    let mut list = RetainedDisplayList::default();
    let mut objects = RenderObjectTree::default();
    update(&mut list, &mut objects, &root);
    let card = &mut root.children[1].children[0];
    card.layout.height += 6.0;
    // Opacity keeps the frame off the command patch.
    card.computed_style.opacity = 0.5;
    let labels = card.children[0].children[1].id;
    let before = Arc::clone(&list.subtrees[&labels]);

    update(&mut list, &mut objects, &root);

    assert!(Arc::ptr_eq(&before, &list.subtrees[&labels]));
    assert_eq!(list.last_metrics().subtree_segments_rebuilt, 3);
}

/// A generation that painted nothing new is not a missed one.
#[test]
fn an_unpainted_generation_keeps_the_next_update_local() {
    let mut ids = Ids(0);
    let mut root = ids.window(6, 3);
    let mut list = RetainedDisplayList::default();
    let mut objects = RenderObjectTree::default();
    let mut step = |list: &mut RetainedDisplayList, root: &WidgetNode, generation| {
        let summary = objects.update(root);
        list.update_for_retained_generation(
            root,
            generation,
            summary,
            objects.dirty_node_ids(),
            WIDTH,
            HEIGHT,
            false,
            true,
        )
    };
    step(&mut list, &root, 1);
    step(&mut list, &root, 2);
    root.children[1].scroll_metrics.as_mut().unwrap().y = 10.0;

    let metrics = step(&mut list, &root, 3);

    assert_eq!(metrics.full_fallback_count, 0);
    assert!(metrics.subtree_segments_rebuilt <= 2, "{metrics:?}");
}

#[test]
#[ignore = "release-only settings page switch, hover and motion profile"]
fn settings_page_update_cost() {
    for (step, name) in [
        (0, "page switch"),
        (1, "sidebar hover"),
        (2, "row hover"),
        (3, "card resize"),
        (4, "scroll"),
        (5, "page enter fade"),
    ] {
        let mut ids = Ids(0);
        let mut root = ids.window(8, 8);
        let mut list = RetainedDisplayList::default();
        let mut objects = RenderObjectTree::default();
        update(&mut list, &mut objects, &root);
        let mut times = Vec::new();
        for turn in 0..400usize {
            match step {
                0 => {
                    root.children[1].children = ids.page(turn, 6 + turn % 3, 8).into();
                    resize_content(&mut root.children[1]);
                }
                1 => {
                    let entry = &mut root.children[0].children[turn % 18];
                    entry.computed_style.background_color.g ^= 64;
                }
                2 => {
                    let line = &mut root.children[1].children[turn % 8].children[turn % 7];
                    line.computed_style.background_color.a ^= 255;
                }
                3 => {
                    let pane = &mut root.children[1];
                    let dy = if turn % 2 == 0 { 8.0 } else { -8.0 };
                    pane.children[0].layout.height += dy;
                    for card in &mut pane.children[1..] {
                        shift(card, dy);
                    }
                    resize_content(pane);
                }
                4 => {
                    let metrics = root.children[1].scroll_metrics.as_mut().unwrap();
                    metrics.y = (turn % 40) as f32 * 10.0;
                }
                _ => {
                    for card in &mut root.children[1].children {
                        card.computed_style.opacity = 0.5 + (turn % 50) as f32 / 100.0;
                    }
                }
            }
            times.push(update(&mut list, &mut objects, &root));
        }
        times.sort_unstable();
        eprintln!(
            "{name:16} median {:>7.1} us  p10 {:>7.1}  p90 {:>7.1}",
            times[200].as_secs_f64() * 1e6,
            times[40].as_secs_f64() * 1e6,
            times[360].as_secs_f64() * 1e6
        );
    }
}
