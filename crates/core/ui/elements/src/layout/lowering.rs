use super::*;
use crate::Prop;

#[derive(Clone)]
pub(super) struct TextMeasureProbe {
    pub(super) max_width: Option<f32>,
    pub(super) known_dimensions: TaffySize<Option<f32>>,
    pub(super) size: (f32, f32),
}

#[derive(Clone)]
pub(super) struct TextMeasureData {
    pub(super) probes: std::cell::RefCell<Option<Vec<TextMeasureProbe>>>,
    pub(super) content: Arc<str>,
    pub(super) font_family: Arc<str>,
    pub(super) font_size: f32,
    pub(super) font_weight: u16,
    pub(super) font_style: crate::FontStyle,
    pub(super) letter_spacing: f32,
    pub(super) line_height: f32,
    pub(super) text_direction: crate::TextDirection,
    pub(super) white_space: crate::WhiteSpace,
    pub(super) text_overflow: crate::TextOverflow,
    pub(super) max_lines: Option<u32>,
    pub(super) language: Arc<str>,
    pub(super) shaping_features: Arc<str>,
}

impl TextMeasureData {
    pub(super) fn from_node(node: &WidgetNode) -> Self {
        Self {
            probes: std::cell::RefCell::new(Some(Vec::new())),
            content: node
                .attributes
                .get(Prop::Content)
                .map(|content| Arc::<str>::from(node.shaped_text(content).as_ref()))
                .unwrap_or_default(),
            font_family: node.computed_style.font_family.clone(),
            font_size: node.computed_style.used_font_size(),
            font_weight: node.computed_style.font_weight,
            font_style: node.computed_style.font_style,
            letter_spacing: node.computed_style.letter_spacing,
            line_height: node.computed_style.used_line_height(),
            text_direction: node.computed_style.text_direction,
            white_space: node.computed_style.white_space,
            text_overflow: node.computed_style.text_overflow,
            max_lines: node.computed_style.text_line_limit(),
            language: node
                .attributes
                .get(Prop::Lang)
                .map(|value| Arc::<str>::from(value.as_str()))
                .unwrap_or_default(),
            shaping_features: Arc::from(node.shaping_features()),
        }
    }

    pub(super) fn measure_key(
        &self,
        max_width: Option<f32>,
        revisions: TextMeasureRevisions,
    ) -> super::TextMeasureKey {
        super::TextMeasureKey {
            content: self.content.clone(),
            font_family: self.font_family.clone(),
            font_size: self.font_size.to_bits(),
            font_weight: self.font_weight,
            font_style: self.font_style,
            letter_spacing: self.letter_spacing.to_bits(),
            line_height: self.line_height.to_bits(),
            text_direction: self.text_direction,
            white_space: self.white_space,
            max_lines: self.max_lines,
            language: self.language.clone(),
            shaping_features: self.shaping_features.clone(),
            max_width: max_width.map(f32::to_bits),
            resource_revision: revisions.resource_revision,
            measurer_revision: revisions.measurer_revision,
        }
    }

    pub(super) fn context<'a>(
        &'a self,
        max_width: Option<f32>,
        revisions: TextMeasureRevisions,
    ) -> TextMeasureContext<'a> {
        TextMeasureContext {
            text: &self.content,
            font_family: &self.font_family,
            font_size: self.font_size,
            font_weight: self.font_weight,
            font_style: self.font_style,
            letter_spacing: self.letter_spacing,
            line_height: self.line_height,
            text_direction: self.text_direction,
            white_space: self.white_space,
            max_lines: self.max_lines,
            language: &self.language,
            shaping_features: &self.shaping_features,
            max_width,
            revisions,
        }
    }
}

pub(super) fn taffy_dimension(dimension: Dimension) -> taffy_style::Dimension {
    match dimension {
        Dimension::Auto => taffy_style::Dimension::auto(),
        Dimension::Px(value) => taffy_style::Dimension::length(value),
        Dimension::Percent(value) => taffy_style::Dimension::percent(value / 100.0),
        Dimension::Content => taffy_style::Dimension::auto(),
        Dimension::Fit => taffy_style::Dimension::auto(),
    }
}

pub(super) fn taffy_inset(
    length: Option<f32>,
    percent: Option<f32>,
) -> taffy_style::LengthPercentageAuto {
    match (percent, length) {
        (Some(percent), _) => taffy_style::LengthPercentageAuto::percent(percent / 100.0),
        (None, Some(length)) => taffy_style::LengthPercentageAuto::length(length),
        (None, None) => taffy_style::LengthPercentageAuto::auto(),
    }
}

pub(super) fn taffy_length(value: f32) -> taffy_style::LengthPercentage {
    taffy_style::LengthPercentage::length(value)
}

/// The least border-box height of an `input` with `height: auto`. An input
/// has no children to size it, so its content box holds at least one line
/// of its text, at the height the text engine gives a line.
fn input_line_min_height(node: &WidgetNode) -> Option<f32> {
    let style = &node.computed_style;
    if node.tag != "input" || !matches!(style.height, Dimension::Auto) {
        return None;
    }
    let line = style.used_font_size().max(1.0) * style.used_line_height().max(1.0);
    let line_box = line
        + style.padding.top
        + style.padding.bottom
        + style.border_width.top
        + style.border_width.bottom;
    match style.min_height {
        Dimension::Auto => Some(line_box),
        Dimension::Px(min) => Some(min.max(line_box)),
        _ => None,
    }
}

/// Whether `node` wraps one embedded component whose sole root lays out as
/// the flex item its parent sees (spec 03 §2.2). A promoted popover wrapper
/// is out of flow and keeps its own style.
pub(super) fn proxies_component_root(node: &WidgetNode) -> bool {
    node.is_component_wrapper() && node.children.len() == 1 && !node.is_promoted_popover()
}

/// The Taffy style `node` lays out with: its own, then for a component root
/// the fill of its wrapper.
pub(super) fn taffy_style_for_node(
    node: &WidgetNode,
    in_component_wrapper: bool,
    report: &mut TaffyLayoutReport,
) -> taffy_style::Style {
    let mut style = item_taffy_style(node, report);
    if in_component_wrapper {
        fill_component_wrapper(&mut style);
    }
    style
}

/// `node`'s style as a flex item of its parent. A component wrapper takes its
/// root's item properties, recursively when that root is itself a wrapper.
pub(super) fn item_taffy_style(
    node: &WidgetNode,
    report: &mut TaffyLayoutReport,
) -> taffy_style::Style {
    let mut style = own_taffy_style(node, report);
    if proxies_component_root(node) {
        let root = item_taffy_style(&node.children[0], &mut TaffyLayoutReport::default());
        hoist_component_root(&mut style, &root);
    }
    style
}

/// Give a component wrapper the outer box of its root: the root's size
/// constraints, margins and flex-item properties resolve against the
/// wrapper's parent, as they would if the root were that parent's child. An
/// out-of-flow root takes its wrapper out of flow with it, placed by the
/// root's insets; a relative root keeps its insets, which only offset it.
pub(super) fn hoist_component_root(wrapper: &mut taffy_style::Style, root: &taffy_style::Style) {
    if root.position == taffy_style::Position::Absolute {
        wrapper.position = root.position;
        wrapper.inset = root.inset;
    }
    if root.display == taffy_style::Display::None {
        wrapper.display = taffy_style::Display::None;
    }
    // A clipping root has a zero automatic minimum size; the wrapper keeps
    // that without reserving a scrollbar gutter twice.
    let clips = |overflow| match overflow {
        taffy_style::Overflow::Visible => taffy_style::Overflow::Visible,
        _ => taffy_style::Overflow::Hidden,
    };
    wrapper.overflow = TaffyPoint {
        x: clips(root.overflow.x),
        y: clips(root.overflow.y),
    };
    wrapper.size = root.size;
    wrapper.min_size = root.min_size;
    wrapper.max_size = root.max_size;
    wrapper.margin = root.margin;
    wrapper.aspect_ratio = root.aspect_ratio;
    wrapper.flex_grow = root.flex_grow;
    wrapper.flex_shrink = root.flex_shrink;
    wrapper.flex_basis = root.flex_basis;
    wrapper.align_self = root.align_self;
}

/// Size a component root to exactly its wrapper, whose outer box already
/// carries the root's own constraints and placement.
pub(super) fn fill_component_wrapper(root: &mut taffy_style::Style) {
    if root.position == taffy_style::Position::Absolute {
        root.position = taffy_style::Position::Relative;
        root.inset = TaffyRect {
            left: taffy_style::LengthPercentageAuto::auto(),
            right: taffy_style::LengthPercentageAuto::auto(),
            top: taffy_style::LengthPercentageAuto::auto(),
            bottom: taffy_style::LengthPercentageAuto::auto(),
        };
    }
    let auto = taffy_style::Dimension::auto();
    let zero = taffy_style::Dimension::length(0.0);
    root.size = TaffySize {
        width: auto,
        height: auto,
    };
    root.min_size = TaffySize {
        width: zero,
        height: zero,
    };
    root.max_size = TaffySize {
        width: auto,
        height: auto,
    };
    root.margin = TaffyRect {
        left: taffy_style::LengthPercentageAuto::length(0.0),
        right: taffy_style::LengthPercentageAuto::length(0.0),
        top: taffy_style::LengthPercentageAuto::length(0.0),
        bottom: taffy_style::LengthPercentageAuto::length(0.0),
    };
    root.aspect_ratio = None;
    root.flex_grow = 1.0;
    root.flex_shrink = 1.0;
    root.flex_basis = auto;
    root.align_self = Some(taffy_style::AlignSelf::Stretch);
}

/// The style `node`'s own computed style lowers to.
pub(super) fn own_taffy_style(
    node: &WidgetNode,
    report: &mut TaffyLayoutReport,
) -> taffy_style::Style {
    let style = &node.computed_style;

    if matches!(style.width, Dimension::Content) || matches!(style.height, Dimension::Content) {
        record_taffy_diagnostic(report, node, CONTENT_DIMENSION_TAFFY_DIAGNOSTIC);
    }

    let gutter = style.scrollbar_gutter_insets();
    let mut taffy = taffy_style::Style {
        display: match if node.is_closed_container() || node.is_render_target() {
            Display::None
        } else {
            style.display
        } {
            Display::Flex => taffy_style::Display::Flex,
            Display::None => taffy_style::Display::None,
        },
        direction: match style.text_direction {
            TextDirection::Ltr => taffy_style::Direction::Ltr,
            TextDirection::Rtl => taffy_style::Direction::Rtl,
        },
        overflow: TaffyPoint {
            x: match style.overflow_x {
                Overflow::Visible => taffy_style::Overflow::Visible,
                Overflow::Hidden | Overflow::Auto => taffy_style::Overflow::Hidden,
                Overflow::Scroll => taffy_style::Overflow::Scroll,
            },
            y: match style.overflow_y {
                Overflow::Visible => taffy_style::Overflow::Visible,
                Overflow::Hidden | Overflow::Auto => taffy_style::Overflow::Hidden,
                Overflow::Scroll => taffy_style::Overflow::Scroll,
            },
        },
        position: match style.position {
            Position::Static | Position::Relative => taffy_style::Position::Relative,
            Position::Absolute | Position::Fixed => taffy_style::Position::Absolute,
        },
        inset: TaffyRect {
            left: taffy_inset(style.inset_left, style.inset_percent.left),
            right: taffy_inset(style.inset_right, style.inset_percent.right),
            top: taffy_inset(style.inset_top, style.inset_percent.top),
            bottom: taffy_inset(style.inset_bottom, style.inset_percent.bottom),
        },
        size: TaffySize {
            width: taffy_dimension(style.width),
            height: taffy_dimension(style.height),
        },
        min_size: TaffySize {
            width: if node.tag == "text"
                && matches!(style.min_width, Dimension::Auto)
                && (style.text_overflow == crate::TextOverflow::Ellipsis
                    || style.overflow_x != Overflow::Visible)
            {
                taffy_style::Dimension::length(0.0)
            } else {
                taffy_dimension(style.min_width)
            },
            height: input_line_min_height(node)
                .map_or_else(|| taffy_dimension(style.min_height), taffy_style::Dimension::length),
        },
        max_size: TaffySize {
            width: taffy_dimension(style.max_width),
            height: taffy_dimension(style.max_height),
        },
        margin: if node.is_surface_root() {
            // A top-level component root has no authored parent box. Its CSS
            // margins are surface placement, lowered by the shell after
            // layout; applying them here would both move the pixels inside
            // the buffer and apply the compositor margin a second time.
            // Trailing `auto` margins still defeat `<surface>` cross-axis
            // stretch while keeping the root pinned to `(padding.left, padding.top)`.
            TaffyRect {
                left: taffy_style::LengthPercentageAuto::length(0.0),
                right: taffy_style::LengthPercentageAuto::auto(),
                top: taffy_style::LengthPercentageAuto::length(0.0),
                bottom: taffy_style::LengthPercentageAuto::auto(),
            }
        } else {
            TaffyRect {
                left: taffy_style::LengthPercentageAuto::length(style.margin.left),
                right: taffy_style::LengthPercentageAuto::length(style.margin.right),
                top: taffy_style::LengthPercentageAuto::length(style.margin.top),
                bottom: taffy_style::LengthPercentageAuto::length(style.margin.bottom),
            }
        },
        padding: TaffyRect {
            left: taffy_length(style.padding.left + gutter.left),
            right: taffy_length(style.padding.right + gutter.right),
            top: taffy_length(style.padding.top + gutter.top),
            bottom: taffy_length(style.padding.bottom + gutter.bottom),
        },
        border: TaffyRect {
            left: taffy_length(style.border_width.left),
            right: taffy_length(style.border_width.right),
            top: taffy_length(style.border_width.top),
            bottom: taffy_length(style.border_width.bottom),
        },
        align_items: Some(match style.align_items {
            AlignItems::Start => taffy_style::AlignItems::FlexStart,
            AlignItems::End => taffy_style::AlignItems::FlexEnd,
            AlignItems::Center => taffy_style::AlignItems::Center,
            AlignItems::Stretch => taffy_style::AlignItems::Stretch,
        }),
        align_content: Some(match style.align_content {
            AlignContent::Start => taffy_style::AlignContent::FlexStart,
            AlignContent::End => taffy_style::AlignContent::FlexEnd,
            AlignContent::Center => taffy_style::AlignContent::Center,
            AlignContent::SpaceBetween => taffy_style::AlignContent::SpaceBetween,
            AlignContent::SpaceAround => taffy_style::AlignContent::SpaceAround,
            AlignContent::SpaceEvenly => taffy_style::AlignContent::SpaceEvenly,
            AlignContent::Stretch => taffy_style::AlignContent::Stretch,
        }),
        align_self: match style.align_self {
            AlignSelf::Auto => None,
            AlignSelf::Start => Some(taffy_style::AlignSelf::FlexStart),
            AlignSelf::End => Some(taffy_style::AlignSelf::FlexEnd),
            AlignSelf::Center => Some(taffy_style::AlignSelf::Center),
            AlignSelf::Stretch => Some(taffy_style::AlignSelf::Stretch),
            AlignSelf::Baseline => Some(taffy_style::AlignSelf::Baseline),
        },
        justify_content: Some(match style.justify_content {
            JustifyContent::Start => taffy_style::JustifyContent::FlexStart,
            JustifyContent::End => taffy_style::JustifyContent::FlexEnd,
            JustifyContent::Center => taffy_style::JustifyContent::Center,
            JustifyContent::SpaceBetween => taffy_style::JustifyContent::SpaceBetween,
            JustifyContent::SpaceAround => taffy_style::JustifyContent::SpaceAround,
            JustifyContent::SpaceEvenly => taffy_style::JustifyContent::SpaceEvenly,
        }),
        gap: TaffySize {
            width: taffy_length(style.column_gap.unwrap_or(style.gap)),
            height: taffy_length(style.row_gap.unwrap_or(style.gap)),
        },
        flex_direction: match style.direction {
            FlexDirection::Row => taffy_style::FlexDirection::Row,
            FlexDirection::RowReverse => taffy_style::FlexDirection::RowReverse,
            FlexDirection::Column => taffy_style::FlexDirection::Column,
            FlexDirection::ColumnReverse => taffy_style::FlexDirection::ColumnReverse,
        },
        flex_basis: taffy_dimension(style.flex_basis),
        aspect_ratio: style.aspect_ratio,
        flex_grow: style.flex_grow.max(0.0),
        flex_shrink: if node.is_surface_root()
            && matches!(style.width, Dimension::Fit)
            && !matches!(style.max_width, Dimension::Percent(_))
        {
            0.0
        } else {
            style.flex_shrink.max(0.0)
        },
        ..Default::default()
    };

    taffy.flex_wrap = match style.flex_wrap {
        crate::style::FlexWrap::NoWrap => taffy_style::FlexWrap::NoWrap,
        crate::style::FlexWrap::Wrap => taffy_style::FlexWrap::Wrap,
        crate::style::FlexWrap::WrapReverse => taffy_style::FlexWrap::WrapReverse,
    };
    taffy
}

pub(super) fn is_expected_taffy_measurement_diagnostic(reason: &str) -> bool {
    reason == CONTENT_DIMENSION_TAFFY_DIAGNOSTIC
}

/// Own styles of the component wrappers that proxy their root, by Taffy
/// node. A root's style change re-hoists its wrapper from this base without
/// the wrapper's widget node.
pub(super) type ComponentWrapperStyles = HashMap<TaffyNodeId, taffy_style::Style>;

pub(super) fn build_taffy_tree(
    node: &WidgetNode,
    tree: &mut impl super::producer::LayoutStore,
    node_map: &mut HashMap<NodeId, TaffyNodeId>,
    text_nodes: &mut HashMap<NodeId, TextMeasureData>,
    wrappers: &mut ComponentWrapperStyles,
    report: &mut TaffyLayoutReport,
) -> Result<TaffyNodeId, taffy::TaffyError> {
    build_taffy_subtree(node, false, tree, node_map, text_nodes, wrappers, report)
}

fn build_taffy_subtree(
    node: &WidgetNode,
    in_component_wrapper: bool,
    tree: &mut impl super::producer::LayoutStore,
    node_map: &mut HashMap<NodeId, TaffyNodeId>,
    text_nodes: &mut HashMap<NodeId, TextMeasureData>,
    wrappers: &mut ComponentWrapperStyles,
    report: &mut TaffyLayoutReport,
) -> Result<TaffyNodeId, taffy::TaffyError> {
    crate::frame_work::visit(crate::frame_work::Pass::LayoutBuild);
    let style = taffy_style_for_node(node, in_component_wrapper, report);
    let proxies = proxies_component_root(node);
    let taffy_node = if node.children.is_empty() {
        if node.tag == "text" {
            text_nodes.insert(node.id, TextMeasureData::from_node(node));
        }
        tree.leaf(style, node.id)?
    } else {
        let children = node
            .children
            .iter()
            .map(|child| {
                build_taffy_subtree(child, proxies, tree, node_map, text_nodes, wrappers, report)
            })
            .collect::<Result<Vec<_>, _>>()?;
        tree.branch(style, &children)?
    };
    if proxies {
        wrappers.insert(
            taffy_node,
            own_taffy_style(node, &mut TaffyLayoutReport::default()),
        );
    }

    node_map.insert(node.id, taffy_node);
    Ok(taffy_node)
}

pub(super) fn collect_stable_node_ids(node: &WidgetNode, ids: &mut HashSet<NodeId>) {
    if node.has_mesh_key() {
        ids.insert(node.id);
    }
    for child in &node.children {
        collect_stable_node_ids(child, ids);
    }
}

pub(super) fn collect_node_ids(node: &WidgetNode, ids: &mut HashSet<NodeId>) {
    ids.insert(node.id);
    for child in &node.children {
        collect_node_ids(child, ids);
    }
}

pub(super) fn retained_taffy_id(
    node: &WidgetNode,
    state: &PerSurfaceLayoutState,
) -> Option<TaffyNodeId> {
    state.node_map.get(&node.id).copied()
}

pub(super) fn taffy_available_space(width: f32, height: f32) -> TaffySize<TaffyAvailableSpace> {
    TaffySize {
        width: TaffyAvailableSpace::Definite(width),
        height: TaffyAvailableSpace::Definite(height),
    }
}

pub(super) fn log_taffy_report(report: &TaffyLayoutReport) {
    for diagnostic in &report.diagnostics {
        if is_expected_taffy_measurement_diagnostic(&diagnostic.reason) {
            tracing::debug!(
                target: "mesh::layout",
                node_id = diagnostic.node_id,
                tag = %diagnostic.tag,
                reason = %diagnostic.reason,
                "taffy layout diagnostic"
            );
        } else {
            tracing::warn!(
                target: "mesh::layout",
                node_id = diagnostic.node_id,
                tag = %diagnostic.tag,
                reason = %diagnostic.reason,
                "taffy layout diagnostic"
            );
        }
    }
}

pub(super) fn measure_taffy_node(
    known_dimensions: TaffySize<Option<f32>>,
    available_space: TaffySize<TaffyAvailableSpace>,
    style: &taffy_style::Style,
    node_id: Option<NodeId>,
    text_nodes: &HashMap<NodeId, TextMeasureData>,
    intrinsic_cache: &mut IntrinsicLayoutCache,
    measurer: Option<&dyn TextMeasurer>,
) -> TaffySize<f32> {
    let Some(node_id) = node_id else {
        return TaffySize::ZERO;
    };
    let Some(text) = text_nodes.get(&node_id) else {
        return TaffySize::ZERO;
    };
    let Some(measurer) = measurer else {
        return TaffySize {
            width: known_dimensions.width.unwrap_or(0.0),
            height: known_dimensions.height.unwrap_or(0.0),
        };
    };

    let max_width = if text.white_space == crate::WhiteSpace::Nowrap {
        known_dimensions.width
    } else {
        known_dimensions.width.or_else(|| {
            available_space_to_option(available_space.width)
                .or_else(|| definite_max_content_width(style))
        })
    };
    let revisions = measurer.revisions();
    intrinsic_cache.invalidate_text_measurements_if_needed(revisions);
    let measure_key = text.measure_key(max_width, revisions);
    let (measured_width, measured_height) =
        if let Some(measured) = intrinsic_cache.get_text_measurement(&measure_key) {
            measured
        } else {
            let measured = measurer.measure_text(&text.context(max_width, revisions));
            intrinsic_cache.insert_text_measurement(measure_key, measured);
            measured
        };

    let min_content_clamped = available_space.width == TaffyAvailableSpace::MinContent
        && known_dimensions.width.is_none()
        && (text.text_overflow == crate::TextOverflow::Ellipsis
            || style.overflow.x != taffy_style::Overflow::Visible);

    // Layout rounds boxes to whole pixels, and the painter wraps at the
    // rounded width. Round intrinsic width up so the shaped line still fits.
    let clamped_width = if min_content_clamped {
        0.0
    } else if let Some(max_w) = definite_max_content_width(style) {
        measured_width.min(max_w).ceil()
    } else {
        measured_width.ceil()
    };
    let size = TaffySize {
        width: known_dimensions.width.unwrap_or(clamped_width),
        height: known_dimensions.height.unwrap_or(measured_height),
    };
    let mut probes = text.probes.borrow_mut();
    if !min_content_clamped && let Some(entries) = probes.as_mut() {
        if let Some(entry) = entries.iter_mut().find(|entry| {
            entry.max_width == max_width && entry.known_dimensions == known_dimensions
        }) {
            entry.size = (size.width, size.height);
        } else if entries.len() < 16 {
            entries.push(TextMeasureProbe {
                max_width,
                known_dimensions,
                size: (size.width, size.height),
            });
        } else {
            // An incomplete constraint history cannot prove retained cache validity.
            *probes = None;
        }
    }
    size
}

/// Taffy clamps only definite available space by `max-width`. Under a
/// min- or max-content constraint the text must still wrap at its own
/// `max-width`, or its height is measured as one line while its width is
/// clamped, and flex containers size around that one line.
fn definite_max_content_width(style: &taffy_style::Style) -> Option<f32> {
    let length = |raw: taffy::CompactLength| {
        (raw.tag() == taffy::CompactLength::LENGTH_TAG).then(|| raw.value())
    };
    let max_width = length(style.max_size.width.into_raw())?;
    let inset = [
        style.padding.left.into_raw(),
        style.padding.right.into_raw(),
        style.border.left.into_raw(),
        style.border.right.into_raw(),
    ]
    .into_iter()
    .filter_map(length)
    .sum::<f32>();
    Some((max_width - inset).max(0.0))
}

pub(super) fn available_space_to_option(value: TaffyAvailableSpace) -> Option<f32> {
    match value {
        TaffyAvailableSpace::Definite(value) => Some(value),
        TaffyAvailableSpace::MinContent | TaffyAvailableSpace::MaxContent => None,
    }
}

pub(super) fn write_taffy_layout(
    node: &mut WidgetNode,
    tree: &TaffyTree<NodeId>,
    node_map: &HashMap<NodeId, TaffyNodeId>,
    viewport_w: f32,
    viewport_h: f32,
) {
    write_taffy_layout_with_parent(
        node,
        tree,
        node_map,
        0.0,
        0.0,
        (0.0, 0.0),
        viewport_w,
        viewport_h,
    );
    resolve_fit_sizing(node);
}

/// Grow every `width/height: fit` node to cover the union bounding box of
/// its visible-overflow descendants — including absolutely positioned ones, which
/// Taffy's own flex sizing (and standard `fit-content`) never counts, since
/// out-of-flow elements don't contribute to intrinsic sizing per spec. Runs
/// bottom-up after `write_taffy_layout_with_parent` has already resolved
/// every node's absolute on-screen box. Clipping viewports stop descendant
/// extents on their clipped axes; fixed and promoted subtrees are excluded.
/// An absolute child hung outside the right or bottom edge does not grow the
/// node on that axis; see [`fit_extents_of_child`].
/// A `fit` node whose own child is also `fit` picks up that child's corrected size.
///
/// This only *extends* the box Taffy already computed (`.max(...)`) — normal
/// in-flow content is already covered by Taffy's own auto-sizing and this is
/// a no-op for it. It does not re-run flex layout, so a `fit` node's own
/// position and its flex siblings' positions are unaffected: this corrects
/// the node's own box in place, it does not reflow its container.
pub(super) fn resolve_fit_sizing(node: &mut WidgetNode) {
    resolve_fit_extents(node);
}

fn resolve_fit_extents(node: &mut WidgetNode) -> (f32, f32) {
    crate::frame_work::visit(crate::frame_work::Pass::LayoutFit);
    crate::frame_work::visit(crate::frame_work::Pass::LayoutExtents);
    let mut max_right = node.layout.x + node.layout.width;
    let mut max_bottom = node.layout.y + node.layout.height;
    let (mut fit_right, mut fit_bottom) = (max_right, max_bottom);
    for child in &mut node.children {
        let (right, bottom) = resolve_fit_extents(child);
        // Fixed, promoted and offscreen subtrees own different layout boundaries.
        if !child.is_promoted_popover()
            && !child.is_render_target()
            && child.computed_style.position != Position::Fixed
        {
            max_right = max_right.max(right);
            max_bottom = max_bottom.max(bottom);
            let fit = fit_extents_of_child(child, (right, bottom));
            fit_right = fit_right.max(fit.0);
            fit_bottom = fit_bottom.max(fit.1);
        }
    }
    apply_fit_extents(node, (fit_right, fit_bottom));
    clip_layout_extents(node, (max_right, max_bottom))
}

pub(super) fn apply_fit_extents(node: &mut WidgetNode, extents: (f32, f32)) {
    // On a clipped axis Taffy already sized the viewport, including its
    // flex and max-size constraints. The overflow belongs to scrolling.
    let style = &node.computed_style;
    let (fit_right, fit_bottom) = extents;
    if matches!(style.width, Dimension::Fit) && !style.overflow_x.clips_contents() {
        node.layout.width = (fit_right - node.layout.x).max(0.0);
    }
    if matches!(style.height, Dimension::Fit) && !style.overflow_y.clips_contents() {
        node.layout.height = (fit_bottom - node.layout.y).max(0.0);
    }
}

/// The part of a child's extents that grows its `fit` parent. An absolute
/// child placed outside the right or bottom edge by a negative inset does not
/// on that axis: the inset is measured from the edge the growth would move, so
/// the parent would cover the child instead of leaving it outside.
pub(super) fn fit_extents_of_child(child: &WidgetNode, extents: (f32, f32)) -> (f32, f32) {
    let style = &child.computed_style;
    if style.position != Position::Absolute {
        return extents;
    }
    let percent = style.inset_percent;
    let hangs = |near_percent: Option<f32>,
                 near: Option<f32>,
                 far_percent: Option<f32>,
                 far: Option<f32>,
                 size: Dimension| {
        let stretched = matches!(size, Dimension::Auto | Dimension::Content | Dimension::Fit);
        far_percent.or(far).is_some_and(|inset| inset < 0.0)
            && (near_percent.or(near).is_none() || stretched)
    };
    (
        if hangs(
            percent.left,
            style.inset_left,
            percent.right,
            style.inset_right,
            style.width,
        ) {
            f32::NEG_INFINITY
        } else {
            extents.0
        },
        if hangs(
            percent.top,
            style.inset_top,
            percent.bottom,
            style.inset_bottom,
            style.height,
        ) {
            f32::NEG_INFINITY
        } else {
            extents.1
        },
    )
}

pub(super) fn clip_layout_extents(node: &WidgetNode, mut extents: (f32, f32)) -> (f32, f32) {
    if node.computed_style.overflow_x.clips_contents() {
        extents.0 = node.layout.x + node.layout.width;
    }
    if node.computed_style.overflow_y.clips_contents() {
        extents.1 = node.layout.y + node.layout.height;
    }
    extents
}

pub(super) fn write_taffy_layout_with_parent(
    node: &mut WidgetNode,
    tree: &TaffyTree<NodeId>,
    node_map: &HashMap<NodeId, TaffyNodeId>,
    parent_x: f32,
    parent_y: f32,
    parent_cumulative: (f32, f32),
    viewport_w: f32,
    viewport_h: f32,
) {
    crate::frame_work::visit(crate::frame_work::Pass::LayoutWrite);
    if node.computed_style.display == Display::None
        || node.is_closed_container()
        || node.is_render_target()
    {
        zero_layout_subtree(node);
        return;
    }

    let (layout, cumulative) = projected_taffy_rect(
        node,
        tree,
        node_map,
        parent_x,
        parent_y,
        parent_cumulative,
        viewport_w,
        viewport_h,
    );
    node.layout = layout;

    for child in &mut node.children {
        // Fixed children are positioned from the viewport origin, not the parent.
        let (child_parent_x, child_parent_y) = if child.computed_style.position == Position::Fixed {
            (0.0, 0.0)
        } else {
            (node.layout.x, node.layout.y)
        };
        write_taffy_layout_with_parent(
            child,
            tree,
            node_map,
            child_parent_x,
            child_parent_y,
            cumulative,
            viewport_w,
            viewport_h,
        );
    }
}

/// Layout trees skip Taffy's rounding pass, which visits every node on each
/// layout; write-back rounds only the nodes it projects.
pub(super) fn unrounded_taffy_tree() -> TaffyTree<NodeId> {
    let mut tree = TaffyTree::new();
    tree.disable_rounding();
    tree
}

fn round_layout_value(value: f32) -> f32 {
    (value + 0.5).floor()
}

/// The node's absolute rect and its unrounded Taffy-tree origin, which its
/// children need. Rounding matches Taffy's own pass: locations round relative
/// to the parent, sizes round at their cumulative unrounded edges.
#[allow(clippy::too_many_arguments)]
pub(super) fn projected_taffy_rect(
    node: &WidgetNode,
    tree: &impl super::producer::LayoutStore,
    node_map: &HashMap<NodeId, TaffyNodeId>,
    parent_x: f32,
    parent_y: f32,
    parent_cumulative: (f32, f32),
    viewport_w: f32,
    viewport_h: f32,
) -> (LayoutRect, (f32, f32)) {
    let mut rect = node.layout;
    let mut cumulative = parent_cumulative;
    if let Some(taffy_node) = node_map.get(&node.id) {
        let layout = tree.rect(*taffy_node).expect("retained layout node");
        cumulative = (
            parent_cumulative.0 + layout.location.x,
            parent_cumulative.1 + layout.location.y,
        );
        rect = LayoutRect {
            x: parent_x + round_layout_value(layout.location.x),
            y: parent_y + round_layout_value(layout.location.y),
            width: round_layout_value(cumulative.0 + layout.size.width)
                - round_layout_value(cumulative.0),
            height: round_layout_value(cumulative.1 + layout.size.height)
                - round_layout_value(cumulative.1),
        };

        // Taffy already places absolute children from the parent's padding
        // box, as CSS does.

        // Fixed: positioned relative to the viewport, ignoring scroll and transforms.
        // Override x/y (and size when both edges constrain it) using viewport dimensions.
        if node.computed_style.position == Position::Fixed {
            let w = rect.width;
            let h = rect.height;
            let s = &node.computed_style;
            let percent = s.inset_percent;
            let horizontal = |percent, length| crate::style::InsetPercentages::resolve(percent, length, viewport_w);
            let vertical = |percent, length| crate::style::InsetPercentages::resolve(percent, length, viewport_h);
            match (
                horizontal(percent.left, s.inset_left),
                horizontal(percent.right, s.inset_right),
            ) {
                (Some(l), Some(r)) => {
                    rect.x = l;
                    rect.width = (viewport_w - l - r).max(0.0);
                }
                (Some(l), None) => rect.x = l,
                (None, Some(r)) => rect.x = (viewport_w - w - r).max(0.0),
                (None, None) => rect.x = 0.0,
            }
            match (
                vertical(percent.top, s.inset_top),
                vertical(percent.bottom, s.inset_bottom),
            ) {
                (Some(t), Some(b)) => {
                    rect.y = t;
                    rect.height = (viewport_h - t - b).max(0.0);
                }
                (Some(t), None) => rect.y = t,
                (None, Some(b)) => rect.y = (viewport_h - h - b).max(0.0),
                (None, None) => rect.y = 0.0,
            }
        }
    }

    (rect, cumulative)
}

pub(super) fn zero_layout_subtree(node: &mut WidgetNode) {
    crate::frame_work::visit(crate::frame_work::Pass::LayoutWrite);
    node.layout = LayoutRect::default();
    for child in &mut node.children {
        zero_layout_subtree(child);
    }
}

/// Remove a Taffy node and all its descendants, post-order.
///
/// [`TaffyTree::remove`] only detaches the parent and orphans its
/// children — it does NOT recurse.  This helper walks children first
/// (post-order) so no orphan TaffyNodeIds accumulate (LAYOUT-04).
pub fn remove_taffy_subtree(
    tree: &mut impl super::producer::LayoutStore,
    node_id: TaffyNodeId,
) -> Result<(), taffy::TaffyError> {
    // Snapshot children before any mutation — once we remove the parent,
    // the children handles become invalid.
    let children = tree.child_nodes(node_id).unwrap_or_default();
    // Post-order: remove children first so no orphan TaffyNodeIds accumulate.
    for child in children {
        remove_taffy_subtree(tree, child)?;
    }
    tree.delete(node_id)?;
    Ok(())
}
