//! AnyRender paint adapter - proof-only encoding evidence.
//!
//! Adapter-owned per Phase 49 D-01/D-02: encodes retained display-list paint
//! commands into an `anyrender::recording::Scene` and returns the count of
//! encoded scene ops. The software painter (`surface/painter.rs`) remains
//! authoritative for pixel output (PAINT-03).
//!
//! Coverage per Phase 49 D-09: backgrounds, borders, icons. Text is encoded
//! only when both `renderer-parley` and `renderer-anyrender` are active
//! (handled by later adoption work); without both flags, text commands emit a
//! single non-fatal `FocusedProofDiagnostic` and return 0.
//!
//! Deferred lossless subset per Phase 49 D-10 (PAINT-01 "documented subset"):
//! `DisplayPaintContent::Input` and
//! `DisplayPaintCommandKind::Scrollbars` are intentionally NOT encoded.
//! Never panics.

#![cfg(feature = "renderer-anyrender")]

use anyrender::recording::Scene;
use anyrender::PaintScene;
use peniko::kurbo::{Affine, Rect, RoundedRect, RoundedRectRadii, Stroke};
use peniko::Fill;

use crate::display_list::{DisplayPaintCommandKind, DisplayPaintContent};
use crate::proof::FocusedProofDiagnostic;
use crate::DisplayPaintCommand;

fn to_peniko_color(c: mesh_core_elements::style::Color) -> peniko::Color {
    color::Rgba8 {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
    .into()
}

fn command_rect(command: &DisplayPaintCommand) -> Rect {
    let l = &command.node.layout;
    Rect::new(
        l.x as f64,
        l.y as f64,
        (l.x + l.width) as f64,
        (l.y + l.height) as f64,
    )
}

fn encode_background(scene: &mut Scene, command: &DisplayPaintCommand) -> usize {
    if command.node.style.background_color.a == 0 {
        return 0;
    }
    let rect = command_rect(command);
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        to_peniko_color(command.node.style.background_color),
        None,
        &rect,
    );
    1
}

fn encode_border(scene: &mut Scene, command: &DisplayPaintCommand) -> usize {
    let bw = &command.node.style.border_width;
    let widths = [
        bw.top as f64,
        bw.right as f64,
        bw.bottom as f64,
        bw.left as f64,
    ];
    if widths.iter().all(|width| *width <= 0.0) {
        return 0;
    }
    let rect = command_rect(command);
    let rounded = RoundedRect::from_rect(
        rect,
        RoundedRectRadii::new(
            command.node.style.border_radius.top_left as f64,
            command.node.style.border_radius.top_right as f64,
            command.node.style.border_radius.bottom_right as f64,
            command.node.style.border_radius.bottom_left as f64,
        ),
    );
    let colors = command.node.style.border_color;
    if widths.windows(2).all(|pair| pair[0] == pair[1])
        && let Some(color) = colors.uniform(bw)
    {
        let color = to_peniko_color(color);
        scene.stroke(
            &Stroke::new(widths[0] as f64),
            Affine::IDENTITY,
            color,
            None,
            &rounded,
        );
        return 1;
    }

    // AnyRender's stroke primitive has one width for the whole shape. For a
    // deliberately asymmetric proof shape, clip four filled edge strips to
    // the exact outer rounded rectangle instead of averaging the widths.
    scene.push_clip_layer(Affine::IDENTITY, &rounded);
    let edge_rects = [
        Rect::new(rect.x0, rect.y0, rect.x1, rect.y0 + widths[0].max(0.0)),
        Rect::new(rect.x1 - widths[1].max(0.0), rect.y0, rect.x1, rect.y1),
        Rect::new(rect.x0, rect.y1 - widths[2].max(0.0), rect.x1, rect.y1),
        Rect::new(
            rect.x0,
            rect.y0 + widths[0].max(0.0),
            rect.x0 + widths[3].max(0.0),
            rect.y1 - widths[2].max(0.0),
        ),
    ];
    for (edge, color) in edge_rects.into_iter().zip(colors.sides()) {
        let color = to_peniko_color(color);
        scene.fill(Fill::NonZero, Affine::IDENTITY, color, None, &edge);
    }
    scene.pop_layer();
    6
}

fn encode_icon(scene: &mut Scene, command: &DisplayPaintCommand) -> usize {
    // The proof posture encodes the icon bounds. Real SVG/glyph rasterization
    // remains owned by the current software painter.
    scene.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        to_peniko_color(command.node.style.color),
        None,
        &command_rect(command),
    );
    1
}

/// Encode a single display-list paint command into an AnyRender recording scene.
/// Returns the number of scene ops encoded; 0 means no-op or deferred subset.
pub fn encode_command_to_scene(
    command: &DisplayPaintCommand,
    diagnostics: &mut Vec<FocusedProofDiagnostic>,
) -> usize {
    // This single-command proof has no enclosing scroll transform. Do not
    // claim surface-space encoding for retained content-space commands.
    if command.node.in_scroll_content {
        diagnostics.push(FocusedProofDiagnostic {
            node_id: Some(command.node.id),
            message: "anyrender: enclosing scroll coordinate scope is deferred".into(),
        });
        return 0;
    }
    // DEFERRED per Phase 49 D-10: scrollbar painting is outside the lossless
    // subset this adapter proves.
    if matches!(command.kind, DisplayPaintCommandKind::Scrollbars) {
        return 0;
    }
    // This proof adapter receives one display command at a time, so it cannot
    // represent a layer spanning the node and its descendants. Leave layer
    // topology to the authoritative software painter instead of encoding a
    // push/pop as duplicate node content.
    if !command.kind.draws_content() {
        return 0;
    }

    let mut scene = Scene::new();
    let mut encoded = 0usize;

    match &command.node.content {
        DisplayPaintContent::None => {
            encoded += encode_background(&mut scene, command);
            encoded += encode_border(&mut scene, command);
        }
        DisplayPaintContent::Icon(_) => {
            encoded += encode_background(&mut scene, command);
            encoded += encode_border(&mut scene, command);
            encoded += encode_icon(&mut scene, command);
        }
        DisplayPaintContent::Text(_) => {
            #[cfg(not(feature = "renderer-parley"))]
            diagnostics.push(FocusedProofDiagnostic {
                node_id: Some(command.node.id),
                message: "anyrender: combined parley+anyrender text path not active".to_string(),
            });
            #[cfg(feature = "renderer-parley")]
            let _ = diagnostics;
        }
        DisplayPaintContent::Input(_)
        | DisplayPaintContent::Checkmark(_)
        | DisplayPaintContent::Shape { .. } => {
            // DEFERRED per Phase 49 D-10: controls stay on the software painter
            // until their full lossless command subset is specified.
        }
    }

    debug_assert_eq!(scene.commands.len(), encoded);
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(feature = "renderer-parley"))]
    use crate::display_list::DisplayTextPaint;
    use crate::display_list::{
        DisplayIconPaint, DisplayInputPaint, DisplayListClip, DisplayPaintNode, DisplayPaintStyle,
        DisplayScrollbars,
    };
    use mesh_core_elements::style::{
        BackgroundPaint, BlendMode, Color, Edges, FontStyle, Overflow, TextAlign, TextDirection,
        TextOverflow, WhiteSpace,
    };
    use mesh_core_elements::{BoxShadow, LayoutRect, VisualFilter};
    use std::sync::Arc;

    fn base_style() -> DisplayPaintStyle {
        DisplayPaintStyle {
            ui_scale: 1.0,
            paint_parts: Default::default(),
            resource_revision: 0,
            background_color: Color::TRANSPARENT,
            background_paint: BackgroundPaint::None,
            background_size: Default::default(),
            background_repeat: Default::default(),
            background_image_alpha: 255,
            border_color: mesh_core_elements::style::BorderColors::all(Color::TRANSPARENT),
            border_width: Edges::zero(),
            border_style: Default::default(),
            border_radius: mesh_core_elements::style::Corners::zero(),
            corner_shape: mesh_core_elements::style::CornerShapes::default(),
            object_fit: Default::default(),
            color: Color::BLACK,
            padding: Edges::zero(),
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,
            font_family: Arc::from(""),
            font_size: 14.0,
            font_weight: 400,
            font_style: FontStyle::Normal,
            letter_spacing: 0.0,
            line_height: 16.0,
            text_align: TextAlign::Left,
            text_overflow: TextOverflow::Clip,
            line_clamp: None,
            text_direction: TextDirection::Ltr,
            white_space: WhiteSpace::Normal,
            language: Arc::from(""),
            shaping_features: Arc::from(""),
            opacity: 1.0,
            box_shadow: BoxShadow::NONE,
            additional_box_shadows: Vec::new(),
            text_shadows: mesh_core_elements::TextShadow::empty_list(),
            outline: mesh_core_elements::Outline::NONE,
            filter: VisualFilter::NONE,
            material: None,
            backdrop_filter: VisualFilter::NONE,
            mix_blend_mode: BlendMode::Normal,
            mask_image: None,
            scroll_fade: 0.0,
            icon_fill: None,
            icon_weight: None,
            icon_grade: None,
            icon_optical_size: None,
        }
    }

    fn cmd(content: DisplayPaintContent, kind: DisplayPaintCommandKind) -> DisplayPaintCommand {
        DisplayPaintCommand {
            node: Arc::new(DisplayPaintNode {
                group_backdrop: None,
                in_scroll_content: false,
                id: 1,
                module_id: None,
                render_source: None,
                render_export: false,
                transform: mesh_core_elements::AffineTransform::IDENTITY,
                local_layout: LayoutRect {
                    x: 0.0,
                    y: 0.0,
                    width: 100.0,
                    height: 40.0,
                },
                layout: LayoutRect {
                    x: 0.0,
                    y: 0.0,
                    width: 100.0,
                    height: 40.0,
                },
                content_size: None,
                ancestor_clips: Vec::new().into(),
                style: base_style(),
                content,
                scrollbars: DisplayScrollbars::default(),
            }),
            clip: DisplayListClip {
                x: 0,
                y: 0,
                width: 100,
                height: 40,
            },
            kind,
        }
    }

    #[test]
    fn anyrender_encodes_background_command() {
        let mut c = cmd(DisplayPaintContent::None, DisplayPaintCommandKind::Node);
        Arc::make_mut(&mut c.node).style.background_color = Color::WHITE;
        let mut diagnostics = Vec::new();
        assert_eq!(encode_command_to_scene(&c, &mut diagnostics), 1);
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn anyrender_encodes_border_command() {
        let mut c = cmd(DisplayPaintContent::None, DisplayPaintCommandKind::Node);
        let node = Arc::make_mut(&mut c.node);
        node.style.border_color = mesh_core_elements::style::BorderColors::all(Color::BLACK);
        node.style.border_width = Edges {
            top: 2.0,
            right: 2.0,
            bottom: 2.0,
            left: 2.0,
        };
        let mut diagnostics = Vec::new();
        assert_eq!(encode_command_to_scene(&c, &mut diagnostics), 1);
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn anyrender_encodes_icon_command() {
        let icon = DisplayIconPaint {
            src: None,
            name: Some("audio-volume-high".into()),
            size: Some(24),
            multicolor: false,
        };
        let c = cmd(
            DisplayPaintContent::Icon(icon),
            DisplayPaintCommandKind::Node,
        );
        let mut diagnostics = Vec::new();
        assert!(encode_command_to_scene(&c, &mut diagnostics) >= 1);
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn anyrender_skips_input_with_documented_comment() {
        let input = DisplayInputPaint {
            value: "".into(),
            placeholder: "".into(),
            mask_text: false,
            focused: false,
            preedit: None,
            cursor: None,
            selection: None,
        };
        let c = cmd(
            DisplayPaintContent::Input(input),
            DisplayPaintCommandKind::Node,
        );
        let mut diagnostics = Vec::new();
        assert_eq!(encode_command_to_scene(&c, &mut diagnostics), 0);
        assert!(diagnostics.is_empty());
    }

    #[test]
    fn anyrender_skips_scrollbars_kind() {
        let c = cmd(
            DisplayPaintContent::None,
            DisplayPaintCommandKind::Scrollbars,
        );
        let mut diagnostics = Vec::new();
        assert_eq!(encode_command_to_scene(&c, &mut diagnostics), 0);
        assert!(diagnostics.is_empty());
    }

    #[cfg(not(feature = "renderer-parley"))]
    #[test]
    fn anyrender_text_without_parley_emits_diagnostic() {
        let text = DisplayTextPaint {
            text: "Hello".into(),
            selection: None,
            path: None,
        };
        let c = cmd(
            DisplayPaintContent::Text(text),
            DisplayPaintCommandKind::Node,
        );
        let mut diagnostics = Vec::new();
        assert_eq!(encode_command_to_scene(&c, &mut diagnostics), 0);
        assert_eq!(diagnostics.len(), 1);
        assert!(diagnostics[0].message.contains("combined parley+anyrender"));
    }
}
