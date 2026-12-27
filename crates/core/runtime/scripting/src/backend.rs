mod child_spawn;
mod command;
mod dbus_call;
mod dbus_serve;
mod errors;
mod event;
mod exec;
mod exec_stream;
mod host_events;
mod host_sources;
mod http;
mod idle_inhibition;
mod launch_app;
mod logging;
mod pipewire_source;
mod process;
mod runtime;
mod state;
mod storage_handoff;
mod task_io;
mod wayland_source;
mod wayland_workspace;

pub const MIN_POLL_INTERVAL_MS: u64 = 50;

pub use command::{
    BackendCommandArgument, BackendCommandOutcome, BackendCommandRegistry, BackendCommandRun,
    BackendCommandSpec,
};
pub use errors::BackendScriptError;
pub use idle_inhibition::IdleInhibition;
pub use event::{BackendEventRegistry, BackendEventSpec};
pub use exec_stream::{
    StreamEvent, StreamEventKind, StreamExitStatus, StreamHandle, StreamId, StreamLine,
    StreamState, StreamStatus,
};
pub use host_sources::{
    SOCKET_CAPABILITY, WATCH_CAPABILITY, WATCH_MODIFIED_LINE, socket_stream_program, watch_program,
};
pub use runtime::{
    BackendScriptContext, BackendScriptEvent, BackendTaskRun, HEALTH_REPORT_EVENT,
    ServiceObservation,
};
pub use state::BackendState;
pub use storage_handoff::{BackendStorage, BackendStorageSession};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod tray_tests;

#[cfg(test)]
mod hyprland_config_tests;
