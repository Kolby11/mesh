use mesh_core_elements::Prop;
use std::sync::Arc;

use mesh_core_elements::style::{BackgroundPaint, BlendMode, Color};
use mesh_core_elements::{
    AffineClipStack, AffineTransform, LayoutRect, WidgetNode, paint_node_layout_bounds,
};

use super::types::*;

#[cfg(test)]
pub(super) fn build_paint_node(
    node: &WidgetNode,
    offset_x: f32,
    offset_y: f32,
) -> DisplayPaintNode {
    build_paint_node_with_previous(node, offset_x, offset_y, None)
}

#[cfg(test)]
pub(super) fn build_paint_node_with_previous(
    node: &WidgetNode,
    offset_x: f32,
    offset_y: f32,
    previous: Option<&DisplayPaintNode>,
) -> DisplayPaintNode {
    build_paint_node_with_previous_transform_and_clips(
        node,
        mesh_core_elements::paint_node_transform(
            mesh_core_elements::root_transform(offset_x, offset_y),
            node,
        ),
        previous,
        &AffineClipStack::default(),
    )
}

pub(super) fn build_paint_node_with_previous_transform_and_clips(
    node: &WidgetNode,
    world_transform: AffineTransform,
    previous: Option<&DisplayPaintNode>,
    ancestor_clips: &AffineClipStack,
) -> DisplayPaintNode {
    let mut paint = DisplayPaintNode {
        group_backdrop: None,
        id: node.id,
        in_scroll_content: false,
        module_id: node.shared_module_id().cloned(),
        render_source: source_key(node, Prop::RenderSource),
        render_export: node.attributes.flag(Prop::RenderExport),
        transform: world_transform,
        local_layout: LayoutRect {
            x: 0.0,
            y: 0.0,
            width: node.paint_layout().width.max(0.0),
            height: node.paint_layout().height.max(0.0),
        },
        layout: paint_node_layout_bounds(node, world_transform),
        content_size: node
            .paint_geometry
            .filter(|painted| {
                painted.width != node.layout.width || painted.height != node.layout.height
            })
            .map(|_| (node.layout.width.max(0.0), node.layout.height.max(0.0))),
        ancestor_clips: ancestor_clips.as_slice().into(),
        style: DisplayPaintStyle {
            ui_scale: node.computed_style.ui_scale,
            paint_parts: node.computed_style.paint_parts.clone(),
            resource_revision: mesh_core_resources::resource_revision(),
            background_color: node.computed_style.background_color,
            background_paint: node.computed_style.background_paint.clone(),
            background_size: node.computed_style.background_size,
            background_repeat: node.computed_style.background_repeat,
            background_image_alpha: 255,
            border_color: node.computed_style.border_color,
            border_width: node.computed_style.border_width,
            border_radius: node.computed_style.border_radius,
            corner_shape: node.computed_style.corner_shape,
            color: node.computed_style.color,
            padding: node.computed_style.padding,
            overflow_x: node.computed_style.overflow_x,
            overflow_y: node.computed_style.overflow_y,
            font_family: node.computed_style.font_family.clone(),
            font_size: node.computed_style.font_size,
            font_weight: node.computed_style.font_weight,
            font_style: node.computed_style.font_style,
            letter_spacing: node.computed_style.letter_spacing,
            line_height: node.computed_style.line_height,
            text_align: node.computed_style.text_align,
            text_overflow: node.computed_style.text_overflow,
            line_clamp: node.computed_style.line_clamp,
            text_direction: node.computed_style.text_direction,
            white_space: node.computed_style.white_space,
            language: node
                .attributes
                .get(Prop::Lang)
                .map(|value| Arc::from(value.as_str()))
                .unwrap_or_default(),
            shaping_features: node
                .attributes
                .get(Prop::FontFeatures)
                .map(|value| Arc::from(value.as_str()))
                .unwrap_or_default(),
            opacity: node.computed_style.opacity,
            box_shadow: node.computed_style.box_shadow,
            additional_box_shadows: node.computed_style.additional_box_shadows.clone(),
            text_shadows: if node.tag == "text" {
                node.computed_style.text_shadows.clone()
            } else {
                mesh_core_elements::TextShadow::empty_list()
            },
            outline: node.computed_style.outline,
            filter: node.computed_style.filter,
            material: build_material(
                node,
                previous.and_then(|previous| previous.style.material.as_ref()),
            ),
            backdrop_filter: node.computed_style.backdrop_filter,
            mix_blend_mode: node.computed_style.mix_blend_mode,
            mask_image: node.computed_style.mask_image.clone(),
            scroll_fade: node.computed_style.scroll_fade,
            icon_fill: node.computed_style.icon_fill,
            icon_weight: node.computed_style.icon_weight,
            icon_grade: node.computed_style.icon_grade,
            icon_optical_size: node.computed_style.icon_optical_size,
        },
        content: build_paint_content_with_previous(node, previous.map(|node| &node.content)),
        scrollbars: {
            let scroll = node.resolved_scroll_metrics();
            DisplayScrollbars {
                max_x: scroll.max_x,
                max_y: scroll.max_y,
                scroll_x: scroll.x,
                scroll_y: scroll.y,
                content_width: scroll.content_width,
                content_height: scroll.content_height,
            }
        },
    };
    if node.children.is_empty() && can_fold_fill_opacity(&paint) {
        let style = &mut paint.style;
        let alpha = if matches!(style.background_paint, BackgroundPaint::Image(_)) {
            &mut style.background_image_alpha
        } else {
            &mut style.background_color.a
        };
        *alpha = (f32::from(*alpha) * style.opacity).round() as u8;
        style.opacity = 1.0;
    }
    paint
}

fn can_fold_fill_opacity(node: &DisplayPaintNode) -> bool {
    let style = &node.style;
    style.opacity < 1.0
        && style.mix_blend_mode == BlendMode::Normal
        && matches!(node.content, DisplayPaintContent::None)
        && (matches!(style.background_paint, BackgroundPaint::None)
            || (style.background_color.a == 0
                && matches!(style.background_paint, BackgroundPaint::Image(_))))
        && !style.border_color.paints(&style.border_width)
        && style.box_shadow.is_none()
        && style.additional_box_shadows.is_empty()
        && style.outline.is_none()
        && style.filter.is_none()
        && style.backdrop_filter.is_none()
        && style.material.is_none()
        && node.render_source.is_none()
        && !node.render_export
        && !super::build::display_node_may_show_scrollbars(node)
}

fn build_material(node: &WidgetNode, previous: Option<&DisplayMaterial>) -> Option<DisplayMaterial> {
    let source = node.attributes.get(Prop::Material)?.trim();
    if source.is_empty() {
        return None;
    }
    let time = node
        .attributes
        .get(Prop::MaterialTime)
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite())
        .unwrap_or_default();
    let mut values = [0.0; 4];
    if let Some(raw) = node
        .attributes
        .get(Prop::MaterialValues)
        .filter(|raw| raw.len() <= 128)
    {
        let mut components = raw.split_ascii_whitespace();
        for value in &mut values {
            *value = components
                .next()
                .and_then(|value| value.parse::<f32>().ok())
                .filter(|value| value.is_finite())
                .unwrap_or_default();
        }
    }
    Some(DisplayMaterial {
        source: retained_display_str(source, previous.map(|previous| &previous.source)),
        time,
        values,
        input_source: source_key(node, Prop::MaterialSource),
    })
}

fn source_key(node: &WidgetNode, prop: Prop) -> Option<RenderSourceKey> {
    let name = node.attributes.get(prop)?.trim();
    if name.is_empty() {
        return None;
    }
    let scope = node.render_source_scope();
    if name.len() > 64 || scope.is_none() {
        return (prop == Prop::MaterialSource).then(|| RenderSourceKey {
            scope: "".into(),
            name: "".into(),
        });
    }
    Some(RenderSourceKey {
        scope: scope.cloned()?,
        name: name.into(),
    })
}

#[cfg(test)]
pub(super) fn build_paint_content(node: &WidgetNode) -> DisplayPaintContent {
    build_paint_content_with_previous(node, None)
}

pub(super) fn build_paint_content_with_previous(
    node: &WidgetNode,
    previous: Option<&DisplayPaintContent>,
) -> DisplayPaintContent {
    match node.tag.as_str() {
        "text" => DisplayPaintContent::Text(DisplayTextPaint {
            text: retained_display_str(
                node.attributes
                    .get(Prop::Text)
                    .or_else(|| node.attributes.get(Prop::Content))
                    .map_or("", String::as_str),
                match previous {
                    Some(DisplayPaintContent::Text(text)) => Some(&text.text),
                    _ => None,
                },
            ),
            selection: build_text_selection(node),
            path: mesh_core_elements::ShapePath::for_text(node),
        }),
        "input" => {
            let value = retained_display_str(
                node.attributes.get(Prop::Value).map_or("", String::as_str),
                match previous {
                    Some(DisplayPaintContent::Input(input)) => Some(&input.value),
                    _ => None,
                },
            );
            let placeholder = retained_display_str(
                node.attributes
                    .get(Prop::Placeholder)
                    .map_or("", String::as_str),
                match previous {
                    Some(DisplayPaintContent::Input(input)) => Some(&input.placeholder),
                    _ => None,
                },
            );
            DisplayPaintContent::Input(DisplayInputPaint {
                preedit: build_input_preedit(node, value.as_ref()),
                cursor: node.input_cursor,
                selection: node.input_selection,
                value,
                placeholder,
                mask_text: node
                    .attributes
                    .get(Prop::Type)
                    .is_some_and(|value| value == "password"),
                focused: node.state.contains(mesh_core_elements::NodeState::FOCUSED),
            })
        }
        // An empty `name` or `src` names no icon: it paints nothing rather
        // than resolving "" to the missing-icon glyph and its warning.
        "icon" => DisplayPaintContent::Icon(DisplayIconPaint {
            src: retained_optional_display_str(
                non_empty_attribute(node, Prop::Src),
                match previous {
                    Some(DisplayPaintContent::Icon(icon)) => icon.src.as_ref(),
                    _ => None,
                },
            ),
            name: retained_optional_display_str(
                non_empty_attribute(node, Prop::Name),
                match previous {
                    Some(DisplayPaintContent::Icon(icon)) => icon.name.as_ref(),
                    _ => None,
                },
            ),
            size: node
                .attributes
                .get(Prop::Size)
                .and_then(|value| value.parse::<u32>().ok())
                .map(|size| {
                    (size as f32 * node.computed_style.ui_scale)
                        .round()
                        .max(1.0) as u32
                }),
            multicolor: node.attributes.get(Prop::Src).is_some_and(|src| {
                mesh_core_icon::file_icon_is_multicolor(std::path::Path::new(src))
            }),
        }),
        // An image is content, not a glyph: its file paints in its own colours.
        "image" => DisplayPaintContent::Icon(DisplayIconPaint {
            src: retained_optional_display_str(
                node.attributes.get(Prop::Src).map(String::as_str),
                match previous {
                    Some(DisplayPaintContent::Icon(icon)) => icon.src.as_ref(),
                    _ => None,
                },
            ),
            name: None,
            size: None,
            multicolor: true,
        }),
        "shape" => DisplayPaintContent::Shape {
            geometry: mesh_core_elements::ShapeGeometry::from_node(node),
            clip_children: mesh_core_elements::ShapeGeometry::clips_children(node),
        },
        _ => indicator_mark(node).map_or(DisplayPaintContent::None, |kind| {
            DisplayPaintContent::Checkmark(DisplayCheckmarkPaint { kind })
        }),
    }
}

fn build_input_preedit(node: &WidgetNode, value: &str) -> Option<DisplayInputPreedit> {
    let projected = node.input_preedit?;
    let preedit = DisplayInputPreedit {
        start: projected.start,
        end: projected.end,
        cursor_begin: projected.cursor_begin,
        cursor_end: projected.cursor_end,
    };
    let valid_boundary = |offset| offset <= value.len() && value.is_char_boundary(offset);
    (preedit.start < preedit.end
        && preedit.end <= value.len()
        && valid_boundary(preedit.start)
        && valid_boundary(preedit.end)
        && preedit.cursor_begin >= preedit.start
        && preedit.cursor_begin <= preedit.end
        && preedit.cursor_end >= preedit.start
        && preedit.cursor_end <= preedit.end
        && valid_boundary(preedit.cursor_begin)
        && valid_boundary(preedit.cursor_end))
    .then_some(preedit)
}

pub(super) fn retained_display_str(value: &str, previous: Option<&Arc<str>>) -> Arc<str> {
    match previous {
        Some(previous) if previous.as_ref() == value => Arc::clone(previous),
        _ => Arc::from(value),
    }
}

fn non_empty_attribute(node: &WidgetNode, prop: Prop) -> Option<&str> {
    node.attributes
        .get(prop)
        .map(String::as_str)
        .filter(|value| !value.is_empty())
}

pub(super) fn retained_optional_display_str(
    value: Option<&str>,
    previous: Option<&Arc<str>>,
) -> Option<Arc<str>> {
    value.map(|value| retained_display_str(value, previous))
}

/// The mark a checked `checkbox::indicator` or `radio::indicator` draws in its
/// `color`; the style resolver mirrors the host's checked state onto it.
pub(crate) fn indicator_mark(node: &WidgetNode) -> Option<CheckmarkKind> {
    if !node.state.contains(mesh_core_elements::NodeState::CHECKED) {
        return None;
    }
    match node.control_part()? {
        mesh_core_elements::ControlPart::CheckboxIndicator => Some(CheckmarkKind::Check),
        mesh_core_elements::ControlPart::RadioIndicator => Some(CheckmarkKind::Dot),
        _ => None,
    }
}

pub(super) fn build_text_selection(node: &WidgetNode) -> Option<DisplayTextSelectionPaint> {
    let selection = node.text_selection.as_deref()?;
    Some(DisplayTextSelectionPaint {
        background: Color::from_hex(&selection.background)?,
        foreground: Color::from_hex(&selection.foreground)?,
        anchor_x: selection.anchor.0,
        anchor_y: selection.anchor.1,
        focus_x: selection.focus.0,
        focus_y: selection.focus.1,
        text_x: selection.text_origin.0,
        text_y: selection.text_origin.1,
    })
}

pub(super) fn intersect_display_clip(a: DisplayListClip, b: DisplayListClip) -> DisplayListClip {
    crate::DeviceRect::from(a)
        .intersection_bounds(b.into())
        .into()
}
