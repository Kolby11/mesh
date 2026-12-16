//! Shared page images for rasterized glyphs.
//!
//! Drawing each glyph from its own image costs one texture per glyph on the
//! GPU, and Ganesh's op batching is quadratic in distinct textures: 40 lines
//! of text took ~120 ms per frame against ~7 ms on the CPU. Packing glyphs
//! into a few pages lets consecutive glyph draws share one texture.
//!
//! Placed pixels never move or change, so a page snapshot stays valid for
//! every glyph it contains. Each refresh publishes one immutable rectangle
//! per dirty page, coalescing older batches of comparable size. New glyphs
//! draw from standalone images until their rectangle is published.

use skia_safe::{AlphaType, ColorType, IRect, Image, ImageInfo, surfaces};

const PAGE_SIZE: u32 = 1024;
/// One pixel of transparent gutter keeps filtered or transformed draws from
/// sampling a neighbor.
const GUTTER: u32 = 1;
/// Larger glyphs (big display text, emoji at large sizes) keep their own image.
pub(super) const MAX_PAGED_GLYPH: u32 = 128;
const MAX_MASK_PAGES: usize = 4;
const MAX_COLOR_PAGES: usize = 2;
/// Pages allocate their rows as shelves reach them, starting with this many
/// and doubling, so a page holding a few icons or one font size stays small.
const INITIAL_PAGE_ROWS: u32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PageSlot {
    page: usize,
    sequence: u64,
    src: IRect,
}

struct PageSnapshot {
    through: u64,
    count: u64,
    bounds: IRect,
    image: Image,
}

struct GlyphPage {
    color: bool,
    pixels: Vec<u8>,
    cursor_x: u32,
    cursor_y: u32,
    row_height: u32,
    placed: u64,
    snapshots: Vec<PageSnapshot>,
    pending: IRect,
}

impl GlyphPage {
    fn new(color: bool) -> Self {
        Self {
            color,
            pixels: Vec::new(),
            cursor_x: 0,
            cursor_y: 0,
            row_height: 0,
            placed: 0,
            snapshots: Vec::new(),
            pending: IRect::new_empty(),
        }
    }

    /// Reserve a `width`×`height` cell on the current or next shelf.
    fn reserve(&mut self, width: u32, height: u32) -> Option<(u32, u32)> {
        let (cell_width, cell_height) = (width + GUTTER, height + GUTTER);
        let wrap = self.cursor_x + cell_width > PAGE_SIZE;
        let (x, y) = if wrap {
            (0, self.cursor_y + self.row_height)
        } else {
            (self.cursor_x, self.cursor_y)
        };
        if y + cell_height > PAGE_SIZE {
            return None;
        }
        self.ensure_rows(y + cell_height);
        self.cursor_x = x + cell_width;
        self.cursor_y = y;
        self.row_height = if wrap {
            cell_height
        } else {
            self.row_height.max(cell_height)
        };
        Some((x, y))
    }

    fn ensure_rows(&mut self, rows: u32) {
        let row_bytes = (PAGE_SIZE * bytes_per_pixel(self.color)) as usize;
        let allocated = (self.pixels.len() / row_bytes) as u32;
        if rows <= allocated {
            return;
        }
        let grown = rows
            .max(allocated * 2)
            .max(INITIAL_PAGE_ROWS)
            .min(PAGE_SIZE);
        self.pixels.resize(grown as usize * row_bytes, 0);
    }

    fn snapshot_if_stale(&mut self) -> bool {
        if self.pending.is_empty() {
            return false;
        }
        let mut keep = self.snapshots.len();
        let mut bounds = self.pending;
        let mut count = self.placed - self.snapshots.last().map_or(0, |s| s.through);
        // Keep at most one snapshot in each power-of-two glyph-count range.
        // Old cells can keep their texture while a smaller batch arrives.
        while let Some(previous) = keep.checked_sub(1).map(|i| &self.snapshots[i]) {
            if previous.count.ilog2() > count.ilog2() {
                break;
            }
            keep -= 1;
            count += previous.count;
            bounds = IRect::join(&bounds, &previous.bounds);
        }
        let pixels = |r: IRect| i64::from(r.width()) * i64::from(r.height());
        let retained: i64 = self.snapshots[..keep]
            .iter()
            .map(|s| pixels(s.bounds))
            .sum();
        if retained + pixels(bounds) > i64::from(PAGE_SIZE).pow(2) {
            for snapshot in &self.snapshots[..keep] {
                bounds = IRect::join(&bounds, &snapshot.bounds);
            }
            keep = 0;
            count = self.placed;
        }
        let info = ImageInfo::new(
            bounds.size(),
            if self.color {
                ColorType::RGBA8888
            } else {
                ColorType::Alpha8
            },
            AlphaType::Premul,
            None,
        );
        let bpp = bytes_per_pixel(self.color) as usize;
        let page_row = PAGE_SIZE as usize * bpp;
        let start = bounds.top as usize * page_row + bounds.left as usize * bpp;
        let Some(mut surface) = surfaces::raster(&info, None, None) else {
            return false;
        };
        if !surface
            .canvas()
            .write_pixels(&info, &self.pixels[start..], page_row, (0, 0))
        {
            return false;
        }
        self.snapshots.truncate(keep);
        self.snapshots.push(PageSnapshot {
            through: self.placed,
            count,
            bounds,
            image: surface.image_snapshot(),
        });
        self.pending = IRect::new_empty();
        true
    }
}

fn bytes_per_pixel(color: bool) -> u32 {
    if color { 4 } else { 1 }
}

#[derive(Default)]
pub(super) struct GlyphPages {
    pages: Vec<GlyphPage>,
}

impl GlyphPages {
    /// Copy a glyph bitmap into a page. `None` when the glyph is too large to
    /// page or every page of its kind is full; the caller then clears the
    /// pages together with every slot it handed out.
    pub(super) fn place(
        &mut self,
        color: bool,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Option<PageSlot> {
        if width == 0 || height == 0 || width > MAX_PAGED_GLYPH || height > MAX_PAGED_GLYPH {
            return None;
        }
        let bpp = bytes_per_pixel(color);
        if pixels.len() != (width * height * bpp) as usize {
            return None;
        }
        let (page, (x, y)) = match self
            .pages
            .iter_mut()
            .enumerate()
            .filter(|(_, page)| page.color == color)
            .find_map(|(index, page)| page.reserve(width, height).map(|origin| (index, origin)))
        {
            Some(found) => found,
            None => {
                let limit = if color {
                    MAX_COLOR_PAGES
                } else {
                    MAX_MASK_PAGES
                };
                if self.pages.iter().filter(|page| page.color == color).count() >= limit {
                    return None;
                }
                let mut page = GlyphPage::new(color);
                let origin = page.reserve(width, height)?;
                self.pages.push(page);
                (self.pages.len() - 1, origin)
            }
        };
        let target = &mut self.pages[page];
        let page_row = (PAGE_SIZE * bpp) as usize;
        let glyph_row = (width * bpp) as usize;
        for row in 0..height as usize {
            let start = (y as usize + row) * page_row + (x * bpp) as usize;
            target.pixels[start..start + glyph_row]
                .copy_from_slice(&pixels[row * glyph_row..(row + 1) * glyph_row]);
        }
        target.placed += 1;
        let src = IRect::from_xywh(x as i32, y as i32, width as i32, height as i32);
        let buffered = IRect::from_ltrb(
            (src.left - 1).max(0),
            (src.top - 1).max(0),
            (src.right + 1).min(PAGE_SIZE as i32),
            (src.bottom + 1).min(PAGE_SIZE as i32),
        );
        target.pending = IRect::join(&target.pending, &buffered);
        Some(PageSlot {
            page,
            sequence: target.placed,
            src,
        })
    }

    /// The page image holding `slot`, or `None` when the slot was placed after
    /// the page's latest snapshot.
    pub(super) fn image(&self, slot: PageSlot) -> Option<(&Image, IRect)> {
        let page = self.pages.get(slot.page)?;
        let index = page
            .snapshots
            .partition_point(|s| s.through < slot.sequence);
        let snapshot = page.snapshots.get(index)?;
        Some((
            &snapshot.image,
            slot.src
                .with_offset((-snapshot.bounds.left, -snapshot.bounds.top)),
        ))
    }

    /// Publish cells added since the last snapshot. Returns whether any page changed.
    pub(super) fn refresh(&mut self) -> bool {
        let mut changed = false;
        for page in &mut self.pages {
            changed |= page.snapshot_if_stale();
        }
        changed
    }

    pub(super) fn clear(&mut self) {
        self.pages.clear();
    }

    #[cfg(test)]
    pub(super) fn bytes(&self) -> usize {
        self.pages.iter().map(|page| page.pixels.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placed_glyphs_join_the_next_snapshot_and_keep_their_pixels() {
        let mut pages = GlyphPages::default();
        let first = pages.place(false, 2, 2, &[1, 2, 3, 4]).unwrap();
        assert!(pages.image(first).is_none(), "not snapshotted yet");
        pages.refresh();
        let snapshot = pages.image(first).unwrap().0.clone();
        let second = pages.place(false, 3, 1, &[5, 6, 7]).unwrap();
        assert!(pages.image(second).is_none());
        assert!(
            pages.image(first).is_some(),
            "earlier snapshot still covers it"
        );
        pages.refresh();
        let (image, second_src) = pages.image(second).unwrap();
        let (_, first_src) = pages.image(first).unwrap();
        let pixmap = image.peek_pixels().unwrap();
        let bytes = pixmap.bytes().unwrap();
        let at = |x: i32, y: i32| bytes[(y as usize) * pixmap.row_bytes() + x as usize];
        assert_eq!(
            [
                at(first_src.left, first_src.top),
                at(first_src.left + 1, first_src.top + 1)
            ],
            [1, 4]
        );
        assert_eq!(at(second_src.left + 2, second_src.top), 7);
        assert_eq!(
            at(first_src.right(), first_src.top),
            0,
            "gutter stays clear"
        );
        drop(snapshot);
    }

    #[test]
    fn small_batches_reuse_older_images_and_keep_source_rects_in_bounds() {
        let mut pages = GlyphPages::default();
        let mut slots = Vec::new();
        for n in 0..127u8 {
            let slot = pages.place(true, 20, 32, &vec![n; 20 * 32 * 4]).unwrap();
            slots.push(slot);
            if n == 63 {
                pages.refresh();
            }
        }
        let original = pages.image(slots[0]).unwrap().0.clone();
        assert!(pages.refresh());
        assert_eq!(
            pages.image(slots[0]).unwrap().0.unique_id(),
            original.unique_id()
        );
        for (n, slot) in slots.into_iter().enumerate() {
            let (image, src) = pages.image(slot).unwrap();
            let pixmap = image.peek_pixels().unwrap();
            let bytes = pixmap.bytes().unwrap();
            for y in src.top..src.bottom {
                let left = y as usize * pixmap.row_bytes() + 4 * src.left as usize;
                assert!(
                    bytes[left..left + 4 * src.width() as usize]
                        .iter()
                        .all(|&b| b == n as u8)
                );
            }
        }
        assert!(!pages.refresh());
    }

    #[test]
    #[ignore = "release measurement of incremental glyph atlas publication"]
    fn glyph_atlas_growth_profile() {
        for color in [false, true] {
            for _ in 0..3 {
                let mut pages = GlyphPages::default();
                let mut bytes = 0usize;
                let glyph = vec![255; 16 * 24 * bytes_per_pixel(color) as usize];
                let start = std::time::Instant::now();
                for _ in 0..512 {
                    let slot = pages.place(color, 16, 24, &glyph).unwrap();
                    pages.refresh();
                    let (image, _) = pages.image(slot).unwrap();
                    bytes += image.image_info().compute_min_byte_size();
                    std::hint::black_box(image);
                }
                eprintln!(
                    "512 incremental glyphs color={color} published={bytes} elapsed={:?}",
                    start.elapsed()
                );
            }
        }
    }

    #[cfg(feature = "renderer-gpu")]
    #[test]
    #[ignore = "release GPU gate for incremental atlas transfers"]
    fn glyph_atlas_upload_gate() {
        use crate::gpu::{GpuContext, upload_probe};
        use skia_safe::{BlendMode, Data, Paint, RSXform, Rect, SamplingOptions, images};
        let mut context = GpuContext::headless().unwrap();
        let mut target = context.offscreen_target(64, 64).unwrap();
        for color in [false, true] {
            let paint = Paint::default();
            let glyph = vec![255; 16 * 24 * bytes_per_pixel(color) as usize];
            let mut transferred = Vec::new();
            let mut reference = None;
            for whole_page in [true, false] {
                target.canvas().clear(skia_safe::Color::TRANSPARENT);
                let mut pages = GlyphPages::default();
                let start = std::time::Instant::now();
                let (calls, texels) = (upload_probe::count(), upload_probe::texels());
                for _ in 0..512 {
                    let slot = pages.place(color, 16, 24, &glyph).unwrap();
                    let (image, src) = if whole_page {
                        let page = &pages.pages[slot.page];
                        let height = (page.cursor_y + page.row_height) as usize;
                        let row = PAGE_SIZE as usize * bytes_per_pixel(color) as usize;
                        let info = ImageInfo::new(
                            (PAGE_SIZE as i32, height as i32),
                            if color {
                                ColorType::RGBA8888
                            } else {
                                ColorType::Alpha8
                            },
                            AlphaType::Premul,
                            None,
                        );
                        (
                            images::raster_from_data(
                                &info,
                                Data::new_copy(&page.pixels[..row * height]),
                                row,
                            )
                            .unwrap(),
                            slot.src,
                        )
                    } else {
                        pages.refresh();
                        let (image, src) = pages.image(slot).unwrap();
                        (image.clone(), src)
                    };
                    target.canvas().draw_atlas(
                        &image,
                        &[RSXform::new(1.0, 0.0, (0.0, 0.0))],
                        &[Rect::from(src)],
                        None,
                        BlendMode::Modulate,
                        SamplingOptions::default(),
                        None,
                        &paint,
                    );
                    context.flush();
                }
                context.finish();
                let texels = upload_probe::texels() - texels;
                transferred.push(texels);
                let elapsed = start.elapsed();
                let result = target.read_back(&mut context).unwrap();
                assert_eq!(result.get_pixel(8, 12).a, 255);
                if let Some(expected) = &reference {
                    assert_eq!(result.data(), expected);
                } else {
                    reference = Some(result.data().to_vec());
                }
                eprintln!(
                    "{} 512 glyphs color={color} whole={whole_page} transfers={} texels={texels} elapsed={:?}",
                    context.renderer(),
                    upload_probe::count() - calls,
                    elapsed
                );
            }
            assert!(
                transferred[0] > 0 && transferred[1] > 0 && transferred[1] < transferred[0] / 4,
                "{transferred:?}"
            );
        }
    }

    #[test]
    fn failed_fit_leaves_room_for_smaller_glyphs_on_the_last_shelf() {
        let mut page = GlyphPage::new(false);
        for _ in 0..8 {
            for _ in 0..8 {
                assert!(page.reserve(125, 125).is_some());
            }
        }
        let cursor = (page.cursor_x, page.cursor_y);
        assert!(page.reserve(40, 40).is_none());
        assert_eq!(page.reserve(8, 8), Some(cursor));
    }

    #[test]
    fn oversized_glyphs_and_full_pages_are_refused() {
        let mut pages = GlyphPages::default();
        let big = vec![0; (MAX_PAGED_GLYPH as usize + 1).pow(2)];
        assert!(
            pages
                .place(false, MAX_PAGED_GLYPH + 1, MAX_PAGED_GLYPH + 1, &big)
                .is_none()
        );
        let cell = vec![0; (MAX_PAGED_GLYPH * MAX_PAGED_GLYPH) as usize];
        let per_page = (PAGE_SIZE / (MAX_PAGED_GLYPH + GUTTER)).pow(2) as usize;
        for _ in 0..per_page * MAX_MASK_PAGES {
            assert!(
                pages
                    .place(false, MAX_PAGED_GLYPH, MAX_PAGED_GLYPH, &cell)
                    .is_some()
            );
        }
        assert!(
            pages
                .place(false, MAX_PAGED_GLYPH, MAX_PAGED_GLYPH, &cell)
                .is_none()
        );
        assert_eq!(
            pages.bytes(),
            MAX_MASK_PAGES * (PAGE_SIZE * PAGE_SIZE) as usize
        );
    }

    #[test]
    fn pages_allocate_rows_as_shelves_reach_them() {
        let mut pages = GlyphPages::default();
        assert_eq!(pages.bytes(), 0);
        let icon = vec![7; 24 * 24 * 4];
        let first = pages.place(true, 24, 24, &icon).unwrap();
        let row = (PAGE_SIZE * 4) as usize;
        assert_eq!(pages.bytes(), INITIAL_PAGE_ROWS as usize * row);
        // Fill past the first allocation: the page grows, earlier cells keep
        // their pixels and a fresh snapshot still reads them.
        let mut last = first;
        for _ in 0..(PAGE_SIZE / 25) * 4 {
            last = pages.place(true, 24, 24, &icon).unwrap();
        }
        assert!(pages.bytes() > INITIAL_PAGE_ROWS as usize * row);
        assert!(pages.bytes() < (PAGE_SIZE * PAGE_SIZE * 4) as usize);
        pages.refresh();
        for slot in [first, last] {
            let (image, src) = pages.image(slot).unwrap();
            let pixmap = image.peek_pixels().unwrap();
            let bytes = pixmap.bytes().unwrap();
            let at = (src.bottom as usize - 1) * pixmap.row_bytes() + 4 * src.left as usize;
            assert_eq!(bytes[at], 7);
        }
    }
}
