#[cfg(test)]
use super::PixelBuffer;
use super::PixelCanvasSession;
#[cfg(test)]
use super::glyph::draw_font_glyph;
use super::glyph::{GlyphAxes, draw_font_glyph_on_canvas};
use super::profiling;
use super::resource_broker::{
    PendingResourceConsumers, ResourceBroker, ResourceBrokerContext, ResourceWatchers,
    frame_for_paint,
};
use super::{checked_pixel_bytes, resource_generation_is_current};
use image::imageops::FilterType;
use mesh_core_elements::lru::ByteLruCache;
use mesh_core_elements::style::Color;
#[cfg(test)]
use mesh_core_icon::MISSING_ICON_SVG;
#[cfg(test)]
use mesh_core_icon::resolve_icon_result;
use mesh_core_icon::{IconResolution, ResolvedTarget};
use mesh_core_resources::blob::{
    BLOB_SCHEME, Blob, BlobFormat, EncodedImageFormat, RawPixelLayout, lookup_blob,
};
use mesh_core_resources::frame::{FRAME_SCHEME, LiveFrame};
use mesh_core_resources::{
    ResourceByteBudget, ResourceByteReservation, ResourceFingerprint, resource_fingerprint, resource_revision,
};
#[cfg(not(test))]
use skia_safe::PaintStyle;
use skia_safe::{
    AlphaType, Canvas, ColorType, Data, ImageInfo, Paint, Rect, SamplingOptions, images,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock, Weak};

static IMAGE_CACHE: OnceLock<Mutex<ByteLruCache<Arc<Path>, CachedImage>>> = OnceLock::new();
static RASTER_CACHE: OnceLock<Mutex<ByteLruCache<RasterCacheKey, RasterVariant>>> = OnceLock::new();
static SOURCE_IDENTITY_CACHE: OnceLock<Mutex<ByteLruCache<Arc<Path>, CachedSourceIdentity>>> =
    OnceLock::new();
const RASTER_CACHE_CAPACITY: usize = 256;
const IMAGE_CACHE_CAPACITY: usize = 256;
const SOURCE_IDENTITY_CACHE_CAPACITY: usize = 1024;
/// Holds the wallpaper picker's working set (16 panoramas at two scales);
/// at 16 MiB scrolling it re-rasterized the same pictures every frame.
const RASTER_CACHE_MAX_BYTES: usize = 48 * 1024 * 1024;
const IMAGE_CACHE_MAX_BYTES: usize = 96 * 1024 * 1024;
const METADATA_CACHE_MAX_BYTES: usize = 256 * 1024;
const MAX_ICON_DIMENSION: u32 = 2048;
const MAX_ICON_RASTER_BYTES: usize = 16 * 1024 * 1024;
const MAX_TRANSFORM_RASTER_SCALE: f32 = 4.0;
const MAX_SOURCE_IMAGE_DIMENSION: u32 = 8192;
const MAX_SOURCE_IMAGE_BYTES: usize = 64 * 1024 * 1024;
/// The SVG parser holds the text and a tree several times its size.
const MAX_SVG_SOURCE_BYTES: usize = 16 * 1024 * 1024;
#[cfg(test)]
thread_local! {
    /// Per thread, so tests running beside a counting one do not add to it.
    static FILE_FRESHNESS_STAT_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CachedResourceOpacity {
    Unknown,
    Opaque,
    Translucent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum RasterSourceKind {
    File,
    /// A provider blob; its identity is the content-addressed handle.
    Blob,
    #[cfg(test)]
    MissingIcon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IconFileKind {
    Svg,
    Bitmap,
}

fn icon_file_kind(path: &Path) -> Option<IconFileKind> {
    let extension = path.extension()?.to_str()?;
    if extension.eq_ignore_ascii_case("svg") {
        Some(IconFileKind::Svg)
    } else if ["png", "jpg", "jpeg", "bmp"]
        .iter()
        .any(|candidate| extension.eq_ignore_ascii_case(candidate))
    {
        Some(IconFileKind::Bitmap)
    } else {
        None
    }
}

type FileFreshness = ResourceFingerprint;

#[derive(Debug, Clone)]
struct CachedImage {
    resource_revision: u64,
    freshness: FileFreshness,
    image: skia_safe::Image,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ImageDecodeKey {
    path: Arc<Path>,
    freshness: FileFreshness,
}

#[derive(Debug, Clone)]
struct CachedSourceIdentity {
    resource_revision: u64,
    freshness: Option<FileFreshness>,
    identity: Arc<Path>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RasterCacheKey {
    resource_revision: u64,
    source_kind: RasterSourceKind,
    source_identity: Arc<Path>,
    width: u32,
    height: u32,
    tint: u32,
    multicolor: bool,
    freshness: Option<FileFreshness>,
}

impl RasterCacheKey {
    fn is_current(&self) -> bool {
        self.source_kind == RasterSourceKind::File
            || resource_generation_is_current(self.resource_revision)
    }
}

#[derive(Debug, Clone)]
struct RasterVariant {
    image: skia_safe::Image,
    fully_opaque: bool,
    linked_resources: Option<Arc<[LinkedResourceFingerprint]>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LinkedResourceFingerprint {
    path: Arc<Path>,
    fingerprint: Option<FileFreshness>,
}

struct RasterJobResult {
    key: RasterCacheKey,
    variant: Option<RasterVariant>,
    cancelled: bool,
    elapsed: std::time::Duration,
    _budget: ResourceByteReservation,
}

struct IconRasterQueue {
    result_sender: Sender<RasterJobResult>,
    receiver: Receiver<RasterJobResult>,
    pending: PendingResourceConsumers<RasterCacheKey>,
    ready: HashMap<RasterCacheKey, (RasterVariant, ResourceByteReservation)>,
    failed: FailedResources<RasterCacheKey>,
}

/// Jobs that ran and produced nothing. The key carries the source's identity
/// and freshness, so a changed file is a different key and is tried again;
/// without this every paint of a broken file resubmits its job.
struct FailedResources<K>(HashSet<K>);

const FAILED_RESOURCE_CAPACITY: usize = 256;

impl<K> Default for FailedResources<K> {
    fn default() -> Self {
        Self(HashSet::new())
    }
}

impl<K: Eq + std::hash::Hash> FailedResources<K> {
    fn insert(&mut self, key: K) {
        if self.0.len() >= FAILED_RESOURCE_CAPACITY {
            self.0.clear();
        }
        self.0.insert(key);
    }

    #[cfg_attr(test, allow(dead_code))]
    fn contains(&self, key: &K) -> bool {
        self.0.contains(key)
    }
}

static ICON_RASTER_QUEUE: OnceLock<Mutex<IconRasterQueue>> = OnceLock::new();
static ICON_RASTER_RESULTS_READY: AtomicBool = AtomicBool::new(false);

enum ImageDecodeOutcome {
    /// Holds its share of the decode budget until the result is published.
    Decoded(skia_safe::Image, ResourceByteReservation),
    /// The file has no usable pixels.
    Failed,
    /// Unpublished results fill the decode budget; the consumer asks again.
    Deferred,
    Cancelled,
}

struct ImageDecodeJobResult {
    key: ImageDecodeKey,
    outcome: ImageDecodeOutcome,
}

struct ReadyImage {
    image: skia_safe::Image,
    published: std::time::Instant,
}

/// How long a decoded image waits for the paint that asked for it. The node
/// may have been removed or hidden meanwhile, and nothing else would release
/// the pixels.
const READY_IMAGE_LIFETIME: std::time::Duration = std::time::Duration::from_secs(5);

/// Decoded pixels in flight between the worker and publication. Kept apart
/// from the broker's budget so a large picture cannot keep icons and glyphs
/// from being prepared.
fn image_decode_budget() -> &'static ResourceByteBudget {
    static BUDGET: OnceLock<ResourceByteBudget> = OnceLock::new();
    BUDGET.get_or_init(|| ResourceByteBudget::new(MAX_SOURCE_IMAGE_BYTES))
}

struct ImageDecodeQueue {
    result_sender: Sender<ImageDecodeJobResult>,
    receiver: Receiver<ImageDecodeJobResult>,
    pending: PendingResourceConsumers<ImageDecodeKey>,
    ready: HashMap<ImageDecodeKey, ReadyImage>,
    failed: FailedResources<ImageDecodeKey>,
}

static IMAGE_DECODE_QUEUE: OnceLock<Mutex<ImageDecodeQueue>> = OnceLock::new();
static IMAGE_DECODE_RESULTS_READY: AtomicBool = AtomicBool::new(false);

#[cfg(not(test))]
const ICON_RESOLUTION_WORK_BYTES: usize = 4 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct IconResolutionKey {
    resource_revision: u64,
    module_id: String,
    semantic_name: String,
    size: u32,
}

struct IconResolutionJobResult {
    key: IconResolutionKey,
    resolution: Option<IconResolution>,
    cancelled: bool,
    _budget: ResourceByteReservation,
}

struct IconResolutionQueue {
    #[cfg(not(test))]
    result_sender: Sender<IconResolutionJobResult>,
    receiver: Receiver<IconResolutionJobResult>,
    pending: PendingResourceConsumers<IconResolutionKey>,
    ready: HashMap<IconResolutionKey, (IconResolution, ResourceByteReservation)>,
    missing: MissingIcons,
}

/// Keys whose lookup found nothing at this resource revision. Without it
/// every paint of a missing icon resubmits the job, and each settled job
/// repaints its consumers, so the surface never idles.
///
/// Host icon directories are not watched, so a paint of a missing icon has it
/// looked up again once [`mesh_core_icon::NEGATIVE_LOOKUP_LIFETIME`] has
/// passed, then after twice as long each time up to
/// [`MISSING_ICON_MAX_RECHECK`]. A lookup that still finds nothing repaints
/// nobody; one that finds the icon repaints every consumer that painted the
/// marker.
#[derive(Default)]
struct MissingIcons(HashMap<IconResolutionKey, MissingIcon>);

struct MissingIcon {
    recheck_at: std::time::Instant,
    interval: std::time::Duration,
    rechecking: bool,
    watchers: ResourceWatchers,
}

const MISSING_ICON_CAPACITY: usize = 1024;
const MISSING_ICON_MAX_RECHECK: std::time::Duration = std::time::Duration::from_secs(60);

#[cfg_attr(test, allow(dead_code))]
impl MissingIcons {
    fn contains(&self, key: &IconResolutionKey) -> bool {
        self.0.contains_key(key)
    }

    fn rechecking(&self) -> bool {
        self.0.values().any(|missing| missing.rechecking)
    }

    fn retain_revision(&mut self, revision: u64) {
        self.0.retain(|key, _| key.resource_revision == revision);
    }

    /// Record a lookup that found nothing, ending a recheck of `key`.
    fn confirm(&mut self, key: &IconResolutionKey, now: std::time::Instant) {
        self.entry(key, now).rechecking = false;
    }

    /// The painting consumer drew `key` as missing. Returns whether to look
    /// it up again now; the caller reports the outcome of submitting that
    /// lookup to [`Self::recheck_submitted`].
    fn painted(&mut self, key: &IconResolutionKey, now: std::time::Instant) -> bool {
        let missing = self.entry(key, now);
        missing.watchers.watch_current();
        !missing.rechecking && now >= missing.recheck_at
    }

    fn recheck_submitted(&mut self, key: &IconResolutionKey, now: std::time::Instant) {
        if let Some(missing) = self.0.get_mut(key) {
            missing.rechecking = true;
            missing.interval = (missing.interval * 2).min(MISSING_ICON_MAX_RECHECK);
            missing.recheck_at = now + missing.interval;
        }
    }

    /// The icon was found: the consumers to repaint.
    fn found(&mut self, key: &IconResolutionKey) -> ResourceWatchers {
        self.0
            .remove(key)
            .map(|missing| missing.watchers)
            .unwrap_or_default()
    }

    fn entry(&mut self, key: &IconResolutionKey, now: std::time::Instant) -> &mut MissingIcon {
        if !self.0.contains_key(key) {
            if self.0.len() >= MISSING_ICON_CAPACITY {
                self.0.clear();
            }
            self.0.insert(
                key.clone(),
                MissingIcon {
                    recheck_at: now + mesh_core_icon::NEGATIVE_LOOKUP_LIFETIME,
                    interval: mesh_core_icon::NEGATIVE_LOOKUP_LIFETIME,
                    rechecking: false,
                    watchers: ResourceWatchers::default(),
                },
            );
        }
        self.0.get_mut(key).expect("the entry was just ensured")
    }
}

static ICON_RESOLUTION_QUEUE: OnceLock<Mutex<IconResolutionQueue>> = OnceLock::new();
static ICON_RESOLUTION_RESULTS_READY: AtomicBool = AtomicBool::new(false);

fn icon_raster_queue() -> &'static Mutex<IconRasterQueue> {
    ICON_RASTER_QUEUE.get_or_init(|| {
        let (result_sender, result_receiver) = mpsc::channel::<RasterJobResult>();
        Mutex::new(IconRasterQueue {
            result_sender,
            receiver: result_receiver,
            pending: PendingResourceConsumers::default(),
            ready: HashMap::new(),
            failed: FailedResources::default(),
        })
    })
}

fn image_decode_queue() -> &'static Mutex<ImageDecodeQueue> {
    IMAGE_DECODE_QUEUE.get_or_init(|| {
        let (result_sender, result_receiver) = mpsc::channel::<ImageDecodeJobResult>();
        Mutex::new(ImageDecodeQueue {
            result_sender,
            receiver: result_receiver,
            pending: PendingResourceConsumers::default(),
            ready: HashMap::new(),
            failed: FailedResources::default(),
        })
    })
}

#[cfg(not(test))]
fn icon_resolution_queue() -> &'static Mutex<IconResolutionQueue> {
    ICON_RESOLUTION_QUEUE.get_or_init(|| {
        #[cfg(not(test))]
        let (result_sender, result_receiver) = mpsc::channel::<IconResolutionJobResult>();
        #[cfg(test)]
        let (_, result_receiver) = mpsc::channel::<IconResolutionJobResult>();
        Mutex::new(IconResolutionQueue {
            #[cfg(not(test))]
            result_sender,
            receiver: result_receiver,
            pending: PendingResourceConsumers::default(),
            ready: HashMap::new(),
            missing: MissingIcons::default(),
        })
    })
}

#[cfg(not(test))]
fn missing_icon_resolution(name: &str) -> IconResolution {
    IconResolution::Missing {
        semantic_name: name.to_string(),
        tried: Vec::new(),
    }
}

fn drain_icon_resolution_jobs() {
    let results = {
        let Some(queue) = ICON_RESOLUTION_QUEUE.get() else {
            return;
        };
        let Ok(mut queue) = queue.lock() else {
            return;
        };
        let current_generation = resource_revision();
        queue
            .ready
            .retain(|key, _| key.resource_revision == current_generation);
        queue.missing.retain_revision(current_generation);
        let mut results = Vec::new();
        while let Ok(result) = queue.receiver.try_recv() {
            let waiters = queue.pending.remove(&result.key);
            results.push((result, waiters));
        }
        results
    };

    let mut completed = false;
    if let Some(queue) = ICON_RESOLUTION_QUEUE.get()
        && let Ok(mut queue) = queue.lock()
    {
        let now = std::time::Instant::now();
        for (result, waiters) in results {
            if !resource_generation_is_current(result.key.resource_revision) {
                continue;
            }
            match result.resolution.filter(|_| !result.cancelled) {
                Some(resolution @ IconResolution::Found { .. }) => {
                    let prepared = mesh_core_icon::prepared_icon_for_module(
                        &result.key.module_id,
                        &result.key.semantic_name,
                        result.key.size,
                    )
                    .is_some();
                    waiters.notify();
                    queue.missing.found(&result.key).notify();
                    // The registry already owns admitted results. Only uncached
                    // deliveries retain a one-shot reservation for their painter.
                    if !prepared {
                        queue.ready.insert(result.key, (resolution, result._budget));
                    }
                    completed = true;
                }
                _ => {
                    queue.missing.confirm(&result.key, now);
                    // A recheck has no waiters: the marker it confirms is
                    // already painted.
                    if !waiters.is_empty() {
                        waiters.notify();
                        completed = true;
                    }
                }
            }
        }
    }
    if completed {
        ICON_RESOLUTION_RESULTS_READY.store(true, Ordering::Release);
    }
}

#[cfg(not(test))]
fn take_ready_icon_resolution(key: &IconResolutionKey) -> Option<IconResolution> {
    let queue = ICON_RESOLUTION_QUEUE.get()?;
    queue
        .lock()
        .ok()?
        .ready
        .remove(key)
        .map(|(resolution, _budget)| resolution)
}

pub fn poll_icon_resolution_jobs() -> bool {
    drain_icon_resolution_jobs();
    ICON_RESOLUTION_RESULTS_READY.swap(false, Ordering::AcqRel)
}

pub fn icon_resolution_jobs_pending() -> bool {
    let pending = ICON_RESOLUTION_QUEUE
        .get()
        .and_then(|queue| queue.lock().ok())
        .is_some_and(|queue| !queue.pending.is_empty() || queue.missing.rechecking());
    pending || ICON_RESOLUTION_RESULTS_READY.load(Ordering::Acquire)
}

#[cfg(not(test))]
fn resolve_icon_for_render(module_id: &str, name: &str, size: u32) -> Option<IconResolution> {
    drain_icon_resolution_jobs();
    let key = IconResolutionKey {
        resource_revision: resource_revision(),
        module_id: module_id.into(),
        semantic_name: name.into(),
        size,
    };
    if let Some(resolution) = take_ready_icon_resolution(&key) {
        return Some(resolution);
    }
    if let Some(resolution) = mesh_core_icon::prepared_icon_for_module(module_id, name, size) {
        if matches!(resolution, IconResolution::Missing { .. })
            && let Some(broker) = ResourceBroker::global()
            && let Ok(mut queue) = icon_resolution_queue().lock()
        {
            recheck_missing_icon(&mut queue, broker, &key);
        }
        return Some(resolution);
    }
    let Some(broker) = ResourceBroker::global() else {
        return Some(mesh_core_icon::resolve_icon_for_module(
            module_id, name, size,
        ));
    };
    let Ok(mut queue) = icon_resolution_queue().lock() else {
        return None;
    };
    if queue.missing.contains(&key) {
        recheck_missing_icon(&mut queue, broker, &key);
        return Some(missing_icon_resolution(name));
    }
    if !queue.pending.insert(key.clone()) {
        return None;
    }
    if !matches!(submit_icon_resolution(&queue, broker, &key, false), Some(true)) {
        queue.pending.remove(&key);
        drop(queue);
        if !broker.retry_after_next_completion() {
            return Some(mesh_core_icon::resolve_icon_for_module(
                module_id, name, size,
            ));
        }
    }
    None
}

#[cfg(not(test))]
fn recheck_missing_icon(
    queue: &mut IconResolutionQueue,
    broker: &ResourceBroker,
    key: &IconResolutionKey,
) {
    let now = std::time::Instant::now();
    if queue.missing.painted(key, now)
        && !queue.pending.contains(key)
        && matches!(submit_icon_resolution(queue, broker, key, true), Some(true))
    {
        queue.missing.recheck_submitted(key, now);
    }
}

/// Queue the worker lookup of `key`; its result arrives on the queue's
/// channel. A `recheck` searches the host themes again for a name that is
/// cached as absent.
#[cfg(not(test))]
fn submit_icon_resolution(
    queue: &IconResolutionQueue,
    broker: &ResourceBroker,
    key: &IconResolutionKey,
    recheck: bool,
) -> Option<bool> {
    let result_sender = queue.result_sender.clone();
    let result_key = key.clone();
    let cancellation_key = key.clone();
    let cancellation_sender = result_sender.clone();
    // Bound now: a profile hand-off can clear this module's registry pin
    // before the worker runs.
    let lookup = mesh_core_icon::ModuleIconLookup::new(key.module_id.as_str());
    let job_name = key.semantic_name.clone();
    let size = key.size;
    broker.submit(
        ICON_RESOLUTION_WORK_BYTES,
        move |context: ResourceBrokerContext| {
            let resolution = context.is_current().then(|| {
                if recheck {
                    lookup.recheck_on_worker(&job_name, size)
                } else {
                    lookup.resolve_on_worker(&job_name, size)
                }
            });
            let cancelled = !context.is_current() || resolution.is_none();
            let reservation = context.into_reservation();
            let _ = result_sender.send(IconResolutionJobResult {
                key: result_key,
                resolution,
                cancelled,
                _budget: reservation,
            });
        },
        move |reservation| {
            let _ = cancellation_sender.send(IconResolutionJobResult {
                key: cancellation_key,
                resolution: None,
                cancelled: true,
                _budget: reservation,
            });
        },
    )
}

fn icon_raster_bytes(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 || width > MAX_ICON_DIMENSION || height > MAX_ICON_DIMENSION {
        return None;
    }
    let bytes = checked_pixel_bytes(width, height, 4)?;
    (bytes <= MAX_ICON_RASTER_BYTES).then_some(bytes)
}

/// The broker's charge for a queued decode; the decoded pixels are charged to
/// [`image_decode_budget`] once their size is known.
const IMAGE_DECODE_WORK_BYTES: usize = 64 * 1024;

fn drain_image_decode_jobs() {
    let results = {
        let Some(queue) = IMAGE_DECODE_QUEUE.get() else {
            return;
        };
        let Ok(mut queue) = queue.lock() else {
            return;
        };
        queue
            .ready
            .retain(|_, ready| ready.published.elapsed() < READY_IMAGE_LIFETIME);
        let mut results = Vec::new();
        while let Ok(result) = queue.receiver.try_recv() {
            let waiters = queue.pending.remove(&result.key);
            results.push((result, waiters));
        }
        results
    };

    let mut completed = false;
    if let Some(queue) = IMAGE_DECODE_QUEUE.get()
        && let Ok(mut queue) = queue.lock()
    {
        for (result, waiters) in results {
            match result.outcome {
                ImageDecodeOutcome::Cancelled => continue,
                ImageDecodeOutcome::Deferred => {}
                // A file that changed during the decode is asked for again
                // under its new freshness.
                _ if resource_fingerprint(&result.key.path) != Some(result.key.freshness) => {}
                ImageDecodeOutcome::Failed => queue.failed.insert(result.key),
                ImageDecodeOutcome::Decoded(image, _budget) => {
                    queue.ready.insert(
                        result.key,
                        ReadyImage {
                            image,
                            published: std::time::Instant::now(),
                        },
                    );
                }
            }
            waiters.notify();
            completed = true;
        }
    }
    if completed {
        IMAGE_DECODE_RESULTS_READY.store(true, Ordering::Release);
    }
}

fn take_ready_image(key: &ImageDecodeKey) -> Option<skia_safe::Image> {
    let queue = IMAGE_DECODE_QUEUE.get()?;
    queue
        .lock()
        .ok()?
        .ready
        .remove(key)
        .and_then(|ready| {
            (resource_fingerprint(&key.path) == Some(key.freshness)).then_some(ready.image)
        })
}

fn schedule_image_decode_job(key: ImageDecodeKey) -> Option<bool> {
    let Ok(mut queue) = image_decode_queue().lock() else {
        return None;
    };
    if !queue.pending.insert(key.clone()) {
        return Some(false);
    }
    let result_sender = queue.result_sender.clone();
    let result_key = key.clone();
    let cancellation_key = key.clone();
    let cancellation_sender = result_sender.clone();
    let job_path = Arc::clone(&key.path);
    let Some(broker) = ResourceBroker::global() else {
        queue.pending.remove(&key);
        return None;
    };
    let scheduled = broker.submit(
        IMAGE_DECODE_WORK_BYTES,
        move |context: ResourceBrokerContext| {
            let outcome = if context.is_current() {
                decode_within_budget(&job_path)
            } else {
                ImageDecodeOutcome::Cancelled
            };
            let outcome = if context.is_current() {
                outcome
            } else {
                ImageDecodeOutcome::Cancelled
            };
            let _reservation = context.into_reservation();
            let _ = result_sender.send(ImageDecodeJobResult {
                key: result_key,
                outcome,
            });
        },
        move |_reservation| {
            let _ = cancellation_sender.send(ImageDecodeJobResult {
                key: cancellation_key,
                outcome: ImageDecodeOutcome::Cancelled,
            });
        },
    );
    match scheduled {
        Some(true) => Some(true),
        Some(false) => {
            queue.pending.remove(&key);
            drop(queue);
            broker.retry_after_next_completion();
            Some(false)
        }
        None => {
            queue.pending.remove(&key);
            None
        }
    }
}

fn decode_within_budget(path: &Path) -> ImageDecodeOutcome {
    let Some(source) = RasterSourceFile::open(path) else {
        return ImageDecodeOutcome::Failed;
    };
    let Some(reservation) = image_decode_budget().try_reserve(source.decoded_bytes()) else {
        return ImageDecodeOutcome::Deferred;
    };
    match reported(path, source.decode()) {
        Some(image) => ImageDecodeOutcome::Decoded(image, reservation),
        None => ImageDecodeOutcome::Failed,
    }
}

pub fn poll_image_decode_jobs() -> bool {
    drain_image_decode_jobs();
    IMAGE_DECODE_RESULTS_READY.swap(false, Ordering::AcqRel)
}

pub fn image_decode_jobs_pending() -> bool {
    let pending = IMAGE_DECODE_QUEUE
        .get()
        .and_then(|queue| queue.lock().ok())
        .is_some_and(|queue| !queue.pending.is_empty());
    pending || IMAGE_DECODE_RESULTS_READY.load(Ordering::Acquire)
}

fn source_dimensions_are_bounded(width: u32, height: u32) -> bool {
    width <= MAX_SOURCE_IMAGE_DIMENSION
        && height <= MAX_SOURCE_IMAGE_DIMENSION
        && checked_pixel_bytes(width, height, 4)
            .is_some_and(|bytes| bytes <= MAX_SOURCE_IMAGE_BYTES)
}

fn icon_dimensions(dest_w: i32, dest_h: i32) -> Option<(u32, u32)> {
    let width = u32::try_from(dest_w.max(1)).ok()?;
    let height = u32::try_from(dest_h.max(1)).ok()?;
    icon_raster_bytes(width, height).map(|_| (width, height))
}

fn drain_icon_raster_jobs() {
    let results = {
        let Some(queue) = ICON_RASTER_QUEUE.get() else {
            return;
        };
        let Ok(mut queue) = queue.lock() else {
            return;
        };
        let current_generation = mesh_core_resources::resource_revision();
        queue.ready.retain(|key, (variant, _)| {
            (key.source_kind == RasterSourceKind::File || key.resource_revision == current_generation)
                && variant.links_are_current()
        });
        let mut results = Vec::new();
        while let Ok(result) = queue.receiver.try_recv() {
            let waiters = queue.pending.remove(&result.key);
            results.push((result, waiters));
        }
        results
    };

    let mut completed = false;
    for (result, waiters) in results {
        if result.cancelled || !result.key.is_current() {
            continue;
        }
        profiling::record_icon_image_raster(result.elapsed);
        let Some(variant) = result.variant else {
            tracing::debug!(target: "mesh_icon_trace", icon = %result.key.source_identity.display(), width = result.key.width, height = result.key.height, "raster job produced no pixels");
            if let Ok(mut queue) = icon_raster_queue().lock() {
                queue.failed.insert(result.key);
            }
            waiters.notify();
            completed = true;
            continue;
        };
        waiters.notify();
        completed = true;
        if !variant.links_are_current() {
            continue;
        }
        if store_variant(result.key.clone(), variant.clone()) {
            profiling::record_raster_cache_miss();
        } else {
            profiling::record_raster_cache_bypass();
            if let Ok(mut queue) = icon_raster_queue().lock() {
                queue.ready.insert(result.key, (variant, result._budget));
            }
        }
    }
    if completed {
        ICON_RASTER_RESULTS_READY.store(true, Ordering::Release);
    }
}

#[cfg(not(test))]
fn take_ready_variant(key: &RasterCacheKey) -> Option<RasterVariant> {
    let (variant, _budget) = ICON_RASTER_QUEUE.get()?.lock().ok()?.ready.remove(key)?;
    if !variant.links_are_current() {
        return None;
    }
    Some(variant)
}

pub fn poll_icon_raster_jobs() -> bool {
    drain_icon_raster_jobs();
    ICON_RASTER_RESULTS_READY.swap(false, Ordering::AcqRel)
}

pub fn icon_raster_jobs_pending() -> bool {
    let pending = ICON_RASTER_QUEUE
        .get()
        .and_then(|queue| queue.lock().ok())
        .is_some_and(|queue| !queue.pending.is_empty());
    pending || ICON_RASTER_RESULTS_READY.load(Ordering::Acquire)
}

/// Where a raster job reads its source pixels.
#[cfg_attr(test, allow(dead_code))]
enum RasterSource {
    File { path: PathBuf, kind: IconFileKind },
    Blob(Arc<Blob>),
}

/// Queue one file- or blob-backed icon for off-thread decode and
/// rasterization. `None` means the worker could not be started;
/// `Some(false)` means an equivalent job is already in flight or the bounded
/// queue is full.
fn schedule_icon_raster_job(
    key: RasterCacheKey,
    source: RasterSource,
    width: u32,
    height: u32,
    tint: Color,
    multicolor: bool,
) -> Option<bool> {
    let Some(work_bytes) = icon_raster_bytes(width, height) else {
        return Some(false);
    };
    let Ok(mut queue) = icon_raster_queue().lock() else {
        return None;
    };
    if !queue.pending.insert(key.clone()) {
        return Some(false);
    }
    let result_sender = queue.result_sender.clone();
    let result_key = key.clone();
    let cancellation_key = key.clone();
    let cancellation_sender = result_sender.clone();
    let Some(broker) = ResourceBroker::global() else {
        queue.pending.remove(&key);
        return None;
    };
    let scheduled = broker.submit(
        work_bytes,
        move |context: ResourceBrokerContext| {
            let started = std::time::Instant::now();
            let variant = if !context.is_current() {
                None
            } else {
                match source {
                    RasterSource::Blob(blob) => {
                        raster_blob_variant(&blob, width, height, tint, multicolor)
                    }
                    RasterSource::File { path, kind } => {
                        raster_file_variant(&path, kind, width, height, tint, multicolor)
                    }
                }
            };
            let cancelled = !context.is_current();
            let reservation = context.into_reservation();
            let _ = result_sender.send(RasterJobResult {
                key: result_key,
                variant: if cancelled { None } else { variant },
                cancelled,
                elapsed: started.elapsed(),
                _budget: reservation,
            });
        },
        move |reservation| {
            let _ = cancellation_sender.send(RasterJobResult {
                key: cancellation_key,
                variant: None,
                cancelled: true,
                elapsed: std::time::Duration::ZERO,
                _budget: reservation,
            });
        },
    );
    match scheduled {
        Some(true) => Some(true),
        Some(false) => {
            queue.pending.remove(&key);
            Some(false)
        }
        None => {
            queue.pending.remove(&key);
            None
        }
    }
}

fn image_cache() -> &'static Mutex<ByteLruCache<Arc<Path>, CachedImage>> {
    IMAGE_CACHE.get_or_init(|| {
        Mutex::new(ByteLruCache::new(
            IMAGE_CACHE_CAPACITY,
            IMAGE_CACHE_MAX_BYTES,
        ))
    })
}

fn raster_cache() -> &'static Mutex<ByteLruCache<RasterCacheKey, RasterVariant>> {
    RASTER_CACHE.get_or_init(|| {
        Mutex::new(ByteLruCache::new(
            RASTER_CACHE_CAPACITY,
            RASTER_CACHE_MAX_BYTES,
        ))
    })
}

/// Drop decoded images and raster variants that only these caches still hold.
/// An image a retained scene, recording or upload references has more than
/// one owner and stays, so nothing on screen loses its pixels; a hidden
/// surface that shows again decodes what it needs anew. Returns the bytes
/// released.
pub fn release_unreferenced_images() -> usize {
    let mut released = 0;
    if let Some(cache) = IMAGE_CACHE.get()
        && let Ok(mut cache) = cache.lock()
    {
        released += cache.retain(|_, entry| !image_is_unique(&entry.image));
    }
    if let Some(cache) = RASTER_CACHE.get()
        && let Ok(mut cache) = cache.lock()
    {
        released += cache.retain(|_, variant| !image_is_unique(&variant.image));
    }
    if let Some(queue) = IMAGE_DECODE_QUEUE.get()
        && let Ok(mut queue) = queue.lock()
    {
        released += queue
            .ready
            .drain()
            .map(|(_, ready)| super::rgba_residency_bytes(&ready.image))
            .sum::<usize>();
    }
    released
}

/// Whether `image` is the only reference to its `SkImage`.
pub(crate) fn image_is_unique(image: &skia_safe::Image) -> bool {
    // SAFETY: `Image` is a transparent, non-null pointer to an `SkImage`,
    // whose first base class is `SkRefCntBase`.
    unsafe { handle_is_unique(image) }
}

/// Whether `shader` is the only reference to its `SkShader`.
pub(crate) fn shader_is_unique(shader: &skia_safe::Shader) -> bool {
    // SAFETY: `Shader` is a transparent, non-null pointer to an `SkShader`,
    // whose first base class is `SkRefCntBase`.
    unsafe { handle_is_unique(shader) }
}

/// skia-safe keeps its reference-count accessors private.
///
/// # Safety
///
/// `H` must be a transparent, non-null pointer to a live object whose first
/// base class is `SkRefCntBase`.
unsafe fn handle_is_unique<H>(handle: &H) -> bool {
    const {
        assert!(
            std::mem::size_of::<H>() == std::mem::size_of::<*const skia_bindings::SkRefCntBase>()
        );
    }
    // SAFETY: guaranteed by the caller; the call only reads an atomic count.
    unsafe {
        let native: *const skia_bindings::SkRefCntBase = std::mem::transmute_copy(handle);
        skia_bindings::C_SkRefCntBase_unique(native)
    }
}

fn source_identity_cache() -> &'static Mutex<ByteLruCache<Arc<Path>, CachedSourceIdentity>> {
    SOURCE_IDENTITY_CACHE.get_or_init(|| {
        Mutex::new(ByteLruCache::new(
            SOURCE_IDENTITY_CACHE_CAPACITY,
            METADATA_CACHE_MAX_BYTES,
        ))
    })
}

/// A decode that failed is reported with its reason, once per path.
fn reported<T>(path: &Path, result: Result<T, String>) -> Option<T> {
    result
        .inspect_err(|reason| {
            if first_decode_failure(path) {
                tracing::warn!("cannot decode image '{}': {reason}", path.display());
            }
        })
        .ok()
}

fn first_decode_failure(path: &Path) -> bool {
    const MAX_REPORTED: usize = 256;
    static REPORTED: Mutex<Option<std::collections::HashSet<std::path::PathBuf>>> = Mutex::new(None);
    let Ok(mut reported) = REPORTED.lock() else {
        return false;
    };
    let reported = reported.get_or_insert_default();
    reported.len() < MAX_REPORTED && reported.insert(path.to_path_buf())
}

/// An image file whose header names bounded dimensions.
struct RasterSourceFile {
    file: std::io::BufReader<std::fs::File>,
    format: image::ImageFormat,
    width: u32,
    height: u32,
}

impl RasterSourceFile {
    fn open(path: &Path) -> Option<Self> {
        let reader = image::io::Reader::open(path).ok()?;
        reported(path, Self::from_reader(reader))
    }

    fn from_reader(
        reader: image::io::Reader<std::io::BufReader<std::fs::File>>,
    ) -> Result<Self, String> {
        use std::io::Seek;
        let format = reader.format().ok_or("unknown image format")?;
        let mut file = reader.into_inner();
        let (width, height) = image::io::Reader::with_format(&mut file, format)
            .into_dimensions()
            .map_err(|error| error.to_string())?;
        if !source_dimensions_are_bounded(width, height) {
            return Err(format!("{width}x{height} exceeds the image size limit"));
        }
        file.rewind().map_err(|error| error.to_string())?;
        Ok(Self {
            file,
            format,
            width,
            height,
        })
    }

    fn decoded_bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    fn decode(self) -> Result<skia_safe::Image, String> {
        let decoded = image::io::Reader::with_format(self.file, self.format)
            .decode()
            .map_err(|error| error.to_string())?;
        raster_from_decoded(decoded)
    }
}

fn decode_raster_image(path: &Path) -> Option<skia_safe::Image> {
    let source = RasterSourceFile::open(path)?;
    reported(path, source.decode())
}

fn raster_from_decoded(decoded: image::DynamicImage) -> Result<skia_safe::Image, String> {
    if let image::DynamicImage::ImageRgb8(rgb) = decoded {
        return super::buffer::rgb_raster(&rgb, skia_safe::AlphaType::Unpremul);
    }
    let rgba = decoded.into_rgba8();
    let info = skia_safe::ImageInfo::new(
        (rgba.width() as i32, rgba.height() as i32),
        skia_safe::ColorType::RGBA8888,
        skia_safe::AlphaType::Unpremul,
        None,
    );
    skia_safe::images::raster_from_data(
        &info,
        skia_safe::Data::new_copy(rgba.as_raw()),
        info.min_row_bytes(),
    )
    .ok_or_else(|| "its pixels could not be allocated".into())
}

pub(crate) fn with_image_mipmaps(path: &Path, image: skia_safe::Image) -> skia_safe::Image {
    if image.has_mipmaps() {
        return image;
    }
    let Some(mipped) = image.with_default_mipmaps() else {
        return image;
    };
    if let Ok(mut cache) = image_cache().lock()
        && let Some(entry) = cache.get(path)
        && entry.image.unique_id() == image.unique_id()
    {
        let upgraded = CachedImage {
            image: mipped.clone(),
            ..entry.clone()
        };
        cache.insert(Arc::from(path), upgraded, super::rgba_residency_bytes(&mipped));
    }
    mipped
}

fn get_or_load_sync(path: &Path) -> Option<skia_safe::Image> {
    let resource_revision = resource_revision();
    let Some(freshness) = file_freshness(path) else {
        return decode_raster_image(path);
    };
    if let Ok(mut guard) = image_cache().lock()
        && let Some(cached) = guard.get(path)
        && cached.resource_revision == resource_revision
        && cached.freshness == freshness
    {
        return Some(cached.image.clone());
    }
    let img = decode_raster_image(path)?;
    if let Ok(mut guard) = image_cache().lock() {
        guard.insert(
            Arc::from(path),
            CachedImage {
                resource_revision,
                freshness,
                image: img.clone(),
            },
            super::rgba_residency_bytes(&img),
        );
    }
    Some(img)
}

#[cfg(test)]
fn get_or_load(path: &Path) -> Option<skia_safe::Image> {
    get_or_load_sync(path)
}

#[cfg(not(test))]
fn get_or_load(path: &Path) -> Option<skia_safe::Image> {
    let freshness = resource_fingerprint(path)?;
    let key = ImageDecodeKey {
        path: Arc::from(path),
        freshness,
    };
    if let Ok(mut guard) = image_cache().lock()
        && let Some(cached) = guard.get(path)
        && cached.freshness == key.freshness
    {
        return Some(cached.image.clone());
    }
    if let Some(image) = take_ready_image(&key) {
        if let Ok(mut guard) = image_cache().lock() {
            guard.insert(
                Arc::clone(&key.path),
                CachedImage {
                    resource_revision: resource_revision(),
                    freshness: key.freshness,
                    image: image.clone(),
                },
                super::rgba_residency_bytes(&image),
            );
        }
        return Some(image);
    }
    let failed = image_decode_queue()
        .lock()
        .is_ok_and(|queue| queue.failed.contains(&key));
    if !failed {
        let _ = schedule_image_decode_job(key);
    }
    None
}

pub(crate) fn load_raster_image(path: &Path) -> Option<skia_safe::Image> {
    get_or_load(path)
}

fn encode_tint(color: Color) -> u32 {
    ((color.r as u32) << 24) | ((color.g as u32) << 16) | ((color.b as u32) << 8) | color.a as u32
}

fn file_freshness(path: &Path) -> Option<FileFreshness> {
    #[cfg(test)]
    FILE_FRESHNESS_STAT_PROBES.set(FILE_FRESHNESS_STAT_PROBES.get() + 1);

    resource_fingerprint(path)
}

fn source_identity(path: &Path, freshness: Option<FileFreshness>) -> Arc<Path> {
    let resource_revision = resource_revision();
    let cache = source_identity_cache();
    if let Ok(mut guard) = cache.lock()
        && let Some(cached) = guard.get(path)
        && cached.resource_revision == resource_revision
        && cached.freshness == freshness
    {
        return Arc::clone(&cached.identity);
    }

    // Relative image hrefs resolve beside the requested SVG, even when the SVG is a symlink.
    let identity = if matches!(icon_file_kind(path), Some(IconFileKind::Svg)) {
        std::path::absolute(path)
    } else {
        std::fs::canonicalize(path)
    };
    let identity: Arc<Path> = match identity {
        Ok(canonical) => canonical,
        Err(_) if path.is_absolute() => path.to_path_buf(),
        Err(_) => std::env::current_dir()
            .ok()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|| path.to_path_buf()),
    }
    .into();

    if let Ok(mut guard) = cache.lock() {
        guard.insert(
            Arc::from(path),
            CachedSourceIdentity {
                resource_revision,
                freshness,
                identity: Arc::clone(&identity),
            },
            metadata_cache_weight(path).saturating_add(identity.as_os_str().len()),
        );
    }

    identity
}

#[cfg(test)]
fn raster_file_key(
    path: &Path,
    width: u32,
    height: u32,
    tint: Color,
    multicolor: bool,
) -> Option<RasterCacheKey> {
    let freshness = file_freshness(path)?;
    Some(raster_file_key_with_freshness(
        path, width, height, tint, multicolor, freshness,
    ))
}

fn raster_file_key_with_freshness(
    path: &Path,
    width: u32,
    height: u32,
    tint: Color,
    multicolor: bool,
    freshness: FileFreshness,
) -> RasterCacheKey {
    RasterCacheKey {
        resource_revision: 0,
        source_kind: RasterSourceKind::File,
        source_identity: source_identity(path, Some(freshness)),
        width,
        height,
        tint: encode_tint(tint),
        multicolor,
        freshness: Some(freshness),
    }
}

impl RasterVariant {
    fn links_are_current(&self) -> bool {
        self.linked_resources
            .as_deref()
            .unwrap_or_default()
            .iter()
            .all(|resource| resource_fingerprint(&resource.path) == resource.fingerprint)
    }
}

#[cfg(test)]
fn missing_icon_key(width: u32, height: u32, tint: Color) -> RasterCacheKey {
    RasterCacheKey {
        resource_revision: resource_revision(),
        source_kind: RasterSourceKind::MissingIcon,
        source_identity: Arc::from(Path::new("builtin:missing-icon")),
        width,
        height,
        tint: encode_tint(tint),
        multicolor: false,
        freshness: None,
    }
}

fn cached_variant(key: &RasterCacheKey) -> Option<RasterVariant> {
    let variant = raster_cache().lock().ok()?.get(key).cloned()?;
    variant.links_are_current().then_some(variant)
}

pub(crate) fn cached_file_resource_opacity(
    path: &Path,
    width: u32,
    height: u32,
    tint: Color,
    multicolor: bool,
) -> CachedResourceOpacity {
    if icon_file_kind(path).is_none() {
        return CachedResourceOpacity::Unknown;
    }
    let Some(freshness) = file_freshness(path) else {
        return CachedResourceOpacity::Unknown;
    };
    let key = raster_file_key_with_freshness(path, width, height, tint, multicolor, freshness);
    let Some(variant) = cached_variant(&key) else {
        return CachedResourceOpacity::Unknown;
    };
    if variant.fully_opaque {
        CachedResourceOpacity::Opaque
    } else {
        CachedResourceOpacity::Translucent
    }
}

fn store_variant(key: RasterCacheKey, variant: RasterVariant) -> bool {
    if let Ok(mut cache) = raster_cache().lock() {
        let links = variant.linked_resources.as_deref().unwrap_or_default();
        let weight = super::rgba_residency_bytes(&variant.image)
            + std::mem::size_of_val(links)
            + links
                .iter()
                .map(|link| link.path.as_os_str().len())
                .sum::<usize>();
        return cache.insert(key, variant, weight);
    }
    false
}

fn metadata_cache_weight(path: &Path) -> usize {
    std::mem::size_of::<usize>()
        .saturating_mul(4)
        .saturating_add(path.as_os_str().len())
}

struct CachedFrameImage {
    // Keep the allocation identity reserved without pinning an obsolete source frame.
    identity: Weak<LiveFrame>,
    image: skia_safe::Image,
}

thread_local! {
    static FRAME_SKIA_CACHE: RefCell<ByteLruCache<Arc<str>, CachedFrameImage>> =
        RefCell::new(ByteLruCache::new(32, 32 * 1024 * 1024));
}

#[cfg(test)]
fn blit_variant_on_canvas(canvas: &Canvas, variant: &RasterVariant, dest_x: i32, dest_y: i32) {
    let dest = Rect::from_xywh(
        dest_x as f32,
        dest_y as f32,
        variant.image.width() as f32,
        variant.image.height() as f32,
    );
    blit_variant_into_rect(canvas, variant, dest, SamplingOptions::default(), None);
}

/// Draws `variant` into `dest`. A `tint` recolours the raster's alpha mask, so
/// monochrome icons share one raster across colours.
/// Replace a monochrome raster's colour with `tint`, keeping its coverage.
/// A colour matrix rather than a `SrcIn` blend filter: the GPU scene path
/// drew nothing for images under the blend filter, while the matrix paints
/// the same pixels on both paths.
fn tint_filter(tint: Color) -> skia_safe::ColorFilter {
    let channel = |value: u8| f32::from(value) / 255.0;
    #[rustfmt::skip]
    let matrix = [
        0.0, 0.0, 0.0, 0.0, channel(tint.r),
        0.0, 0.0, 0.0, 0.0, channel(tint.g),
        0.0, 0.0, 0.0, 0.0, channel(tint.b),
        0.0, 0.0, 0.0, 1.0, 0.0,
    ];
    skia_safe::color_filters::matrix_row_major(&matrix, None)
}

fn blit_variant_into_rect(
    canvas: &Canvas,
    variant: &RasterVariant,
    dest: Rect,
    sampling: SamplingOptions,
    tint: Option<Color>,
) {
    let mut paint = Paint::default();
    paint.set_anti_alias(false);
    if let Some(tint) = tint {
        paint.set_color_filter(tint_filter(tint));
    }
    let (image, source) = crate::surface::image_pages::resolve(&variant.image);
    crate::prepared_scene::retain_image(&image);
    canvas.draw_image_rect_with_sampling_options(
        &image,
        source
            .as_ref()
            .map(|rect| (rect, skia_safe::canvas::SrcRectConstraint::Strict)),
        dest,
        sampling,
        &paint,
    );
}

/// Device pixels per local unit under the canvas's current matrix, for
/// rasterizing bitmaps that a CSS `transform` magnifies. Rounded up to a
/// quarter step so an animated `scale()` reuses a few cached rasters instead
/// of rasterizing one per frame; minification keeps the 1:1 raster.
pub(crate) fn canvas_raster_scale(canvas: &Canvas) -> f32 {
    let matrix = canvas.local_to_device_as_3x3();
    let scale_x = matrix.scale_x().hypot(matrix.skew_y());
    let scale_y = matrix.skew_x().hypot(matrix.scale_y());
    let scale = scale_x.max(scale_y);
    if !scale.is_finite() || scale <= 1.0 + 1e-3 {
        return 1.0;
    }
    ((scale * 4.0 - 1e-3).ceil() / 4.0).min(MAX_TRANSFORM_RASTER_SCALE)
}

/// Sampling for a raster drawn at a size other than its own.
pub(crate) fn resampled_sampling() -> SamplingOptions {
    SamplingOptions::new(skia_safe::FilterMode::Linear, skia_safe::MipmapMode::None)
}

#[cfg(test)]
fn blit_variant(buffer: &mut PixelBuffer, variant: &RasterVariant, dest_x: i32, dest_y: i32) {
    PixelCanvasSession::new(buffer).with_canvas(|canvas| {
        blit_variant_on_canvas(canvas, variant, dest_x, dest_y);
    });
}

fn variant_from_rgba(
    width: u32,
    height: u32,
    pixels: &[u8],
    tint: Color,
    multicolor: bool,
    source_alpha: AlphaType,
) -> Option<RasterVariant> {
    let len = icon_raster_bytes(width, height)?;
    let pixels = pixels.get(..len)?;
    // A tint replaces the source colours without multiplying them by coverage.
    let alpha = if multicolor {
        source_alpha
    } else {
        AlphaType::Unpremul
    };
    let info = ImageInfo::new(
        (width as i32, height as i32),
        ColorType::BGRA8888,
        alpha,
        None,
    );
    let mut bitmap = skia_safe::Bitmap::new();
    if !bitmap.try_alloc_pixels_flags(&info) {
        return None;
    }
    let mut fully_opaque = true;
    {
        let mut dest = bitmap.peek_pixels()?;
        let stride = dest.row_bytes();
        for (src, dst) in pixels
            .chunks_exact(info.min_row_bytes())
            .zip(dest.bytes_mut()?.chunks_mut(stride))
        {
            for (&[r, g, b, a], out) in src
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<4>().0)
            {
                fully_opaque &= a == 255;
                *out = if multicolor {
                    [b, g, r, a]
                } else {
                    [tint.b, tint.g, tint.r, a]
                };
            }
        }
    }
    bitmap.set_immutable();
    let image = images::raster_from_bitmap(&bitmap)?;
    Some(RasterVariant {
        image,
        fully_opaque,
        linked_resources: None,
    })
}

fn raster_bitmap_variant(
    path: &Path,
    width: u32,
    height: u32,
    tint: Color,
    multicolor: bool,
) -> Option<RasterVariant> {
    icon_raster_bytes(width, height)?;
    let img = get_or_load_sync(path)?;
    let pixels = img.peek_pixels()?;
    let (w, h) = (img.width() as u32, img.height() as u32);
    if pixels.row_bytes() != w as usize * 4 {
        return None;
    }
    let view = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(w, h, pixels.bytes()?)?;
    scaled_rgba_variant(&view, width, height, tint, multicolor)
}

fn scaled_rgba_variant(
    img: &image::ImageBuffer<image::Rgba<u8>, impl std::ops::Deref<Target = [u8]>>,
    width: u32,
    height: u32,
    tint: Color,
    multicolor: bool,
) -> Option<RasterVariant> {
    icon_raster_bytes(width, height)?;
    if img.dimensions() == (width, height) {
        return variant_from_rgba(
            width,
            height,
            img.as_raw(),
            tint,
            multicolor,
            AlphaType::Unpremul,
        );
    }
    // For reductions of 2x and more (wallpaper thumbnails), area averaging is
    // within ~1/255 per channel of Lanczos3 at about a seventh of the cost.
    let scaled = if img.width() >= width * 2 && img.height() >= height * 2 {
        image::imageops::thumbnail(img, width, height)
    } else {
        image::imageops::resize(img, width, height, FilterType::Lanczos3)
    };
    variant_from_rgba(
        width,
        height,
        scaled.as_raw(),
        tint,
        multicolor,
        AlphaType::Unpremul,
    )
}

fn raster_blob_variant(
    blob: &Blob,
    width: u32,
    height: u32,
    tint: Color,
    multicolor: bool,
) -> Option<RasterVariant> {
    icon_raster_bytes(width, height)?;
    let image = decode_blob_rgba(blob)?;
    scaled_rgba_variant(&image, width, height, tint, multicolor)
}

/// Decode a blob to straight-alpha RGBA, bounded like file images.
fn decode_blob_rgba(blob: &Blob) -> Option<image::RgbaImage> {
    let bytes = blob.bytes();
    match blob.format() {
        BlobFormat::Bytes => None,
        BlobFormat::Encoded(format) => {
            let format = match format {
                EncodedImageFormat::Png => image::ImageFormat::Png,
                EncodedImageFormat::Jpeg => image::ImageFormat::Jpeg,
                EncodedImageFormat::Bmp => image::ImageFormat::Bmp,
            };
            let mut reader =
                image::io::Reader::with_format(std::io::Cursor::new(bytes.as_ref()), format);
            let mut limits = image::io::Limits::default();
            limits.max_image_width = Some(MAX_SOURCE_IMAGE_DIMENSION);
            limits.max_image_height = Some(MAX_SOURCE_IMAGE_DIMENSION);
            limits.max_alloc = Some(MAX_SOURCE_IMAGE_BYTES as u64);
            reader.limits(limits);
            reader.decode().ok().map(|decoded| decoded.to_rgba8())
        }
        BlobFormat::Raw {
            layout,
            width,
            height,
            stride,
        } => {
            let pixel = layout.bytes_per_pixel() as usize;
            let mut rgba = Vec::with_capacity(checked_pixel_bytes(width, height, 4)?);
            for row in 0..height as usize {
                let start = row * stride as usize;
                let row = bytes.get(start..start + width as usize * pixel)?;
                for source in row.chunks_exact(pixel) {
                    rgba.extend_from_slice(&match layout {
                        RawPixelLayout::Argb32 => [source[1], source[2], source[3], source[0]],
                        RawPixelLayout::Rgba8 => [source[0], source[1], source[2], source[3]],
                        RawPixelLayout::Rgb8 => [source[0], source[1], source[2], 255],
                    });
                }
            }
            image::RgbaImage::from_raw(width, height, rgba)
        }
    }
}

fn blob_raster_key(
    handle: &str,
    width: u32,
    height: u32,
    tint: Color,
    multicolor: bool,
) -> RasterCacheKey {
    RasterCacheKey {
        resource_revision: resource_revision(),
        source_kind: RasterSourceKind::Blob,
        source_identity: Arc::from(Path::new(handle)),
        width,
        height,
        tint: encode_tint(tint),
        multicolor,
        freshness: None,
    }
}

/// Resolve a `mesh-blob:` source. A rasterized variant outlives the blob in
/// the raster cache, so a consumer still showing a released handle keeps its
/// pixels until its state moves on.
fn resolve_blob_variant(
    handle: &str,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    multicolor: bool,
) -> FileVariant {
    let Some((width, height)) = icon_dimensions(dest_w, dest_h) else {
        return FileVariant::Unavailable;
    };
    let key = blob_raster_key(handle, width, height, tint, multicolor);
    #[cfg(not(test))]
    if let Some(variant) = take_ready_variant(&key) {
        return FileVariant::Ready(variant);
    }
    if let Some(variant) = cached_variant(&key) {
        profiling::record_raster_cache_hit(variant.fully_opaque);
        return FileVariant::Ready(variant);
    }
    #[cfg(not(test))]
    if icon_raster_job_failed(&key) {
        return FileVariant::Unavailable;
    }
    let Some(blob) = lookup_blob(handle) else {
        return FileVariant::Unavailable;
    };
    #[cfg(not(test))]
    {
        let scheduled = schedule_icon_raster_job(
            key.clone(),
            RasterSource::Blob(Arc::clone(&blob)),
            width,
            height,
            tint,
            multicolor,
        );
        let repaint_pending = match scheduled {
            Some(true) => true,
            Some(false) => {
                icon_raster_job_pending(&key)
                    || ResourceBroker::global()
                        .is_some_and(ResourceBroker::retry_after_next_completion)
            }
            None => false,
        };
        if repaint_pending {
            return FileVariant::Pending;
        }
    }
    let started = std::time::Instant::now();
    let variant = raster_blob_variant(&blob, width, height, tint, multicolor);
    profiling::record_icon_image_raster(started.elapsed());
    let Some(variant) = variant else {
        return FileVariant::Unavailable;
    };
    profiling::record_raster_cache_miss();
    store_variant(key, variant.clone());
    FileVariant::Ready(variant)
}

fn raster_svg_variant_from_data(
    path: &Path,
    svg_data: &str,
    width: u32,
    height: u32,
    tint: Color,
    multicolor: bool,
) -> Option<RasterVariant> {
    icon_raster_bytes(width, height)?;
    let links = Mutex::new(Vec::<LinkedResourceFingerprint>::new());
    let mut opt = resvg::usvg::Options {
        resources_dir: path.parent().map(Path::to_path_buf),
        ..Default::default()
    };
    let resolve = resvg::usvg::ImageHrefResolver::default_string_resolver();
    let links_ref = &links;
    opt.image_href_resolver.resolve_string = Box::new(move |href, options| {
        let path = options.get_abs_path(Path::new(href));
        let mut resources = links_ref.lock().unwrap();
        if !resources
            .iter()
            .any(|resource| resource.path.as_ref() == path)
        {
            resources.push(LinkedResourceFingerprint {
                fingerprint: resource_fingerprint(&path),
                path: path.into(),
            });
        }
        drop(resources);
        resolve(href, options)
    });
    let tree = resvg::usvg::Tree::from_str(svg_data, &opt).ok()?;
    drop(opt);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)?;
    let scale_x = width as f32 / tree.size().width();
    let scale_y = height as f32 / tree.size().height();
    let transform = resvg::tiny_skia::Transform::from_scale(scale_x, scale_y);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let mut variant = variant_from_rgba(
        width,
        height,
        pixmap.data(),
        tint,
        multicolor,
        AlphaType::Premul,
    )?;
    let links = links.into_inner().unwrap();
    if !links.is_empty() {
        variant.linked_resources = Some(links.into());
    }
    Some(variant)
}

#[cfg(test)]
fn raster_missing_icon_variant(width: u32, height: u32, tint: Color) -> Option<RasterVariant> {
    icon_raster_bytes(width, height)?;
    let opt = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_str(MISSING_ICON_SVG, &opt).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)?;
    let scale_x = width as f32 / tree.size().width();
    let scale_y = height as f32 / tree.size().height();
    let transform = resvg::tiny_skia::Transform::from_scale(scale_x, scale_y);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    variant_from_rgba(width, height, pixmap.data(), tint, false, AlphaType::Premul)
}

#[cfg(test)]
pub fn draw_icon_from_path(
    buffer: &mut PixelBuffer,
    path: &Path,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
) {
    draw_icon_from_path_with_options(buffer, path, dest_x, dest_y, dest_w, dest_h, tint, false);
}

#[cfg(test)]
pub fn draw_icon_from_path_with_options(
    buffer: &mut PixelBuffer,
    path: &Path,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    multicolor: bool,
) {
    if let FileVariant::Ready(variant) =
        resolve_file_variant(path, dest_w, dest_h, tint, multicolor)
    {
        blit_variant(buffer, &variant, dest_x, dest_y);
    }
}

#[cfg(test)]
pub fn draw_icon_from_path_with_options_on_canvas(
    canvas: &Canvas,
    path: &Path,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    multicolor: bool,
) {
    draw_file_icon_on_canvas(canvas, path, dest_x, dest_y, dest_w, dest_h, tint, multicolor);
}

/// Colour of the shared monochrome icon raster; the real tint is applied at draw.
const NEUTRAL_RASTER_TINT: Color = Color {
    r: 0,
    g: 0,
    b: 0,
    a: 255,
};

/// Raster dimensions round up to this step. A box whose size jitters by a pixel
/// or animates through intermediate sizes would otherwise ask for a new raster
/// per size, and each one paints late.
const RASTER_SIZE_STEP: i32 = 4;

fn quantized_raster_dimension(pixels: f32) -> i32 {
    let pixels = (pixels.ceil() as i32).max(1);
    (pixels + RASTER_SIZE_STEP - 1) / RASTER_SIZE_STEP * RASTER_SIZE_STEP
}

/// The raster to prepare for a box of `width` by `height` device pixels. A box
/// beyond the raster limits (a full-output picture on a large or scaled
/// output, or under a magnifying `transform`) gets the largest raster of its
/// proportions the limits allow, which the draw stretches over the box.
fn bounded_raster_size(width: f32, height: f32) -> (i32, i32) {
    let (raster_w, raster_h) = (
        quantized_raster_dimension(width),
        quantized_raster_dimension(height),
    );
    if icon_dimensions(raster_w, raster_h).is_some() {
        return (raster_w, raster_h);
    }
    let (w, h) = (raster_w as f32, raster_h as f32);
    let limit = MAX_ICON_DIMENSION as f32;
    let fit = (limit / w)
        .min(limit / h)
        .min((MAX_ICON_RASTER_BYTES as f32 / (w * h * 4.0)).sqrt());
    let shrink = |pixels: f32| {
        let pixels = (pixels * fit).floor() as i32;
        (pixels / RASTER_SIZE_STEP * RASTER_SIZE_STEP).max(1)
    };
    (shrink(w), shrink(h))
}

const PAINTED_RASTER_CAPACITY: usize = 1024;

/// The last raster of each file that painted, at whatever size. A file whose
/// box changes size paints this stretched until the exact raster is ready.
fn painted_rasters() -> &'static Mutex<ByteLruCache<Arc<Path>, RasterVariant>> {
    static PAINTED: OnceLock<Mutex<ByteLruCache<Arc<Path>, RasterVariant>>> = OnceLock::new();
    PAINTED.get_or_init(|| {
        Mutex::new(ByteLruCache::new(
            PAINTED_RASTER_CAPACITY,
            RASTER_CACHE_MAX_BYTES,
        ))
    })
}

fn remember_painted_raster(path: &Path, variant: &RasterVariant) {
    if let Ok(mut painted) = painted_rasters().lock() {
        cache_painted_raster(&mut painted, path, variant);
    }
}

fn cache_painted_raster(
    painted: &mut ByteLruCache<Arc<Path>, RasterVariant>,
    path: &Path,
    variant: &RasterVariant,
) {
    if painted
        .get(path)
        .is_some_and(|previous| previous.image.unique_id() == variant.image.unique_id())
    {
        return;
    }
    // A fallback only paints pixels while the main cache checks dependencies.
    let mut fallback = variant.clone();
    fallback.linked_resources = None;
    let bytes = super::rgba_residency_bytes(&fallback.image);
    painted.insert(Arc::from(path), fallback, bytes);
}

fn last_painted_raster(path: &Path) -> Option<RasterVariant> {
    painted_rasters().lock().ok()?.get(path).cloned()
}

fn apply_object_fit(
    box_x: f32,
    box_y: f32,
    box_w: f32,
    box_h: f32,
    src_w: f32,
    src_h: f32,
    fit: mesh_core_elements::ObjectFit,
) -> (f32, f32, f32, f32) {
    if src_w <= 0.0 || src_h <= 0.0 || box_w <= 0.0 || box_h <= 0.0 {
        return (box_x, box_y, box_w, box_h);
    }
    let (w, h) = match fit {
        mesh_core_elements::ObjectFit::Fill => return (box_x, box_y, box_w, box_h),
        mesh_core_elements::ObjectFit::Contain => {
            let s = (box_w / src_w).min(box_h / src_h);
            (src_w * s, src_h * s)
        }
        mesh_core_elements::ObjectFit::Cover => {
            let s = (box_w / src_w).max(box_h / src_h);
            (src_w * s, src_h * s)
        }
        mesh_core_elements::ObjectFit::None => (src_w, src_h),
        mesh_core_elements::ObjectFit::ScaleDown => {
            let s = (box_w / src_w).min(box_h / src_h).min(1.0);
            (src_w * s, src_h * s)
        }
    };
    (box_x + (box_w - w) * 0.5, box_y + (box_h - h) * 0.5, w, h)
}

fn intrinsic_file_size(path: &Path) -> Option<(f32, f32)> {
    match icon_file_kind(path)? {
        IconFileKind::Bitmap => {
            let img = load_raster_image(path)?;
            Some((img.width() as f32, img.height() as f32))
        }
        IconFileKind::Svg => {
            let svg = read_svg_source(path).ok()?;
            let opt = resvg::usvg::Options::default();
            let tree = resvg::usvg::Tree::from_str(&svg, &opt).ok()?;
            let size = tree.size();
            Some((size.width(), size.height()))
        }
    }
}

fn draw_file_icon_on_canvas(
    canvas: &Canvas,
    path: &Path,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    multicolor: bool,
) -> bool {
    draw_file_icon_on_canvas_with_fit(
        canvas,
        path,
        dest_x,
        dest_y,
        dest_w,
        dest_h,
        tint,
        multicolor,
        mesh_core_elements::ObjectFit::Fill,
    )
}

fn draw_file_icon_on_canvas_with_fit(
    canvas: &Canvas,
    path: &Path,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    multicolor: bool,
    object_fit: mesh_core_elements::ObjectFit,
) -> bool {
    if let Some(handle) = path.to_str().filter(|src| src.starts_with(FRAME_SCHEME)) {
        return draw_live_frame(canvas, handle, dest_x, dest_y, dest_w, dest_h);
    }
    // A monochrome raster is the tint over the source alpha, so it is cached
    // once under a neutral colour and recoloured as it is drawn.
    let (raster_tint, draw_tint) = if multicolor {
        (tint, None)
    } else {
        (NEUTRAL_RASTER_TINT, Some(tint))
    };
    let (fit_x, fit_y, fit_w, fit_h) = if object_fit == mesh_core_elements::ObjectFit::Fill {
        (dest_x as f32, dest_y as f32, dest_w as f32, dest_h as f32)
    } else if let Some((src_w, src_h)) = intrinsic_file_size(path) {
        apply_object_fit(
            dest_x as f32,
            dest_y as f32,
            dest_w as f32,
            dest_h as f32,
            src_w,
            src_h,
            object_fit,
        )
    } else {
        (dest_x as f32, dest_y as f32, dest_w as f32, dest_h as f32)
    };
    let raster_scale = canvas_raster_scale(canvas);
    let (raster_w, raster_h) =
        bounded_raster_size(fit_w * raster_scale, fit_h * raster_scale);
    let mut exact = true;
    let variant = match resolve_file_variant(path, raster_w, raster_h, raster_tint, multicolor) {
        FileVariant::Ready(variant) => {
            remember_painted_raster(path, &variant);
            variant
        }
        FileVariant::Pending => match last_painted_raster(path) {
            Some(variant) => {
                tracing::debug!(target: "mesh_icon_trace", icon = %path.display(), raster_w, raster_h, "stretched the last painted raster while this size pends");
                exact = false;
                variant
            }
            None => {
                tracing::debug!(target: "mesh_icon_trace", icon = %path.display(), raster_w, raster_h, "BLANK: first raster pending");
                return false;
            }
        },
        FileVariant::Unavailable => {
            draw_missing_icon_fallback_on_canvas(canvas, dest_x, dest_y, dest_w, dest_h, tint);
            return true;
        }
    };
    let box_rect = Rect::from_xywh(dest_x as f32, dest_y as f32, dest_w as f32, dest_h as f32);
    let dest = Rect::from_xywh(fit_x, fit_y, fit_w, fit_h);
    let one_to_one = exact
        && raster_scale == 1.0
        && variant.image.width() as f32 == fit_w
        && variant.image.height() as f32 == fit_h;
    let sampling = if one_to_one {
        SamplingOptions::default()
    } else {
        resampled_sampling()
    };
    if object_fit != mesh_core_elements::ObjectFit::Fill {
        let save = canvas.save();
        canvas.clip_rect(box_rect, None, false);
        blit_variant_into_rect(canvas, &variant, dest, sampling, draw_tint);
        canvas.restore_to_count(save);
    } else {
        blit_variant_into_rect(canvas, &variant, dest, sampling, draw_tint);
    }
    true
}

/// Resolve the paint audience before looking in the image cache. A previous
/// draw with a valid audience never grants the next target access.
pub(crate) fn live_frame_image(handle: &str) -> Option<skia_safe::Image> {
    let Some(frame) = frame_for_paint(handle) else {
        FRAME_SKIA_CACHE.with(|cache| cache.borrow_mut().remove(handle));
        return None;
    };
    #[cfg(feature = "renderer-gpu")]
    if let Some(snapshot) = frame.external::<crate::gpu::capture::ImportedFrame>() {
        return snapshot.image();
    }
    let image = frame_image(handle, &frame)?;
    crate::prepared_scene::retain_image(&image);
    Some(image)
}

fn draw_live_frame(canvas: &Canvas, handle: &str, x: i32, y: i32, w: i32, h: i32) -> bool {
    if w <= 0 || h <= 0 {
        return false;
    }
    let Some(image) = live_frame_image(handle) else {
        return false;
    };
    let (width, height) = (image.width(), image.height());
    let scale = (w as f32 / width as f32).min(h as f32 / height as f32);
    let content_width = width as f32 * scale;
    let content_height = height as f32 * scale;
    let dest = Rect::from_xywh(
        x as f32 + (w as f32 - content_width) * 0.5,
        y as f32 + (h as f32 - content_height) * 0.5,
        content_width,
        content_height,
    );
    canvas.draw_image_rect_with_sampling_options(
        &image,
        None,
        dest,
        resampled_sampling(),
        &Paint::default(),
    );
    true
}

fn frame_image(handle: &str, frame: &Arc<LiveFrame>) -> Option<skia_safe::Image> {
    FRAME_SKIA_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some(entry) = cache.get(handle)
            && entry.identity.as_ptr() == Arc::as_ptr(frame)
        {
            return Some(entry.image.clone());
        }
        let (width, height) = frame.size();
        let info = ImageInfo::new(
            (width as i32, height as i32),
            ColorType::RGBA8888,
            AlphaType::Unpremul,
            None,
        );
        let image =
            images::raster_from_data(&info, Data::new_copy(frame.rgba()?), width as usize * 4)?;
        cache.insert(
            Arc::from(handle),
            CachedFrameImage {
                identity: Arc::downgrade(frame),
                image: image.clone(),
            },
            frame.rgba()?.len(),
        );
        Some(image)
    })
}

enum FileVariant {
    Ready(RasterVariant),
    /// A worker is preparing the variant and repaints the requesting consumer.
    #[cfg_attr(test, allow(dead_code))]
    Pending,
    Unavailable,
}

/// Resolve a file-backed icon to a (possibly cached) `RasterVariant`,
/// recording cache hit/miss/bypass metrics. Used by both the buffer and
/// canvas blit paths so they share one rasterizer and cache.
fn resolve_file_variant(
    path: &Path,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    multicolor: bool,
) -> FileVariant {
    drain_icon_raster_jobs();
    if let Some(handle) = path.to_str().filter(|path| path.starts_with(BLOB_SCHEME)) {
        return resolve_blob_variant(handle, dest_w, dest_h, tint, multicolor);
    }
    #[cfg(test)]
    {
        resolve_file_variant_sync(path, dest_w, dest_h, tint, multicolor)
            .map_or(FileVariant::Unavailable, FileVariant::Ready)
    }
    #[cfg(not(test))]
    {
        resolve_file_variant_async(path, dest_w, dest_h, tint, multicolor)
    }
}

#[cfg(test)]
fn resolve_file_variant_sync(
    path: &Path,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    multicolor: bool,
) -> Option<RasterVariant> {
    let kind = icon_file_kind(path)?;
    let (width, height) = icon_dimensions(dest_w, dest_h)?;
    let key = raster_file_key(path, width, height, tint, multicolor)?;
    if let Some(variant) = cached_variant(&key) {
        profiling::record_raster_cache_hit(variant.fully_opaque);
        return Some(variant);
    }
    let started = std::time::Instant::now();
    let variant = raster_file_variant(path, kind, width, height, tint, multicolor)?;
    profiling::record_icon_image_raster(started.elapsed());
    profiling::record_raster_cache_miss();
    store_variant(key, variant.clone());
    Some(variant)
}

#[cfg(not(test))]
fn resolve_file_variant_async(
    path: &Path,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    multicolor: bool,
) -> FileVariant {
    let (Some(kind), Some((width, height)), Some(freshness)) = (
        icon_file_kind(path),
        icon_dimensions(dest_w, dest_h),
        file_freshness(path),
    ) else {
        return FileVariant::Unavailable;
    };
    let key = raster_file_key_with_freshness(path, width, height, tint, multicolor, freshness);

    if let Some(variant) = take_ready_variant(&key) {
        tracing::debug!(target: "mesh_icon_trace", icon = %path.display(), width, height, "raster ready from worker");
        return FileVariant::Ready(variant);
    }

    if let Some(variant) = cached_variant(&key) {
        profiling::record_raster_cache_hit(variant.fully_opaque);
        return FileVariant::Ready(variant);
    }

    if icon_raster_job_failed(&key) {
        return FileVariant::Unavailable;
    }

    let source = RasterSource::File {
        path: path.to_path_buf(),
        kind,
    };
    let repaint_pending =
        match schedule_icon_raster_job(key.clone(), source, width, height, tint, multicolor) {
            Some(true) => true,
            Some(false) => {
                icon_raster_job_pending(&key)
                    || ResourceBroker::global()
                        .is_some_and(ResourceBroker::retry_after_next_completion)
            }
            None => false,
        };
    // The consumer repaints when the worker publishes; painting nothing until
    // then keeps decode and resampling off the frame. Only when no worker can
    // ever wake it is the file rasterized here.
    tracing::debug!(target: "mesh_icon_trace", icon = %path.display(), width, height, repaint_pending, "raster missing; scheduled or deferred");
    if repaint_pending {
        return FileVariant::Pending;
    }
    let started = std::time::Instant::now();
    let variant = raster_file_variant(path, kind, width, height, tint, multicolor);
    profiling::record_icon_image_raster(started.elapsed());
    let Some(variant) = variant else {
        return FileVariant::Unavailable;
    };
    profiling::record_raster_cache_miss();
    store_variant(key, variant.clone());
    FileVariant::Ready(variant)
}

#[cfg(not(test))]
fn icon_raster_job_failed(key: &RasterCacheKey) -> bool {
    icon_raster_queue()
        .lock()
        .is_ok_and(|queue| queue.failed.contains(key))
}

#[cfg(not(test))]
fn icon_raster_job_pending(key: &RasterCacheKey) -> bool {
    icon_raster_queue()
        .lock()
        .is_ok_and(|queue| queue.pending.contains(key))
}

/// Read an SVG no larger than [`MAX_SVG_SOURCE_BYTES`]. Only a regular file
/// is read: a device or pipe under an icon's name has no end to wait for.
fn read_svg_source(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("it is not a regular file".into());
    }
    let limit = MAX_SVG_SOURCE_BYTES as u64;
    let mut source = String::new();
    if metadata.len() > limit
        || file
            .take(limit + 1)
            .read_to_string(&mut source)
            .map_err(|error| error.to_string())? as u64
            > limit
    {
        return Err(format!("it exceeds the {limit}-byte SVG size limit"));
    }
    Ok(source)
}

fn raster_file_variant(
    path: &Path,
    kind: IconFileKind,
    width: u32,
    height: u32,
    tint: Color,
    multicolor: bool,
) -> Option<RasterVariant> {
    match kind {
        IconFileKind::Bitmap => raster_bitmap_variant(path, width, height, tint, multicolor),
        IconFileKind::Svg => {
            let svg = reported(path, read_svg_source(path))?;
            raster_svg_variant_from_data(path, &svg, width, height, tint, multicolor)
        }
    }
}

/// Draw the built-in missing-icon fallback. Tests retain the embedded SVG
/// raster for pixel coverage; production paints a deterministic placeholder so
/// a missing resource never performs work on the frame thread.
#[cfg(test)]
pub fn draw_missing_icon_fallback(
    buffer: &mut PixelBuffer,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
) {
    if let Some(variant) = resolve_missing_icon_variant(dest_w, dest_h, tint) {
        blit_variant(buffer, &variant, dest_x, dest_y);
    }
}

pub fn draw_missing_icon_fallback_on_canvas(
    canvas: &Canvas,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
) {
    #[cfg(test)]
    if let Some(variant) = resolve_missing_icon_variant(dest_w, dest_h, tint) {
        blit_variant_on_canvas(canvas, &variant, dest_x, dest_y);
        return;
    }

    #[cfg(not(test))]
    draw_missing_icon_placeholder(canvas, dest_x, dest_y, dest_w, dest_h, tint);
}

#[cfg(test)]
fn resolve_missing_icon_variant(dest_w: i32, dest_h: i32, tint: Color) -> Option<RasterVariant> {
    let (width, height) = icon_dimensions(dest_w, dest_h)?;
    let key = missing_icon_key(width, height, tint);
    if let Some(variant) = cached_variant(&key) {
        profiling::record_raster_cache_hit(variant.fully_opaque);
        return Some(variant);
    }

    profiling::record_raster_cache_miss();
    let raster_started = std::time::Instant::now();
    let variant = raster_missing_icon_variant(width, height, tint)?;
    profiling::record_icon_image_raster(raster_started.elapsed());

    store_variant(key, variant.clone());
    Some(variant)
}

#[cfg(not(test))]
fn draw_missing_icon_placeholder(
    canvas: &Canvas,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
) {
    let width = dest_w.max(1) as f32;
    let height = dest_h.max(1) as f32;
    let rect = Rect::from_xywh(dest_x as f32, dest_y as f32, width, height);
    let mut paint = Paint::default();
    paint.set_anti_alias(false);
    paint.set_color(skia_safe::Color::from_argb(tint.a, tint.r, tint.g, tint.b));
    paint.set_style(PaintStyle::Stroke);
    paint.set_stroke_width((width.min(height) / 8.0).max(1.0));
    canvas.draw_rect(rect, &paint);
    canvas.draw_line(
        (dest_x as f32, dest_y as f32),
        ((dest_x as f32) + width, (dest_y as f32) + height),
        &paint,
    );
    canvas.draw_line(
        ((dest_x as f32) + width, dest_y as f32),
        (dest_x as f32, (dest_y as f32) + height),
        &paint,
    );
}

#[cfg(test)]
#[allow(dead_code)] // Test-only pixel-buffer API retained for renderer fixtures.
pub fn draw_named_icon(
    buffer: &mut PixelBuffer,
    name: &str,
    size: u32,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
) {
    draw_icon_resolution_with_axes(
        buffer,
        resolve_icon_result(name, size),
        dest_x,
        dest_y,
        dest_w,
        dest_h,
        tint,
        GlyphAxes::default(),
    );
}

/// Draw a named icon using the calling module's icon bindings (preferred
/// pack, declared mappings, user overrides) before falling back to shell-
/// wide profile defaults and finally the built-in missing-icon glyph.
/// `axes` carries CSS `--icon-*` values for variable-font axis settings;
/// pass [`GlyphAxes::default()`] when no axis state is available.
#[cfg(test)]
#[allow(dead_code)] // Test-only pixel-buffer API retained for renderer fixtures.
pub fn draw_named_icon_for_module(
    buffer: &mut PixelBuffer,
    module_id: &str,
    name: &str,
    size: u32,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    axes: GlyphAxes,
) {
    draw_icon_resolution_with_axes(
        buffer,
        mesh_core_icon::resolve_icon_for_module(module_id, name, size),
        dest_x,
        dest_y,
        dest_w,
        dest_h,
        tint,
        axes,
    );
}

/// Session-aware variant of [`draw_icon_from_path`]. File-backed icons
/// route through the active canvas; the session is unchanged for callers
/// that interleave further Skia draws.
#[allow(dead_code)]
pub fn draw_icon_from_path_in_session(
    session: &mut PixelCanvasSession<'_>,
    path: &Path,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    multicolor: bool,
) {
    draw_icon_from_path_in_session_with_fit(
        session,
        path,
        dest_x,
        dest_y,
        dest_w,
        dest_h,
        tint,
        multicolor,
        mesh_core_elements::ObjectFit::Fill,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn draw_icon_from_path_in_session_with_fit(
    session: &mut PixelCanvasSession<'_>,
    path: &Path,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    multicolor: bool,
    object_fit: mesh_core_elements::ObjectFit,
) {
    session.with_canvas(|canvas| {
        draw_file_icon_on_canvas_with_fit(
            canvas, path, dest_x, dest_y, dest_w, dest_h, tint, multicolor, object_fit,
        );
    });
}

/// Session-aware variant of [`draw_named_icon`]. File-backed and icon-font
/// glyph targets both route through the active canvas.
pub fn draw_named_icon_in_session(
    session: &mut PixelCanvasSession<'_>,
    name: &str,
    size: u32,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    axes: GlyphAxes,
) {
    #[cfg(test)]
    {
        let resolution = resolve_icon_result(name, size);
        draw_icon_resolution_with_axes_in_session(
            session, resolution, dest_x, dest_y, dest_w, dest_h, tint, axes,
        );
    }
    #[cfg(not(test))]
    draw_named_icon_keeping_last_paint(
        session, "", name, size, dest_x, dest_y, dest_w, dest_h, tint, axes,
    );
}

/// Paint a single named icon using the owner's active resource chain.
/// A cold or missing resource leaves the caller free to omit its preview.
pub fn rasterize_semantic_icon(
    module_id: &str,
    name: &str,
    size: u32,
    [r, g, b, a]: [u8; 4],
) -> Option<super::PixelBuffer> {
    #[cfg(not(test))]
    let resolution = resolve_icon_for_render(module_id, name, size)?;
    #[cfg(test)]
    let resolution = mesh_core_icon::resolve_icon_for_module(module_id, name, size);
    if !matches!(resolution, IconResolution::Found { .. }) {
        return None;
    }
    let mut buffer = super::PixelBuffer::try_new(size, size)?;
    let painted = draw_icon_resolution_with_axes_in_session(
        &mut PixelCanvasSession::new(&mut buffer),
        resolution,
        0,
        0,
        size as i32,
        size as i32,
        Color { r, g, b, a },
        GlyphAxes::default(),
    );
    painted.then_some(buffer)
}

pub fn draw_named_icon_for_module_in_session(
    session: &mut PixelCanvasSession<'_>,
    module_id: &str,
    name: &str,
    size: u32,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    axes: GlyphAxes,
) {
    #[cfg(test)]
    {
        let resolution = mesh_core_icon::resolve_icon_for_module(module_id, name, size);
        draw_icon_resolution_with_axes_in_session(
            session, resolution, dest_x, dest_y, dest_w, dest_h, tint, axes,
        );
    }
    #[cfg(not(test))]
    draw_named_icon_keeping_last_paint(
        session, module_id, name, size, dest_x, dest_y, dest_w, dest_h, tint, axes,
    );
}

fn draw_icon_resolution_with_axes_in_session(
    session: &mut PixelCanvasSession<'_>,
    resolution: IconResolution,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    axes: GlyphAxes,
) -> bool {
    match resolution {
        IconResolution::Found {
            target: ResolvedTarget::File(path),
            multicolor,
            ..
        } => {
            session
                .with_canvas(|canvas| {
                    draw_file_icon_on_canvas(
                        canvas, &path, dest_x, dest_y, dest_w, dest_h, tint, multicolor,
                    )
                })
                .unwrap_or(true)
        }
        IconResolution::Found {
            target:
                ResolvedTarget::Glyph {
                    font_path,
                    font_bytes,
                    font_fingerprint,
                    codepoint,
                    supported_axes,
                },
            ..
        } => {
            let drew = session
                .with_canvas(|canvas| {
                    draw_font_glyph_on_canvas(
                        canvas,
                        &font_path,
                        font_bytes.as_ref(),
                        font_fingerprint,
                        codepoint,
                        supported_axes,
                        axes,
                        dest_x,
                        dest_y,
                        dest_w,
                        dest_h,
                        tint,
                    )
                })
                .unwrap_or(false);
            if !drew {
                session.with_canvas(|canvas| {
                    draw_missing_icon_fallback_on_canvas(
                        canvas, dest_x, dest_y, dest_w, dest_h, tint,
                    );
                });
            }
            true
        }
        IconResolution::Missing { .. } => {
            session.with_canvas(|canvas| {
                draw_missing_icon_fallback_on_canvas(canvas, dest_x, dest_y, dest_w, dest_h, tint);
            });
            true
        }
    }
}

/// Last resolution of each named icon that painted pixels. A resource
/// revision (a theme switch that changes the icon pack) invalidates every
/// resolution and raster, which are then prepared asynchronously; painting the
/// previous result meanwhile keeps icons from blanking out and popping back.
/// A worker holding the registry lock defers a resolution the same way. The
/// missing marker is repeated only within its revision, because the next one
/// may supply the icon.
#[cfg(not(test))]
type PaintedIcons = HashMap<(String, String, u32), (u64, IconResolution)>;

#[cfg(not(test))]
const PAINTED_ICON_CAPACITY: usize = 4096;

#[cfg(not(test))]
fn painted_icons() -> &'static Mutex<PaintedIcons> {
    static PAINTED: OnceLock<Mutex<PaintedIcons>> = OnceLock::new();
    PAINTED.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(not(test))]
fn draw_named_icon_keeping_last_paint(
    session: &mut PixelCanvasSession<'_>,
    module_id: &str,
    name: &str,
    size: u32,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    axes: GlyphAxes,
) {
    let revision = resource_revision();
    let key = (module_id.to_owned(), name.to_owned(), size);
    if let Some(resolution) = resolve_icon_for_render(module_id, name, size) {
        let found = matches!(resolution, IconResolution::Found { .. });
        let remember = painted_icons().lock().is_ok_and(|painted| {
            painted.get(&key).is_none_or(|(seen, previous)| {
                *seen != revision || matches!(previous, IconResolution::Found { .. }) != found
            })
        });
        let remembered = remember.then(|| resolution.clone());
        let painted = draw_icon_resolution_with_axes_in_session(
            session, resolution, dest_x, dest_y, dest_w, dest_h, tint, axes,
        );
        if painted {
            if let (Some(resolution), Ok(mut icons)) = (remembered, painted_icons().lock()) {
                if icons.len() >= PAINTED_ICON_CAPACITY {
                    icons.clear();
                }
                icons.insert(key, (revision, resolution));
            }
            return;
        }
    }
    let previous = painted_icons()
        .lock()
        .ok()
        .and_then(|icons| icons.get(&key).cloned())
        .filter(|(seen, resolution)| {
            *seen == revision || matches!(resolution, IconResolution::Found { .. })
        });
    if let Some((_, previous)) = previous {
        draw_icon_resolution_with_axes_in_session(
            session, previous, dest_x, dest_y, dest_w, dest_h, tint, axes,
        );
    }
}

#[cfg(test)]
fn draw_named_icon_with_registry(
    buffer: &mut PixelBuffer,
    registry: &mut mesh_core_icon::IconRegistry,
    name: &str,
    size: u32,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
) {
    draw_icon_resolution_with_axes(
        buffer,
        mesh_core_icon::resolve_icon_with_registry(registry, name, size),
        dest_x,
        dest_y,
        dest_w,
        dest_h,
        tint,
        GlyphAxes::default(),
    );
}

/// Draws a resolved icon. Lets the caller supply variable-font
/// axis values (parsed from CSS `--icon-*` custom properties). Axes are
/// silently ignored for file targets and for font targets whose pack
/// doesn't declare support for the requested axis.
#[cfg(test)]
pub fn draw_icon_resolution_with_axes(
    buffer: &mut PixelBuffer,
    resolution: IconResolution,
    dest_x: i32,
    dest_y: i32,
    dest_w: i32,
    dest_h: i32,
    tint: Color,
    axes: GlyphAxes,
) {
    match resolution {
        IconResolution::Found {
            target: ResolvedTarget::File(path),
            multicolor,
            ..
        } => draw_icon_from_path_with_options(
            buffer, &path, dest_x, dest_y, dest_w, dest_h, tint, multicolor,
        ),
        IconResolution::Found {
            target:
                ResolvedTarget::Glyph {
                    font_path,
                    font_bytes: _,
                    font_fingerprint: _,
                    codepoint,
                    supported_axes,
                },
            ..
        } => {
            let drew = draw_font_glyph(
                buffer,
                &font_path,
                codepoint,
                supported_axes,
                axes,
                dest_x,
                dest_y,
                dest_w,
                dest_h,
                tint,
            );
            if !drew {
                draw_missing_icon_fallback(buffer, dest_x, dest_y, dest_w, dest_h, tint);
            }
        }
        IconResolution::Missing { .. } => {
            draw_missing_icon_fallback(buffer, dest_x, dest_y, dest_w, dest_h, tint)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};
    use std::fs;
    use std::time::{Duration, Instant};
    #[cfg(unix)]
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    use crate::resource_state_test_lock as icon_test_lock;

    /// How long a test waits for a worker thread under a loaded parallel run.
    const WORKER_WAIT: Duration = Duration::from_secs(5);

    fn tint() -> Color {
        Color {
            r: 16,
            g: 120,
            b: 220,
            a: 255,
        }
    }

    fn pixel(buffer: &PixelBuffer, x: u32, y: u32) -> Color {
        let offset = (y * buffer.stride() + x * 4) as usize;
        Color {
            b: buffer.data()[offset],
            g: buffer.data()[offset + 1],
            r: buffer.data()[offset + 2],
            a: buffer.data()[offset + 3],
        }
    }

    fn non_transparent_pixels(buffer: &PixelBuffer) -> Vec<(u32, u32, Color)> {
        let mut pixels = Vec::new();
        for y in 0..buffer.height() {
            for x in 0..buffer.width() {
                let color = pixel(buffer, x, y);
                if color.a > 0 {
                    pixels.push((x, y, color));
                }
            }
        }
        pixels
    }

    fn clear_icon_caches() {
        if let Some(cache) = RASTER_CACHE.get() {
            cache.lock().unwrap().clear();
        }
        if let Some(cache) = IMAGE_CACHE.get() {
            cache.lock().unwrap().clear();
        }
        if let Some(cache) = SOURCE_IDENTITY_CACHE.get() {
            cache.lock().unwrap().clear();
        }
        if let Some(queue) = ICON_RASTER_QUEUE.get() {
            queue.lock().unwrap().ready.clear();
        }
        if let Some(queue) = IMAGE_DECODE_QUEUE.get() {
            queue.lock().unwrap().ready.clear();
        }
        ICON_RASTER_RESULTS_READY.store(false, Ordering::Release);
        IMAGE_DECODE_RESULTS_READY.store(false, Ordering::Release);
        FILE_FRESHNESS_STAT_PROBES.set(0);
        profiling::reset_raster_metrics();
    }

    #[test]
    fn a_missing_icon_is_rechecked_with_backoff_and_repaints_those_who_painted_it() {
        let lifetime = mesh_core_icon::NEGATIVE_LOOKUP_LIFETIME;
        let key = IconResolutionKey {
            resource_revision: 7,
            module_id: "@mesh/bar".into(),
            semantic_name: "installed-later".into(),
            size: 24,
        };
        let painter = super::super::ResourcePaintConsumer::with_pending_tracking();
        let bystander = super::super::ResourcePaintConsumer::default();
        let start = std::time::Instant::now();
        let mut missing = MissingIcons::default();
        missing.confirm(&key, start);
        {
            let _scope = painter.enter();
            assert!(!missing.painted(&key, start));
            assert!(!missing.painted(&key, start + lifetime / 2));
            assert!(missing.painted(&key, start + lifetime));
        }
        assert!(!missing.rechecking());
        missing.recheck_submitted(&key, start + lifetime);
        assert!(missing.rechecking());
        assert!(
            !missing.painted(&key, start + lifetime * 10),
            "one recheck runs at a time"
        );

        missing.confirm(&key, start + lifetime);
        assert!(!missing.rechecking());
        assert!(!missing.painted(&key, start + lifetime * 2));
        assert!(missing.painted(&key, start + lifetime * 3));
        let mut at = start + lifetime * 3;
        for _ in 0..16 {
            missing.recheck_submitted(&key, at);
            missing.confirm(&key, at);
            at += MISSING_ICON_MAX_RECHECK;
            assert!(missing.painted(&key, at), "the interval is capped");
        }
        missing.recheck_submitted(&key, at);
        missing.confirm(&key, at);
        assert!(!missing.painted(&key, at + MISSING_ICON_MAX_RECHECK / 2));
        assert!(!painter.is_ready(), "confirming a miss repaints nobody");
        assert_eq!(painter.pending_requests(), Some(0));

        missing.found(&key).notify();
        assert!(painter.take_ready());
        assert!(!bystander.is_ready());
        assert!(!missing.contains(&key));
    }

    #[test]
    fn missing_icons_are_bounded_and_dropped_with_their_revision() {
        let now = std::time::Instant::now();
        let key = |revision, index: usize| IconResolutionKey {
            resource_revision: revision,
            module_id: "@mesh/launcher".into(),
            semantic_name: format!("app-{index}"),
            size: 48,
        };
        let mut missing = MissingIcons::default();
        for index in 0..MISSING_ICON_CAPACITY * 3 {
            missing.confirm(&key(1, index), now);
            assert!(missing.0.len() <= MISSING_ICON_CAPACITY);
        }
        assert!(missing.contains(&key(1, MISSING_ICON_CAPACITY * 3 - 1)));
        missing.confirm(&key(2, 0), now);
        missing.retain_revision(2);
        assert_eq!(missing.0.len(), 1);
    }

    #[test]
    fn idle_release_keeps_only_images_something_else_still_holds() {
        if crate::isolate_resource_state_test(
            "surface::icon::tests::idle_release_keeps_only_images_something_else_still_holds",
        ) {
            return;
        }
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let shown = td.path().join("shown.png");
        let closed = td.path().join("closed.png");
        for path in [&shown, &closed] {
            ImageBuffer::from_pixel(4, 4, Rgba([10_u8, 20, 30, 255]))
                .save(path)
                .unwrap();
        }
        let held = get_or_load(&shown).unwrap();
        drop(get_or_load(&closed).unwrap());
        assert!(!image_is_unique(&held));

        assert_eq!(release_unreferenced_images(), 4 * 4 * 4);
        let mut cache = image_cache().lock().unwrap();
        assert!(cache.get(shown.as_path()).is_some());
        assert!(cache.get(closed.as_path()).is_none());
        drop(cache);
        drop(held);
        assert_eq!(release_unreferenced_images(), 4 * 4 * 4);
    }

    fn file_freshness_stat_probes() -> usize {
        FILE_FRESHNESS_STAT_PROBES.get()
    }

    fn write_test_svg(path: &Path) {
        fs::write(
            path,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect x="1" y="1" width="6" height="6" fill="black"/></svg>"#,
        )
        .unwrap();
    }

    #[test]
    fn icon_raster_worker_transfers_svg_variant_to_cache() {
        if crate::isolate_resource_state_test(
            "surface::icon::tests::icon_raster_worker_transfers_svg_variant_to_cache",
        ) {
            return;
        }
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let path = td.path().join("worker.svg");
        write_test_svg(&path);
        let key = raster_file_key(&path, 8, 8, tint(), false).unwrap();

        assert_eq!(
            schedule_icon_raster_job(
                key.clone(),
                RasterSource::File {
                    path: path.clone(),
                    kind: IconFileKind::Svg
                },
                8,
                8,
                tint(),
                false,
            ),
            Some(true)
        );

        let deadline = Instant::now() + WORKER_WAIT;
        while !poll_icon_raster_jobs() {
            assert!(
                Instant::now() < deadline,
                "worker did not publish the SVG variant"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(cached_variant(&key).is_some());
        assert!(!poll_icon_raster_jobs(), "duplicate raster completion");
        assert!(!icon_raster_jobs_pending());
    }

    #[test]
    fn image_decode_worker_transfers_bounded_image_off_the_paint_path() {
        if crate::isolate_resource_state_test(
            "surface::icon::tests::image_decode_worker_transfers_bounded_image_off_the_paint_path",
        ) {
            return;
        }
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let path = td.path().join("decoded.png");
        ImageBuffer::from_fn(2, 1, |x, _| {
            if x == 0 {
                Rgba([255_u8, 0, 0, 255])
            } else {
                Rgba([0, 255, 0, 255])
            }
        })
        .save(&path)
        .unwrap();
        let key = ImageDecodeKey {
            path: Arc::from(path.as_path()),
            freshness: resource_fingerprint(&path).unwrap(),
        };

        let first = super::super::ResourcePaintConsumer::default();
        let second = super::super::ResourcePaintConsumer::default();
        let unrelated = super::super::ResourcePaintConsumer::default();
        {
            let _scope = first.enter();
            assert_eq!(schedule_image_decode_job(key.clone()), Some(true));
        }
        {
            let _scope = second.enter();
            assert_eq!(schedule_image_decode_job(key.clone()), Some(false));
        }
        let deadline = Instant::now() + WORKER_WAIT;
        let image = loop {
            drain_image_decode_jobs();
            if let Some(image) = take_ready_image(&key) {
                break image;
            }
            assert!(Instant::now() < deadline, "worker did not decode the image");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert!(first.take_ready());
        assert!(second.take_ready());
        assert!(!unrelated.take_ready());
        assert_eq!((image.width(), image.height()), (2, 1));
        assert_eq!(
            &image.peek_pixels().unwrap().bytes().unwrap()[..4],
            &[255, 0, 0, 255]
        );
        assert!(poll_image_decode_jobs());
        assert!(!image_decode_jobs_pending());
    }

    /// The node that asked for a picture can be removed before it paints.
    #[test]
    fn a_decode_nobody_paints_does_not_block_later_resource_jobs() {
        if crate::isolate_resource_state_test(
            "surface::icon::tests::a_decode_nobody_paints_does_not_block_later_resource_jobs",
        ) {
            return;
        }
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let settle = |name: &str| {
            let path = td.path().join(name);
            ImageBuffer::from_pixel(4, 4, Rgba([10_u8, 20, 30, 255]))
                .save(&path)
                .unwrap();
            let key = ImageDecodeKey {
                path: Arc::from(path.as_path()),
                freshness: resource_fingerprint(&path).unwrap(),
            };
            assert_eq!(schedule_image_decode_job(key.clone()), Some(true), "{name}");
            let deadline = Instant::now() + WORKER_WAIT;
            while !poll_image_decode_jobs() {
                assert!(Instant::now() < deadline, "{name} was not decoded");
                std::thread::sleep(Duration::from_millis(1));
            }
            key
        };
        let abandoned = settle("abandoned.png");
        let wanted = settle("wanted.png");
        assert!(take_ready_image(&wanted).is_some());

        assert_eq!(image_decode_budget().used_bytes(), 0);
        release_unreferenced_images();
        assert!(take_ready_image(&abandoned).is_none());
    }

    #[test]
    fn magnified_bitmap_icons_rasterize_at_their_device_scale() {
        if crate::isolate_resource_state_test(
            "surface::icon::tests::magnified_bitmap_icons_rasterize_at_their_device_scale",
        ) {
            return;
        }
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let path = td.path().join("checker.png");
        ImageBuffer::from_fn(32, 32, |x, y| {
            let value = if (x + y) % 2 == 0 { 255u8 } else { 0 };
            Rgba([value, value, value, 255])
        })
        .save(&path)
        .unwrap();

        let mut buffer = PixelBuffer::new(32, 32);
        PixelCanvasSession::new(&mut buffer).with_canvas(|canvas| {
            canvas.scale((4.0, 4.0));
            assert_eq!(canvas_raster_scale(canvas), 4.0);
            draw_icon_from_path_with_options_on_canvas(canvas, &path, 0, 0, 8, 8, tint(), true);
        });

        let row = &buffer.data()[..32 * 4];
        let first = row[0] as i32;
        let second = row[4] as i32;
        assert!(
            (first - second).abs() > 200,
            "a 4x-magnified 8px icon must keep its 32px source detail: {first} vs {second}"
        );
    }

    #[test]
    fn a_picture_beyond_the_raster_limits_paints_stretched_instead_of_the_missing_marker() {
        if crate::isolate_resource_state_test(
            "surface::icon::tests::a_picture_beyond_the_raster_limits_paints_stretched_instead_of_the_missing_marker",
        ) {
            return;
        }
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let path = td.path().join("wallpaper.png");
        ImageBuffer::from_fn(64, 64, |x, _| {
            if x < 32 { Rgba([200u8, 0, 0, 255]) } else { Rgba([0u8, 0, 200, 255]) }
        })
        .save(&path)
        .unwrap();

        for (raster_w, raster_h) in [
            bounded_raster_size(2400.0, 1350.0),
            bounded_raster_size(2880.0, 1800.0),
            bounded_raster_size(40.0, 9000.0),
            bounded_raster_size(2048.0, 2048.0),
        ] {
            assert!(
                icon_dimensions(raster_w, raster_h).is_some(),
                "{raster_w}x{raster_h}"
            );
        }
        assert_eq!(bounded_raster_size(1920.0, 1080.0), (1920, 1080));
        let (raster_w, raster_h) = bounded_raster_size(2880.0, 1800.0);
        assert!(raster_w > 2000, "{raster_w}");
        assert!((raster_w as f32 / raster_h as f32 - 1.6).abs() < 0.01);

        // A 1200px box under `scale(2)`: a 2400px raster is over the limit.
        let (width, height) = (2400, 64);
        let mut buffer = PixelBuffer::new(width, height);
        PixelCanvasSession::new(&mut buffer).with_canvas(|canvas| {
            canvas.scale((2.0, 2.0));
            assert!(draw_file_icon_on_canvas(canvas, &path, 0, 0, 1200, 32, tint(), true));
        });
        for (x, red) in [(8, true), (900, true), (1500, false), (2390, false)] {
            let pixel = buffer.get_pixel(x, 32);
            let (lit, dark) = if red { (pixel.r, pixel.b) } else { (pixel.b, pixel.r) };
            assert!(lit > 190 && dark < 10 && pixel.g < 10, "x={x}: {pixel:?}");
        }
    }

    #[test]
    fn raster_scale_rounds_magnification_up_to_quarter_steps() {
        let mut buffer = PixelBuffer::new(4, 4);
        PixelCanvasSession::new(&mut buffer).with_canvas(|canvas| {
            assert_eq!(canvas_raster_scale(canvas), 1.0);
            canvas.scale((0.96, 0.96));
            assert_eq!(canvas_raster_scale(canvas), 1.0);
            canvas.reset_matrix();
            canvas.translate((5.0, -12.0));
            canvas.scale((1.22, 1.22));
            assert_eq!(canvas_raster_scale(canvas), 1.25);
            canvas.scale((2.0, 2.0));
            assert_eq!(canvas_raster_scale(canvas), 2.5);
        });
    }

    #[test]
    fn icon_raster_worker_revalidates_linked_images() {
        if crate::isolate_resource_state_test(
            "surface::icon::tests::icon_raster_worker_revalidates_linked_images",
        ) {
            return;
        }
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let image_path = td.path().join("linked.png");
        let svg_path = td.path().join("linked.svg");
        ImageBuffer::from_fn(2, 2, |_, _| Rgba([255u8, 0, 0, 255]))
            .save(&image_path)
            .unwrap();
        fs::write(
            &svg_path,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><image href="linked.png" width="8" height="8"/></svg>"#,
        )
        .unwrap();
        let key = raster_file_key(&svg_path, 8, 8, tint(), true).unwrap();

        assert_eq!(
            schedule_icon_raster_job(
                key.clone(),
                RasterSource::File {
                    path: svg_path.clone(),
                    kind: IconFileKind::Svg,
                },
                8,
                8,
                tint(),
                true,
            ),
            Some(true)
        );

        let deadline = Instant::now() + WORKER_WAIT;
        loop {
            drain_icon_raster_jobs();
            if cached_variant(&key).is_some() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "worker did not publish the external SVG variant"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        fs::remove_file(&image_path).unwrap();
        ImageBuffer::from_fn(2, 2, |_, _| Rgba([0u8, 0, 255, 255]))
            .save(&image_path)
            .unwrap();
        assert!(cached_variant(&key).is_none());

        assert_eq!(
            schedule_icon_raster_job(
                key.clone(),
                RasterSource::File {
                    path: svg_path.clone(),
                    kind: IconFileKind::Svg,
                },
                8,
                8,
                tint(),
                true,
            ),
            Some(true)
        );
        let variant = loop {
            drain_icon_raster_jobs();
            if let Some(variant) = cached_variant(&key) {
                break variant;
            }
            assert!(
                Instant::now() < deadline + WORKER_WAIT,
                "worker did not republish the linked SVG after invalidation"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        assert_eq!(
            variant.image.peek_pixels().unwrap().bytes().unwrap()[0..4],
            [255, 0, 0, 255]
        );
        assert!(poll_icon_raster_jobs());
        assert!(!icon_raster_jobs_pending());
    }

    #[test]
    fn svg_external_resource_references_reuse_raster_cache() {
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let image_path = td.path().join("linked.png");
        let svg_path = td.path().join("linked.svg");
        ImageBuffer::from_fn(2, 2, |_, _| Rgba([255u8, 0, 0, 255]))
            .save(&image_path)
            .unwrap();
        fs::write(
            &svg_path,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><image href="linked.png" width="8" height="8"/></svg>"#,
        )
        .unwrap();

        let mut buffer = PixelBuffer::new(16, 16);
        draw_icon_from_path_with_options(&mut buffer, &svg_path, 0, 0, 8, 8, tint(), true);
        draw_icon_from_path_with_options(&mut buffer, &svg_path, 0, 0, 8, 8, tint(), true);

        let metrics = profiling::raster_metrics();
        assert_eq!(metrics.raster_cache_hits, 1);
        assert_eq!(metrics.raster_cache_misses, 1);
        assert_eq!(metrics.raster_cache_bypasses, 0);
    }

    #[test]
    fn raster_file_key_checks_freshness_each_time() {
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let path = td.path().join("logo.png");
        ImageBuffer::from_fn(1, 1, |_, _| Rgba([255u8, 0, 0, 255]))
            .save(&path)
            .unwrap();

        let first_key = raster_file_key(&path, 8, 8, tint(), true).unwrap();
        let second_key = raster_file_key(&path, 8, 8, tint(), true).unwrap();

        assert_eq!(first_key, second_key);
        assert_eq!(file_freshness_stat_probes(), 2);
    }

    #[test]
    fn icon_file_kind_is_case_insensitive() {
        assert_eq!(
            icon_file_kind(Path::new("symbol.SvG")),
            Some(IconFileKind::Svg)
        );
        assert_eq!(
            icon_file_kind(Path::new("photo.JPEG")),
            Some(IconFileKind::Bitmap)
        );
        assert_eq!(icon_file_kind(Path::new("notes.txt")), None);
    }

    #[cfg(unix)]
    #[test]
    fn source_identity_preserves_distinct_non_utf8_paths() {
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let first = td
            .path()
            .join(OsString::from_vec(vec![b'i', 0xff, b'.', b'p', b'n', b'g']));
        let second = td
            .path()
            .join(OsString::from_vec(vec![b'i', 0xfe, b'.', b'p', b'n', b'g']));
        ImageBuffer::from_fn(1, 1, |_, _| Rgba([255u8, 0, 0, 255]))
            .save(&first)
            .unwrap();
        ImageBuffer::from_fn(1, 1, |_, _| Rgba([0u8, 255, 0, 255]))
            .save(&second)
            .unwrap();

        let first_key = raster_file_key(&first, 8, 8, tint(), true).unwrap();
        let second_key = raster_file_key(&second, 8, 8, tint(), true).unwrap();

        assert_ne!(first_key.source_identity, second_key.source_identity);
        assert_ne!(first_key, second_key);
    }

    #[test]
    fn svg_icon_rasterizes_and_tints() {
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let path = td.path().join("symbol.svg");
        write_test_svg(&path);

        let mut buffer = PixelBuffer::new(24, 24);
        draw_icon_from_path(&mut buffer, &path, 4, 3, 14, 12, tint());

        let pixels = non_transparent_pixels(&buffer);
        assert!(!pixels.is_empty());
        assert!(
            pixels
                .iter()
                .all(|(x, y, _)| *x >= 4 && *x < 18 && *y >= 3 && *y < 15)
        );
        assert!(pixels.iter().any(|(_, _, color)| {
            color.a == 255 && color.r == tint().r && color.g == tint().g && color.b == tint().b
        }));
    }

    #[test]
    fn file_rasters_survive_a_resource_revision() {
        if crate::isolate_resource_state_test(
            "surface::icon::tests::file_rasters_survive_a_resource_revision",
        ) {
            return;
        }
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let path = td.path().join("symbol.svg");
        write_test_svg(&path);
        let freshness = file_freshness(&path).unwrap();
        let before = raster_file_key_with_freshness(&path, 14, 12, tint(), false, freshness);
        mesh_core_resources::advance_resource_revision();
        let after = raster_file_key_with_freshness(&path, 14, 12, tint(), false, freshness);
        assert_eq!(before, after, "a revision must not change a file raster's key");
        assert!(after.is_current());
    }

    #[test]
    fn source_icons_paint_through_the_session_entry_point() {
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let path = td.path().join("symbol.svg");
        write_test_svg(&path);
        let mut buffer = PixelBuffer::new(24, 24);
        {
            let mut session = PixelCanvasSession::new(&mut buffer);
            draw_icon_from_path_in_session(&mut session, &path, 4, 3, 14, 12, tint(), true);
        }
        let pixels = non_transparent_pixels(&buffer);
        assert!(!pixels.is_empty(), "the icon must paint");
        assert!(
            pixels
                .iter()
                .all(|(x, y, _)| *x >= 4 && *x < 18 && *y >= 3 && *y < 15),
            "painted outside the destination: {:?}",
            pixels.iter().map(|(x, y, _)| (*x, *y)).take(8).collect::<Vec<_>>()
        );
    }

    #[test]
    fn jittering_icon_boxes_share_quantized_raster_sizes() {
        for width in [45.0, 46.0, 47.0, 48.0] {
            assert_eq!(quantized_raster_dimension(width), 48, "{width}");
        }
        assert_eq!(quantized_raster_dimension(48.2), 52);
        assert_eq!(quantized_raster_dimension(49.0), 52);
        assert_eq!(quantized_raster_dimension(0.0), 4);
        assert_eq!(quantized_raster_dimension(60.0), 60);
    }

    #[test]
    fn a_painted_raster_is_kept_for_other_sizes_of_the_same_file() {
        let path = Path::new("/nonexistent/painted-raster-test.svg");
        assert!(last_painted_raster(path).is_none());
        let variant =
            variant_from_rgba(2, 2, &[255; 16], tint(), true, AlphaType::Unpremul).unwrap();
        remember_painted_raster(path, &variant);
        let kept = last_painted_raster(path).expect("a painted raster is remembered");
        assert_eq!(kept.image.unique_id(), variant.image.unique_id());
    }

    #[test]
    fn monochrome_canvas_icons_share_one_raster_across_tints() {
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let path = td.path().join("symbol.svg");
        write_test_svg(&path);
        let red = Color { r: 220, g: 20, b: 40, a: 255 };
        let blue = Color { r: 10, g: 60, b: 230, a: 255 };

        let mut reference = PixelBuffer::new(24, 24);
        draw_icon_from_path(&mut reference, &path, 4, 3, 16, 12, red);

        let mut tinted = PixelBuffer::new(24, 24);
        PixelCanvasSession::new(&mut tinted).with_canvas(|canvas| {
            draw_icon_from_path_with_options_on_canvas(canvas, &path, 4, 3, 16, 12, red, false);
        });
        let entries = RASTER_CACHE.get().unwrap().lock().unwrap().len();
        let mut recolored = PixelBuffer::new(24, 24);
        PixelCanvasSession::new(&mut recolored).with_canvas(|canvas| {
            draw_icon_from_path_with_options_on_canvas(canvas, &path, 4, 3, 16, 12, blue, false);
        });

        assert_eq!(
            RASTER_CACHE.get().unwrap().lock().unwrap().len(),
            entries,
            "a second tint must reuse the cached raster"
        );
        let reds = non_transparent_pixels(&reference);
        let drawn = non_transparent_pixels(&tinted);
        assert_eq!(reds.len(), drawn.len());
        for ((x, y, expected), (_, _, actual)) in reds.iter().zip(&drawn) {
            assert_eq!((expected.r, expected.g, expected.b, expected.a), (actual.r, actual.g, actual.b, actual.a), "pixel {x},{y}");
        }
        assert!(
            non_transparent_pixels(&recolored)
                .iter()
                .any(|(_, _, c)| c.a == 255 && (c.r, c.g, c.b) == (blue.r, blue.g, blue.b))
        );
    }

    #[test]
    fn raster_icon_decodes_resizes_and_tints() {
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let path = td.path().join("symbol.png");
        let image = ImageBuffer::from_fn(2, 2, |_, _| Rgba([255u8, 0, 0, 255]));
        image.save(&path).unwrap();

        let mut buffer = PixelBuffer::new(16, 16);
        draw_icon_from_path(&mut buffer, &path, 2, 2, 9, 7, tint());

        let pixels = non_transparent_pixels(&buffer);
        assert!(!pixels.is_empty());
        assert!(pixels.iter().all(|(x, y, color)| {
            *x >= 2
                && *x < 11
                && *y >= 2
                && *y < 9
                && color.r == tint().r
                && color.g == tint().g
                && color.b == tint().b
        }));
    }

    #[test]
    fn multicolor_raster_preserves_source_colors() {
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let path = td.path().join("logo.png");
        let image = ImageBuffer::from_fn(2, 1, |x, _| {
            if x == 0 {
                Rgba([255u8, 0, 0, 255])
            } else {
                Rgba([0u8, 255, 0, 255])
            }
        });
        image.save(&path).unwrap();

        let mut buffer = PixelBuffer::new(8, 4);
        draw_icon_from_path_with_options(&mut buffer, &path, 0, 0, 2, 1, tint(), true);

        assert_eq!(pixel(&buffer, 0, 0).r, 255);
        assert_eq!(pixel(&buffer, 0, 0).g, 0);
        assert_eq!(pixel(&buffer, 1, 0).r, 0);
        assert_eq!(pixel(&buffer, 1, 0).g, 255);
    }

    #[test]
    #[ignore = "release live frame residency profile"]
    fn live_frame_residency_cost() {
        let owner = mesh_core_resources::frame::FrameOwner::default();
        let mut surface = skia_safe::surfaces::raster_n32_premul((640, 360)).unwrap();
        FRAME_SKIA_CACHE.with(|cache| cache.borrow_mut().clear());
        let start = std::time::Instant::now();
        for index in 0..64 {
            let frame = owner
                .publish("preview", 640, 360, vec![index; 640 * 360 * 4])
                .unwrap();
            assert!(draw_live_frame(surface.canvas(), &frame, 0, 0, 640, 360));
        }
        let elapsed = start.elapsed();
        FRAME_SKIA_CACHE.with(|cache| {
            eprintln!(
                "stream {} {:.3}",
                cache.borrow().bytes(),
                elapsed.as_secs_f64() * 1000.0
            );
        });
    }

    #[test]
    fn live_frame_cache_replaces_one_stream_without_retiring_another() {
        use mesh_core_resources::frame::{FrameOwner, latest_frame};
        let owner = FrameOwner::default();
        let a = owner.publish("a", 1, 1, vec![255; 4]).unwrap();
        let b = owner.publish("b", 1, 1, vec![0; 4]).unwrap();
        let image =
            |handle: &str| frame_image(handle, &latest_frame(handle, None).unwrap()).unwrap();
        let first = image(&a);
        let other = image(&b);
        assert_eq!(image(&a).unique_id(), first.unique_id());
        owner.publish("a", 2, 1, vec![128; 8]).unwrap();
        assert_ne!(image(&a).unique_id(), first.unique_id());
        assert_eq!(first.peek_pixels().unwrap().bytes().unwrap(), &[255; 4]);
        assert_eq!(image(&b).unique_id(), other.unique_id());
        FRAME_SKIA_CACHE.with(|cache| assert_eq!(cache.borrow().bytes(), 12));
        assert!(owner.close("a"));
        let mut surface = skia_safe::surfaces::raster_n32_premul((2, 1)).unwrap();
        assert!(!draw_live_frame(surface.canvas(), &a, 0, 0, 2, 1));
        FRAME_SKIA_CACHE.with(|cache| assert_eq!(cache.borrow().bytes(), 4));
    }

    #[test]
    fn live_frame_paint_uses_latest_pixels_and_invalidates_only_its_consumer() {
        use crate::ResourcePaintConsumer;
        use mesh_core_resources::frame::FrameOwner;
        let owner = FrameOwner::default();
        let handle = owner.publish("demo", 1, 1, vec![255, 0, 0, 255]).unwrap();
        let path = Path::new(handle.as_ref());
        let subscriber = ResourcePaintConsumer::with_pending_tracking();
        let unrelated = ResourcePaintConsumer::default();
        let paint = || {
            let mut buffer = PixelBuffer::new(4, 2);
            {
                let _scope = subscriber.enter();
                let mut session = PixelCanvasSession::new(&mut buffer);
                draw_icon_from_path_in_session(&mut session, path, 0, 0, 4, 2, tint(), true);
            }
            assert_eq!(pixel(&buffer, 0, 0).a, 0, "aspect ratio is preserved");
            pixel(&buffer, 1, 0)
        };
        assert_eq!(paint().r, 255);
        assert_eq!(subscriber.pending_requests(), Some(0));
        assert_eq!(
            owner.publish("demo", 1, 1, vec![0, 255, 0, 255]).unwrap(),
            handle
        );
        assert!(subscriber.take_ready());
        assert!(!unrelated.is_ready());
        owner.publish("demo", 1, 1, vec![0, 0, 255, 255]).unwrap();
        assert!(
            !subscriber.is_ready(),
            "updates coalesce until the next paint"
        );
        assert_eq!(paint().b, 255);
        assert!(owner.close("demo"));
        assert!(subscriber.take_ready());
        assert_eq!(paint().a, 0);
    }

    #[test]
    fn blob_sources_decode_raw_and_encoded_pixels_and_survive_release_in_the_cache() {
        use mesh_core_resources::blob::{BlobMeta, BlobOwner, MIME_ARGB32};
        let _guard = icon_test_lock();
        clear_icon_caches();
        let owner = BlobOwner::new();
        let format = BlobFormat::from_mime(
            MIME_ARGB32,
            BlobMeta {
                width: Some(2),
                height: Some(1),
                stride: None,
            },
        )
        .unwrap();
        // ARGB: opaque red, then opaque blue.
        let handle = owner
            .put(format, vec![255, 255, 0, 0, 255, 0, 0, 255])
            .unwrap();
        let path = Path::new(handle.as_ref());

        let mut buffer = PixelBuffer::new(4, 2);
        draw_icon_from_path_with_options(&mut buffer, path, 0, 0, 2, 1, tint(), true);
        assert_eq!((pixel(&buffer, 0, 0).r, pixel(&buffer, 0, 0).b), (255, 0));
        assert_eq!((pixel(&buffer, 1, 0).r, pixel(&buffer, 1, 0).b), (0, 255));

        drop(owner);
        let mut cached = PixelBuffer::new(4, 2);
        draw_icon_from_path_with_options(&mut cached, path, 0, 0, 2, 1, tint(), true);
        assert_eq!(pixel(&cached, 0, 0).r, 255, "rasterized variants outlive the blob");
        let mut resized = PixelBuffer::new(4, 4);
        draw_icon_from_path_with_options(&mut resized, path, 0, 0, 4, 2, tint(), true);
        assert!(
            non_transparent_pixels(&resized)
                .iter()
                .all(|(_, _, color)| *color != pixel(&buffer, 0, 0)),
            "a released blob has no new variants"
        );

        let owner = BlobOwner::new();
        let mut png = Vec::new();
        ImageBuffer::from_pixel(1, 1, Rgba([0u8, 200, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let handle = owner
            .put(BlobFormat::Encoded(EncodedImageFormat::Png), png)
            .unwrap();
        let mut buffer = PixelBuffer::new(2, 2);
        draw_icon_from_path_with_options(
            &mut buffer,
            Path::new(handle.as_ref()),
            0,
            0,
            1,
            1,
            tint(),
            true,
        );
        assert_eq!(pixel(&buffer, 0, 0).g, 200);
    }

    #[test]
    fn missing_icon_paints_builtin_fallback() {
        let _guard = icon_test_lock();
        clear_icon_caches();
        let mut buffer = PixelBuffer::new(30, 30);
        draw_missing_icon_fallback(&mut buffer, 6, 5, 18, 18, tint());

        let pixels = non_transparent_pixels(&buffer);
        assert!(!pixels.is_empty());
        assert!(
            pixels
                .iter()
                .all(|(x, y, _)| *x >= 6 && *x < 24 && *y >= 5 && *y < 23)
        );
    }

    #[test]
    fn svg_raster_variant_cache_reuses_unchanged_key() {
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let path = td.path().join("symbol.svg");
        write_test_svg(&path);

        let mut first = PixelBuffer::new(24, 24);
        draw_icon_from_path(&mut first, &path, 4, 4, 12, 12, tint());
        let first_metrics = profiling::raster_metrics();
        assert_eq!(first_metrics.raster_cache_misses, 1);
        assert_eq!(first_metrics.raster_cache_hits, 0);

        profiling::reset_raster_metrics();
        let mut second = PixelBuffer::new(24, 24);
        draw_icon_from_path(&mut second, &path, 4, 4, 12, 12, tint());
        let second_metrics = profiling::raster_metrics();
        assert_eq!(second_metrics.raster_cache_hits, 1);
        assert_eq!(second_metrics.raster_cache_misses, 0);
        assert_eq!(second_metrics.icon_image_raster_micros, 0);
    }

    #[test]
    fn raster_variant_cache_separates_tint_and_multicolor_keys() {
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let path = td.path().join("symbol.svg");
        write_test_svg(&path);

        let mut buffer = PixelBuffer::new(24, 24);
        draw_icon_from_path(&mut buffer, &path, 2, 2, 12, 12, tint());

        profiling::reset_raster_metrics();
        let alternate_tint = Color {
            r: 240,
            g: 40,
            b: 80,
            a: 255,
        };
        draw_icon_from_path(&mut buffer, &path, 2, 2, 12, 12, alternate_tint);
        let tint_metrics = profiling::raster_metrics();
        assert_eq!(tint_metrics.raster_cache_hits, 0);
        assert_eq!(tint_metrics.raster_cache_misses, 1);

        profiling::reset_raster_metrics();
        draw_icon_from_path_with_options(&mut buffer, &path, 2, 2, 12, 12, tint(), true);
        let multicolor_metrics = profiling::raster_metrics();
        assert_eq!(multicolor_metrics.raster_cache_hits, 0);
        assert_eq!(multicolor_metrics.raster_cache_misses, 1);
    }

    #[test]
    fn bitmap_raster_variant_cache_invalidates_when_file_freshness_changes() {
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let path = td.path().join("logo.png");
        let image = ImageBuffer::from_fn(2, 2, |_, _| Rgba([255u8, 0, 0, 255]));
        image.save(&path).unwrap();

        let mut buffer = PixelBuffer::new(24, 24);
        draw_icon_from_path_with_options(&mut buffer, &path, 2, 2, 12, 12, tint(), true);

        let replacement = ImageBuffer::from_fn(5, 4, |_, _| Rgba([0u8, 255, 0, 255]));
        replacement.save(&path).unwrap();

        profiling::reset_raster_metrics();
        draw_icon_from_path_with_options(&mut buffer, &path, 2, 2, 12, 12, tint(), true);
        let metrics = profiling::raster_metrics();
        assert_eq!(metrics.raster_cache_hits, 0);
        assert_eq!(metrics.raster_cache_misses, 1);
    }

    #[test]
    fn raster_variant_cache_reports_opaque_and_translucent_hits() {
        let _guard = icon_test_lock();
        clear_icon_caches();
        let td = tempfile::tempdir().unwrap();
        let opaque_path = td.path().join("opaque.png");
        let translucent_path = td.path().join("translucent.png");
        ImageBuffer::from_fn(2, 2, |_, _| Rgba([255u8, 0, 0, 255]))
            .save(&opaque_path)
            .unwrap();
        ImageBuffer::from_fn(2, 2, |x, _| {
            if x == 0 {
                Rgba([0u8, 255, 0, 255])
            } else {
                Rgba([0u8, 255, 0, 96])
            }
        })
        .save(&translucent_path)
        .unwrap();

        let mut buffer = PixelBuffer::new(24, 24);
        draw_icon_from_path(&mut buffer, &opaque_path, 0, 0, 10, 10, tint());
        draw_icon_from_path(&mut buffer, &translucent_path, 12, 0, 10, 10, tint());

        profiling::reset_raster_metrics();
        draw_icon_from_path(&mut buffer, &opaque_path, 0, 0, 10, 10, tint());
        draw_icon_from_path(&mut buffer, &translucent_path, 12, 0, 10, 10, tint());
        let metrics = profiling::raster_metrics();
        assert_eq!(metrics.raster_cache_hits, 2);
        assert_eq!(metrics.raster_cache_misses, 0);
        assert_eq!(metrics.raster_cache_opaque_hits, 1);
        assert_eq!(metrics.raster_cache_translucent_hits, 1);
    }

    #[test]
    fn missing_icon_fallback_uses_raster_variant_cache() {
        let _guard = icon_test_lock();
        clear_icon_caches();
        let mut buffer = PixelBuffer::new(24, 24);
        draw_missing_icon_fallback(&mut buffer, 2, 2, 16, 16, tint());

        profiling::reset_raster_metrics();
        draw_missing_icon_fallback(&mut buffer, 2, 2, 16, 16, tint());
        let metrics = profiling::raster_metrics();
        assert_eq!(metrics.raster_cache_hits, 1);
        assert_eq!(metrics.raster_cache_misses, 0);
    }

    #[test]
    fn draw_named_icon_uses_destination_box_for_missing_fallback() {
        let _guard = icon_test_lock();
        clear_icon_caches();
        let mut registry = mesh_core_icon::IconRegistry::empty();
        let mut buffer = PixelBuffer::new(40, 36);

        draw_named_icon_with_registry(
            &mut buffer,
            &mut registry,
            "missing-proof",
            18,
            4,
            3,
            30,
            28,
            tint(),
        );

        let pixels = non_transparent_pixels(&buffer);
        assert!(!pixels.is_empty());
        assert!(
            pixels
                .iter()
                .all(|(x, y, _)| *x >= 4 && *x < 34 && *y >= 3 && *y < 31)
        );
        assert!(pixels.iter().any(|(x, _, _)| *x >= 22));
    }

    #[test]
    fn fallback_budget_keeps_recent_rasters_and_replaces_old_sizes() {
        let mut cache = ByteLruCache::new(8, 32);
        let small = variant_from_rgba(2, 2, &[255; 16], tint(), true, AlphaType::Unpremul).unwrap();
        let large = variant_from_rgba(4, 2, &[255; 32], tint(), true, AlphaType::Unpremul).unwrap();
        let (a, b, c) = (Path::new("a"), Path::new("b"), Path::new("c"));
        for path in [a, b, a, c] {
            cache_painted_raster(&mut cache, path, &small);
        }
        assert!(cache.contains_key(a) && cache.contains_key(c));
        assert!(!cache.contains_key(b));
        cache_painted_raster(&mut cache, c, &large);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.bytes(), 32);
        assert_eq!(
            cache.get(c).unwrap().image.unique_id(),
            large.image.unique_id()
        );
    }

    #[test]
    #[ignore = "release fallback cache memory profile"]
    fn painted_raster_churn_cost() {
        let _guard = icon_test_lock();
        painted_rasters().lock().unwrap().clear();
        let pixels = vec![255; 1024 * 1024 * 4];
        let start = std::time::Instant::now();
        for index in 0..24 {
            let path = PathBuf::from(format!("fixture-{index}.png"));
            let variant =
                variant_from_rgba(1024, 1024, &pixels, tint(), true, AlphaType::Unpremul).unwrap();
            remember_painted_raster(&path, &variant);
            assert!(last_painted_raster(&path).is_some());
        }
        let elapsed = start.elapsed();
        let mut bytes = 0;
        for index in 0..24 {
            let path = PathBuf::from(format!("fixture-{index}.png"));
            if let Some(variant) = last_painted_raster(&path) {
                bytes += super::super::rgba_residency_bytes(&variant.image);
            }
        }
        eprintln!("churn {bytes} {:.3}", elapsed.as_secs_f64() * 1000.0);
        painted_rasters().lock().unwrap().clear();
    }

    #[test]
    fn raster_variant_keeps_coverage_and_shares_one_image_across_threads() {
        for (multicolor, source_alpha, alpha) in [
            (true, AlphaType::Premul, AlphaType::Premul),
            (true, AlphaType::Unpremul, AlphaType::Unpremul),
            (false, AlphaType::Premul, AlphaType::Unpremul),
        ] {
            let color = tint();
            let mut input = [12, 35, 70, 90, 1, 2, 3, 255];
            let variant = variant_from_rgba(2, 1, &input, color, multicolor, source_alpha).unwrap();
            let id = variant.image.unique_id();
            input.fill(0);
            let worker = variant.clone();
            std::thread::spawn(move || {
                assert_eq!(worker.image.unique_id(), id);
                assert_eq!(worker.image.alpha_type(), alpha);
                assert!(!worker.fully_opaque);
                let pixels = worker.image.peek_pixels().unwrap();
                let expected = if multicolor {
                    [70, 35, 12, 90]
                } else {
                    [color.b, color.g, color.r, 90]
                };
                assert_eq!(&pixels.bytes().unwrap()[..4], &expected);
            })
            .join()
            .unwrap();
        }
    }

    #[test]
    #[ignore = "release icon raster memory and paint profile"]
    fn raster_variant_paint_cost() {
        let input = image::RgbaImage::from_fn(192, 192, |x, y| {
            image::Rgba([x as u8, y as u8, (x ^ y) as u8, (x + y) as u8])
        });
        let mut surface = skia_safe::surfaces::raster_n32_premul((192, 192)).unwrap();
        let start = std::time::Instant::now();
        let variants: Vec<_> = (0..48)
            .map(|index| scaled_rgba_variant(&input, 192, 192, tint(), index % 2 == 0).unwrap())
            .collect();
        let built = start.elapsed();
        let mut paint = || {
            for variant in &variants {
                blit_variant_on_canvas(surface.canvas(), variant, 0, 0);
            }
        };
        paint();
        let cold = start.elapsed();
        for _ in 0..10 {
            paint();
        }
        let warm = start.elapsed() - cold;
        eprintln!(
            "icons {:.3} {:.3} {:.3}",
            built.as_secs_f64() * 1000.0,
            cold.as_secs_f64() * 1000.0,
            warm.as_secs_f64() * 100.0,
        );
        std::hint::black_box(variants);
    }

    #[test]
    fn raster_asset_preserves_rgb_and_translucent_channels() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["rgb.jpg", "rgb.png", "alpha.png"] {
            let path = temp.path().join(name);
            let image = image::RgbaImage::from_fn(37, 13, |x, y| {
                image::Rgba([(x * 7) as u8, (y * 19) as u8, (x ^ y) as u8, (x * 5) as u8])
            });
            if name == "alpha.png" {
                image.save(&path).unwrap();
            } else {
                image::DynamicImage::ImageRgba8(image)
                    .into_rgb8()
                    .save(&path)
                    .unwrap();
            }
            let expected = image::open(&path).unwrap().into_rgba8();
            let actual = decode_raster_image(&path).unwrap();
            assert_eq!(actual.alpha_type(), skia_safe::AlphaType::Unpremul);
            assert_eq!(actual.color_type(), skia_safe::ColorType::RGBA8888);
            assert_eq!(actual.dimensions(), (37, 13).into());
            let pixels = actual.peek_pixels().unwrap();
            for (row, reference) in pixels
                .bytes()
                .unwrap()
                .chunks(pixels.row_bytes())
                .zip(expected.as_raw().chunks_exact(37 * 4))
            {
                assert_eq!(&row[..37 * 4], reference);
            }
        }
    }

    #[test]
    #[ignore = "release raster decode profile"]
    fn rgb_asset_decode_cost() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("asset.jpg");
        image::RgbImage::from_fn(3840, 2160, |x, y| {
            image::Rgb([(x / 16) as u8, (y / 9) as u8, ((x ^ y) / 16) as u8])
        })
        .save(&path)
        .unwrap();
        for _ in 0..6 {
            let start = std::time::Instant::now();
            let image = decode_raster_image(&path).unwrap();
            let elapsed = start.elapsed();
            assert_eq!(image.dimensions(), (3840, 2160).into());
            eprintln!("asset {:.3}", elapsed.as_secs_f64() * 1000.0);
        }
    }

    #[test]
    fn icon_raster_dimensions_reject_overflow_and_oversized_assets() {
        assert_eq!(icon_dimensions(0, 0), Some((1, 1)));
        assert!(icon_dimensions((MAX_ICON_DIMENSION + 1) as i32, 16).is_none());
        assert!(icon_raster_bytes(u32::MAX, 1).is_none());
        assert!(icon_raster_bytes(MAX_ICON_DIMENSION, MAX_ICON_DIMENSION).is_some());

        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.png");
        ImageBuffer::from_fn(1, 1, |_, _| Rgba([0_u8, 0, 0, 255]))
            .save(&source)
            .unwrap();
        assert!(decode_raster_image(&source).is_some());
    }

    #[test]
    fn svg_sources_are_bounded_regular_files() {
        let temp = tempfile::tempdir().unwrap();
        let svg = |padding: usize| {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><!--{}--><rect width="8" height="8"/></svg>"#,
                " ".repeat(padding)
            )
        };
        let small = temp.path().join("small.svg");
        std::fs::write(&small, svg(64)).unwrap();
        let raster = |path: &Path| raster_file_variant(path, IconFileKind::Svg, 8, 8, tint(), false);
        assert!(raster(&small).is_some());

        let huge = temp.path().join("huge.svg");
        std::fs::write(&huge, svg(MAX_SVG_SOURCE_BYTES)).unwrap();
        assert!(raster(&huge).is_none(), "an oversized SVG is not parsed");

        let endless = temp.path().join("endless.svg");
        std::os::unix::fs::symlink("/dev/zero", &endless).unwrap();
        assert!(read_svg_source(&endless).unwrap_err().contains("regular file"));
    }

    #[test]
    fn unsupported_image_formats_name_the_format_and_are_reported_once() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("scan.tiff");
        std::fs::write(&source, b"II*\0\x08\0\0\0").unwrap();
        let reader = image::io::Reader::open(&source).unwrap();
        let reason = RasterSourceFile::from_reader(reader).err().unwrap();
        assert!(reason.contains("Tiff"), "{reason}");
        assert!(decode_raster_image(&source).is_none());
        assert!(!first_decode_failure(&source));
    }
}
