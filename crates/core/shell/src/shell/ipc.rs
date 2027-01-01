use super::WakeHandle;
use super::automation::{GrantOutcome, Scopes, valid_client_name};
use super::types::{
    CoreRequest, IpcActionResponse, IpcFocusResponse, IpcLockResponse, IpcProfileSwitchResponse,
    ShellMessage,
};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, oneshot};
use tokio::task::{JoinHandle, JoinSet};

const MAX_IPC_COMMAND_BYTES: usize = 4096;
const MAX_IPC_CLIENTS: usize = 64;
const IPC_SHUTDOWN_DEADLINE: std::time::Duration = std::time::Duration::from_secs(2);
/// How long a starting shell waits for a previous one to let go of the socket,
/// so a restart does not fail while the old shell is still shutting down.
const IPC_TAKEOVER_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Debug)]
pub(super) struct IpcServerHandle {
    shutdown: Option<oneshot::Sender<()>>,
    join: Option<JoinHandle<()>>,
    socket: BoundSocket,
}

/// The socket file this server created, identified by inode so that another
/// process's file at the same path is never mistaken for it.
#[derive(Debug)]
pub(super) struct BoundSocket {
    path: PathBuf,
    device: u64,
    inode: u64,
}

impl BoundSocket {
    fn at(path: PathBuf) -> Result<Self, std::io::Error> {
        let metadata = std::fs::symlink_metadata(&path)?;
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            path,
        })
    }

    fn remove(&self) {
        let is_ours = std::fs::symlink_metadata(&self.path)
            .is_ok_and(|metadata| (metadata.dev(), metadata.ino()) == (self.device, self.inode));
        if is_ours {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl IpcServerHandle {
    /// Run a socket server as a task that ends when its receiver resolves.
    pub(super) fn spawn<F>(
        runtime: &Runtime,
        socket: BoundSocket,
        serve: impl FnOnce(oneshot::Receiver<()>) -> F,
    ) -> Self
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        Self {
            shutdown: Some(shutdown_tx),
            join: Some(runtime.spawn(serve(shutdown_rx))),
            socket,
        }
    }

    /// Stop serving and remove the socket this server bound.
    pub(super) async fn shutdown(mut self) {
        self.socket.remove();
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        let Some(mut join) = self.join.take() else {
            return;
        };
        tokio::select! {
            result = &mut join => {
                if let Err(error) = result {
                    tracing::debug!("ipc server ended during shutdown: {error}");
                }
            }
            _ = tokio::time::sleep(IPC_SHUTDOWN_DEADLINE) => {
                tracing::warn!("ipc server exceeded shutdown deadline; aborting");
                join.abort();
                let _ = join.await;
            }
        }
    }
}

impl Drop for IpcServerHandle {
    fn drop(&mut self) {
        if let Some(join) = self.join.as_ref() {
            join.abort();
        }
        // Dropping the server's JoinSet also aborts all in-flight clients.
        // The shell keeps the wake fd alive until this handle is gone.
        self.shutdown.take();
    }
}

pub(super) fn spawn_ipc_server(
    runtime: &Runtime,
    socket_path: PathBuf,
    tx: mpsc::UnboundedSender<ShellMessage>,
    wake: WakeHandle,
) -> Result<IpcServerHandle, std::io::Error> {
    if let Some(parent) = socket_path.parent() {
        prepare_ipc_parent(parent)?;
    }

    let (listener, socket) = bind_private_socket(runtime, &socket_path)?;
    tracing::info!("listening for ipc commands on {}", socket_path.display());
    Ok(IpcServerHandle::spawn(runtime, socket, |shutdown| {
        serve_ipc(listener, tx, wake, shutdown, MAX_IPC_CLIENTS)
    }))
}

/// Bind `path` with mode 0600, replacing a socket nothing listens on. Fails
/// when a running shell still serves it or when the path is not a socket.
pub(super) fn bind_private_socket(
    runtime: &Runtime,
    path: &std::path::Path,
) -> Result<(UnixListener, BoundSocket), std::io::Error> {
    if path.exists() {
        let metadata = std::fs::symlink_metadata(path)?;
        if !metadata.file_type().is_socket() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("refusing to replace non-socket ipc path {}", path.display()),
            ));
        }
        wait_for_socket_owner_to_exit(runtime, path)?;
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }

    let _guard = runtime.enter();
    let listener = UnixListener::bind(path)?;
    let socket = BoundSocket::at(path.to_path_buf())?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok((listener, socket))
}

/// Return once nothing listens on `path`, or fail when a running shell still
/// does after [`IPC_TAKEOVER_WAIT`]: taking its socket would leave that shell
/// unreachable.
fn wait_for_socket_owner_to_exit(
    runtime: &Runtime,
    path: &std::path::Path,
) -> Result<(), std::io::Error> {
    let deadline = std::time::Instant::now() + IPC_TAKEOVER_WAIT;
    loop {
        match runtime.block_on(tokio::net::UnixStream::connect(path)) {
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                ) =>
            {
                return Ok(());
            }
            _ if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            _ => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AddrInUse,
                    format!("another shell is listening on {}", path.display()),
                ));
            }
        }
    }
}

async fn serve_ipc(
    listener: UnixListener,
    tx: mpsc::UnboundedSender<ShellMessage>,
    wake: WakeHandle,
    mut shutdown_rx: oneshot::Receiver<()>,
    max_clients: usize,
) {
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            _ = &mut shutdown_rx => {
                clients.abort_all();
                while clients.join_next().await.is_some() {}
                break;
            }
            Some(result) = clients.join_next(), if !clients.is_empty() => {
                if let Err(error) = result {
                    tracing::warn!("ipc client task failed: {error}");
                }
            }
            accepted = listener.accept(), if clients.len() < max_clients => {
                let (stream, _) = match accepted {
                    Ok(stream) => stream,
                    Err(err) => {
                        tracing::warn!("ipc accept failed: {err}");
                        continue;
                    }
                };
                let tx = tx.clone();
                let wake = wake.clone();
                clients.spawn(async move {
                    if let Err(err) = handle_ipc_client(stream, tx, wake).await {
                        tracing::warn!("ipc client failed: {err}");
                    }
                });
            }
        }
    }
}

fn prepare_ipc_parent(parent: &std::path::Path) -> Result<(), std::io::Error> {
    if !is_private_tmp_ipc_dir(parent) {
        return std::fs::create_dir_all(parent);
    }

    match std::fs::symlink_metadata(parent) {
        Ok(metadata) => {
            let file_type = metadata.file_type();
            if file_type.is_symlink() || !file_type.is_dir() {
                return Err(unsafe_ipc_parent(parent));
            }
            let mode = metadata.permissions().mode() & 0o777;
            if metadata.uid() != current_uid() || mode != 0o700 {
                return Err(unsafe_ipc_parent(parent));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            std::fs::DirBuilder::new().mode(0o700).create(parent)
        }
        Err(err) => Err(err),
    }
}

fn unsafe_ipc_parent(parent: &std::path::Path) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!("refusing unsafe ipc directory {}", parent.display()),
    )
}

pub(super) fn current_uid() -> u32 {
    unsafe extern "C" {
        fn getuid() -> u32;
    }

    unsafe { getuid() }
}

async fn handle_ipc_client(
    stream: tokio::net::UnixStream,
    tx: mpsc::UnboundedSender<ShellMessage>,
    wake: WakeHandle,
) -> Result<(), std::io::Error> {
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);

    while let Some(command) = read_ipc_command(&mut reader).await? {
        let Some(command) = command else {
            writer.write_all(b"error command-too-long\n").await?;
            break;
        };

        let command = command.trim();
        if command.is_empty() {
            continue;
        }

        let request = parse_ipc_command(command);
        if let Some(CoreRequest::FocusSurface { surface_id }) = request {
            let (response, acknowledged) = oneshot::channel();
            tx.send(ShellMessage::IpcFocus {
                surface_id,
                response,
            })
            .map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::BrokenPipe, "shell is not running")
            })?;
            wake.wake();
            match acknowledged
                .await
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "shell closed"))?
            {
                IpcFocusResponse::Queued => writer.write_all(b"ok\n").await?,
                IpcFocusResponse::ShuttingDown => {
                    writer.write_all(b"error shell-shutting-down\n").await?;
                }
                IpcFocusResponse::UnknownSurface(id) => {
                    writer
                        .write_all(format!("error unknown-surface {id:?}\n").as_bytes())
                        .await?;
                }
            }
            continue;
        }
        let profile_switch = match (command, &request) {
            ("shell:switch_profile_next", _) => Some(None),
            (_, Some(CoreRequest::SwitchProfile { profile_id })) => Some(Some(profile_id.clone())),
            _ => None,
        };
        if let Some(profile_id) = profile_switch {
            let (response, acknowledged) = oneshot::channel();
            tx.send(ShellMessage::IpcProfileSwitch {
                profile_id,
                response,
            })
            .map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::BrokenPipe, "shell is not running")
            })?;
            wake.wake();
            let response = acknowledged
                .await
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "shell closed"))?;
            writer
                .write_all(profile_switch_response_line(&response).as_bytes())
                .await?;
            continue;
        }
        if matches!(request, Some(CoreRequest::LockSession)) {
            let (response, acknowledged) = oneshot::channel();
            tx.send(ShellMessage::IpcLock { response }).map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::BrokenPipe, "shell is not running")
            })?;
            wake.wake();
            let response = acknowledged
                .await
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "shell closed"))?;
            writer
                .write_all(lock_response_line(&response).as_bytes())
                .await?;
            continue;
        }
        // Answered here: the revision is a constant of this process.
        if command == "shell:runtime" {
            writer
                .write_all(runtime_response_line().as_bytes())
                .await?;
            continue;
        }
        if let Some((surface, action)) = parse_action_command(command) {
            let (response, answered) = oneshot::channel();
            tx.send(ShellMessage::IpcAction {
                surface: surface.to_string(),
                action: action.to_string(),
                response,
            })
            .map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::BrokenPipe, "shell is not running")
            })?;
            wake.wake();
            let response = answered
                .await
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "shell closed"))?;
            writer
                .write_all(action_response_line(&response).as_bytes())
                .await?;
            continue;
        }
        if let Some(automation) = command.strip_prefix("shell:automation:") {
            let answer = run_automation_command(automation, &tx, &wake).await?;
            writer.write_all(format!("{answer}\n").as_bytes()).await?;
            continue;
        }
        if command == "shell:render_path" {
            let (response, answered) = oneshot::channel();
            tx.send(ShellMessage::IpcRenderPath { response }).map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::BrokenPipe, "shell is not running")
            })?;
            wake.wake();
            let report = answered
                .await
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "shell closed"))?;
            writer
                .write_all(render_path_response_line(&report).as_bytes())
                .await?;
            continue;
        }
        if command == "shell:health" {
            let (response, answered) = oneshot::channel();
            tx.send(ShellMessage::IpcHealth { response }).map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::BrokenPipe, "shell is not running")
            })?;
            wake.wake();
            let report = answered
                .await
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "shell closed"))?;
            writer.write_all(format!("{report}\n").as_bytes()).await?;
            continue;
        }
        match request {
            Some(request) => {
                tx.send(ShellMessage::Ipc(request)).map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::BrokenPipe, "shell is not running")
                })?;
                wake.wake();
                writer.write_all(b"ok\n").await?;
            }
            None => {
                writer
                    .write_all(format!("error unknown-command {command}\n").as_bytes())
                    .await?;
            }
        }
    }

    Ok(())
}

/// `list`, `grant:<client>:<read|all>` or `revoke:<client>`; see
/// docs/spec/11-automation-ipc.md §2.
async fn run_automation_command(
    command: &str,
    tx: &mpsc::UnboundedSender<ShellMessage>,
    wake: &WakeHandle,
) -> Result<serde_json::Value, std::io::Error> {
    let gone = || std::io::Error::new(std::io::ErrorKind::BrokenPipe, "shell closed");
    let refused =
        |reason: &str| serde_json::json!({ "ok": false, "status": "refused", "reason": reason });
    if command == "list" {
        let (response, answered) = oneshot::channel();
        tx.send(ShellMessage::IpcAutomationList { response })
            .map_err(|_| gone())?;
        wake.wake();
        return answered.await.map_err(|_| gone());
    }
    let (response, answered) = oneshot::channel();
    let message = if let Some(client) = command.strip_prefix("revoke:") {
        ShellMessage::IpcAutomationRevoke {
            client: client.to_string(),
            response,
        }
    } else if let Some((client, scope)) = command
        .strip_prefix("grant:")
        .and_then(|grant| grant.rsplit_once(':'))
    {
        let scopes = match scope {
            "read" => Scopes::READ,
            "all" => Scopes::ALL,
            _ => return Ok(refused("the scope must be read or all")),
        };
        if !valid_client_name(client) {
            return Ok(refused("not a valid client name"));
        }
        ShellMessage::IpcAutomationGrant {
            client: client.to_string(),
            scopes,
            response,
        }
    } else {
        return Ok(refused("unknown automation command"));
    };
    tx.send(message).map_err(|_| gone())?;
    wake.wake();
    Ok(match answered.await.map_err(|_| gone())? {
        GrantOutcome::Approved { scopes } => {
            serde_json::json!({ "ok": true, "status": "approved", "scopes": scopes })
        }
        GrantOutcome::Created { scopes, token } => {
            serde_json::json!({ "ok": true, "status": "created", "scopes": scopes, "token": token })
        }
        GrantOutcome::Revoked => serde_json::json!({ "ok": true, "status": "revoked" }),
        GrantOutcome::Refused { reason } => refused(&reason),
    })
}

fn profile_switch_response_line(response: &IpcProfileSwitchResponse) -> String {
    match response {
        IpcProfileSwitchResponse::Committed {
            profile_id,
            generation,
        } => {
            serde_json::json!({
                "ok": true,
                "status": "committed",
                "profile_id": profile_id,
                "generation": generation,
            })
            .to_string()
                + "\n"
        }
        IpcProfileSwitchResponse::Rejected {
            profile_id,
            generation,
            reason,
        } => {
            serde_json::json!({
                "ok": false,
                "status": "rejected",
                "profile_id": profile_id,
                "generation": generation,
                "reason": reason,
            })
            .to_string()
                + "\n"
        }
        IpcProfileSwitchResponse::Superseded {
            profile_id,
            generation,
            superseded_by,
        } => {
            serde_json::json!({
                "ok": false,
                "status": "superseded",
                "profile_id": profile_id,
                "generation": generation,
                "superseded_by": superseded_by,
                "reason": format!("superseded by a later switch to '{superseded_by}'"),
            })
            .to_string()
                + "\n"
        }
    }
}

fn lock_response_line(response: &IpcLockResponse) -> String {
    let value = match response {
        IpcLockResponse::Locked => serde_json::json!({ "ok": true, "status": "locked" }),
        IpcLockResponse::Refused { reason } => {
            serde_json::json!({ "ok": false, "status": "refused", "reason": reason })
        }
    };
    value.to_string() + "\n"
}

fn runtime_response_line() -> String {
    format!(
        "{}\n",
        serde_json::json!({
            "runtime_revision": mesh_core_module::package::RUNTIME_REVISION,
        })
    )
}

fn action_response_line(response: &IpcActionResponse) -> String {
    let value = match response {
        IpcActionResponse::Invoked { surface, action } => serde_json::json!({
            "ok": true,
            "status": "invoked",
            "surface": surface,
            "action": action,
        }),
        IpcActionResponse::Refused { reason } => {
            serde_json::json!({ "ok": false, "status": "refused", "reason": reason })
        }
    };
    value.to_string() + "\n"
}

fn render_path_response_line(report: &mesh_core_presentation::RenderPathReport) -> String {
    serde_json::json!({
        "ok": true,
        "path": report.path(),
        "state": report.state_name(),
        "detail": report.detail,
        "retry_in_ms": report.retry_in.map(|retry_in| retry_in.as_millis() as u64),
        "faults": report.faults,
        "last_fault": report.last_fault,
        "summary": report.to_string(),
    })
    .to_string()
        + "\n"
}

async fn read_ipc_command<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
) -> Result<Option<Option<String>>, std::io::Error> {
    let mut line = Vec::new();

    loop {
        let (consumed, done, too_long) = {
            let available = reader.fill_buf().await?;
            if available.is_empty() {
                if line.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(Some(String::from_utf8_lossy(&line).into_owned())));
            }

            let newline = available.iter().position(|byte| *byte == b'\n');
            let take = newline.map(|pos| pos + 1).unwrap_or(available.len());
            let payload_len = newline.unwrap_or(take);
            let too_long = line.len().saturating_add(payload_len) > MAX_IPC_COMMAND_BYTES;
            if !too_long {
                line.extend_from_slice(&available[..payload_len]);
            }
            (take, newline.is_some(), too_long)
        };

        reader.consume(consumed);
        if too_long {
            return Ok(Some(None));
        }
        if done {
            return Ok(Some(Some(String::from_utf8_lossy(&line).into_owned())));
        }
    }
}

/// Split `shell:action:<surface>:<action>`. Action ids never contain ':', so
/// the last one separates them whatever the surface is named.
fn parse_action_command(command: &str) -> Option<(&str, &str)> {
    let (surface, action) = command.strip_prefix("shell:action:")?.rsplit_once(':')?;
    (!surface.is_empty() && !action.is_empty()).then_some((surface, action))
}

pub(super) fn parse_ipc_command(command: &str) -> Option<CoreRequest> {
    if let Some(surface_id) = command.strip_prefix("shell:show_surface:") {
        return Some(CoreRequest::ShowSurface {
            surface_id: surface_id.to_string(),
        });
    }
    if let Some(surface_id) = command.strip_prefix("shell:hide_surface:") {
        return Some(CoreRequest::HideSurface {
            surface_id: surface_id.to_string(),
        });
    }
    if let Some(surface_id) = command.strip_prefix("shell:toggle_surface:") {
        return Some(CoreRequest::ToggleSurface {
            surface_id: surface_id.to_string(),
        });
    }
    if let Some(surface_id) = command.strip_prefix("shell:focus_surface:") {
        return Some(CoreRequest::FocusSurface {
            surface_id: surface_id.to_string(),
        });
    }
    // Role control over IPC is what makes a *compositor* keybind able to pop a
    // surface out: MESH keybinds are focused-surface actions and cannot grab a
    // global hotkey, so the user binds `mesh surface promote …` instead.
    if let Some(surface_id) = command.strip_prefix("shell:promote_surface:") {
        return Some(CoreRequest::SetSurfaceRole {
            surface_id: surface_id.to_string(),
            role: mesh_core_wayland::SurfaceRole::Window,
        });
    }
    if let Some(surface_id) = command.strip_prefix("shell:demote_surface:") {
        return Some(CoreRequest::SetSurfaceRole {
            surface_id: surface_id.to_string(),
            role: mesh_core_wayland::SurfaceRole::Layer,
        });
    }
    if let Some(surface_id) = command.strip_prefix("shell:toggle_surface_role:") {
        return Some(CoreRequest::ToggleSurfaceRole {
            surface_id: surface_id.to_string(),
        });
    }
    if let Some(scenario_id) = command.strip_prefix("shell:debug_benchmark:") {
        return Some(CoreRequest::RunDebugBenchmark {
            scenario_id: scenario_id.to_string(),
        });
    }
    if let Some(profile_id) = command.strip_prefix("shell:switch_profile:")
        && !profile_id.trim().is_empty()
    {
        return Some(CoreRequest::SwitchProfile {
            profile_id: profile_id.to_string(),
        });
    }
    if let Some(args) = command.strip_prefix("shell:keys_hints:") {
        let (mode, surface_id) = match args.split_once(':') {
            Some((_, id)) if id.is_empty() || id.contains(char::is_whitespace) || id.contains(char::is_control) => {
                return None;
            }
            Some((mode, id)) => (mode, Some(id.to_owned())),
            None => (args, None),
        };
        let enabled = match mode {
            "show" => Some(true),
            "hide" => Some(false),
            "toggle" => None,
            _ => return None,
        };
        return Some(CoreRequest::SetKeyHints { surface_id, enabled });
    }
    match command {
        "shell:keys_hints" => Some(CoreRequest::SetKeyHints { surface_id: None, enabled: Some(true) }),
        "shell:keys_hints_toggle" => Some(CoreRequest::SetKeyHints { surface_id: None, enabled: None }),
        "shell:keys_help" => Some(CoreRequest::ToggleSurface {
            surface_id: crate::shell::KEYBIND_HELP_SURFACE.into(),
        }),
        "shell:debug_overlay" => Some(CoreRequest::ToggleDebugOverlay),
        "shell:debug_layout_bounds" => Some(CoreRequest::ToggleDebugLayoutBounds),
        "shell:debug_element_picker" => Some(CoreRequest::ToggleDebugElementPicker),
        "shell:debug_profiling" => Some(CoreRequest::ToggleDebugProfiling),
        "shell:shutdown" => Some(CoreRequest::Shutdown),
        "shell:restart" => Some(CoreRequest::RestartShell),
        // There is deliberately no unlock command: only authentication unlocks.
        "shell:lock" => Some(CoreRequest::LockSession),
        _ => None,
    }
}

fn is_private_tmp_ipc_dir(path: &std::path::Path) -> bool {
    path.parent()
        .is_some_and(|parent| parent == std::path::Path::new("/tmp"))
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("mesh-"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsFd;
    use std::os::unix::fs::{FileTypeExt, PermissionsExt, symlink};
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn unique_tmp_mesh_parent(label: &str) -> std::path::PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::path::PathBuf::from(format!("/tmp/mesh-{label}-{}-{unique}", std::process::id()))
    }

    fn test_eventfd() -> std::os::unix::io::OwnedFd {
        rustix::event::eventfd(0, rustix::event::EventfdFlags::NONBLOCK).unwrap()
    }

    fn test_wake_handle() -> WakeHandle {
        let eventfd = test_eventfd();
        WakeHandle::from_fd(&eventfd).unwrap()
    }

    #[test]
    fn keybind_hint_ipc_selects_focus_or_a_specific_surface() {
        assert!(matches!(parse_ipc_command("shell:keys_hints"), Some(CoreRequest::SetKeyHints { surface_id: None, enabled: Some(true) })));
        assert!(matches!(parse_ipc_command("shell:keys_hints_toggle"), Some(CoreRequest::SetKeyHints { surface_id: None, enabled: None })));
        assert!(matches!(parse_ipc_command("shell:keys_hints:toggle:@mesh/settings:1"),
            Some(CoreRequest::SetKeyHints { surface_id: Some(id), enabled: None }) if id == "@mesh/settings:1"));
        assert!(matches!(parse_ipc_command("shell:keys_hints:hide"),
            Some(CoreRequest::SetKeyHints { surface_id: None, enabled: Some(false) })));
        for invalid in ["shell:keys_hints:rain", "shell:keys_hints:hide:", "shell:keys_hints:toggle:bad id"] {
            assert!(parse_ipc_command(invalid).is_none());
        }
    }

    #[test]
    fn ipc_server_refuses_to_replace_non_socket_path() {
        let dir = tempfile::tempdir().unwrap();
        let socket_path = dir.path().join("mesh.sock");
        std::fs::write(&socket_path, "not a socket").unwrap();
        let runtime = Runtime::new().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();

        let err = spawn_ipc_server(&runtime, socket_path, tx, test_wake_handle()).unwrap_err();

        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn a_live_socket_is_kept_and_a_stale_one_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mesh.sock");
        let runtime = Runtime::new().unwrap();
        let start = || {
            let (tx, _rx) = mpsc::unbounded_channel();
            spawn_ipc_server(&runtime, path.clone(), tx, test_wake_handle())
        };
        let first = start().unwrap();

        assert_eq!(start().unwrap_err().kind(), std::io::ErrorKind::AddrInUse);
        std::os::unix::net::UnixStream::connect(&path).expect("the first server stays reachable");

        runtime.block_on(first.shutdown());
        assert!(!path.exists(), "a server removes the socket it bound");
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        start().expect("a socket nobody listens on is stale");
    }

    #[test]
    fn shutdown_leaves_a_socket_another_process_bound() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mesh.sock");
        let runtime = Runtime::new().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let server = spawn_ipc_server(&runtime, path.clone(), tx, test_wake_handle()).unwrap();
        std::fs::remove_file(&path).unwrap();
        let _other = std::os::unix::net::UnixListener::bind(&path).unwrap();

        runtime.block_on(server.shutdown());

        assert!(path.exists());
    }

    #[test]
    fn the_fallback_directory_belongs_to_the_user() {
        let own_file = tempfile::NamedTempFile::new().unwrap();
        let uid = own_file.as_file().metadata().unwrap().uid();
        assert_eq!(
            crate::shell::fallback_ipc_socket_path(),
            std::path::PathBuf::from(format!("/tmp/mesh-{uid}/mesh.sock"))
        );
    }

    #[test]
    fn ipc_server_creates_owner_only_socket() {
        let dir = tempfile::tempdir().unwrap();
        let socket_path = dir.path().join("mesh.sock");
        let runtime = Runtime::new().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();

        spawn_ipc_server(&runtime, socket_path.clone(), tx, test_wake_handle()).unwrap();

        let metadata = std::fs::symlink_metadata(socket_path).unwrap();
        assert!(metadata.file_type().is_socket());
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn ipc_server_creates_missing_private_tmp_parent_as_owner_only() {
        let parent = unique_tmp_mesh_parent("missing-parent-test");
        let socket_path = parent.join("mesh.sock");
        let runtime = Runtime::new().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();

        spawn_ipc_server(&runtime, socket_path.clone(), tx, test_wake_handle()).unwrap();

        let parent_metadata = std::fs::symlink_metadata(&parent).unwrap();
        let socket_metadata = std::fs::symlink_metadata(&socket_path).unwrap();
        assert!(parent_metadata.file_type().is_dir());
        assert_eq!(parent_metadata.permissions().mode() & 0o777, 0o700);
        assert!(socket_metadata.file_type().is_socket());
        std::fs::remove_file(socket_path).unwrap();
        std::fs::remove_dir(parent).unwrap();
    }

    #[test]
    fn ipc_server_refuses_non_private_tmp_parent() {
        let parent = unique_tmp_mesh_parent("nonprivate-parent-test");
        std::fs::create_dir(&parent).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
        let socket_path = parent.join("mesh.sock");
        let runtime = Runtime::new().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();

        let err = spawn_ipc_server(&runtime, socket_path, tx, test_wake_handle()).unwrap_err();
        std::fs::remove_dir(parent).unwrap();

        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn ipc_server_refuses_symlinked_private_tmp_parent() {
        let target = tempfile::tempdir().unwrap();
        let parent = unique_tmp_mesh_parent("symlink-test");
        symlink(target.path(), &parent).unwrap();
        let socket_path = parent.join("mesh.sock");
        let runtime = Runtime::new().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();

        let err = spawn_ipc_server(&runtime, socket_path, tx, test_wake_handle()).unwrap_err();
        std::fs::remove_file(&parent).unwrap();

        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn ipc_client_rejects_oversized_command_line() {
        let runtime = Runtime::new().unwrap();
        runtime.block_on(async {
            let (mut client, server) = tokio::net::UnixStream::pair().unwrap();
            let (tx, _rx) = mpsc::unbounded_channel();
            let task = tokio::spawn(handle_ipc_client(server, tx, test_wake_handle()));

            let mut payload = vec![b'x'; MAX_IPC_COMMAND_BYTES + 1];
            payload.push(b'\n');
            client.write_all(&payload).await.unwrap();
            let mut response = String::new();
            client.read_to_string(&mut response).await.unwrap();
            task.await.unwrap().unwrap();

            assert_eq!(response, "error command-too-long\n");
        });
    }

    #[test]
    fn ipc_server_bounds_idle_clients_and_reaps_completed_clients() {
        let runtime = Runtime::new().unwrap();
        runtime.block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("mesh.sock");
            let listener = UnixListener::bind(&path).unwrap();
            let (tx, _rx) = mpsc::unbounded_channel();
            let (shutdown_tx, shutdown_rx) = oneshot::channel();
            let server = tokio::spawn(serve_ipc(listener, tx, test_wake_handle(), shutdown_rx, 2));

            async fn request(client: &mut BufReader<tokio::net::UnixStream>) -> String {
                client.get_mut().write_all(b"unknown\n").await.unwrap();
                let mut response = String::new();
                client.read_line(&mut response).await.unwrap();
                response
            }

            let mut first = BufReader::new(tokio::net::UnixStream::connect(&path).await.unwrap());
            let mut second = BufReader::new(tokio::net::UnixStream::connect(&path).await.unwrap());
            assert_eq!(request(&mut first).await, "error unknown-command unknown\n");
            assert_eq!(
                request(&mut second).await,
                "error unknown-command unknown\n"
            );
            let mut waiting = BufReader::new(tokio::net::UnixStream::connect(&path).await.unwrap());
            waiting.get_mut().write_all(b"unknown\n").await.unwrap();
            let mut response = String::new();
            assert!(
                tokio::time::timeout(
                    std::time::Duration::from_millis(100),
                    waiting.read_line(&mut response),
                )
                .await
                .is_err()
            );
            drop(first);
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                waiting.read_line(&mut response),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(response, "error unknown-command unknown\n");
            drop(waiting);
            for _ in 0..8 {
                let mut client =
                    BufReader::new(tokio::net::UnixStream::connect(&path).await.unwrap());
                assert_eq!(
                    tokio::time::timeout(std::time::Duration::from_secs(2), request(&mut client))
                        .await
                        .unwrap(),
                    "error unknown-command unknown\n"
                );
            }
            shutdown_tx.send(()).unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), server)
                .await
                .unwrap()
                .unwrap();
        });
    }

    #[test]
    fn ipc_client_wakes_through_owned_handle_after_source_drops() {
        let runtime = Runtime::new().unwrap();
        let eventfd = test_eventfd();
        let reader = eventfd.try_clone().unwrap();
        let wake = WakeHandle::from_fd(&eventfd).unwrap();
        drop(eventfd);

        runtime.block_on(async {
            let (mut client, server) = tokio::net::UnixStream::pair().unwrap();
            let (tx, mut rx) = mpsc::unbounded_channel();
            let task = tokio::spawn(handle_ipc_client(server, tx, wake));

            client.write_all(b"shell:shutdown\n").await.unwrap();
            client.shutdown().await.unwrap();
            let mut response = String::new();
            client.read_to_string(&mut response).await.unwrap();
            task.await.unwrap().unwrap();

            assert_eq!(response, "ok\n");
            assert!(matches!(
                rx.try_recv(),
                Ok(ShellMessage::Ipc(CoreRequest::Shutdown))
            ));
            let mut counter = [0u8; 8];
            rustix::io::read(reader.as_fd(), &mut counter).unwrap();
            assert_eq!(u64::from_ne_bytes(counter), 1);
        });
    }

    #[test]
    fn lock_ipc_waits_for_and_reports_the_lock_outcome() {
        let runtime = Runtime::new().unwrap();
        runtime.block_on(async {
            for (outcome, expected) in [
                (
                    IpcLockResponse::Locked,
                    serde_json::json!({ "ok": true, "status": "locked" }),
                ),
                (
                    IpcLockResponse::Refused {
                        reason: "no PAM service".into(),
                    },
                    serde_json::json!({
                        "ok": false,
                        "status": "refused",
                        "reason": "no PAM service",
                    }),
                ),
            ] {
                let (mut client, server) = tokio::net::UnixStream::pair().unwrap();
                let (tx, mut rx) = mpsc::unbounded_channel();
                let task = tokio::spawn(handle_ipc_client(server, tx, test_wake_handle()));

                client.write_all(b"shell:lock\n").await.unwrap();
                client.shutdown().await.unwrap();
                let Some(ShellMessage::IpcLock { response }) = rx.recv().await else {
                    panic!("expected a lock IPC message");
                };
                response.send(outcome).unwrap();

                let mut line = String::new();
                client.read_to_string(&mut line).await.unwrap();
                task.await.unwrap().unwrap();
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(line.trim()).unwrap(),
                    expected
                );
            }
        });
    }

    #[test]
    fn action_ipc_names_a_surface_and_an_action_and_reports_the_outcome() {
        assert_eq!(
            parse_action_command("shell:action:@island/dynamic-island#default:launcher"),
            Some(("@island/dynamic-island#default", "launcher"))
        );
        for incomplete in ["shell:action:launcher", "shell:action::x", "shell:action:x:"] {
            assert_eq!(parse_action_command(incomplete), None, "{incomplete}");
            assert!(parse_ipc_command(incomplete).is_none(), "{incomplete}");
        }

        let runtime = Runtime::new().unwrap();
        runtime.block_on(async {
            for (outcome, expected) in [
                (
                    IpcActionResponse::Invoked {
                        surface: "@island/dynamic-island#default".into(),
                        action: "launcher".into(),
                    },
                    serde_json::json!({
                        "ok": true,
                        "status": "invoked",
                        "surface": "@island/dynamic-island#default",
                        "action": "launcher",
                    }),
                ),
                (
                    IpcActionResponse::Refused {
                        reason: "the session is locked".into(),
                    },
                    serde_json::json!({
                        "ok": false,
                        "status": "refused",
                        "reason": "the session is locked",
                    }),
                ),
            ] {
                let (mut client, server) = tokio::net::UnixStream::pair().unwrap();
                let (tx, mut rx) = mpsc::unbounded_channel();
                let task = tokio::spawn(handle_ipc_client(server, tx, test_wake_handle()));

                client.write_all(b"shell:action:bar:launcher\n").await.unwrap();
                client.shutdown().await.unwrap();
                let Some(ShellMessage::IpcAction {
                    surface,
                    action,
                    response,
                }) = rx.recv().await
                else {
                    panic!("expected an action IPC message");
                };
                assert_eq!((surface.as_str(), action.as_str()), ("bar", "launcher"));
                response.send(outcome).unwrap();

                let mut line = String::new();
                client.read_to_string(&mut line).await.unwrap();
                task.await.unwrap().unwrap();
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(line.trim()).unwrap(),
                    expected
                );
            }
        });
    }

    #[test]
    fn focus_ipc_reports_only_one_line_after_resolving_the_target() {
        let runtime = Runtime::new().unwrap();
        runtime.block_on(async {
            let (mut client, server) = tokio::net::UnixStream::pair().unwrap();
            let (tx, mut rx) = mpsc::unbounded_channel();
            let task = tokio::spawn(handle_ipc_client(server, tx, test_wake_handle()));
            client
                .write_all(b"shell:focus_surface:bad\rid\nshell:focus_surface:bar\n")
                .await
                .unwrap();
            client.shutdown().await.unwrap();
            for id in ["bad\rid", "bar"] {
                let Some(ShellMessage::IpcFocus {
                    surface_id,
                    response,
                }) = rx.recv().await
                else {
                    panic!("expected a focus IPC message");
                };
                assert_eq!(surface_id, id);
                let result = if id == "bar" {
                    IpcFocusResponse::Queued
                } else {
                    IpcFocusResponse::UnknownSurface(surface_id)
                };
                response.send(result).unwrap();
            }
            let mut lines = String::new();
            client.read_to_string(&mut lines).await.unwrap();
            task.await.unwrap().unwrap();
            assert_eq!(lines, "error unknown-surface \"bad\\rid\"\nok\n");
        });
    }

    #[test]
    fn render_path_ipc_reports_the_path_and_its_fallback_reason() {
        use mesh_core_presentation::{RenderPathReport, RenderPathState};
        let runtime = Runtime::new().unwrap();
        runtime.block_on(async {
            for (report, expected) in [
                (
                    RenderPathReport {
                        state: RenderPathState::Gpu,
                        detail: "device 0xe281".into(),
                        retry_in: None,
                        faults: 1,
                        last_fault: Some("scene worker finished no frame for 2s".into()),
                    },
                    serde_json::json!({
                        "ok": true,
                        "path": "gpu",
                        "state": "active",
                        "detail": "device 0xe281",
                        "retry_in_ms": null,
                        "faults": 1,
                        "last_fault": "scene worker finished no frame for 2s",
                        "summary": "GPU (device 0xe281; recovered from 1 fault(s), last: scene worker finished no frame for 2s)",
                    }),
                ),
                (
                    RenderPathReport {
                        state: RenderPathState::Suspended,
                        detail: "injected GPU fault".into(),
                        retry_in: Some(std::time::Duration::from_millis(1500)),
                        faults: 2,
                        last_fault: Some("injected GPU fault".into()),
                    },
                    serde_json::json!({
                        "ok": true,
                        "path": "cpu",
                        "state": "suspended",
                        "detail": "injected GPU fault",
                        "retry_in_ms": 1500,
                        "faults": 2,
                        "last_fault": "injected GPU fault",
                        "summary": "CPU/SHM (GPU suspended: injected GPU fault; retry in 1s)",
                    }),
                ),
                (
                    RenderPathReport {
                        state: RenderPathState::Unavailable,
                        detail: "MESH_RENDER_GPU=0".into(),
                        retry_in: None,
                        faults: 0,
                        last_fault: None,
                    },
                    serde_json::json!({
                        "ok": true,
                        "path": "cpu",
                        "state": "unavailable",
                        "detail": "MESH_RENDER_GPU=0",
                        "retry_in_ms": null,
                        "faults": 0,
                        "last_fault": null,
                        "summary": "CPU/SHM (MESH_RENDER_GPU=0)",
                    }),
                ),
            ] {
                let (mut client, server) = tokio::net::UnixStream::pair().unwrap();
                let (tx, mut rx) = mpsc::unbounded_channel();
                let task = tokio::spawn(handle_ipc_client(server, tx, test_wake_handle()));

                client.write_all(b"shell:render_path\n").await.unwrap();
                client.shutdown().await.unwrap();
                let Some(ShellMessage::IpcRenderPath { response }) = rx.recv().await else {
                    panic!("expected a render path IPC message");
                };
                response.send(report).unwrap();

                let mut line = String::new();
                client.read_to_string(&mut line).await.unwrap();
                task.await.unwrap().unwrap();
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(line.trim()).unwrap(),
                    expected
                );
            }
        });
    }

    #[test]
    fn health_ipc_answers_with_the_shell_threads_report_on_one_line() {
        let runtime = Runtime::new().unwrap();
        runtime.block_on(async {
            let (mut client, server) = tokio::net::UnixStream::pair().unwrap();
            let (tx, mut rx) = mpsc::unbounded_channel();
            let task = tokio::spawn(handle_ipc_client(server, tx, test_wake_handle()));

            client.write_all(b"shell:health\n").await.unwrap();
            client.shutdown().await.unwrap();
            let Some(ShellMessage::IpcHealth { response }) = rx.recv().await else {
                panic!("expected a health IPC message");
            };
            let report = serde_json::json!({
                "active_modules": 1,
                "unhealthy_count": 1,
                "modules": [{ "module_id": "@test/a", "reason": "line one\nline two" }],
                "interfaces": [],
            });
            response.send(report.clone()).unwrap();

            let mut answer = String::new();
            client.read_to_string(&mut answer).await.unwrap();
            task.await.unwrap().unwrap();
            assert_eq!(answer.lines().count(), 1);
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(answer.trim()).unwrap(),
                report
            );
        });
    }

    #[test]
    fn profile_switch_ipc_waits_for_and_serializes_typed_acknowledgement() {
        let runtime = Runtime::new().unwrap();
        runtime.block_on(async {
            let (mut client, server) = tokio::net::UnixStream::pair().unwrap();
            let (tx, mut rx) = mpsc::unbounded_channel();
            let task = tokio::spawn(handle_ipc_client(server, tx, test_wake_handle()));

            client
                .write_all(b"shell:switch_profile:work\n")
                .await
                .unwrap();
            client.shutdown().await.unwrap();
            let message = rx.recv().await.unwrap();
            let ShellMessage::IpcProfileSwitch {
                profile_id,
                response,
            } = message
            else {
                panic!("expected a profile switch IPC message");
            };
            assert_eq!(profile_id.as_deref(), Some("work"));
            response
                .send(IpcProfileSwitchResponse::Committed {
                    profile_id: "work".into(),
                    generation: 42,
                })
                .unwrap();

            let mut response = String::new();
            client.read_to_string(&mut response).await.unwrap();
            task.await.unwrap().unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(response.trim()).unwrap(),
                serde_json::json!({
                    "ok": true,
                    "status": "committed",
                    "profile_id": "work",
                    "generation": 42,
                })
            );
        });
    }

    #[test]
    fn ipc_parses_surface_role_commands() {
        assert!(matches!(
            parse_ipc_command("shell:promote_surface:@mesh/settings"),
            Some(CoreRequest::SetSurfaceRole { surface_id, role })
                if surface_id == "@mesh/settings"
                    && role == mesh_core_wayland::SurfaceRole::Window
        ));
        assert!(matches!(
            parse_ipc_command("shell:demote_surface:@mesh/settings"),
            Some(CoreRequest::SetSurfaceRole { surface_id, role })
                if surface_id == "@mesh/settings"
                    && role == mesh_core_wayland::SurfaceRole::Layer
        ));
        assert!(matches!(
            parse_ipc_command("shell:toggle_surface_role:@mesh/settings"),
            Some(CoreRequest::ToggleSurfaceRole { surface_id })
                if surface_id == "@mesh/settings"
        ));
        // `shell:toggle_surface:` must keep meaning visibility, not role — the
        // role verbs are a longer prefix and must not shadow it.
        assert!(matches!(
            parse_ipc_command("shell:toggle_surface:@mesh/settings"),
            Some(CoreRequest::ToggleSurface { .. })
        ));
        assert!(parse_ipc_command("shell:promote_surface").is_none());
        assert!(matches!(
            parse_ipc_command("shell:switch_profile:work"),
            Some(CoreRequest::SwitchProfile { profile_id }) if profile_id == "work"
        ));
        assert!(parse_ipc_command("shell:switch_profile:").is_none());
    }
}
