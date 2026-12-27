//! Renderer-neutral contracts emitted by frontend components.
//!
//! This crate deliberately does not know about Wayland, paint buffers, debug
//! backends, or package storage. A frontend instance produces typed effects
//! with the identity and capability proof of its caller; a host adapter owns
//! the policy-specific lowering of those effects into shell operations.

use mesh_core_capability::{Capability, CapabilityCatalog, CapabilitySet};
use serde_json::Value;

/// A renderer-neutral sink for effects produced by a frontend runtime.
///
/// Shells implement this contract with an adapter that supplies the concrete
/// request queue and policy. The ABI does not expose that queue or its policy
/// specific request variants to compiler-facing callers.
pub trait FrontendEffectSink {
    type Request;
    type Error;

    fn publish(&mut self, effect: ScopedFrontendEffect) -> Result<Self::Request, Self::Error>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectSource {
    pub module_id: String,
    pub instance_id: Option<String>,
}

impl EffectSource {
    pub fn new(module_id: impl Into<String>, instance_id: Option<String>) -> Self {
        Self {
            module_id: module_id.into(),
            instance_id,
        }
    }
}

/// The catalog/runtime inputs against which one frontend effect was produced.
/// Effects may only be lowered while the host is still at this exact pair of
/// revisions; a later catalog or runtime publication makes the effect stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrontendEffectRevision {
    catalog: u64,
    runtime: u64,
}

impl FrontendEffectRevision {
    pub const fn new(catalog: u64, runtime: u64) -> Self {
        Self { catalog, runtime }
    }

    pub const fn catalog(&self) -> u64 {
        self.catalog
    }

    pub const fn runtime(&self) -> u64 {
        self.runtime
    }
}

/// The immutable authority attached to all effects from one frontend caller.
/// Capabilities are retained here rather than copied into individual effect
/// variants, so adapters cannot accidentally authorize an unscoped payload.
#[derive(Debug, Clone)]
pub struct EffectScope {
    source: EffectSource,
    capabilities: CapabilitySet,
    revision: Option<FrontendEffectRevision>,
}

impl EffectScope {
    pub fn new(source: EffectSource, capabilities: CapabilitySet) -> Self {
        Self {
            source,
            capabilities,
            revision: None,
        }
    }

    pub fn with_revision(mut self, revision: FrontendEffectRevision) -> Self {
        self.revision = Some(revision);
        self
    }

    pub fn source(&self) -> &EffectSource {
        &self.source
    }

    pub fn capabilities(&self) -> &CapabilitySet {
        &self.capabilities
    }

    pub const fn revision(&self) -> Option<FrontendEffectRevision> {
        self.revision
    }

    /// Service effects pass: the shell authorizes each call at dispatch
    /// against the interface contract's per-method capabilities, which this
    /// layer cannot see.
    pub fn authorize(&self, effect: &FrontendEffect) -> Result<(), EffectRejection> {
        if matches!(effect, FrontendEffect::Service(_)) {
            return Ok(());
        }
        let required = effect.required_capabilities();
        if required
            .iter()
            .any(|capability| self.capabilities.is_granted(capability))
        {
            return Ok(());
        }

        Err(EffectRejection::MissingCapability {
            module_id: self.source.module_id.clone(),
            effect: effect.kind().to_owned(),
            required: required
                .iter()
                .map(|capability| capability.id().to_owned())
                .collect(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct ScopedFrontendEffect {
    pub scope: EffectScope,
    pub effect: FrontendEffect,
}

impl ScopedFrontendEffect {
    pub fn new(scope: EffectScope, effect: FrontendEffect) -> Self {
        Self { scope, effect }
    }

    pub fn authorize(&self) -> Result<(), EffectRejection> {
        self.scope.authorize(&self.effect)
    }

    pub fn with_revision(mut self, revision: FrontendEffectRevision) -> Self {
        self.scope = self.scope.with_revision(revision);
        self
    }

    pub const fn revision(&self) -> Option<FrontendEffectRevision> {
        self.scope.revision()
    }

    pub fn authorize_at(&self, expected: FrontendEffectRevision) -> Result<(), EffectRejection> {
        let Some(actual) = self.revision() else {
            return Err(EffectRejection::MissingRevision {
                effect: self.effect.kind().to_owned(),
            });
        };
        if actual != expected {
            return Err(EffectRejection::StaleRevision {
                effect: self.effect.kind().to_owned(),
                expected_catalog: expected.catalog(),
                expected_runtime: expected.runtime(),
                actual_catalog: actual.catalog(),
                actual_runtime: actual.runtime(),
            });
        }
        self.authorize()
    }
}

#[derive(Debug, Clone)]
pub struct FrontendEffectBatch {
    pub scope: EffectScope,
    pub effects: Vec<FrontendEffect>,
}

impl FrontendEffectBatch {
    pub fn new(scope: EffectScope, effects: Vec<FrontendEffect>) -> Self {
        Self { scope, effects }
    }

    pub fn into_scoped(self) -> impl Iterator<Item = ScopedFrontendEffect> {
        let scope = self.scope;
        self.effects
            .into_iter()
            .map(move |effect| ScopedFrontendEffect::new(scope.clone(), effect))
    }
}

#[derive(Debug, Clone)]
pub enum FrontendEffect {
    Surface(SurfaceEffect),
    Service(ServiceEffect),
    SetLocale { locale: String },
    /// `h12`, `h23`, or `None` for the locale's own convention.
    SetHourCycle { hour_cycle: Option<String> },
    /// A calendar's leading weekday, or `None` to remove the override.
    SetFirstDay { first_day: Option<String> },
    WriteClipboard { text: String },
    Debug(DebugEffect),
}

impl FrontendEffect {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Surface(effect) => effect.kind(),
            Self::Service(effect) => effect.kind(),
            Self::SetLocale { .. } => "set-locale",
            Self::SetHourCycle { .. } => "set-hour-cycle",
            Self::SetFirstDay { .. } => "set-first-day",
            Self::WriteClipboard { .. } => "write-clipboard",
            Self::Debug(effect) => effect.kind(),
        }
    }

    fn required_capabilities(&self) -> Vec<Capability> {
        match self {
            Self::Surface(_) => vec![Capability::new("shell.surface")],
            Self::Service(_) => Vec::new(),
            Self::SetLocale { .. } | Self::SetHourCycle { .. } | Self::SetFirstDay { .. } => {
                vec![Capability::new("locale.write")]
            }
            Self::WriteClipboard { .. } => vec![Capability::new("shell.clipboard.write")],
            Self::Debug(_) => vec![
                CapabilityCatalog::builtin()
                    .capability("service.debug.control")
                    .expect("debug effects must use a cataloged capability"),
            ],
        }
    }
}

#[derive(Debug, Clone)]
pub enum SurfaceEffect {
    Toggle {
        surface_id: String,
    },
    Show {
        surface_id: String,
    },
    Hide {
        surface_id: String,
    },
    HidePopover {
        surface_id: String,
        defer_for_hover_bridge: bool,
    },
    SetRole {
        surface_id: String,
        role: SurfaceRole,
    },
    ToggleRole {
        surface_id: String,
    },
    SetChildRole {
        surface_id: String,
        node_key: String,
        role: SurfaceRole,
    },
    Position {
        surface_id: String,
        margin_top: i32,
        margin_left: i32,
    },
    ActivatePopover {
        surface_id: String,
        trigger_surface: String,
        trigger_key: String,
        focus: bool,
    },
}

impl SurfaceEffect {
    fn kind(&self) -> &'static str {
        match self {
            Self::Toggle { .. } => "toggle-surface",
            Self::Show { .. } => "show-surface",
            Self::Hide { .. } => "hide-surface",
            Self::HidePopover { .. } => "hide-popover",
            Self::SetRole { .. } => "set-surface-role",
            Self::ToggleRole { .. } => "toggle-surface-role",
            Self::SetChildRole { .. } => "set-child-surface-role",
            Self::Position { .. } => "position-surface",
            Self::ActivatePopover { .. } => "activate-popover",
        }
    }
}

#[derive(Debug, Clone)]
pub enum ServiceEffect {
    Call {
        interface: String,
        command: String,
        payload: Value,
        call_id: u64,
        instance_id: String,
    },
    Cancel {
        interface: String,
        call_id: u64,
        instance_id: String,
    },
}

impl ServiceEffect {
    fn kind(&self) -> &'static str {
        match self {
            Self::Call { .. } => "service-call",
            Self::Cancel { .. } => "service-cancel",
        }
    }
}

#[derive(Debug, Clone)]
pub enum DebugEffect {
    ToggleOverlay,
    ToggleLayoutBounds,
    ToggleElementPicker,
    OpenSource { path: String, line: u32 },
    ToggleProfiling,
    RunBenchmark { scenario_id: String },
}

impl DebugEffect {
    fn kind(&self) -> &'static str {
        match self {
            Self::ToggleOverlay => "debug-overlay",
            Self::ToggleLayoutBounds => "debug-layout-bounds",
            Self::ToggleElementPicker => "debug-element-picker",
            Self::OpenSource { .. } => "debug-source",
            Self::ToggleProfiling => "debug-profiling",
            Self::RunBenchmark { .. } => "debug-benchmark",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceRole {
    Layer,
    Window,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EffectRejection {
    #[error("frontend effect '{effect}' from '{module_id}' requires one of {required:?}")]
    MissingCapability {
        module_id: String,
        effect: String,
        required: Vec<String>,
    },
    #[error("frontend effect '{effect}' has no catalog/runtime revision")]
    MissingRevision { effect: String },
    #[error(
        "frontend effect '{effect}' is stale: expected catalog/runtime {expected_catalog}/{expected_runtime}, got {actual_catalog}/{actual_runtime}"
    )]
    StaleRevision {
        effect: String,
        expected_catalog: u64,
        expected_runtime: u64,
        actual_catalog: u64,
        actual_runtime: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_effects_are_authorized_by_the_scope_not_the_variant() {
        let capabilities = CapabilitySet::from_ids(["shell.surface"]);
        let effect = ScopedFrontendEffect::new(
            EffectScope::new(EffectSource::new("@mesh/panel", None), capabilities),
            FrontendEffect::Surface(SurfaceEffect::Show {
                surface_id: "@mesh/panel".into(),
            }),
        );

        assert!(effect.authorize().is_ok());
    }

    #[test]
    fn service_effects_are_left_to_contract_authorization_at_dispatch() {
        let effect = ScopedFrontendEffect::new(
            EffectScope::new(
                EffectSource::new("@mesh/dock", None),
                CapabilitySet::from_ids(["service.apps.launch"]),
            ),
            FrontendEffect::Service(ServiceEffect::Call {
                interface: "mesh.apps".into(),
                command: "activate".into(),
                payload: serde_json::json!({ "id": "kitty" }),
                call_id: 1,
                instance_id: "dock".into(),
            }),
        );

        assert_eq!(effect.authorize(), Ok(()));
    }

    #[test]
    fn first_day_writes_require_locale_write_at_dispatch() {
        let effect = |grant| {
            ScopedFrontendEffect::new(
                EffectScope::new(
                    EffectSource::new("@mesh/clock", None),
                    CapabilitySet::from_ids([grant]),
                ),
                FrontendEffect::SetFirstDay {
                    first_day: Some("saturday".into()),
                },
            )
        };
        assert_eq!(
            effect("locale.read").authorize(),
            Err(EffectRejection::MissingCapability {
                module_id: "@mesh/clock".into(),
                effect: "set-first-day".into(),
                required: vec!["locale.write".into()],
            })
        );
        assert!(effect("locale.write").authorize().is_ok());
    }

    #[test]
    fn debug_effects_require_control_capability() {
        let read_only = ScopedFrontendEffect::new(
            EffectScope::new(
                EffectSource::new("@mesh/debug-inspector", None),
                CapabilitySet::from_ids(["service.debug.read"]),
            ),
            FrontendEffect::Debug(DebugEffect::ToggleOverlay),
        );
        assert_eq!(
            read_only.authorize(),
            Err(EffectRejection::MissingCapability {
                module_id: "@mesh/debug-inspector".into(),
                effect: "debug-overlay".into(),
                required: vec!["service.debug.control".into()],
            })
        );

        let control = ScopedFrontendEffect::new(
            EffectScope::new(
                EffectSource::new("@mesh/debug-inspector", None),
                CapabilitySet::from_ids(["service.debug.control"]),
            ),
            FrontendEffect::Debug(DebugEffect::ToggleOverlay),
        );
        assert!(control.authorize().is_ok());
    }

    #[test]
    fn revisioned_effects_reject_obsolete_catalog_or_runtime_inputs() {
        let capabilities = CapabilitySet::from_ids(["shell.surface"]);
        let effect = ScopedFrontendEffect::new(
            EffectScope::new(EffectSource::new("@mesh/panel", None), capabilities)
                .with_revision(FrontendEffectRevision::new(4, 9)),
            FrontendEffect::Surface(SurfaceEffect::Show {
                surface_id: "@mesh/panel".into(),
            }),
        );

        assert_eq!(
            effect.authorize_at(FrontendEffectRevision::new(5, 9)),
            Err(EffectRejection::StaleRevision {
                effect: "show-surface".into(),
                expected_catalog: 5,
                expected_runtime: 9,
                actual_catalog: 4,
                actual_runtime: 9,
            })
        );
        assert!(
            effect
                .authorize_at(FrontendEffectRevision::new(4, 9))
                .is_ok()
        );
    }
}
