//! Linux DRM syncobj timeline points at the boundary between a capture
//! producer and EGL native fences. Conversion never waits for GPU work.

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};

// Linux uapi/drm/drm.h. Use the original drm_syncobj_handle prefix and
// transfer through a binary syncobj. Earlier kernels accept no point field
// on HANDLE_TO_FD or FD_TO_HANDLE and reject their TIMELINE flags.
const GET_CAP: u32 = 0x0c;
const CAP_SYNCOBJ_TIMELINE: u64 = 0x14;
const CREATE: u32 = 0xbf;
const DESTROY: u32 = 0xc0;
const HANDLE_TO_FD: u32 = 0xc1;
const FD_TO_HANDLE: u32 = 0xc2;
const TRANSFER: u32 = 0xcc;
const TIMELINE_SIGNAL: u32 = 0xcd;
const SYNC_FILE: u32 = 1;

#[repr(C)]
#[derive(Default)]
struct Object {
    handle: u32,
    flags_or_pad: u32,
}

#[repr(C)]
struct Handle {
    handle: u32,
    flags: u32,
    fd: i32,
    pad: u32,
}

#[repr(C)]
struct Transfer {
    src_handle: u32,
    dst_handle: u32,
    src_point: u64,
    dst_point: u64,
    flags: u32,
    pad: u32,
}

#[repr(C)]
struct TimelineArray {
    handles: u64,
    points: u64,
    count_handles: u32,
    flags: u32,
}

#[repr(C)]
#[derive(Default)]
struct SyncFileInfo {
    name: [u8; 32],
    status: i32,
    flags: u32,
    num_fences: u32,
    pad: u32,
    sync_fence_info: u64,
}

fn request<T>(node: BorrowedFd<'_>, number: u32, arg: &mut T) -> io::Result<()> {
    let command = libc::_IOWR::<T>(u32::from(b'd'), number);
    // SAFETY: this module only uses the matching repr(C) DRM requests.
    // All arguments, including referenced arrays, live through the ioctl.
    if unsafe { libc::ioctl(node.as_raw_fd(), command, arg as *mut T) } < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn check_point(point: u64) -> io::Result<()> {
    // DRM interprets point zero as binary syncobj access. A binary write
    // would replace the producer's entire timeline.
    if point == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a nonzero DRM timeline point",
        ));
    }
    Ok(())
}

pub(super) fn supported(node: BorrowedFd<'_>) -> bool {
    // drm_get_cap contains exactly two consecutive u64 fields.
    let mut cap = [CAP_SYNCOBJ_TIMELINE, 0];
    request(node, GET_CAP, &mut cap).is_ok() && cap[1] != 0
}

/// A syncobj imported on a particular DRM file description. Dropping this
/// handle leaves the producer's timeline and exported sync files valid.
#[derive(Debug)]
pub struct SyncTimeline<'a> {
    node: BorrowedFd<'a>,
    handle: u32,
}

impl<'a> SyncTimeline<'a> {
    /// Import an opaque timeline FD on a DRM render node. The timeline FD may
    /// be closed once this returns. Invalid descriptors cause an I/O error.
    pub fn import(render_node: BorrowedFd<'a>, timeline: BorrowedFd<'_>) -> io::Result<Self> {
        let mut arg = Handle {
            handle: 0,
            flags: 0,
            fd: timeline.as_raw_fd(),
            pad: 0,
        };
        request(render_node, FD_TO_HANDLE, &mut arg)?;
        Ok(Self {
            node: render_node,
            handle: arg.handle,
        })
    }

    /// Export the acquire fence for an already submitted nonzero point.
    /// An unavailable point returns an error, never a ready fence.
    pub fn export_fence(&self, point: u64) -> io::Result<OwnedFd> {
        check_point(point)?;
        let binary = Self::create(self.node)?;
        self.transfer(point, &binary, 0)?;
        binary.export_fd(SYNC_FILE)
    }

    /// Check a submitted point without blocking. Returns false while pending
    /// and an error for an unavailable point or failed GPU work.
    pub fn is_ready(&self, point: u64) -> io::Result<bool> {
        let fence = self.export_fence(point)?;
        // POLLIN also wakes on failed fences. SYNC_IOC_FILE_INFO returns
        // the aggregate completion status without requesting a fence array.
        let mut info = SyncFileInfo::default();
        let command = libc::_IOWR::<SyncFileInfo>(u32::from(b'>'), 4);
        // SAFETY: Linux sync_file.h, num_fences zero disables pointer access.
        if unsafe { libc::ioctl(fence.as_raw_fd(), command, &mut info) } < 0 {
            return Err(io::Error::last_os_error());
        }
        match info.status {
            1 => Ok(true),
            0 => Ok(false),
            error => Err(io::Error::from_raw_os_error(-error)),
        }
    }

    /// Schedule a release at a nonzero point after the borrowed sync file
    /// signals. Submit release points in order. On error the caller retains
    /// responsibility for the buffer until all work completes.
    pub fn import_fence(&self, point: u64, sync_file: BorrowedFd<'_>) -> io::Result<()> {
        check_point(point)?;
        let binary = Self::create(self.node)?;
        let mut arg = Handle {
            handle: binary.handle,
            flags: SYNC_FILE,
            fd: sync_file.as_raw_fd(),
            pad: 0,
        };
        request(self.node, FD_TO_HANDLE, &mut arg)?;
        binary.transfer(0, self, point)
    }

    /// Signal a nonzero release point immediately. Only valid when this
    /// buffer and all earlier points are already idle. Propagates DRM errors.
    pub fn signal(&self, point: u64) -> io::Result<()> {
        check_point(point)?;
        let mut arg = TimelineArray {
            handles: std::ptr::from_ref(&self.handle) as u64,
            points: std::ptr::from_ref(&point) as u64,
            count_handles: 1,
            flags: 0,
        };
        request(self.node, TIMELINE_SIGNAL, &mut arg)
    }

    fn create(node: BorrowedFd<'a>) -> io::Result<Self> {
        let mut arg = Object::default();
        request(node, CREATE, &mut arg)?;
        Ok(Self {
            node,
            handle: arg.handle,
        })
    }

    fn transfer(&self, src_point: u64, dest: &Self, dst_point: u64) -> io::Result<()> {
        let mut arg = Transfer {
            src_handle: self.handle,
            dst_handle: dest.handle,
            src_point,
            dst_point,
            flags: 0,
            pad: 0,
        };
        request(self.node, TRANSFER, &mut arg)
    }

    fn export_fd(&self, flags: u32) -> io::Result<OwnedFd> {
        let mut arg = Handle {
            handle: self.handle,
            flags,
            fd: -1,
            pad: 0,
        };
        request(self.node, HANDLE_TO_FD, &mut arg)?;
        if arg.fd < 0 {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        // SAFETY: DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD installs a new owned fd.
        Ok(unsafe { OwnedFd::from_raw_fd(arg.fd) })
    }
}

impl Drop for SyncTimeline<'_> {
    fn drop(&mut self) {
        let mut arg = Object {
            handle: self.handle,
            flags_or_pad: 0,
        };
        let _ = request(self.node, DESTROY, &mut arg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{File, OpenOptions};
    use std::os::fd::AsFd;

    #[test]
    fn invalid_timeline_and_binary_points_are_rejected() {
        let file = File::open("/dev/null").unwrap();
        assert!(SyncTimeline::import(file.as_fd(), file.as_fd()).is_err());
        assert_eq!(
            check_point(0).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    fn render_node() -> Option<File> {
        let path = std::fs::read_dir("/dev/dri")
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().as_encoded_bytes().starts_with(b"renderD"))
            .map(|entry| entry.path())
            .min();
        let Some(path) = path else {
            assert!(std::env::var_os("MESH_REQUIRE_GPU").is_none());
            return None;
        };
        match OpenOptions::new().read(true).write(true).open(&path) {
            Ok(node) if supported(node.as_fd()) => Some(node),
            Ok(_) => {
                assert!(std::env::var_os("MESH_REQUIRE_GPU").is_none());
                None
            }
            Err(error) if std::env::var_os("MESH_REQUIRE_GPU").is_none() => {
                eprintln!("skipping syncobj test: {error}");
                None
            }
            Err(error) => panic!("GPU required: {error}"),
        }
    }

    fn wait(timeline: &SyncTimeline<'_>, point: u64) {
        let returned = timeline.export_fence(point).unwrap();
        let mut poll = libc::pollfd {
            fd: returned.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: the single pollfd borrows a live sync file.
        assert_eq!(unsafe { libc::poll(&mut poll, 1, 2000) }, 1);
        assert_eq!(poll.revents, libc::POLLIN);
        assert!(timeline.is_ready(point).unwrap());
    }

    #[test]
    fn producer_and_consumer_exchange_acquire_and_release_fences() {
        let Some(producer) = render_node() else {
            return;
        };
        let consumer = render_node().unwrap();
        let acquire = SyncTimeline::create(producer.as_fd()).unwrap();
        let release = SyncTimeline::create(producer.as_fd()).unwrap();
        let import = |timeline: &SyncTimeline<'_>| {
            let fd = timeline.export_fd(0).unwrap();
            SyncTimeline::import(consumer.as_fd(), fd.as_fd()).unwrap()
        };
        let acquire_point = (1_u64 << 40) + 1;
        let release_point = acquire_point + 1;
        let reader = import(&acquire);
        let writer = import(&release);
        assert!(reader.export_fence(acquire_point).is_err());
        assert!(
            writer
                .import_fence(release_point, producer.as_fd())
                .is_err()
        );
        assert!(release.export_fence(release_point).is_err());
        acquire.signal(acquire_point).unwrap();
        let fence = reader.export_fence(acquire_point).unwrap();
        writer.import_fence(release_point, fence.as_fd()).unwrap();
        drop((fence, reader, writer));
        drop(consumer);
        wait(&release, release_point);
        assert!(release.export_fence(release_point + 1).is_err());
    }

    #[test]
    fn explicit_dmabuf_import_requires_acquire_and_releases_a_snapshot() {
        use std::os::unix::fs::MetadataExt;
        let Some(node) = render_node() else {
            return;
        };
        let Some(mut gpu) = super::super::tests::device_context_or_skip() else {
            return;
        };
        if !gpu.supports_dmabuf_export() {
            assert!(std::env::var_os("MESH_REQUIRE_GPU").is_none());
            return;
        }
        let device = node.metadata().unwrap().rdev();
        let node = gpu.open_render_node(device).unwrap();
        assert!(gpu.open_render_node(u64::MAX).is_none());
        let acquire = SyncTimeline::create(node.as_fd()).unwrap();
        let release = SyncTimeline::create(node.as_fd()).unwrap();
        let mut source = gpu.dmabuf_target(64, 32).unwrap();
        for point in 1..=2 {
            if point == 2 {
                gpu.fence = None;
            }
            source.canvas().clear(skia_safe::Color::RED);
            gpu.finish();
            let import = |gpu: &mut super::super::GpuContext, signal| {
                gpu.import_dmabuf_with_timelines(
                    64,
                    32,
                    source.planes(),
                    (&acquire, point),
                    (&release, signal),
                )
            };
            assert!(matches!(
                import(&mut gpu, point),
                Err(super::super::GpuError::DmabufImport)
            ));
            assert!(release.export_fence(point).is_err());
            acquire.signal(point).unwrap();
            assert!(matches!(
                import(&mut gpu, 0),
                Err(super::super::GpuError::DmabufImport)
            ));
            let mut snapshot = import(&mut gpu, point).unwrap();
            wait(&release, point);
            source.canvas().clear(skia_safe::Color::BLUE);
            gpu.finish();
            let pixels = snapshot.read_back(&mut gpu).unwrap();
            assert!(pixels.data().chunks_exact(4).all(|p| p == [0, 0, 255, 255]));
        }
    }
}
