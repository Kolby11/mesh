//! Compositor abstraction: modules create shell surfaces without knowing which
//! compositor is running.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Continuous axis units per standard wheel detent, following libinput's
/// 15-degree default. Fractional and coalesced motion retain their magnitude.
pub const WHEEL_AXIS_UNITS_PER_DETENT: f32 = 15.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layer {
    Background,
    Bottom,
    Top,
    Overlay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardMode {
    None,
    Exclusive,
    OnDemand,
}

/// `Layer` is shell chrome placed by the compositor (`zwlr_layer_shell_v1`);
/// `Window` is an ordinary `xdg_toplevel`. They size in opposite directions: a
/// layer surface tells the compositor its CSS-measured size, a window is *told*
/// its size by configure. See `docs/spec/01-module-system.md`.
///
/// `Lock` is an `ext_session_lock_surface_v1`: it exists only while the core
/// session lock is held, covers one whole output, and is told its size like a
/// window. Only the session-lock authority maps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SurfaceRole {
    #[default]
    Layer,
    Window,
    Lock,
}

impl SurfaceRole {
    /// Whether the compositor decides this surface's size by configure
    /// instead of the client requesting it.
    pub const fn is_compositor_sized(self) -> bool {
        matches!(self, Self::Window | Self::Lock)
    }
}

/// MESH paints its own chrome, so `Client` is the default. Either way the
/// compositor has the final say: [`WindowOptions::decorations`] records what
/// was asked for, not what was granted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowDecorations {
    #[default]
    Client,
    Server,
}

/// Toplevel-only surface properties, resolved (title already localized).
/// Rejected by the manifest layer on [`SurfaceRole::Layer`] surfaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowOptions {
    pub title: String,
    /// `xdg_toplevel.set_app_id` — what compositor window rules key off.
    pub app_id: String,
    /// When false the window is pinned to its content-measured size by
    /// reporting equal min and max sizes.
    pub resizable: bool,
    pub decorations: WindowDecorations,
}

impl Default for WindowOptions {
    fn default() -> Self {
        Self {
            title: String::new(),
            app_id: String::new(),
            resizable: true,
            decorations: WindowDecorations::default(),
        }
    }
}

/// The `xdg_toplevel` states carried by every configure — decisions, not
/// requests. The shell projects each onto the tree as a CSS state
/// (`:fullscreen`, `:maximized`, `:activated`, `:tiled`). Layer surfaces have
/// no such states and report [`Self::default`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WindowStates {
    pub maximized: bool,
    pub fullscreen: bool,
    pub activated: bool,
    /// Any edge abuts a screen edge or neighbour, so rounded corners and outer
    /// shadows are wrong.
    pub tiled: bool,
}

impl WindowStates {
    /// Neither maximized, fullscreen nor tiled: the window floats free of the
    /// output edges and its neighbours.
    pub fn floating(&self) -> bool {
        !(self.maximized || self.fullscreen || self.tiled)
    }
}

/// Abstracted shell surface that maps to compositor-specific protocols.
pub trait ShellSurface {
    fn anchor(&mut self, edge: Edge);
    /// Applied before creation; changing it on a live surface re-creates the
    /// compositor object.
    fn set_role(&mut self, role: SurfaceRole);
    /// Ignored for [`SurfaceRole::Layer`].
    fn set_window_options(&mut self, options: WindowOptions);
    fn set_size(&mut self, width: u32, height: u32);
    fn set_exclusive_zone(&mut self, zone: i32);
    fn set_layer(&mut self, layer: Layer);
    fn set_keyboard_interactivity(&mut self, mode: KeyboardMode);
    fn set_margin(&mut self, top: i32, right: i32, bottom: i32, left: i32);
    /// Turned into a `:blur`-suffixed layer-shell namespace by presentation.
    fn set_blur(&mut self, blur: bool);
    /// Centers a left/right layer surface on its edge.
    fn set_center(&mut self, center: bool);
    fn show(&mut self);
    fn hide(&mut self);
}

#[derive(Debug, thiserror::Error)]
pub enum ClipboardError {
    #[error("clipboard write failed: {message}")]
    WriteFailed { message: String },
}

pub trait ClipboardWriter: Send {
    fn write_text(&mut self, text: &str) -> Result<(), ClipboardError>;
}

/// Runs another writer on its own thread, so a slow clipboard helper never
/// holds up the caller. Writes keep their order; one still waiting when a newer
/// one arrives is skipped. Failures are logged, not returned.
pub struct BackgroundClipboard<W> {
    writer: Option<W>,
    queue: Option<mpsc::Sender<String>>,
}

impl<W> BackgroundClipboard<W> {
    pub fn new(writer: W) -> Self {
        Self {
            writer: Some(writer),
            queue: None,
        }
    }
}

impl<W: ClipboardWriter + 'static> ClipboardWriter for BackgroundClipboard<W> {
    fn write_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        if let Some(mut writer) = self.writer.take() {
            let (sender, receiver) = mpsc::channel::<String>();
            std::thread::Builder::new()
                .name("mesh-clipboard".into())
                .spawn(move || {
                    while let Ok(mut text) = receiver.recv() {
                        while let Ok(newer) = receiver.try_recv() {
                            text = newer;
                        }
                        if let Err(error) = writer.write_text(&text) {
                            tracing::warn!(%error, "failed to write the clipboard");
                        }
                    }
                })
                .map_err(|source| ClipboardError::WriteFailed {
                    message: format!("failed to start the clipboard thread: {source}"),
                })?;
            self.queue = Some(sender);
        }
        self.queue
            .as_ref()
            .and_then(|queue| queue.send(text.to_string()).ok())
            .ok_or_else(|| ClipboardError::WriteFailed {
                message: "the clipboard thread is not running".into(),
            })
    }
}

/// How long a clipboard helper may take before it is killed.
const CLIPBOARD_HELPER_TIMEOUT: Duration = Duration::from_secs(5);

/// Writes through a helper process and waits for it, up to a deadline. Wrap it
/// in [`BackgroundClipboard`] on a thread that must not block.
#[derive(Debug, Clone)]
pub struct WaylandClipboard {
    command: String,
    timeout: Duration,
}

impl Default for WaylandClipboard {
    fn default() -> Self {
        Self {
            command: "wl-copy".to_string(),
            timeout: CLIPBOARD_HELPER_TIMEOUT,
        }
    }
}

impl WaylandClipboard {
    pub fn with_command(command: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            ..Self::default()
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

impl ClipboardWriter for WaylandClipboard {
    fn write_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        let mut child = Command::new(&self.command)
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|source| ClipboardError::WriteFailed {
                message: format!("failed to spawn {}: {source}", self.command),
            })?;

        let deadline = Instant::now() + self.timeout;
        // The helper may never read, so the payload is written off this thread.
        // Killing the helper breaks the pipe and ends the write.
        let mut stdin = child.stdin.take().expect("spawned with piped stdin");
        let payload = text.as_bytes().to_vec();
        let (written, write_result) = mpsc::channel();
        std::thread::spawn(move || {
            let result = stdin.write_all(&payload);
            // The helper sees EOF only once its stdin is closed.
            drop(stdin);
            let _ = written.send(result);
        });
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                outcome => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(ClipboardError::WriteFailed {
                        message: match outcome {
                            Err(source) => format!("failed waiting for {}: {source}", self.command),
                            Ok(_) => format!("{} did not finish in time", self.command),
                        },
                    });
                }
            }
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        if let Ok(Err(source)) = write_result.recv_timeout(remaining) {
            return Err(ClipboardError::WriteFailed {
                message: format!("failed to write clipboard payload: {source}"),
            });
        }
        if !status.success() {
            return Err(ClipboardError::WriteFailed {
                message: format!("{} exited with status {status}", self.command),
            });
        }

        Ok(())
    }
}

pub trait CompositorCapabilities {
    fn name(&self) -> &str;
    fn version(&self) -> &str;
    fn supports(&self, protocol: &str) -> bool;
    fn supported_protocols(&self) -> Vec<String>;
}

#[derive(Debug)]
pub struct StubCompositor;

impl CompositorCapabilities for StubCompositor {
    fn name(&self) -> &str {
        "stub"
    }

    fn version(&self) -> &str {
        "0.0.0"
    }

    fn supports(&self, _protocol: &str) -> bool {
        false
    }

    fn supported_protocols(&self) -> Vec<String> {
        Vec::new()
    }
}

#[derive(Debug)]
pub struct StubSurface {
    pub visible: bool,
    pub width: u32,
    pub height: u32,
    pub edge: Option<Edge>,
    pub layer: Option<Layer>,
    pub exclusive_zone: i32,
    pub keyboard_mode: KeyboardMode,
    pub margin_top: i32,
    pub margin_right: i32,
    pub margin_bottom: i32,
    pub margin_left: i32,
    pub blur: bool,
    pub center: bool,
    pub role: SurfaceRole,
    pub window: WindowOptions,
}

#[derive(Debug, Default)]
pub struct StubClipboard {
    pub last_written: Option<String>,
    pub fail_message: Option<String>,
}

impl ClipboardWriter for StubClipboard {
    fn write_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        if let Some(message) = self.fail_message.clone() {
            return Err(ClipboardError::WriteFailed { message });
        }
        self.last_written = Some(text.to_string());
        Ok(())
    }
}

impl Default for StubSurface {
    fn default() -> Self {
        Self {
            visible: true,
            width: 0,
            height: 0,
            edge: None,
            layer: None,
            exclusive_zone: 0,
            keyboard_mode: KeyboardMode::None,
            margin_top: 0,
            margin_right: 0,
            margin_bottom: 0,
            margin_left: 0,
            blur: false,
            center: false,
            role: SurfaceRole::Layer,
            window: WindowOptions::default(),
        }
    }
}

impl ShellSurface for StubSurface {
    fn anchor(&mut self, edge: Edge) {
        self.edge = Some(edge);
    }

    fn set_role(&mut self, role: SurfaceRole) {
        self.role = role;
    }

    fn set_window_options(&mut self, options: WindowOptions) {
        self.window = options;
    }

    fn set_size(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
    }

    fn set_exclusive_zone(&mut self, zone: i32) {
        self.exclusive_zone = zone;
    }

    fn set_layer(&mut self, layer: Layer) {
        self.layer = Some(layer);
    }

    fn set_keyboard_interactivity(&mut self, mode: KeyboardMode) {
        self.keyboard_mode = mode;
    }

    fn set_margin(&mut self, top: i32, right: i32, bottom: i32, left: i32) {
        self.margin_top = top;
        self.margin_right = right;
        self.margin_bottom = bottom;
        self.margin_left = left;
    }

    fn set_blur(&mut self, blur: bool) {
        self.blur = blur;
    }

    fn set_center(&mut self, center: bool) {
        self.center = center;
    }

    fn show(&mut self) {
        self.visible = true;
    }

    fn hide(&mut self) {
        self.visible = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Number of zombie (`Z` state) children of the current process, read
    /// from `/proc`. Used to confirm a failed clipboard write still reaps
    /// its child instead of leaving it defunct.
    fn zombie_child_count() -> usize {
        let my_pid = std::process::id().to_string();
        let mut count = 0;
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return 0;
        };
        for entry in entries.flatten() {
            let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
                continue;
            };
            // Fields after the "(comm)" part are space-separated; state is
            // field 3, ppid is field 4 in the whole-line numbering.
            let Some(after_comm) = stat.rsplit_once(") ") else {
                continue;
            };
            let fields: Vec<&str> = after_comm.1.split_whitespace().collect();
            let (Some(state), Some(ppid)) = (fields.first(), fields.get(1)) else {
                continue;
            };
            if *state == "Z" && *ppid == my_pid {
                count += 1;
            }
        }
        count
    }

    #[test]
    fn write_text_reaps_child_on_broken_pipe() {
        // `true` exits almost immediately without reading stdin, so writing
        // a payload larger than the pipe buffer reliably fails with a
        // broken pipe while the write is still in progress.
        let mut clipboard = WaylandClipboard::with_command("true");
        let payload = "x".repeat(16 * 1024 * 1024);

        let before = zombie_child_count();
        let result = clipboard.write_text(&payload);
        let after = zombie_child_count();

        assert!(result.is_err(), "expected broken-pipe write to fail");
        assert_eq!(
            after, before,
            "write_text left a zombie child after a write failure"
        );
    }

    #[test]
    fn a_helper_that_never_reads_is_killed_at_the_deadline() {
        let dir = std::env::temp_dir().join(format!("mesh-clipboard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let helper = dir.join("stuck-helper");
        std::fs::write(&helper, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&helper, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let mut clipboard = WaylandClipboard::with_command(helper.to_str().unwrap())
            .with_timeout(Duration::from_millis(100));

        let started = Instant::now();
        let result = clipboard.write_text(&"x".repeat(1024 * 1024));

        std::fs::remove_dir_all(&dir).unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(result.unwrap_err().to_string().contains("in time"));
    }

    #[test]
    fn background_writes_return_at_once_and_keep_the_newest_text() {
        struct Gated {
            gate: mpsc::Receiver<()>,
            started: mpsc::Sender<String>,
        }
        impl ClipboardWriter for Gated {
            fn write_text(&mut self, text: &str) -> Result<(), ClipboardError> {
                self.started.send(text.to_string()).unwrap();
                let _ = self.gate.recv();
                Ok(())
            }
        }
        let (open, gate) = mpsc::channel();
        let (started, writes) = mpsc::channel();
        let mut clipboard = BackgroundClipboard::new(Gated { gate, started });

        clipboard.write_text("first").unwrap();
        assert_eq!(writes.recv().unwrap(), "first");
        clipboard.write_text("second").unwrap();
        clipboard.write_text("third").unwrap();
        open.send(()).unwrap();

        assert_eq!(writes.recv().unwrap(), "third");
        open.send(()).unwrap();
    }

    #[test]
    fn write_text_reports_nonzero_exit() {
        let mut clipboard = WaylandClipboard::with_command("false");
        let result = clipboard.write_text("hello");
        assert!(matches!(result, Err(ClipboardError::WriteFailed { .. })));
    }

    #[test]
    fn write_text_reports_spawn_failure() {
        let mut clipboard = WaylandClipboard::with_command("mesh-nonexistent-clipboard-helper-xyz");
        let result = clipboard.write_text("hello");
        assert!(matches!(result, Err(ClipboardError::WriteFailed { .. })));
    }

    #[test]
    fn write_text_succeeds_for_reading_command() {
        let mut clipboard = WaylandClipboard::with_command("cat");
        let result = clipboard.write_text("hello");
        assert!(result.is_ok());
    }
}

/// Linux input event code used for primary pointer activation.
pub const PRIMARY_POINTER_BUTTON: u32 = 0x110;
