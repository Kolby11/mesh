//! Restrict libglvnd to the EGL vendor that drives the compositor's GPU.
//!
//! `eglQueryDevicesEXT` makes libglvnd load and initialize every installed
//! vendor. On a hybrid laptop that opens `/dev/nvidia0`, maps about 30 MB of
//! NVIDIA libraries, starts a driver thread and can keep an idle discrete GPU
//! out of runtime D3 although every frame renders on the integrated GPU.
//! libglvnd reads `__EGL_VENDOR_LIBRARY_FILENAMES` once, when the first EGL
//! call loads its vendors, so the choice has to be in the environment before
//! then; setting it is only sound while the process has a single thread.

use std::path::{Path, PathBuf};

use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, QueueHandle, globals::GlobalListContents};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_dmabuf_feedback_v1::{self, ZwpLinuxDmabufFeedbackV1},
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
};

const VENDOR_FILENAMES: &str = "__EGL_VENDOR_LIBRARY_FILENAMES";
const VENDOR_DIRS_VAR: &str = "__EGL_VENDOR_LIBRARY_DIRS";
const VENDOR_DIRS: [&str; 3] = [
    "/run/opengl-driver/share/glvnd/egl_vendor.d",
    "/etc/glvnd/egl_vendor.d",
    "/usr/share/glvnd/egl_vendor.d",
];

/// Point libglvnd at the single EGL vendor for the compositor's main DRM
/// device, unless the user already chose vendors. Returns the vendor file
/// chosen.
///
/// # Safety
///
/// Mutates the process environment: call it before the process starts any
/// other thread.
pub unsafe fn restrict_egl_vendor_to_compositor_device() -> Option<PathBuf> {
    if std::env::var_os(VENDOR_FILENAMES).is_some() || std::env::var_os(VENDOR_DIRS_VAR).is_some()
    {
        return None;
    }
    let device = compositor_main_device()?;
    let driver = drm_driver(device)?;
    let vendor = vendor_file_for_driver(&driver, &VENDOR_DIRS.map(Path::new))?;
    // SAFETY: the caller guarantees the process is still single-threaded.
    unsafe { std::env::set_var(VENDOR_FILENAMES, &vendor) };
    Some(vendor)
}

/// The kernel driver bound to the DRM device numbered `device` (`st_rdev`).
fn drm_driver(device: u64) -> Option<String> {
    let major = libc_major(device);
    let minor = libc_minor(device);
    let link = std::fs::read_link(format!("/sys/dev/char/{major}:{minor}/device/driver")).ok()?;
    Some(link.file_name()?.to_string_lossy().into_owned())
}

fn libc_major(device: u64) -> u64 {
    ((device >> 32) & 0xffff_f000) | ((device >> 8) & 0x0000_0fff)
}

fn libc_minor(device: u64) -> u64 {
    ((device >> 12) & 0xffff_ff00) | (device & 0x0000_00ff)
}

/// The vendor JSON whose library belongs to `driver`: NVIDIA's for the
/// proprietary driver, Mesa's for every other kernel driver. Earlier
/// directories win, as in libglvnd's own search order.
fn vendor_file_for_driver(driver: &str, dirs: &[&Path]) -> Option<PathBuf> {
    let wanted = if driver == "nvidia" { "nvidia" } else { "mesa" };
    dirs.iter().find_map(|dir| {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .ok()?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect();
        entries.sort();
        entries.into_iter().find(|path| {
            std::fs::read_to_string(path)
                .ok()
                .and_then(|text| vendor_library_path(&text))
                .is_some_and(|library| library.to_ascii_lowercase().contains(wanted))
        })
    })
}

/// The `ICD.library_path` value of a glvnd vendor file.
fn vendor_library_path(text: &str) -> Option<String> {
    let key = text.find("\"library_path\"")?;
    let rest = &text[key + "\"library_path\"".len()..];
    let rest = &rest[rest.find(':')? + 1..];
    let start = rest.find('"')? + 1;
    let end = start + rest[start..].find('"')?;
    Some(rest[start..end].to_string())
}

#[derive(Default)]
struct Probe {
    main_device: Option<u64>,
    done: bool,
}

/// Ask the compositor for its main DRM device through a short-lived
/// connection of its own. Spawns no threads.
fn compositor_main_device() -> Option<u64> {
    let connection = Connection::connect_to_env().ok()?;
    let (globals, mut queue) =
        wayland_client::globals::registry_queue_init::<Probe>(&connection).ok()?;
    let qh = queue.handle();
    let dmabuf: ZwpLinuxDmabufV1 = globals.bind(&qh, 4..=4, ()).ok()?;
    let feedback = dmabuf.get_default_feedback(&qh, ());
    let mut probe = Probe::default();
    for _ in 0..4 {
        if probe.done {
            break;
        }
        queue.roundtrip(&mut probe).ok()?;
    }
    feedback.destroy();
    dmabuf.destroy();
    probe.main_device
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Probe {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwpLinuxDmabufV1, ()> for Probe {
    fn event(
        _: &mut Self,
        _: &ZwpLinuxDmabufV1,
        _: <ZwpLinuxDmabufV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for Probe {
    fn event(
        state: &mut Self,
        _: &ZwpLinuxDmabufFeedbackV1,
        event: zwp_linux_dmabuf_feedback_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_linux_dmabuf_feedback_v1::Event::MainDevice { device } => {
                state.main_device = device
                    .get(..8)
                    .and_then(|bytes| bytes.try_into().ok())
                    .map(u64::from_ne_bytes);
            }
            zwp_linux_dmabuf_feedback_v1::Event::Done => state.done = true,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_numbers_split_like_glibc() {
        // makedev(226, 129)
        let device = (226u64 << 8) | 129;
        assert_eq!((libc_major(device), libc_minor(device)), (226, 129));
    }

    #[test]
    fn picks_the_vendor_file_for_the_kernel_driver() {
        let dir = std::env::temp_dir().join(format!("mesh-egl-vendor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("10_nvidia.json"),
            r#"{"file_format_version":"1.0.0","ICD":{"library_path":"libEGL_nvidia.so.0"}}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("50_mesa.json"),
            r#"{"file_format_version" : "1.0.0", "ICD" : { "library_path" : "libEGL_mesa.so.0" }}"#,
        )
        .unwrap();
        let dirs = [dir.as_path()];
        assert_eq!(
            vendor_file_for_driver("amdgpu", &dirs),
            Some(dir.join("50_mesa.json"))
        );
        assert_eq!(
            vendor_file_for_driver("nvidia", &dirs),
            Some(dir.join("10_nvidia.json"))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
