use crate::display_list::DisplayPaintNode;
use mesh_core_elements::NodeId;
use skia_safe::{Drawable, Picture};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

const MAX_NODES: usize = 4096;
const MAX_BYTES: usize = 16 * 1024 * 1024;

/// Work performed while composing a complete scene. Reused nodes still add a
/// picture reference; their drawing commands and resources are not prepared again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScenePreparationMetrics {
    pub recorded_nodes: usize,
    pub reused_nodes: usize,
    pub live_commands: usize,
    pub recorded_operations: usize,
    /// Reused nodes replayed under a translation because only their
    /// position changed.
    pub translated_nodes: usize,
}

#[derive(PartialEq, Eq)]
pub(crate) struct NodePaintKey {
    pub scale: u32,
    /// The device bounds the node was recorded at. A recording replays at
    /// another position under a whole-pixel translation.
    pub bounds: (i32, i32, i32, i32),
    /// The effective clip, relative to the origin of `bounds`.
    pub clip: (i32, i32, i32, i32),
    /// The canvas translation a node inside scroll content was recorded
    /// under (its scroll offset); zero for every other node.
    pub origin: (u32, u32),
    pub module: Option<String>,
    /// The font aliases the node's text was shaped under. Surfaces of modules
    /// with different overrides paint in turn, each under its own.
    pub font_aliases: u64,
}

/// Whether `next` paints exactly what `previous` painted, moved by whole
/// device pixels: only its position differs, and nothing it draws depends on
/// where it sits on the surface (affine clips and transforms, backdrop reads,
/// materials, render sources, filters).
fn paints_like_translated(previous: &DisplayPaintNode, next: &DisplayPaintNode) -> bool {
    use mesh_core_elements::style::VisualFilter;
    let positional = |node: &DisplayPaintNode| {
        node.in_scroll_content
            || node.render_source.is_some()
            || node.render_export
            || node.group_backdrop.is_some()
            || node.style.material.is_some()
            || node.style.filter != VisualFilter::NONE
            || node.style.backdrop_filter != VisualFilter::NONE
            || node.requires_affine_paint()
    };
    !positional(previous)
        && !positional(next)
        && previous.id == next.id
        && previous.local_layout == next.local_layout
        && previous.content_size == next.content_size
        && previous.module_id == next.module_id
        && previous.scrollbars == next.scrollbars
        && previous.content == next.content
        && previous.style == next.style
}

#[derive(Clone)]
pub(crate) struct NodePicture {
    pub picture: Picture,
    pub drawable: RefCell<Drawable>,
    pub images: Vec<skia_safe::Image>,
}

struct Entry {
    node: Arc<DisplayPaintNode>,
    key: NodePaintKey,
    recording: Rc<NodePicture>,
    bytes: usize,
    /// The frame that last painted this node.
    frame: u64,
}

#[derive(Default)]
pub(crate) struct SceneNodeCache {
    entries: HashMap<NodeId, Entry>,
    order: VecDeque<NodeId>,
    frame: u64,
    bytes: usize,
    images: HashMap<u32, (usize, usize)>,
    resources: Option<(u64, u64, crate::surface::ResourceCompletionSnapshot)>,
    pub metrics: ScenePreparationMetrics,
    #[cfg(test)]
    pub disabled: bool,
}

impl SceneNodeCache {
    pub fn begin(&mut self, revision: u64) {
        self.metrics = ScenePreparationMetrics::default();
        self.frame += 1;
        self.sync_resources(revision);
    }

    fn sync_resources(&mut self, revision: u64) {
        let resources = (
            revision,
            super::resource_completion_epoch(),
            crate::surface::completion_snapshot(),
        );
        if self.resources.as_ref() != Some(&resources) {
            self.entries.clear();
            self.order.clear();
            self.images.clear();
            self.bytes = 0;
            self.resources = Some(resources);
        }
    }

    /// The node's recording and the whole device-pixel translation to replay
    /// it under. A node whose payload differs only by its position (a box a
    /// layout animation moves) reuses the recording made at its old place.
    pub fn get(
        &mut self,
        node: &Arc<DisplayPaintNode>,
        key: &NodePaintKey,
    ) -> Option<(Rc<NodePicture>, (i32, i32))> {
        self.sync_resources(mesh_core_resources::resource_revision());
        #[cfg(test)]
        if self.disabled {
            return None;
        }
        let entry = self.entries.get_mut(&node.id)?;
        let offset = (
            key.bounds.0 - entry.key.bounds.0,
            key.bounds.1 - entry.key.bounds.1,
        );
        if entry.key.scale != key.scale
            || entry.key.clip != key.clip
            || entry.key.origin != key.origin
            || (entry.key.bounds.2, entry.key.bounds.3) != (key.bounds.2, key.bounds.3)
            || entry.key.module != key.module
            || entry.key.font_aliases != key.font_aliases
            || (offset != (0, 0) && key.origin != (0, 0))
        {
            return None;
        }
        if !Arc::ptr_eq(&entry.node, node) {
            if !paints_like_translated(&entry.node, node) {
                return None;
            }
            entry.node = Arc::clone(node);
        }
        entry.frame = self.frame;
        self.metrics.reused_nodes += 1;
        if offset != (0, 0) {
            self.metrics.translated_nodes += 1;
        }
        Some((entry.recording.clone(), offset))
    }

    pub fn insert(
        &mut self,
        node: &Arc<DisplayPaintNode>,
        key: NodePaintKey,
        recording: Rc<NodePicture>,
        completion_epoch: (u64, crate::surface::ResourceCompletionSnapshot),
    ) {
        self.metrics.recorded_nodes += 1;
        self.metrics.recorded_operations += recording.picture.approximate_op_count();
        // A placeholder or stand-in prepared before an asynchronous completion
        // must never hide the final asset behind an unchanged node identity.
        let completion = crate::surface::completion_snapshot();
        let pending = completion.pending_requests()
            .map_or_else(super::resources_pending, |count| count != 0);
        if pending
            || completion_epoch.0 != super::resource_completion_epoch()
            || completion_epoch.1 != completion
        {
            return;
        }
        #[cfg(test)]
        if self.disabled {
            return;
        }
        let bytes = recording.picture.approximate_bytes_used();
        let image_bytes = |image: &skia_safe::Image| {
            (image.width() as usize)
                .saturating_mul(image.height() as usize)
                .saturating_mul(4)
        };
        if bytes.saturating_add(recording.images.iter().map(image_bytes).sum::<usize>()) > MAX_BYTES
        {
            return;
        }
        if !self.remove(node.id) {
            self.order.push_back(node.id);
        }
        self.bytes += bytes;
        for image in &recording.images {
            let (references, size) = self
                .images
                .entry(image.unique_id())
                .or_insert((0, image_bytes(image)));
            if *references == 0 {
                self.bytes += *size;
            }
            *references += 1;
        }
        self.entries.insert(
            node.id,
            Entry {
                node: Arc::clone(node),
                key,
                recording,
                bytes,
                frame: self.frame,
            },
        );
        while self.bytes > MAX_BYTES || self.entries.len() > MAX_NODES {
            let Some(id) = self.order.pop_front() else {
                break;
            };
            self.remove(id);
        }
    }

    /// Drops recordings the latest frame did not use, such as those of nodes
    /// that left the tree. Returns the bytes released.
    pub fn release_unpainted(&mut self) -> usize {
        let before = self.bytes;
        let stale: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.frame != self.frame)
            .map(|(id, _)| *id)
            .collect();
        if stale.is_empty() {
            return 0;
        }
        for id in stale {
            self.remove(id);
        }
        self.order.retain(|id| self.entries.contains_key(id));
        before - self.bytes
    }

    fn remove(&mut self, id: NodeId) -> bool {
        let Some(old) = self.entries.remove(&id) else {
            return false;
        };
        self.bytes -= old.bytes;
        for image in &old.recording.images {
            let (references, size) = self
                .images
                .get_mut(&image.unique_id())
                .expect("cached image");
            *references -= 1;
            if *references == 0 {
                self.bytes -= *size;
                self.images.remove(&image.unique_id());
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_node_cache_bounds_shared_resources_and_rejects_inflight_results() {
        if crate::isolate_resource_state_test(
            "prepared_scene::node_cache::tests::scene_node_cache_bounds_shared_resources_and_rejects_inflight_results",
        ) {
            return;
        }
        let _guard = crate::resource_state_test_lock();
        let mut node = mesh_core_elements::WidgetNode::new("box");
        node.computed_style.background_color = mesh_core_elements::Color::WHITE;
        node.layout.width = 8.;
        node.layout.height = 8.;
        let mut list = crate::RetainedDisplayList::default();
        list.update(&node, 8, 8, true, true);
        let payload = list.paint_commands()[0].node.clone();
        let mut surface = skia_safe::surfaces::raster_n32_premul((1024, 1024)).unwrap();
        surface.canvas().clear(skia_safe::Color::RED);
        let image = surface.image_snapshot();
        let mut recorder = skia_safe::PictureRecorder::new();
        recorder
            .begin_recording(skia_safe::Rect::from_wh(8., 8.), false)
            .draw_image(&image, (0., 0.), None);
        let mut drawable = recorder.finish_recording_as_drawable().unwrap();
        let recording = Rc::new(NodePicture {
            picture: drawable.make_picture_snapshot(),
            drawable: RefCell::new(drawable),
            images: vec![image],
        });
        let mut cache = SceneNodeCache::default();
        cache.begin(mesh_core_resources::resource_revision());
        let epoch = (
            super::super::resource_completion_epoch(),
            crate::surface::completion_snapshot(),
        );
        let key = || NodePaintKey {
            scale: 1f32.to_bits(),
            bounds: (0, 0, 8, 8),
            clip: (0, 0, 8, 8),
            origin: (0, 0),
            module: None,
            font_aliases: 0,
        };
        for id in 1..=MAX_NODES + 8 {
            let mut node = (*payload).clone();
            node.id = id as u64;
            cache.insert(&Arc::new(node), key(), recording.clone(), epoch.clone());
        }
        assert_eq!(cache.entries.len(), MAX_NODES);
        assert_eq!(cache.order.len(), MAX_NODES);
        assert_eq!(cache.images.len(), 1);

        assert_eq!(cache.release_unpainted(), 0);
        cache.begin(mesh_core_resources::resource_revision());
        let mut kept = (*payload).clone();
        kept.id = (MAX_NODES + 8) as u64;
        cache.insert(&Arc::new(kept), key(), recording.clone(), epoch.clone());
        assert!(cache.release_unpainted() > 0);
        assert_eq!((cache.entries.len(), cache.order.len()), (1, 1));
        assert_eq!(cache.images.len(), 1, "an image the kept recording draws stays");
        assert!(cache.bytes <= MAX_BYTES);
        assert!(!cache.entries.contains_key(&1));
        let mut pending = (*payload).clone();
        pending.id = u64::MAX;
        super::super::resource_completed();
        cache.insert(&Arc::new(pending), key(), recording, epoch);
        assert!(!cache.entries.contains_key(&u64::MAX));
        cache.begin(mesh_core_resources::resource_revision());
        assert!(cache.entries.is_empty());
        assert!(cache.images.is_empty());
        assert!(cache.order.is_empty());
        assert_eq!(cache.bytes, 0);
    }
}
