use mesh_core_elements::style::Corners;
use mesh_core_resources::{ResourceByteBudget, ResourceByteReservation};
use skia_safe::{Canvas, Contains, IRect, ImageFilter, Matrix, Pixmap, image_filter::MapDirection};
use std::collections::VecDeque;
use std::sync::LazyLock;

const SURFACE_BYTES: usize = 8 << 20;
const LARGE_PANE_PIXELS: i64 = 256 * 256;
const SUSTAINED_CHANGES: u8 = 16;
static BUDGET: LazyLock<ResourceByteBudget> = LazyLock::new(|| ResourceByteBudget::new(64 << 20));

/// Lookups and capacity evictions during a paint, with resident raster bytes
/// on that target after the paint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BackdropCacheMetrics {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub bytes: usize,
}

impl BackdropCacheMetrics {
    pub(super) fn since(self, before: Self) -> Self {
        Self {
            hits: self.hits.saturating_sub(before.hits),
            misses: self.misses.saturating_sub(before.misses),
            evictions: self.evictions.saturating_sub(before.evictions),
            bytes: self.bytes,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct BlurCache {
    entries: VecDeque<Entry>,
    pub(super) metrics: BackdropCacheMetrics,
}

#[derive(Debug, PartialEq)]
struct Key {
    pane: IRect,
    owner: Option<mesh_core_elements::NodeId>,
    clip: IRect,
    read: IRect,
    radii: Corners,
    optics: mesh_core_elements::VisualFilter,
}

impl Key {
    fn from_canvas(
        canvas: &Canvas,
        pane: IRect,
        owner: Option<mesh_core_elements::NodeId>,
        radii: Corners,
        optics: mesh_core_elements::VisualFilter,
        filter: &ImageFilter,
    ) -> Option<Self> {
        let matrix = canvas.local_to_device_as_3x3();
        let bounds = IRect::from_size(canvas.base_layer_size());
        let clip = canvas.device_clip_bounds()?;
        if !matrix.is_identity() || !canvas.is_clip_rect() || !clip.contains(pane) {
            return None;
        }
        let needed = filter.filter_bounds(
            pane,
            &Matrix::new_identity(),
            MapDirection::Reverse,
            Some(&bounds),
        );
        let read = IRect::intersect(&needed, &bounds)?;
        if !read.contains(pane) {
            return None;
        }
        Some(Self {
            pane,
            owner,
            clip,
            read,
            radii,
            optics,
        })
    }
}

#[derive(Debug)]
struct Entry {
    key: Key,
    input: Vec<u8>,
    output: Vec<u8>,
    budget: ResourceByteReservation,
    consecutive_changes: u8,
    retry_after: u8,
}

impl BlurCache {
    /// A hit replaces the complete pane, including its previously blended
    /// antialiased edge. The saved input includes those destination pixels.
    pub(super) fn paint(
        &mut self,
        canvas: &Canvas,
        pane: IRect,
        owner: Option<mesh_core_elements::NodeId>,
        radii: Corners,
        optics: mesh_core_elements::VisualFilter,
        filter: &ImageFilter,
        on_sustained_changes: impl FnOnce(),
        paint: impl FnOnce(),
    ) {
        let Some(key) = Key::from_canvas(canvas, pane, owner, radii, optics, filter) else {
            return paint();
        };
        let read = key.read;
        let bytes = |r: IRect| r.width() as usize * r.height() as usize * 4;
        let size = bytes(read) + bytes(pane);
        if size > SURFACE_BYTES {
            return paint();
        }
        // peek_pixels and write_pixels address the root device even when an
        // external caller has an offscreen layer open on this canvas.
        let top_address = canvas
            .access_top_layer_pixels()
            .map(|layer| layer.pixels.as_ptr());
        let Some(root) = canvas.peek_pixels() else {
            return paint();
        };
        if top_address != root.bytes().map(|data| data.as_ptr()) {
            return paint();
        }
        let Some(src) = root.extract_subset(read) else {
            return paint();
        };
        let Some(data) = src.bytes() else {
            return paint();
        };
        let row = read.width() as usize * 4;
        let rows = || data.chunks(src.row_bytes()).map(|r| &r[..row]);
        let mut consecutive_changes = 0;
        if let Some(index) = self.entries.iter().position(|entry| entry.key == key) {
            let mut entry = self.entries.remove(index).unwrap();
            let info = src.info().with_dimensions(pane.size());
            if rows().eq(entry.input.chunks_exact(row)) {
                if !canvas.write_pixels(
                    &info,
                    &entry.output,
                    pane.width() as usize * 4,
                    (pane.left, pane.top),
                ) {
                    self.metrics.bytes -= entry.budget.bytes();
                    self.metrics.misses += 1;
                    return paint();
                }
                entry.consecutive_changes = 0;
                entry.retry_after = 0;
                self.metrics.hits += 1;
                self.entries.push_back(entry);
                return;
            }
            // While the backdrop moves, keep sampling the old input but
            // amortize the allocation and two copies needed for a new entry.
            entry.consecutive_changes = entry.consecutive_changes.saturating_add(1);
            if entry.consecutive_changes == SUSTAINED_CHANGES
                && i64::from(pane.width()) * i64::from(pane.height()) >= LARGE_PANE_PIXELS
            {
                on_sustained_changes();
            }
            if entry.retry_after > 0 {
                entry.retry_after -= 1;
                self.entries.push_back(entry);
                self.metrics.misses += 1;
                return paint();
            }
            consecutive_changes = entry.consecutive_changes;
            self.metrics.bytes -= entry.budget.bytes();
        }
        self.metrics.misses += 1;
        while self.metrics.bytes + size > SURFACE_BYTES || self.entries.len() >= 8 {
            self.metrics.bytes -= self.entries.pop_front().unwrap().budget.bytes();
            self.metrics.evictions += 1;
        }
        let Some(reservation) = BUDGET.try_reserve(size) else {
            return paint();
        };
        let mut input = Vec::with_capacity(bytes(read));
        for pixels in rows() {
            input.extend_from_slice(pixels);
        }
        paint();
        let Some(out) = canvas.peek_pixels().and_then(|p| p.extract_subset(pane)) else {
            return;
        };
        let mut output = Vec::with_capacity(bytes(pane));
        if copy_rows(&out, &mut output) {
            self.entries.push_back(Entry {
                key,
                input,
                output,
                budget: reservation,
                consecutive_changes,
                retry_after: if consecutive_changes >= 2 { 7 } else { 0 },
            });
            self.metrics.bytes += size;
        }
    }
}

fn copy_rows(pixels: &Pixmap, output: &mut Vec<u8>) -> bool {
    let Some(data) = pixels.bytes() else {
        return false;
    };
    let width = pixels.width() as usize * 4;
    for row in data.chunks(pixels.row_bytes()) {
        output.extend_from_slice(&row[..width]);
    }
    true
}
