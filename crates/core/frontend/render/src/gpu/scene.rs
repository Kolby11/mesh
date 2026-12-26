//! GPU state and exported buffers owned exclusively by the scene worker.

use super::{DmabufPlane, DmabufPlanes, DmabufTarget, GpuContext, GpuTarget};
use crate::DamageRect;
use crate::prepared_scene::PreparedScene;
use crate::scene_thread::{SceneFrame, SceneRenderer, SceneSurface};
use mesh_core_elements::lru::ByteLruCache;
use std::collections::{BTreeMap, HashSet};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

const MAX_SLOTS: usize = 3;
const AVAILABLE: u8 = 0;
const OUTPUT_OWNED: u8 = 1;
const COMPOSITOR_OWNED: u8 = 2;
const RETIRED: u8 = 3;

/// Process-unique identities for exported targets, so a consumer can keep one
/// protocol buffer per target across frames.
static NEXT_TARGET_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

struct Slot {
    id: u64,
    target: DmabufTarget,
    leased: Arc<AtomicU8>,
    pending: Vec<DamageRect>,
    _reservation: mesh_core_resources::ResourceByteReservation,
}

struct SurfaceState {
    retained: GpuTarget,
    /// The extent last drawn, which may be smaller than `retained`.
    rendered: (u32, u32),
    slots: Vec<Slot>,
    reservation: mesh_core_resources::ResourceByteReservation,
}

/// Only descriptors and a release flag cross the thread boundary. Releasing
/// an output never calls GL, even after renderer shutdown or surface removal.
pub struct GpuSceneOutput {
    pub planes: DmabufPlanes,
    /// The allocated buffer extent. With size classes it can exceed the
    /// rendered extent; the consumer crops to `rendered_width` ×
    /// `rendered_height`.
    pub width: u32,
    pub height: u32,
    pub rendered_width: u32,
    pub rendered_height: u32,
    pub damage: Vec<DamageRect>,
    /// Identifies the exported target. Equal ids name the same dmabuf storage
    /// and planes, so an import made for one output serves the next.
    pub target: u64,
    leased: Arc<AtomicU8>,
}

#[derive(Clone)]
pub struct GpuBufferRelease(Arc<AtomicU8>);
impl GpuBufferRelease {
    /// Destroyed protocol objects cannot produce a future release event. Retire
    /// their texture instead of making compositor-held storage writable again.
    pub fn retire(self) {
        self.0.store(RETIRED, Ordering::Release);
    }

    pub fn release(self) {
        let _ = self.0.compare_exchange(
            COMPOSITOR_OWNED,
            AVAILABLE,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}
impl GpuSceneOutput {
    pub fn attached(&self) -> GpuBufferRelease {
        let _ = self.leased.compare_exchange(
            OUTPUT_OWNED,
            COMPOSITOR_OWNED,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        GpuBufferRelease(Arc::clone(&self.leased))
    }
}

impl Drop for GpuSceneOutput {
    fn drop(&mut self) {
        let _ = self.leased.compare_exchange(
            OUTPUT_OWNED,
            AVAILABLE,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}

#[derive(Debug)]
pub enum GpuSceneError {
    Gpu(super::GpuError),
    Descriptor(std::io::Error),
    BuffersBusy,
    ResourceBudget,
    /// Raised by [`GpuSceneRenderer::inject_fault`]; never by a real device.
    Injected,
}

/// A fault planted in the worker to exercise recovery without a broken
/// device. `render` counts from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectedFault {
    /// Sleep this long before the render.
    Stall {
        render: u64,
        duration: std::time::Duration,
    },
    /// Fail the render with [`GpuSceneError::Injected`].
    Error { render: u64 },
}

impl InjectedFault {
    /// Parse `stall:<render>:<milliseconds>` or `error:<render>`.
    pub fn parse(spec: &str) -> Option<Self> {
        let mut parts = spec.split(':');
        let fault = match (parts.next()?, parts.next()?.parse().ok()?, parts.next()) {
            ("stall", render, Some(milliseconds)) => Self::Stall {
                render,
                duration: std::time::Duration::from_millis(milliseconds.parse().ok()?),
            },
            ("error", render, None) => Self::Error { render },
            _ => return None,
        };
        parts.next().is_none().then_some(fault)
    }
}

impl std::fmt::Display for GpuSceneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gpu(error) => error.fmt(f),
            Self::Descriptor(error) => error.fmt(f),
            Self::BuffersBusy => f.write_str("all scene buffers are leased"),
            Self::ResourceBudget => f.write_str("GPU scene byte budget exhausted"),
            Self::Injected => f.write_str("injected GPU fault"),
        }
    }
}

// Raster identities keep Ganesh's upload keys live. The cache allowance is
// additional to retained targets, so large surfaces cannot evict all assets.
struct ImageResidency {
    revision: u64,
    images: mesh_core_elements::lru::ByteLruCache<u32, skia_safe::Image>,
    /// The images each surface's latest scene drew, so a removed surface's
    /// uploads leave residency with it instead of waiting for byte pressure.
    owners: std::collections::HashMap<SceneSurface, HashSet<u32>>,
    admissions: usize,
}

const MIB: usize = 1024 * 1024;
const IMAGE_RESIDENCY_BYTES: usize = 96 * MIB;

#[derive(Debug, PartialEq, Eq)]
struct GpuBudget {
    targets: usize,
    residency: usize,
}

impl GpuBudget {
    fn from_mib(value: Option<&str>) -> Self {
        let total = match value {
            None => 608,
            Some(value) => match value.parse::<usize>() {
                Ok(mib @ 64..=2048) => mib,
                _ => {
                    tracing::warn!("ignoring MESH_GPU_BUDGET_MIB: expected 64 through 2048");
                    608
                }
            },
        };
        let residency = total * (IMAGE_RESIDENCY_BYTES / MIB) / 608;
        Self {
            targets: (total - residency) * MIB,
            residency: residency * MIB,
        }
    }
}

impl ImageResidency {
    fn new(bytes: usize) -> Self {
        Self {
            revision: 0,
            images: mesh_core_elements::lru::ByteLruCache::new(2048, bytes),
            owners: std::collections::HashMap::new(),
            admissions: 0,
        }
    }

    fn prepare(&mut self, surface: SceneSurface, revision: u64, images: &[skia_safe::Image]) {
        // Queued pictures own their inputs. Replaying a late frame must not
        // evict the new profile's uploads or re-pin retired wallpaper rasters.
        if revision < self.revision {
            return;
        }
        if revision != self.revision {
            self.images.clear();
            self.owners.clear();
            self.revision = revision;
        }
        let current = images.iter().map(skia_safe::Image::unique_id).collect();
        if let Some(previous) = self.owners.insert(surface, current) {
            self.discard_unowned(previous);
        }
        for image in images {
            if self.images.get(&image.unique_id()).is_some() {
                continue;
            }
            let bytes = crate::surface::rgba_residency_bytes(image);
            if self.images.insert(image.unique_id(), image.clone(), bytes) {
                self.admissions += 1;
            }
        }
    }

    /// Drop the uploads only `surface` drew; images another surface still
    /// shows stay resident.
    fn release(&mut self, surface: SceneSurface) {
        let Some(released) = self.owners.remove(&surface) else {
            return;
        };
        self.discard_unowned(released);
    }

    fn discard_unowned(&mut self, released: HashSet<u32>) {
        for id in released {
            if !self.owners.values().any(|ids| ids.contains(&id)) {
                self.images.remove(&id);
            }
        }
    }
}

pub struct GpuSceneRenderer {
    surfaces: BTreeMap<SceneSurface, SurfaceState>,
    idle_targets: ByteLruCache<(u32, u32), SurfaceState>,
    residency: ImageResidency,
    pub(super) context: GpuContext,
    budget: mesh_core_resources::ResourceByteBudget,
    size_classes: bool,
    injected_fault: Option<InjectedFault>,
    renders: u64,
    #[cfg(test)]
    rasterizations: usize,
}

/// Allocation granularity in physical pixels. A drag-resize reallocates the
/// retained target, the dmabuf ring and the compositor imports once per class
/// rather than once per pixel step.
const SIZE_CLASS: u32 = 64;

fn size_class(extent: u32) -> u32 {
    extent.div_ceil(SIZE_CLASS).saturating_mul(SIZE_CLASS)
}

// Keep each replay under one rectangular scissor. A complex GPU clip can
// blend translucent backgrounds again in the gaps between moving controls.
// Batch nearby rectangles while keeping distant updates local.
fn replay_damage(mut damage: Vec<DamageRect>) -> Vec<DamageRect> {
    if damage.len() > 1 {
        let bounds = damage.iter().copied().reduce(DamageRect::union).unwrap();
        let area: u64 = damage.iter().map(|rect| rect.area()).sum();
        if bounds.area() <= area.saturating_mul(2) {
            damage.clear();
            damage.push(bounds);
        }
    }
    damage
}

impl GpuSceneRenderer {
    /// Construct on the worker on the compositor's device. Probe descriptors
    /// before enabling this renderer; unsupported export falls back to SHM.
    ///
    /// `size_classes` rounds allocations up to [`SIZE_CLASS`]; enable it only
    /// when the consumer can crop the buffer to the rendered extent.
    pub fn new(device: u64, size_classes: bool) -> Result<Self, GpuSceneError> {
        let context = GpuContext::on_drm_device(device).map_err(GpuSceneError::Gpu)?;
        let limits = GpuBudget::from_mib(std::env::var("MESH_GPU_BUDGET_MIB").ok().as_deref());
        Ok(Self {
            surfaces: BTreeMap::new(),
            idle_targets: ByteLruCache::new(4, limits.targets / 16),
            residency: ImageResidency::new(limits.residency),
            context,
            budget: mesh_core_resources::ResourceByteBudget::new(limits.targets),
            size_classes,
            injected_fault: None,
            renders: 0,
            #[cfg(test)]
            rasterizations: 0,
        })
    }

    /// Plant one fault for recovery tests; see [`InjectedFault`].
    pub fn inject_fault(&mut self, fault: InjectedFault) {
        self.injected_fault = Some(fault);
    }

    #[cfg(test)]
    pub(crate) fn finish(&mut self) {
        self.context.finish();
    }

    #[cfg(test)]
    pub(crate) fn read_back(
        &mut self,
        surface: SceneSurface,
        output: &GpuSceneOutput,
    ) -> Result<crate::PixelBuffer, GpuSceneError> {
        let slot = self
            .surfaces
            .get_mut(&surface)
            .unwrap()
            .slots
            .iter_mut()
            .find(|slot| Arc::ptr_eq(&slot.leased, &output.leased))
            .unwrap();
        let mut pixels = crate::PixelBuffer::new(output.width, output.height);
        let stride = pixels.stride() as usize;
        if slot.target.surface.read_pixels(
            &super::target_info(output.width, output.height),
            pixels.data_mut(),
            stride,
            (0, 0),
        ) {
            Ok(pixels)
        } else {
            Err(GpuSceneError::Gpu(super::GpuError::Readback))
        }
    }

    #[cfg(test)]
    pub(crate) fn residency_admissions(&self) -> usize {
        self.residency.admissions
    }

    #[cfg(test)]
    pub(crate) fn disable_residency(&mut self) {
        self.residency = ImageResidency::new(0);
    }

    pub fn probe(&mut self) -> Result<DmabufPlanes, GpuSceneError> {
        let target = self
            .context
            .dmabuf_target(1, 1)
            .map_err(GpuSceneError::Gpu)?;
        clone_planes(target.planes())
    }
}

/// Skia scratch resources untouched this long are returned to the driver.
const UNUSED_RESOURCE_TTL: std::time::Duration = std::time::Duration::from_secs(10);

fn clone_planes(planes: &DmabufPlanes) -> Result<DmabufPlanes, GpuSceneError> {
    Ok(DmabufPlanes {
        fourcc: planes.fourcc,
        modifier: planes.modifier,
        planes: planes
            .planes
            .iter()
            .map(|plane| {
                Ok(DmabufPlane {
                    fd: plane.fd.try_clone().map_err(GpuSceneError::Descriptor)?,
                    offset: plane.offset,
                    stride: plane.stride,
                })
            })
            .collect::<Result<_, GpuSceneError>>()?,
    })
}

fn reserve_target(
    budget: &mesh_core_resources::ResourceByteBudget,
    idle: &mut ByteLruCache<(u32, u32), SurfaceState>,
    bytes: usize,
) -> Result<mesh_core_resources::ResourceByteReservation, GpuSceneError> {
    if bytes > budget.max_bytes() {
        return Err(GpuSceneError::ResourceBudget);
    }
    budget
        .try_reserve(bytes)
        .or_else(|| {
            idle.clear();
            budget.try_reserve(bytes)
        })
        .ok_or(GpuSceneError::ResourceBudget)
}

impl SceneRenderer for GpuSceneRenderer {
    type Resources = PreparedScene;
    type Output = GpuSceneOutput;
    type Error = GpuSceneError;

    fn render(
        &mut self,
        frame: &SceneFrame<PreparedScene>,
    ) -> Result<GpuSceneOutput, GpuSceneError> {
        self.renders += 1;
        match self.injected_fault {
            Some(InjectedFault::Stall { render, duration }) if render == self.renders => {
                std::thread::sleep(duration);
            }
            Some(InjectedFault::Error { render }) if render == self.renders => {
                return Err(GpuSceneError::Injected);
            }
            _ => {}
        }
        let snapshot = frame.snapshot();
        self.residency.prepare(
            snapshot.surface(),
            snapshot.plan().inputs.resource_revision,
            &snapshot.resources().images,
        );
        let scale = snapshot.scale();
        let size = snapshot.resources().size();
        let allocation = if self.size_classes {
            (size_class(size.0), size_class(size.1))
        } else {
            size
        };
        let reallocated = self.surfaces.get(&snapshot.surface()).is_none_or(|state| {
            (state.retained.width(), state.retained.height()) != allocation
        });
        let redrawn = reallocated
            || self
                .surfaces
                .get(&snapshot.surface())
                .is_none_or(|state| state.rendered != size);
        let bytes = crate::surface::checked_pixel_bytes(allocation.0, allocation.1, 4)
            .ok_or(GpuSceneError::ResourceBudget)?;
        if reallocated {
            self.surfaces.remove(&snapshot.surface());
            let state = if let Some(mut idle) = self.idle_targets.remove(&allocation) {
                // Allocation padding is exported too. Clear it before a new surface
                // can sample the retained target or attach an old export buffer.
                idle.retained.canvas().clear(skia_safe::Color::TRANSPARENT);
                for slot in &mut idle.slots {
                    slot.target.canvas().clear(skia_safe::Color::TRANSPARENT);
                    slot.pending.clear();
                }
                idle
            } else {
                let reservation = reserve_target(&self.budget, &mut self.idle_targets, bytes)?;
                let retained = self
                    .context
                    .offscreen_target(allocation.0, allocation.1)
                    .map_err(GpuSceneError::Gpu)?;
                SurfaceState {
                    retained,
                    rendered: size,
                    slots: Vec::new(),
                    reservation,
                }
            };
            self.surfaces.insert(snapshot.surface(), state);
        }
        let state = self
            .surfaces
            .get_mut(&snapshot.surface())
            .expect("surface target allocated");
        let full = DamageRect {
            x: 0,
            y: 0,
            width: size.0,
            height: size.1,
        };
        state.rendered = size;
        let damage = if redrawn || frame.requires_full_replay() {
            vec![full]
        } else {
            crate::DeviceDamage::from_logical(
                &snapshot.plan().damage.logical,
                scale.factor(),
                size.0,
                size.1,
            )
            .rects()
            .to_vec()
        };
        let damage = replay_damage(damage);
        if self.residency.images.max_bytes() > 0 {
            self.context.skia.set_resource_cache_limit(
                self.budget
                    .used_bytes()
                    .saturating_add(self.residency.images.max_bytes()),
            );
        }
        #[cfg(test)]
        {
            self.rasterizations += 1;
        }
        let canvas = state.retained.canvas();
        for rect in &damage {
            canvas.save();
            canvas.clip_irect(
                skia_safe::IRect::from_xywh(
                    rect.x as i32,
                    rect.y as i32,
                    rect.width as i32,
                    rect.height as i32,
                ),
                skia_safe::ClipOp::Intersect,
            );
            snapshot.resources().draw(canvas);
            canvas.restore();
        }
        self.context
            .skia
            .perform_deferred_cleanup(UNUSED_RESOURCE_TTL, None);
        let slots = &mut state.slots;
        slots.retain(|slot| slot.leased.load(Ordering::Acquire) != RETIRED);
        for slot in slots.iter_mut() {
            slot.pending.extend_from_slice(&damage);
            if slot.pending.len() > 32 || damage.contains(&full) {
                slot.pending = vec![full];
            }
        }
        self.export(snapshot.surface())
    }

    fn retryable(error: &GpuSceneError) -> bool {
        matches!(error, GpuSceneError::BuffersBusy)
    }

    fn retry(
        &mut self,
        frame: &SceneFrame<PreparedScene>,
    ) -> Result<GpuSceneOutput, GpuSceneError> {
        self.export(frame.snapshot().surface())
    }

    fn remove_surface(&mut self, surface: SceneSurface) {
        self.residency.release(surface);
        if let Some(mut state) = self.surfaces.remove(&surface) {
            state
                .slots
                .retain(|slot| slot.leased.load(Ordering::Acquire) == AVAILABLE);
            let weight = state
                .reservation
                .bytes()
                .saturating_mul(1 + state.slots.len());
            let size = (state.retained.width(), state.retained.height());
            self.idle_targets.insert(size, state, weight);
        }
        if self.residency.images.max_bytes() > 0 {
            self.context.skia.set_resource_cache_limit(
                self.budget
                    .used_bytes()
                    .saturating_add(self.residency.images.max_bytes()),
            );
        }
    }
}

impl GpuSceneRenderer {
    fn export(&mut self, surface: SceneSurface) -> Result<GpuSceneOutput, GpuSceneError> {
        let state = self
            .surfaces
            .get_mut(&surface)
            .expect("retry retains its raster target");
        let size = (state.retained.width(), state.retained.height());
        let rendered = state.rendered;
        let full = DamageRect {
            x: 0,
            y: 0,
            width: rendered.0,
            height: rendered.1,
        };
        let bytes = crate::surface::checked_pixel_bytes(size.0, size.1, 4)
            .ok_or(GpuSceneError::ResourceBudget)?;
        let slots = &mut state.slots;
        slots.retain(|slot| slot.leased.load(Ordering::Acquire) != RETIRED);
        let index = if let Some(index) = slots
            .iter()
            .position(|slot| slot.leased.load(Ordering::Acquire) == AVAILABLE)
        {
            index
        } else {
            if slots.len() == MAX_SLOTS {
                return Err(GpuSceneError::BuffersBusy);
            }
            let reservation = reserve_target(&self.budget, &mut self.idle_targets, bytes)?;
            if self.residency.images.max_bytes() > 0 {
                self.context.skia.set_resource_cache_limit(
                    self.budget.used_bytes().saturating_add(self.residency.images.max_bytes()),
                );
            }
            slots.push(Slot {
                id: NEXT_TARGET_ID.fetch_add(1, Ordering::Relaxed),
                target: self
                    .context
                    .dmabuf_target(size.0, size.1)
                    .map_err(GpuSceneError::Gpu)?,
                leased: Arc::new(AtomicU8::new(AVAILABLE)),
                pending: vec![full],
                _reservation: reservation,
            });
            slots.len() - 1
        };
        let slot = &mut slots[index];
        let copied = std::mem::take(&mut slot.pending);
        slot.target.copy_from(&mut state.retained, &copied);
        self.context.submit_for(&slot.target);
        let planes = clone_planes(slot.target.planes())?;
        slot.leased = Arc::new(AtomicU8::new(OUTPUT_OWNED));
        Ok(GpuSceneOutput {
            planes,
            width: size.0,
            height: size.1,
            rendered_width: rendered.0,
            rendered_height: rendered.1,
            damage: copied,
            target: slot.id,
            leased: Arc::clone(&slot.leased),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prepared_scene::SceneCanvas;
    use crate::scene_thread::{SceneRenderThread, SceneResources};
    use crate::{FractionalScale, FramePaintPlan, PixelBuffer};
    use std::os::unix::fs::MetadataExt;
    use std::time::Duration;

    #[test]
    fn replay_groups_neighboring_tiles_but_preserves_sparse_damage() {
        let tile = DamageRect {
            x: 10,
            y: 12,
            width: 48,
            height: 48,
        };
        let neighbor = DamageRect { x: 74, ..tile };
        let distant = DamageRect { x: 900, ..tile };
        assert_eq!(replay_damage(vec![tile, neighbor]), [tile.union(neighbor)]);
        assert_eq!(replay_damage(vec![tile, distant]), [tile, distant]);
        assert!(replay_damage(Vec::new()).is_empty());
    }

    fn raster_image(color: skia_safe::Color) -> skia_safe::Image {
        let mut surface = skia_safe::surfaces::raster_n32_premul((16, 16)).unwrap();
        surface.canvas().clear(color);
        surface.image_snapshot()
    }

    const SURFACE: SceneSurface = SceneSurface {
        id: 1,
        incarnation: 1,
    };

    #[test]
    fn injected_faults_parse_strictly() {
        assert_eq!(
            InjectedFault::parse("stall:3:2500"),
            Some(InjectedFault::Stall {
                render: 3,
                duration: std::time::Duration::from_millis(2500),
            })
        );
        assert_eq!(
            InjectedFault::parse("error:7"),
            Some(InjectedFault::Error { render: 7 })
        );
        for invalid in ["", "stall", "stall:3", "stall:3:x", "error:7:1", "stall:3:1:2", "hang:1"] {
            assert_eq!(InjectedFault::parse(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn gpu_budget_bounds_targets_and_uploads_together() {
        let default = GpuBudget::from_mib(None);
        assert_eq!(default.targets, 512 * MIB);
        assert_eq!(default.residency, IMAGE_RESIDENCY_BYTES);
        for invalid in ["", "63", "2049", "-1", "nan"] {
            assert_eq!(GpuBudget::from_mib(Some(invalid)), default);
        }
        for mib in [64, 128, 608, 2048] {
            let limits = GpuBudget::from_mib(Some(&mib.to_string()));
            assert_eq!(limits.targets + limits.residency, mib * MIB);
            assert!(limits.residency > 0);
        }
    }

    #[test]
    fn replaced_images_leave_residency_without_a_profile_change() {
        let mut residency = ImageResidency::new(64 * 1024);
        let shared = raster_image(skia_safe::Color::RED);
        let frame = raster_image(skia_safe::Color::BLUE);
        let other = SceneSurface { id: 2, incarnation: 1 };
        residency.prepare(SURFACE, 1, std::slice::from_ref(&shared));
        residency.prepare(other, 1, &[shared.clone(), frame.clone()]);
        residency.prepare(other, 1, &[]);
        assert!(residency.images.contains_key(&shared.unique_id()));
        assert!(!residency.images.contains_key(&frame.unique_id()));
    }

    #[test]
    fn removed_surfaces_release_only_their_own_uploads() {
        let mut residency = ImageResidency::new(64 * 1024);
        let shared = raster_image(skia_safe::Color::RED);
        let picker = raster_image(skia_safe::Color::BLUE);
        let other = SceneSurface {
            id: 2,
            incarnation: 1,
        };
        residency.prepare(SURFACE, 1, &[shared.clone()]);
        residency.prepare(other, 1, &[shared.clone(), picker.clone()]);
        residency.release(other);
        assert!(residency.images.contains_key(&shared.unique_id()));
        assert!(!residency.images.contains_key(&picker.unique_id()));
        residency.release(SURFACE);
        assert_eq!(residency.images.bytes(), 0);
    }

    #[test]
    fn retired_images_leave_residency_even_if_an_old_scene_replays() {
        let mut residency = ImageResidency::new(4096);
        let old = raster_image(skia_safe::Color::RED);
        let new = raster_image(skia_safe::Color::BLUE);
        residency.prepare(SURFACE, 7, std::slice::from_ref(&old));
        residency.prepare(SURFACE, 8, std::slice::from_ref(&new));
        residency.prepare(SURFACE, 7, std::slice::from_ref(&old));
        assert_eq!(residency.admissions, 2);
        assert!(residency.images.contains_key(&new.unique_id()));
        assert!(!residency.images.contains_key(&old.unique_id()));
        assert!(old.peek_pixels().is_some());
        residency.prepare(SURFACE, 9, &[]);
        assert_eq!(residency.images.bytes(), 0);
    }

    #[test]
    fn residency_preserves_identities_and_evicts_by_bytes() {
        let mut residency = ImageResidency::new(16 * 16 * 4);
        let red = raster_image(skia_safe::Color::RED);
        let blue = raster_image(skia_safe::Color::BLUE);
        residency.prepare(SURFACE, 1, &[red.clone()]);
        residency.prepare(SURFACE, 1, &[red.clone()]);
        assert_eq!(residency.admissions, 1);
        assert_eq!(
            residency.images.get(&red.unique_id()).unwrap().unique_id(),
            red.unique_id()
        );
        residency.prepare(SURFACE, 1, &[blue]);
        assert_eq!(residency.images.len(), 1);
        assert!(!residency.images.contains_key(&red.unique_id()));
        residency.prepare(SURFACE, 1, &[red]);
        assert_eq!(residency.admissions, 3);
        assert!(residency.images.bytes() <= residency.images.max_bytes());
        let mut disabled = ImageResidency::new(0);
        disabled.prepare(SURFACE, 1, &[raster_image(skia_safe::Color::RED)]);
        assert_eq!(disabled.admissions, 0);
    }

    #[test]
    #[ignore = "release GPU upload gate for a 56 MiB source with mipmaps"]
    fn large_mipmapped_image_keeps_its_gpu_upload() {
        let Some(mut context) = crate::gpu::tests::context_or_skip() else {
            return;
        };
        let mut surface = skia_safe::surfaces::raster_n32_premul((4096, 3584)).unwrap();
        surface.canvas().clear(skia_safe::Color::RED);
        let image = surface.image_snapshot().with_default_mipmaps().unwrap();
        drop(surface);
        let mut target = context.offscreen_target(64, 64).unwrap();
        for budget in [64 * 1024 * 1024, IMAGE_RESIDENCY_BYTES] {
            context.skia.set_resource_cache_limit(budget);
            let paint = |target: &mut super::super::GpuTarget| {
                target.canvas().draw_image_rect_with_sampling_options(
                    &image,
                    None,
                    skia_safe::Rect::from_wh(64.0, 64.0),
                    skia_safe::SamplingOptions::new(
                        skia_safe::FilterMode::Linear,
                        skia_safe::MipmapMode::Linear,
                    ),
                    &skia_safe::Paint::default(),
                );
            };
            paint(&mut target);
            context.finish();
            let start = std::time::Instant::now();
            let before = crate::gpu::upload_probe::count();
            for _ in 0..6 {
                paint(&mut target);
                context.finish();
            }
            let uploads = crate::gpu::upload_probe::count() - before;
            eprintln!(
                "{} budget {budget}, six warm draws: {uploads} GLES uploads, {:?}",
                context.renderer(),
                start.elapsed()
            );
            if budget == IMAGE_RESIDENCY_BYTES {
                assert_eq!(uploads, 0);
            }
            assert_eq!(
                &target.read_back(&mut context).unwrap().data()[..4],
                &[0, 0, 255, 255]
            );
        }
    }

    struct InspectRenderer(GpuSceneRenderer);
    impl SceneRenderer for InspectRenderer {
        type Resources = PreparedScene;
        type Output = (GpuSceneOutput, PixelBuffer);
        type Error = GpuSceneError;
        fn render(
            &mut self,
            frame: &SceneFrame<PreparedScene>,
        ) -> Result<Self::Output, Self::Error> {
            let before = self.0.rasterizations;
            let result = self.0.render(frame);
            assert_eq!(self.0.rasterizations - before, 1);
            let output = result?;
            let pixels = self.0.read_back(frame.snapshot().surface(), &output)?;
            Ok((output, pixels))
        }
        fn retryable(error: &GpuSceneError) -> bool {
            GpuSceneRenderer::retryable(error)
        }
        fn retry(
            &mut self,
            frame: &SceneFrame<PreparedScene>,
        ) -> Result<Self::Output, Self::Error> {
            let before = self.0.rasterizations;
            let output = self.0.retry(frame)?;
            assert_eq!(
                self.0.rasterizations, before,
                "export retry must not rasterize"
            );
            eprintln!(
                "scene_export_retry rasterizations={}",
                self.0.rasterizations - before
            );
            let pixels = self.0.read_back(frame.snapshot().surface(), &output)?;
            Ok((output, pixels))
        }
        fn remove_surface(&mut self, surface: SceneSurface) {
            self.0.remove_surface(surface);
        }
    }

    fn worker() -> Option<SceneRenderThread<InspectRenderer>> {
        worker_with(false)
    }

    fn worker_with(size_classes: bool) -> Option<SceneRenderThread<InspectRenderer>> {
        let result = SceneRenderThread::spawn(
            2,
            crate::gpu::test_egl::worker(move || {
                let nodes = std::fs::read_dir("/dev/dri").map_err(GpuSceneError::Descriptor)?;
                let mut error = GpuSceneError::Gpu(super::super::GpuError::DmabufExport);
                for node in nodes
                    .flatten()
                    .filter(|node| node.file_name().to_string_lossy().starts_with("renderD"))
                {
                    let device = node.metadata().map_err(GpuSceneError::Descriptor)?.rdev();
                    match GpuSceneRenderer::new(device, size_classes).and_then(|mut renderer| {
                        renderer.probe()?;
                        Ok(renderer)
                    }) {
                        Ok(renderer) => return Ok(InspectRenderer(renderer)),
                        Err(failed) => error = failed,
                    }
                }
                Err(error)
            }),
            || {},
        );
        match result {
            Ok(worker) => Some(worker),
            Err(error) if std::env::var_os("MESH_REQUIRE_GPU").is_none() => {
                eprintln!("skipping scene dmabuf test: {error:?}");
                None
            }
            Err(error) => panic!("GPU required: {error:?}"),
        }
    }

    fn record(
        canvas: &mut SceneCanvas,
        color: skia_safe::Color,
        patch: bool,
    ) -> crate::scene_thread::SceneSnapshot<PreparedScene> {
        let size = (canvas.width(), canvas.height());
        record_sized(canvas, color, patch, size)
    }

    fn record_sized(
        canvas: &mut SceneCanvas,
        color: skia_safe::Color,
        patch: bool,
        size: (u32, u32),
    ) -> crate::scene_thread::SceneSnapshot<PreparedScene> {
        let mut plan = FramePaintPlan::empty();
        plan.inputs.surface_size = Some(size);
        plan.inputs.resource_revision = 7;
        plan.damage.logical = vec![DamageRect {
            x: 4,
            y: 4,
            width: 8,
            height: 8,
        }]
        .into();
        canvas.begin(&plan);
        canvas.session().with_canvas(|canvas| {
            canvas.clear(skia_safe::Color::RED);
            if patch {
                canvas.draw_rect(
                    skia_safe::Rect::from_xywh(4., 4., 8., 8.),
                    skia_safe::Paint::default().set_color(color),
                );
            }
        });
        let snapshot = canvas.snapshot(FractionalScale::identity()).unwrap();
        assert_eq!(snapshot.resources().revision(), 7);
        snapshot
    }

    #[test]
    fn scene_worker_preserves_partial_damage_and_owns_compositor_leases() {
        let Some(worker) = worker() else {
            return;
        };
        let mut canvas = SceneCanvas::new(32, 24).unwrap();
        let key = canvas.surface;
        let mut held = Vec::new();
        let mut releases = Vec::new();
        for (index, color) in [
            skia_safe::Color::BLUE,
            skia_safe::Color::GREEN,
            skia_safe::Color::WHITE,
        ]
        .into_iter()
        .enumerate()
        {
            let commit = worker.submit(record(&mut canvas, color, true)).unwrap();
            let (output, pixels) = worker
                .wait_completed(key, Duration::from_secs(10))
                .unwrap()
                .output
                .unwrap();
            assert_eq!(pixels.get_pixel(1, 1).r, 255);
            let expected = match index {
                0 => mesh_core_elements::Color {
                    r: 0,
                    g: 0,
                    b: 255,
                    a: 255,
                },
                1 => mesh_core_elements::Color {
                    r: 0,
                    g: 255,
                    b: 0,
                    a: 255,
                },
                _ => mesh_core_elements::Color::WHITE,
            };
            assert_eq!(pixels.get_pixel(6, 6), expected);
            releases.push(output.attached());
            held.push(output);
            assert!(worker.acknowledge_presented(key, commit));
        }
        let commit = worker
            .submit(record(&mut canvas, skia_safe::Color::BLACK, true))
            .unwrap();
        assert!(matches!(
            worker
                .wait_completed(key, Duration::from_secs(10))
                .unwrap()
                .output,
            Err(GpuSceneError::BuffersBusy)
        ));
        let stale_release = releases.remove(0);
        stale_release.clone().release();
        assert!(worker.retry_failed(key, commit));
        let (output, pixels) = worker
            .wait_completed(key, Duration::from_secs(10))
            .unwrap()
            .output
            .unwrap();
        assert_eq!(pixels.get_pixel(6, 6), mesh_core_elements::Color::BLACK);
        assert!(!output.damage.contains(&DamageRect {
            x: 0,
            y: 0,
            width: 32,
            height: 24
        }));
        assert_eq!(pixels.get_pixel(1, 1).r, 255);
        assert_eq!(worker.metrics().submitted, 4);
        assert_eq!(worker.metrics().retried, 1);
        assert!(worker.acknowledge_presented(key, commit));
        releases.push(output.attached());
        stale_release.release();
        worker
            .submit(record(&mut canvas, skia_safe::Color::WHITE, true))
            .unwrap();
        assert!(matches!(
            worker
                .wait_completed(key, Duration::from_secs(10))
                .unwrap()
                .output,
            Err(GpuSceneError::BuffersBusy)
        ));
        releases.pop().unwrap().retire();
        let commit = worker
            .submit(record(&mut canvas, skia_safe::Color::WHITE, true))
            .unwrap();
        let (replacement, pixels) = worker
            .wait_completed(key, Duration::from_secs(10))
            .unwrap()
            .output
            .unwrap();
        assert_eq!(pixels.get_pixel(6, 6), mesh_core_elements::Color::WHITE);
        assert!(worker.acknowledge_presented(key, commit));
        worker.remove_surface(key);
        worker.shutdown().unwrap();
        drop(replacement);
        drop(output);
        drop(held);
        for release in releases {
            release.release();
        }
    }

    /// A resize that stays inside a 64 px class keeps the allocation, and the
    /// grown area is drawn rather than inherited from the stale margin.
    #[test]
    fn scene_worker_keeps_the_allocation_across_a_resize_within_a_class() {
        let Some(worker) = worker_with(true) else {
            return;
        };
        let mut small = SceneCanvas::new(32, 24).unwrap();
        let key = small.surface;
        let first = worker
            .submit(record(&mut small, skia_safe::Color::BLUE, true))
            .unwrap();
        let (first_output, first_pixels) = worker
            .wait_completed(key, Duration::from_secs(10))
            .unwrap()
            .output
            .unwrap();
        assert_eq!((first_output.width, first_output.height), (64, 64));
        assert_eq!(
            (first_output.rendered_width, first_output.rendered_height),
            (32, 24)
        );
        assert_eq!(
            first_pixels.get_pixel(6, 6),
            mesh_core_elements::Color {
                r: 0,
                g: 0,
                b: 255,
                a: 255
            }
        );
        assert!(worker.acknowledge_presented(key, first));
        let first_release = first_output.attached();

        let mut grown = SceneCanvas::new(40, 30).unwrap();
        grown.surface = key;
        let second = worker
            .submit(record(&mut grown, skia_safe::Color::GREEN, true))
            .unwrap();
        let (second_output, second_pixels) = worker
            .wait_completed(key, Duration::from_secs(10))
            .unwrap()
            .output
            .unwrap();
        assert_eq!((second_output.width, second_output.height), (64, 64));
        assert_eq!(
            (second_output.rendered_width, second_output.rendered_height),
            (40, 30)
        );
        assert_eq!(
            second_pixels.get_pixel(6, 6),
            mesh_core_elements::Color {
                r: 0,
                g: 255,
                b: 0,
                a: 255
            }
        );
        assert_eq!(second_pixels.get_pixel(36, 28).r, 255, "grown area is drawn");
        assert!(second_output.damage.contains(&DamageRect {
            x: 0,
            y: 0,
            width: 40,
            height: 30
        }));
        assert!(worker.acknowledge_presented(key, second));
        worker.remove_surface(key);
        worker.shutdown().unwrap();
        first_release.retire();
    }

    #[test]
    fn retired_buffer_cannot_be_reactivated_by_a_stale_release() {
        let state = Arc::new(AtomicU8::new(COMPOSITOR_OWNED));
        let release = GpuBufferRelease(state.clone());
        release.clone().retire();
        release.release();
        assert_eq!(state.load(Ordering::Acquire), RETIRED);
    }

    #[test]
    fn reopened_popup_reuses_only_released_targets_and_clears_the_allocation() {
        let Some(worker) = worker_with(true) else {
            return;
        };
        let mut old = SceneCanvas::new(56, 48).unwrap();
        let key = old.surface;
        let mut ids = Vec::new();
        let mut leases = Vec::new();
        for _ in 0..2 {
            let commit = worker
                .submit(record(&mut old, skia_safe::Color::BLUE, true))
                .unwrap();
            let (output, _) = worker
                .wait_completed(key, Duration::from_secs(10))
                .unwrap()
                .output
                .unwrap();
            ids.push(output.target);
            leases.push(output.attached());
            assert!(worker.acknowledge_presented(key, commit));
        }
        assert_ne!(ids[0], ids[1]);
        leases.pop().unwrap().release();
        worker.remove_surface(key);

        let mut new = SceneCanvas::new(24, 16).unwrap();
        let key = new.surface;
        let mut plan = FramePaintPlan::empty();
        plan.inputs.surface_size = Some((24, 16));
        new.begin(&plan);
        new.session().with_canvas(|canvas| {
            canvas.draw_rect(
                skia_safe::Rect::from_xywh(4.0, 4.0, 2.0, 2.0),
                skia_safe::Paint::default().set_color(skia_safe::Color::GREEN),
            );
        });
        let commit = worker
            .submit(new.snapshot(FractionalScale::identity()).unwrap())
            .unwrap();
        let (output, pixels) = worker
            .wait_completed(key, Duration::from_secs(10))
            .unwrap()
            .output
            .unwrap();
        assert_eq!(output.target, ids[1]);
        assert_eq!(
            output.damage,
            [DamageRect {
                x: 0,
                y: 0,
                width: 24,
                height: 16
            }]
        );
        assert_eq!(pixels.get_pixel(4, 4).g, 255);
        assert_eq!(pixels.get_pixel(10, 10).a, 0);
        assert_eq!(pixels.get_pixel(44, 40).a, 0);
        assert!(worker.acknowledge_presented(key, commit));
        worker.remove_surface(key);
        worker.shutdown().unwrap();
        leases.pop().unwrap().release();
    }

    #[test]
    #[ignore = "release GPU popup allocation workload"]
    fn scene_worker_popup_allocation_cost() {
        let Some(worker) = worker_with(true) else {
            return;
        };
        for _ in 0..5 {
            let start = std::time::Instant::now();
            let mut ids = std::collections::BTreeSet::new();
            for _ in 0..24 {
                let mut canvas = SceneCanvas::new(360, 240).unwrap();
                let key = canvas.surface;
                let commit = worker
                    .submit(record(&mut canvas, skia_safe::Color::BLUE, true))
                    .unwrap();
                let (buffer, pixels) = worker
                    .wait_completed(key, Duration::from_secs(10))
                    .unwrap()
                    .output
                    .unwrap();
                assert_eq!(pixels.get_pixel(6, 6).b, 255);
                ids.insert(buffer.target);
                buffer.attached().release();
                assert!(worker.acknowledge_presented(key, commit));
                worker.remove_surface(key);
            }
            eprintln!(
                "24 popup openings {:?}, {} dmabuf targets",
                start.elapsed(),
                ids.len()
            );
        }
        worker.shutdown().unwrap();
    }

    #[test]
    #[ignore = "benchmark"]
    fn scene_worker_resize_drag_workload() {
        const STEPS: u32 = 200;
        for size_classes in [false, true, false, true, false, true] {
            let Some(worker) = worker_with(size_classes) else {
                return;
            };
            let mut key = None;
            let mut previous: Option<(u64, GpuSceneOutput)> = None;
            let started = std::time::Instant::now();
            for step in 0..STEPS {
                let (width, height) = (1800 + step, 1200);
                let mut canvas = SceneCanvas::new(width, height).unwrap();
                let key = *key.get_or_insert(canvas.surface);
                canvas.surface = key;
                let commit = worker
                    .submit(record_sized(
                        &mut canvas,
                        skia_safe::Color::BLUE,
                        true,
                        (width, height),
                    ))
                    .unwrap();
                let (output, _) = worker
                    .wait_completed(key, Duration::from_secs(10))
                    .unwrap()
                    .output
                    .unwrap();
                assert!(worker.acknowledge_presented(key, commit));
                output.attached();
                if let Some((_, old)) = previous.replace((0, output)) {
                    old.attached().release();
                }
            }
            let elapsed = started.elapsed();
            eprintln!(
                "size_classes={size_classes}: {:.3} ms per 1px resize step ({STEPS} steps, 1800x1200 -> 2000x1200)",
                elapsed.as_secs_f64() * 1000.0 / f64::from(STEPS)
            );
            worker.shutdown().unwrap();
        }
    }

    /// Damage a refused frame left behind is redrawn by the next scene that
    /// includes it, not only reported to the compositor.
    #[test]
    fn scene_worker_redraws_damage_included_from_an_earlier_frame() {
        let Some(worker) = worker() else {
            return;
        };
        let mut canvas = SceneCanvas::new(32, 24).unwrap();
        let key = canvas.surface;
        let first = worker
            .submit(record(&mut canvas, skia_safe::Color::BLUE, true))
            .unwrap();
        let (first_output, _) = worker
            .wait_completed(key, Duration::from_secs(10))
            .unwrap()
            .output
            .unwrap();
        assert!(worker.acknowledge_presented(key, first));
        let release = first_output.attached();

        let carried = DamageRect {
            x: 20,
            y: 4,
            width: 8,
            height: 8,
        };
        let mut plan = FramePaintPlan::empty();
        plan.inputs.surface_size = Some((32, 24));
        plan.inputs.resource_revision = 7;
        plan.damage.logical = vec![DamageRect {
            x: 4,
            y: 4,
            width: 8,
            height: 8,
        }]
        .into();
        canvas.begin(&plan);
        canvas.session().with_canvas(|canvas| {
            canvas.clear(skia_safe::Color::RED);
            canvas.draw_rect(
                skia_safe::Rect::from_xywh(20., 4., 8., 8.),
                skia_safe::Paint::default().set_color(skia_safe::Color::GREEN),
            );
        });
        canvas.include_damage(&[carried]);
        let second = worker
            .submit(canvas.snapshot(FractionalScale::identity()).unwrap())
            .unwrap();
        let (second_output, pixels) = worker
            .wait_completed(key, Duration::from_secs(10))
            .unwrap()
            .output
            .unwrap();
        assert_eq!(
            pixels.get_pixel(22, 6),
            mesh_core_elements::Color {
                r: 0,
                g: 255,
                b: 0,
                a: 255
            }
        );
        assert!(worker.acknowledge_presented(key, second));
        worker.remove_surface(key);
        worker.shutdown().unwrap();
        drop(second_output);
        drop(first_output);
        release.release();
    }
}
