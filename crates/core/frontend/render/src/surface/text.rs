//! Text measurement and rendering for the frontend render engine.

use super::glyph_pages::{GlyphPages, MAX_PAGED_GLYPH, PageSlot};
use super::{PixelBuffer, PixelCanvasSession, checked_pixel_bytes};
use cosmic_text::{
    Align, Attrs, AttrsOwned, Buffer, BufferLine, CacheKey, Cursor, Family, FamilyOwned,
    FontSystem, LayoutGlyph, LayoutLine, Metrics, PhysicalGlyph, Renderer, Shaping,
    Style as CosmicStyle, SwashCache, SwashContent, Weight, Wrap,
};
use mesh_core_elements::Color;
use mesh_core_elements::lru::ByteLruCache;
use mesh_core_elements::style::{
    FontMetrics, FontMetricsQuery, FontStyle, TextAlign, TextDirection, WhiteSpace,
};
use mesh_core_elements::{TextMeasureContext, TextMeasureRevisions};
use mesh_core_resources::resource_revision;
use skia_safe::{
    AlphaType, Canvas, ColorType, Data, ImageInfo, Paint, Path, PathMeasure, Rect, SamplingOptions,
    canvas::SrcRectConstraint, images,
};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::mem::size_of;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

const TEXT_LAYOUT_CACHE_CAPACITY: usize = 512;
const TEXT_LAYOUT_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_TEXT_LAYOUT_TEXT_BYTES: usize = 4 * 1024 * 1024;
const MAX_TEXT_LAYOUT_FAMILY_BYTES: usize = 4096;
const TEXT_LAYOUT_LINE_OVERHEAD_BYTES: usize = 512;
const TEXT_LAYOUT_ATTRIBUTE_SPAN_OVERHEAD_BYTES: usize = 512;
const TEXT_LAYOUT_GLYPH_OVERHEAD_BYTES: usize = size_of::<LayoutGlyph>() + 16 * size_of::<usize>();
const GLYPH_ATLAS_CAPACITY: usize = 2048;
const GLYPH_ATLAS_MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_GLYPH_ATLAS_DIMENSION: u32 = 4096;
const NAMED_FONT_AVAILABILITY_CACHE_CAPACITY: usize = 128;
const NAMED_FONT_AVAILABILITY_CACHE_MAX_BYTES: usize = 32 * 1024;
static TEXT_FONT_GENERATION: AtomicU64 = AtomicU64::new(1);

fn next_text_font_generation() -> u64 {
    TEXT_FONT_GENERATION.fetch_add(1, AtomicOrdering::Relaxed)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct NamedFontAvailabilityKey {
    family: String,
    resource_revision: u64,
}

struct GlyphAtlasEntry {
    image: skia_safe::Image,
    /// Where the glyph also lives in a shared page, drawn from there once a
    /// page snapshot covers it.
    slot: Option<PageSlot>,
    placement_left: i32,
    placement_top: i32,
    is_color: bool,
    bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphAtlasKey {
    resource_revision: u64,
    cache_key: CacheKey,
}

thread_local! {
    /// Cached Skia images for rasterized glyph masks. The font generation
    /// keeps a font-catalog replacement from reusing an image made
    /// by an older FontSystem, even if cosmic-text reuses the same glyph ID.
    /// `Option` lets us cache "this glyph rasterizes to nothing" (e.g.
    /// spaces) so we skip the swash lookup next time.
    static GLYPH_ATLAS: RefCell<ByteLruCache<GlyphAtlasKey, Option<GlyphAtlasEntry>>> =
        RefCell::new(ByteLruCache::new(GLYPH_ATLAS_CAPACITY, GLYPH_ATLAS_MAX_BYTES));
    /// Page images the atlas entries' slots point into. Cleared together
    /// with `GLYPH_ATLAS`, so no live entry refers to a reused cell.
    static GLYPH_PAGES: RefCell<GlyphPages> = RefCell::new(GlyphPages::default());
    static NAMED_FONT_AVAILABILITY: RefCell<ByteLruCache<NamedFontAvailabilityKey, bool>> =
        RefCell::new(ByteLruCache::new(
            NAMED_FONT_AVAILABILITY_CACHE_CAPACITY,
            NAMED_FONT_AVAILABILITY_CACHE_MAX_BYTES,
        ));
    static STATIC_FACE_WEIGHTS: RefCell<ByteLruCache<NamedFontAvailabilityKey, Vec<u16>>> =
        RefCell::new(ByteLruCache::new(
            NAMED_FONT_AVAILABILITY_CACHE_CAPACITY,
            NAMED_FONT_AVAILABILITY_CACHE_MAX_BYTES,
        ));
}

pub struct TextRenderer {
    engine: RefCell<TextEngine>,
}

struct TextEngine {
    /// Holds no fonts until [`Self::ensure_font_system`] runs or a database
    /// is set: [`FontSystem::new`] scans every system font, and the shell sets
    /// its own database before the first frame.
    font_system: FontSystem,
    font_system_loaded: bool,
    /// The database as published, before cosmic-text mapped any face's file.
    /// Rebuilding the font system from it drops every loaded face while
    /// keeping face IDs, so shaped layouts and glyph images stay valid.
    published_database: Option<fontdb::Database>,
    locale: String,
    font_aliases: HashMap<String, String>,
    /// Alias maps seen since `measurer_base` last changed; an index is that
    /// map's stable id. Surfaces of modules with different font overrides
    /// paint in turn, so switching back must find its earlier layouts.
    alias_sets: Vec<HashMap<String, String>>,
    alias_set_id: u64,
    /// Identifies the content of `font_aliases` in any renderer or thread.
    alias_fingerprint: u64,
    rasterizers: GlyphRasterizers,
    layout_cache: ByteLruCache<u64, TextLayoutEntry>,
    /// The cache key last stored for each shape key, so a width change
    /// re-wraps shaped text instead of shaping it again.
    shape_index: HashMap<u64, u64>,
    /// Key of the layout `take_layout` last returned from the cache. The
    /// caller stores the buffer back, so reusing the key avoids reallocating
    /// its strings on every hit.
    parked_key: Option<(u64, TextLayoutKey)>,
    /// Generation of this renderer's font database, independent of icon updates.
    resource_revision: u64,
    /// Bumped when the font system changes; [`Self::measurer_revision`] is
    /// derived from it and the active alias set.
    measurer_base: u64,
    measurer_revision: u64,
    metrics: TextCacheMetrics,
    /// Face metrics read for the current [`Self::measurer_revision`].
    font_metrics: HashMap<FontMetricsKey, FontMetrics>,
    font_metrics_revision: u64,
}

/// Family, weight and whether the face is italic.
type FontMetricsKey = (String, u16, bool);

/// File-backed faces the text engine keeps loaded across an idle release.
/// A surface's own text uses a handful; a fallback scan loads every face.
const RETAINED_FONT_FACES_MAX: usize = 32;

/// Alias sets interned per measurer base before the table restarts.
const MAX_ALIAS_SETS: u64 = 64;

thread_local! {
    static RENDERER: RefCell<TextRenderer> = RefCell::new(TextRenderer::new());
}

/// Let style resolution size `ch`, `ex` and `font-size-adjust` from the fonts
/// text is drawn with.
pub fn install_font_metrics() {
    mesh_core_elements::style::set_font_metrics_source(|query| {
        RENDERER.with(|renderer| renderer.borrow().font_metrics(query))
    });
}

pub struct SharedTextMeasurer;

/// The complete text style carried from display-list paint into shaping.
/// Keeping this as one record prevents a paint caller from accidentally
/// measuring or rendering with a subset of the style that identifies its
/// cached layout.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TextPaintStyle<'a> {
    pub(crate) font_family: &'a str,
    pub(crate) font_size: f32,
    pub(crate) font_weight: u16,
    pub(crate) font_style: FontStyle,
    pub(crate) letter_spacing: f32,
    pub(crate) line_height: f32,
    pub(crate) text_direction: TextDirection,
    pub(crate) white_space: WhiteSpace,
    pub(crate) language: &'a str,
    pub(crate) shaping_features: &'a str,
}

impl<'a> TextPaintStyle<'a> {
    pub(crate) fn context(self, text: &'a str, max_width: Option<f32>) -> TextMeasureContext<'a> {
        TextMeasureContext {
            text,
            font_family: self.font_family,
            font_size: self.font_size,
            font_weight: self.font_weight,
            font_style: self.font_style,
            letter_spacing: self.letter_spacing,
            line_height: self.line_height,
            text_direction: self.text_direction,
            white_space: self.white_space,
            max_lines: None,
            language: self.language,
            shaping_features: self.shaping_features,
            max_width,
            revisions: TextMeasureRevisions::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TextCacheMetrics {
    pub layout_hits: u64,
    pub layout_misses: u64,
    /// Misses served by re-wrapping a layout of the same text at another width.
    pub layout_rewraps: u64,
    pub layout_invalidations: u64,
    pub shaped_entries: u64,
    pub layout_cache_bytes: u64,
    pub layout_cache_max_bytes: u64,
    pub glyph_cache_active: bool,
    pub shaping_micros: u64,
}

/// The inputs a cached layout was shaped from, kept to confirm a hash match.
struct TextLayoutKey {
    resource_revision: u64,
    measurer_revision: u64,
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
    max_width: Option<u32>,
    align: TextAlign,
}

struct TextLayoutEntry {
    key: TextLayoutKey,
    buffer: Buffer,
}

struct TextLayoutHasher(u64);

impl Default for TextLayoutHasher {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for TextLayoutHasher {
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

#[derive(Debug, Clone, Copy)]
struct TextLayoutParams<'a> {
    text: &'a str,
    font_family: &'a str,
    font_size: u32,
    font_weight: u16,
    font_style: FontStyle,
    letter_spacing: u32,
    line_height: u32,
    text_direction: TextDirection,
    white_space: WhiteSpace,
    language: &'a str,
    shaping_features: &'a str,
    max_width: Option<u32>,
    align: TextAlign,
    cache_key: u64,
    /// `cache_key` without the width, shared by every wrap of the same text.
    shape_key: u64,
    resource_revision: u64,
    measurer_revision: u64,
}

impl<'a> TextLayoutParams<'a> {
    fn from_context(
        context: &TextMeasureContext<'a>,
        align: TextAlign,
        resource_revision: u64,
        measurer_revision: u64,
    ) -> Self {
        let font_size = context.font_size.to_bits();
        let line_height = context.line_height.to_bits();
        let letter_spacing = context.letter_spacing.to_bits();
        let max_width = context.max_width.map(f32::to_bits);
        let key = |max_width| {
            text_layout_cache_key(
                context.text,
                context.font_family,
                font_size,
                context.font_weight,
                context.font_style,
                letter_spacing,
                line_height,
                context.text_direction,
                context.white_space,
                context.language,
                context.shaping_features,
                max_width,
                align,
                resource_revision,
                measurer_revision,
            )
        };
        let cache_key = key(max_width);
        let shape_key = key(None);
        Self {
            text: context.text,
            font_family: context.font_family,
            font_size,
            font_weight: context.font_weight,
            font_style: context.font_style,
            letter_spacing,
            line_height,
            text_direction: context.text_direction,
            white_space: context.white_space,
            language: context.language,
            shaping_features: context.shaping_features,
            max_width,
            align,
            cache_key,
            shape_key,
            resource_revision,
            measurer_revision,
        }
    }
}

impl TextLayoutKey {
    fn matches(&self, params: &TextLayoutParams<'_>) -> bool {
        self.max_width == params.max_width && self.matches_shape(params)
    }

    /// Everything but the wrapping width: a layout that matches can be
    /// re-wrapped instead of shaped again.
    fn matches_shape(&self, params: &TextLayoutParams<'_>) -> bool {
        self.resource_revision == params.resource_revision
            && self.text == params.text
            && self.font_family == params.font_family
            && self.font_size == params.font_size
            && self.font_weight == params.font_weight
            && self.font_style == params.font_style
            && self.letter_spacing == params.letter_spacing
            && self.line_height == params.line_height
            && self.text_direction == params.text_direction
            && self.white_space == params.white_space
            && self.language == params.language
            && self.shaping_features == params.shaping_features
            && self.align == params.align
            && self.measurer_revision == params.measurer_revision
    }

    fn from_params(params: &TextLayoutParams<'_>) -> Self {
        Self {
            resource_revision: params.resource_revision,
            measurer_revision: params.measurer_revision,
            text: params.text.to_string(),
            font_family: params.font_family.to_string(),
            font_size: params.font_size,
            font_weight: params.font_weight,
            font_style: params.font_style,
            letter_spacing: params.letter_spacing,
            line_height: params.line_height,
            text_direction: params.text_direction,
            white_space: params.white_space,
            language: params.language.to_owned(),
            shaping_features: params.shaping_features.to_owned(),
            max_width: params.max_width,
            align: params.align,
        }
    }
}

impl TextLayoutEntry {
    fn estimated_bytes(&self) -> Option<usize> {
        estimated_text_layout_bytes(
            self.key.text.capacity(),
            self.key.font_family.capacity(),
            &self.buffer,
        )
    }
}

/// Estimate the resident storage of one shaped layout conservatively. The
/// public cosmic-text API exposes the line and glyph counts but not the
/// private shape/layout vectors, so fixed per-line, per-span, and per-glyph
/// charges cover those internal allocations while the visible strings and
/// vector capacities account for the storage we can inspect directly.
fn estimated_text_layout_bytes(
    text_bytes: usize,
    font_family_bytes: usize,
    buffer: &Buffer,
) -> Option<usize> {
    if text_bytes > MAX_TEXT_LAYOUT_TEXT_BYTES || font_family_bytes > MAX_TEXT_LAYOUT_FAMILY_BYTES {
        return None;
    }

    let mut bytes = size_of::<TextLayoutEntry>()
        .checked_add(text_bytes)?
        .checked_add(font_family_bytes)?
        .checked_add(
            buffer
                .lines
                .capacity()
                .checked_mul(size_of::<BufferLine>())?,
        )?;

    let mut line_text_bytes = 0usize;
    let mut attribute_span_count = 0usize;
    for line in &buffer.lines {
        line_text_bytes = line_text_bytes.checked_add(line.text().len())?;
        attribute_span_count =
            attribute_span_count.checked_add(line.attrs_list().spans_iter().count())?;
    }
    bytes = bytes
        .checked_add(line_text_bytes)?
        .checked_add(
            buffer
                .lines
                .len()
                .checked_mul(TEXT_LAYOUT_LINE_OVERHEAD_BYTES)?,
        )?
        .checked_add(
            attribute_span_count.checked_mul(TEXT_LAYOUT_ATTRIBUTE_SPAN_OVERHEAD_BYTES)?,
        )?;

    let (run_count, glyph_count) =
        buffer
            .layout_runs()
            .fold((0usize, 0usize), |(runs, glyphs), run| {
                (
                    runs.saturating_add(1),
                    glyphs.saturating_add(run.glyphs.len()),
                )
            });
    bytes = bytes
        .checked_add(run_count.checked_mul(size_of::<LayoutLine>())?)?
        .checked_add(glyph_count.checked_mul(TEXT_LAYOUT_GLYPH_OVERHEAD_BYTES)?)?;

    (bytes <= TEXT_LAYOUT_CACHE_MAX_BYTES).then_some(bytes)
}

fn text_layout_cache_key(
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
    max_width: Option<u32>,
    align: TextAlign,
    resource_revision: u64,
    measurer_revision: u64,
) -> u64 {
    let mut state = TextLayoutHasher::default();
    text.hash(&mut state);
    font_family.hash(&mut state);
    font_size.hash(&mut state);
    font_weight.hash(&mut state);
    font_style.hash(&mut state);
    letter_spacing.hash(&mut state);
    line_height.hash(&mut state);
    text_direction.hash(&mut state);
    white_space.hash(&mut state);
    language.hash(&mut state);
    shaping_features.hash(&mut state);
    max_width.hash(&mut state);
    match align {
        TextAlign::Left => 0u8,
        TextAlign::Center => 1u8,
        TextAlign::Right => 2u8,
    }
    .hash(&mut state);
    resource_revision.hash(&mut state);
    measurer_revision.hash(&mut state);
    state.finish()
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextSelectionRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextSelectionGeometry {
    pub start: Cursor,
    pub end: Cursor,
    pub selected_text: String,
    pub highlights: Vec<TextSelectionRect>,
}

impl TextRenderer {
    pub fn new() -> Self {
        let locale = sys_locale::get_locale().unwrap_or_else(|| String::from("en-US"));
        Self {
            engine: RefCell::new(TextEngine {
                font_system: FontSystem::new_with_locale_and_db(
                    locale.clone(),
                    fontdb::Database::new(),
                ),
                font_system_loaded: false,
                published_database: None,
                locale,
                font_aliases: HashMap::new(),
                alias_sets: vec![HashMap::new()],
                alias_set_id: 0,
                alias_fingerprint: alias_fingerprint(&HashMap::new()),
                rasterizers: GlyphRasterizers::default(),
                parked_key: None,
                shape_index: HashMap::new(),
                layout_cache: ByteLruCache::new(
                    TEXT_LAYOUT_CACHE_CAPACITY,
                    TEXT_LAYOUT_CACHE_MAX_BYTES,
                ),
                resource_revision: next_text_font_generation(),
                measurer_base: 0,
                measurer_revision: 0,
                metrics: TextCacheMetrics {
                    layout_cache_max_bytes: TEXT_LAYOUT_CACHE_MAX_BYTES as u64,
                    glyph_cache_active: true,
                    ..Default::default()
                },
                font_metrics: HashMap::new(),
                font_metrics_revision: 0,
            }),
        }
    }

    /// Metrics of the face `query` draws Latin text with.
    pub fn font_metrics(&self, query: &FontMetricsQuery<'_>) -> FontMetrics {
        let mut engine = self.engine.borrow_mut();
        engine.ensure_font_system();
        engine.font_metrics(query)
    }

    pub fn cache_metrics(&self) -> TextCacheMetrics {
        let mut engine = self.engine.borrow_mut();
        engine.ensure_font_system();
        engine.metrics.shaped_entries = engine.layout_cache.len() as u64;
        engine.metrics.layout_cache_bytes = engine.layout_cache.bytes() as u64;
        engine.metrics.layout_cache_max_bytes = engine.layout_cache.max_bytes() as u64;
        engine.metrics
    }

    pub fn reset_cache_metrics(&self) {
        let mut engine = self.engine.borrow_mut();
        engine.ensure_font_system();
        let shaped_entries = engine.layout_cache.len() as u64;
        let layout_cache_bytes = engine.layout_cache.bytes() as u64;
        let layout_cache_max_bytes = engine.layout_cache.max_bytes() as u64;
        engine.metrics = TextCacheMetrics {
            shaped_entries,
            layout_cache_bytes,
            layout_cache_max_bytes,
            glyph_cache_active: true,
            ..Default::default()
        };
    }

    pub fn set_font_database(&self, database: fontdb::Database) {
        self.engine.borrow_mut().set_font_database(database);
    }

    pub fn set_font_aliases(&self, aliases: HashMap<String, String>) {
        self.engine.borrow_mut().set_font_aliases(aliases);
    }

    /// Changes with the active alias map and returns with it.
    pub(crate) fn font_alias_fingerprint(&self) -> u64 {
        self.engine.borrow().alias_fingerprint
    }

    pub fn measure(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        self.measure_styled(text, font_family, font_size, 400, 1.0, max_width)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_clipped(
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
        self.render_clipped_with_font_style(
            text,
            font_family,
            font_size,
            font_weight,
            FontStyle::Normal,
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

    #[allow(clippy::too_many_arguments)]
    pub fn render_clipped_with_font_style(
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
        // Legacy callers pass a raw buffer. Wrap it in a one-shot canvas
        // session and route through the Skia glyph path. Hot-path callers
        // (display-list paint) should use `render_clipped_on_canvas`
        // directly so the surface wrap is shared with surrounding draws.
        let mut session = PixelCanvasSession::new(buffer);
        let _ = session.with_canvas(|canvas| {
            self.render_clipped_on_canvas_with_font_style(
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
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_clipped_on_canvas(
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
        self.render_clipped_on_canvas_with_font_style(
            text,
            font_family,
            font_size,
            font_weight,
            FontStyle::Normal,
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

    #[allow(clippy::too_many_arguments)]
    pub fn render_clipped_on_canvas_with_font_style(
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
        let style = TextPaintStyle {
            font_family,
            font_size,
            font_weight,
            font_style,
            letter_spacing: 0.0,
            line_height,
            text_direction: TextDirection::Ltr,
            white_space: WhiteSpace::Normal,
            language: "",
            shaping_features: "",
        };
        self.render_clipped_on_canvas_with_text_style(
            text, style, align, color, canvas, x as i32, y as i32, clip, max_width,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_clipped_on_canvas_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        align: TextAlign,
        color: Color,
        canvas: &Canvas,
        x: i32,
        y: i32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    ) {
        self.render_on_canvas(text, style, align, color, canvas, x, y, clip, max_width, None);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_on_canvas(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        align: TextAlign,
        color: Color,
        canvas: &Canvas,
        x: i32,
        y: i32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
        path: Option<(&Path, TextAlign)>,
    ) {
        let context = style.context(text, max_width);
        let mut engine = self.engine.borrow_mut();
        engine.ensure_font_system();
        let (_, metrics, width, text_align) = text_config(
            &engine.font_system,
            context.font_family,
            context.font_size,
            context.font_weight,
            context.font_style,
            context.line_height,
            context.letter_spacing,
            context.max_width,
            align,
        );
        let params = TextLayoutParams::from_context(
            &context,
            align,
            engine.resource_revision,
            engine.measurer_revision,
        );
        let cosmic = engine.take_layout(&params, metrics, width, text_align);

        let (clip_x, clip_y, clip_w, clip_h) = clip;
        let clip_rect = Rect::from_xywh(clip_x as f32, clip_y as f32, clip_w as f32, clip_h as f32);

        let save_count = canvas.save();
        canvas.clip_rect(clip_rect, None, false);
        let resource_revision = engine.resource_revision;
        {
            let TextEngine {
                font_system,
                rasterizers,
                ..
            } = &mut *engine;
            GLYPH_ATLAS.with(|atlas_cell| {
                GLYPH_PAGES.with(|pages_cell| {
                    let mut atlas = atlas_cell.borrow_mut();
                    let mut pages = pages_cell.borrow_mut();
                    pages.refresh();
                    let mut renderer = SkiaGlyphRenderer {
                        font_system,
                        rasterizers,
                        atlas: &mut atlas,
                        pages: &mut pages,
                        canvas,
                        base_x: x,
                        base_y: y,
                        resource_revision,
                        batch: None,
                    };
                    let color = cosmic_color(color);
                    if let Some((path, align)) = path {
                        render_shaped_text_on_path(&cosmic, &mut renderer, path, align, color);
                    } else {
                        cosmic.render(&mut renderer, color);
                    }
                    renderer.flush();
                })
            });
        }
        canvas.restore_to_count(save_count);
        engine.store_layout(&params, cosmic);
    }

    pub fn measure_styled(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        self.measure_styled_with_font_style(
            text,
            font_family,
            font_size,
            font_weight,
            FontStyle::Normal,
            line_height,
            max_width,
        )
    }

    pub fn measure_styled_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        font_style: FontStyle,
        line_height: f32,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        let mut context = TextMeasureContext::new(
            text,
            font_family,
            font_size,
            font_weight,
            line_height,
            max_width,
        );
        context.font_style = font_style;
        self.measure_text_context(&context)
    }

    pub(crate) fn measure_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        let context = style.context(text, max_width);
        self.measure_text_context(&context)
    }

    pub fn measure_text_context(&self, context: &TextMeasureContext<'_>) -> (f32, f32) {
        let mut engine = self.engine.borrow_mut();
        engine.ensure_font_system();
        let (_, metrics, width, _) = text_config(
            &engine.font_system,
            context.font_family,
            context.font_size,
            context.font_weight,
            context.font_style,
            context.line_height,
            context.letter_spacing,
            context.max_width,
            TextAlign::Left,
        );
        let params = TextLayoutParams::from_context(
            context,
            TextAlign::Left,
            engine.resource_revision,
            engine.measurer_revision,
        );
        let mut cosmic = engine.take_layout(&params, metrics, width, Align::Left);

        let mut measured_width = 0.0f32;
        let mut measured_height = 0.0f32;
        {
            let cosmic = cosmic.borrow_with(&mut engine.font_system);
            let max_lines = context.max_lines.map_or(usize::MAX, |lines| lines as usize);
            for run in cosmic.layout_runs().take(max_lines) {
                measured_width = measured_width.max(run.line_w);
                measured_height = measured_height.max(run.line_top + run.line_height);
            }
        }

        if measured_height <= 0.0 {
            measured_height = metrics.line_height;
        }

        engine.store_layout(&params, cosmic);
        (measured_width, measured_height)
    }

    pub fn truncate_with_ellipsis_shaped(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        max_width: f32,
    ) -> Option<String> {
        self.truncate_with_ellipsis_shaped_with_font_style(
            text,
            font_family,
            font_size,
            font_weight,
            FontStyle::Normal,
            line_height,
            max_width,
        )
    }

    pub fn truncate_with_ellipsis_shaped_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        font_style: FontStyle,
        line_height: f32,
        max_width: f32,
    ) -> Option<String> {
        let style = TextPaintStyle {
            font_family,
            font_size,
            font_weight,
            font_style,
            letter_spacing: 0.0,
            line_height,
            text_direction: TextDirection::Ltr,
            white_space: WhiteSpace::Normal,
            language: "",
            shaping_features: "",
        };
        self.truncate_with_ellipsis_shaped_with_text_style(text, style, max_width)
    }

    pub(crate) fn truncate_with_ellipsis_shaped_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        max_width: f32,
    ) -> Option<String> {
        if text.is_empty() || text.contains('\n') {
            return None;
        }

        const ELLIPSIS: &str = "…";
        let ellipsis_context = style.context(ELLIPSIS, None);
        let text_context = style.context(text, None);

        let mut engine = self.engine.borrow_mut();
        engine.ensure_font_system();
        let (_, metrics, width, align) = text_config(
            &engine.font_system,
            style.font_family,
            style.font_size,
            style.font_weight,
            style.font_style,
            style.line_height,
            style.letter_spacing,
            None,
            TextAlign::Left,
        );

        let ellipsis_params = TextLayoutParams::from_context(
            &ellipsis_context,
            TextAlign::Left,
            engine.resource_revision,
            engine.measurer_revision,
        );
        let mut ellipsis_layout = engine.take_layout(&ellipsis_params, metrics, width, align);
        let ellipsis_width = {
            let ellipsis_layout = ellipsis_layout.borrow_with(&mut engine.font_system);
            ellipsis_layout
                .layout_runs()
                .map(|run| run.line_w)
                .fold(0.0f32, f32::max)
        };
        engine.store_layout(&ellipsis_params, ellipsis_layout);

        let target = (max_width - ellipsis_width).max(0.0);
        let params = TextLayoutParams::from_context(
            &text_context,
            TextAlign::Left,
            engine.resource_revision,
            engine.measurer_revision,
        );
        let mut cosmic = engine.take_layout(&params, metrics, width, align);
        let split = {
            let cosmic = cosmic.borrow_with(&mut engine.font_system);
            let mut runs = cosmic.layout_runs();
            match runs.next() {
                Some(run) if !run.rtl && runs.next().is_none() => {
                    let mut best_end = 0usize;
                    for glyph in run.glyphs {
                        if glyph.x + glyph.w <= target {
                            best_end = glyph.end;
                        } else {
                            break;
                        }
                    }
                    Some(best_end)
                }
                _ => None,
            }
        };
        engine.store_layout(&params, cosmic);
        let split = split?;

        let mut output = String::with_capacity(split + ELLIPSIS.len());
        output.push_str(&text[..split]);
        output.push_str(ELLIPSIS);
        Some(output)
    }

    /// Byte offsets in `text` at which each visual line starts when the text
    /// wraps at `max_width`. `None` when any line runs right to left, whose
    /// glyph order does not give the line start.
    pub(crate) fn wrapped_line_starts_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        max_width: f32,
    ) -> Option<Vec<usize>> {
        let context = style.context(text, Some(max_width));
        let mut engine = self.engine.borrow_mut();
        engine.ensure_font_system();
        let (_, metrics, width, _) = text_config(
            &engine.font_system,
            context.font_family,
            context.font_size,
            context.font_weight,
            context.font_style,
            context.line_height,
            context.letter_spacing,
            context.max_width,
            TextAlign::Left,
        );
        let params = TextLayoutParams::from_context(
            &context,
            TextAlign::Left,
            engine.resource_revision,
            engine.measurer_revision,
        );
        let mut cosmic = engine.take_layout(&params, metrics, width, Align::Left);
        let paragraph_starts: Vec<usize> = cosmic_text::LineIter::new(text)
            .map(|(range, _)| range.start)
            .collect();
        let starts = {
            let cosmic = cosmic.borrow_with(&mut engine.font_system);
            cosmic
                .layout_runs()
                .map(|run| {
                    if run.rtl {
                        return None;
                    }
                    let paragraph = *paragraph_starts.get(run.line_i)?;
                    Some(paragraph + run.glyphs.first().map_or(0, |glyph| glyph.start))
                })
                .collect::<Option<Vec<_>>>()
        };
        engine.store_layout(&params, cosmic);
        starts
    }

    #[allow(clippy::too_many_arguments)]
    pub fn selection_geometry(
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
        self.selection_geometry_with_font_style(
            text,
            font_family,
            font_size,
            font_weight,
            FontStyle::Normal,
            line_height,
            align,
            max_width,
            anchor,
            focus,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn selection_geometry_with_font_style(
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
        let style = TextPaintStyle {
            font_family,
            font_size,
            font_weight,
            font_style,
            letter_spacing: 0.0,
            line_height,
            text_direction: TextDirection::Ltr,
            white_space: WhiteSpace::Normal,
            language: "",
            shaping_features: "",
        };
        self.selection_geometry_with_text_style(text, style, align, max_width, anchor, focus)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn selection_geometry_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        align: TextAlign,
        max_width: Option<f32>,
        anchor: (f32, f32),
        focus: (f32, f32),
    ) -> Option<TextSelectionGeometry> {
        self.selection_geometry_in_context(&style.context(text, max_width), align, anchor, focus)
    }

    /// The selection between two points in the layout that measuring and
    /// painting `context` use.
    pub fn selection_geometry_in_context(
        &self,
        context: &TextMeasureContext<'_>,
        align: TextAlign,
        anchor: (f32, f32),
        focus: (f32, f32),
    ) -> Option<TextSelectionGeometry> {
        let text = context.text;
        let mut engine = self.engine.borrow_mut();
        engine.ensure_font_system();
        let (_, metrics, width, text_align) = text_config(
            &engine.font_system,
            context.font_family,
            context.font_size,
            context.font_weight,
            context.font_style,
            context.line_height,
            context.letter_spacing,
            context.max_width,
            align,
        );
        let params = TextLayoutParams::from_context(
            context,
            align,
            engine.resource_revision,
            engine.measurer_revision,
        );
        let mut cosmic = engine.take_layout(&params, metrics, width, text_align);

        let result = {
            let cosmic = cosmic.borrow_with(&mut engine.font_system);
            let anchor_cursor = cosmic.hit(anchor.0, anchor.1);
            let focus_cursor = cosmic.hit(focus.0, focus.1);
            if let (Some(anchor_cursor), Some(focus_cursor)) = (anchor_cursor, focus_cursor) {
                let (start, end) = order_cursors(anchor_cursor, focus_cursor);
                let selected_text = extract_selected_text(text, start, end);
                let highlights = cosmic
                    .layout_runs()
                    .filter_map(|run| {
                        run.highlight(start, end)
                            .map(|(x, width)| TextSelectionRect {
                                x,
                                y: run.line_top,
                                width,
                                height: run.line_height,
                            })
                    })
                    .filter(|rect| rect.width > 0.0 && rect.height > 0.0)
                    .collect();

                Some(TextSelectionGeometry {
                    start,
                    end,
                    selected_text,
                    highlights,
                })
            } else {
                None
            }
        };

        engine.store_layout(&params, cosmic);
        result
    }
}

fn render_shaped_text_on_path(
    buffer: &Buffer,
    renderer: &mut SkiaGlyphRenderer<'_>,
    path: &Path,
    align: TextAlign,
    color: cosmic_text::Color,
) {
    let Some(run) = buffer.layout_runs().next() else {
        return;
    };
    let mut measure = PathMeasure::new(path, false, None);
    let length = measure.length();
    let blank = (length - run.line_w).max(0.0);
    let offset = match align {
        TextAlign::Center => blank / 2.0,
        TextAlign::Right => blank,
        _ => 0.0,
    };
    // Marks and ligatures from a shaped cluster share its tangent. Their
    // positions within the cluster are those produced by Cosmic Text.
    for cluster in run.glyphs.chunk_by(|a, b| a.start == b.start && a.end == b.end) {
        let (min, max) = cluster.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(min, max), glyph| {
            (min.min(glyph.x), max.max(glyph.x + glyph.w))
        });
        if offset + max > length {
            continue;
        }
        let center = (min + max) / 2.0;
        let Some((position, tangent)) = measure.pos_tan(offset + center) else {
            continue;
        };
        let save = renderer.canvas.save();
        renderer.canvas.concat(&skia_safe::Matrix::new_all(
            tangent.x, -tangent.y, position.x - tangent.x * center + tangent.y * run.line_y,
            tangent.y, tangent.x, position.y - tangent.y * center - tangent.x * run.line_y,
            0.0, 0.0, 1.0,
        ));
        for glyph in cluster {
            renderer.glyph(glyph.physical((0.0, run.line_y), 1.0), glyph.color_opt.unwrap_or(color));
        }
        renderer.flush();
        renderer.canvas.restore_to_count(save);
    }
}

/// Cosmic-text `Renderer` impl that draws each shaped glyph onto a Skia
/// canvas via the thread-local glyph atlas. Misses pay one swash
/// rasterization plus one `images::raster_from_data` to upload an A8 (or
/// RGBA8888 for color emoji) mask; hits reuse the cached Skia image and
/// only emit a `draw_image_rect` call.
struct SkiaGlyphRenderer<'a> {
    font_system: &'a mut FontSystem,
    rasterizers: &'a mut GlyphRasterizers,
    atlas: &'a mut ByteLruCache<GlyphAtlasKey, Option<GlyphAtlasEntry>>,
    pages: &'a mut GlyphPages,
    canvas: &'a Canvas,
    base_x: i32,
    base_y: i32,
    resource_revision: u64,
    batch: Option<GlyphBatch>,
}

/// Glyphs of one atlas page and paint colour, drawn with a single
/// `draw_atlas` call. Anything drawn between glyphs flushes it first so
/// painting order is unchanged.
struct GlyphBatch {
    page: skia_safe::Image,
    rgba: (u8, u8, u8, u8),
    transforms: Vec<skia_safe::RSXform>,
    sources: Vec<Rect>,
}

impl SkiaGlyphRenderer<'_> {
    fn flush(&mut self) {
        flush_glyph_batch(self.canvas, &mut self.batch);
    }
}

/// Takes the fields it needs rather than `&mut self` so glyph drawing can
/// flush while atlas and page entries are still borrowed.
fn flush_glyph_batch(canvas: &Canvas, batch: &mut Option<GlyphBatch>) {
    let Some(batch) = batch.take() else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_anti_alias(false);
    let (r, g, b, a) = batch.rgba;
    paint.set_argb(a, r, g, b);
    crate::prepared_scene::retain_image(&batch.page);
    canvas.draw_atlas(
        &batch.page,
        &batch.transforms,
        &batch.sources,
        None,
        skia_safe::BlendMode::Modulate,
        SamplingOptions::default(),
        None,
        &paint,
    );
}

impl Renderer for SkiaGlyphRenderer<'_> {
    fn rectangle(&mut self, x: i32, y: i32, w: u32, h: u32, color: cosmic_text::Color) {
        let (r, g, b, a) = color.as_rgba_tuple();
        if a == 0 || w == 0 || h == 0 {
            return;
        }
        self.flush();
        let mut paint = Paint::default();
        paint.set_anti_alias(false);
        paint.set_argb(a, r, g, b);
        let rect = Rect::from_xywh(
            (self.base_x + x) as f32,
            (self.base_y + y) as f32,
            w as f32,
            h as f32,
        );
        self.canvas.draw_rect(rect, &paint);
    }

    fn glyph(&mut self, physical_glyph: PhysicalGlyph, color: cosmic_text::Color) {
        let (r, g, b, a) = color.as_rgba_tuple();
        if a == 0 {
            return;
        }
        let cache_key = GlyphAtlasKey {
            resource_revision: self.resource_revision,
            cache_key: physical_glyph.cache_key,
        };
        let needs_build = self.atlas.get(&cache_key).is_none();
        if needs_build {
            let (entry, pages_full) = build_glyph_atlas_entry(
                self.font_system,
                self.rasterizers,
                self.pages,
                cache_key.cache_key,
            );
            if pages_full {
                // Cells are never reclaimed one by one; start over instead.
                self.pages.clear();
                self.atlas.clear();
            }
            let weight = entry.as_ref().map_or(1, |entry| entry.bytes);
            self.atlas.insert(cache_key, entry, weight);
        }
        let Some(Some(entry)) = self.atlas.get(&cache_key) else {
            return;
        };
        let dest_x = (self.base_x + physical_glyph.x + entry.placement_left) as f32;
        // SwashImage placement.top is the distance from baseline up to the
        // top of the bitmap; cosmic-text already includes baseline in
        // physical_glyph.y, so subtract the placement.
        let dest_y = (self.base_y + physical_glyph.y - entry.placement_top) as f32;
        let (img_w, img_h) = (entry.image.width() as f32, entry.image.height() as f32);
        let dest = Rect::from_xywh(dest_x, dest_y, img_w, img_h);
        let paged = entry
            .slot
            .and_then(|slot| self.pages.image(slot))
            .map(|(image, src)| (image, Rect::from(src)));

        // Color emoji: image carries its own RGB, so only alpha modulates.
        // Monochrome mask: paint color becomes the glyph color and the
        // image's A8 alpha modulates it.
        let rgba = if entry.is_color {
            (0xff, 0xff, 0xff, a)
        } else {
            (r, g, b, a)
        };
        if let Some((page, src)) = paged.as_ref() {
            let compatible = self
                .batch
                .as_ref()
                .is_some_and(|batch| batch.rgba == rgba && batch.page.unique_id() == page.unique_id());
            if !compatible {
                flush_glyph_batch(self.canvas, &mut self.batch);
                self.batch = Some(GlyphBatch {
                    page: (*page).clone(),
                    rgba,
                    transforms: Vec::new(),
                    sources: Vec::new(),
                });
            }
            let batch = self.batch.as_mut().expect("batch was just ensured");
            batch
                .transforms
                .push(skia_safe::RSXform::new(1.0, 0.0, (dest_x, dest_y)));
            batch.sources.push(*src);
            return;
        }
        flush_glyph_batch(self.canvas, &mut self.batch);
        let mut paint = Paint::default();
        paint.set_anti_alias(false);
        paint.set_argb(rgba.3, rgba.0, rgba.1, rgba.2);
        crate::prepared_scene::retain_image(paged.as_ref().map_or(&entry.image, |(page, _)| page));
        match paged {
            Some((page, src)) => self.canvas.draw_image_rect_with_sampling_options(
                page,
                Some((&src, SrcRectConstraint::Strict)),
                dest,
                SamplingOptions::default(),
                &paint,
            ),
            None => self.canvas.draw_image_rect_with_sampling_options(
                &entry.image,
                None,
                dest,
                SamplingOptions::default(),
                &paint,
            ),
        };
    }
}

/// Rasterize a glyph into its own image and, when it fits, a shared page.
/// The flag reports that the pages had no room left.
fn build_glyph_atlas_entry(
    font_system: &mut FontSystem,
    rasterizers: &mut GlyphRasterizers,
    pages: &mut GlyphPages,
    cache_key: CacheKey,
) -> (Option<GlyphAtlasEntry>, bool) {
    let Some((entry, pixels)) = rasterize_glyph(font_system, rasterizers, cache_key) else {
        return (None, false);
    };
    let slot = pages.place(
        entry.is_color,
        entry.image.width() as u32,
        entry.image.height() as u32,
        &pixels,
    );
    let pages_full = slot.is_none() && glyph_pages_accept(&entry);
    (Some(GlyphAtlasEntry { slot, ..entry }), pages_full)
}

fn glyph_pages_accept(entry: &GlyphAtlasEntry) -> bool {
    entry.image.width() as u32 <= MAX_PAGED_GLYPH && entry.image.height() as u32 <= MAX_PAGED_GLYPH
}

/// How far a glyph's outline rises above the baseline, for fonts whose tables
/// carry no x-height.
fn glyph_height(font_system: &mut FontSystem, key: CacheKey) -> Option<f32> {
    use swash::zeno::Command;
    SwashCache::new()
        .get_outline_commands_uncached(font_system, key)?
        .iter()
        .filter_map(|command| match command {
            Command::MoveTo(point)
            | Command::LineTo(point)
            | Command::CurveTo(_, _, point)
            | Command::QuadTo(_, point) => Some(point.y),
            Command::Close => None,
        })
        .reduce(f32::max)
}

// Swash 0.2 retains variation coordinates between scaler builds. After a
// variable weight, static faces can miss the hinting cache on every glyph.
#[derive(Default)]
struct GlyphRasterizers {
    fixed: Option<Box<SwashCache>>,
    variable: Option<Box<SwashCache>>,
}

fn rasterize_glyph(
    font_system: &mut FontSystem,
    rasterizers: &mut GlyphRasterizers,
    cache_key: CacheKey,
) -> Option<(GlyphAtlasEntry, Vec<u8>)> {
    let font = font_system.get_font(cache_key.font_id, cache_key.font_weight)?;
    let variable_weight = font
        .as_swash()
        .variations()
        .find_by_tag(u32::from_be_bytes(*b"wght"))
        .is_some();
    let rasterizer = if variable_weight {
        &mut rasterizers.variable
    } else {
        &mut rasterizers.fixed
    };
    // cosmic-text's SwashCache is an unbounded HashMap. Keep the bounded
    // Skia atlas below as the sole resident glyph cache and rasterize
    // misses without populating the dependency's cache.
    let mut image = rasterizer
        .get_or_insert_with(|| Box::new(SwashCache::new()))
        .get_image_uncached(font_system, cache_key)?;
    let width = image.placement.width;
    let height = image.placement.height;
    if width == 0
        || height == 0
        || width > MAX_GLYPH_ATLAS_DIMENSION
        || height > MAX_GLYPH_ATLAS_DIMENSION
        || image.data.is_empty()
    {
        return None;
    }
    let (info, bytes_per_pixel) = match image.content {
        SwashContent::Mask => (
            ImageInfo::new(
                (width as i32, height as i32),
                ColorType::Alpha8,
                AlphaType::Premul,
                None,
            ),
            1,
        ),
        SwashContent::Color => (
            ImageInfo::new(
                (width as i32, height as i32),
                ColorType::RGBA8888,
                AlphaType::Premul,
                None,
            ),
            4,
        ),
        SwashContent::SubpixelMask => return None,
    };
    let bytes = glyph_atlas_storage_bytes(width, height, bytes_per_pixel)?;
    let row_bytes = checked_pixel_bytes(width, 1, bytes_per_pixel)?;
    if image.data.len() != bytes {
        return None;
    }
    // Swash decodes embedded PNGs with straight alpha. Layered color
    // outlines already use the premultiplied format shared by both atlases.
    if matches!(image.source, swash::scale::Source::ColorBitmap(_))
        && matches!(image.content, SwashContent::Color)
    {
        for pixel in image.data.chunks_exact_mut(4) {
            let alpha = u16::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
    }
    let data = Data::new_copy(image.data.as_slice());
    let sk_image = images::raster_from_data(&info, data, row_bytes)?;
    Some((
        GlyphAtlasEntry {
            image: sk_image,
            slot: None,
            placement_left: image.placement.left,
            placement_top: image.placement.top,
            is_color: matches!(image.content, SwashContent::Color),
            bytes,
        },
        image.data,
    ))
}

fn glyph_atlas_storage_bytes(width: u32, height: u32, bytes_per_pixel: usize) -> Option<usize> {
    if width == 0
        || height == 0
        || width > MAX_GLYPH_ATLAS_DIMENSION
        || height > MAX_GLYPH_ATLAS_DIMENSION
    {
        return None;
    }
    let bytes = checked_pixel_bytes(width, height, bytes_per_pixel)?;
    (bytes <= GLYPH_ATLAS_MAX_BYTES).then_some(bytes)
}

fn alias_fingerprint(aliases: &HashMap<String, String>) -> u64 {
    let mut entries: Vec<_> = aliases.iter().collect();
    entries.sort_unstable();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    entries.hash(&mut hasher);
    hasher.finish()
}

impl TextEngine {
    fn set_font_database(&mut self, database: fontdb::Database) {
        crate::prepared_scene::resource_completed();
        self.resource_revision = next_text_font_generation();
        self.bump_measurer_base();
        self.published_database = Some(database.clone());
        self.font_system = FontSystem::new_with_locale_and_db(self.locale.clone(), database);
        self.font_system_loaded = true;
        self.rasterizers = GlyphRasterizers::default();
        self.layout_cache.clear();
        GLYPH_ATLAS.with(|atlas| atlas.borrow_mut().clear());
        GLYPH_PAGES.with(|pages| pages.borrow_mut().clear());
        NAMED_FONT_AVAILABILITY.with(|cache| cache.borrow_mut().clear());
        STATIC_FACE_WEIGHTS.with(|cache| cache.borrow_mut().clear());
        self.metrics.layout_invalidations = self.metrics.layout_invalidations.saturating_add(1);
    }

    /// Aliases only change which face a family name resolves to. Glyph
    /// images (keyed by resolved face) and named-family availability are
    /// alias-independent, layouts are keyed by the measurer revision, and scene
    /// recordings and ellipsized strings by the alias fingerprint, so no cache
    /// is cleared here.
    fn set_font_aliases(&mut self, aliases: HashMap<String, String>) {
        if self.font_aliases == aliases {
            return;
        }
        let id = match self.alias_sets.iter().position(|set| *set == aliases) {
            Some(index) => index as u64,
            None => {
                if self.alias_sets.len() as u64 >= MAX_ALIAS_SETS {
                    self.alias_sets.clear();
                    self.measurer_base = self.measurer_base.saturating_add(1);
                }
                self.alias_sets.push(aliases.clone());
                self.alias_sets.len() as u64 - 1
            }
        };
        self.alias_fingerprint = alias_fingerprint(&aliases);
        self.font_aliases = aliases;
        self.alias_set_id = id;
        self.refresh_measurer_revision();
    }

    fn bump_measurer_base(&mut self) {
        self.measurer_base = self.measurer_base.saturating_add(1);
        self.refresh_measurer_revision();
    }

    fn refresh_measurer_revision(&mut self) {
        self.measurer_revision = self
            .measurer_base
            .saturating_mul(MAX_ALIAS_SETS)
            .saturating_add(self.alias_set_id);
    }

    /// Drop the loaded faces when a glyph fallback scan loaded more than
    /// [`RETAINED_FONT_FACES_MAX`] file-backed ones. cosmic-text loads every
    /// installed face while looking for a glyph none of the preferred families
    /// has, and keeps each one parsed with its file mapped. Faces still drawn
    /// load again on their next use. Returns the number of faces released.
    fn release_unused_fonts(&mut self) -> usize {
        let loaded = self
            .font_system
            .db()
            .faces()
            .filter(|face| matches!(face.source, fontdb::Source::SharedFile(..)))
            .count();
        if loaded <= RETAINED_FONT_FACES_MAX {
            return 0;
        }
        let Some(database) = self.published_database.clone() else {
            return 0;
        };
        self.font_system = FontSystem::new_with_locale_and_db(self.locale.clone(), database);
        self.rasterizers = GlyphRasterizers::default();
        loaded
    }

    fn ensure_font_system(&mut self) {
        if !self.font_system_loaded {
            self.font_system = FontSystem::new();
            self.font_system_loaded = true;
        }
    }

    fn font_metrics(&mut self, query: &FontMetricsQuery<'_>) -> FontMetrics {
        if self.font_metrics_revision != self.measurer_revision {
            self.font_metrics.clear();
            self.font_metrics_revision = self.measurer_revision;
        }
        let key = (
            query.font_family.to_owned(),
            query.font_weight,
            query.font_style == FontStyle::Italic,
        );
        if let Some(metrics) = self.font_metrics.get(&key) {
            return *metrics;
        }
        let metrics = self.read_font_metrics(query);
        self.font_metrics.insert(key, metrics);
        metrics
    }

    fn read_font_metrics(&mut self, query: &FontMetricsQuery<'_>) -> FontMetrics {
        const SIZE: f32 = 1000.0;
        let attrs = text_attrs(
            &self.font_system,
            &self.font_aliases,
            query.font_family,
            SIZE,
            query.font_weight,
            query.font_style,
            0.0,
            "",
        );
        let mut buffer = Buffer::new(&mut self.font_system, Metrics::new(SIZE, SIZE));
        buffer.borrow_with(&mut self.font_system).set_text(
            "0x",
            &attrs.as_attrs(),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(&mut self.font_system, false);
        let glyph = |index: usize| {
            buffer
                .layout_runs()
                .flat_map(|run| run.glyphs)
                .find(|glyph| glyph.start == index)
        };
        let fallback = FontMetrics::default();
        let positive = |value: &f32| value.is_finite() && *value > 0.0;
        let zero_advance = glyph(0).map(|glyph| glyph.w / SIZE);
        let x_glyph = glyph(1).map(|glyph| glyph.physical((0.0, 0.0), 1.0).cache_key);
        FontMetrics {
            zero_advance: zero_advance
                .filter(positive)
                .unwrap_or(fallback.zero_advance),
            x_height: x_glyph
                .and_then(|key| {
                    let font = self.font_system.get_font(key.font_id, key.font_weight)?;
                    let metrics = font.metrics();
                    metrics
                        .x_height
                        .map(|height| height / f32::from(metrics.units_per_em))
                        .filter(positive)
                        .or_else(|| Some(glyph_height(&mut self.font_system, key)? / SIZE))
                })
                .filter(positive)
                .unwrap_or(fallback.x_height),
        }
    }

    fn revisions(&mut self) -> TextMeasureRevisions {
        self.ensure_font_system();
        TextMeasureRevisions {
            resource_revision: self.resource_revision,
            measurer_revision: self.measurer_revision,
        }
    }

    fn take_layout(
        &mut self,
        params: &TextLayoutParams<'_>,
        metrics: Metrics,
        width: Option<f32>,
        align: Align,
    ) -> Buffer {
        if let Some(entry) = self.layout_cache.remove(&params.cache_key)
            && entry.key.matches(params)
        {
            self.metrics.layout_hits = self.metrics.layout_hits.saturating_add(1);
            self.parked_key = Some((params.cache_key, entry.key));
            return entry.buffer;
        }

        self.metrics.layout_misses = self.metrics.layout_misses.saturating_add(1);
        let shaping_started = std::time::Instant::now();
        if let Some(previous) = self.shape_index.get(&params.shape_key).copied()
            && let Some(entry) = self.layout_cache.remove(&previous)
        {
            if entry.key.matches_shape(params) {
                let TextLayoutEntry { mut key, buffer: mut cosmic } = entry;
                key.max_width = params.max_width;
                self.parked_key = Some((params.cache_key, key));
                {
                    let mut cosmic_borrow = cosmic.borrow_with(&mut self.font_system);
                    cosmic_borrow.set_wrap(wrap_for(
                        params.max_width.map(f32::from_bits),
                        params.white_space,
                    ));
                    cosmic_borrow.set_size(width, None);
                }
                self.metrics.layout_rewraps = self.metrics.layout_rewraps.saturating_add(1);
                self.metrics.shaping_micros = self.metrics.shaping_micros.saturating_add(
                    shaping_started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64,
                );
                return cosmic;
            }
            if let Some(weight) = entry.estimated_bytes() {
                self.layout_cache.insert(previous, entry, weight);
            }
        }
        let attrs = text_attrs(
            &self.font_system,
            &self.font_aliases,
            params.font_family,
            f32::from_bits(params.font_size),
            params.font_weight,
            params.font_style,
            f32::from_bits(params.letter_spacing),
            params.shaping_features,
        );
        let mut cosmic = Buffer::new(&mut self.font_system, metrics);
        {
            let mut cosmic_borrow = cosmic.borrow_with(&mut self.font_system);
            cosmic_borrow.set_wrap(wrap_for(
                params.max_width.map(f32::from_bits),
                params.white_space,
            ));
            cosmic_borrow.set_size(width, None);
            cosmic_borrow.set_text(
                params.text,
                &attrs.as_attrs(),
                Shaping::Advanced,
                Some(align),
            );
        }
        self.metrics.shaping_micros = self.metrics.shaping_micros.saturating_add(
            shaping_started
                .elapsed()
                .as_micros()
                .min(u128::from(u64::MAX)) as u64,
        );
        cosmic
    }

    fn store_layout(&mut self, params: &TextLayoutParams<'_>, cosmic: Buffer) {
        let key = match self.parked_key.take() {
            Some((hash, key)) if hash == params.cache_key && key.matches(params) => key,
            _ => TextLayoutKey::from_params(params),
        };
        let entry = TextLayoutEntry {
            key,
            buffer: cosmic,
        };
        let Some(weight) = entry.estimated_bytes() else {
            self.metrics.layout_invalidations = self.metrics.layout_invalidations.saturating_add(1);
            self.metrics.shaped_entries = self.layout_cache.len() as u64;
            self.metrics.layout_cache_bytes = self.layout_cache.bytes() as u64;
            self.metrics.layout_cache_max_bytes = self.layout_cache.max_bytes() as u64;
            return;
        };

        if self.shape_index.len() >= TEXT_LAYOUT_CACHE_CAPACITY.saturating_mul(2) {
            self.shape_index.clear();
        }
        self.shape_index.insert(params.shape_key, params.cache_key);
        let previous_len = self.layout_cache.len();
        let inserted = self.layout_cache.insert(params.cache_key, entry, weight);
        let evicted = previous_len
            .saturating_add(usize::from(inserted))
            .saturating_sub(self.layout_cache.len());
        if evicted > 0 {
            self.metrics.layout_invalidations = self
                .metrics
                .layout_invalidations
                .saturating_add(evicted as u64);
        }
        self.metrics.shaped_entries = self.layout_cache.len() as u64;
        self.metrics.layout_cache_bytes = self.layout_cache.bytes() as u64;
        self.metrics.layout_cache_max_bytes = self.layout_cache.max_bytes() as u64;
    }
}

impl Default for TextRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl mesh_core_elements::TextMeasurer for TextRenderer {
    fn measure_text(&self, context: &TextMeasureContext<'_>) -> (f32, f32) {
        self.measure_text_context(context)
    }

    fn revisions(&self) -> TextMeasureRevisions {
        let mut engine = self.engine.borrow_mut();
        engine.revisions()
    }
}

impl mesh_core_elements::TextMeasurer for SharedTextMeasurer {
    fn measure_text(&self, context: &TextMeasureContext<'_>) -> (f32, f32) {
        RENDERER.with(|renderer| renderer.borrow().measure_text_context(context))
    }

    fn revisions(&self) -> TextMeasureRevisions {
        RENDERER.with(|renderer| renderer.borrow().revisions())
    }
}

impl SharedTextMeasurer {
    pub fn selection_geometry_in_context(
        &self,
        context: &TextMeasureContext<'_>,
        align: TextAlign,
        anchor: (f32, f32),
        focus: (f32, f32),
    ) -> Option<TextSelectionGeometry> {
        RENDERER.with(|renderer| {
            renderer
                .borrow()
                .selection_geometry_in_context(context, align, anchor, focus)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_on_path(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        align: TextAlign,
        color: Color,
        canvas: &Canvas,
        path: &Path,
        clip: (u32, u32, u32, u32),
    ) {
        RENDERER.with(|renderer| {
            renderer.borrow().render_on_canvas(
                text, style, TextAlign::Left, color, canvas, 0, 0, clip, None, Some((path, align)),
            );
        });
    }

    pub fn measure_text_context(&self, context: &TextMeasureContext<'_>) -> (f32, f32) {
        RENDERER.with(|renderer| renderer.borrow().measure_text_context(context))
    }

    pub fn set_font_database(&self, database: fontdb::Database) {
        RENDERER.with(|renderer| renderer.borrow().set_font_database(database));
    }

    /// Estimated bytes this thread's shaped text layouts hold.
    pub fn layout_cache_bytes(&self) -> usize {
        RENDERER.with(|renderer| renderer.borrow().engine.borrow().layout_cache.bytes())
    }

    /// See [`release_unused_fonts`](crate::release_unused_fonts).
    pub fn release_unused_fonts(&self) -> usize {
        RENDERER.with(|renderer| renderer.borrow().engine.borrow_mut().release_unused_fonts())
    }

    pub fn set_font_aliases(&self, aliases: HashMap<String, String>) {
        RENDERER.with(|renderer| renderer.borrow().set_font_aliases(aliases));
    }

    /// See [`TextRenderer::font_alias_fingerprint`].
    pub(crate) fn font_alias_fingerprint(&self) -> u64 {
        RENDERER.with(|renderer| renderer.borrow().font_alias_fingerprint())
    }

    /// [`Self::set_font_aliases`] for a map the caller keeps; it is copied
    /// only when it differs from the active one.
    pub fn set_shared_font_aliases(&self, aliases: &HashMap<String, String>) {
        RENDERER.with(|renderer| {
            let renderer = renderer.borrow();
            let mut engine = renderer.engine.borrow_mut();
            if engine.font_aliases != *aliases {
                engine.set_font_aliases(aliases.clone());
            }
        });
    }

    pub fn cache_metrics(&self) -> TextCacheMetrics {
        RENDERER.with(|renderer| renderer.borrow().cache_metrics())
    }

    pub fn reset_cache_metrics(&self) {
        RENDERER.with(|renderer| renderer.borrow().reset_cache_metrics());
    }

    pub fn measure_styled(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        RENDERER.with(|renderer| {
            renderer.borrow().measure_styled(
                text,
                font_family,
                font_size,
                font_weight,
                line_height,
                max_width,
            )
        })
    }

    pub(crate) fn measure_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        RENDERER.with(|renderer| renderer.borrow().measure_text_style(text, style, max_width))
    }

    pub fn measure_styled_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        font_style: FontStyle,
        line_height: f32,
        max_width: Option<f32>,
    ) -> (f32, f32) {
        RENDERER.with(|renderer| {
            renderer.borrow().measure_styled_with_font_style(
                text,
                font_family,
                font_size,
                font_weight,
                font_style,
                line_height,
                max_width,
            )
        })
    }

    pub fn truncate_with_ellipsis_shaped(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        max_width: f32,
    ) -> Option<String> {
        RENDERER.with(|renderer| {
            renderer.borrow().truncate_with_ellipsis_shaped(
                text,
                font_family,
                font_size,
                font_weight,
                line_height,
                max_width,
            )
        })
    }

    pub fn truncate_with_ellipsis_shaped_with_font_style(
        &self,
        text: &str,
        font_family: &str,
        font_size: f32,
        font_weight: u16,
        font_style: FontStyle,
        line_height: f32,
        max_width: f32,
    ) -> Option<String> {
        RENDERER.with(|renderer| {
            renderer
                .borrow()
                .truncate_with_ellipsis_shaped_with_font_style(
                    text,
                    font_family,
                    font_size,
                    font_weight,
                    font_style,
                    line_height,
                    max_width,
                )
        })
    }

    pub(crate) fn truncate_with_ellipsis_shaped_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        max_width: f32,
    ) -> Option<String> {
        RENDERER.with(|renderer| {
            renderer
                .borrow()
                .truncate_with_ellipsis_shaped_with_text_style(text, style, max_width)
        })
    }

    pub(crate) fn wrapped_line_starts_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        max_width: f32,
    ) -> Option<Vec<usize>> {
        RENDERER.with(|renderer| {
            renderer
                .borrow()
                .wrapped_line_starts_with_text_style(text, style, max_width)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_clipped(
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
        RENDERER.with(|renderer| {
            renderer.borrow().render_clipped(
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
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_clipped_with_font_style(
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
        RENDERER.with(|renderer| {
            renderer.borrow().render_clipped_with_font_style(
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
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_clipped_on_canvas(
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
        RENDERER.with(|renderer| {
            renderer.borrow().render_clipped_on_canvas(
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
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_clipped_on_canvas_with_font_style(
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
        RENDERER.with(|renderer| {
            renderer.borrow().render_clipped_on_canvas_with_font_style(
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
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_clipped_on_canvas_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        align: TextAlign,
        color: Color,
        canvas: &Canvas,
        x: i32,
        y: i32,
        clip: (u32, u32, u32, u32),
        max_width: Option<f32>,
    ) {
        RENDERER.with(|renderer| {
            renderer.borrow().render_clipped_on_canvas_with_text_style(
                text, style, align, color, canvas, x, y, clip, max_width,
            );
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn selection_geometry(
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
        RENDERER.with(|renderer| {
            renderer.borrow().selection_geometry(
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
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn selection_geometry_with_font_style(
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
        RENDERER.with(|renderer| {
            renderer.borrow().selection_geometry_with_font_style(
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
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn selection_geometry_with_text_style(
        &self,
        text: &str,
        style: TextPaintStyle<'_>,
        align: TextAlign,
        max_width: Option<f32>,
        anchor: (f32, f32),
        focus: (f32, f32),
    ) -> Option<TextSelectionGeometry> {
        RENDERER.with(|renderer| {
            renderer
                .borrow()
                .selection_geometry_with_text_style(text, style, align, max_width, anchor, focus)
        })
    }
}

fn text_config<'a>(
    font_system: &FontSystem,
    font_family: &'a str,
    font_size: f32,
    font_weight: u16,
    font_style: FontStyle,
    line_height: f32,
    letter_spacing: f32,
    max_width: Option<f32>,
    align: TextAlign,
) -> (Attrs<'a>, Metrics, Option<f32>, Align) {
    let family = primary_family(font_system, font_family);
    let attrs = Attrs::new()
        .family(family)
        .style(cosmic_font_style(font_style))
        .weight(Weight(font_weight.max(100)))
        .letter_spacing(letter_spacing_em(letter_spacing, font_size));
    let metrics = Metrics::new(
        font_size.max(1.0),
        (font_size * line_height.max(1.0)).max(1.0),
    );
    let width = max_width.filter(|value| *value > 0.0);
    let align = match align {
        TextAlign::Left => Align::Left,
        TextAlign::Center => Align::Center,
        TextAlign::Right => Align::Right,
    };
    (attrs, metrics, width, align)
}

fn text_attrs(
    font_system: &FontSystem,
    aliases: &HashMap<String, String>,
    font_family: &str,
    font_size: f32,
    font_weight: u16,
    font_style: FontStyle,
    letter_spacing: f32,
    features: &str,
) -> AttrsOwned {
    let family = primary_family_owned(font_system, aliases, font_family);
    let weight = shaping_weight(font_system, family.as_family(), font_weight.max(100));
    let attrs = Attrs::new()
        .family(family.as_family())
        .style(cosmic_font_style(font_style))
        .weight(Weight(weight))
        .letter_spacing(letter_spacing_em(letter_spacing, font_size))
        .font_features(font_features(features));
    AttrsOwned::new(&attrs)
}

/// OpenType features from a `font-features` attribute: four-letter tags
/// separated by spaces or commas, `tag` to enable, `-tag` to disable and
/// `tag=value` to select an alternate. Malformed entries are ignored.
fn font_features(source: &str) -> cosmic_text::FontFeatures {
    let mut features = cosmic_text::FontFeatures::new();
    for entry in source.split([',', ' ']).filter(|entry| !entry.is_empty()) {
        let (name, value) = match entry.split_once('=') {
            Some((name, value)) => match value.parse::<u32>() {
                Ok(value) => (name, value),
                Err(_) => continue,
            },
            None => match entry.strip_prefix('-') {
                Some(name) => (name, 0),
                None => (entry, 1),
            },
        };
        if let Ok(tag) = <[u8; 4]>::try_from(name.as_bytes()) {
            features.set(cosmic_text::FeatureTag::new(&tag), value);
        }
    }
    features
}

fn letter_spacing_em(letter_spacing: f32, font_size: f32) -> f32 {
    if letter_spacing.is_finite() && font_size.is_finite() && font_size.abs() > f32::EPSILON {
        letter_spacing / font_size
    } else {
        0.0
    }
}

fn cosmic_font_style(font_style: FontStyle) -> CosmicStyle {
    match font_style {
        FontStyle::Normal => CosmicStyle::Normal,
        FontStyle::Italic => CosmicStyle::Italic,
    }
}

fn primary_family_owned(
    font_system: &FontSystem,
    aliases: &HashMap<String, String>,
    font_family: &str,
) -> FamilyOwned {
    for family in font_family
        .split(',')
        .map(|part| part.trim().trim_matches('"').trim_matches('\''))
        .filter(|part| !part.is_empty())
    {
        let family = aliases.get(family).map(String::as_str).unwrap_or(family);
        match family.to_ascii_lowercase().as_str() {
            "serif" => return FamilyOwned::Serif,
            "sans-serif" | "sans" | "system-ui" => return FamilyOwned::SansSerif,
            "monospace" | "mono" => return FamilyOwned::Monospace,
            "cursive" => return FamilyOwned::Cursive,
            "fantasy" => return FamilyOwned::Fantasy,
            _ if named_family_is_available(font_system, family) => {
                return FamilyOwned::new(Family::Name(family));
            }
            _ => {}
        }
    }

    FamilyOwned::new(fallback_text_family(font_system))
}

fn primary_family<'a>(font_system: &FontSystem, font_family: &'a str) -> Family<'a> {
    for family in font_family
        .split(',')
        .map(|part| part.trim().trim_matches('"').trim_matches('\''))
        .filter(|part| !part.is_empty())
    {
        match family.to_ascii_lowercase().as_str() {
            "serif" => return Family::Serif,
            "sans-serif" | "sans" | "system-ui" => return Family::SansSerif,
            "monospace" | "mono" => return Family::Monospace,
            "cursive" => return Family::Cursive,
            "fantasy" => return Family::Fantasy,
            _ if named_family_is_available(font_system, family) => return Family::Name(family),
            _ => {}
        }
    }

    fallback_text_family(font_system)
}

fn fallback_text_family(font_system: &FontSystem) -> Family<'static> {
    // cosmic-text maps generic sans-serif to Open Sans. When Open Sans is
    // absent, fontdb can pick an arbitrary installed face, including an icon
    // font. Prefer a verified ordinary text family first.
    const TEXT_FALLBACKS: &[&str] = &[
        "Inter",
        "Noto Sans",
        "DejaVu Sans",
        "Liberation Sans",
        "Ubuntu",
        "Arial",
    ];

    TEXT_FALLBACKS
        .iter()
        .copied()
        .find(|family| named_family_is_available(font_system, family))
        .map(Family::Name)
        .unwrap_or(Family::SansSerif)
}

fn named_family_is_available(font_system: &FontSystem, family: &str) -> bool {
    let key = NamedFontAvailabilityKey {
        family: family.to_owned(),
        resource_revision: resource_revision(),
    };
    NAMED_FONT_AVAILABILITY.with(|cache| {
        if let Some(available) = cache.borrow_mut().get(&key).copied() {
            return available;
        }
        let available = font_system.db().faces().any(|face| {
            face.families
                .iter()
                .any(|(candidate, _)| candidate.eq_ignore_ascii_case(family))
        });
        cache.borrow_mut().insert(
            key,
            available,
            std::mem::size_of::<NamedFontAvailabilityKey>()
                + std::mem::size_of::<bool>()
                + family.len()
                + 2 * std::mem::size_of::<usize>(),
        );
        available
    })
}

/// cosmic-text only shapes with a family that has a face at exactly the
/// requested weight and otherwise moves on to another family, so a static
/// family is asked for the weight it does have. Variable families keep the
/// requested weight for their axis.
fn shaping_weight(font_system: &FontSystem, family: Family<'_>, requested: u16) -> u16 {
    let name = font_system.db().family_name(&family);
    let key = NamedFontAvailabilityKey {
        family: name.to_owned(),
        resource_revision: resource_revision(),
    };
    STATIC_FACE_WEIGHTS.with(|cache| {
        if let Some(weights) = cache.borrow_mut().get(&key) {
            return nearest_weight(weights, requested);
        }
        let weights = static_face_weights(font_system.db(), name);
        let nearest = nearest_weight(&weights, requested);
        let bytes = std::mem::size_of::<NamedFontAvailabilityKey>()
            + std::mem::size_of::<Vec<u16>>()
            + name.len()
            + weights.capacity() * std::mem::size_of::<u16>();
        cache.borrow_mut().insert(key, weights, bytes);
        nearest
    })
}

/// Ascending weights of a family's faces; empty for a missing family or one
/// with a variable face.
fn static_face_weights(database: &fontdb::Database, family: &str) -> Vec<u16> {
    let mut weights = Vec::new();
    for face in database.faces() {
        if !face.families.iter().any(|(name, _)| name == family) {
            continue;
        }
        let variable = database
            .with_face_data(face.id, |data, index| {
                swash::FontRef::from_index(data, index as usize)
                    .is_some_and(|font| font.variations().next().is_some())
            })
            .unwrap_or(false);
        if variable {
            return Vec::new();
        }
        weights.push(face.weight.0);
    }
    weights.sort_unstable();
    weights.dedup();
    weights
}

/// CSS Fonts 4 §5.2 weight matching over ascending `weights`.
fn nearest_weight(weights: &[u16], requested: u16) -> u16 {
    let below = || weights.iter().rev().find(|weight| **weight <= requested);
    let above = || weights.iter().find(|weight| **weight >= requested);
    let found = match requested {
        400..=500 => weights
            .iter()
            .find(|weight| (requested..=500).contains(*weight))
            .or_else(below)
            .or_else(above),
        0..400 => below().or_else(above),
        _ => above().or_else(below),
    };
    found.copied().unwrap_or(requested)
}

#[cfg(test)]
mod font_family_tests {
    use super::{Family, FontSystem, nearest_weight, primary_family};

    #[test]
    fn a_missing_weight_takes_the_nearest_face_in_css_order() {
        let regular_bold = [400, 700];
        assert_eq!(nearest_weight(&regular_bold, 600), 700);
        assert_eq!(nearest_weight(&regular_bold, 800), 700);
        assert_eq!(nearest_weight(&regular_bold, 500), 400);
        assert_eq!(nearest_weight(&regular_bold, 300), 400);
        assert_eq!(nearest_weight(&[300, 500, 700], 400), 500);
        assert_eq!(nearest_weight(&[300, 700], 400), 300);
        assert_eq!(nearest_weight(&[], 600), 600);
    }

    #[test]
    fn unavailable_named_family_does_not_remain_the_selected_face() {
        let font_system = FontSystem::new();
        match primary_family(&font_system, "__mesh_missing_font__") {
            Family::Name(family) => assert_ne!(family, "__mesh_missing_font__"),
            Family::SansSerif => {}
            other => panic!("expected a sans-serif fallback, got {other:?}"),
        }
    }
}

fn wrap_for(max_width: Option<f32>, white_space: WhiteSpace) -> Wrap {
    if max_width.is_some() && white_space != WhiteSpace::Nowrap {
        Wrap::Word
    } else {
        Wrap::None
    }
}

fn cosmic_color(color: Color) -> cosmic_text::Color {
    cosmic_text::Color::rgba(color.r, color.g, color.b, color.a)
}

fn order_cursors(a: Cursor, b: Cursor) -> (Cursor, Cursor) {
    match a.cmp(&b) {
        Ordering::Greater => (b, a),
        _ => (a, b),
    }
}

fn extract_selected_text(text: &str, start: Cursor, end: Cursor) -> String {
    if start == end {
        return String::new();
    }

    let lines: Vec<&str> = text.split('\n').collect();
    let mut output = String::new();

    for line_index in start.line..=end.line {
        let Some(line) = lines.get(line_index).copied() else {
            break;
        };
        let line_start = if line_index == start.line {
            start.index.min(line.len())
        } else {
            0
        };
        let line_end = if line_index == end.line {
            end.index.min(line.len())
        } else {
            line.len()
        };

        if line_start <= line_end {
            output.push_str(&line[line_start..line_end]);
        }

        if line_index != end.line {
            output.push('\n');
        }
    }

    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_fonts_load_on_first_text_use_unless_a_database_is_set() {
        let renderer = TextRenderer::new();
        assert!(!renderer.engine.borrow().font_system_loaded);
        renderer.measure("text", "sans-serif", 14.0, None);
        assert!(renderer.engine.borrow().font_system_loaded);
        assert!(renderer.engine.borrow().font_system.db().len() > 0);

        let renderer = TextRenderer::new();
        renderer.set_font_database(fontdb::Database::new());
        renderer.engine.borrow_mut().ensure_font_system();
        assert_eq!(renderer.engine.borrow().font_system.db().len(), 0);
    }

    #[test]
    fn font_features_parse_tags_switches_and_alternates() {
        let features = font_features("tnum, -liga ss01=2 bogus x=1 cv01=z");
        let tags: Vec<_> = features
            .features
            .iter()
            .map(|feature| (feature.tag.as_bytes().to_vec(), feature.value))
            .collect();
        assert_eq!(
            tags,
            [(b"tnum".to_vec(), 1), (b"liga".to_vec(), 0), (b"ss01".to_vec(), 2)]
        );
    }

    #[test]
    fn max_lines_limits_the_measured_height_of_wrapped_text() {
        let renderer = TextRenderer::new();
        let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
        let mut context = TextMeasureContext::new(text, "Inter", 14.0, 400, 1.4, Some(80.0));
        let (_, full_height) = renderer.measure_text_context(&context);
        context.max_lines = Some(2);
        let (width, height) = renderer.measure_text_context(&context);
        let line = 14.0 * 1.4;
        assert!(full_height > 2.5 * line);
        assert!((height - 2.0 * line).abs() < 1.0, "height {height}");
        assert!(width <= 80.0);
    }

    fn typeset(family: &'static str, size: f32) -> TextPaintStyle<'static> {
        TextPaintStyle {
            font_family: family,
            font_size: size,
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

    /// The first of `families` installed here for which `usable` holds.
    fn installed_family(
        renderer: &TextRenderer,
        families: &[&'static str],
        usable: impl Fn(&'static str) -> bool,
    ) -> Option<&'static str> {
        renderer.measure("load", "sans-serif", 14.0, None);
        let found = families.iter().copied().find(|family| {
            named_family_is_available(&renderer.engine.borrow().font_system, family)
                && usable(family)
        });
        if found.is_none() {
            eprintln!("skipped: none of {families:?} is installed");
        }
        found
    }

    /// Ink bounds of `text` painted at (20, 20), as `(left, right, top, bottom)`.
    fn ink(
        renderer: &TextRenderer,
        text: &str,
        style: TextPaintStyle<'_>,
        wrap: Option<f32>,
    ) -> (u32, u32, u32, u32) {
        let (width, height) = (900, 400);
        let mut buffer = PixelBuffer::new(width, height);
        let mut session = PixelCanvasSession::new(&mut buffer);
        session.with_canvas(|canvas| {
            renderer.render_clipped_on_canvas_with_text_style(
                text,
                style,
                TextAlign::Left,
                Color::BLACK,
                canvas,
                20,
                20,
                (0, 0, width, height),
                wrap,
            );
        });
        drop(session);
        let mut bounds = (u32::MAX, 0, u32::MAX, 0);
        for (index, pixel) in buffer.data().chunks_exact(4).enumerate() {
            if pixel[3] > 40 {
                let (x, y) = (index as u32 % width, index as u32 / width);
                bounds = (
                    bounds.0.min(x),
                    bounds.1.max(x),
                    bounds.2.min(y),
                    bounds.3.max(y),
                );
            }
        }
        assert!(bounds.0 != u32::MAX, "{text:?} painted nothing");
        bounds
    }

    #[test]
    fn kerning_narrows_measured_and_painted_text_alike() {
        let renderer = TextRenderer::new();
        let text = "AVAVAVAVAV";
        let measure = |style| renderer.measure_text_style(text, style, None).0;
        let without = |family| TextPaintStyle {
            shaping_features: "kern=0",
            ..typeset(family, 40.0)
        };
        let Some(family) = installed_family(
            &renderer,
            &["DejaVu Sans", "Liberation Sans", "Noto Sans", "Rubik"],
            |family| measure(typeset(family, 40.0)) < measure(without(family)) - 2.0,
        ) else {
            return;
        };
        let measured = measure(without(family)) - measure(typeset(family, 40.0));
        let painted = ink(&renderer, text, without(family), None).1 as f32
            - ink(&renderer, text, typeset(family, 40.0), None).1 as f32;
        assert!(
            (measured - painted).abs() <= 1.5,
            "{family}: kerning takes {measured}px measured and {painted}px painted"
        );
    }

    #[test]
    fn tabular_numbers_give_every_digit_one_advance() {
        let renderer = TextRenderer::new();
        let width = |family, digit: char, features| {
            let style = TextPaintStyle {
                shaping_features: features,
                ..typeset(family, 40.0)
            };
            let text = digit.to_string().repeat(8);
            renderer.measure_text_style(&text, style, None).0
        };
        let Some(family) = installed_family(
            &renderer,
            &[
                "Inter",
                "Rubik",
                "Gabarito",
                "TeX Gyre Heros",
                "TeX Gyre Pagella",
            ],
            |family| {
                (width(family, '1', "pnum") - width(family, '0', "pnum")).abs() > 2.0
                    && (width(family, '1', "tnum") - width(family, '0', "tnum")).abs() < 0.01
            },
        ) else {
            return;
        };
        for digit in '1'..='9' {
            assert!(
                (width(family, digit, "tnum") - width(family, '0', "tnum")).abs() < 0.01,
                "{family}: {digit} differs from 0"
            );
        }
        // A digit pushed along by eight others lands on the same pixel.
        let style = TextPaintStyle {
            shaping_features: "tnum",
            ..typeset(family, 40.0)
        };
        let ones = ink(&renderer, "111111110", style, None).1;
        let zeros = ink(&renderer, "000000000", style, None).1;
        assert!(ones.abs_diff(zeros) <= 1, "{family}: {ones} and {zeros}");
    }

    #[test]
    fn tracking_moves_painted_glyphs_as_far_as_it_widens_the_measure() {
        let renderer = TextRenderer::new();
        let plain = typeset("sans-serif", 24.0);
        for spacing in [-1.0, 2.0, 5.0] {
            let tracked = TextPaintStyle {
                letter_spacing: spacing,
                ..plain
            };
            let widened = renderer.measure_text_style("HHHHHHHH", tracked, None).0
                - renderer.measure_text_style("HHHHHHHH", plain, None).0;
            assert!(
                (widened - 8.0 * spacing).abs() < 0.1,
                "{spacing}: {widened}"
            );
            let moved = ink(&renderer, "HHHHHHHH", tracked, None).1 as f32
                - ink(&renderer, "HHHHHHHH", plain, None).1 as f32;
            assert!((moved - 7.0 * spacing).abs() <= 1.0, "{spacing}: {moved}");
        }
    }

    #[test]
    fn leading_spaces_measured_and_painted_lines_alike() {
        let renderer = TextRenderer::new();
        for line_height in [1.0, 1.4, 2.0] {
            let style = TextPaintStyle {
                line_height,
                ..typeset("sans-serif", 20.0)
            };
            let (_, height) = renderer.measure_text_style("H\nH\nH\nH", style, None);
            assert!(
                (height - 4.0 * 20.0 * line_height).abs() < 0.1,
                "{line_height}: {height}"
            );
            let one = ink(&renderer, "H", style, None).3;
            let four = ink(&renderer, "H\nH\nH\nH", style, None).3;
            let expected = 3.0 * 20.0 * line_height;
            assert!(
                ((four - one) as f32 - expected).abs() <= 1.0,
                "{line_height}: last line {} below the first, not {expected}",
                four - one
            );
        }
    }

    #[test]
    fn font_metrics_describe_the_glyphs_text_is_drawn_with() {
        let renderer = TextRenderer::new();
        let Some(family) = installed_family(
            &renderer,
            &["DejaVu Sans", "Liberation Sans", "Noto Sans"],
            |_| true,
        ) else {
            return;
        };
        let query = |font_family| FontMetricsQuery {
            font_family,
            font_weight: 400,
            font_style: FontStyle::Normal,
        };
        let metrics = renderer.font_metrics(&query(family));
        let zeros = renderer
            .measure("0".repeat(60).as_str(), family, 15.0, None)
            .0;
        assert!((metrics.zero_advance * 15.0 * 60.0 - zeros).abs() < 0.5);
        let (_, _, top, bottom) = ink(&renderer, "x", typeset(family, 200.0), None);
        assert!(
            (metrics.x_height * 200.0 - (bottom - top + 1) as f32).abs() <= 2.0,
            "x-height {} for {} painted rows",
            metrics.x_height * 200.0,
            bottom - top + 1
        );

        renderer.set_font_aliases(HashMap::from([(
            String::from("Body"),
            String::from("DejaVu Sans Mono"),
        )]));
        let body = renderer.font_metrics(&query("Body"));
        let mono = renderer.font_metrics(&query("DejaVu Sans Mono"));
        assert_eq!(body, mono, "an alias has the metrics of its face");
    }

    #[test]
    fn text_fits_the_box_it_was_measured_for_at_every_output_scale() {
        let renderer = TextRenderer::new();
        let mut broken = Vec::new();
        for family in [
            "DejaVu Sans Mono",
            "JetBrainsMono Nerd Font",
            "DejaVu Sans",
            "Fira Code",
        ] {
            for size in 8..=32 {
                for scale in [1.0, 1.2, 1.25, 1.5, 1.6, 1.75, 2.0] {
                    let logical = typeset(family, size as f32);
                    let device = TextPaintStyle {
                        font_size: size as f32 * scale,
                        ..logical
                    };
                    for text in ["Applications", "ten chars!", "one two three four five"] {
                        let width = renderer.measure_text_style(text, logical, None).0.ceil();
                        let painted = renderer.measure_text_style(text, device, None).0;
                        let room = super::super::painter::text_room(width * scale);
                        if painted > room {
                            broken.push((family, size, scale, painted - room));
                        }
                        let lines = renderer.measure_text_style(text, device, Some(room)).1;
                        assert!(
                            lines < 2.0 * device.font_size * device.line_height,
                            "{family} {size}px at {scale} wraps {text:?}"
                        );
                    }
                }
            }
        }
        assert!(
            broken.is_empty(),
            "{} cases, first {:?}",
            broken.len(),
            &broken[..broken.len().min(6)]
        );
    }

    #[test]
    fn wrapped_line_starts_are_byte_offsets_across_paragraphs() {
        let renderer = TextRenderer::new();
        let style = TextPaintStyle {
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
        };
        let starts = renderer
            .wrapped_line_starts_with_text_style("ab\ncd", style, 400.0)
            .expect("left-to-right text reports its line starts");
        assert_eq!(starts, vec![0, 3]);
    }

    #[test]
    fn a_new_wrapping_width_rewraps_shaped_text_with_fresh_results() {
        let text = "a paragraph long enough to wrap onto several lines at a narrow width";
        let fresh = TextRenderer::new().measure(text, "sans-serif", 14.0, Some(90.0));
        let renderer = TextRenderer::new();
        let wide = renderer.measure(text, "sans-serif", 14.0, Some(400.0));
        renderer.reset_cache_metrics();
        let narrow = renderer.measure(text, "sans-serif", 14.0, Some(90.0));
        assert_eq!(narrow, fresh, "re-wrapping matches shaping at that width");
        assert!(narrow.1 > wide.1, "the narrow width wraps onto more lines");
        let metrics = renderer.cache_metrics();
        assert_eq!(metrics.layout_rewraps, 1);
        assert_eq!(metrics.layout_hits, 0);
        assert_eq!(renderer.measure(text, "sans-serif", 14.0, Some(400.0)), wide);
    }

    #[test]
    fn icon_revision_retains_layouts_and_font_database_change_invalidates_them() {
        use mesh_core_elements::TextMeasurer;

        let _resources = crate::resource_state_test_lock();
        let renderer = TextRenderer::new();
        renderer.measure("stable text", "sans-serif", 14.0, None);
        renderer.reset_cache_metrics();
        let before = renderer.revisions();
        mesh_core_resources::advance_resource_revision();
        renderer.measure("stable text", "sans-serif", 14.0, None);
        assert_eq!(renderer.revisions(), before);
        assert_eq!(renderer.cache_metrics().layout_hits, 1);
        assert_eq!(renderer.cache_metrics().layout_invalidations, 0);

        let database = renderer.engine.borrow().font_system.db().clone();
        renderer.set_font_database(database);
        assert_ne!(renderer.revisions(), before);
        renderer.measure("stable text", "sans-serif", 14.0, None);
        assert_eq!(renderer.cache_metrics().layout_misses, 1);
        assert_eq!(renderer.cache_metrics().layout_invalidations, 1);
    }

    #[test]
    #[ignore = "text layout reuse measurement"]
    fn icon_revision_text_layout_profile() {
        let _resources = crate::resource_state_test_lock();
        let labels = (0..100)
            .map(|i| format!("Settings label {i}"))
            .collect::<Vec<_>>();
        let renderer = TextRenderer::new();
        let mut samples = [Vec::new(), Vec::new()];
        for iteration in 0..6 {
            for old in [iteration % 2 == 0, iteration % 2 != 0] {
                for label in &labels {
                    renderer.measure(label, "sans-serif", 14.0, None);
                }
                let start = std::time::Instant::now();
                for _ in 0..10 {
                    mesh_core_resources::advance_resource_revision();
                    if old {
                        let mut engine = renderer.engine.borrow_mut();
                        engine.bump_measurer_base();
                        engine.layout_cache.clear();
                    }
                    for label in &labels {
                        std::hint::black_box(renderer.measure(label, "sans-serif", 14.0, None));
                    }
                }
                samples[usize::from(!old)].push(start.elapsed().as_secs_f64() * 1000.0);
            }
        }
        eprintln!(
            "100 labels x 10 icon revisions: cleared={:?} retained={:?} ms",
            samples[0], samples[1]
        );
    }

    /// Nanoseconds this thread has spent on a CPU.
    fn thread_cpu_ns() -> u64 {
        std::fs::read_to_string("/proc/thread-self/schedstat")
            .ok()
            .and_then(|stat| stat.split_whitespace().next()?.parse().ok())
            .unwrap_or(0)
    }

    #[test]
    #[ignore = "release-only cost of measuring a page of labels and a ticking list"]
    fn label_page_and_ticking_list_profile() {
        let _resources = crate::resource_state_test_lock();
        const FAMILY: &str = "Inter, Noto Sans, sans-serif";
        let renderer = TextRenderer::new();
        let measure = |text: &str, size: f32, width: Option<f32>| {
            std::hint::black_box(renderer.measure_styled(text, FAMILY, size, 400, 1.4, width));
        };
        measure("warm", 14.0, None);

        // A settings page: 300 labels, each measured unwrapped and at the
        // width of its column, as intrinsic sizing and layout both do.
        let labels = (0..300)
            .map(|i| format!("Preference row {i}: a label of ordinary length"))
            .collect::<Vec<_>>();
        let page = || {
            for label in &labels {
                measure(label, 14.0, None);
                measure(label, 14.0, Some(420.0));
            }
        };
        let start = thread_cpu_ns();
        page();
        let cold = thread_cpu_ns() - start;
        let mut warm = Vec::new();
        for _ in 0..15 {
            let start = thread_cpu_ns();
            for _ in 0..20 {
                page();
            }
            warm.push((thread_cpu_ns() - start) / (20 * 600));
        }
        warm.sort_unstable();

        // A list of 40 rows whose texts all change each second; every row is
        // measured once new and twice more by layout and paint.
        let mut tick_ns = Vec::new();
        for tick in 0..200u32 {
            let rows = (0..40u32)
                .map(|row| format!("{:02}:{:02}:{:02}  {} %  {}.{} MB/s", tick % 24, row, tick % 60, (tick + row) % 100, row, tick % 10))
                .collect::<Vec<_>>();
            let start = thread_cpu_ns();
            for row in &rows {
                measure(row, 13.0, None);
                measure(row, 13.0, None);
                measure(row, 13.0, None);
            }
            tick_ns.push((thread_cpu_ns() - start) / 40);
        }
        tick_ns.sort_unstable();

        println!(
            "MESH_PERF label_page cold_us={} warm_ns_per_measure p50={} min={} max={}",
            cold / 1000,
            warm[7],
            warm[0],
            warm[14]
        );
        println!(
            "MESH_PERF ticking_list ns_per_row p50={} p10={} p90={}",
            tick_ns[100], tick_ns[20], tick_ns[180]
        );
    }

    #[test]
    fn interned_alias_sets_never_share_layouts() {
        let mono = HashMap::from([("Inter".to_string(), "DejaVu Sans Mono".to_string())]);
        let serif = HashMap::from([("Inter".to_string(), "DejaVu Serif".to_string())]);
        let measure = |renderer: &TextRenderer| {
            renderer.measure_styled("Wide WWW text iii", "Inter", 14.0, 400, 1.2, None)
        };
        let fresh = |aliases: &HashMap<String, String>| {
            let renderer = TextRenderer::new();
            renderer.set_font_aliases(aliases.clone());
            measure(&renderer)
        };
        let (fresh_mono, fresh_serif) = (fresh(&mono), fresh(&serif));

        let renderer = TextRenderer::new();
        for _ in 0..3 {
            renderer.set_font_aliases(mono.clone());
            assert_eq!(measure(&renderer), fresh_mono);
            renderer.set_font_aliases(serif.clone());
            assert_eq!(measure(&renderer), fresh_serif);
            renderer.set_font_aliases(HashMap::new());
            measure(&renderer);
        }
        assert_eq!(renderer.cache_metrics().layout_misses, 3);
    }

    #[test]
    fn idle_release_unloads_the_faces_a_fallback_scan_loaded() {
        let _resources = crate::resource_state_test_lock();
        let mut database = fontdb::Database::new();
        database.load_system_fonts();
        if database.len() <= RETAINED_FONT_FACES_MAX {
            return;
        }
        let renderer = TextRenderer::new();
        renderer.set_font_database(database);
        let loaded = |renderer: &TextRenderer| {
            renderer
                .engine
                .borrow()
                .font_system
                .db()
                .faces()
                .filter(|face| matches!(face.source, fontdb::Source::SharedFile(..)))
                .count()
        };
        let plain = renderer.measure("Plain text", "sans-serif", 14.0, None);
        assert_eq!(renderer.engine.borrow_mut().release_unused_fonts(), 0);

        // No installed face maps a noncharacter, so shaping it tries them all.
        renderer.measure("\u{10FFFE}", "sans-serif", 14.0, None);
        let scanned = loaded(&renderer);
        assert!(scanned > RETAINED_FONT_FACES_MAX, "{scanned} faces loaded");
        let revisions = mesh_core_elements::TextMeasurer::revisions(&renderer);
        assert_eq!(renderer.engine.borrow_mut().release_unused_fonts(), scanned);
        assert_eq!(loaded(&renderer), 0);
        // Face IDs survive, so cached layouts and glyph images stay valid.
        assert_eq!(mesh_core_elements::TextMeasurer::revisions(&renderer), revisions);
        assert_eq!(renderer.measure("Plain text", "sans-serif", 14.0, None), plain);
        assert!(renderer.measure("Other words", "sans-serif", 14.0, None).0 > 0.0);
        assert!(loaded(&renderer) <= RETAINED_FONT_FACES_MAX);
    }

    #[test]
    fn override_only_font_role_uses_the_committed_face_for_layout_and_paint() {
        use mesh_core_resources::{FontFrontendBindings, FontRegistry};
        use std::collections::BTreeSet;

        let _resources = crate::resource_state_test_lock();
        let mut database = fontdb::Database::new();
        database.load_system_fonts();
        let families: BTreeSet<_> = database
            .faces()
            .filter_map(|face| face.families.first().map(|(family, _)| family.clone()))
            .collect();
        let renderer = TextRenderer::new();
        renderer.set_font_database(database);
        let sample = "Wide WWW text iii";
        let measure = |family| renderer.measure(sample, family, 18.0, None);
        let paint = |family| {
            let mut pixels = PixelBuffer::new(240, 40);
            renderer.render_clipped(
                sample,
                family,
                18.0,
                400,
                1.2,
                TextAlign::Left,
                Color::WHITE,
                &mut pixels,
                0,
                0,
                (0, 0, 240, 40),
                None,
            );
            pixels
        };
        let module = "@test/front";
        let role = "preview-editorial";
        let fallback = paint(role);
        let samples = || {
            families.iter().filter_map(|family| {
                let pixels = paint(family);
                pixels
                    .data()
                    .chunks_exact(4)
                    .any(|pixel| pixel[3] != 0)
                    .then_some((family, pixels))
            })
        };
        let (author_family, author_pixels) = samples()
            .find(|(_, pixels)| pixels.data() != fallback.data())
            .expect("a text face visually distinct from the fallback");
        let author_size = measure(author_family);
        let (user_family, user_pixels) = samples()
            .find(|(family, pixels)| {
                pixels.data() != author_pixels.data() && measure(family) != author_size
            })
            .expect("a text face with different pixels and measurements");
        let user_size = measure(user_family);
        let mut registry = FontRegistry::new(families.iter().cloned());
        let mut binding = FontFrontendBindings::default();
        binding
            .author_overrides
            .insert(role.into(), author_family.clone());
        for (user_override, expected_size, expected_pixels) in [
            (None, author_size, &author_pixels),
            (Some(user_family), user_size, &user_pixels),
            (None, author_size, &author_pixels),
        ] {
            binding.user_overrides = user_override
                .map(|family| [(role.into(), family.clone())].into())
                .unwrap_or_default();
            registry
                .set_frontend_bindings(vec![(module.into(), binding.clone())])
                .unwrap();
            renderer
                .set_font_aliases((*registry.shared_reference_aliases_for_module(module)).clone());
            assert_eq!(measure(role), expected_size);
            assert_eq!(paint(role).data(), expected_pixels.data());
        }
    }

    // cargo test -p mesh-core-render --release -- alternating_font_alias_surfaces_profile --ignored --nocapture
    #[test]
    #[ignore = "release-only font-alias surface alternation profile"]
    fn alternating_font_alias_surfaces_profile() {
        use mesh_core_elements::TextMeasurer;

        // Two surfaces painting in turn, one with a module font override.
        let plain = HashMap::new();
        let overridden = HashMap::from([("Inter".to_string(), "DejaVu Sans".to_string())]);
        let renderer = TextRenderer::new();
        let labels = (0..40)
            .map(|index| format!("label {index}"))
            .collect::<Vec<_>>();
        let frames = 200u32;
        let mut revisions = std::collections::HashSet::new();
        let started = std::time::Instant::now();
        for frame in 0..frames {
            let aliases = if frame % 2 == 0 { &plain } else { &overridden };
            renderer.set_font_aliases(aliases.clone());
            revisions.insert(renderer.revisions().measurer_revision);
            for label in &labels {
                std::hint::black_box(renderer.measure_styled(label, "Inter", 14.0, 400, 1.2, None));
            }
        }
        let elapsed = started.elapsed();
        let metrics = renderer.cache_metrics();
        eprintln!(
            "{frames} alternating surface frames x {} labels: {elapsed:?}; layout hits {} misses {} invalidations {}; distinct measurer revisions {}",
            labels.len(),
            metrics.layout_hits,
            metrics.layout_misses,
            metrics.layout_invalidations,
            revisions.len(),
        );
        let hit_ratio =
            metrics.layout_hits as f64 / (metrics.layout_hits + metrics.layout_misses) as f64;
        println!("MESH_PERF metric=alias_alternation_layout_hit_ratio value={hit_ratio:.6}");
        assert_eq!(
            revisions.len(),
            2,
            "each alias set keeps one measurer revision"
        );
        assert!(
            hit_ratio >= 0.95,
            "alternating alias sets must reuse their layouts"
        );
    }

    #[test]
    fn selection_geometry_spans_wrapped_lines() {
        let geometry = TextRenderer::new()
            .selection_geometry(
                "alpha beta gamma delta epsilon",
                "Inter",
                14.0,
                400,
                1.4,
                TextAlign::Left,
                Some(64.0),
                (0.0, 0.0),
                (1000.0, 1000.0),
            )
            .expect("geometry");

        assert_eq!(geometry.selected_text, "alpha beta gamma delta epsilon");
        assert!(
            geometry.highlights.len() >= 2,
            "wrapped text should produce multiple highlighted line rects"
        );
    }

    #[test]
    fn selection_geometry_preserves_utf8_boundaries() {
        let utf8 = extract_selected_text(
            "cafe\u{301} nai\u{308}ve",
            Cursor::new(0, 0),
            Cursor::new(0, "cafe\u{301} nai\u{308}ve".len()),
        );
        assert_eq!(utf8, "cafe\u{301} nai\u{308}ve");
    }

    #[test]
    fn text_cache_reuses_unchanged_measure_layout() {
        let renderer = TextRenderer::new();
        renderer.reset_cache_metrics();

        let first = renderer.measure_styled("cached text", "Inter", 14.0, 400, 1.2, Some(120.0));
        let second = renderer.measure_styled("cached text", "Inter", 14.0, 400, 1.2, Some(120.0));
        let metrics = renderer.cache_metrics();

        assert_eq!(first, second);
        assert_eq!(metrics.layout_misses, 1);
        assert_eq!(metrics.layout_hits, 1);
        assert_eq!(metrics.shaped_entries, 1);
        assert!(metrics.glyph_cache_active);
    }

    #[test]
    fn text_cache_misses_when_font_style_changes() {
        let renderer = TextRenderer::new();
        renderer.reset_cache_metrics();

        renderer.measure_styled_with_font_style(
            "styled text",
            "Inter",
            14.0,
            400,
            FontStyle::Normal,
            1.2,
            Some(120.0),
        );
        renderer.measure_styled_with_font_style(
            "styled text",
            "Inter",
            14.0,
            400,
            FontStyle::Italic,
            1.2,
            Some(120.0),
        );
        let metrics = renderer.cache_metrics();

        assert_eq!(metrics.layout_misses, 2);
        assert_eq!(metrics.layout_hits, 0);
        assert_eq!(metrics.shaped_entries, 2);
    }

    #[test]
    fn text_layout_cache_reports_bounded_resident_bytes() {
        let renderer = TextRenderer::new();
        renderer.reset_cache_metrics();

        renderer.measure_styled("cached text", "Inter", 14.0, 400, 1.2, Some(120.0));
        let metrics = renderer.cache_metrics();

        assert_eq!(metrics.shaped_entries, 1);
        assert!(metrics.layout_cache_bytes > 0);
        assert_eq!(
            metrics.layout_cache_max_bytes,
            TEXT_LAYOUT_CACHE_MAX_BYTES as u64
        );
        assert!(metrics.layout_cache_bytes <= metrics.layout_cache_max_bytes);
    }

    #[test]
    fn oversized_text_layouts_are_not_admitted_to_the_cache() {
        let buffer = Buffer::new_empty(Metrics::new(14.0, 18.0));

        assert!(estimated_text_layout_bytes(32, 8, &buffer).is_some());
        assert!(estimated_text_layout_bytes(MAX_TEXT_LAYOUT_TEXT_BYTES + 1, 8, &buffer).is_none());
        assert!(
            estimated_text_layout_bytes(32, MAX_TEXT_LAYOUT_FAMILY_BYTES + 1, &buffer).is_none()
        );
    }

    #[test]
    fn text_layout_cache_key_includes_resource_revision() {
        let base = text_layout_cache_key(
            "revisioned text",
            "Inter",
            14.0f32.to_bits(),
            400,
            FontStyle::Normal,
            0.0f32.to_bits(),
            1.2f32.to_bits(),
            TextDirection::Ltr,
            WhiteSpace::Normal,
            "",
            "",
            Some(120.0f32.to_bits()),
            TextAlign::Left,
            7,
            0,
        );
        let changed = text_layout_cache_key(
            "revisioned text",
            "Inter",
            14.0f32.to_bits(),
            400,
            FontStyle::Normal,
            0.0f32.to_bits(),
            1.2f32.to_bits(),
            TextDirection::Ltr,
            WhiteSpace::Normal,
            "",
            "",
            Some(120.0f32.to_bits()),
            TextAlign::Left,
            8,
            0,
        );
        assert_ne!(base, changed);
    }

    #[test]
    fn text_layout_cache_key_includes_font_style() {
        let normal = text_layout_cache_key(
            "styled text",
            "Inter",
            14.0f32.to_bits(),
            400,
            FontStyle::Normal,
            0.0f32.to_bits(),
            1.2f32.to_bits(),
            TextDirection::Ltr,
            WhiteSpace::Normal,
            "",
            "",
            Some(120.0f32.to_bits()),
            TextAlign::Left,
            7,
            0,
        );
        let italic = text_layout_cache_key(
            "styled text",
            "Inter",
            14.0f32.to_bits(),
            400,
            FontStyle::Italic,
            0.0f32.to_bits(),
            1.2f32.to_bits(),
            TextDirection::Ltr,
            WhiteSpace::Normal,
            "",
            "",
            Some(120.0f32.to_bits()),
            TextAlign::Left,
            7,
            0,
        );
        assert_ne!(normal, italic);
    }

    #[test]
    fn text_layout_cache_key_includes_complete_measure_context() {
        let mut context =
            TextMeasureContext::new("context text", "Inter", 14.0, 400, 1.2, Some(120.0));
        let base = TextLayoutParams::from_context(&context, TextAlign::Left, 7, 3).cache_key;

        context.letter_spacing = 0.5;
        assert_ne!(
            base,
            TextLayoutParams::from_context(&context, TextAlign::Left, 7, 3).cache_key
        );
        context.letter_spacing = 0.0;
        context.text_direction = TextDirection::Rtl;
        assert_ne!(
            base,
            TextLayoutParams::from_context(&context, TextAlign::Left, 7, 3).cache_key
        );
        context.text_direction = TextDirection::Ltr;
        context.white_space = WhiteSpace::Nowrap;
        assert_ne!(
            base,
            TextLayoutParams::from_context(&context, TextAlign::Left, 7, 3).cache_key
        );
        context.white_space = WhiteSpace::Normal;
        context.language = "ar";
        assert_ne!(
            base,
            TextLayoutParams::from_context(&context, TextAlign::Left, 7, 3).cache_key
        );
        context.language = "";
        context.shaping_features = "liga=0";
        assert_ne!(
            base,
            TextLayoutParams::from_context(&context, TextAlign::Left, 7, 3).cache_key
        );
        assert_ne!(
            base,
            TextLayoutParams::from_context(&context, TextAlign::Left, 7, 4).cache_key
        );
    }

    #[test]
    fn emoji_pixels_are_premultiplied_before_compositing() {
        let renderer = TextRenderer::new();
        let mut buffer = PixelBuffer::new(120, 60);
        renderer.render_clipped(
            "🍓👽",
            "Noto Color Emoji",
            24.0,
            400,
            1.2,
            TextAlign::Left,
            Color::BLACK,
            &mut buffer,
            4,
            4,
            (0, 0, 120, 60),
            None,
        );
        for pixel in buffer.data().chunks_exact(4) {
            assert!(pixel[..3].iter().all(|&c| c <= pixel[3]), "{pixel:?}");
        }
    }

    #[test]
    fn glyph_atlas_key_includes_resource_revision() {
        let (cache_key, _, _) = CacheKey::new(
            fontdb::ID::dummy(),
            1,
            14.0,
            (0.0, 0.0),
            Weight::NORMAL,
            cosmic_text::CacheKeyFlags::empty(),
        );
        let base = GlyphAtlasKey {
            resource_revision: 7,
            cache_key,
        };
        let changed = GlyphAtlasKey {
            resource_revision: 8,
            cache_key,
        };

        assert_ne!(base, changed);

        let mut atlas = ByteLruCache::new(GLYPH_ATLAS_CAPACITY, GLYPH_ATLAS_MAX_BYTES);
        assert!(atlas.insert(base, None::<GlyphAtlasEntry>, 1));
        assert!(atlas.get(&base).is_some());
        assert!(atlas.get(&changed).is_none());
    }

    #[test]
    fn named_font_availability_key_includes_resource_revision() {
        let base = NamedFontAvailabilityKey {
            family: "Inter".to_owned(),
            resource_revision: 7,
        };
        let changed = NamedFontAvailabilityKey {
            resource_revision: 8,
            ..base.clone()
        };
        assert_ne!(base, changed);
    }

    #[test]
    fn glyph_atlas_storage_rejects_oversized_or_overflowing_images() {
        assert_eq!(glyph_atlas_storage_bytes(16, 16, 1), Some(256));
        assert_eq!(
            glyph_atlas_storage_bytes(MAX_GLYPH_ATLAS_DIMENSION, MAX_GLYPH_ATLAS_DIMENSION, 4),
            None
        );
        assert_eq!(
            glyph_atlas_storage_bytes(MAX_GLYPH_ATLAS_DIMENSION + 1, 1, 1),
            None
        );
        assert_eq!(
            glyph_atlas_storage_bytes(
                MAX_GLYPH_ATLAS_DIMENSION,
                MAX_GLYPH_ATLAS_DIMENSION,
                usize::MAX
            ),
            None
        );
    }

    #[test]
    fn text_cache_reuses_unchanged_render_layout() {
        let renderer = TextRenderer::new();
        renderer.reset_cache_metrics();

        let mut buffer = PixelBuffer::new(240, 80);
        renderer.render_clipped(
            "cached render text",
            "Inter",
            14.0,
            400,
            1.2,
            TextAlign::Left,
            Color::BLACK,
            &mut buffer,
            4,
            4,
            (0, 0, 240, 80),
            Some(180.0),
        );
        renderer.render_clipped(
            "cached render text",
            "Inter",
            14.0,
            400,
            1.2,
            TextAlign::Left,
            Color::WHITE,
            &mut buffer,
            12,
            8,
            (0, 0, 240, 80),
            Some(180.0),
        );
        let metrics = renderer.cache_metrics();

        assert_eq!(metrics.layout_misses, 1);
        assert_eq!(metrics.layout_hits, 1);
        assert_eq!(metrics.shaped_entries, 1);
    }

    #[test]
    fn text_cache_reuses_unchanged_selection_layout() {
        let renderer = TextRenderer::new();
        renderer.reset_cache_metrics();

        let first = renderer.selection_geometry(
            "alpha beta gamma delta",
            "Inter",
            14.0,
            400,
            1.2,
            TextAlign::Left,
            Some(120.0),
            (0.0, 0.0),
            (120.0, 40.0),
        );
        let second = renderer.selection_geometry(
            "alpha beta gamma delta",
            "Inter",
            14.0,
            400,
            1.2,
            TextAlign::Left,
            Some(120.0),
            (8.0, 0.0),
            (60.0, 20.0),
        );
        let metrics = renderer.cache_metrics();

        assert!(first.is_some());
        assert!(second.is_some());
        assert_eq!(metrics.layout_misses, 1);
        assert_eq!(metrics.layout_hits, 1);
        assert_eq!(metrics.shaped_entries, 1);
    }

    #[test]
    fn text_cache_misses_when_shaping_inputs_change() {
        let renderer = TextRenderer::new();
        renderer.reset_cache_metrics();

        renderer.measure_styled("cached text", "Inter", 14.0, 400, 1.2, Some(120.0));
        renderer.measure_styled("cached text", "Serif", 14.0, 400, 1.2, Some(120.0));
        renderer.measure_styled("cached text", "Inter", 15.0, 400, 1.2, Some(120.0));
        renderer.measure_styled("changed text", "Inter", 15.0, 400, 1.2, Some(120.0));
        renderer.measure_styled("changed text", "Inter", 15.0, 600, 1.2, Some(120.0));
        renderer.measure_styled("changed text", "Inter", 15.0, 600, 1.4, Some(120.0));
        renderer.measure_styled("changed text", "Inter", 15.0, 600, 1.4, Some(160.0));
        renderer.measure_styled("changed text", "Inter", 15.0, 600, 1.4, Some(160.0));
        let metrics = renderer.cache_metrics();

        assert_eq!(metrics.layout_misses, 7);
        assert_eq!(metrics.layout_hits, 1);
        // The width-only change re-wraps the previous layout in place.
        assert_eq!(metrics.layout_rewraps, 1);
        assert_eq!(metrics.shaped_entries, 6);
    }

    #[test]
    fn text_cache_misses_when_alignment_changes() {
        let renderer = TextRenderer::new();
        renderer.reset_cache_metrics();
        let mut buffer = PixelBuffer::new(240, 80);

        renderer.render_clipped(
            "aligned text",
            "Inter",
            14.0,
            400,
            1.2,
            TextAlign::Left,
            Color::BLACK,
            &mut buffer,
            4,
            4,
            (0, 0, 240, 80),
            Some(180.0),
        );
        renderer.render_clipped(
            "aligned text",
            "Inter",
            14.0,
            400,
            1.2,
            TextAlign::Center,
            Color::BLACK,
            &mut buffer,
            4,
            4,
            (0, 0, 240, 80),
            Some(180.0),
        );
        let metrics = renderer.cache_metrics();

        assert_eq!(metrics.layout_misses, 2);
        assert_eq!(metrics.layout_hits, 0);
        assert_eq!(metrics.shaped_entries, 2);
    }
}
