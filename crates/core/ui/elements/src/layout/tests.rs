use super::*;
use crate::Prop;
use crate::style::{
    AlignItems, AlignSelf, Color, Display, Edges, FlexDirection, FontStyle, JustifyContent,
    Position, TextDirection, WhiteSpace,
};
use std::cell::Cell;

fn make_node(tag: &str, width: Dimension, height: Dimension) -> WidgetNode {
    // These fixtures use descriptive labels for generic layout boxes. The
    // runtime tree now accepts only registered element definitions.
    let tag = crate::element::element_contract_for_tag(tag).map_or("box", |_| tag);
    let mut node = WidgetNode::new(tag);
    node.computed_style.width = width;
    node.computed_style.height = height;
    node
}

fn keyed_node(key: &str, tag: &str, width: Dimension, height: Dimension) -> WidgetNode {
    let mut node = make_node(tag, width, height);
    node.set_mesh_key(key);
    node
}

fn retained_fixture() -> WidgetNode {
    let mut root = keyed_node("root", "row", Dimension::Px(200.0), Dimension::Px(100.0));
    root.computed_style.direction = FlexDirection::Row;
    root.children = vec![
        keyed_node("root/0", "a", Dimension::Px(50.0), Dimension::Px(20.0)),
        keyed_node("root/1", "b", Dimension::Px(60.0), Dimension::Px(20.0)),
    ]
    .into();
    root
}

fn broad_retained_fixture(width: usize, depth: usize) -> WidgetNode {
    fn build(key: String, width: usize, depth: usize) -> WidgetNode {
        let mut node = keyed_node(&key, "box", Dimension::Px(20.0), Dimension::Px(20.0));
        if depth > 0 {
            node.children = (0..width)
                .map(|index| build(format!("{key}/{index}"), width, depth - 1))
                .collect();
        }
        node
    }
    build("root".into(), width, depth)
}

fn collect_keyed_layouts(node: &WidgetNode, layouts: &mut HashMap<String, LayoutRect>) {
    if let Some(key) = node.mesh_key() {
        layouts.insert(key.to_owned(), node.layout);
    }
    for child in &node.children {
        collect_keyed_layouts(child, layouts);
    }
}

fn keyed_layouts(node: &WidgetNode) -> HashMap<String, LayoutRect> {
    let mut layouts = HashMap::new();
    collect_keyed_layouts(node, &mut layouts);
    layouts
}

fn assert_layout_maps_eq(
    retained: &HashMap<String, LayoutRect>,
    fresh: &HashMap<String, LayoutRect>,
) {
    assert_eq!(retained.len(), fresh.len());
    for (key, retained_rect) in retained {
        let fresh_rect = fresh.get(key).expect("fresh layout has key");
        assert_eq!(
            (
                retained_rect.x,
                retained_rect.y,
                retained_rect.width,
                retained_rect.height
            ),
            (
                fresh_rect.x,
                fresh_rect.y,
                fresh_rect.width,
                fresh_rect.height
            ),
            "layout mismatch for {key}"
        );
    }
}

fn assert_retained_matches_fresh(mut retained: WidgetNode, mut fresh: WidgetNode) {
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        false,
        &mut cache,
        None,
    );
    LayoutEngine::compute_with_intrinsic_cache_and_measurer(
        &mut fresh,
        200.0,
        100.0,
        &mut IntrinsicLayoutCache::default(),
        None,
    );
    assert_layout_maps_eq(&keyed_layouts(&retained), &keyed_layouts(&fresh));
}

#[derive(Default)]
struct CountingMeasurer {
    calls: Cell<usize>,
}

impl TextMeasurer for CountingMeasurer {
    fn measure_text(&self, context: &TextMeasureContext<'_>) -> (f32, f32) {
        self.calls.set(self.calls.get() + 1);
        (context.text.len() as f32 * 8.0, 16.0)
    }
}

struct RevisionedMeasurer {
    revisions: Cell<TextMeasureRevisions>,
    calls: Cell<usize>,
}

impl TextMeasurer for RevisionedMeasurer {
    fn measure_text(&self, context: &TextMeasureContext<'_>) -> (f32, f32) {
        self.calls.set(self.calls.get() + 1);
        (
            context.text.len() as f32 * 8.0 + context.revisions.measurer_revision as f32,
            16.0,
        )
    }

    fn revisions(&self) -> TextMeasureRevisions {
        self.revisions.get()
    }
}

#[test]
fn text_transform_and_css_font_features_enter_the_text_measure_key() {
    let mut node = WidgetNode::new("text");
    node.attributes.insert(Prop::Content, "volume".into());
    let revisions = TextMeasureRevisions::default();
    let plain = TextMeasureData::from_node(&node);
    let base = plain.measure_key(None, revisions);

    node.computed_style.text_transform = crate::style::TextTransform::Uppercase;
    let upper = TextMeasureData::from_node(&node);
    assert_eq!(upper.content.as_ref(), "VOLUME");
    assert_ne!(base, upper.measure_key(None, revisions));

    node.computed_style.text_transform = crate::style::TextTransform::None;
    node.computed_style.font_feature_settings = Arc::from("tnum");
    let figures = TextMeasureData::from_node(&node);
    assert_eq!(figures.shaping_features.as_ref(), "tnum");
    assert_ne!(base, figures.measure_key(None, revisions));
}

#[test]
fn text_measure_key_includes_all_shaping_inputs_and_revisions() {
    let mut data = TextMeasureData {
        probes: std::cell::RefCell::new(Some(Vec::new())),
        content: Arc::from("shaped"),
        font_family: Arc::from("Inter"),
        font_size: 14.0,
        font_weight: 400,
        font_style: FontStyle::Normal,
        letter_spacing: 0.0,
        line_height: 1.4,
        text_direction: TextDirection::Ltr,
        white_space: WhiteSpace::Normal,
        text_overflow: crate::TextOverflow::Clip,
        max_lines: None,
        language: Arc::from(""),
        shaping_features: Arc::from(""),
    };
    let revisions = TextMeasureRevisions::default();
    let base = data.measure_key(Some(120.0), revisions);

    data.font_style = FontStyle::Italic;
    assert_ne!(base, data.measure_key(Some(120.0), revisions));
    data.font_style = FontStyle::Normal;
    data.letter_spacing = 0.5;
    assert_ne!(base, data.measure_key(Some(120.0), revisions));
    data.letter_spacing = 0.0;
    data.text_direction = TextDirection::Rtl;
    assert_ne!(base, data.measure_key(Some(120.0), revisions));
    data.text_direction = TextDirection::Ltr;
    data.white_space = WhiteSpace::Nowrap;
    assert_ne!(base, data.measure_key(Some(120.0), revisions));
    data.white_space = WhiteSpace::Normal;
    data.max_lines = Some(2);
    assert_ne!(base, data.measure_key(Some(120.0), revisions));
    data.max_lines = None;
    data.language = Arc::from("ar");
    assert_ne!(base, data.measure_key(Some(120.0), revisions));
    data.language = Arc::from("");
    data.shaping_features = Arc::from("liga=0");
    assert_ne!(base, data.measure_key(Some(120.0), revisions));
    data.shaping_features = Arc::from("");
    assert_ne!(
        base,
        data.measure_key(
            Some(120.0),
            TextMeasureRevisions {
                resource_revision: 2,
                measurer_revision: 1,
            },
        )
    );
}

struct FractionalMeasurer;

impl TextMeasurer for FractionalMeasurer {
    fn measure_text(&self, _context: &TextMeasureContext<'_>) -> (f32, f32) {
        (94.3, 16.0)
    }
}

#[test]
fn intrinsic_text_width_rounds_up_so_the_painter_does_not_wrap() {
    // Layout rounds to whole pixels and the painter wraps at the rounded
    // width. Rounding 94.3 down to 94 pushed the last word of "Quick
    // Settings" onto a clipped second line.
    let mut root = make_node("row", Dimension::Px(200.0), Dimension::Px(32.0));
    let mut text = make_node("text", Dimension::Auto, Dimension::Auto);
    text.attributes
        .insert(Prop::Content, "Quick Settings".into());
    root.children.push(text);

    LayoutEngine::compute_with_intrinsic_cache_and_measurer(
        &mut root,
        200.0,
        32.0,
        &mut IntrinsicLayoutCache::default(),
        Some(&FractionalMeasurer),
    );
    assert_eq!(root.children[0].layout.width, 95.0);
}

#[test]
fn retained_layout_remeasures_when_measurer_revision_changes() {
    let mut root = make_node("row", Dimension::Content, Dimension::Auto);
    let mut text = make_node("text", Dimension::Auto, Dimension::Auto);
    text.attributes.insert(Prop::Content, "hello".into());
    root.children.push(text);

    let measurer = RevisionedMeasurer {
        revisions: Cell::new(TextMeasureRevisions {
            resource_revision: 1,
            measurer_revision: 1,
        }),
        calls: Cell::new(0),
    };
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut root,
        &mut state,
        300.0,
        40.0,
        false,
        false,
        &mut cache,
        Some(&measurer),
    );
    let first_width = root.children[0].layout.width;
    let first_calls = measurer.calls.get();

    measurer.revisions.set(TextMeasureRevisions {
        resource_revision: 2,
        measurer_revision: 2,
    });
    LayoutEngine::compute_incremental(
        &mut root,
        &mut state,
        300.0,
        40.0,
        false,
        false,
        &mut cache,
        Some(&measurer),
    );

    assert!(measurer.calls.get() > first_calls);
    assert!(root.children[0].layout.width > first_width);
}

/// Fonts can become available in the same frame that adds or removes nodes.
#[test]
fn a_structural_frame_remeasures_retained_text_when_the_fonts_change() {
    let mut root = keyed_node("root", "row", Dimension::Content, Dimension::Auto);
    let mut text = keyed_node("root/title", "text", Dimension::Auto, Dimension::Auto);
    text.attributes.insert(Prop::Content, "Applications".into());
    root.children.push(text);

    let revisions = |revision| TextMeasureRevisions {
        resource_revision: revision,
        measurer_revision: revision,
    };
    let measurer = RevisionedMeasurer {
        revisions: Cell::new(revisions(1)),
        calls: Cell::new(0),
    };
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    let mut layout = |root: &mut WidgetNode| {
        LayoutEngine::compute_incremental(
            root,
            &mut state,
            300.0,
            40.0,
            true,
            true,
            &mut cache,
            Some(&measurer),
        );
    };
    layout(&mut root);
    assert_eq!(root.children[0].layout.width, 97.0);

    measurer.revisions.set(revisions(9));
    root.children.push(keyed_node(
        "root/count",
        "box",
        Dimension::Px(10.0),
        Dimension::Px(10.0),
    ));
    layout(&mut root);
    assert_eq!(root.children[0].layout.width, 105.0);
}

#[test]
fn retained_layout_does_not_reuse_an_older_measurement_generation() {
    let mut root = make_node("row", Dimension::Content, Dimension::Auto);
    let mut text = make_node("text", Dimension::Auto, Dimension::Auto);
    text.attributes.insert(Prop::Content, "hello".into());
    root.children.push(text);

    let measurer = RevisionedMeasurer {
        revisions: Cell::new(TextMeasureRevisions {
            resource_revision: 1,
            measurer_revision: 1,
        }),
        calls: Cell::new(0),
    };
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();

    LayoutEngine::compute_incremental(
        &mut root,
        &mut state,
        300.0,
        40.0,
        false,
        false,
        &mut cache,
        Some(&measurer),
    );
    let first_calls = measurer.calls.get();

    measurer.revisions.set(TextMeasureRevisions {
        resource_revision: 2,
        measurer_revision: 2,
    });
    LayoutEngine::compute_incremental(
        &mut root,
        &mut state,
        300.0,
        40.0,
        false,
        false,
        &mut cache,
        Some(&measurer),
    );
    let second_calls = measurer.calls.get();

    // Returning to a previous revision must still measure again. Revisions
    // identify the live resource generation, not a reusable value cache.
    measurer.revisions.set(TextMeasureRevisions {
        resource_revision: 1,
        measurer_revision: 1,
    });
    LayoutEngine::compute_incremental(
        &mut root,
        &mut state,
        300.0,
        40.0,
        false,
        false,
        &mut cache,
        Some(&measurer),
    );

    assert!(second_calls > first_calls);
    assert!(measurer.calls.get() > second_calls);
}

#[test]
fn simple_row_layout() {
    let mut root = make_node("row", Dimension::Px(300.0), Dimension::Px(50.0));
    root.computed_style.direction = FlexDirection::Row;

    let child1 = make_node("text", Dimension::Px(100.0), Dimension::Auto);
    let child2 = make_node("text", Dimension::Px(100.0), Dimension::Auto);
    root.children = vec![child1, child2].into();

    LayoutEngine::compute(&mut root, 300.0, 50.0);

    assert_eq!(root.layout.width, 300.0);
    assert_eq!(root.children[0].layout.x, 0.0);
    assert_eq!(root.children[0].layout.width, 100.0);
    assert_eq!(root.children[1].layout.x, 100.0);
    assert_eq!(root.children[1].layout.width, 100.0);
}

#[test]
fn an_input_with_auto_height_holds_one_line_of_its_text() {
    let mut root = make_node("column", Dimension::Px(200.0), Dimension::Auto);
    root.computed_style.direction = FlexDirection::Column;
    root.computed_style.align_items = AlignItems::Start;

    let input = |height, min_height| {
        let mut node = make_node("input", Dimension::Px(100.0), height);
        node.computed_style.min_height = min_height;
        node.computed_style.font_size = 10.0;
        node.computed_style.line_height = 1.5;
        node.computed_style.padding = Edges::all(4.0);
        node.computed_style.border_width = Edges::all(1.0);
        node
    };
    let auto = input(Dimension::Auto, Dimension::Auto);
    let taller = input(Dimension::Auto, Dimension::Px(40.0));
    let fixed = input(Dimension::Px(12.0), Dimension::Auto);
    root.children = vec![auto, taller, fixed].into();

    LayoutEngine::compute(&mut root, 200.0, 300.0);

    assert_eq!(root.children[0].layout.height, 25.0);
    assert_eq!(root.children[1].layout.height, 40.0);
    assert_eq!(root.children[2].layout.height, 12.0);
    assert_eq!(root.layout.height, 77.0);
}

#[test]
fn an_auto_height_input_still_stretches_across_its_row() {
    let mut root = make_node("row", Dimension::Px(200.0), Dimension::Px(60.0));
    root.computed_style.direction = FlexDirection::Row;
    root.computed_style.align_items = AlignItems::Stretch;
    let mut input = make_node("input", Dimension::Px(100.0), Dimension::Auto);
    input.computed_style.font_size = 10.0;
    root.children = vec![input].into();

    LayoutEngine::compute(&mut root, 200.0, 60.0);

    assert_eq!(root.children[0].layout.height, 60.0);
}

#[test]
fn column_with_gap() {
    let mut root = make_node("column", Dimension::Px(200.0), Dimension::Px(300.0));
    root.computed_style.direction = FlexDirection::Column;
    root.computed_style.gap = 10.0;

    let child1 = make_node("text", Dimension::Auto, Dimension::Px(50.0));
    let child2 = make_node("text", Dimension::Auto, Dimension::Px(50.0));
    root.children = vec![child1, child2].into();

    LayoutEngine::compute(&mut root, 200.0, 300.0);

    assert_eq!(root.children[0].layout.y, 0.0);
    assert_eq!(root.children[0].layout.height, 50.0);
    assert_eq!(root.children[1].layout.y, 60.0); // 50 + 10 gap
    assert_eq!(root.children[1].layout.height, 50.0);
}

#[test]
fn percentage_max_width_clamps_a_fixed_root_to_its_container() {
    // A window that asks for 920px but must never exceed the surface it
    // was given. Before `min-`/`max-` took full dimensions this could only
    // be written as a px length, so the clamp had to be restated per size.
    let mut root = make_node("column", Dimension::Px(920.0), Dimension::Px(700.0));
    root.computed_style.max_width = Dimension::Percent(100.0);
    root.computed_style.max_height = Dimension::Percent(100.0);

    LayoutEngine::compute(&mut root, 400.0, 300.0);

    assert_eq!(root.layout.width, 400.0);
    assert_eq!(root.layout.height, 300.0);
}

#[test]
fn aspect_ratio_squares_a_child_that_only_declares_its_height() {
    // The nav-bar case: a control takes its height from the row and stays
    // square, so button size follows the bar instead of being restated on
    // both axes in every component.
    let mut root = make_node("row", Dimension::Px(400.0), Dimension::Px(28.0));
    root.computed_style.direction = FlexDirection::Row;

    let mut square = make_node("button", Dimension::Auto, Dimension::Percent(100.0));
    square.computed_style.aspect_ratio = Some(1.0);
    let mut wide = make_node("button", Dimension::Auto, Dimension::Percent(100.0));
    wide.computed_style.aspect_ratio = Some(2.0);
    root.children = vec![square, wide].into();

    LayoutEngine::compute(&mut root, 400.0, 28.0);

    assert_eq!(root.children[0].layout.height, 28.0);
    assert_eq!(root.children[0].layout.width, 28.0);
    assert_eq!(root.children[1].layout.height, 28.0);
    assert_eq!(root.children[1].layout.width, 56.0);
}

#[test]
fn stretched_embedded_wrapper_gives_percent_child_a_definite_cross_size() {
    let mut root = make_node("row", Dimension::Px(400.0), Dimension::Px(28.0));
    root.computed_style.direction = FlexDirection::Row;
    root.computed_style.align_items = AlignItems::Center;

    let mut wrapper = make_node("surface", Dimension::Auto, Dimension::Auto);
    wrapper.computed_style.direction = FlexDirection::Column;
    wrapper.computed_style.align_self = AlignSelf::Stretch;
    wrapper.computed_style.justify_content = JustifyContent::Center;

    let mut contribution = make_node("button", Dimension::Auto, Dimension::Percent(100.0));
    contribution.computed_style.aspect_ratio = Some(1.0);
    wrapper.children = vec![contribution].into();
    root.children = vec![wrapper].into();

    LayoutEngine::compute(&mut root, 400.0, 28.0);

    assert_eq!(root.children[0].layout.height, 28.0);
    assert_eq!(root.children[0].children[0].layout.height, 28.0);
    assert_eq!(root.children[0].children[0].layout.width, 28.0);
}

#[test]
fn percentage_min_and_max_constrain_children_against_the_parent() {
    let mut root = make_node("row", Dimension::Px(400.0), Dimension::Px(100.0));
    root.computed_style.direction = FlexDirection::Row;

    let mut clamped = make_node("a", Dimension::Px(300.0), Dimension::Px(20.0));
    clamped.computed_style.max_width = Dimension::Percent(25.0);
    let mut raised = make_node("b", Dimension::Px(10.0), Dimension::Px(20.0));
    raised.computed_style.min_width = Dimension::Percent(50.0);
    root.children = vec![clamped, raised].into();

    LayoutEngine::compute(&mut root, 400.0, 100.0);

    assert_eq!(root.children[0].layout.width, 100.0);
    assert_eq!(root.children[1].layout.width, 200.0);
}

#[test]
fn auto_max_width_leaves_the_element_unconstrained() {
    // `max-width: none` and `max-width: auto` both parse to `Auto`, which
    // must mean "no constraint" rather than a zero-length clamp.
    let mut root = make_node("row", Dimension::Px(400.0), Dimension::Px(100.0));
    let mut child = make_node("a", Dimension::Px(300.0), Dimension::Px(20.0));
    child.computed_style.max_width = Dimension::Auto;
    root.children = vec![child].into();

    LayoutEngine::compute(&mut root, 400.0, 100.0);

    assert_eq!(root.children[0].layout.width, 300.0);
}

#[test]
fn flex_grow_distributes_space() {
    let mut root = make_node("row", Dimension::Px(300.0), Dimension::Px(50.0));
    root.computed_style.direction = FlexDirection::Row;

    let mut child1 = make_node("a", Dimension::Auto, Dimension::Auto);
    child1.computed_style.flex_grow = 1.0;
    let mut child2 = make_node("b", Dimension::Auto, Dimension::Auto);
    child2.computed_style.flex_grow = 2.0;
    root.children = vec![child1, child2].into();

    LayoutEngine::compute(&mut root, 300.0, 50.0);

    assert!((root.children[0].layout.width - 100.0).abs() < 0.1);
    assert!((root.children[1].layout.width - 200.0).abs() < 0.1);
}

#[test]
fn padding_insets_children() {
    let mut root = make_node("row", Dimension::Px(200.0), Dimension::Px(100.0));
    root.computed_style.padding = Edges::all(10.0);

    let child = make_node("text", Dimension::Px(50.0), Dimension::Auto);
    root.children = vec![child].into();

    LayoutEngine::compute(&mut root, 200.0, 100.0);

    assert_eq!(root.children[0].layout.x, 10.0);
    assert_eq!(root.children[0].layout.y, 10.0);
}

#[test]
fn fit_sizing_does_not_double_count_trailing_padding() {
    let mut root = make_node("column", Dimension::Px(200.0), Dimension::Px(100.0));
    root.computed_style.direction = FlexDirection::Column;

    let mut panel = make_node("column", Dimension::Fit, Dimension::Fit);
    panel.computed_style.direction = FlexDirection::Column;
    panel.computed_style.align_self = AlignSelf::Start;
    panel.computed_style.padding = Edges::all(12.0);
    panel.children = vec![make_node("text", Dimension::Px(80.0), Dimension::Px(20.0))].into();
    root.children = vec![panel].into();

    LayoutEngine::compute(&mut root, 200.0, 100.0);

    let panel = &root.children[0];
    assert_eq!(panel.layout.width, 104.0);
    assert_eq!(panel.layout.height, 44.0);
    assert_eq!(panel.children[0].layout.x, 12.0);
    assert_eq!(panel.children[0].layout.y, 12.0);
}

#[test]
fn fit_content_layout_mode_shrinks_a_cross_axis_surface_root() {
    let mut root = make_node("column", Dimension::Px(200.0), Dimension::Px(100.0));
    root.computed_style.direction = FlexDirection::Column;

    let mut panel = make_node("column", Dimension::Fit, Dimension::Fit);
    panel.computed_style.direction = FlexDirection::Column;
    panel.computed_style.align_self = AlignSelf::Start;
    panel.children = vec![make_node("text", Dimension::Px(80.0), Dimension::Px(20.0))].into();
    root.children = vec![panel].into();

    LayoutEngine::compute(&mut root, 200.0, 100.0);

    assert_eq!(root.children[0].layout.width, 80.0);
    assert_eq!(root.children[0].layout.height, 20.0);
}

#[test]
fn absolute_child_positioned_from_insets() {
    use crate::style::Position;

    let mut root = make_node("row", Dimension::Px(300.0), Dimension::Px(200.0));

    // An absolutely-positioned overlay in the bottom-right corner.
    let mut overlay = make_node("overlay", Dimension::Px(80.0), Dimension::Px(40.0));
    overlay.computed_style.position = Position::Absolute;
    overlay.computed_style.inset_right = Some(10.0);
    overlay.computed_style.inset_bottom = Some(10.0);

    // A normal flow child that should not be displaced by the overlay.
    let flow = make_node("content", Dimension::Px(100.0), Dimension::Auto);

    root.children = vec![flow, overlay].into();
    LayoutEngine::compute(&mut root, 300.0, 200.0);

    // Flow child starts at origin.
    assert_eq!(root.children[0].layout.x, 0.0);
    assert_eq!(root.children[0].layout.y, 0.0);

    // Overlay: right=10 → x = 300 - 80 - 10 = 210; bottom=10 → y = 200 - 40 - 10 = 150.
    assert!(
        (root.children[1].layout.x - 210.0).abs() < 0.5,
        "overlay x = {}",
        root.children[1].layout.x
    );
    assert!(
        (root.children[1].layout.y - 150.0).abs() < 0.5,
        "overlay y = {}",
        root.children[1].layout.y
    );
    assert_eq!(root.children[1].layout.width, 80.0);
    assert_eq!(root.children[1].layout.height, 40.0);
}

#[test]
fn absolute_child_with_top_left_insets() {
    let mut root = make_node("container", Dimension::Px(400.0), Dimension::Px(300.0));

    let mut tooltip = make_node("tooltip", Dimension::Px(120.0), Dimension::Px(30.0));
    tooltip.computed_style.position = Position::Absolute;
    tooltip.computed_style.inset_top = Some(20.0);
    tooltip.computed_style.inset_left = Some(50.0);

    root.children = vec![tooltip].into();
    LayoutEngine::compute(&mut root, 400.0, 300.0);

    assert!((root.children[0].layout.x - 50.0).abs() < 0.5);
    assert!((root.children[0].layout.y - 20.0).abs() < 0.5);
}

#[test]
fn absolute_auto_child_keeps_intrinsic_content_size() {
    let mut root = make_node("row", Dimension::Px(300.0), Dimension::Px(200.0));
    let mut widget = make_node("widget", Dimension::Auto, Dimension::Auto);
    widget.computed_style.position = Position::Absolute;
    widget.children = vec![make_node(
        "content",
        Dimension::Px(80.0),
        Dimension::Px(40.0),
    )]
    .into();
    root.children = vec![widget].into();

    LayoutEngine::compute(&mut root, 300.0, 200.0);

    assert_eq!(root.children[0].layout.width, 80.0);
    assert_eq!(root.children[0].layout.height, 40.0);
}

#[test]
fn absolute_insets_are_measured_from_the_parent_padding_box() {
    let mut root = make_node("container", Dimension::Px(300.0), Dimension::Px(200.0));
    root.computed_style.padding = Edges::all(10.0);

    let mut panel = make_node("panel", Dimension::Auto, Dimension::Auto);
    panel.computed_style.position = Position::Absolute;
    panel.computed_style.inset_top = Some(15.0);
    panel.computed_style.inset_right = Some(30.0);
    panel.computed_style.inset_bottom = Some(25.0);
    panel.computed_style.inset_left = Some(20.0);

    root.children = vec![panel].into();
    LayoutEngine::compute(&mut root, 300.0, 200.0);

    assert_eq!(root.children[0].layout.x, 20.0);
    assert_eq!(root.children[0].layout.y, 15.0);
    assert_eq!(root.children[0].layout.width, 250.0);
    assert_eq!(root.children[0].layout.height, 160.0);
}

#[test]
fn taffy_layout_flex_basis_participates_in_growth() {
    let mut root = make_node("row", Dimension::Px(200.0), Dimension::Px(40.0));
    root.computed_style.direction = FlexDirection::Row;

    let mut basis_child = make_node("basis", Dimension::Auto, Dimension::Auto);
    basis_child.computed_style.flex_grow = 1.0;
    basis_child.computed_style.flex_shrink = 0.0;
    basis_child.computed_style.flex_basis = Dimension::Px(80.0);
    let fixed_child = make_node("fixed", Dimension::Px(40.0), Dimension::Auto);

    root.children = vec![basis_child, fixed_child].into();
    LayoutEngine::compute(&mut root, 200.0, 40.0);

    assert_eq!(root.children[0].layout.width, 160.0);
    assert_eq!(root.children[1].layout.x, 160.0);
    assert_eq!(root.children[1].layout.width, 40.0);
}

#[test]
fn display_none_excludes_node_from_layout() {
    let mut root = make_node("row", Dimension::Px(300.0), Dimension::Px(40.0));
    root.computed_style.direction = FlexDirection::Row;

    let mut hidden = make_node("hidden", Dimension::Px(100.0), Dimension::Px(20.0));
    hidden.computed_style.display = Display::None;
    let visible = make_node("visible", Dimension::Px(50.0), Dimension::Px(20.0));

    root.children = vec![hidden, visible].into();
    LayoutEngine::compute(&mut root, 300.0, 40.0);

    assert_eq!(root.children[0].layout.x, 0.0);
    assert_eq!(root.children[0].layout.y, 0.0);
    assert_eq!(root.children[0].layout.width, 0.0);
    assert_eq!(root.children[0].layout.height, 0.0);
    assert_eq!(root.children[1].layout.x, 0.0);
    assert_eq!(root.children[1].layout.width, 50.0);
}

#[test]
fn taffy_layout_text_leaf_uses_measurer() {
    let mut root = make_node("row", Dimension::Px(100.0), Dimension::Px(40.0));
    root.computed_style.direction = FlexDirection::Row;
    root.computed_style.align_items = AlignItems::Start;
    let mut child = make_node("text", Dimension::Content, Dimension::Content);
    child.attributes.insert(Prop::Content, "hello".into());
    root.children = vec![child].into();

    let measurer = CountingMeasurer::default();
    LayoutEngine::compute_with_measurer(&mut root, 100.0, 40.0, Some(&measurer));

    assert!(measurer.calls.get() > 0);
    assert_eq!(root.children[0].layout.width, 40.0);
    assert_eq!(root.children[0].layout.height, 16.0);
}

#[test]
fn retained_text_context_keeps_clean_content_and_replaces_changed_content() {
    let mut root = keyed_node("root", "row", Dimension::Content, Dimension::Auto);
    let mut text = keyed_node("root/text", "text", Dimension::Auto, Dimension::Auto);
    text.attributes.insert(Prop::Content, "hello".into());
    let text_id = text.id;
    root.children.push(text);

    let measurer = CountingMeasurer::default();
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut root,
        &mut state,
        300.0,
        40.0,
        false,
        false,
        &mut cache,
        Some(&measurer),
    );
    let first_content = Arc::clone(&state.text_nodes[&text_id].content);

    LayoutEngine::compute_incremental(
        &mut root,
        &mut state,
        300.0,
        40.0,
        true,
        false,
        &mut cache,
        Some(&measurer),
    );
    assert!(Arc::ptr_eq(
        &first_content,
        &state.text_nodes[&text_id].content
    ));

    root.children[0]
        .attributes
        .insert(Prop::Content, "hello world".into());
    LayoutEngine::compute_incremental(
        &mut root,
        &mut state,
        300.0,
        40.0,
        true,
        false,
        &mut cache,
        Some(&measurer),
    );

    assert!(!Arc::ptr_eq(
        &first_content,
        &state.text_nodes[&text_id].content
    ));
    assert_eq!(state.text_nodes[&text_id].content.as_ref(), "hello world");
}

#[test]
fn structural_layout_keeps_unkeyed_text_measurement_contexts() {
    let mut root = make_node("row", Dimension::Content, Dimension::Auto);
    let mut text = make_node("text", Dimension::Auto, Dimension::Auto);
    text.attributes.insert(Prop::Content, "unkeyed text".into());
    let text_id = text.id;
    root.children.push(text);

    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 300.0, 40.0, false, false, &mut cache, None,
    );
    assert!(state.text_nodes.contains_key(&text_id));

    root.children
        .push(make_node("spacer", Dimension::Px(1.0), Dimension::Px(1.0)));
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 300.0, 40.0, false, true, &mut cache, None,
    );

    assert!(state.text_nodes.contains_key(&text_id));
}

#[test]
fn structural_layout_indexes_unkeyed_nodes_without_reusing_them() {
    let mut root = make_node("row", Dimension::Px(100.0), Dimension::Px(20.0));
    root.computed_style.direction = FlexDirection::Row;
    let child = make_node("a", Dimension::Px(40.0), Dimension::Px(20.0));
    let child_id = child.id;
    root.children.push(child);

    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 100.0, 20.0, false, false, &mut cache, None,
    );
    let prior_root = state.node_map[&root.id];
    let prior_child = state.node_map[&child_id];

    let sibling = make_node("b", Dimension::Px(30.0), Dimension::Px(20.0));
    let sibling_id = sibling.id;
    root.children.push(sibling);
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 100.0, 20.0, false, true, &mut cache, None,
    );

    assert_eq!(state.node_map.len(), 3);
    assert_ne!(state.node_map[&root.id], prior_root);
    assert_ne!(state.node_map[&child_id], prior_child);
    assert!(state.node_map.contains_key(&sibling_id));
    assert_eq!(root.children[0].layout.width, 40.0);
    assert_eq!(root.children[1].layout.x, 40.0);
    assert_eq!(root.children[1].layout.width, 30.0);
}

// cargo test -p mesh-core-elements --release -- retained_text_context_reuse_beats_rebuilding_inputs --ignored --nocapture
#[test]
#[ignore = "release-only retained text-context benchmark"]
fn retained_text_context_reuse_beats_rebuilding_inputs() {
    use std::time::Instant;

    let mut root = keyed_node("root", "row", Dimension::Px(1200.0), Dimension::Auto);
    let content = "performance-sensitive text measurement content ".repeat(8);
    root.children = (0..512)
        .map(|index| {
            let mut text = keyed_node(
                &format!("root/text/{index}"),
                "text",
                Dimension::Auto,
                Dimension::Auto,
            );
            text.attributes.insert(Prop::Content, content.clone());
            text
        })
        .collect();

    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 1200.0, 800.0, false, false, &mut cache, None,
    );
    let iterations = 2_000usize;

    let rebuild_started = Instant::now();
    for _ in 0..iterations {
        let mut text_nodes = HashMap::new();
        for text in &root.children {
            text_nodes.insert(text.id, TextMeasureData::from_node(text));
        }
        std::hint::black_box(text_nodes);
    }
    let rebuild_time = rebuild_started.elapsed();

    let retained_started = Instant::now();
    for _ in 0..iterations {
        for text in &root.children {
            let taffy_id = state.node_map[&text.id];
            update_text_context(text, &mut state.tree, taffy_id, &mut state.text_nodes)
                .expect("existing retained text node accepts a context refresh");
        }
    }
    let retained_time = retained_started.elapsed();

    let speedup = rebuild_time.as_secs_f64() / retained_time.as_secs_f64();
    eprintln!(
        "retained text contexts: rebuild {rebuild_time:?}; reuse {retained_time:?}; ratio {speedup:.2}x"
    );
    assert!(
        speedup >= 1.25,
        "retained text-context reuse regressed: {speedup:.2}x"
    );
}

#[test]
fn rtl_row_reverses_child_order() {
    use crate::style::TextDirection;

    // Container 300px wide, two children 100px each.
    let mut root = make_node("row", Dimension::Px(300.0), Dimension::Px(50.0));
    root.computed_style.direction = FlexDirection::Row;
    root.computed_style.text_direction = TextDirection::Rtl;

    let a = make_node("a", Dimension::Px(100.0), Dimension::Auto);
    let b = make_node("b", Dimension::Px(100.0), Dimension::Auto);
    root.children = vec![a, b].into();
    LayoutEngine::compute(&mut root, 300.0, 50.0);

    // In RTL the first child should be at x=200 (right side) and the second at x=100.
    assert!(
        (root.children[0].layout.x - 200.0).abs() < 0.5,
        "a.x = {}",
        root.children[0].layout.x
    );
    assert!(
        (root.children[1].layout.x - 100.0).abs() < 0.5,
        "b.x = {}",
        root.children[1].layout.x
    );
}

#[test]
fn rtl_column_is_unaffected() {
    use crate::style::TextDirection;

    let mut root = make_node("col", Dimension::Px(200.0), Dimension::Px(200.0));
    root.computed_style.direction = FlexDirection::Column;
    root.computed_style.text_direction = TextDirection::Rtl;

    let a = make_node("a", Dimension::Auto, Dimension::Px(40.0));
    let b = make_node("b", Dimension::Auto, Dimension::Px(40.0));
    root.children = vec![a, b].into();
    LayoutEngine::compute(&mut root, 200.0, 200.0);

    // Column direction is not affected by RTL — children still stack top-to-bottom.
    assert_eq!(root.children[0].layout.y, 0.0);
    assert_eq!(root.children[1].layout.y, 40.0);
}

#[test]
fn align_content_end_pushes_wrapped_lines_to_cross_end() {
    use crate::style::{AlignContent, FlexWrap};

    // Row container 100px wide, two 60px children wrap into two lines.
    // The two 20px lines occupy 40px of the 100px cross axis, leaving 60px
    // free. align-content: end must push both lines to the bottom.
    let mut root = make_node("row", Dimension::Px(100.0), Dimension::Px(100.0));
    root.computed_style.direction = FlexDirection::Row;
    root.computed_style.flex_wrap = FlexWrap::Wrap;
    root.computed_style.align_content = AlignContent::End;
    root.computed_style.align_items = AlignItems::Start;

    let a = make_node("a", Dimension::Px(60.0), Dimension::Px(20.0));
    let b = make_node("b", Dimension::Px(60.0), Dimension::Px(20.0));
    root.children = vec![a, b].into();
    LayoutEngine::compute(&mut root, 100.0, 100.0);

    // First line starts at y=60 (100 - 40 free space consumed at the start),
    // second line at y=80. Without align-content wired they would sit at 0/20.
    assert!(
        (root.children[0].layout.y - 60.0).abs() < 0.5,
        "a.y = {}",
        root.children[0].layout.y
    );
    assert!(
        (root.children[1].layout.y - 80.0).abs() < 0.5,
        "b.y = {}",
        root.children[1].layout.y
    );
}

#[test]
fn taffy_layout_text_content_changes_measurement_without_node_id_churn() {
    let mut root = make_node("row", Dimension::Content, Dimension::Auto);
    root.computed_style.direction = FlexDirection::Row;
    let mut child = make_node("text", Dimension::Auto, Dimension::Auto);
    child.attributes.insert(Prop::Content, "hello".into());
    let child_id = child.id;
    root.children.push(child);

    let measurer = CountingMeasurer::default();
    let mut cache = IntrinsicLayoutCache::default();

    LayoutEngine::compute_with_intrinsic_cache_and_measurer(
        &mut root,
        300.0,
        40.0,
        &mut cache,
        Some(&measurer),
    );
    let first_width = root.children[0].layout.width;

    root.children[0]
        .attributes
        .insert(Prop::Content, "hello world".into());
    LayoutEngine::compute_with_intrinsic_cache_and_measurer(
        &mut root,
        300.0,
        40.0,
        &mut cache,
        Some(&measurer),
    );

    assert_eq!(root.children[0].id, child_id);
    assert!(measurer.calls.get() >= 2);
    assert!(root.children[0].layout.width > first_width);
}

#[test]
fn phase47_taffy_required_layout_parity_cases() {
    let mut row = make_node("row", Dimension::Px(300.0), Dimension::Px(50.0));
    row.computed_style.direction = FlexDirection::Row;
    row.children = vec![
        make_node("a", Dimension::Px(100.0), Dimension::Px(20.0)),
        make_node("b", Dimension::Px(100.0), Dimension::Px(20.0)),
    ]
    .into();
    LayoutEngine::compute(&mut row, 300.0, 50.0);
    assert_eq!(row.children[0].layout.x, 0.0);
    assert_eq!(row.children[1].layout.x, 100.0);

    let mut nested = make_node("nested-root", Dimension::Px(300.0), Dimension::Px(80.0));
    nested.computed_style.direction = FlexDirection::Row;
    let mut nested_parent = make_node("nested-parent", Dimension::Px(120.0), Dimension::Px(40.0));
    nested_parent.computed_style.margin.left = 30.0;
    nested_parent.children = vec![make_node(
        "nested-child",
        Dimension::Px(20.0),
        Dimension::Px(20.0),
    )]
    .into();
    nested.children = vec![nested_parent].into();
    LayoutEngine::compute(&mut nested, 300.0, 80.0);
    assert_eq!(nested.children[0].layout.x, 30.0);
    assert_eq!(nested.children[0].children[0].layout.x, 30.0);

    let mut column = make_node("column", Dimension::Px(200.0), Dimension::Px(300.0));
    column.computed_style.direction = FlexDirection::Column;
    column.computed_style.gap = 10.0;
    column.children = vec![
        make_node("first", Dimension::Px(100.0), Dimension::Px(50.0)),
        make_node("second", Dimension::Px(100.0), Dimension::Px(50.0)),
    ]
    .into();
    LayoutEngine::compute(&mut column, 200.0, 300.0);
    assert_eq!(column.children[0].layout.y, 0.0);
    assert_eq!(column.children[1].layout.y, 60.0);

    let mut stack = make_node("stack", Dimension::Px(120.0), Dimension::Px(80.0));
    let mut first = make_node("first", Dimension::Px(40.0), Dimension::Px(30.0));
    first.computed_style.position = Position::Absolute;
    first.computed_style.inset_left = Some(0.0);
    first.computed_style.inset_top = Some(0.0);
    let mut second = make_node("second", Dimension::Px(40.0), Dimension::Px(30.0));
    second.computed_style.position = Position::Absolute;
    second.computed_style.inset_left = Some(0.0);
    second.computed_style.inset_top = Some(0.0);
    stack.children = vec![first, second].into();
    LayoutEngine::compute(&mut stack, 120.0, 80.0);
    assert_eq!(stack.children[0].layout.x, 0.0);
    assert_eq!(stack.children[1].layout.x, 0.0);
    assert_eq!(stack.children[0].layout.y, 0.0);
    assert_eq!(stack.children[1].layout.y, 0.0);

    let mut fixed = make_node("fixed-root", Dimension::Px(200.0), Dimension::Px(100.0));
    fixed.children = vec![make_node(
        "fixed-child",
        Dimension::Px(75.0),
        Dimension::Px(25.0),
    )]
    .into();
    LayoutEngine::compute(&mut fixed, 200.0, 100.0);
    assert_eq!(fixed.children[0].layout.width, 75.0);
    assert_eq!(fixed.children[0].layout.height, 25.0);

    let mut padded = make_node("padded", Dimension::Px(200.0), Dimension::Px(100.0));
    padded.computed_style.padding = Edges::all(10.0);
    padded.children = vec![make_node(
        "padded-child",
        Dimension::Px(50.0),
        Dimension::Px(20.0),
    )]
    .into();
    LayoutEngine::compute(&mut padded, 200.0, 100.0);
    assert_eq!(padded.children[0].layout.x, 10.0);
    assert_eq!(padded.children[0].layout.y, 10.0);

    let mut absolute = make_node("absolute-root", Dimension::Px(300.0), Dimension::Px(200.0));
    let mut overlay = make_node("overlay", Dimension::Px(80.0), Dimension::Px(40.0));
    overlay.computed_style.position = Position::Absolute;
    overlay.computed_style.inset_right = Some(10.0);
    overlay.computed_style.inset_bottom = Some(10.0);
    absolute.children = vec![overlay].into();
    LayoutEngine::compute(&mut absolute, 300.0, 200.0);
    assert!((absolute.children[0].layout.x - 210.0).abs() <= 0.5);
    assert!((absolute.children[0].layout.y - 150.0).abs() <= 0.5);

    let mut percent = make_node("percent-root", Dimension::Px(300.0), Dimension::Px(60.0));
    percent.children = vec![make_node(
        "percent-child",
        Dimension::Percent(50.0),
        Dimension::Px(20.0),
    )]
    .into();
    LayoutEngine::compute(&mut percent, 300.0, 60.0);
    assert_eq!(percent.children[0].layout.width, 150.0);
}

#[test]
fn phase87_layout_runtime_stack_spacer_divider_and_scroll_area_stay_compatible() {
    let mut stack = make_node("stack", Dimension::Px(160.0), Dimension::Px(90.0));
    let mut base = make_node("base", Dimension::Px(160.0), Dimension::Px(90.0));
    base.computed_style.position = Position::Absolute;
    base.computed_style.inset_left = Some(0.0);
    base.computed_style.inset_top = Some(0.0);
    let mut overlay = make_node("overlay", Dimension::Px(40.0), Dimension::Px(20.0));
    overlay.computed_style.position = Position::Absolute;
    overlay.computed_style.inset_left = Some(0.0);
    overlay.computed_style.inset_top = Some(0.0);
    overlay.computed_style.z_index = 1;
    stack.children = vec![base, overlay].into();
    LayoutEngine::compute(&mut stack, 160.0, 90.0);
    assert_eq!(stack.children[0].layout.x, 0.0);
    assert_eq!(stack.children[1].layout.x, 0.0);
    assert_eq!(stack.children[0].layout.y, 0.0);
    assert_eq!(stack.children[1].layout.y, 0.0);
    assert!(stack.children[1].computed_style.z_index > stack.children[0].computed_style.z_index);

    let mut row = make_node("row", Dimension::Px(240.0), Dimension::Px(24.0));
    row.computed_style.direction = FlexDirection::Row;
    let fixed = make_node("fixed", Dimension::Px(40.0), Dimension::Px(24.0));
    let mut spacer = make_node("spacer", Dimension::Auto, Dimension::Px(24.0));
    spacer.computed_style.flex_grow = 1.0;
    let divider = make_node("divider", Dimension::Px(1.0), Dimension::Px(24.0));
    row.children = vec![fixed, spacer, divider].into();
    LayoutEngine::compute(&mut row, 240.0, 24.0);
    assert_eq!(row.children[0].layout.width, 40.0);
    assert!((row.children[1].layout.width - 199.0).abs() < 0.5);
    assert_eq!(row.children[2].layout.width, 1.0);

    let mut scroll_area = make_node("scroll", Dimension::Px(120.0), Dimension::Px(60.0));
    scroll_area
        .attributes
        .insert(Prop::DataMeshElement, "scroll-area".into());
    scroll_area.scroll_metrics.get_or_insert_default().y = 12.50;
    scroll_area.children = vec![make_node(
        "content",
        Dimension::Px(120.0),
        Dimension::Px(180.0),
    )]
    .into();
    LayoutEngine::compute(&mut scroll_area, 120.0, 60.0);
    assert_eq!(
        scroll_area
            .attributes
            .get(Prop::DataMeshElement)
            .map(String::as_str),
        Some("scroll-area")
    );
    assert_eq!(scroll_area.layout.width, 120.0);
    assert_eq!(scroll_area.layout.height, 60.0);
    assert_eq!(scroll_area.children[0].layout.height, 180.0);
}

#[test]
fn taffy_diagnostic_records_node_identity_and_reason() {
    let node = WidgetNode::new("diagnostic-target");
    let mut report = TaffyLayoutReport::default();

    record_taffy_diagnostic(&mut report, &node, "unsupported layout mapping: test-only");

    assert!(!report.is_clean());
    assert_eq!(report.diagnostics.len(), 1);
    assert_eq!(report.diagnostics[0].node_id, node.id);
    assert_eq!(report.diagnostics[0].tag, "diagnostic-target");
    assert_eq!(
        report.diagnostics[0].reason,
        "unsupported layout mapping: test-only"
    );
}

#[test]
fn layout_rejects_an_unknown_element_before_building_taffy() {
    let mut root = WidgetNode::new("not-an-element");
    root.layout.width = 17.0;

    LayoutEngine::compute(&mut root, 200.0, 100.0);

    assert_eq!(root.layout.width, 17.0);
}

#[test]
fn content_dimension_taffy_diagnostic_is_expected_measurement_noise() {
    assert!(is_expected_taffy_measurement_diagnostic(
        CONTENT_DIMENSION_TAFFY_DIAGNOSTIC
    ));
    assert!(!is_expected_taffy_measurement_diagnostic(
        "unsupported layout mapping: test-only"
    ));
}

#[test]
fn compute_incremental_fresh_build_matches_baseline() {
    assert_retained_matches_fresh(retained_fixture(), retained_fixture());
}

#[test]
fn compute_incremental_visual_repaint_preserves_layout() {
    let mut root = retained_fixture();
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 200.0, 100.0, false, false, &mut cache, None,
    );
    let before = keyed_layouts(&root);

    root.children[0].computed_style.background_color = Color {
        r: 10,
        g: 20,
        b: 30,
        a: 255,
    };
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 200.0, 100.0, false, false, &mut cache, None,
    );

    assert_layout_maps_eq(&keyed_layouts(&root), &before);
}

#[test]
fn retained_layout_failure_preserves_geometry_and_retries() {
    let mut root = retained_fixture();
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 200.0, 100.0, false, false, &mut cache, None,
    );
    let before = keyed_layouts(&root);

    // Inject a failed retained update without changing the available size.
    state.fail_next_layout = true;
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 200.0, 100.0, true, false, &mut cache, None,
    );

    assert!(!state.valid);
    assert_layout_maps_eq(&keyed_layouts(&root), &before);

    // The invalid retained state forces a fresh rebuild on the next frame.
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 200.0, 100.0, false, false, &mut cache, None,
    );
    assert!(state.valid);
    assert_layout_maps_eq(&keyed_layouts(&root), &before);
}

#[test]
fn retained_layout_parity_style_only() {
    let mut retained = retained_fixture();
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        false,
        &mut cache,
        None,
    );

    retained.children[0].computed_style.opacity = 0.5;
    let mut fresh = retained.clone();
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        false,
        &mut cache,
        None,
    );
    LayoutEngine::compute_with_intrinsic_cache_and_measurer(
        &mut fresh,
        200.0,
        100.0,
        &mut IntrinsicLayoutCache::default(),
        None,
    );

    assert_layout_maps_eq(&keyed_layouts(&retained), &keyed_layouts(&fresh));
}

#[test]
fn retained_layout_parity_layout_dirty() {
    let mut retained = retained_fixture();
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        false,
        &mut cache,
        None,
    );

    retained.children[0].computed_style.width = Dimension::Px(80.0);
    let mut fresh = retained.clone();
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        true,
        false,
        &mut cache,
        None,
    );
    LayoutEngine::compute_with_intrinsic_cache_and_measurer(
        &mut fresh,
        200.0,
        100.0,
        &mut IntrinsicLayoutCache::default(),
        None,
    );

    assert_layout_maps_eq(&keyed_layouts(&retained), &keyed_layouts(&fresh));
}

#[test]
fn retained_layout_syncs_only_known_dirty_styles() {
    let mut retained = retained_fixture();
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        false,
        &mut cache,
        None,
    );

    retained.children[0].computed_style.width = Dimension::Px(80.0);
    let dirty_ids = HashSet::from([retained.children[0].id]);
    let mut fresh = retained.clone();
    LayoutEngine::compute_incremental_with_dirty_nodes(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        true,
        false,
        Some(&dirty_ids),
        &mut cache,
        None,
    );
    LayoutEngine::compute_with_intrinsic_cache_and_measurer(
        &mut fresh,
        200.0,
        100.0,
        &mut IntrinsicLayoutCache::default(),
        None,
    );

    assert_layout_maps_eq(&keyed_layouts(&retained), &keyed_layouts(&fresh));
}

#[test]
fn retained_layout_syncs_owned_dirty_node_snapshots() {
    let mut retained = retained_fixture();
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        false,
        &mut cache,
        None,
    );

    retained.children[0].computed_style.width = Dimension::Px(80.0);
    let dirty_snapshots = vec![retained.children[0].clone()];
    let mut fresh = retained.clone();
    LayoutEngine::compute_incremental_with_dirty_node_snapshots(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        true,
        false,
        Some(&dirty_snapshots),
        &mut cache,
        None,
    );
    LayoutEngine::compute_with_intrinsic_cache_and_measurer(
        &mut fresh,
        200.0,
        100.0,
        &mut IntrinsicLayoutCache::default(),
        None,
    );

    assert_layout_maps_eq(&keyed_layouts(&retained), &keyed_layouts(&fresh));
}

// cargo test -p mesh-core-elements --release -- retained_layout_dirty_snapshots_beat_tree_walk --ignored --nocapture
#[test]
#[ignore = "release-only sparse retained layout synchronization benchmark"]
fn retained_layout_dirty_snapshots_beat_tree_walk() {
    use std::hint::black_box;
    use std::time::Instant;

    fn first_leaf_mut(node: &mut WidgetNode) -> &mut WidgetNode {
        if node.children.is_empty() {
            node
        } else {
            first_leaf_mut(&mut node.children[0])
        }
    }

    const ITERATIONS: usize = 2_000;
    let mut id_root = broad_retained_fixture(4, 5);
    let mut id_state = PerSurfaceLayoutState::default();
    let mut id_cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut id_root,
        &mut id_state,
        1200.0,
        800.0,
        false,
        false,
        &mut id_cache,
        None,
    );
    let dirty_id = first_leaf_mut(&mut id_root).id;
    let dirty_ids = HashSet::from([dirty_id]);

    let id_started = Instant::now();
    for iteration in 0..ITERATIONS {
        first_leaf_mut(&mut id_root).computed_style.width =
            Dimension::Px(if iteration % 2 == 0 { 240.0 } else { 241.0 });
        LayoutEngine::compute_incremental_with_dirty_nodes(
            black_box(&mut id_root),
            &mut id_state,
            1200.0,
            800.0,
            true,
            false,
            Some(&dirty_ids),
            &mut id_cache,
            None,
        );
    }
    let id_time = id_started.elapsed();

    let mut snapshot_root = broad_retained_fixture(4, 5);
    let mut snapshot_state = PerSurfaceLayoutState::default();
    let mut snapshot_cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut snapshot_root,
        &mut snapshot_state,
        1200.0,
        800.0,
        false,
        false,
        &mut snapshot_cache,
        None,
    );

    let snapshot_started = Instant::now();
    for iteration in 0..ITERATIONS {
        let dirty_node = first_leaf_mut(&mut snapshot_root);
        dirty_node.computed_style.width =
            Dimension::Px(if iteration % 2 == 0 { 240.0 } else { 241.0 });
        let dirty_snapshots = [dirty_node.clone()];
        LayoutEngine::compute_incremental_with_dirty_node_snapshots(
            black_box(&mut snapshot_root),
            &mut snapshot_state,
            1200.0,
            800.0,
            true,
            false,
            Some(&dirty_snapshots),
            &mut snapshot_cache,
            None,
        );
    }
    let snapshot_time = snapshot_started.elapsed();

    eprintln!(
        "retained layout dirty synchronization over {ITERATIONS} one-node updates: ID tree walk {id_time:?}; owned snapshots {snapshot_time:?}; ratio {:.2}x",
        id_time.as_secs_f64() / snapshot_time.as_secs_f64()
    );
    assert!(snapshot_time < id_time);
}

#[test]
fn paint_only_fast_path_defers_style_sync_until_layout_is_dirty() {
    let mut retained = retained_fixture();
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        false,
        &mut cache,
        None,
    );

    retained.children[0].computed_style.width = Dimension::Px(80.0);
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        false,
        &mut cache,
        None,
    );
    assert_eq!(retained.children[0].layout.width, 50.0);

    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        true,
        false,
        &mut cache,
        None,
    );
    assert_eq!(retained.children[0].layout.width, 80.0);
}

#[test]
fn retained_layout_parity_add_node() {
    let mut retained = retained_fixture();
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        false,
        &mut cache,
        None,
    );

    retained.children.push(keyed_node(
        "root/2",
        "c",
        Dimension::Px(40.0),
        Dimension::Px(20.0),
    ));
    let mut fresh = retained.clone();
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        true,
        &mut cache,
        None,
    );
    LayoutEngine::compute_with_intrinsic_cache_and_measurer(
        &mut fresh,
        200.0,
        100.0,
        &mut IntrinsicLayoutCache::default(),
        None,
    );

    assert_layout_maps_eq(&keyed_layouts(&retained), &keyed_layouts(&fresh));
}

#[test]
fn retained_layout_parity_remove_node() {
    let mut retained = retained_fixture();
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        false,
        &mut cache,
        None,
    );

    retained.children.remove(0);
    let mut fresh = retained.clone();
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        true,
        &mut cache,
        None,
    );
    LayoutEngine::compute_with_intrinsic_cache_and_measurer(
        &mut fresh,
        200.0,
        100.0,
        &mut IntrinsicLayoutCache::default(),
        None,
    );

    assert_layout_maps_eq(&keyed_layouts(&retained), &keyed_layouts(&fresh));
}

#[test]
fn retained_layout_parity_reorder() {
    let mut retained = retained_fixture();
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        false,
        &mut cache,
        None,
    );

    retained.children.swap(0, 1);
    let mut fresh = retained.clone();
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        true,
        &mut cache,
        None,
    );
    LayoutEngine::compute_with_intrinsic_cache_and_measurer(
        &mut fresh,
        200.0,
        100.0,
        &mut IntrinsicLayoutCache::default(),
        None,
    );

    assert_layout_maps_eq(&keyed_layouts(&retained), &keyed_layouts(&fresh));
}

#[test]
fn retained_structural_layout_preserves_taffy_node_identity() {
    let mut retained = retained_fixture();
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        false,
        &mut cache,
        None,
    );
    let original_ids = state.node_map.clone();

    retained.children.swap(0, 1);
    retained.children.push(keyed_node(
        "root/2",
        "c",
        Dimension::Px(40.0),
        Dimension::Px(20.0),
    ));
    LayoutEngine::compute_incremental(
        &mut retained,
        &mut state,
        200.0,
        100.0,
        false,
        true,
        &mut cache,
        None,
    );

    for (node_id, taffy_id) in original_ids {
        assert_eq!(state.node_map.get(&node_id), Some(&taffy_id));
    }
    assert_eq!(state.node_map.len(), 4);
}

#[test]
fn remove_taffy_subtree_removes_all_descendants() {
    // Build a 4-node TaffyTree: grandparent → parent → leaf + sibling leaf.
    let mut tree = TaffyTree::<NodeId>::new();
    let leaf1 = tree.new_leaf(taffy_style::Style::default()).unwrap();
    let leaf2 = tree.new_leaf(taffy_style::Style::default()).unwrap();
    let parent = tree
        .new_with_children(taffy_style::Style::default(), &[leaf1, leaf2])
        .unwrap();
    let leaf3 = tree.new_leaf(taffy_style::Style::default()).unwrap();
    let grandparent = tree
        .new_with_children(taffy_style::Style::default(), &[parent, leaf3])
        .unwrap();

    assert!(
        tree.total_node_count() >= 4,
        "sanity: tree should have at least 4 nodes"
    );

    // Remove the root → post-order walks children first.
    remove_taffy_subtree(&mut tree, grandparent).unwrap();

    assert_eq!(
        tree.total_node_count(),
        0,
        "all nodes should be removed after post-order subtree removal"
    );
}

#[test]
fn per_surface_layout_state_default_is_invalid() {
    let state = PerSurfaceLayoutState::new();
    assert!(!state.valid);
    assert!(state.node_map.is_empty());
    assert_eq!(state.last_available, (0.0, 0.0));
    assert_eq!(state.tree.total_node_count(), 0);
}

#[test]
fn fixed_child_positioned_from_viewport() {
    let mut root = make_node("root", Dimension::Px(960.0), Dimension::Px(540.0));
    let mut inner = make_node("inner", Dimension::Px(200.0), Dimension::Px(100.0));
    inner.layout.x = 0.0;
    inner.layout.y = 0.0;
    let mut overlay = make_node("overlay", Dimension::Px(100.0), Dimension::Px(40.0));
    overlay.computed_style.position = Position::Fixed;
    overlay.computed_style.inset_right = Some(10.0);
    overlay.computed_style.inset_bottom = Some(8.0);
    inner.children = vec![overlay].into();
    root.children = vec![inner].into();
    LayoutEngine::compute(&mut root, 960.0, 540.0);
    // Fixed: bottom-right corner of the 960x540 viewport
    assert!(
        (root.children[0].children[0].layout.x - 850.0).abs() < 0.5,
        "expected x≈850, got {}",
        root.children[0].children[0].layout.x
    );
    assert!(
        (root.children[0].children[0].layout.y - 492.0).abs() < 0.5,
        "expected y≈492, got {}",
        root.children[0].children[0].layout.y
    );
}

#[test]
fn fixed_child_top_left_positioned_from_viewport() {
    let mut root = make_node("root", Dimension::Px(800.0), Dimension::Px(600.0));
    let mut panel = make_node("panel", Dimension::Px(400.0), Dimension::Px(300.0));
    panel.computed_style.padding = Edges::all(20.0);
    let mut tooltip = make_node("tooltip", Dimension::Px(120.0), Dimension::Px(30.0));
    tooltip.computed_style.position = Position::Fixed;
    tooltip.computed_style.inset_top = Some(50.0);
    tooltip.computed_style.inset_left = Some(100.0);
    panel.children = vec![tooltip].into();
    root.children = vec![panel].into();
    LayoutEngine::compute(&mut root, 800.0, 600.0);
    let tooltip_layout = &root.children[0].children[0].layout;
    assert!(
        (tooltip_layout.x - 100.0).abs() < 0.5,
        "expected x≈100, got {}",
        tooltip_layout.x
    );
    assert!(
        (tooltip_layout.y - 50.0).abs() < 0.5,
        "expected y≈50, got {}",
        tooltip_layout.y
    );
}

#[test]
fn fixed_child_full_width_stretch() {
    let mut root = make_node("root", Dimension::Px(1920.0), Dimension::Px(1080.0));
    let mut inner = make_node("inner", Dimension::Px(400.0), Dimension::Px(200.0));
    let mut bar = make_node("bar", Dimension::Auto, Dimension::Px(40.0));
    bar.computed_style.position = Position::Fixed;
    bar.computed_style.inset_top = Some(0.0);
    bar.computed_style.inset_left = Some(0.0);
    bar.computed_style.inset_right = Some(0.0);
    inner.children = vec![bar].into();
    root.children = vec![inner].into();
    LayoutEngine::compute(&mut root, 1920.0, 1080.0);
    let bar_layout = &root.children[0].children[0].layout;
    assert!(
        (bar_layout.x - 0.0).abs() < 0.5,
        "expected x=0, got {}",
        bar_layout.x
    );
    assert!(
        (bar_layout.width - 1920.0).abs() < 0.5,
        "expected width=1920, got {}",
        bar_layout.width
    );
}

#[test]
fn fit_extents_stop_at_overflow_viewports() {
    use crate::style::Overflow;

    for overflow in [Overflow::Hidden, Overflow::Auto, Overflow::Scroll] {
        for (clip_x, clip_y) in [(true, false), (false, true), (true, true)] {
            let mut root = make_node("box", Dimension::Fit, Dimension::Fit);
            let mut viewport = make_node("box", Dimension::Px(200.0), Dimension::Px(320.0));
            viewport.layout = LayoutRect {
                x: 20.0,
                y: 100.0,
                width: 200.0,
                height: 320.0,
            };
            if clip_x {
                viewport.computed_style.overflow_x = overflow;
            }
            if clip_y {
                viewport.computed_style.overflow_y = overflow;
            }
            let mut content = make_node("box", Dimension::Fit, Dimension::Fit);
            content.layout.x = 20.0;
            content.layout.y = 100.0;
            let mut item = make_node("box", Dimension::Px(400.0), Dimension::Px(1000.0));
            item.layout = LayoutRect {
                x: 20.0,
                y: 100.0,
                width: 400.0,
                height: 1000.0,
            };
            content.children.push(item);
            viewport.children.push(content);
            root.children.push(viewport);

            super::lowering::resolve_fit_sizing(&mut root);

            assert_eq!(root.layout.width, if clip_x { 220.0 } else { 420.0 });
            assert_eq!(root.layout.height, if clip_y { 420.0 } else { 1100.0 });
            assert_eq!(root.children[0].children[0].layout.height, 1000.0);
        }
    }
}

#[test]
fn a_fit_scrollport_keeps_its_own_length_and_percentage_bounds() {
    use crate::style::Overflow;

    for overflow in [Overflow::Auto, Overflow::Hidden, Overflow::Scroll] {
        let mut root = keyed_node("root", "column", Dimension::Px(400.0), Dimension::Px(360.0));
        root.computed_style.direction = FlexDirection::Column;
        root.computed_style.align_items = AlignItems::Start;
        let mut viewport = keyed_node("root/0", "column", Dimension::Fit, Dimension::Fit);
        viewport.computed_style.max_width = Dimension::Percent(45.0);
        viewport.computed_style.max_height = Dimension::Px(120.0);
        viewport.computed_style.overflow_x = overflow;
        viewport.computed_style.overflow_y = overflow;
        let mut content = keyed_node(
            "root/0/0",
            "box",
            Dimension::Px(380.0),
            Dimension::Px(420.0),
        );
        content.computed_style.flex_shrink = 0.0;
        viewport.children.push(content);
        root.children.push(viewport);
        root.children.push(keyed_node(
            "root/1",
            "box",
            Dimension::Px(40.0),
            Dimension::Px(24.0),
        ));

        let mut state = PerSurfaceLayoutState::new();
        let mut cache = IntrinsicLayoutCache::default();
        LayoutEngine::compute_incremental(
            &mut root, &mut state, 400.0, 360.0, true, true, &mut cache, None,
        );
        let initial = root.children[0].layout;
        assert_eq!((initial.width, initial.height), (180.0, 120.0));
        for (width, height) in [(160.0_f32, 90.0_f32), (380.0, 90.0), (380.0, 420.0)] {
            let previous = crate::FrameSnapshot::complete(&root, 0, None).unwrap();
            let content = &mut root.children[0].children[0];
            content.computed_style.width = Dimension::Px(width);
            content.computed_style.height = Dimension::Px(height);
            let id = content.id;
            let mut full = root.clone();
            LayoutEngine::compute(&mut full, 400.0, 360.0);
            LayoutEngine::compute_incremental_for_stable_tree(
                &mut root,
                &mut state,
                &previous,
                &HashSet::from([id]),
                400.0,
                360.0,
                &mut cache,
                None,
            );
            let bounds = root.children[0].layout;
            assert_eq!(bounds.width, width.min(180.0));
            assert_eq!(bounds.height, height.min(120.0));
            assert_eq!(root.children[1].layout.y, bounds.y + bounds.height);
            let content = root.children[0].children[0].layout;
            assert_eq!((content.width, content.height), (width, height));
            assert_layout_maps_eq(&keyed_layouts(&root), &keyed_layouts(&full));
        }
    }
}

#[test]
fn stable_fit_layout_preserves_scroll_viewport_boundary() {
    let mut root = keyed_node("root", "column", Dimension::Fit, Dimension::Fit);
    let mut viewport = keyed_node(
        "root/0",
        "column",
        Dimension::Px(200.0),
        Dimension::Px(320.0),
    );
    viewport.computed_style.overflow_y = crate::style::Overflow::Auto;
    let mut content = keyed_node(
        "root/0/0",
        "box",
        Dimension::Px(180.0),
        Dimension::Px(1000.0),
    );
    content.computed_style.flex_shrink = 0.0;
    viewport.children.push(content);
    root.children.push(viewport);
    let mut state = PerSurfaceLayoutState::new();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 600.0, 600.0, true, true, &mut cache, None,
    );
    for height in [1500.0, 700.0] {
        let previous = crate::FrameSnapshot::complete(&root, 0, None).unwrap();
        let content = &mut root.children[0].children[0];
        content.computed_style.height = Dimension::Px(height);
        let id = content.id;
        let mut full = root.clone();
        LayoutEngine::compute(&mut full, 600.0, 600.0);
        LayoutEngine::compute_incremental_for_stable_tree(
            &mut root,
            &mut state,
            &previous,
            &HashSet::from([id]),
            600.0,
            600.0,
            &mut cache,
            None,
        );
        assert_eq!(root.layout.height, 320.0);
        assert_eq!(root.children[0].children[0].layout.height, height);
        assert_layout_maps_eq(&keyed_layouts(&root), &keyed_layouts(&full));
    }
}

#[test]
fn an_absolute_child_hung_outside_an_edge_does_not_grow_its_fit_parent() {
    let mut root = keyed_node("root", "row", Dimension::Px(300.0), Dimension::Px(100.0));
    root.computed_style.direction = FlexDirection::Row;
    let mut bar = keyed_node("root/0", "row", Dimension::Fit, Dimension::Fit);
    bar.computed_style.direction = FlexDirection::Row;
    let mut capsule = keyed_node("root/0/0", "box", Dimension::Fit, Dimension::Fit);
    capsule.children.push(keyed_node(
        "root/0/0/0",
        "box",
        Dimension::Px(100.0),
        Dimension::Px(40.0),
    ));
    let mut ear = keyed_node("root/0/0/1", "box", Dimension::Px(12.0), Dimension::Px(12.0));
    ear.computed_style.position = Position::Absolute;
    ear.computed_style.inset_right = Some(-12.0);
    ear.computed_style.inset_top = Some(0.0);
    capsule.children.push(ear);
    bar.children.push(capsule);
    root.children.push(bar);

    let mut state = PerSurfaceLayoutState::new();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 400.0, 400.0, true, true, &mut cache, None,
    );
    let bar = &root.children[0];
    let capsule = &bar.children[0];
    assert_eq!(capsule.layout.width, 100.0);
    assert_eq!(capsule.children[1].layout.x, capsule.layout.x + 100.0);
    assert_eq!(bar.layout.width, 112.0, "the ancestor covers the ear");

    // The same tree through the retained path: from hanging to not, and back.
    for right in [0.0, -20.0, -4.0] {
        let previous = crate::FrameSnapshot::complete(&root, 0, None).unwrap();
        let ear = &mut root.children[0].children[0].children[1];
        ear.computed_style.inset_right = Some(right);
        let id = ear.id;
        let mut full = root.clone();
        LayoutEngine::compute(&mut full, 400.0, 400.0);
        LayoutEngine::compute_incremental_for_stable_tree(
            &mut root,
            &mut state,
            &previous,
            &HashSet::from([id]),
            400.0,
            400.0,
            &mut cache,
            None,
        );
        assert_eq!(root.children[0].children[0].layout.width, 100.0);
        assert_layout_maps_eq(&keyed_layouts(&root), &keyed_layouts(&full));
    }
}

#[test]
fn an_absolute_child_past_the_far_edge_still_grows_its_fit_parent() {
    let mut root = make_node("box", Dimension::Fit, Dimension::Fit);
    let mut child = make_node("box", Dimension::Px(30.0), Dimension::Px(40.0));
    child.computed_style.position = Position::Absolute;
    child.computed_style.inset_left = Some(50.0);
    child.computed_style.inset_right = Some(-80.0);
    child.layout = LayoutRect {
        x: 50.0,
        y: 0.0,
        width: 30.0,
        height: 40.0,
    };
    root.children.push(child);
    super::lowering::resolve_fit_sizing(&mut root);
    assert_eq!((root.layout.width, root.layout.height), (80.0, 40.0));
}

#[test]
fn nested_fit_extents_visit_once_and_respect_surface_boundaries() {
    let mut root = make_node("box", Dimension::Fit, Dimension::Fit);
    root.layout.x = 10.0;
    let mut child = make_node("box", Dimension::Fit, Dimension::Fit);
    child.layout.x = 20.0;
    let mut leaf = make_node("box", Dimension::Px(30.0), Dimension::Px(40.0));
    leaf.layout.x = 50.0;
    leaf.layout.width = 30.0;
    leaf.layout.height = 40.0;
    let mut fixed = leaf.clone();
    fixed.computed_style.position = Position::Fixed;
    fixed.layout.x = 1000.0;
    let mut promoted = leaf.clone();
    promoted.mark_promoted_popover();
    promoted.layout.x = 2000.0;
    child.children = vec![leaf, fixed, promoted].into();
    root.children = vec![child].into();
    let scope = crate::frame_work::Scope::new(true);
    super::lowering::resolve_fit_sizing(&mut root);
    assert_eq!(root.layout.width, 70.0);
    assert_eq!(root.children[0].layout.width, 60.0);
    assert_eq!(root.layout.height, 40.0);
    assert_eq!(scope.snapshot()["layout_extents"], 5);
    assert_eq!(scope.snapshot()["layout_fit"], 5);
}

#[test]
fn stable_tree_layout_matches_full_layout_and_reports_moved_siblings() {
    for mode in ["flex", "fit", "absolute", "hidden", "fixed", "text"] {
        let mut root = retained_fixture();
        root.children[0].children.push(keyed_node(
            "root/0/text",
            "text",
            Dimension::Auto,
            Dimension::Auto,
        ));
        root.children[0].children[0]
            .attributes
            .insert(Prop::Content, "before".into());
        match mode {
            "fit" => root.children[0].computed_style.width = Dimension::Fit,
            "absolute" => {
                root.children[0].computed_style.position = Position::Absolute;
                root.children[0].computed_style.inset_left = Some(5.0);
                root.computed_style.padding.left = 7.0;
            }
            "hidden" => root.children[0].computed_style.display = Display::None,
            "fixed" => {
                root.children[0].computed_style.position = Position::Fixed;
                root.children[0].computed_style.inset_right = Some(5.0);
            }
            _ => {}
        }
        let mut state = PerSurfaceLayoutState::new();
        let mut cache = IntrinsicLayoutCache::default();
        LayoutEngine::compute_incremental(
            &mut root, &mut state, 200.0, 100.0, true, true, &mut cache, None,
        );
        for turn in 0..4 {
            let previous = crate::FrameSnapshot::complete(&root, turn, None).unwrap();
            let target = if mode == "text" {
                &mut root.children[0].children[0]
            } else if mode == "hidden" && turn < 2 {
                &mut root.children[0].children[0]
            } else {
                &mut root.children[0]
            };
            let id = target.id;
            if mode == "text" {
                target.attributes.insert(
                    Prop::Content,
                    if turn % 2 == 0 {
                        "longer text"
                    } else {
                        "short"
                    }
                    .into(),
                );
            } else if mode == "hidden" && turn == 2 {
                target.computed_style.display = Display::Flex;
            } else {
                target.computed_style.width =
                    Dimension::Px(if turn % 2 == 0 { 85.0 } else { 35.0 });
            }
            let mut full = root.clone();
            LayoutEngine::compute(&mut full, 200.0, 100.0);
            let before = keyed_layouts(&root);
            LayoutEngine::compute_incremental_for_stable_tree(
                &mut root,
                &mut state,
                &previous,
                &HashSet::from([id]),
                200.0,
                100.0,
                &mut cache,
                None,
            );
            assert_layout_maps_eq(&keyed_layouts(&root), &keyed_layouts(&full));
            fn verify(
                node: &WidgetNode,
                before: &HashMap<String, LayoutRect>,
                changed: &HashSet<NodeId>,
            ) {
                if before[node.mesh_key().unwrap()] != node.layout {
                    assert!(changed.contains(&node.id));
                }
                for child in &node.children {
                    verify(child, before, changed);
                }
            }
            verify(&root, &before, state.changed_nodes.as_ref().unwrap());
        }
    }
}

#[test]
fn full_layout_reports_geometry_changes_and_paint_only_clears_them() {
    let mut root = keyed_node("root", "row", Dimension::Px(200.0), Dimension::Px(100.0));
    root.children.push(keyed_node(
        "root/0",
        "box",
        Dimension::Px(20.0),
        Dimension::Px(20.0),
    ));
    root.children.push(keyed_node(
        "root/1",
        "box",
        Dimension::Px(20.0),
        Dimension::Px(20.0),
    ));
    let mut state = PerSurfaceLayoutState::new();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 200.0, 100.0, true, true, &mut cache, None,
    );
    for width in [40.0, 60.0, 20.0] {
        let before = keyed_layouts(&root);
        root.children[0].computed_style.width = Dimension::Px(width);
        LayoutEngine::compute_incremental(
            &mut root, &mut state, 200.0, 100.0, true, false, &mut cache, None,
        );
        let after = keyed_layouts(&root);
        assert_eq!(
            after
                .iter()
                .filter(|(key, layout)| before.get(*key) != Some(*layout))
                .count(),
            2
        );
        let expected = HashSet::from([root.children[0].id, root.children[1].id]);
        assert_eq!(state.changed_nodes.as_ref(), Some(&expected));
        LayoutEngine::compute_incremental(
            &mut root, &mut state, 200.0, 100.0, false, false, &mut cache, None,
        );
        assert_eq!(state.changed_nodes, Some(HashSet::new()));
    }
}

#[test]
fn retained_layout_validates_only_structure_changes() {
    for count in [16, 1024] {
        let mut root = WidgetNode::new("row");
        for _ in 0..count {
            let mut child = WidgetNode::new("box");
            child.computed_style.width = Dimension::Px(1.0);
            child.computed_style.height = Dimension::Px(10.0);
            root.children.push(child);
        }
        let mut state = PerSurfaceLayoutState::default();
        let mut cache = IntrinsicLayoutCache::default();
        LayoutEngine::compute_incremental(
            &mut root, &mut state, 200.0, 40.0, true, true, &mut cache, None,
        );
        root.children[0].computed_style.width = Dimension::Px(2.0);
        let scope = crate::frame_work::Scope::new(true);
        LayoutEngine::compute_incremental(
            &mut root, &mut state, 200.0, 40.0, true, false, &mut cache, None,
        );
        assert_eq!(scope.snapshot()["validation"], 0);
        drop(scope);
        let mut expected = root.clone();
        LayoutEngine::compute(&mut expected, 200.0, 40.0);
        assert_eq!(root.children[0].layout, expected.children[0].layout);
        root.children[0].tag = "invalid-element".into();
        let scope = crate::frame_work::Scope::new(true);
        LayoutEngine::compute_incremental(
            &mut root, &mut state, 200.0, 40.0, true, true, &mut cache, None,
        );
        assert!(scope.snapshot()["validation"] > 0);
        assert!(!state.valid);
    }
}

#[test]
fn stable_text_patches_preserve_geometry_only_for_equal_intrinsic_probes() {
    struct WrappingMeasurer;
    impl TextMeasurer for WrappingMeasurer {
        fn measure_text(&self, context: &TextMeasureContext<'_>) -> (f32, f32) {
            let natural = context.text.len() as f32 * 8.0
                + match context.text {
                    "x" => 0.1,
                    "y" => 0.9,
                    _ => 0.0,
                };
            if context.white_space == WhiteSpace::Nowrap {
                return (natural, 16.0);
            }
            let width = context.max_width.unwrap_or(natural).max(1.0);
            (natural.min(width), (natural / width).ceil() * 16.0)
        }
    }
    for count in [16, 1024] {
        for mode in ["natural", "wrap", "shrink", "nowrap"] {
            let mut root = keyed_node("root", "row", Dimension::Px(200.0), Dimension::Px(100.0));
            root.computed_style.direction = FlexDirection::Row;
            let mut text = keyed_node("root/text", "text", Dimension::Auto, Dimension::Auto);
            text.attributes.insert(Prop::Content, "20%".into());
            if mode == "wrap" {
                text.computed_style.width = Dimension::Px(16.0);
            } else if mode == "nowrap" {
                text.computed_style.white_space = WhiteSpace::Nowrap;
            }
            root.children.push(text);
            for index in 0..count {
                let mut sibling = keyed_node(
                    &format!("root/{index}"),
                    "box",
                    Dimension::Px(4.0),
                    Dimension::Px(10.0),
                );
                if mode != "shrink" {
                    sibling.computed_style.flex_shrink = 0.0;
                }
                root.children.push(sibling);
            }
            let mut state = PerSurfaceLayoutState::new();
            let mut cache = IntrinsicLayoutCache::default();
            LayoutEngine::compute_incremental(
                &mut root,
                &mut state,
                200.0,
                100.0,
                true,
                true,
                &mut cache,
                Some(&WrappingMeasurer),
            );
            for (turn, content) in ["21%", "longer wrapped text", "x", "y"]
                .into_iter()
                .enumerate()
            {
                let snapshot = crate::FrameSnapshot::complete(&root, turn as u64, None).unwrap();
                root.children[0]
                    .attributes
                    .insert(Prop::Content, content.into());
                let id = root.children[0].id;
                let work = crate::frame_work::Scope::new(true);
                LayoutEngine::compute_incremental_for_stable_tree(
                    &mut root,
                    &mut state,
                    &snapshot,
                    &HashSet::from([id]),
                    200.0,
                    100.0,
                    &mut cache,
                    Some(&WrappingMeasurer),
                );
                if turn == 0 || turn == 3 {
                    assert_eq!(work.snapshot()["layout_write"], 0, "{mode}, {count}");
                    assert!(state.changed_nodes.as_ref().unwrap().is_empty());
                    assert!(!state.tree.dirty(state.node_map[&root.id]).unwrap());
                }
                drop(work);
                let mut full = root.clone();
                LayoutEngine::compute_with_measurer(
                    &mut full,
                    200.0,
                    100.0,
                    Some(&WrappingMeasurer),
                );
                assert_layout_maps_eq(&keyed_layouts(&root), &keyed_layouts(&full));
            }
            // A later ancestor resize must use the most recently patched content.
            root.computed_style.width = Dimension::Px(120.0);
            let mut full = root.clone();
            LayoutEngine::compute_with_measurer(&mut full, 120.0, 100.0, Some(&WrappingMeasurer));
            LayoutEngine::compute_incremental(
                &mut root,
                &mut state,
                120.0,
                100.0,
                true,
                false,
                &mut cache,
                Some(&WrappingMeasurer),
            );
            assert_layout_maps_eq(&keyed_layouts(&root), &keyed_layouts(&full));
        }
    }
}

/// A clock tick changes its digits and the label of the button around them;
/// the button's label is not a layout input, so geometry is still retained.
#[test]
fn stable_text_patches_preserve_geometry_beside_non_layout_attribute_changes() {
    struct FixedWidth;
    impl TextMeasurer for FixedWidth {
        fn measure_text(&self, context: &TextMeasureContext<'_>) -> (f32, f32) {
            (context.text.chars().count() as f32 * 8.0, 16.0)
        }
    }
    let mut root = keyed_node("root", "row", Dimension::Px(200.0), Dimension::Px(40.0));
    let mut button = keyed_node("root/button", "button", Dimension::Auto, Dimension::Auto);
    let mut text = keyed_node("root/button/text", "text", Dimension::Auto, Dimension::Auto);
    text.attributes.insert(Prop::Content, "12".into());
    button.attributes.insert(Prop::Title, "12:00:12".into());
    button.children.push(text);
    root.children.push(button);
    let mut state = PerSurfaceLayoutState::new();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 200.0, 40.0, true, true, &mut cache, Some(&FixedWidth),
    );
    for (turn, (digits, width)) in [("13", None), ("14", Some(90.0))].into_iter().enumerate() {
        let snapshot = crate::FrameSnapshot::complete(&root, turn as u64, None).unwrap();
        let button = &mut root.children[0];
        button.attributes.insert(Prop::Title, format!("12:00:{digits}"));
        if let Some(width) = width {
            button.computed_style.width = Dimension::Px(width);
        }
        button.children[0].attributes.insert(Prop::Content, digits.into());
        let dirty = HashSet::from([button.id, button.children[0].id]);
        let work = crate::frame_work::Scope::new(true);
        LayoutEngine::compute_incremental_for_stable_tree(
            &mut root, &mut state, &snapshot, &dirty, 200.0, 40.0, &mut cache, Some(&FixedWidth),
        );
        if width.is_none() {
            assert_eq!(work.snapshot()["layout_producer"], 0);
            assert!(state.changed_nodes.as_ref().unwrap().is_empty());
        } else {
            assert!(work.snapshot()["layout_producer"] > 0);
        }
        drop(work);
        let mut full = root.clone();
        LayoutEngine::compute_with_measurer(&mut full, 200.0, 40.0, Some(&FixedWidth));
        assert_layout_maps_eq(&keyed_layouts(&root), &keyed_layouts(&full));
    }
}

/// Write-back rounds exactly as Taffy's own pass would: relative locations,
/// and sizes at cumulative unrounded edges, including fractional padding.
#[test]
fn write_back_rounding_matches_taffy_rounding() {
    fn tree() -> WidgetNode {
        let mut root = keyed_node("root", "row", Dimension::Px(101.0), Dimension::Px(47.0));
        root.computed_style.direction = FlexDirection::Row;
        root.computed_style.padding = Edges {
            top: 0.5,
            right: 0.25,
            bottom: 0.5,
            left: 0.75,
        };
        for index in 0..3 {
            let mut column = keyed_node(
                &format!("c{index}"),
                "column",
                Dimension::Auto,
                Dimension::Auto,
            );
            column.computed_style.flex_grow = 1.0;
            column.computed_style.padding = Edges::all(0.3);
            for row in 0..3 {
                column.children.push(keyed_node(
                    &format!("c{index}/{row}"),
                    "box",
                    Dimension::Px(7.7),
                    Dimension::Px(10.35),
                ));
            }
            root.children.push(column);
        }
        root
    }
    fn absolute(
        node: &WidgetNode,
        tree: &TaffyTree<NodeId>,
        node_map: &HashMap<NodeId, TaffyNodeId>,
        parent: (f32, f32),
        out: &mut Vec<LayoutRect>,
    ) {
        let layout = tree.layout(node_map[&node.id]).unwrap();
        let rect = LayoutRect {
            x: parent.0 + layout.location.x,
            y: parent.1 + layout.location.y,
            width: layout.size.width,
            height: layout.size.height,
        };
        out.push(rect);
        for child in &node.children {
            absolute(child, tree, node_map, (rect.x, rect.y), out);
        }
    }
    fn collect(node: &WidgetNode, out: &mut Vec<LayoutRect>) {
        out.push(node.layout);
        node.children.iter().for_each(|child| collect(child, out));
    }

    let mut written = tree();
    LayoutEngine::compute(&mut written, 101.0, 47.0);
    let mut actual = Vec::new();
    collect(&written, &mut actual);

    let reference = tree();
    let mut rounded = TaffyTree::<NodeId>::new();
    let (mut node_map, mut text_nodes) = (HashMap::new(), HashMap::new());
    let root = build_taffy_tree(
        &reference,
        &mut rounded,
        &mut node_map,
        &mut text_nodes,
        &mut HashMap::new(),
        &mut TaffyLayoutReport::default(),
    )
    .unwrap();
    rounded
        .compute_layout(root, taffy_available_space(101.0, 47.0))
        .unwrap();
    let mut expected = Vec::new();
    absolute(&reference, &rounded, &node_map, (0.0, 0.0), &mut expected);
    assert_eq!(actual, expected);
    assert!(
        expected
            .iter()
            .any(|rect| rect.width.fract() == 0.0 && rect.width != 7.7),
        "fixture must exercise rounding"
    );
}

#[test]
#[ignore = "release-only full retained layout projection workload"]
fn full_layout_projection_profile() {
    use std::hint::black_box;
    use std::time::Instant;
    assert!(!cfg!(debug_assertions), "run with --release");
    let mut root = broad_retained_fixture(4, 5);
    root.computed_style.width = Dimension::Percent(100.0);
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 1200.0, 800.0, true, true, &mut cache, None,
    );
    for sample in 0..3 {
        let started = Instant::now();
        for turn in 0..500 {
            LayoutEngine::compute_incremental(
                black_box(&mut root),
                &mut state,
                1200.0 + (turn % 2) as f32,
                800.0,
                true,
                false,
                &mut cache,
                None,
            );
        }
        eprintln!(
            "full_layout_projection sample={sample} nodes={} iterations=500 ms={:.3}",
            state.node_map.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
    let scope = crate::frame_work::Scope::new(true);
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 1200.0, 800.0, true, false, &mut cache, None,
    );
    eprintln!("full_layout_projection visits={:?}", scope.snapshot());
}

#[test]
fn full_layout_write_records_projection_in_one_visit() {
    let mut root = broad_retained_fixture(3, 3);
    root.computed_style.width = Dimension::Percent(100.0);
    root.children[0].computed_style.width = Dimension::Fit;
    root.children[0].children[0].computed_style.position = Position::Absolute;
    root.children[0].children[0].computed_style.inset_left = Some(40.5);
    root.children[1].computed_style.overflow_x = Overflow::Hidden;
    root.children[1].children[0].computed_style.width = Dimension::Px(180.0);
    root.children[2].computed_style.display = Display::None;
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    for width in [200.0, 240.0, 190.0] {
        let mut reference = root.clone();
        LayoutEngine::compute(&mut reference, width, 100.0);
        let scope = crate::frame_work::Scope::new(true);
        LayoutEngine::compute_incremental(
            &mut root, &mut state, width, 100.0, true, false, &mut cache, None,
        );
        let visits = scope.snapshot();
        drop(scope);
        let nodes = state.node_map.len() as u64;
        assert_eq!(visits["layout_write"], nodes);
        assert_eq!(visits["layout_fit"], nodes);
        assert_eq!(visits["layout_extents"], nodes);
        assert_layout_maps_eq(&keyed_layouts(&root), &keyed_layouts(&reference));
    }
}

#[test]
fn producer_deltas_match_full_geometry_for_broad_layout_changes() {
    for count in [16, 1024] {
        for target in [0, count / 2, count - 1] {
            for mode in [
                "width",
                "height",
                "wrap",
                "grow",
                "shrink",
                "align",
                "fractional",
                "hidden",
                "padding",
                "nested",
            ] {
                let mut root =
                    keyed_node("root", "column", Dimension::Px(320.0), Dimension::Px(160.0));
                root.computed_style.align_items = AlignItems::Start;
                root.computed_style.direction = FlexDirection::Column;
                if matches!(mode, "wrap" | "grow" | "shrink") {
                    root.computed_style.direction = FlexDirection::Row;
                }
                if mode == "wrap" {
                    root.computed_style.flex_wrap = crate::style::FlexWrap::Wrap;
                }
                if mode == "align" {
                    root.computed_style.align_items = AlignItems::Center;
                }
                if mode == "fractional" {
                    root.computed_style.padding = Edges::all(0.35);
                }
                for index in 0..count {
                    let mut node = keyed_node(
                        &format!("root/{index}"),
                        "box",
                        Dimension::Px(10.25),
                        Dimension::Px(2.75),
                    );
                    node.computed_style.flex_shrink = if mode == "shrink" { 1.0 } else { 0.0 };
                    if mode == "grow" {
                        node.computed_style.flex_grow = 1.0;
                    }
                    if mode == "nested" && index == target {
                        node.computed_style.width = Dimension::Fit;
                        let mut absolute =
                            keyed_node("absolute", "box", Dimension::Px(40.5), Dimension::Px(9.25));
                        absolute.computed_style.position = Position::Absolute;
                        absolute.computed_style.inset_left = Some(5.75);
                        let mut fixed =
                            keyed_node("fixed", "box", Dimension::Px(4.5), Dimension::Px(5.25));
                        fixed.computed_style.position = Position::Fixed;
                        fixed.computed_style.inset_right = Some(3.25);
                        let mut promoted =
                            keyed_node("promoted", "box", Dimension::Px(70.5), Dimension::Px(8.75));
                        promoted.mark_promoted_popover();
                        node.children = vec![absolute, fixed, promoted].into();
                    }
                    root.children.push(node);
                }
                let mut state = PerSurfaceLayoutState::default();
                let mut cache = IntrinsicLayoutCache::default();
                LayoutEngine::compute_incremental(
                    &mut root, &mut state, 320.0, 160.0, true, true, &mut cache, None,
                );
                for turn in 0..4 {
                    let snapshot = crate::FrameSnapshot::complete(&root, turn, None).unwrap();
                    let before = keyed_layouts(&root);
                    let grown = turn % 2 == 0;
                    let id = if mode == "padding" {
                        root.computed_style.padding = Edges::all(if grown { 2.75 } else { 0.25 });
                        root.id
                    } else {
                        let node = &mut root.children[target];
                        match mode {
                            "height" => {
                                node.computed_style.height =
                                    Dimension::Px(if grown { 7.75 } else { 2.75 })
                            }
                            "grow" => node.computed_style.flex_grow = if grown { 3.0 } else { 1.0 },
                            "shrink" => {
                                node.computed_style.flex_shrink = if grown { 3.0 } else { 1.0 }
                            }
                            "hidden" => {
                                node.computed_style.display =
                                    if grown { Display::None } else { Display::Flex }
                            }
                            "nested" => {
                                node.computed_style.overflow_x = if grown {
                                    Overflow::Hidden
                                } else {
                                    Overflow::Visible
                                }
                            }
                            _ => {
                                node.computed_style.width =
                                    Dimension::Px(if grown { 29.75 } else { 10.25 })
                            }
                        }
                        node.id
                    };
                    let mut reference = root.clone();
                    LayoutEngine::compute(&mut reference, 320.0, 160.0);
                    let scope = crate::frame_work::Scope::new(true);
                    LayoutEngine::compute_incremental_for_stable_tree(
                        &mut root,
                        &mut state,
                        &snapshot,
                        &HashSet::from([id]),
                        320.0,
                        160.0,
                        &mut cache,
                        None,
                    );
                    let counts = scope.snapshot();
                    drop(scope);
                    assert_layout_maps_eq(&keyed_layouts(&root), &keyed_layouts(&reference));
                    let after = keyed_layouts(&root);
                    fn changed(
                        node: &WidgetNode,
                        before: &HashMap<String, LayoutRect>,
                        out: &mut HashSet<NodeId>,
                    ) {
                        if before[node.mesh_key().unwrap()] != node.layout {
                            out.insert(node.id);
                        }
                        for child in &node.children {
                            changed(child, before, out);
                        }
                    }
                    let mut expected = HashSet::new();
                    changed(&root, &before, &mut expected);
                    assert_eq!(
                        state.changed_nodes.as_ref().unwrap(),
                        &expected,
                        "{mode}/{count}/{target}/{turn}: {after:?}"
                    );
                    if mode == "width" {
                        assert!(counts["layout_write"] <= 2, "{counts:?}");
                        assert!(
                            counts["layout_producer_write"] >= count as u64,
                            "producer work must remain visible: {counts:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn missing_projection_history_keeps_full_write_back_fallback() {
    let mut root = broad_retained_fixture(4, 4);
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 320.0, 160.0, true, true, &mut cache, None,
    );
    let snapshot = crate::FrameSnapshot::complete(&root, 1, None).unwrap();
    let node = &mut root.children[1].children[2];
    node.computed_style.width = Dimension::Px(70.5);
    let id = node.id;
    state.projection.remove(&id);
    LayoutEngine::compute_incremental_for_stable_tree(
        &mut root,
        &mut state,
        &snapshot,
        &HashSet::from([id]),
        320.0,
        160.0,
        &mut cache,
        None,
    );
    let mut reference = root.clone();
    LayoutEngine::compute(&mut reference, 320.0, 160.0);
    assert_layout_maps_eq(&keyed_layouts(&root), &keyed_layouts(&reference));
    assert!(state.changed_nodes.is_none());
}

#[test]
fn structural_layout_preserves_nodes_that_gain_keys() {
    let mut root = make_node("row", Dimension::Px(100.0), Dimension::Px(20.0));
    root.children.push(make_node("a", Dimension::Px(40.0), Dimension::Px(20.0)));
    let mut state = PerSurfaceLayoutState::default();
    let mut cache = IntrinsicLayoutCache::default();
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 100.0, 20.0, false, false, &mut cache, None,
    );
    root.set_mesh_key("root");
    root.children[0].set_mesh_key("child");
    LayoutEngine::compute_incremental(
        &mut root, &mut state, 100.0, 20.0, false, true, &mut cache, None,
    );
    assert!(state.valid);
    assert_eq!(root.children[0].layout.width, 40.0);
    assert!(state.tree.style(state.node_map[&root.id]).is_ok());
    assert!(state.tree.style(state.node_map[&root.children[0].id]).is_ok());
}

#[test]
fn wrapped_layout_keeps_row_and_column_gaps_independent() {
    let mut root = make_node("row", Dimension::Px(100.0), Dimension::Px(100.0));
    root.computed_style.direction = FlexDirection::Row;
    root.computed_style.flex_wrap = crate::style::FlexWrap::Wrap;
    root.computed_style.align_content = crate::style::AlignContent::Start;
    root.computed_style.row_gap = Some(7.0);
    root.computed_style.column_gap = Some(11.0);
    for _ in 0..3 {
        root.children.push(make_node("box", Dimension::Px(40.0), Dimension::Px(20.0)));
    }
    LayoutEngine::compute(&mut root, 100.0, 100.0);
    assert_eq!(root.children[1].layout.x, 51.0);
    assert_eq!(root.children[2].layout.y, 27.0);
}

#[test]
fn percentage_insets_resolve_against_the_containing_block() {
    use mesh_core_component::parser::parse_component;

    let source = r#"
<template><box /></template>
<style>
.centered { left: 50%; top: 25%; }
.inset { inset: 10% 20px; }
</style>
"#;
    let rules = parse_component(source).unwrap().style.unwrap().rules;
    let theme = mesh_core_theme::default_theme();
    let resolver = crate::style::StyleResolver::new(&theme);
    let style = |class: &str| {
        resolver.resolve_node_style(
            &rules,
            "box",
            &[class.to_owned()],
            None,
            crate::style::StyleContext::default(),
            crate::tree::NodeState::default(),
        )
    };

    let mut root = make_node("container", Dimension::Px(400.0), Dimension::Px(200.0));
    root.computed_style.padding = Edges::all(10.0);
    let mut centered = make_node("centered", Dimension::Px(40.0), Dimension::Px(20.0));
    let resolved = style("centered");
    centered.computed_style.position = Position::Absolute;
    centered.computed_style.inset_left = resolved.inset_left;
    centered.computed_style.inset_top = resolved.inset_top;
    centered.computed_style.inset_percent = resolved.inset_percent;
    let mut inset = make_node("inset", Dimension::Auto, Dimension::Auto);
    let resolved = style("inset");
    inset.computed_style.position = Position::Absolute;
    inset.computed_style.inset_top = resolved.inset_top;
    inset.computed_style.inset_right = resolved.inset_right;
    inset.computed_style.inset_bottom = resolved.inset_bottom;
    inset.computed_style.inset_left = resolved.inset_left;
    inset.computed_style.inset_percent = resolved.inset_percent;
    root.children = vec![centered, inset].into();

    LayoutEngine::compute(&mut root, 400.0, 200.0);

    // Sizes are border-box, so the containing padding box is 400x200.
    assert_eq!(root.children[0].layout.x, 200.0);
    assert_eq!(root.children[0].layout.y, 50.0);
    assert_eq!(root.children[1].layout.x, 20.0);
    assert_eq!(root.children[1].layout.y, 20.0);
    assert_eq!(root.children[1].layout.width, 360.0);
    assert_eq!(root.children[1].layout.height, 160.0);
}

/// Wraps at character granularity: 8px per character, 16px per line.
struct WrappingMeasurer;

impl TextMeasurer for WrappingMeasurer {
    fn measure_text(&self, context: &TextMeasureContext<'_>) -> (f32, f32) {
        let natural = context.text.chars().count() as f32 * 8.0;
        match context.max_width {
            Some(max) if context.white_space != WhiteSpace::Nowrap && natural > max => {
                let per_line = (max / 8.0).floor().max(1.0);
                let lines = (context.text.chars().count() as f32 / per_line).ceil();
                let lines = context
                    .max_lines
                    .map_or(lines, |limit| lines.min(limit as f32));
                (per_line * 8.0, lines * 16.0)
            }
            _ => (natural, 16.0),
        }
    }
}

fn wrapping_label(max_width: f32) -> WidgetNode {
    let mut text = make_node("text", Dimension::Auto, Dimension::Auto);
    text.computed_style.max_width = Dimension::Px(max_width);
    // 20 characters: 160px natural, two 80px lines.
    text.attributes
        .insert(Prop::Content, "Bluetooth Adapters!!".into());
    text
}

#[test]
fn auto_height_text_wrapped_by_max_width_in_a_centered_column_is_two_lines_tall() {
    let mut slot = make_node("column", Dimension::Px(80.0), Dimension::Auto);
    slot.computed_style.direction = FlexDirection::Column;
    slot.computed_style.align_items = AlignItems::Center;
    slot.children = vec![wrapping_label(80.0)].into();
    let mut root = make_node("column", Dimension::Px(400.0), Dimension::Px(400.0));
    root.computed_style.direction = FlexDirection::Column;
    root.computed_style.align_items = AlignItems::Start;
    root.children = vec![slot].into();

    LayoutEngine::compute_with_measurer(&mut root, 400.0, 400.0, Some(&WrappingMeasurer));

    let label = &root.children[0].children[0];
    assert_eq!(label.layout.width, 80.0);
    assert_eq!(label.layout.height, 32.0);
    assert_eq!(root.children[0].layout.height, 32.0);
}

#[test]
fn auto_height_text_wrapped_by_max_width_in_a_row_is_two_lines_tall() {
    let mut root = make_node("row", Dimension::Px(400.0), Dimension::Px(400.0));
    root.computed_style.direction = FlexDirection::Row;
    root.computed_style.align_items = AlignItems::Start;
    root.children = vec![wrapping_label(80.0)].into();

    LayoutEngine::compute_with_measurer(&mut root, 400.0, 400.0, Some(&WrappingMeasurer));

    let label = &root.children[0];
    assert_eq!(label.layout.width, 80.0);
    assert_eq!(label.layout.height, 32.0);
}

#[test]
fn auto_height_text_wrapped_by_max_width_in_a_fit_content_column_is_two_lines_tall() {
    let mut root = make_node("column", Dimension::Content, Dimension::Content);
    root.computed_style.direction = FlexDirection::Column;
    root.computed_style.align_items = AlignItems::Center;
    root.children = vec![wrapping_label(80.0)].into();

    LayoutEngine::compute_with_measurer(&mut root, 400.0, 400.0, Some(&WrappingMeasurer));

    let label = &root.children[0];
    assert_eq!(label.layout.width, 80.0);
    assert_eq!(label.layout.height, 32.0);
}

#[test]
fn auto_height_text_wrapped_by_max_width_in_a_content_sized_dock_is_two_lines_tall() {
    let mut slot = make_node("column", Dimension::Px(80.0), Dimension::Auto);
    slot.computed_style.direction = FlexDirection::Column;
    slot.computed_style.align_items = AlignItems::Center;
    slot.computed_style.gap = 8.0;
    let button = make_node("button", Dimension::Px(62.0), Dimension::Px(62.0));
    let mut label = wrapping_label(80.0);
    label.computed_style.overflow_x = crate::style::Overflow::Hidden;
    label.computed_style.overflow_y = crate::style::Overflow::Hidden;
    slot.children = vec![button, label].into();
    let mut dock = make_node("row", Dimension::Auto, Dimension::Auto);
    dock.computed_style.direction = FlexDirection::Row;
    dock.children = vec![slot].into();
    let mut area = make_node("row", Dimension::Auto, Dimension::Auto);
    area.computed_style.direction = FlexDirection::Row;
    area.children = vec![dock].into();
    let mut lock = make_node("column", Dimension::Auto, Dimension::Auto);
    lock.computed_style.direction = FlexDirection::Column;
    lock.children = vec![area].into();
    let mut root = make_node("box", Dimension::Px(400.0), Dimension::Px(400.0));
    root.children = vec![lock].into();

    LayoutEngine::compute_with_measurer(&mut root, 400.0, 400.0, Some(&WrappingMeasurer));

    let slot = &root.children[0].children[0].children[0].children[0];
    assert_eq!(slot.children[1].layout.width, 80.0);
    assert_eq!(slot.children[1].layout.height, 32.0);
    assert_eq!(slot.layout.height, 62.0 + 8.0 + 32.0);
}

#[test]
fn line_clamp_limits_the_measured_height_of_wrapped_text() {
    let mut root = make_node("row", Dimension::Px(400.0), Dimension::Px(400.0));
    root.computed_style.direction = FlexDirection::Row;
    root.computed_style.align_items = AlignItems::Start;
    let mut label = wrapping_label(80.0);
    // 40 characters: four 80px lines, clamped to two.
    label.attributes.insert(
        Prop::Content,
        "Bluetooth Adapters and a long tail text.".into(),
    );
    label.computed_style.line_clamp = Some(2);
    root.children = vec![label].into();

    LayoutEngine::compute_with_measurer(&mut root, 400.0, 400.0, Some(&WrappingMeasurer));

    assert_eq!(root.children[0].layout.width, 80.0);
    assert_eq!(root.children[0].layout.height, 32.0);
}

#[test]
fn ellipsis_without_a_line_clamp_measures_one_line() {
    let mut root = make_node("row", Dimension::Px(400.0), Dimension::Px(400.0));
    root.computed_style.direction = FlexDirection::Row;
    root.computed_style.align_items = AlignItems::Start;
    let mut label = wrapping_label(80.0);
    label.computed_style.text_overflow = crate::style::TextOverflow::Ellipsis;
    root.children = vec![label].into();

    LayoutEngine::compute_with_measurer(&mut root, 400.0, 400.0, Some(&WrappingMeasurer));

    assert_eq!(root.children[0].layout.width, 80.0);
    assert_eq!(root.children[0].layout.height, 16.0);
}

/// A row holding two embedded components: a local one (a default `box`
/// wrapper) and an imported one (a `surface` wrapper styled as the compiler
/// styles embedded roots). Each root is a 100px-high column with a 30px leaf.
fn component_row(grow: f32) -> WidgetNode {
    fn component(key: &str, wrapper_tag: &str, grow: f32) -> WidgetNode {
        let mut wrapper = keyed_node(key, wrapper_tag, Dimension::Auto, Dimension::Auto);
        if wrapper_tag == "surface" {
            wrapper.computed_style.direction = FlexDirection::Column;
            wrapper.computed_style.align_self = AlignSelf::Stretch;
            wrapper.computed_style.justify_content = JustifyContent::Center;
        }
        wrapper.mark_component_wrapper();
        let mut root = keyed_node(
            &format!("{key}/root"),
            "column",
            Dimension::Auto,
            Dimension::Px(100.0),
        );
        root.computed_style.direction = FlexDirection::Column;
        root.computed_style.flex_grow = grow;
        root.children = vec![keyed_node(
            &format!("{key}/root/leaf"),
            "box",
            Dimension::Px(30.0),
            Dimension::Px(20.0),
        )]
        .into();
        wrapper.children = vec![root].into();
        wrapper
    }

    let mut row = keyed_node("row", "row", Dimension::Px(500.0), Dimension::Px(200.0));
    row.computed_style.direction = FlexDirection::Row;
    row.children = vec![
        component("row/local", "box", grow),
        component("row/import", "surface", grow),
    ]
    .into();
    row
}

#[test]
fn component_root_flex_grow_splits_the_parent_row() {
    let mut row = component_row(1.0);
    LayoutEngine::compute(&mut row, 500.0, 200.0);

    for wrapper in row.children.iter() {
        let root = &wrapper.children[0];
        assert_eq!(
            (wrapper.layout.width, wrapper.layout.height),
            (250.0, 100.0)
        );
        assert_eq!(
            (
                root.layout.x,
                root.layout.y,
                root.layout.width,
                root.layout.height
            ),
            (wrapper.layout.x, wrapper.layout.y, 250.0, 100.0)
        );
    }
    assert_eq!(row.children[1].layout.x, 250.0);
}

#[test]
fn component_root_without_item_properties_keeps_its_content_size() {
    let mut row = component_row(0.0);
    LayoutEngine::compute(&mut row, 500.0, 200.0);

    for wrapper in row.children.iter() {
        assert_eq!(wrapper.layout.width, 30.0);
        assert_eq!(wrapper.children[0].layout.width, 30.0);
        assert_eq!(wrapper.children[0].layout.height, 100.0);
    }
}

#[test]
fn component_root_percent_size_and_margin_resolve_against_the_parent() {
    let mut column = keyed_node(
        "column",
        "column",
        Dimension::Px(400.0),
        Dimension::Px(300.0),
    );
    column.computed_style.direction = FlexDirection::Column;
    column.computed_style.align_items = AlignItems::Start;
    let mut wrapper = keyed_node("column/wrapper", "box", Dimension::Auto, Dimension::Auto);
    wrapper.mark_component_wrapper();
    let mut root = keyed_node(
        "column/wrapper/root",
        "box",
        Dimension::Percent(50.0),
        Dimension::Percent(100.0),
    );
    root.computed_style.margin = Edges {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: 10.0,
    };
    wrapper.children = vec![root].into();
    column.children = vec![wrapper].into();

    LayoutEngine::compute(&mut column, 400.0, 300.0);

    let wrapper = &column.children[0];
    let root = &wrapper.children[0];
    assert_eq!(
        (
            wrapper.layout.x,
            wrapper.layout.width,
            wrapper.layout.height
        ),
        (10.0, 200.0, 300.0)
    );
    assert_eq!(
        (root.layout.x, root.layout.width, root.layout.height),
        (10.0, 200.0, 300.0)
    );
}

#[test]
fn nested_component_roots_hoist_through_every_wrapper() {
    let mut row = keyed_node("row", "row", Dimension::Px(300.0), Dimension::Px(50.0));
    row.computed_style.direction = FlexDirection::Row;
    let mut outer = keyed_node("row/outer", "box", Dimension::Auto, Dimension::Auto);
    outer.mark_component_wrapper();
    let mut inner = keyed_node("row/outer/inner", "box", Dimension::Auto, Dimension::Auto);
    inner.mark_component_wrapper();
    let mut root = keyed_node(
        "row/outer/inner/root",
        "box",
        Dimension::Auto,
        Dimension::Auto,
    );
    root.computed_style.flex_grow = 1.0;
    inner.children = vec![root].into();
    outer.children = vec![inner].into();
    row.children = vec![
        outer,
        keyed_node(
            "row/fixed",
            "box",
            Dimension::Px(100.0),
            Dimension::Px(10.0),
        ),
    ]
    .into();

    LayoutEngine::compute(&mut row, 300.0, 50.0);

    let outer = &row.children[0];
    assert_eq!(outer.layout.width, 200.0);
    assert_eq!(outer.children[0].children[0].layout.width, 200.0);
    assert_eq!(row.children[1].layout.x, 200.0);
}

#[test]
fn component_wrapper_with_several_roots_keeps_its_own_style() {
    let mut row = keyed_node("row", "row", Dimension::Px(300.0), Dimension::Px(50.0));
    row.computed_style.direction = FlexDirection::Row;
    let mut wrapper = keyed_node("row/wrapper", "box", Dimension::Auto, Dimension::Auto);
    wrapper.mark_component_wrapper();
    let mut first = keyed_node(
        "row/wrapper/a",
        "box",
        Dimension::Px(20.0),
        Dimension::Px(10.0),
    );
    first.computed_style.flex_grow = 1.0;
    wrapper.children = vec![
        first,
        keyed_node(
            "row/wrapper/b",
            "box",
            Dimension::Px(20.0),
            Dimension::Px(10.0),
        ),
    ]
    .into();
    row.children = vec![wrapper].into();

    LayoutEngine::compute(&mut row, 300.0, 50.0);

    assert_eq!(row.children[0].layout.width, 40.0);
}

/// A padded 300x200 column: a 40px bar, then a component whose root is a
/// 60x30 box at `position` with the given left/top insets, then another bar.
fn column_with_positioned_component(position: Position, left: f32, top: f32) -> WidgetNode {
    let bar = |key| keyed_node(key, "box", Dimension::Percent(100.0), Dimension::Px(40.0));
    let mut column = keyed_node("column", "column", Dimension::Px(300.0), Dimension::Px(200.0));
    column.computed_style.direction = FlexDirection::Column;
    column.computed_style.gap = 8.0;
    column.computed_style.padding = Edges::all(10.0);
    let mut wrapper = keyed_node("column/wrapper", "box", Dimension::Auto, Dimension::Auto);
    wrapper.mark_component_wrapper();
    let mut root = keyed_node("column/wrapper/root", "box", Dimension::Px(60.0), Dimension::Px(30.0));
    root.computed_style.position = position;
    root.computed_style.inset_left = Some(left);
    root.computed_style.inset_top = Some(top);
    wrapper.children = vec![root].into();
    column.children = vec![bar("column/a"), wrapper, bar("column/b")].into();
    column
}

fn rect(node: &WidgetNode) -> (f32, f32, f32, f32) {
    (node.layout.x, node.layout.y, node.layout.width, node.layout.height)
}

#[test]
fn an_out_of_flow_component_root_is_placed_in_the_parent_and_takes_no_flow_space() {
    for position in [Position::Absolute, Position::Fixed] {
        let mut column = column_with_positioned_component(position, 5.0, 7.0);
        LayoutEngine::compute(&mut column, 300.0, 200.0);

        assert_eq!(rect(&column.children[1].children[0]), (5.0, 7.0, 60.0, 30.0));
        // One 8px gap between the bars, not two.
        assert_eq!(column.children[2].layout.y, 58.0);
    }
}

#[test]
fn an_absolute_component_root_stretches_between_insets_and_sizes_in_percent_of_the_parent() {
    let mut column = column_with_positioned_component(Position::Absolute, 20.0, 0.0);
    let root = &mut column.children[1].children[0];
    root.computed_style.inset_right = Some(30.0);
    root.computed_style.inset_top = None;
    root.computed_style.inset_bottom = Some(0.0);
    root.computed_style.width = Dimension::Auto;
    root.computed_style.height = Dimension::Percent(50.0);
    root.computed_style.margin.bottom = 4.0;
    LayoutEngine::compute(&mut column, 300.0, 200.0);

    assert_eq!(rect(&column.children[1].children[0]), (20.0, 96.0, 250.0, 100.0));
}

#[test]
fn an_absolute_root_is_placed_through_nested_component_wrappers() {
    let mut column = column_with_positioned_component(Position::Absolute, 5.0, 7.0);
    let inner = column.children[1].clone();
    let mut outer = keyed_node("column/outer", "box", Dimension::Auto, Dimension::Auto);
    outer.mark_component_wrapper();
    outer.children = vec![inner].into();
    column.children[1] = outer;
    LayoutEngine::compute(&mut column, 300.0, 200.0);

    let root = &column.children[1].children[0].children[0];
    assert_eq!(rect(root), (5.0, 7.0, 60.0, 30.0));
}

#[test]
fn retained_layout_moves_an_absolute_component_root_changed_alone() {
    // Static to absolute, a new offset, then back into flow.
    let steps = [
        (Position::Absolute, 5.0, 7.0),
        (Position::Absolute, 90.0, 70.0),
        (Position::Static, 90.0, 70.0),
    ];
    for snapshots in [true, false] {
        let mut retained = column_with_positioned_component(Position::Static, 5.0, 7.0);
        let mut state = PerSurfaceLayoutState::default();
        let mut cache = IntrinsicLayoutCache::default();
        LayoutEngine::compute_incremental(
            &mut retained, &mut state, 300.0, 200.0, false, false, &mut cache, None,
        );
        for (position, left, top) in steps {
            let root = &mut retained.children[1].children[0];
            root.computed_style.position = position;
            root.computed_style.inset_left = Some(left);
            root.computed_style.inset_top = Some(top);
            let changed = vec![root.clone()];
            let ids = HashSet::from([root.id]);
            if snapshots {
                LayoutEngine::compute_incremental_with_dirty_node_snapshots(
                    &mut retained, &mut state, 300.0, 200.0, true, false, Some(&changed),
                    &mut cache, None,
                );
            } else {
                LayoutEngine::compute_incremental_with_dirty_nodes(
                    &mut retained, &mut state, 300.0, 200.0, true, false, Some(&ids), &mut cache,
                    None,
                );
            }
            let mut fresh = column_with_positioned_component(position, left, top);
            LayoutEngine::compute(&mut fresh, 300.0, 200.0);
            assert_layout_maps_eq(&keyed_layouts(&retained), &keyed_layouts(&fresh));
        }
    }
}

#[test]
fn retained_layout_rehoists_a_component_root_changed_alone() {
    for snapshots in [true, false] {
        let mut retained = component_row(0.0);
        let mut state = PerSurfaceLayoutState::default();
        let mut cache = IntrinsicLayoutCache::default();
        LayoutEngine::compute_incremental(
            &mut retained,
            &mut state,
            500.0,
            200.0,
            false,
            false,
            &mut cache,
            None,
        );
        assert_eq!(retained.children[0].layout.width, 30.0);

        let mut changed = Vec::new();
        for wrapper in retained.children.iter_mut() {
            let root = &mut wrapper.children[0];
            root.computed_style.flex_grow = 1.0;
            changed.push(root.clone());
        }
        let ids = changed.iter().map(|node| node.id).collect::<HashSet<_>>();
        if snapshots {
            LayoutEngine::compute_incremental_with_dirty_node_snapshots(
                &mut retained,
                &mut state,
                500.0,
                200.0,
                true,
                false,
                Some(&changed),
                &mut cache,
                None,
            );
        } else {
            LayoutEngine::compute_incremental_with_dirty_nodes(
                &mut retained,
                &mut state,
                500.0,
                200.0,
                true,
                false,
                Some(&ids),
                &mut cache,
                None,
            );
        }
        let mut fresh = retained.clone();
        LayoutEngine::compute(&mut fresh, 500.0, 200.0);

        assert_eq!(
            retained.children[0].layout.width, 250.0,
            "snapshots: {snapshots}"
        );
        assert_layout_maps_eq(&keyed_layouts(&retained), &keyed_layouts(&fresh));
    }
}

#[test]
fn even_spacing_distributes_free_space_at_both_ends_of_each_axis() {
    use crate::style::{AlignContent, FlexWrap, JustifyContent};
    let mut root = make_node("row", Dimension::Px(100.0), Dimension::Px(100.0));
    root.computed_style.direction = FlexDirection::Row;
    root.computed_style.flex_wrap = FlexWrap::Wrap;
    root.computed_style.align_content = AlignContent::SpaceEvenly;
    root.computed_style.justify_content = JustifyContent::SpaceEvenly;
    root.children = vec![
        make_node("a", Dimension::Px(60.0), Dimension::Px(20.0)),
        make_node("b", Dimension::Px(60.0), Dimension::Px(20.0)),
    ]
    .into();
    LayoutEngine::compute(&mut root, 100.0, 100.0);
    assert_eq!(
        (root.children[0].layout.x, root.children[0].layout.y),
        (20.0, 20.0)
    );
    assert_eq!(
        (root.children[1].layout.x, root.children[1].layout.y),
        (20.0, 60.0)
    );
}

#[test]
fn scrollbar_gutter_reserves_theme_and_css_gutter_on_scrollable_axes() {
    use crate::style::{Overflow, ScrollbarGutter, StyleContext, StyleResolver};
    use mesh_core_component::style::{Declaration, Selector, StyleRule, StyleValue};
    use mesh_core_theme::parse_theme_css;

    let mut theme = mesh_core_theme::default_theme();
    let xp_overlay =
        parse_theme_css("xp-gutter", "XP Gutter", ":root { --scrollbar-thickness: 16px; --scrollbar-gutter: stable; }")
            .unwrap();
    for (k, v) in xp_overlay.tokens() {
        theme.tokens_mut().insert(k.clone(), v.clone());
    }
    let resolver = StyleResolver::new(&theme);

    // Theme `--scrollbar-gutter: stable` + `--scrollbar-thickness: 16px` reserves 4 + 16 = 20px on the right.
    let mut scroll = make_node("scroll", Dimension::Px(200.0), Dimension::Px(100.0));
    scroll.computed_style = resolver.resolve_node_style(
        &[],
        "scroll",
        &[],
        None,
        StyleContext::default(),
        crate::tree::NodeState::default(),
    );
    scroll.computed_style.width = Dimension::Px(200.0);
    scroll.computed_style.height = Dimension::Px(100.0);
    assert_eq!(scroll.computed_style.scrollbar_gutter, ScrollbarGutter::Stable);
    scroll.children = vec![make_node("row", Dimension::Percent(100.0), Dimension::Px(30.0))].into();
    LayoutEngine::compute(&mut scroll, 200.0, 100.0);
    assert_eq!((scroll.children[0].layout.x, scroll.children[0].layout.width), (0.0, 180.0));

    // Intrinsic / auto-sized scroll container automatically widens by 20px to make room for the scrollbar.
    let mut fitted = scroll.clone();
    fitted.computed_style.width = Dimension::Auto;
    fitted.children = vec![make_node("item", Dimension::Px(100.0), Dimension::Px(30.0))].into();
    let mut host = make_node("row", Dimension::Px(400.0), Dimension::Px(100.0));
    host.computed_style.direction = FlexDirection::Row;
    host.computed_style.align_items = AlignItems::Start;
    host.children = vec![fitted].into();
    LayoutEngine::compute(&mut host, 400.0, 100.0);
    assert_eq!(host.children[0].layout.width, 120.0);
    assert_eq!(host.children[0].children[0].layout.width, 100.0);

    // `scrollbar-gutter: stable both-edges` reserves 20px symmetrically on both sides.
    let both_rules = vec![StyleRule {
        selector: Selector::Class("sym".into()),
        declarations: vec![Declaration {
            property: "scrollbar-gutter".into(),
            value: StyleValue::Literal("stable both-edges".into()),
        }],
        container_query: None,
        context: None,
    }];
    let mut sym = make_node("scroll", Dimension::Px(200.0), Dimension::Px(100.0));
    sym.computed_style = resolver.resolve_node_style(
        &both_rules,
        "scroll",
        &["sym".into()],
        None,
        StyleContext::default(),
        crate::tree::NodeState::default(),
    );
    sym.computed_style.width = Dimension::Px(200.0);
    sym.computed_style.height = Dimension::Px(100.0);
    sym.children = vec![make_node("row", Dimension::Percent(100.0), Dimension::Px(30.0))].into();
    LayoutEngine::compute(&mut sym, 200.0, 100.0);
    assert_eq!((sym.children[0].layout.x, sym.children[0].layout.width), (20.0, 160.0));

    // Explicit `scrollbar-gutter: auto` opts back into 0px overlay even when the theme sets `stable`.
    let overlay_rules = vec![StyleRule {
        selector: Selector::Class("overlay".into()),
        declarations: vec![Declaration {
            property: "scrollbar-gutter".into(),
            value: StyleValue::Literal("auto".into()),
        }],
        container_query: None,
        context: None,
    }];
    let mut overlay = make_node("scroll", Dimension::Px(200.0), Dimension::Px(100.0));
    overlay.computed_style = resolver.resolve_node_style(
        &overlay_rules,
        "scroll",
        &["overlay".into()],
        None,
        StyleContext::default(),
        crate::tree::NodeState::default(),
    );
    overlay.computed_style.width = Dimension::Px(200.0);
    overlay.computed_style.height = Dimension::Px(100.0);
    overlay.children = vec![make_node("row", Dimension::Percent(100.0), Dimension::Px(30.0))].into();
    LayoutEngine::compute(&mut overlay, 200.0, 100.0);
    assert_eq!((overlay.children[0].layout.x, overlay.children[0].layout.width), (0.0, 200.0));

    // Non-scrollable `overflow: hidden` never reserves a scrollbar gutter.
    overlay.computed_style.scrollbar_gutter = ScrollbarGutter::Stable;
    overlay.computed_style.overflow_y = Overflow::Hidden;
    LayoutEngine::compute(&mut overlay, 200.0, 100.0);
    assert_eq!(overlay.children[0].layout.width, 200.0);
}
