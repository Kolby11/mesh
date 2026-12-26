//! The one sound the shell itself asks for: `desktop-login`. Every other cue
//! is chosen by the `mesh.sounds` provider from the services it observes, and
//! which file plays is the sound theme's choice (docs/spec/13-sounds.md).

use super::Shell;
use mesh_core_capability::CapabilitySet;
use std::time::{Duration, Instant};

/// How long after the shell starts `mesh.sounds` may become ready and still
/// play the login cue: one full readiness deadline and its retry.
pub(super) const STARTUP_SOUND_WINDOW: Duration = Duration::from_secs(60);

const SOUNDS_INTERFACE: &str = "mesh.sounds";

impl Shell {
    /// Play the login cue once, when the sounds provider first becomes ready.
    /// No provider accepts commands before the first loop turn.
    pub(super) fn play_due_startup_sound(&mut self, interface: &str) {
        if interface != SOUNDS_INTERFACE {
            return;
        }
        let in_time = self
            .core
            .startup_sound_until
            .take()
            .is_some_and(|until| Instant::now() < until);
        if !in_time {
            return;
        }
        let result = self.dispatch_service_command(
            SOUNDS_INTERFACE,
            "play",
            &serde_json::json!({ "cue": "desktop-login" }),
            "@mesh/shell",
            &CapabilitySet::from_ids(["service.sounds.play".to_owned()]),
        );
        if result["ok"] != true {
            tracing::warn!(%result, "the startup sound could not be played");
        }
    }
}
