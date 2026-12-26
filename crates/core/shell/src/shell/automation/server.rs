//! The automation socket's connection tasks. A task frames, parses and writes
//! for one client and never touches shell state; the shell thread only sends
//! into channels, so a client that stops reading cannot stall it.

use super::protocol::{self, RpcError, RpcResult};
use crate::shell::WakeHandle;
use crate::shell::ipc::{BoundSocket, IpcServerHandle, bind_private_socket, current_uid};
use crate::shell::types::ShellMessage;
use serde_json::{Value, json};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;

const MAX_CLIENTS: usize = 16;
const MAX_REQUEST_BYTES: usize = 1024 * 1024;
/// Notifications a client may fall behind by before newer ones are dropped.
const OUTBOX_CAPACITY: usize = 64;
/// A client that accepts no bytes for this long is disconnected.
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);

/// What a connection task tells the shell thread.
pub(in crate::shell) enum Inbound {
    Connected {
        connection: u64,
        /// Executable name of the peer process, for display only.
        process: Option<String>,
        outbox: Outbox,
    },
    Request {
        connection: u64,
        method: String,
        params: Value,
        /// Dropping it answers `shutting_down`.
        respond: oneshot::Sender<RpcResult>,
    },
    Disconnected {
        connection: u64,
    },
}

/// Parameters may carry a token or typed text, so they are never printed.
impl std::fmt::Debug for Inbound {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connected { connection, .. } => write!(formatter, "Connected({connection})"),
            Self::Request {
                connection, method, ..
            } => write!(formatter, "Request({connection}, {method})"),
            Self::Disconnected { connection } => write!(formatter, "Disconnected({connection})"),
        }
    }
}

/// The shell thread's end of a client's notification queue.
#[derive(Debug, Clone)]
pub(in crate::shell) struct Outbox {
    queue: mpsc::Sender<(&'static str, Value)>,
    dropped: Arc<AtomicU64>,
}

impl Outbox {
    pub(in crate::shell) fn channel() -> (Self, mpsc::Receiver<(&'static str, Value)>) {
        let (queue, receiver) = mpsc::channel(OUTBOX_CAPACITY);
        (
            Self {
                queue,
                dropped: Arc::default(),
            },
            receiver,
        )
    }

    /// Queue a notification without blocking; a full queue counts it as
    /// dropped, which the client is told once it reads again.
    pub(super) fn notify(&self, method: &'static str, params: Value) {
        if self.queue.try_send((method, params)).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Start serving `path`. Fails without serving when the directory is not
/// private to this user.
pub(in crate::shell) fn spawn_automation_server(
    runtime: &Runtime,
    path: PathBuf,
    tx: mpsc::UnboundedSender<ShellMessage>,
    wake: WakeHandle,
) -> Result<IpcServerHandle, std::io::Error> {
    if let Some(parent) = path.parent() {
        prepare_private_dir(parent)?;
    }
    let (listener, socket): (UnixListener, BoundSocket) = bind_private_socket(runtime, &path)?;
    tracing::info!("listening for automation clients on {}", path.display());
    Ok(IpcServerHandle::spawn(runtime, socket, move |shutdown| {
        serve(listener, tx, wake, shutdown)
    }))
}

/// Create `dir` with mode 0700, or accept it when it already is a directory
/// only this user can enter.
fn prepare_private_dir(dir: &Path) -> Result<(), std::io::Error> {
    match std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
    {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    let metadata = std::fs::symlink_metadata(dir)?;
    let private = metadata.is_dir()
        && metadata.uid() == current_uid()
        && metadata.permissions().mode() & 0o077 == 0;
    if private {
        return Ok(());
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        format!(
            "refusing automation directory {}: it must be a directory only its owner can enter",
            dir.display()
        ),
    ))
}

async fn serve(
    listener: UnixListener,
    tx: mpsc::UnboundedSender<ShellMessage>,
    wake: WakeHandle,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut clients = JoinSet::new();
    let mut next_connection = 1;
    loop {
        tokio::select! {
            _ = &mut shutdown => {
                clients.abort_all();
                while clients.join_next().await.is_some() {}
                break;
            }
            Some(_) = clients.join_next(), if !clients.is_empty() => {}
            accepted = listener.accept(), if clients.len() < MAX_CLIENTS => {
                let stream = match accepted {
                    Ok((stream, _)) => stream,
                    Err(error) => {
                        tracing::warn!("automation accept failed: {error}");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                };
                let peer = stream.peer_cred();
                if !peer.as_ref().is_ok_and(|peer| peer.uid() == current_uid()) {
                    tracing::warn!("refused an automation client of another user");
                    continue;
                }
                let process = peer.ok().and_then(|peer| peer.pid()).and_then(process_name);
                let shell = ShellEnd { connection: next_connection, tx: tx.clone(), wake: wake.clone() };
                next_connection += 1;
                clients.spawn(async move {
                    if let Err(error) = serve_client(stream, shell, process).await {
                        tracing::debug!("automation client ended: {error}");
                    }
                });
            }
        }
    }
}

fn process_name(pid: i32) -> Option<String> {
    let executable = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let name = executable.file_name()?.to_string_lossy();
    Some(format!("{name} ({pid})"))
}

/// A connection's way to the shell thread. Dropping it reports the client
/// gone, also when its task is aborted.
struct ShellEnd {
    connection: u64,
    tx: mpsc::UnboundedSender<ShellMessage>,
    wake: WakeHandle,
}

impl ShellEnd {
    fn send(&self, inbound: Inbound) -> bool {
        let sent = self.tx.send(ShellMessage::Automation(inbound)).is_ok();
        self.wake.wake();
        sent
    }
}

impl Drop for ShellEnd {
    fn drop(&mut self) {
        self.send(Inbound::Disconnected {
            connection: self.connection,
        });
    }
}

async fn serve_client(
    stream: UnixStream,
    shell: ShellEnd,
    process: Option<String>,
) -> std::io::Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);
    let (outbox, mut notifications) = Outbox::channel();
    let dropped = outbox.dropped.clone();
    shell.send(Inbound::Connected {
        connection: shell.connection,
        process,
        outbox,
    });

    let mut line = Vec::new();
    loop {
        tokio::select! {
            Some((method, params)) = notifications.recv() => {
                write_notification(&mut writer, method, &params, &dropped).await?;
            }
            read = read_line(&mut reader, &mut line) => {
                match read? {
                    LineRead::End => return Ok(()),
                    LineRead::TooLong => {
                        let error = RpcError::new(
                            protocol::INVALID_REQUEST,
                            "invalid_request",
                            format!("a message is at most {MAX_REQUEST_BYTES} bytes"),
                        );
                        write(&mut writer, &protocol::response_line(&Value::Null, &Err(error))).await?;
                        return Ok(());
                    }
                    LineRead::Line => {}
                }
                let message = std::mem::take(&mut line);
                if message.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                let request = match protocol::parse_request(&message) {
                    Ok(request) => request,
                    Err((id, error)) => {
                        write(&mut writer, &protocol::response_line(&id, &Err(error))).await?;
                        continue;
                    }
                };
                let (respond, mut answer) = oneshot::channel();
                shell.send(Inbound::Request {
                    connection: shell.connection,
                    method: request.method,
                    params: request.params,
                    respond,
                });
                let result = loop {
                    tokio::select! {
                        result = &mut answer => break result,
                        Some((method, params)) = notifications.recv() => {
                            write_notification(&mut writer, method, &params, &dropped).await?;
                        }
                    }
                }
                .unwrap_or_else(|_| Err(RpcError::shutting_down()));
                if let Some(id) = request.id {
                    write(&mut writer, &protocol::response_line(&id, &result)).await?;
                }
            }
        }
    }
}

async fn write_notification(
    writer: &mut (impl AsyncWriteExt + Unpin),
    method: &str,
    params: &Value,
    dropped: &AtomicU64,
) -> std::io::Result<()> {
    write(writer, &protocol::notification_line(method, params)).await?;
    match dropped.swap(0, Ordering::Relaxed) {
        0 => Ok(()),
        count => {
            let params = json!({ "channel": "events.dropped", "data": { "count": count } });
            write(
                writer,
                &protocol::notification_line("automation.event", &params),
            )
            .await
        }
    }
}

async fn write(writer: &mut (impl AsyncWriteExt + Unpin), line: &str) -> std::io::Result<()> {
    tokio::time::timeout(WRITE_TIMEOUT, writer.write_all(line.as_bytes()))
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "client stopped reading"))?
}

#[derive(Debug, PartialEq)]
enum LineRead {
    Line,
    TooLong,
    End,
}

/// Append to `line` until its newline. Cancel-safe: bytes already taken stay
/// in `line` for the next call.
async fn read_line(
    reader: &mut BufReader<impl AsyncRead + Unpin>,
    line: &mut Vec<u8>,
) -> std::io::Result<LineRead> {
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(LineRead::End);
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let taken = newline.unwrap_or(available.len());
        if line.len() + taken > MAX_REQUEST_BYTES {
            return Ok(LineRead::TooLong);
        }
        line.extend_from_slice(&available[..taken]);
        reader.consume(taken + usize::from(newline.is_some()));
        if newline.is_some() {
            return Ok(LineRead::Line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime() -> Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn a_directory_others_can_enter_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let open = dir.path().join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(prepare_private_dir(&open).is_err());

        let fresh = dir.path().join("mesh");
        prepare_private_dir(&fresh).unwrap();
        let mode = std::fs::metadata(&fresh).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        prepare_private_dir(&fresh).unwrap();

        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&fresh, &link).unwrap();
        assert!(prepare_private_dir(&link).is_err());
    }

    #[test]
    fn a_line_is_reassembled_and_bounded() {
        runtime().block_on(async {
            let mut reader = BufReader::with_capacity(4, &b"hello world\nrest"[..]);
            let mut line = Vec::new();
            assert_eq!(
                read_line(&mut reader, &mut line).await.unwrap(),
                LineRead::Line
            );
            assert_eq!(line, b"hello world");
            line.clear();
            assert_eq!(
                read_line(&mut reader, &mut line).await.unwrap(),
                LineRead::End
            );

            let long = vec![b'x'; MAX_REQUEST_BYTES + 1];
            let mut reader = BufReader::new(&long[..]);
            line.clear();
            assert_eq!(
                read_line(&mut reader, &mut line).await.unwrap(),
                LineRead::TooLong
            );
        });
    }

    #[test]
    fn requests_reach_the_shell_and_a_full_outbox_never_blocks_it() {
        runtime().block_on(async {
            let (client, server) = UnixStream::pair().unwrap();
            let (tx, mut rx) = mpsc::unbounded_channel();
            let end = ShellEnd {
                connection: 3,
                tx,
                wake: WakeHandle::testing(),
            };
            let task = tokio::spawn(serve_client(server, end, None));
            let Some(ShellMessage::Automation(Inbound::Connected { outbox, .. })) = rx.recv().await
            else {
                panic!("the connection is announced first");
            };

            let (reader, mut writer) = client.into_split();
            let mut lines = BufReader::new(reader).lines();
            writer
                .write_all(b"bad\n{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"m\"}\n")
                .await
                .unwrap();
            let error: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(error["error"]["code"], protocol::PARSE_ERROR);
            let Some(ShellMessage::Automation(Inbound::Request {
                method, respond, ..
            })) = rx.recv().await
            else {
                panic!("the request follows");
            };
            assert_eq!(method, "m");
            respond.send(Ok(json!({ "done": true }))).unwrap();
            let answer: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(answer["result"]["done"], true);

            let payload = json!("x".repeat(64 * 1024));
            for _ in 0..OUTBOX_CAPACITY * 4 {
                outbox.notify("automation.event", payload.clone());
            }
            let mut told = false;
            while !told {
                let line = lines.next_line().await.unwrap().unwrap();
                told = line.contains("events.dropped");
            }

            drop((lines, writer));
            // Ends with an error when notifications were still being written.
            let _ = task.await.unwrap();
            assert!(matches!(
                rx.recv().await,
                Some(ShellMessage::Automation(Inbound::Disconnected {
                    connection: 3
                }))
            ));
        });
    }
}
