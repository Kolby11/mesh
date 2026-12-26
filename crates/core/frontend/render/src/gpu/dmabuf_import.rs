use super::*;
use std::os::fd::{AsFd, AsRawFd};
use sync_timeline::SyncTimeline;

const EGL_LINUX_DMA_BUF_EXT: u32 = 0x3270;
const EGL_LINUX_DRM_FOURCC_EXT: egl::Attrib = 0x3271;
const PLANE_FD: [egl::Attrib; 4] = [0x3272, 0x3275, 0x3278, 0x3440];
const PLANE_MODIFIER_LO: [egl::Attrib; 4] = [0x3443, 0x3445, 0x3447, 0x3449];
const DRM_FORMAT_MOD_INVALID: u64 = (1 << 56) - 1;
const DRM_FORMAT_MOD_LINEAR: u64 = 0;

type ImageTarget = unsafe extern "system" fn(u32, *mut c_void);
type GetError = unsafe extern "system" fn() -> u32;
type QueryFormats = unsafe extern "system" fn(*mut c_void, i32, *mut i32, *mut i32) -> u32;
type QueryModifiers =
    unsafe extern "system" fn(*mut c_void, i32, i32, *mut u64, *mut u32, *mut i32) -> u32;

fn attributes(width: u32, height: u32, input: &DmabufPlanes) -> Result<Vec<egl::Attrib>, GpuError> {
    if input.fourcc != DRM_FORMAT_ABGR8888
        || !(1..=4).contains(&input.planes.len())
        || !(1..=4096).contains(&width)
        || !(1..=4096).contains(&height)
        || width * height > 8 * 1024 * 1024
        || input.planes[0].stride < width * 4
    {
        return Err(GpuError::DmabufImport);
    }
    let mut list = vec![
        egl::WIDTH as _,
        width as _,
        egl::HEIGHT as _,
        height as _,
        EGL_LINUX_DRM_FOURCC_EXT,
        input.fourcc as _,
    ];
    for (i, plane) in input.planes.iter().enumerate() {
        if plane.stride == 0 || plane.stride > i32::MAX as u32 || plane.offset > i32::MAX as u32 {
            return Err(GpuError::DmabufImport);
        }
        let fd = PLANE_FD[i];
        list.extend_from_slice(&[
            fd,
            plane.fd.as_raw_fd() as _,
            fd + 1,
            plane.offset as _,
            fd + 2,
            plane.stride as _,
        ]);
        if input.modifier != DRM_FORMAT_MOD_INVALID {
            let low = PLANE_MODIFIER_LO[i];
            list.extend_from_slice(&[
                low,
                input.modifier as u32 as _,
                low + 1,
                (input.modifier >> 32) as _,
            ]);
        }
    }
    list.push(egl::ATTRIB_NONE);
    Ok(list)
}

fn pending(input: &DmabufPlanes) -> GpuError {
    // A socket or pipe with no data also times out in poll. Only treat
    // backpressure as recoverable when every plane is a real DMA-BUF.
    let command = libc::_IOWR::<DmaBufSyncFile>(u32::from(b'b'), 2);
    for plane in &input.planes {
        let mut request = DmaBufSyncFile {
            flags: DMA_BUF_SYNC_READ,
            fd: -1,
        };
        // SAFETY: Linux DMA_BUF_IOCTL_EXPORT_SYNC_FILE writes one new fd.
        if unsafe { libc::ioctl(plane.fd.as_raw_fd(), command, &mut request) } != 0
            || request.fd < 0
        {
            return GpuError::DmabufImport;
        }
        // SAFETY: the successful ioctl transferred ownership of the sync file.
        drop(unsafe { OwnedFd::from_raw_fd(request.fd) });
    }
    GpuError::DmabufPending
}

impl GpuContext {
    /// Validate the renderer's 1×1 ABGR8888 probe for capture negotiation.
    /// Require a sampleable probe and EGL support for the negotiated layout.
    /// For an implicit export, offer LINEAR only when explicitly advertised
    /// for ordinary 2D textures. The probe itself keeps its original layout.
    pub fn capture_modifier(&mut self, probe: &DmabufPlanes) -> Option<u64> {
        if probe.fourcc != DRM_FORMAT_ABGR8888 {
            return None;
        }
        let candidate = match probe.modifier {
            DRM_FORMAT_MOD_INVALID => DRM_FORMAT_MOD_LINEAR,
            modifier => modifier,
        };
        let extensions = self
            .egl
            .query_string(Some(self.display), egl::EXTENSIONS)
            .ok()?;
        if !has_extension(
            &extensions.to_string_lossy(),
            "EGL_EXT_image_dma_buf_import_modifiers",
        ) {
            return None;
        }
        let formats = self.egl.get_proc_address("eglQueryDmaBufFormatsEXT")?;
        let modifiers = self.egl.get_proc_address("eglQueryDmaBufModifiersEXT")?;
        // SAFETY: both signatures match EGL_EXT_image_dma_buf_import_modifiers.
        let formats = unsafe { std::mem::transmute::<extern "system" fn(), QueryFormats>(formats) };
        let modifiers =
            unsafe { std::mem::transmute::<extern "system" fn(), QueryModifiers>(modifiers) };
        let display = self.display.as_ptr();
        let format = probe.fourcc as i32;
        let mut supported = [0; 512];
        let mut count = 0;
        // SAFETY: the display is live and each output has room for the
        // requested number of entries. Unlisted modifiers cannot be offered.
        if unsafe {
            formats(
                display,
                supported.len() as i32,
                supported.as_mut_ptr(),
                &mut count,
            )
        } == 0
            || !supported.get(..count as usize)?.contains(&format)
        {
            return None;
        }
        let mut layouts = [DRM_FORMAT_MOD_INVALID; 512];
        let mut external_only = [1; 512];
        // SAFETY: both output arrays hold the requested number of entries.
        if unsafe {
            modifiers(
                display,
                format,
                layouts.len() as i32,
                layouts.as_mut_ptr(),
                external_only.as_mut_ptr(),
                &mut count,
            )
        } == 0
            || !layouts
                .get(..count as usize)?
                .iter()
                .zip(&external_only)
                .any(|(&modifier, &external)| modifier == candidate && external == 0)
        {
            return None;
        }
        self.import_dmabuf(1, 1, probe).ok()?;
        Some(candidate)
    }

    /// Snapshot a premultiplied ABGR8888 DMA-BUF into an independent GPU target.
    /// The caller must own the producer lease through this call and use implicit
    /// synchronization for reuse. Fails if a writer is pending, the descriptor
    /// exceeds the import limits, or the driver cannot sample the layout.
    pub fn import_dmabuf(
        &mut self,
        width: u32,
        height: u32,
        input: &DmabufPlanes,
    ) -> Result<GpuTarget, GpuError> {
        let attrs = attributes(width, height, input)?;
        // POLLIN is the implicit DMA-BUF read acquire. The scene worker must
        // never block on a producer which hasn't finished the frame.
        for plane in &input.planes {
            let mut poll = libc::pollfd {
                fd: plane.fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: the single pollfd and its borrowed descriptor are live.
            match unsafe { libc::poll(&mut poll, 1, 0) } {
                1 if poll.revents == libc::POLLIN => {}
                0 => return Err(pending(input)),
                _ => return Err(GpuError::DmabufImport),
            }
        }
        let target = self.snapshot_dmabuf(width, height, &attrs)?;
        if !self.attach_fence(input, DMA_BUF_SYNC_READ) {
            self.finish();
        }
        Ok(target)
    }

    /// Snapshot a DMA-BUF using explicit DRM synchronization for all planes.
    /// Hold the lease through this call and supply a fresh, ordered release
    /// point. A pending or failed acquire fails without sampling the buffer.
    /// Success schedules the release after the copy, falling back to GPU
    /// completion if a native fence is unavailable. On error the caller
    /// retains release responsibility and no GPU reads remain in flight.
    pub fn import_dmabuf_with_timelines(
        &mut self,
        width: u32,
        height: u32,
        input: &DmabufPlanes,
        (acquire, ready): (&SyncTimeline<'_>, u64),
        (release, reusable): (&SyncTimeline<'_>, u64),
    ) -> Result<GpuTarget, GpuError> {
        let attrs = attributes(width, height, input)?;
        if reusable == 0 {
            return Err(GpuError::DmabufImport);
        }
        if !acquire
            .is_ready(ready)
            .map_err(|_| GpuError::DmabufImport)?
        {
            return Err(pending(input));
        }
        let target = self.snapshot_dmabuf(width, height, &attrs)?;
        if !self
            .native_fence()
            .is_some_and(|fd| release.import_fence(reusable, fd.as_fd()).is_ok())
        {
            self.finish();
            release
                .signal(reusable)
                .map_err(|_| GpuError::DmabufImport)?;
        }
        Ok(target)
    }

    fn snapshot_dmabuf(
        &mut self,
        width: u32,
        height: u32,
        attrs: &[egl::Attrib],
    ) -> Result<GpuTarget, GpuError> {
        let error = || GpuError::DmabufImport;
        let fns = self.textures.ok_or_else(error)?;
        if self.egl.get_current_context() != Some(self.context)
            || self.egl.get_current_display() != Some(self.display)
        {
            return Err(error());
        }
        let extensions = self
            .egl
            .query_string(Some(self.display), egl::EXTENSIONS)
            .map_err(|_| error())?
            .to_string_lossy();
        if !has_extension(&extensions, "EGL_EXT_image_dma_buf_import_modifiers") {
            return Err(error());
        }
        let bind = self
            .egl
            .get_proc_address("glEGLImageTargetTexture2DOES")
            .ok_or_else(error)?;
        let status = self.egl.get_proc_address("glGetError").ok_or_else(error)?;
        // SAFETY: these are the two named GLES entry points with their ABI.
        let bind = unsafe { std::mem::transmute::<extern "system" fn(), ImageTarget>(bind) };
        let status = unsafe { std::mem::transmute::<extern "system" fn(), GetError>(status) };
        // SAFETY: EGL_LINUX_DMA_BUF_EXT takes EGL_NO_CONTEXT and no client buffer.
        let (context, buffer) = unsafe {
            (
                egl::Context::from_ptr(egl::NO_CONTEXT),
                egl::ClientBuffer::from_ptr(std::ptr::null_mut()),
            )
        };
        let image = self
            .egl
            .create_image(self.display, context, EGL_LINUX_DMA_BUF_EXT, buffer, attrs)
            .map_err(|e| GpuError::Egl("eglCreateImage(DMA-BUF)", e))?;
        let mut id = 0;
        // SAFETY: the image belongs to this display and the context is current.
        // Destroying the EGL image after binding leaves the GL sibling live.
        let result = unsafe {
            (fns.gen_textures)(1, &mut id);
            (fns.bind_texture)(GL_TEXTURE_2D, id);
            (fns.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
            (fns.tex_parameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            bind(GL_TEXTURE_2D, image.as_ptr());
            (fns.bind_texture)(GL_TEXTURE_2D, 0);
            status()
        };
        self.skia.reset(None);
        let _ = self.egl.destroy_image(self.display, image);
        let texture = OwnedTexture {
            id,
            delete: fns.delete_textures,
        };
        if id == 0 || result != 0 {
            return Err(error());
        }
        let info = gpu::gl::TextureInfo {
            target: GL_TEXTURE_2D,
            id: texture.id,
            format: GL_RGBA8,
            protected: gpu::Protected::No,
        };
        // SAFETY: the imported texture outlives the borrowed image and all
        // deferred commands referencing it are submitted before its deletion.
        let backend = unsafe {
            gpu::backend_textures::make_gl(
                (width as i32, height as i32),
                gpu::Mipmapped::No,
                info,
                "mesh-import",
            )
        };
        let source = gpu::images::borrow_texture_from(
            &mut self.skia,
            &backend,
            SurfaceOrigin::TopLeft,
            ColorType::RGBA8888,
            AlphaType::Premul,
            None,
        )
        .ok_or_else(error)?;
        let mut target = self.offscreen_target(width, height)?;
        let mut paint = Paint::default();
        paint.set_blend_mode(BlendMode::Src);
        target.canvas().draw_image(&source, (0, 0), Some(&paint));
        self.flush();
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    #[test]
    fn dmabuf_import_rejects_bad_layouts_before_driver_calls() {
        let mut input = DmabufPlanes {
            fourcc: DRM_FORMAT_ABGR8888,
            modifier: DRM_FORMAT_MOD_INVALID,
            planes: vec![],
        };
        assert!(attributes(4, 4, &input).is_err());
        input.planes.push(DmabufPlane {
            fd: std::fs::File::open("/dev/null").unwrap().into(),
            offset: 0,
            stride: 16,
        });
        assert!(matches!(pending(&input), GpuError::DmabufImport));
        assert!(attributes(5, 4, &input).is_err());
        assert!(attributes(0, 4, &input).is_err());
        assert!(attributes(4, u32::MAX, &input).is_err());
        let implicit = attributes(4, 4, &input).unwrap();
        assert_eq!(implicit.last(), Some(&egl::ATTRIB_NONE));
        assert!(!implicit.contains(&PLANE_MODIFIER_LO[0]));
        input.modifier = 0x1234_5678_89ab_cdef;
        let explicit = attributes(4, 4, &input).unwrap();
        assert_eq!(explicit[13] as u32, 0x89ab_cdef);
        assert_eq!(explicit[15] as u32, 0x1234_5678);
        input.planes[0].offset = u32::MAX;
        assert!(attributes(4, 4, &input).is_err());
    }

    #[test]
    fn capture_modifier_requires_a_sampleable_explicit_probe() {
        let Some(mut gpu) = super::super::tests::device_context_or_skip() else {
            return;
        };
        if !gpu.supports_dmabuf_export() {
            assert!(std::env::var_os("MESH_REQUIRE_GPU").is_none());
            return;
        }
        let target = gpu.dmabuf_target(1, 1).unwrap();
        let probe = target.planes();
        if std::env::var_os("MESH_REQUIRE_GPU").is_some() {
            assert!(matches!(pending(probe), GpuError::DmabufPending));
        }
        let advertised = gpu.capture_modifier(probe);
        if std::env::var_os("MESH_REQUIRE_GPU").is_some() || advertised.is_some() {
            if probe.modifier == DRM_FORMAT_MOD_INVALID {
                assert_eq!(advertised, Some(DRM_FORMAT_MOD_LINEAR));
            } else {
                assert_eq!(advertised, Some(probe.modifier));
            }
        }
        let invalid = DmabufPlanes {
            fourcc: probe.fourcc,
            modifier: DRM_FORMAT_MOD_INVALID,
            planes: vec![],
        };
        assert_eq!(gpu.capture_modifier(&invalid), None);
    }

    #[test]
    fn dmabuf_import_samples_a_fenced_texture_in_an_independent_context() {
        let Some(mut producer) = super::super::tests::device_context_or_skip() else {
            return;
        };
        if !producer.supports_dmabuf_export() {
            assert!(std::env::var_os("MESH_REQUIRE_GPU").is_none());
            return;
        }
        let mut target = producer.dmabuf_target(64, 32).unwrap();
        target.canvas().clear(skia_safe::Color::BLUE);
        let mut paint = Paint::default();
        paint.set_color(skia_safe::Color::RED);
        target
            .canvas()
            .draw_rect(skia_safe::Rect::from_xywh(0.0, 0.0, 32.0, 16.0), &paint);
        producer.submit_for(&target);
        let planes = target.planes();
        std::thread::scope(|scope| {
            scope
                .spawn(crate::gpu::test_egl::worker(move || {
                    let mut consumer = super::super::tests::device_context_or_skip().unwrap();
                    for plane in &planes.planes {
                        let mut wait = libc::pollfd {
                            fd: plane.fd.as_raw_fd(),
                            events: libc::POLLIN,
                            revents: 0,
                        };
                        // SAFETY: this pollfd refers to the producer's live texture.
                        assert_eq!(unsafe { libc::poll(&mut wait, 1, 2000) }, 1);
                    }
                    let mut imported = consumer.import_dmabuf(64, 32, planes).unwrap();
                    let pixels = imported.read_back(&mut consumer).unwrap();
                    for y in 0..32 {
                        for x in 0..64 {
                            let offset = (y * 64 + x) * 4;
                            let expected = if x < 32 && y < 16 {
                                [0, 0, 255, 255]
                            } else {
                                [255, 0, 0, 255]
                            };
                            assert_eq!(&pixels.data()[offset..offset + 4], &expected, "at {x},{y}");
                        }
                    }
                }))
                .join()
                .unwrap();
        });
    }
}
