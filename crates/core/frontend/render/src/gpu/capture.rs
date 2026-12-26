//! Capture imports run on the same Ganesh context that replays the scene.
//! Only immutable, independently owned images cross the recording boundary.

use super::{DmabufPlanes, GpuError, scene::GpuSceneRenderer, sync_timeline::SyncTimeline};
use crate::scene_thread::SceneRenderThread;
use std::os::fd::{AsFd, OwnedFd};
use std::sync::{Arc, Weak, mpsc};

type Worker = SceneRenderThread<GpuSceneRenderer>;

pub struct TimelinePoints {
    pub acquire: OwnedFd,
    pub acquire_point: u64,
    pub release: OwnedFd,
    pub release_point: u64,
}

pub struct CaptureSupport {
    modifier: u64,
    node: Option<OwnedFd>,
}

impl GpuSceneRenderer {
    /// Restrict negotiation to a sampleable layout verified on this device.
    pub fn capture_support(&mut self, device: u64, probe: &DmabufPlanes) -> Option<CaptureSupport> {
        Some(CaptureSupport {
            modifier: self.context.capture_modifier(probe)?,
            node: self.context.open_render_node(device),
        })
    }
}

#[derive(Clone)]
pub struct FrameImporter {
    worker: Weak<Worker>,
    support: Arc<CaptureSupport>,
}

pub struct ImportedFrame {
    worker: Weak<Worker>,
    image: skia_safe::Image,
}

impl ImportedFrame {
    pub fn size(&self) -> (u32, u32) {
        (self.image.width() as u32, self.image.height() as u32)
    }

    pub(crate) fn image(&self) -> Option<skia_safe::Image> {
        self.worker.upgrade().filter(|worker| !worker.is_closed())?;
        Some(self.image.clone())
    }
}

impl FrameImporter {
    pub fn new(worker: &Arc<Worker>, support: CaptureSupport) -> Self {
        Self {
            worker: Arc::downgrade(worker),
            support: Arc::new(support),
        }
    }

    pub fn modifier(&self) -> u64 {
        self.support.modifier
    }

    pub fn supports_timelines(&self) -> bool {
        self.support.node.is_some()
    }

    pub fn shares_live_worker(&self, other: &Self) -> bool {
        self.worker.ptr_eq(&other.worker)
            && self.worker.upgrade().is_some_and(|worker| !worker.is_closed())
    }

    /// Call from a non-realtime producer thread with an outstanding buffer lease.
    /// On success the producer may reuse its storage after the release fence.
    /// On failure no reads are outstanding and the release remains unscheduled.
    pub fn import(
        &self,
        width: u32,
        height: u32,
        planes: DmabufPlanes,
        sync: Option<TimelinePoints>,
    ) -> Result<ImportedFrame, GpuError> {
        if width.max(height) > 1440 || planes.modifier != self.modifier() {
            return Err(GpuError::DmabufImport);
        }
        let worker = self.worker.upgrade().ok_or(GpuError::DmabufImport)?;
        let support = Arc::clone(&self.support);
        let (sender, receiver) = mpsc::sync_channel(1);
        let queued = worker.prepare(move |renderer| {
            let context = &mut renderer.context;
            let result = (|| {
                let mut target = if let Some(sync) = sync {
                    let node = support.node.as_ref().ok_or(GpuError::DmabufImport)?;
                    let acquire = SyncTimeline::import(node.as_fd(), sync.acquire.as_fd())
                        .map_err(|_| GpuError::DmabufImport)?;
                    let release = SyncTimeline::import(node.as_fd(), sync.release.as_fd())
                        .map_err(|_| GpuError::DmabufImport)?;
                    context.import_dmabuf_with_timelines(
                        width,
                        height,
                        &planes,
                        (&acquire, sync.acquire_point),
                        (&release, sync.release_point),
                    )?
                } else {
                    context.import_dmabuf(width, height, &planes)?
                };
                Ok(target.surface.image_snapshot())
            })();
            let _ = sender.send(result);
        });
        if !queued {
            return Err(if worker.is_closed() {
                GpuError::DmabufImport
            } else {
                GpuError::DmabufPending
            });
        }
        drop(worker);
        // Returning early would let the producer overwrite a buffer still in
        // use. Shutdown cancels queued jobs by dropping the response sender.
        let image = receiver.recv().map_err(|_| GpuError::DmabufImport)??;
        Ok(ImportedFrame {
            worker: self.worker.clone(),
            image,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ResourcePaintConsumer,
        gpu::{DmabufPlane, test_egl, tests},
        surface::icon::live_frame_image,
    };
    use mesh_core_resources::frame::FrameOwner;
    use skia_safe::{Color, Paint, PictureRecorder, Rect, canvas::SaveLayerRec};

    #[test]
    fn deferred_capture_preserves_masks_order_and_pixels_after_buffer_reuse() {
        let Some(mut producer) = tests::device_context_or_skip() else {
            return;
        };
        if !producer.supports_dmabuf_export() {
            assert!(std::env::var_os("MESH_REQUIRE_GPU").is_none());
            return;
        }
        let device = tests::first_render_node().unwrap();
        let worker = Arc::new(
            SceneRenderThread::spawn(
                1,
                test_egl::worker(move || GpuSceneRenderer::new(device, false)),
                || {},
            )
            .unwrap(),
        );
        let mut target = producer.dmabuf_target(32, 32).unwrap();
        target.canvas().clear(Color::RED);
        producer.finish();
        let source = target.planes();
        let duplicate = || DmabufPlanes {
            fourcc: source.fourcc,
            modifier: source.modifier,
            planes: source
                .planes
                .iter()
                .map(|plane| DmabufPlane {
                    fd: plane.fd.try_clone().unwrap(),
                    stride: plane.stride,
                    offset: plane.offset,
                })
                .collect(),
        };
        let importer = FrameImporter::new(
            &worker,
            CaptureSupport {
                modifier: source.modifier,
                node: None,
            },
        );
        assert!(importer.import(1441, 32, duplicate(), None).is_err());
        let image = importer.import(32, 32, duplicate(), None).unwrap();
        assert!(image.image.is_texture_backed());
        let consumer = ResourcePaintConsumer::default();
        let owner = FrameOwner::for_consumer(consumer.frame_audience());
        let handle = owner.publish_external("preview", 32, 32, image).unwrap();
        assert!(live_frame_image(&handle).is_none());
        let _scope = consumer.enter();
        let mut recorder = PictureRecorder::new();
        let canvas = recorder.begin_recording(Rect::from_wh(32., 32.), false);
        canvas.clear(Color::BLUE);
        let mut opacity = Paint::default();
        opacity.set_alpha(128);
        let layer = canvas.save_layer(&SaveLayerRec::default().paint(&opacity));
        canvas.clip_rect(Rect::from_xywh(8., 8., 16., 16.), None, false);
        canvas.draw_image(live_frame_image(&handle).unwrap(), (0, 0), None);
        canvas.restore_to_count(layer);
        let mut front = Paint::default();
        front.set_color(Color::GREEN);
        canvas.draw_rect(Rect::from_xywh(12., 12., 8., 8.), &front);
        let recording = recorder.finish_recording_as_picture(None).unwrap();

        // Wait for the read fence, then overwrite the producer before replay.
        for plane in &target.planes().planes {
            use std::os::fd::AsRawFd;
            let mut wait = libc::pollfd {
                fd: plane.fd.as_raw_fd(),
                events: libc::POLLOUT,
                revents: 0,
            };
            // SAFETY: this pollfd refers to the producer's live texture.
            assert_eq!(unsafe { libc::poll(&mut wait, 1, 2000) }, 1);
            assert_eq!(wait.revents, libc::POLLOUT);
        }
        target.canvas().clear(Color::WHITE);
        producer.finish();
        let (send, receive) = mpsc::sync_channel(1);
        assert!(worker.prepare(move |renderer| {
            let context = &mut renderer.context;
            let mut output = context.offscreen_target(32, 32).unwrap();
            output.canvas().draw_picture(&recording, None, None);
            send.send(output.read_back(context).unwrap().data().to_vec())
                .unwrap();
        }));
        let bytes = receive
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        for y in 0..32 {
            for x in 0..32 {
                let inside =
                    |range: std::ops::Range<usize>| range.contains(&x) && range.contains(&y);
                let expected = if inside(12..20) {
                    [0, 255, 0, 255]
                } else if inside(8..24) {
                    [127, 0, 128, 255]
                } else {
                    [255, 0, 0, 255]
                };
                let offset = (32 * y + x) * 4;
                assert_eq!(&bytes[offset..offset + 4], &expected, "pixel {x},{y}");
            }
        }
        let retained = importer.clone();
        assert!(importer.shares_live_worker(&retained));
        worker.close();
        assert!(!importer.shares_live_worker(&retained));
        assert!(live_frame_image(&handle).is_none());
        owner.clear();
        assert!(consumer.take_ready());
    }
}
