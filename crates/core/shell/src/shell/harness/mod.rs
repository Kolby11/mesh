//! Component tests that module authors run with `mesh-shell test`.
//!
//! A [`ComponentHarness`] mounts one module in a real [`Shell`] over a private
//! configuration directory, with the testing presentation backend, no backend
//! providers, stand-in services and a held clock. Tests reach the component
//! only as a user or a provider would: through its semantic tree, element
//! actions, service state and the service calls it makes.

mod stand_ins;

pub use stand_ins::{RecordedServiceCall, RecordedSurfaceRequest, ServiceStandIns};

#[cfg(any(test, feature = "harness"))]
mod accessibility;
#[cfg(any(test, feature = "harness"))]
mod accessibility_check;
#[cfg(any(test, feature = "harness"))]
mod component;
#[cfg(any(test, feature = "harness"))]
mod installation;
#[cfg(any(test, feature = "harness"))]
mod luau;
#[cfg(any(test, feature = "harness"))]
mod measure;
#[cfg(any(test, feature = "harness"))]
mod pixels;
#[cfg(any(test, feature = "harness"))]
mod profiles;
#[cfg(any(test, feature = "harness"))]
mod query;

#[cfg(any(test, feature = "harness"))]
pub use accessibility_check::{AccessibilityIssue, AccessibilityReport, check_accessibility};
#[cfg(any(test, feature = "harness"))]
pub use mesh_core_interaction::AccessibilitySeverity;
#[cfg(any(test, feature = "harness"))]
pub use component::{
    ComponentHarness, DEFAULT_OUTPUT, HarnessError, MountOptions, OutputSize, PointerAction,
    PopupInfo, SafeAreaOptions,
};
#[cfg(any(test, feature = "harness"))]
pub use luau::{TestOutcome, TestReport, UPDATE_IMAGES_ENV, run_module_tests};
#[cfg(any(test, feature = "harness"))]
pub use measure::{Measurement, Sample, Spread};
#[cfg(any(test, feature = "harness"))]
pub use pixels::{Image, ImageDiff};
#[cfg(any(test, feature = "harness"))]
pub use profiles::{
    ProfileCheckResult, ProfileDiagnostic, ProfileVariantResult, ProfilesDoctorReport,
    check_profiles,
};
#[cfg(any(test, feature = "harness"))]
pub use query::{ElementQuery, ElementSnapshot};
