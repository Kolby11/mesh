pub mod lifecycle;
/// Module manifest, lifecycle, and loading for MESH.
pub mod manifest;
pub mod package;

pub use lifecycle::{
    MissingDependency, ModuleHealthRecord, ModuleHealthState, ModuleInstance, ModuleState,
    module_health_revision,
};
pub use manifest::{
    AccessibilitySection, ActionContribution, ComponentExport, DependencyGraphError, ExportsSection,
    ExtensionPointContribution, HostedExtensionPoint, IconRequirementsSection, KeybindAction,
    KeybindScope, KeybindTrigger, KeybindTriggerKind, KeybindsSection, LoadedManifest,
    LocalizedText, Manifest, ManifestSource, ModuleSection, ModuleType, ProvidedInterface,
    ServiceSection, validate_module_dependency_graph,
};
pub use package::{ModuleManifestError, RootModuleGraphManifest};
