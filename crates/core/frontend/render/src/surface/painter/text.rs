use crate::display_list::{DisplayPaintNode, DisplayPaintStyle, DisplayTextPaint};
use mesh_core_elements::Edges;
use mesh_core_elements::lru::ByteLruCache;
use mesh_core_elements::style::{FontStyle, WhiteSpace};
use mesh_core_elements::{TextMeasureRevisions, TextMeasurer};
use skia_safe::Canvas;
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock};

use super::*;

static ELLIPSIS_CACHE: OnceLock<Mutex<ByteLruCache<u64, EllipsisCacheEntry>>> = OnceLock::new();
const ELLIPSIS_CACHE_CAPACITY: usize = 512;
const ELLIPSIS_CACHE_MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_ELLIPSIS_TEXT_BYTES: usize = 1024 * 1024;
const MAX_ELLIPSIS_FAMILY_BYTES: usize = 4096;

fn ellipsis_cache() -> &'static Mutex<ByteLruCache<u64, EllipsisCacheEntry>> {
    ELLIPSIS_CACHE.get_or_init(|| {
        Mutex::new(ByteLruCache::new(
            ELLIPSIS_CACHE_CAPACITY,
            ELLIPSIS_CACHE_MAX_BYTES,
        ))
    })
}

/// The device pixels text wraps and truncates at in a content box `width`
/// wide. Layout measures at the logical size and paint shapes at the device
/// size, so text that fills its box exactly can come out a rounding error
/// wider; without this slack it would wrap or lose its end.
pub(in crate::surface) fn text_room(width: f32) -> f32 {
    const ROUNDING_SLACK: f32 = 0.05;
    if width > 0.0 {
        width + ROUNDING_SLACK
    } else {
        0.0
    }
}

pub(super) fn display_text_style(style: &DisplayPaintStyle, scale: f32) -> TextPaintStyle<'_> {
    TextPaintStyle {
        font_family: &style.font_family,
        font_size: style.font_size * scale,
        font_weight: style.font_weight,
        font_style: style.font_style,
        letter_spacing: style.letter_spacing * scale,
        line_height: style.line_height,
        text_direction: style.text_direction,
        white_space: style.white_space,
        language: &style.language,
        shaping_features: &style.shaping_features,
    }
}

pub(super) trait TextRenderCache {
    /// Changes with the fonts and aliases text is shaped with.
    fn font_revisions(&self) -> TextMeasureRevisions;

    fn measure_styled(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        max_width: Option<f32>,
    ) -> (f32, f32);

    fn measure_styled_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        _font_style: FontStyle,
        line_height: f32,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        self.measure_styled(
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            max_width,
        )
    }

    fn measure_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        self.measure_styled_with_font_style(
            text,
            style.font_family,
            style.font_size,
            style.font_weight,
            style.font_style,
            style.line_height,
            max_width,
        )
    }

    #[cfg(test)]
    #[allow(dead_code)]
    #[allow(clippy::too_many_arguments)]
    fn render_clipped(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        align: TextAlign,
        color: Color,
        buffer: &mut PixelBuffer,
        x: u32,
        y: u32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    );

    #[cfg(test)]
    #[allow(dead_code)]
    #[allow(clippy::too_many_arguments)]
    fn render_clipped_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        _font_style: FontStyle,
        line_height: f32,
        align: TextAlign,
        color: Color,
        buffer: &mut PixelBuffer,
        x: u32,
        y: u32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    ) {
        self.render_clipped(
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            align,
            color,
            buffer,
            x,
            y,
            clip,
            max_width,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_clipped_on_canvas(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        align: TextAlign,
        color: Color,
        canvas: &Canvas,
        x: u32,
        y: u32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    );

    #[allow(clippy::too_many_arguments)]
    fn render_clipped_on_canvas_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        _font_style: FontStyle,
        line_height: f32,
        align: TextAlign,
        color: Color,
        canvas: &Canvas,
        x: u32,
        y: u32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    ) {
        self.render_clipped_on_canvas(
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            align,
            color,
            canvas,
            x,
            y,
            clip,
            max_width,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_clipped_on_canvas_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        align: TextAlign,
        color: Color,
        canvas: &Canvas,
        x: u32,
        y: u32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    ) {
        self.render_clipped_on_canvas_with_font_style(
            text,
            style.font_family,
            style.font_size,
            style.font_weight,
            style.font_style,
            style.line_height,
            align,
            color,
            canvas,
            x,
            y,
            clip,
            max_width,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn selection_geometry(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        align: TextAlign,
        max_width: Option<f32>,
        anchor: (f32, f32),
        focus: (f32, f32),
    ) -> Option<TextSelectionGeometry>;

    #[allow(clippy::too_many_arguments)]
    fn selection_geometry_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        _font_style: FontStyle,
        line_height: f32,
        align: TextAlign,
        max_width: Option<f32>,
        anchor: (f32, f32),
        focus: (f32, f32),
    ) -> Option<TextSelectionGeometry> {
        self.selection_geometry(
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            align,
            max_width,
            anchor,
            focus,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn selection_geometry_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        align: TextAlign,
        max_width: Option<f32>,
        anchor: (f32, f32),
        focus: (f32, f32),
    ) -> Option<TextSelectionGeometry> {
        self.selection_geometry_with_font_style(
            text,
            style.font_family,
            style.font_size,
            style.font_weight,
            style.font_style,
            style.line_height,
            align,
            max_width,
            anchor,
            focus,
        )
    }

    fn truncate_with_ellipsis_shaped(
        &self,
        _text: &str,
        _font_family: &str,
        _font_size: f32,
        _font_weight: u16,
        _line_height: f32,
        _max_width: f32,
    ) -> Option<String> {
        None
    }

    fn truncate_with_ellipsis_shaped_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        _font_style: FontStyle,
        line_height: f32,
        max_width: f32,
    ) -> Option<String> {
        self.truncate_with_ellipsis_shaped(
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            max_width,
        )
    }

    fn truncate_with_ellipsis_shaped_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        max_width: f32,
    ) -> Option<String> {
        self.truncate_with_ellipsis_shaped_with_font_style(
            text,
            style.font_family,
            style.font_size,
            style.font_weight,
            style.font_style,
            style.line_height,
            max_width,
        )
    }

    /// Byte offsets of each visual line's start when `text` wraps at
    /// `max_width`; `None` when the backend cannot report them.
    fn wrapped_line_starts_with_text_style(
        &self,
        _text: &str,
        _style: TextPaintStyle<'_>,
        _max_width: f32,
    ) -> Option<Vec<usize>> {
        None
    }
}

impl TextRenderCache for TextRenderer {
    fn font_revisions(&self) -> TextMeasureRevisions {
        self.revisions()
    }

    fn measure_styled(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        TextRenderer::measure_styled(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            max_width,
        )
    }

    fn measure_styled_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        font_style: FontStyle,
        line_height: f32,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        TextRenderer::measure_styled_with_font_style(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            font_style,
            line_height,
            max_width,
        )
    }

    fn measure_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        TextRenderer::measure_text_style(self, text, style, max_width)
    }

    #[cfg(test)]
    #[allow(dead_code)]
    fn render_clipped(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        align: TextAlign,
        color: Color,
        buffer: &mut PixelBuffer,
        x: u32,
        y: u32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    ) {
        TextRenderer::render_clipped(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            align,
            color,
            buffer,
            x,
            y,
            clip,
            max_width,
        );
    }

    fn render_clipped_on_canvas_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        align: TextAlign,
        color: Color,
        canvas: &Canvas,
        x: u32,
        y: u32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    ) {
        TextRenderer::render_clipped_on_canvas_with_text_style(
            self, text, style, align, color, canvas, x, y, clip, max_width,
        );
    }

    #[cfg(test)]
    #[allow(dead_code)]
    fn render_clipped_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        font_style: FontStyle,
        line_height: f32,
        align: TextAlign,
        color: Color,
        buffer: &mut PixelBuffer,
        x: u32,
        y: u32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    ) {
        TextRenderer::render_clipped_with_font_style(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            font_style,
            line_height,
            align,
            color,
            buffer,
            x,
            y,
            clip,
            max_width,
        );
    }

    fn render_clipped_on_canvas(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        align: TextAlign,
        color: Color,
        canvas: &Canvas,
        x: u32,
        y: u32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    ) {
        TextRenderer::render_clipped_on_canvas(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            align,
            color,
            canvas,
            x,
            y,
            clip,
            max_width,
        );
    }

    fn render_clipped_on_canvas_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        font_style: FontStyle,
        line_height: f32,
        align: TextAlign,
        color: Color,
        canvas: &Canvas,
        x: u32,
        y: u32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    ) {
        TextRenderer::render_clipped_on_canvas_with_font_style(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            font_style,
            line_height,
            align,
            color,
            canvas,
            x,
            y,
            clip,
            max_width,
        );
    }

    fn selection_geometry(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        align: TextAlign,
        max_width: Option<f32>,
        anchor: (f32, f32),
        focus: (f32, f32),
    ) -> Option<TextSelectionGeometry> {
        TextRenderer::selection_geometry(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            align,
            max_width,
            anchor,
            focus,
        )
    }

    fn selection_geometry_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        font_style: FontStyle,
        line_height: f32,
        align: TextAlign,
        max_width: Option<f32>,
        anchor: (f32, f32),
        focus: (f32, f32),
    ) -> Option<TextSelectionGeometry> {
        TextRenderer::selection_geometry_with_font_style(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            font_style,
            line_height,
            align,
            max_width,
            anchor,
            focus,
        )
    }

    fn selection_geometry_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        align: TextAlign,
        max_width: Option<f32>,
        anchor: (f32, f32),
        focus: (f32, f32),
    ) -> Option<TextSelectionGeometry> {
        TextRenderer::selection_geometry_with_text_style(
            self, text, style, align, max_width, anchor, focus,
        )
    }

    fn truncate_with_ellipsis_shaped(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        max_width: f32,
    ) -> Option<String> {
        TextRenderer::truncate_with_ellipsis_shaped(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            max_width,
        )
    }

    fn truncate_with_ellipsis_shaped_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        font_style: FontStyle,
        line_height: f32,
        max_width: f32,
    ) -> Option<String> {
        TextRenderer::truncate_with_ellipsis_shaped_with_font_style(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            font_style,
            line_height,
            max_width,
        )
    }

    fn truncate_with_ellipsis_shaped_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        max_width: f32,
    ) -> Option<String> {
        TextRenderer::truncate_with_ellipsis_shaped_with_text_style(self, text, style, max_width)
    }

    fn wrapped_line_starts_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        max_width: f32,
    ) -> Option<Vec<usize>> {
        TextRenderer::wrapped_line_starts_with_text_style(self, text, style, max_width)
    }
}

impl TextRenderCache for SharedTextMeasurer {
    fn font_revisions(&self) -> TextMeasureRevisions {
        self.revisions()
    }

    fn measure_styled(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        SharedTextMeasurer::measure_styled(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            max_width,
        )
    }

    fn measure_styled_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        font_style: FontStyle,
        line_height: f32,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        SharedTextMeasurer::measure_styled_with_font_style(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            font_style,
            line_height,
            max_width,
        )
    }

    fn measure_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        SharedTextMeasurer::measure_text_style(self, text, style, max_width)
    }

    #[cfg(test)]
    #[allow(dead_code)]
    fn render_clipped(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        align: TextAlign,
        color: Color,
        buffer: &mut PixelBuffer,
        x: u32,
        y: u32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    ) {
        SharedTextMeasurer::render_clipped(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            align,
            color,
            buffer,
            x,
            y,
            clip,
            max_width,
        );
    }

    #[cfg(test)]
    #[allow(dead_code)]
    fn render_clipped_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        font_style: FontStyle,
        line_height: f32,
        align: TextAlign,
        color: Color,
        buffer: &mut PixelBuffer,
        x: u32,
        y: u32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    ) {
        SharedTextMeasurer::render_clipped_with_font_style(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            font_style,
            line_height,
            align,
            color,
            buffer,
            x,
            y,
            clip,
            max_width,
        );
    }

    fn render_clipped_on_canvas(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        align: TextAlign,
        color: Color,
        canvas: &Canvas,
        x: u32,
        y: u32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    ) {
        SharedTextMeasurer::render_clipped_on_canvas(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            align,
            color,
            canvas,
            x,
            y,
            clip,
            max_width,
        );
    }

    fn render_clipped_on_canvas_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        font_style: FontStyle,
        line_height: f32,
        align: TextAlign,
        color: Color,
        canvas: &Canvas,
        x: u32,
        y: u32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    ) {
        SharedTextMeasurer::render_clipped_on_canvas_with_font_style(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            font_style,
            line_height,
            align,
            color,
            canvas,
            x,
            y,
            clip,
            max_width,
        );
    }

    fn render_clipped_on_canvas_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        align: TextAlign,
        color: Color,
        canvas: &Canvas,
        x: u32,
        y: u32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    ) {
        SharedTextMeasurer::render_clipped_on_canvas_with_text_style(
            self, text, style, align, color, canvas, x, y, clip, max_width,
        );
    }

    fn selection_geometry(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        align: TextAlign,
        max_width: Option<f32>,
        anchor: (f32, f32),
        focus: (f32, f32),
    ) -> Option<TextSelectionGeometry> {
        SharedTextMeasurer::selection_geometry(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            align,
            max_width,
            anchor,
            focus,
        )
    }

    fn selection_geometry_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        font_style: FontStyle,
        line_height: f32,
        align: TextAlign,
        max_width: Option<f32>,
        anchor: (f32, f32),
        focus: (f32, f32),
    ) -> Option<TextSelectionGeometry> {
        SharedTextMeasurer::selection_geometry_with_font_style(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            font_style,
            line_height,
            align,
            max_width,
            anchor,
            focus,
        )
    }

    fn selection_geometry_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        align: TextAlign,
        max_width: Option<f32>,
        anchor: (f32, f32),
        focus: (f32, f32),
    ) -> Option<TextSelectionGeometry> {
        SharedTextMeasurer::selection_geometry_with_text_style(
            self, text, style, align, max_width, anchor, focus,
        )
    }

    fn truncate_with_ellipsis_shaped(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        max_width: f32,
    ) -> Option<String> {
        SharedTextMeasurer::truncate_with_ellipsis_shaped(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            max_width,
        )
    }

    fn truncate_with_ellipsis_shaped_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        font_style: FontStyle,
        line_height: f32,
        max_width: f32,
    ) -> Option<String> {
        SharedTextMeasurer::truncate_with_ellipsis_shaped_with_font_style(
            self,
            text,
            font_family,
            font_size,
            font_weight,
            font_style,
            line_height,
            max_width,
        )
    }

    fn truncate_with_ellipsis_shaped_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        max_width: f32,
    ) -> Option<String> {
        SharedTextMeasurer::truncate_with_ellipsis_shaped_with_text_style(
            self, text, style, max_width,
        )
    }

    fn wrapped_line_starts_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        max_width: f32,
    ) -> Option<Vec<usize>> {
        SharedTextMeasurer::wrapped_line_starts_with_text_style(self, text, style, max_width)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct EllipsisCacheEntry {
    revisions: TextMeasureRevisions,
    text: String,
    font_family: String,
    font_size: u32,
    font_weight: u16,
    font_style: FontStyle,
    letter_spacing: u32,
    line_height: u32,
    text_direction: TextDirection,
    white_space: WhiteSpace,
    language: String,
    shaping_features: String,
    max_width: u32,
    value: String,
}

impl EllipsisCacheEntry {
    fn matches(
        &self,
        revisions: TextMeasureRevisions,
        text: &str,
        font_family: &str,
        font_size: u32,
        font_weight: u16,
        font_style: FontStyle,
        letter_spacing: u32,
        line_height: u32,
        text_direction: TextDirection,
        white_space: WhiteSpace,
        language: &str,
        shaping_features: &str,
        max_width: u32,
    ) -> bool {
        self.revisions == revisions
            && self.text == text
            && self.font_family == font_family
            && self.font_size == font_size
            && self.font_weight == font_weight
            && self.font_style == font_style
            && self.letter_spacing == letter_spacing
            && self.line_height == line_height
            && self.text_direction == text_direction
            && self.white_space == white_space
            && self.language == language
            && self.shaping_features == shaping_features
            && self.max_width == max_width
    }

    fn estimated_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            .saturating_add(self.text.capacity())
            .saturating_add(self.font_family.capacity())
            .saturating_add(self.language.capacity())
            .saturating_add(self.shaping_features.capacity())
            .saturating_add(self.value.capacity())
    }
}

struct EllipsisHasher(u64);

impl Default for EllipsisHasher {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for EllipsisHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

fn ellipsis_cache_key(
    text: &str,
    style: TextPaintStyle<'_>,
    max_width: u32,
    revisions: TextMeasureRevisions,
) -> u64 {
    let mut state = EllipsisHasher::default();
    text.hash(&mut state);
    style.font_family.hash(&mut state);
    style.font_size.to_bits().hash(&mut state);
    style.font_weight.hash(&mut state);
    style.font_style.hash(&mut state);
    style.letter_spacing.to_bits().hash(&mut state);
    style.line_height.to_bits().hash(&mut state);
    style.text_direction.hash(&mut state);
    style.white_space.hash(&mut state);
    style.language.hash(&mut state);
    style.shaping_features.hash(&mut state);
    max_width.hash(&mut state);
    revisions.hash(&mut state);
    state.finish()
}

fn insert_ellipsis_cache_entry(
    cache_key: u64,
    text: &str,
    style: TextPaintStyle<'_>,
    max_width_bits: u32,
    revisions: TextMeasureRevisions,
    value: String,
) {
    if text.len() > MAX_ELLIPSIS_TEXT_BYTES
        || style.font_family.len() > MAX_ELLIPSIS_FAMILY_BYTES
        || style.language.len() > MAX_ELLIPSIS_FAMILY_BYTES
        || style.shaping_features.len() > MAX_ELLIPSIS_FAMILY_BYTES
        || value.len() > MAX_ELLIPSIS_TEXT_BYTES
    {
        return;
    }

    let entry = EllipsisCacheEntry {
        revisions,
        text: text.to_string(),
        font_family: style.font_family.to_string(),
        font_size: style.font_size.to_bits(),
        font_weight: style.font_weight,
        font_style: style.font_style,
        letter_spacing: style.letter_spacing.to_bits(),
        line_height: style.line_height.to_bits(),
        text_direction: style.text_direction,
        white_space: style.white_space,
        language: style.language.to_string(),
        shaping_features: style.shaping_features.to_string(),
        max_width: max_width_bits,
        value,
    };
    let weight = entry.estimated_bytes();
    if let Ok(mut guard) = ellipsis_cache().lock() {
        guard.insert(cache_key, entry, weight);
    }
}

impl FrontendRenderEngine {
    /// `clip` bounds the glyphs; `shadow_clip`, the clip outside the node's
    /// box, bounds its `text-shadow`s, which paint past the box like CSS.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_display_text_node(
        &self,
        node: &DisplayPaintNode,
        text: &DisplayTextPaint,
        session: &mut PixelCanvasSession<'_>,
        scale: f32,
        x: i32,
        y: i32,
        clip: ClipRect,
        shadow_clip: ClipRect,
    ) {
        let style = &node.style;
        if text.text.is_empty() {
            return;
        }

        let inset = style.padding.plus(style.border_width);
        let tx = (x + (inset.left * scale) as i32).max(0) as u32;
        let inner_width = text_room((node.paint_width() - inset.horizontal()) * scale);
        let text_style = display_text_style(style, scale);
        let effective_align =
            if style.text_direction == TextDirection::Rtl && style.text_align == TextAlign::Left {
                TextAlign::Right
            } else {
                style.text_align
            };
        if let Some(path) = &text.path {
            let path = super::backend::skia_path(&PainterPath {
                elements: super::tree::shape_path_elements(path.outline(), x, y, scale),
                ..PainterPath::default()
            });
            if let Some(path) = path {
                session.with_canvas(|canvas| {
                    let shadows = &style.text_shadows;
                    with_text_shadow_layer(canvas, shadows, scale, shadow_clip, |canvas| {
                        self.text_renderer.render_on_path(
                            &text.text, text_style, effective_align, style.color, canvas, &path,
                            clip_to_tuple(clip),
                        );
                    });
                    self.text_renderer.render_on_path(
                        &text.text, text_style, effective_align, style.color, canvas, &path,
                        clip_to_tuple(clip),
                    );
                });
            }
            return;
        }

        let inner_height = ((node.paint_height() - inset.vertical()) * scale).max(0.0);
        let display_text: std::borrow::Cow<'_, str> =
            match painted_line_limit(style, text_style, inner_height) {
                Some(1) if inner_width > 0.0 => {
                    let (text_width, _) = self
                        .text_renderer
                        .measure_text_style(&text.text, text_style, None);
                    if text_width > inner_width {
                        std::borrow::Cow::Owned(truncate_with_ellipsis_with_text_style(
                            &self.text_renderer,
                            &text.text,
                            text_style,
                            inner_width,
                        ))
                    } else {
                        std::borrow::Cow::Borrowed(text.text.as_ref())
                    }
                }
                Some(lines) if inner_width > 0.0 => clamp_lines_with_ellipsis(
                    &self.text_renderer,
                    &text.text,
                    text_style,
                    inner_width,
                    lines,
                )
                .map_or(std::borrow::Cow::Borrowed(text.text.as_ref()), std::borrow::Cow::Owned),
                _ => std::borrow::Cow::Borrowed(text.text.as_ref()),
            };

        let render_max_width = Some(inner_width);
        let ty = centered_text_origin_y_with_text_style(
            &self.text_renderer,
            &display_text,
            text_style,
            render_max_width,
            node.paint_height(),
            inset,
            scale,
            y,
        );

        if !style.text_shadows.is_empty() {
            session.with_canvas(|canvas| {
                let shadows = &style.text_shadows;
                with_text_shadow_layer(canvas, shadows, scale, shadow_clip, |canvas| {
                    self.text_renderer.render_clipped_on_canvas_with_text_style(
                        &display_text,
                        text_style,
                        effective_align,
                        style.color,
                        canvas,
                        tx,
                        ty,
                        clip_to_tuple(clip),
                        render_max_width,
                    );
                });
            });
        }

        if let Some(selection) = selection_geometry_for_display(
            &self.text_renderer,
            node,
            &display_text,
            effective_align,
            inner_width,
            text_style,
        ) {
            render_display_selection_highlights_in_session(
                self,
                &self.text_renderer,
                session,
                tx as i32,
                ty as i32,
                clip,
                node,
                &display_text,
                effective_align,
                inner_width,
                text_style,
                selection,
            );
            return;
        }

        // Hot path: text only. Routes glyph draws through the active
        // session canvas via the Skia glyph atlas.
        session.with_canvas(|canvas| {
            self.text_renderer.render_clipped_on_canvas_with_text_style(
                &display_text,
                text_style,
                effective_align,
                style.color,
                canvas,
                tx,
                ty,
                clip_to_tuple(clip),
                render_max_width,
            );
        });
    }

    pub fn render_tooltip(
        &self,
        text: &str,
        paint_x: f32,
        paint_y: f32,
        buffer: &mut PixelBuffer,
        scale: f32,
    ) {
        self.render_tooltip_clipped(text, paint_x, paint_y, buffer, scale, None);
    }

    pub fn render_tooltip_clipped(
        &self,
        text: &str,
        paint_x: f32,
        paint_y: f32,
        buffer: &mut PixelBuffer,
        scale: f32,
        clip: Option<(u32, u32, u32, u32)>,
    ) {
        self.render_tooltip_clipped_in_session(
            text,
            paint_x,
            paint_y,
            &mut PixelCanvasSession::new(buffer),
            scale,
            clip,
        );
    }

    pub fn render_tooltip_clipped_in_session(
        &self,
        text: &str,
        paint_x: f32,
        paint_y: f32,
        session: &mut PixelCanvasSession<'_>,
        scale: f32,
        clip: Option<(u32, u32, u32, u32)>,
    ) {
        let style = self.tooltip_style();
        let font_size = style.font_size * scale;
        let pad_h = (style.padding_x * scale) as i32;
        let pad_v = (style.padding_y * scale) as i32;
        let max_text_w = style.max_width * scale;
        let font_family = self.tooltip_font_family();

        let (text_w, text_h) = self.text_renderer.measure_styled(
            text,
            &font_family,
            font_size,
            style.font_weight,
            TooltipPaintStyle::LINE_HEIGHT,
            Some(max_text_w),
        );

        let box_w =
            (text_w.ceil() as i32 + pad_h * 2).min((max_text_w + pad_h as f32 * 2.0) as i32);
        let box_h = (text_h.ceil() as i32 + pad_v * 2).max((font_size + pad_v as f32 * 2.0) as i32);

        let opacity = self.tooltip_opacity();

        // Animated scale from the theme-CSS tooltip enter animation
        // (1.0 = resting size).
        let anim_scale = self.tooltip_scale().max(0.0);
        let draw_w = ((box_w as f32) * anim_scale) as i32;
        let draw_h = ((box_h as f32) * anim_scale) as i32;

        // Resolve the final (full-size) box position first, including edge
        // clamping against the full dimensions. Clamping the animated size
        // instead would pin whichever edge hits the clamp and make the box
        // appear to grow out of a corner.
        let tx_full_raw = if self.tooltip_center_x() {
            // paint_x is the horizontal center of the element; center the
            // box around it.
            ((paint_x) * scale) as i32 - box_w / 2
        } else {
            ((paint_x) * scale) as i32
        };
        let tx_full = tx_full_raw.min(session.width() as i32 - box_w - 6).max(4);
        let ty_full = ((paint_y) * scale) as i32;
        let ty_full = ty_full.min(session.height() as i32 - box_h - 6).max(4);

        // Center the animated box inside the final rect so the expand grows
        // outward from the middle — both sides move apart symmetrically.
        let tx = tx_full + (box_w - draw_w) / 2;
        let ty = ty_full + (box_h - draw_h) / 2;

        let full_clip = ClipRect {
            x: 0,
            y: 0,
            width: session.width() as i32,
            height: session.height() as i32,
        };
        let tooltip_clip = clip
            .map(|clip| {
                intersect_clip(
                    full_clip,
                    ClipRect {
                        x: clip.0 as i32,
                        y: clip.1 as i32,
                        width: clip.2 as i32,
                        height: clip.3 as i32,
                    },
                )
            })
            .unwrap_or(full_clip);
        if tooltip_clip.width <= 0 || tooltip_clip.height <= 0 {
            return;
        }

        let text_color = with_opacity(style.foreground, opacity);
        let radius = ((style.radius * scale) * anim_scale).max(0.0);
        let border_width = (style.border_width * scale).round().max(0.0) as i32;
        let chrome = self.tooltip_chrome_commands(
            &style,
            ClipRect {
                x: tx,
                y: ty,
                width: draw_w,
                height: draw_h,
            },
            radius,
            border_width,
            scale * anim_scale,
            opacity,
            tooltip_clip,
        );
        if chrome.is_empty() {
            return;
        }
        self.execute_painter_commands_in_session(session, &chrome);
        // Clip text to the scaled box so it doesn't bleed outside during grow.
        let text_clip = intersect_clip(
            tooltip_clip,
            ClipRect {
                x: tx,
                y: ty,
                width: draw_w,
                height: draw_h,
            },
        );
        let text_clip = (
            text_clip.x.max(0) as u32,
            text_clip.y.max(0) as u32,
            (text_clip.x + text_clip.width).max(0) as u32,
            (text_clip.y + text_clip.height).max(0) as u32,
        );
        session.with_canvas(|canvas| {
            self.text_renderer.render_clipped_on_canvas(
                text,
                &font_family,
                font_size,
                style.font_weight,
                TooltipPaintStyle::LINE_HEIGHT,
                TextAlign::Left,
                text_color,
                canvas,
                // Anchor the text to the final box so it stays put while the
                // centered expand clip reveals it.
                (tx_full + pad_h) as u32,
                (ty_full + pad_v) as u32,
                text_clip,
                Some(max_text_w),
            );
        });
    }

    /// Tooltip chrome around `rect`, whose border is drawn outside it. Outer shadows
    /// and the backdrop filter go straight onto the surface, so the filter
    /// reads what is already painted beneath; the fill, gradient, inset shadows and border
    /// follow in an isolated layer so rounded edges antialias against
    /// transparency. `metric_scale` scales shadow and filter lengths. Empty
    /// when nothing is visible inside `clip`.
    #[allow(clippy::too_many_arguments)]
    fn tooltip_chrome_commands(
        &self,
        style: &TooltipPaintStyle,
        rect: ClipRect,
        radius: f32,
        border_width: i32,
        metric_scale: f32,
        opacity: f32,
        clip: ClipRect,
    ) -> Vec<PainterCommand> {
        let border = with_opacity(style.border, opacity);
        let border_width = if border.a == 0 { 0 } else { border_width };
        let outer = ClipRect {
            x: rect.x - border_width,
            y: rect.y - border_width,
            width: rect.width + border_width * 2,
            height: rect.height + border_width * 2,
        };
        // `border-radius` rounds the outer edge, as in CSS, so a square box
        // keeps square outer corners whatever its border width.
        let outer_radius = if radius > 0.0 {
            radius + border_width as f32
        } else {
            0.0
        };
        let outer_radii = Corners::all(outer_radius);
        let layer = intersect_clip(outer, clip);
        if layer.width <= 0 || layer.height <= 0 {
            return Vec::new();
        }
        let mut commands = Vec::new();
        let shadows = |inset, rect, radii| {
            style
                .shadows
                .iter()
                .rev()
                .filter(move |shadow| !shadow.is_none() && shadow.inset == inset)
                .map(move |shadow| PainterCommand::DrawShadow {
                    rect,
                    radii,
                    shadow: BoxShadow {
                        color: with_opacity(shadow.color, opacity),
                        ..scaled_shadow(*shadow, metric_scale)
                    },
                    clip,
                })
        };
        commands.extend(shadows(false, outer, outer_radii));
        if !style.backdrop.is_none() && opacity > 0.0 {
            let filter = VisualFilter {
                blur_radius: style.backdrop.blur_radius * metric_scale,
                refract_depth: style.backdrop.refract_depth * metric_scale,
                refract_edge: style.backdrop.refract_edge * metric_scale,
                ..style.backdrop
            };
            if filter.blur_radius > 0.0 || filter.grain > 0.0 {
                commands.push(PainterCommand::ApplyFilter {
                    rect: outer,
                    radii: outer_radii,
                    filter: PainterFilter::Backdrop(
                        VisualFilter {
                            refract: false,
                            ..filter
                        },
                        None,
                    ),
                    clip,
                });
            }
            // Under compositor glass the compositor draws the edge itself.
            if filter.has_refraction()
                && filter.refract_edge > 0.0
                && !self.backdrop_frame().compositor_glass
            {
                commands.push(PainterCommand::DrawGlassRim {
                    rect: outer,
                    radii: outer_radii,
                    filter,
                    clip,
                });
            }
        }
        commands.push(PainterCommand::PushLayer(PainterLayer::isolated(
            layer,
            1.0,
            PainterBlendMode::SrcOver,
        )));
        let inner_radii = Corners::all(radius.max(0.0));
        commands.push(PainterCommand::DrawRoundedRect {
            rect,
            radii: inner_radii,
            paint: PainterPaint::fill(with_opacity(style.background, opacity)),
            clip,
        });
        if let Some((from, to)) = style.background_gradient {
            commands.push(PainterCommand::DrawLinearGradient {
                gradient: PainterLinearGradient {
                    intermediate: Vec::new(),
                    from: with_opacity(from, opacity),
                    to: with_opacity(to, opacity),
                },
                rect,
                radii: inner_radii,
                clip,
            });
        }
        commands.extend(shadows(true, rect, inner_radii));
        if border_width > 0 {
            commands.push(PainterCommand::DrawBorder {
                rect: outer,
                radii: outer_radii,
                widths: Edges::all(border_width as f32),
                paint: PainterPaint::fill(border),
                clip,
            });
        }
        commands.push(PainterCommand::PopLayer);
        commands
    }

    /// Draws a small key cap in a corner of each hinted control, styled like a
    /// tooltip so every theme restyles it. `clip` limits painting to a damage
    /// rectangle in device pixels.
    pub fn render_key_hints_in_session(
        &self,
        hints: &[KeyHint],
        corner: KeyHintCorner,
        session: &mut PixelCanvasSession<'_>,
        scale: f32,
        clip: Option<(u32, u32, u32, u32)>,
    ) {
        let style = self.tooltip_style();
        let font_family = self.tooltip_font_family();
        let font_size = (style.font_size * 0.85 * scale).max(8.0);
        let pad_h = (3.0 * scale).round() as i32;
        let pad_v = (1.0 * scale).round() as i32;
        let inset = (2.0 * scale).round() as i32;
        let surface = ClipRect {
            x: 0,
            y: 0,
            width: session.width() as i32,
            height: session.height() as i32,
        };
        let paint_clip = clip
            .map(|clip| {
                intersect_clip(
                    surface,
                    ClipRect {
                        x: clip.0 as i32,
                        y: clip.1 as i32,
                        width: clip.2 as i32,
                        height: clip.3 as i32,
                    },
                )
            })
            .unwrap_or(surface);
        if paint_clip.width <= 0 || paint_clip.height <= 0 {
            return;
        }
        for hint in hints {
            let (text_w, text_h) = self.text_renderer.measure_styled(
                &hint.label,
                &font_family,
                font_size,
                style.font_weight,
                TooltipPaintStyle::LINE_HEIGHT,
                None,
            );
            let box_w = text_w.ceil() as i32 + pad_h * 2;
            let box_h = (text_h.ceil() as i32 + pad_v * 2).max(font_size as i32);
            let (left, top) = (
                (hint.x * scale).round() as i32,
                (hint.y * scale).round() as i32,
            );
            let (width, height) = (
                (hint.width * scale).round() as i32,
                (hint.height * scale).round() as i32,
            );
            let x = if corner.is_right() {
                left + width - box_w - inset
            } else {
                left + inset
            }
            .max(0);
            let y = if corner.is_bottom() {
                top + height - box_h - inset
            } else {
                top + inset
            }
            .max(0);
            let rect = ClipRect {
                x,
                y,
                width: box_w,
                height: box_h,
            };
            let visible = intersect_clip(rect, paint_clip);
            if visible.width <= 0 || visible.height <= 0 {
                continue;
            }
            let commands = self.tooltip_chrome_commands(
                &style,
                rect,
                style.radius * scale,
                (style.border_width * scale).round().max(0.0) as i32,
                scale,
                1.0,
                paint_clip,
            );
            self.execute_painter_commands_in_session(session, &commands);
            let text_clip = (
                visible.x.max(0) as u32,
                visible.y.max(0) as u32,
                (visible.x + visible.width).max(0) as u32,
                (visible.y + visible.height).max(0) as u32,
            );
            session.with_canvas(|canvas| {
                self.text_renderer.render_clipped_on_canvas(
                    &hint.label,
                    &font_family,
                    font_size,
                    style.font_weight,
                    TooltipPaintStyle::LINE_HEIGHT,
                    TextAlign::Left,
                    style.foreground,
                    canvas,
                    (x + pad_h) as u32,
                    (y + pad_v) as u32,
                    text_clip,
                    None,
                );
            });
        }
    }
}

/// Paints the shadows `draw`'s glyphs cast, without the glyphs: `draw` runs
/// inside a layer whose filter keeps only the offset, blurred, recoloured
/// copies. The first shadow ends on top, as in CSS.
fn with_text_shadow_layer(
    canvas: &Canvas,
    shadows: &[mesh_core_elements::TextShadow],
    scale: f32,
    clip: ClipRect,
    draw: impl FnOnce(&Canvas),
) {
    if clip.width <= 0 || clip.height <= 0 {
        return;
    }
    let layers = shadows
        .iter()
        .rev()
        .filter(|shadow| shadow.paints())
        .map(|shadow| {
            let sigma = if shadow.blur_radius > 0.0 {
                super::backend::blur_radius_to_sigma(shadow.blur_radius * scale)
            } else {
                0.0
            };
            let color = shadow.color;
            skia_safe::image_filters::drop_shadow_only(
                (shadow.offset_x * scale, shadow.offset_y * scale),
                (sigma, sigma),
                skia_safe::Color::from_argb(color.a, color.r, color.g, color.b),
                None,
                None,
                None,
            )
        })
        .collect::<Vec<_>>();
    let filter = match layers.len() {
        0 => return,
        1 => layers.into_iter().next().flatten(),
        _ => skia_safe::image_filters::merge(layers, None),
    };
    let Some(filter) = filter else {
        return;
    };
    let save_count = canvas.save();
    canvas.clip_rect(
        skia_safe::Rect::from_xywh(
            clip.x as f32,
            clip.y as f32,
            clip.width as f32,
            clip.height as f32,
        ),
        None,
        false,
    );
    let mut paint = skia_safe::Paint::default();
    paint.set_image_filter(filter);
    canvas.save_layer(&skia_safe::canvas::SaveLayerRec::default().paint(&paint));
    draw(canvas);
    canvas.restore_to_count(save_count);
}

fn with_opacity(color: Color, opacity: f32) -> Color {
    Color {
        a: (color.a as f32 * opacity) as u8,
        ..color
    }
}

/// A control that has a key binding, in surface logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyHint {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub label: String,
}

/// Which corner of its control a key hint sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyHintCorner {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

impl KeyHintCorner {
    /// Parses `top-right` and friends; anything else is the default corner.
    pub fn parse(source: &str) -> Self {
        match source.trim() {
            "top-left" => Self::TopLeft,
            "bottom-left" => Self::BottomLeft,
            "bottom-right" => Self::BottomRight,
            _ => Self::TopRight,
        }
    }

    fn is_right(self) -> bool {
        matches!(self, Self::TopRight | Self::BottomRight)
    }

    fn is_bottom(self) -> bool {
        matches!(self, Self::BottomLeft | Self::BottomRight)
    }
}

#[cfg(test)]
fn centered_text_origin_y(
    renderer: &impl TextRenderCache,
    text: &str,
    font_family: &str,
    font_size: f32,
    font_weight: u16,
    line_height: f32,
    max_width: Option<f32>,
    layout_height: f32,
    padding: Edges,
    scale: f32,
    y: i32,
) -> u32 {
    centered_text_origin_y_with_font_style(
        renderer,
        text,
        font_family,
        font_size,
        font_weight,
        FontStyle::Normal,
        line_height,
        max_width,
        layout_height,
        padding,
        scale,
        y,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn centered_text_origin_y_with_font_style(
    renderer: &impl TextRenderCache,
    text: &str,
    font_family: &str,
    font_size: f32,
    font_weight: u16,
    font_style: FontStyle,
    line_height: f32,
    max_width: Option<f32>,
    layout_height: f32,
    padding: Edges,
    scale: f32,
    y: i32,
) -> u32 {
    let (_, measured_height) = renderer.measure_styled_with_font_style(
        text,
        font_family,
        font_size,
        font_weight,
        font_style,
        line_height,
        max_width,
    );
    let text_height = measured_height.max((font_size).max(8.0));
    (y + line_box_top(layout_height, padding, text_height, scale).round() as i32).max(0) as u32
}

fn centered_text_origin_y_with_text_style(
    renderer: &impl TextRenderCache,
    text: &str,
    style: TextPaintStyle<'_>,
    max_width: Option<f32>,
    layout_height: f32,
    padding: Edges,
    scale: f32,
    y: i32,
) -> u32 {
    let (_, measured_height) = renderer.measure_text_style(text, style, max_width);
    let text_height = measured_height.max((style.font_size).max(8.0));
    (y + line_box_top(layout_height, padding, text_height, scale).round() as i32).max(0) as u32
}

/// Where text `text_height` device pixels tall starts below the top of a box
/// `layout_height` tall: centred in the content box. Glyphs are clipped to the
/// box, so text taller than the content box moves up into the top padding
/// until its descenders fit inside the box, instead of overflowing it as CSS
/// would.
pub(super) fn line_box_top(layout_height: f32, padding: Edges, text_height: f32, scale: f32) -> f32 {
    let inner_height = ((layout_height - padding.vertical()) * scale).max(0.0);
    let content_top = padding.top * scale;
    let room = inner_height - text_height;
    if room >= 0.0 {
        content_top + room / 2.0
    } else {
        content_top.min(layout_height * scale - text_height).max(0.0)
    }
}

#[cfg(test)]
pub(super) fn truncate_with_ellipsis(
    renderer: &impl TextRenderCache,
    text: &str,
    font_family: &str,
    font_size: f32,
    font_weight: u16,
    line_height: f32,
    max_width: f32,
) -> String {
    truncate_with_ellipsis_with_text_style(
        renderer,
        text,
        TextPaintStyle {
            font_family,
            font_size,
            font_weight,
            font_style: FontStyle::Normal,
            letter_spacing: 0.0,
            line_height,
            text_direction: TextDirection::Ltr,
            white_space: WhiteSpace::Normal,
            language: "",
            shaping_features: "",
        },
        max_width,
    )
}

/// The most lines a text node paints, the last ending in an ellipsis when
/// more text follows: its `line-clamp` (at most the lines its content box
/// holds), or one line for `text-overflow: ellipsis` or unwrapped text.
fn painted_line_limit(
    style: &DisplayPaintStyle,
    text_style: TextPaintStyle<'_>,
    inner_height: f32,
) -> Option<usize> {
    let ellipsis = style.text_overflow == TextOverflow::Ellipsis;
    let Some(clamp) = style.line_clamp else {
        return ellipsis.then_some(1);
    };
    if style.white_space == WhiteSpace::Nowrap {
        return Some(1);
    }
    // Matches the line box the text engine lays out.
    let line = (text_style.font_size * text_style.line_height.max(1.0)).max(1.0);
    let fitting = ((inner_height + 0.5) / line).floor().max(1.0) as usize;
    Some((clamp as usize).min(fitting))
}

/// `text` cut to its first `max_lines` lines at `max_width`, the last line
/// holding as much of the remaining paragraph as fits before an ellipsis.
/// `None` when the text already fits or its line starts are unknown.
fn clamp_lines_with_ellipsis(
    renderer: &impl TextRenderCache,
    text: &str,
    style: TextPaintStyle<'_>,
    max_width: f32,
    max_lines: usize,
) -> Option<String> {
    let starts = renderer.wrapped_line_starts_with_text_style(text, style, max_width)?;
    if starts.len() <= max_lines {
        return None;
    }
    let last = starts[max_lines - 1];
    let paragraph_end = text[last..]
        .find(['\r', '\n'])
        .map_or(text.len(), |offset| last + offset);
    let tail = truncate_with_ellipsis_with_text_style(
        renderer,
        text[last..paragraph_end].trim_end(),
        style,
        max_width,
    );
    // The kept lines end at a hard break so they wrap exactly as before.
    let head = text[..last].trim_end();
    if head.is_empty() {
        return Some(tail);
    }
    Some(format!("{head}\n{tail}"))
}

fn truncate_with_ellipsis_with_text_style(
    renderer: &impl TextRenderCache,
    text: &str,
    style: TextPaintStyle<'_>,
    max_width: f32,
) -> String {
    let font_size_bits = style.font_size.to_bits();
    let max_width_bits = max_width.to_bits();
    let revisions = renderer.font_revisions();
    let cache_key = ellipsis_cache_key(text, style, max_width_bits, revisions);
    let cache = ellipsis_cache();
    if let Ok(mut guard) = cache.lock()
        && let Some(cached) = guard.get(&cache_key)
        && cached.matches(
            revisions,
            text,
            style.font_family,
            font_size_bits,
            style.font_weight,
            style.font_style,
            style.letter_spacing.to_bits(),
            style.line_height.to_bits(),
            style.text_direction,
            style.white_space,
            style.language,
            style.shaping_features,
            max_width_bits,
        )
    {
        return cached.value.clone();
    }

    const ELLIPSIS: &str = "…";
    let (ellipsis_width, _) = renderer.measure_text_style(ELLIPSIS, style, None);
    let target = (max_width - ellipsis_width).max(0.0);
    let char_count = text.chars().count();

    if char_count == 0 {
        return ELLIPSIS.to_string();
    }

    if let Some(output) =
        renderer.truncate_with_ellipsis_shaped_with_text_style(text, style, max_width)
    {
        insert_ellipsis_cache_entry(
            cache_key,
            text,
            style,
            max_width_bits,
            revisions,
            output.clone(),
        );
        return output;
    }

    let mut low = 0usize;
    let mut high = char_count;
    let mut boundaries: Vec<usize> = text.char_indices().map(|(index, _)| index).collect();
    boundaries.push(text.len());
    while low < high {
        let mid = (low + high) / 2;
        let split = boundaries[mid];
        let truncated = &text[..split];
        let (width, _) = renderer.measure_text_style(truncated, style, None);
        if width <= target {
            low = mid + 1;
        } else {
            high = mid;
        }
    }

    let best = low.saturating_sub(1);
    let split = boundaries[best];
    let mut output = String::with_capacity(split + ELLIPSIS.len());
    output.push_str(&text[..split]);
    output.push_str(ELLIPSIS);
    insert_ellipsis_cache_entry(
        cache_key,
        text,
        style,
        max_width_bits,
        revisions,
        output.clone(),
    );
    output
}

fn selection_geometry_for_display(
    renderer: &impl TextRenderCache,
    node: &DisplayPaintNode,
    display_text: &str,
    align: TextAlign,
    inner_width: f32,
    text_style: TextPaintStyle<'_>,
) -> Option<(TextSelectionGeometry, Color, Color)> {
    let style = &node.style;
    if display_text.is_empty()
        || style.text_overflow == TextOverflow::Ellipsis
        || style.line_clamp.is_some()
        || style.overflow_x != Overflow::Visible
        || style.overflow_y != Overflow::Visible
    {
        return None;
    }

    let selection = match &node.content {
        crate::display_list::DisplayPaintContent::Text(text) => text.selection?,
        _ => return None,
    };

    let geometry = renderer.selection_geometry_with_text_style(
        display_text,
        text_style,
        align,
        Some(inner_width),
        (
            selection.anchor_x - selection.text_x,
            selection.anchor_y - selection.text_y,
        ),
        (
            selection.focus_x - selection.text_x,
            selection.focus_y - selection.text_y,
        ),
    )?;

    if geometry.highlights.is_empty() {
        return None;
    }

    Some((geometry, selection.background, selection.foreground))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain_style() -> TextPaintStyle<'static> {
        TextPaintStyle {
            font_family: "Inter",
            font_size: 14.0,
            font_weight: 400,
            font_style: FontStyle::Normal,
            letter_spacing: 0.0,
            line_height: 1.4,
            text_direction: TextDirection::Ltr,
            white_space: WhiteSpace::Normal,
            language: "",
            shaping_features: "",
        }
    }

    #[test]
    fn an_ellipsis_is_cut_again_when_the_family_means_another_font() {
        let renderer = TextRenderer::new();
        let text = "iiiiiiii WWWWWWWW iiiiiiii WWWWWWWW";
        let style = TextPaintStyle {
            font_family: "interface",
            ..plain_style()
        };
        let mut cuts = Vec::new();
        for family in ["DejaVu Sans", "DejaVu Sans Mono"] {
            renderer.set_font_aliases([("interface".to_string(), family.to_string())].into());
            let shaped = renderer
                .truncate_with_ellipsis_shaped_with_text_style(text, style, 120.0)
                .expect("the text is far wider than 120px");
            assert_eq!(
                truncate_with_ellipsis_with_text_style(&renderer, text, style, 120.0),
                shaped,
                "{family}"
            );
            cuts.push(shaped);
        }
        if cuts[0] == cuts[1] {
            eprintln!("skipped: the DejaVu fonts are not installed");
        }
    }

    #[test]
    fn a_line_clamp_ends_its_last_kept_line_in_an_ellipsis() {
        let renderer = TextRenderer::new();
        let style = plain_style();
        let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
        let (width, _) = renderer.measure_text_style("alpha beta gamma", style, None);
        let max_width = width.ceil() + 2.0;
        let (_, full_height) = renderer.measure_text_style(text, style, Some(max_width));
        let line = 14.0 * 1.4;
        assert!(full_height > 2.5 * line, "fixture must wrap past two lines");

        let clamped = clamp_lines_with_ellipsis(&renderer, text, style, max_width, 2)
            .expect("text longer than two lines is clamped");

        assert!(clamped.starts_with("alpha beta"), "{clamped:?}");
        assert!(clamped.ends_with('…'), "{clamped:?}");
        assert_eq!(clamped.matches('\n').count(), 1, "{clamped:?}");
        let (_, height) = renderer.measure_text_style(&clamped, style, Some(max_width));
        assert!(height < 2.5 * line, "clamped text paints two lines: {clamped:?}");
        assert_eq!(
            clamp_lines_with_ellipsis(&renderer, "alpha", style, max_width, 2),
            None
        );
    }

    #[test]
    fn line_box_top_centres_in_the_content_box_and_overflows_into_the_padding() {
        let padding = Edges { top: 4.0, bottom: 4.0, left: 0.0, right: 0.0 };
        assert_eq!(line_box_top(40.0, padding, 16.0, 1.0), 12.0);
        assert_eq!(line_box_top(20.0, padding, 12.0, 1.0), 4.0);
        assert_eq!(line_box_top(20.0, padding, 18.0, 1.0), 2.0);
        assert_eq!(line_box_top(20.0, padding, 36.0, 2.0), 4.0);
        assert_eq!(line_box_top(20.0, padding, 30.0, 1.0), 0.0);
    }

    #[test]
    fn centered_text_origin_offsets_short_text_inside_tall_box() {
        let renderer = TextRenderer::new();
        let top = centered_text_origin_y(
            &renderer,
            "Label",
            "Inter",
            14.0,
            400,
            1.4,
            None,
            60.0,
            Edges::zero(),
            1.0,
            10,
        );

        assert!(top > 10, "text should be vertically centered, got y={top}");
        assert!(
            top < 35,
            "text should remain inside the upper half of the box, got y={top}"
        );
    }

    #[test]
    fn truncate_with_ellipsis_appends_ellipsis_for_short_space() {
        let renderer = TextRenderer::new();
        let text = "hello world";
        let (char_width, _) = renderer.measure_styled("h", "Inter", 14.0, 400, 1.4, None);
        let (ellipsis_width, _) = renderer.measure_styled("…", "Inter", 14.0, 400, 1.4, None);
        let max_width = char_width + ellipsis_width;

        let truncated = truncate_with_ellipsis(&renderer, text, "Inter", 14.0, 400, 1.4, max_width);

        let prefix = truncated
            .strip_suffix("…")
            .expect("truncated text should include ellipsis");
        assert!(!prefix.is_empty());
        assert!(text.starts_with(prefix));
        let (truncated_width, _) =
            renderer.measure_styled(&truncated, "Inter", 14.0, 400, 1.4, None);
        assert!(truncated_width <= max_width);
    }

    #[test]
    fn truncate_with_ellipsis_handles_non_ascii_boundaries() {
        let renderer = TextRenderer::new();
        let text = "😊😊😊";
        let (char_width, _) = renderer.measure_styled("😊", "Inter", 14.0, 400, 1.4, None);
        let (ellipsis_width, _) = renderer.measure_styled("…", "Inter", 14.0, 400, 1.4, None);
        let max_width = char_width + ellipsis_width;

        let truncated = truncate_with_ellipsis(&renderer, text, "Inter", 14.0, 400, 1.4, max_width);

        assert_eq!(truncated, "😊…");
        let (truncated_width, _) =
            renderer.measure_styled(&truncated, "Inter", 14.0, 400, 1.4, None);
        assert!(truncated_width <= max_width);
    }

    #[test]
    fn truncate_with_ellipsis_empty_text_returns_ellipsis() {
        let renderer = TextRenderer::new();
        let truncated = truncate_with_ellipsis(&renderer, "", "Inter", 14.0, 400, 1.4, 20.0);
        assert_eq!(truncated, "…");
    }

    #[test]
    fn truncate_with_ellipsis_uses_single_shaped_layout_for_text() {
        let renderer = TextRenderer::new();
        let text = "single shaped layout cache proof for ellipsis truncation";
        let (char_width, _) = renderer.measure_styled("s", "Inter", 14.0, 400, 1.4, None);
        let (ellipsis_width, _) = renderer.measure_styled("…", "Inter", 14.0, 400, 1.4, None);
        let max_width = char_width * 12.0 + ellipsis_width;

        renderer.reset_cache_metrics();
        let truncated = truncate_with_ellipsis(&renderer, text, "Inter", 14.0, 400, 1.4, max_width);

        assert!(truncated.ends_with("…"));
        let metrics = renderer.cache_metrics();
        assert!(
            metrics.layout_misses <= 1,
            "expected one shaped miss for the full text, got {metrics:?}"
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_display_selection_highlights_in_session(
    paint_engine: &FrontendRenderEngine,
    renderer: &impl TextRenderCache,
    session: &mut PixelCanvasSession<'_>,
    tx: i32,
    ty: i32,
    clip: ClipRect,
    node: &DisplayPaintNode,
    display_text: &str,
    align: TextAlign,
    inner_width: f32,
    text_style: TextPaintStyle<'_>,
    selection: (TextSelectionGeometry, Color, Color),
) {
    let style = &node.style;
    let (selection_geometry, selection_background, selection_foreground) = selection;

    session.with_canvas(|canvas| {
        renderer.render_clipped_on_canvas_with_text_style(
            display_text,
            text_style,
            align,
            style.color,
            canvas,
            tx.max(0) as u32,
            ty.max(0) as u32,
            clip_to_tuple(clip),
            Some(inner_width),
        );
    });

    for highlight in &selection_geometry.highlights {
        let rect = ClipRect {
            x: tx + highlight.x.round() as i32,
            y: ty + highlight.y.round() as i32,
            width: highlight.width.ceil() as i32,
            height: highlight.height.ceil() as i32,
        };
        let highlight_clip = intersect_clip(clip, rect);
        paint_engine.fill_rect_clipped_in_session(
            session,
            rect,
            selection_background,
            highlight_clip,
        );
        session.with_canvas(|canvas| {
            renderer.render_clipped_on_canvas_with_text_style(
                display_text,
                text_style,
                align,
                selection_foreground,
                canvas,
                tx.max(0) as u32,
                ty.max(0) as u32,
                clip_to_tuple(highlight_clip),
                Some(inner_width),
            );
        });
    }
}
