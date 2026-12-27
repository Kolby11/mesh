use super::SurfaceCanvas;
use crate::prepared_scene::PreparedScene;
use skia_safe::{BlendMode, Canvas, Data, Image, ImageInfo, Paint, Rect};
use std::sync::Arc;

/// The frame a surface showed before an appearance change, kept so the next
/// frames can fade from it. A CPU canvas keeps a copy of its pixels; a GPU
/// canvas keeps its last complete scene, which already owns its resources.
pub struct CrossfadeSnapshot {
    size: (u32, u32),
    frame: Frame,
}

enum Frame {
    Pixels(Image),
    Scene(Arc<PreparedScene>),
}

impl CrossfadeSnapshot {
    /// Physical size of the captured frame.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Bytes held only by this snapshot: the pixel copy, or the scene
    /// recording's own estimate (its images are shared with live caches).
    pub fn retained_bytes(&self) -> usize {
        match &self.frame {
            Frame::Pixels(image) => image.image_info().compute_min_byte_size(),
            Frame::Scene(scene) => scene.picture.approximate_bytes_used(),
        }
    }

    /// Mix `self` into the frame on `canvas` as `(1 - opacity) · new +
    /// opacity · old`. Both frames are premultiplied, so the sum is an exact
    /// crossfade for translucent surfaces too.
    fn draw(&self, canvas: &Canvas, opacity: f32, extent: (u32, u32), offset: (i32, i32)) {
        let opacity = opacity.clamp(0.0, 1.0);
        canvas.save();
        canvas.reset_matrix();
        let mut fade_new = Paint::default();
        fade_new.set_blend_mode(BlendMode::DstIn);
        fade_new.set_alpha_f(1.0 - opacity);
        canvas.draw_rect(Rect::from_wh(extent.0 as f32, extent.1 as f32), &fade_new);
        canvas.translate((offset.0 as f32, offset.1 as f32));
        let mut add_old = Paint::default();
        add_old.set_blend_mode(BlendMode::Plus);
        add_old.set_alpha_f(opacity);
        match &self.frame {
            Frame::Pixels(image) => {
                canvas.draw_image(image, (0, 0), Some(&add_old));
            }
            Frame::Scene(scene) => {
                canvas.draw_picture(&scene.picture, None, Some(&add_old));
            }
        }
        canvas.restore();
    }
}

impl SurfaceCanvas {
    /// Capture the frame this canvas last completed, or `None` when it holds
    /// none: a scene canvas that has begun a recording it has not presented.
    pub fn crossfade_snapshot(&mut self) -> Option<CrossfadeSnapshot> {
        let size = (self.width(), self.height());
        let frame = match self {
            Self::Raster(raster) => {
                let buffer = raster.buffer_mut();
                let info = ImageInfo::new(
                    (buffer.width() as i32, buffer.height() as i32),
                    skia_safe::ColorType::BGRA8888,
                    skia_safe::AlphaType::Premul,
                    None,
                );
                let pixels = Data::new_copy(buffer.data());
                Frame::Pixels(skia_safe::images::raster_from_data(
                    &info,
                    pixels,
                    buffer.width() as usize * 4,
                )?)
            }
            Self::Scene(scene) => Frame::Scene(scene.completed_scene()?),
        };
        Some(CrossfadeSnapshot { size, frame })
    }

    /// Mix `snapshot` over the frame painted since the last present, at
    /// `opacity` of the old frame. Returns `false`, drawing nothing, when the
    /// canvas changed size or a scene canvas has no open recording; the
    /// caller then drops the fade.
    ///
    /// The mix replaces retained pixels, so the next frame must repaint the
    /// whole surface and present it in full.
    pub fn draw_crossfade(&mut self, snapshot: &CrossfadeSnapshot, opacity: f32) -> bool {
        if (self.width(), self.height()) != snapshot.size {
            return false;
        }
        self.draw_crossfade_at(snapshot, opacity, (0, 0))
    }

    /// Blend the old frame at a physical pixel offset without stretching it.
    /// The new frame fades in from transparent outside the old extent. As
    /// with [Self::draw_crossfade], the next paint must restore all pixels.
    /// Returns false if a scene recording is not open.
    pub fn draw_crossfade_at(
        &mut self,
        snapshot: &CrossfadeSnapshot,
        opacity: f32,
        offset: (i32, i32),
    ) -> bool {
        let extent = (self.width(), self.height());
        if let Self::Scene(scene) = self {
            if !scene.recording_open() {
                return false;
            }
            match &snapshot.frame {
                Frame::Pixels(image) => scene.retain_images(std::slice::from_ref(image)),
                Frame::Scene(previous) => scene.retain_images(&previous.images),
            }
        }
        self.session()
            .with_canvas(|canvas| snapshot.draw(canvas, opacity, extent, offset))
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DamageRect, FractionalScale, FramePaintPlan, PixelBuffer};
    use mesh_core_elements::style::Color;

    const FULL: DamageRect = DamageRect {
        x: 0,
        y: 0,
        width: 8,
        height: 8,
    };

    fn fill(canvas: &mut SurfaceCanvas, color: Color) {
        canvas.session().clear_rect(FULL, color);
    }

    fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color { r, g, b, a }
    }

    fn scene_canvas() -> SurfaceCanvas {
        SurfaceCanvas::Scene(crate::prepared_scene::SceneCanvas::new(8, 8).unwrap())
    }

    fn begin(canvas: &mut SurfaceCanvas) {
        let SurfaceCanvas::Scene(scene) = canvas else {
            unreachable!()
        };
        let mut plan = FramePaintPlan::empty();
        plan.inputs.surface_size = Some((8, 8));
        scene.begin(&plan);
    }

    fn rasterize(canvas: &mut SurfaceCanvas) -> PixelBuffer {
        let SurfaceCanvas::Scene(scene) = canvas else {
            unreachable!()
        };
        let snapshot = scene.snapshot(FractionalScale::identity()).unwrap();
        let mut buffer = PixelBuffer::new(8, 8);
        crate::PixelCanvasSession::new(&mut buffer)
            .with_canvas(|canvas| snapshot.resources().draw(canvas));
        buffer
    }

    #[test]
    fn raster_crossfade_mixes_and_ends_on_the_new_frame() {
        let mut canvas = SurfaceCanvas::from(PixelBuffer::new(8, 8));
        fill(&mut canvas, rgba(200, 0, 0, 255));
        let old = canvas.crossfade_snapshot().unwrap();
        assert_eq!(old.retained_bytes(), 8 * 8 * 4);

        fill(&mut canvas, rgba(0, 0, 100, 255));
        assert!(canvas.draw_crossfade(&old, 0.5));
        let mid = canvas.as_raster_mut().unwrap().get_pixel(3, 3);
        assert!((99..=101).contains(&mid.r), "{mid:?}");
        assert!((49..=51).contains(&mid.b), "{mid:?}");
        assert_eq!(mid.a, 255);

        fill(&mut canvas, rgba(0, 0, 100, 255));
        assert!(canvas.draw_crossfade(&old, 0.0));
        assert_eq!(
            canvas.as_raster_mut().unwrap().get_pixel(3, 3),
            rgba(0, 0, 100, 255)
        );
    }

    #[test]
    fn translucent_frames_mix_without_gaining_coverage() {
        let mut canvas = SurfaceCanvas::from(PixelBuffer::new(8, 8));
        fill(&mut canvas, rgba(0, 0, 0, 128));
        let old = canvas.crossfade_snapshot().unwrap();
        fill(&mut canvas, rgba(0, 0, 0, 128));
        assert!(canvas.draw_crossfade(&old, 0.5));
        let alpha = canvas.as_raster_mut().unwrap().get_pixel(1, 1).a;
        assert!((127..=129).contains(&alpha), "alpha {alpha}");
    }

    #[test]
    fn deferred_raster_crossfade_replays_after_the_frame() {
        let mut canvas = SurfaceCanvas::from(PixelBuffer::new(8, 8));
        fill(&mut canvas, rgba(200, 0, 0, 255));
        let old = canvas.crossfade_snapshot().unwrap();
        canvas.set_deferred_raster(true);
        fill(&mut canvas, rgba(0, 0, 100, 255));
        assert!(canvas.draw_crossfade(&old, 1.0));
        assert_eq!(
            canvas.as_raster_mut().unwrap().get_pixel(0, 0),
            rgba(200, 0, 0, 255)
        );
    }

    #[test]
    fn resized_canvas_refuses_the_crossfade() {
        let mut canvas = SurfaceCanvas::from(PixelBuffer::new(8, 8));
        let old = canvas.crossfade_snapshot().unwrap();
        let mut resized = SurfaceCanvas::from(PixelBuffer::new(8, 9));
        fill(&mut resized, rgba(0, 0, 100, 255));
        assert!(!resized.draw_crossfade(&old, 0.5));
        assert_eq!(
            resized.as_raster_mut().unwrap().get_pixel(0, 0),
            rgba(0, 0, 100, 255)
        );
    }

    #[test]
    fn aligned_crossfade_clips_the_old_frame_and_fades_new_gutters() {
        let mut canvas = SurfaceCanvas::from(PixelBuffer::new(8, 8));
        fill(&mut canvas, rgba(200, 0, 0, 255));
        canvas.session().clear_rect(
            DamageRect {
                x: 4,
                y: 1,
                width: 1,
                height: 1,
            },
            rgba(0, 200, 0, 255),
        );
        let old = canvas.crossfade_snapshot().unwrap();
        let mut resized = SurfaceCanvas::from(PixelBuffer::new(6, 12));
        let paint = |canvas: &mut SurfaceCanvas| {
            canvas.session().clear_rect(
                DamageRect {
                    width: 6,
                    height: 12,
                    ..FULL
                },
                rgba(0, 0, 100, 255),
            )
        };
        paint(&mut resized);
        assert!(resized.draw_crossfade_at(&old, 1.0, (-2, 4)));
        let pixels = resized.as_raster().unwrap();
        assert_eq!(pixels.get_pixel(2, 5), rgba(0, 200, 0, 255));
        assert_eq!(pixels.get_pixel(3, 5), rgba(200, 0, 0, 255));
        assert_eq!(pixels.get_pixel(2, 3).a, 0);
        paint(&mut resized);
        assert!(resized.draw_crossfade_at(&old, 0.5, (-2, 4)));
        let pixels = resized.as_raster().unwrap();
        assert!((127..=129).contains(&pixels.get_pixel(2, 3).a));
        assert_eq!(pixels.get_pixel(2, 11).a, 255);
        assert!((99..=101).contains(&pixels.get_pixel(2, 5).g));
    }

    #[test]
    fn an_aligned_scene_mixes_only_the_overlap_and_fades_its_new_gutter() {
        let mut canvas = scene_canvas();
        begin(&mut canvas);
        fill(&mut canvas, rgba(200, 0, 0, 255));
        rasterize(&mut canvas);
        let old = canvas.crossfade_snapshot().unwrap();
        begin(&mut canvas);
        fill(&mut canvas, rgba(0, 0, 100, 255));
        assert!(canvas.draw_crossfade_at(&old, 0.5, (3, -2)));
        let pixels = rasterize(&mut canvas);
        assert!((127..=129).contains(&pixels.get_pixel(2, 1).a));
        assert!((127..=129).contains(&pixels.get_pixel(4, 6).a));
        assert!((99..=101).contains(&pixels.get_pixel(3, 5).r));
        assert_eq!(pixels.get_pixel(3, 5).a, 255);
    }

    #[test]
    fn scene_crossfade_draws_the_previous_scene_into_the_open_recording() {
        let mut canvas = scene_canvas();
        assert!(
            canvas.crossfade_snapshot().is_none(),
            "nothing completed yet"
        );
        begin(&mut canvas);
        fill(&mut canvas, rgba(200, 0, 0, 255));
        rasterize(&mut canvas);
        let old = canvas.crossfade_snapshot().expect("completed scene");

        assert!(
            !canvas.draw_crossfade(&old, 0.5),
            "no recording is open between frames"
        );
        begin(&mut canvas);
        fill(&mut canvas, rgba(0, 0, 100, 255));
        assert!(canvas.draw_crossfade(&old, 0.5));
        let mid = rasterize(&mut canvas).get_pixel(3, 3);
        assert!((99..=101).contains(&mid.r), "{mid:?}");
        assert!((49..=51).contains(&mid.b), "{mid:?}");

        begin(&mut canvas);
        fill(&mut canvas, rgba(0, 0, 100, 255));
        assert_eq!(rasterize(&mut canvas).get_pixel(3, 3), rgba(0, 0, 100, 255));
        drop(canvas);
        assert_eq!(
            Arc::strong_count(match &old.frame {
                Frame::Scene(scene) => scene,
                Frame::Pixels(_) => unreachable!(),
            }),
            1,
            "only the snapshot still holds the old scene"
        );
    }
}
