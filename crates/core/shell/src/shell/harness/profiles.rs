//! Boots every shipped profile in a private headless shell and verifies that
//! all visible roots render cleanly with no recovery fallback, error
//! placeholders, or template/runtime errors — in both 24-hour (`h23`) and
//! 12-hour (`h12`) hour cycles.

use super::component::{
    DEFAULT_OUTPUT, EnvOverride, FRAME, HarnessError, MAX_SETTLE_RENDERS, TEST_OUTPUT_ID,
    relative_path,
};
use super::stand_ins::ServiceStandIns;
use crate::shell::{CoreEvent, Shell, ShellRunError, SourcedRequest};
use mesh_core_diagnostics::{DiagnosticCategory, IssueSeverity};
use mesh_core_scripting::clock::ManualClock;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

const HOUR_CYCLES: &[&str] = &["h23", "h12"];

/// One active diagnostic recorded while booting a profile variant.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ProfileDiagnostic {
    pub module_id: String,
    pub instance_id: String,
    pub category: String,
    pub severity: String,
    pub code: String,
    pub message: String,
}

/// Verification result for one profile under one hour cycle (`h23` or `h12`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ProfileVariantResult {
    pub hour_cycle: String,
    pub passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_reason: Option<String>,
    pub root_count: usize,
    pub visible_roots: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub error_placeholders: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub template_errors: Vec<ProfileDiagnostic>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub runtime_errors: Vec<ProfileDiagnostic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Verification result for one shipped profile across all checked variants.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ProfileCheckResult {
    pub profile: String,
    pub passed: bool,
    pub variants: Vec<ProfileVariantResult>,
}

/// Aggregate report returned by `mesh-shell doctor --profiles`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ProfilesDoctorReport {
    pub config_dir: PathBuf,
    pub passed: usize,
    pub failed: usize,
    pub profiles: Vec<ProfileCheckResult>,
}

/// Discover every `*.json` profile under `<graph_path parent>/profiles/` and
/// boot each one in a private testing shell under both `h23` and `h12` hour
/// cycles.
pub fn check_profiles(graph_path: &Path) -> Result<ProfilesDoctorReport, HarnessError> {
    let ProfileSandbox {
        config_dir,
        profile_ids,
        sandbox_config,
        _dir,
    } = ProfileSandbox::prepare(graph_path)?;

    let _locale_preferences = LocalePreferencesGuard::capture();
    let mut results = Vec::with_capacity(profile_ids.len());
    let mut passed = 0usize;
    let mut failed = 0usize;

    for profile in profile_ids {
        let mut variants = Vec::with_capacity(HOUR_CYCLES.len());
        for &hour_cycle in HOUR_CYCLES {
            variants.push(check_profile_variant(
                &sandbox_config,
                &profile,
                hour_cycle,
            ));
        }
        let profile_passed = variants.iter().all(|variant| variant.passed);
        if profile_passed {
            passed += 1;
        } else {
            failed += 1;
        }
        results.push(ProfileCheckResult {
            profile,
            passed: profile_passed,
            variants,
        });
    }

    Ok(ProfilesDoctorReport {
        config_dir,
        passed,
        failed,
        profiles: results,
    })
}

/// A private copy of a graph's configuration directory, so booting a profile
/// writes nothing to the real one.
pub(super) struct ProfileSandbox {
    pub(super) config_dir: PathBuf,
    /// Every profile, sorted.
    pub(super) profile_ids: Vec<String>,
    pub(super) sandbox_config: PathBuf,
    _dir: tempfile::TempDir,
}

impl ProfileSandbox {
    pub(super) fn prepare(graph_path: &Path) -> Result<Self, HarnessError> {
        let config_dir = graph_path
            .parent()
            .ok_or_else(|| HarnessError::Setup(format!("{} has no parent", graph_path.display())))?
            .to_path_buf();
        let profiles_dir = config_dir.join("profiles");
        let mut profile_ids = discover_profiles(&profiles_dir)?;
        profile_ids.sort();
        let dir = tempfile::Builder::new()
            .prefix("mesh-doctor-profiles-")
            .tempdir()
            .map_err(|error| HarnessError::Setup(format!("temporary directory: {error}")))?;
        let sandbox_config = dir.path().join("config");
        prepare_sandbox_config(graph_path, &profiles_dir, &sandbox_config)?;
        Ok(Self {
            config_dir,
            profile_ids,
            sandbox_config,
            _dir: dir,
        })
    }
}

fn discover_profiles(profiles_dir: &Path) -> Result<Vec<String>, HarnessError> {
    let entries = std::fs::read_dir(profiles_dir).map_err(|error| {
        HarnessError::Setup(format!(
            "reading profiles directory {}: {error}",
            profiles_dir.display()
        ))
    })?;
    let mut ids = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("json")
            && let Some(stem) = path.file_stem().and_then(|stem| stem.to_str())
        {
            ids.push(stem.to_string());
        }
    }
    Ok(ids)
}

fn prepare_sandbox_config(
    graph_path: &Path,
    profiles_dir: &Path,
    sandbox_config: &Path,
) -> Result<(), HarnessError> {
    let setup =
        |what: &str, error: &dyn std::fmt::Display| HarnessError::Setup(format!("{what}: {error}"));
    let source = std::fs::read_to_string(graph_path)
        .map_err(|error| setup(&format!("reading {}", graph_path.display()), &error))?;
    let mut graph: serde_json::Value = serde_json::from_str(&source)
        .map_err(|error| setup(&format!("parsing {}", graph_path.display()), &error))?;
    let graph_dir = graph_path
        .parent()
        .ok_or_else(|| HarnessError::Setup(format!("{} has no parent", graph_path.display())))?;
    let modules_dir = graph["mesh"]["modulesDir"].as_str().unwrap_or("modules");
    let modules = graph_dir
        .join(modules_dir)
        .canonicalize()
        .map_err(|error| setup("modules directory", &error))?;

    let sandbox_profiles = sandbox_config.join("profiles");
    std::fs::create_dir_all(&sandbox_profiles)
        .map_err(|error| setup("sandbox profiles", &error))?;
    let sandbox_config = sandbox_config
        .canonicalize()
        .map_err(|error| setup("sandbox config", &error))?;
    super::installation::stage_installs(graph_path, &sandbox_config, &graph)?;
    graph["mesh"]["modulesDir"] = serde_json::Value::String(
        relative_path(&sandbox_config, &modules)
            .display()
            .to_string(),
    );
    std::fs::write(sandbox_config.join("module.json"), graph.to_string())
        .map_err(|error| setup("module.json", &error))?;

    for entry in std::fs::read_dir(profiles_dir)
        .map_err(|error| setup("reading profiles directory", &error))?
        .flatten()
    {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("json")
            && let Some(file_name) = path.file_name()
        {
            std::fs::copy(&path, sandbox_config.join("profiles").join(file_name))
                .map_err(|error| setup(&format!("copying {}", path.display()), &error))?;
        }
    }
    Ok(())
}

fn failed_variant(hour_cycle: &str, error: String) -> ProfileVariantResult {
    ProfileVariantResult {
        hour_cycle: hour_cycle.to_string(),
        passed: false,
        recovery_reason: None,
        root_count: 0,
        visible_roots: 0,
        error_placeholders: Vec::new(),
        template_errors: Vec::new(),
        runtime_errors: Vec::new(),
        error: Some(error),
    }
}

fn check_profile_variant(
    sandbox_config: &Path,
    profile: &str,
    hour_cycle: &str,
) -> ProfileVariantResult {
    let booted = match BootedProfile::boot(sandbox_config, profile, Some(hour_cycle)) {
        Ok(booted) => booted,
        Err(BootFailure::Recovery(reason)) => {
            return ProfileVariantResult {
                recovery_reason: Some(reason),
                error: None,
                ..failed_variant(hour_cycle, String::new())
            };
        }
        Err(BootFailure::Failed(error)) => return failed_variant(hour_cycle, error),
    };
    let shell = &booted.shell;

    let recovery_reason = shell.composition_mode.recovery_reason().map(str::to_string);
    let root_count = shell.components.len();
    let visible_roots = booted.visible_surfaces.len();
    let error_placeholders: Vec<String> = shell
        .components
        .iter()
        .filter(|runtime| {
            runtime
                .component
                .last_widget_tree()
                .is_some_and(tree_has_error_placeholder)
        })
        .map(|runtime| runtime.surface_id.clone())
        .collect();

    let mut template_errors = Vec::new();
    let mut runtime_errors = Vec::new();
    for module in shell.diagnostics.snapshot() {
        for instance in module.instances {
            for issue in instance.active_issues {
                if issue.severity != IssueSeverity::Error {
                    continue;
                }
                let entry = ProfileDiagnostic {
                    module_id: issue.module_id,
                    instance_id: issue.instance_id,
                    category: issue.category.as_str().to_string(),
                    severity: format!("{:?}", issue.severity).to_lowercase(),
                    code: issue.issue_code,
                    message: issue.message,
                };
                match issue.category {
                    DiagnosticCategory::Template => template_errors.push(entry),
                    DiagnosticCategory::Runtime => runtime_errors.push(entry),
                    _ => {}
                }
            }
        }
    }

    let passed = recovery_reason.is_none()
        && root_count > 0
        && error_placeholders.is_empty()
        && template_errors.is_empty()
        && runtime_errors.is_empty();

    ProfileVariantResult {
        hour_cycle: hour_cycle.to_string(),
        passed,
        recovery_reason,
        root_count,
        visible_roots,
        error_placeholders,
        template_errors,
        runtime_errors,
        error: None,
    }
}

/// Why a profile did not come up.
pub(super) enum BootFailure {
    /// The shell fell back to its recovery composition.
    Recovery(String),
    Failed(String),
}

/// One profile running in a private testing shell with stand-in services and
/// held time. The process environment is the profile's while this lives.
pub(super) struct BootedProfile {
    pub(super) shell: Shell,
    pub(super) clock: ManualClock,
    pub(super) visible_surfaces: Vec<String>,
    _env: EnvOverride,
    _dir: tempfile::TempDir,
}

impl BootedProfile {
    pub(super) fn boot(
        sandbox_config: &Path,
        profile: &str,
        hour_cycle: Option<&str>,
    ) -> Result<Self, BootFailure> {
        let failed = |what: &str, error: &dyn std::fmt::Display| {
            BootFailure::Failed(format!("{what}: {error}"))
        };
        let dir = tempfile::Builder::new()
            .prefix("mesh-doctor-variant-")
            .tempdir()
            .map_err(|error| failed("temporary directory", &error))?;
        std::fs::write(
            sandbox_config.join("active-profile"),
            format!("{profile}\n"),
        )
        .map_err(|error| failed("writing active-profile", &error))?;
        let settings_path = dir.path().join("settings.json");
        let settings = match hour_cycle {
            Some(hour_cycle) => {
                serde_json::json!({ "shell": { "i18n": { "hour_cycle": hour_cycle } } })
            }
            None => serde_json::json!({}),
        };
        std::fs::write(&settings_path, settings.to_string())
            .map_err(|error| failed("writing settings.json", &error))?;

        let env = EnvOverride::set(&[
            (
                "MESH_MODULE_GRAPH_PATH",
                sandbox_config.join("module.json").into_os_string(),
            ),
            ("MESH_SETTINGS_PATH", settings_path.into_os_string()),
            ("MESH_HOME", dir.path().join("home").into_os_string()),
            ("XDG_STATE_HOME", dir.path().join("state").into_os_string()),
            ("MESH_BACKEND", "testing".into()),
        ]);
        let clock = ManualClock::hold();
        let mut shell = Shell::new();
        shell.service_stand_ins = Some(ServiceStandIns::default());
        shell.discover_modules();
        if let Some(reason) = shell.composition_mode.recovery_reason() {
            return Err(BootFailure::Recovery(reason.to_string()));
        }
        if let Some(graph) = shell.installed_module_graph.as_ref() {
            let prepared =
                crate::shell::surface_layout::prepare_theme_state_for_graph(&shell.settings, graph)
                    .map_err(|error| failed("theme", &error))?;
            shell.install_prepared_theme(prepared);
        }
        shell
            .resolve_modules()
            .map_err(|error| failed("resolve_modules", &error))?;
        shell
            .load_frontend_components()
            .map_err(|error| failed("load_frontend_components", &error))?;
        let mut requests = shell
            .mount_components()
            .map_err(|error| failed("mount_components", &error))?;
        (|| -> Result<(), ShellRunError> {
            requests.extend(shell.sync_theme_service_state()?);
            requests.extend(shell.mark_components_locale_changed()?);
            requests.extend(shell.sync_locale_service_state()?);
            requests.extend(shell.broadcast_core_event(CoreEvent::Started)?);
            shell.drain_requests(&mut requests)?;
            Ok(())
        })()
        .map_err(|error| failed("startup sync", &error))?;

        shell.presentation_engine.testing_set_output_logical_size(
            TEST_OUTPUT_ID,
            (DEFAULT_OUTPUT.width, DEFAULT_OUTPUT.height),
        );
        settle_shell(&mut shell).map_err(|error| failed("initial settle", &error))?;
        let visible_surfaces: Vec<String> = shell
            .components
            .iter()
            .filter(|runtime| {
                shell
                    .core
                    .surfaces
                    .get(&runtime.surface_id)
                    .is_some_and(|state| state.visible)
            })
            .map(|runtime| runtime.surface_id.clone())
            .collect();
        for surface_id in &visible_surfaces {
            shell
                .presentation_engine
                .testing_set_surface_output(surface_id, TEST_OUTPUT_ID, true);
        }
        settle_shell(&mut shell).map_err(|error| failed("output settle", &error))?;
        clock.advance(FRAME);
        tick_shell(&mut shell).map_err(|error| failed("tick settle", &error))?;
        Ok(Self {
            shell,
            clock,
            visible_surfaces,
            _env: env,
            _dir: dir,
        })
    }
}

/// Run the tasks that are due at the held time and render what they changed.
pub(super) fn tick_shell(shell: &mut Shell) -> Result<(), ShellRunError> {
    let mut ticked = shell.tick_components()?;
    shell.drain_requests(&mut ticked)?;
    settle_shell(shell)
}

pub(super) fn settle_shell(shell: &mut Shell) -> Result<(), ShellRunError> {
    for _ in 0..MAX_SETTLE_RENDERS {
        shell.render_components()?;
        let mut paint = take_paint_requests(shell);
        let idle = paint.is_empty();
        shell.drain_requests(&mut paint)?;
        if idle {
            break;
        }
    }
    Ok(())
}

fn take_paint_requests(shell: &mut Shell) -> VecDeque<SourcedRequest> {
    let mut requests = VecDeque::new();
    for runtime in &mut shell.components {
        let origin = runtime.effect_origin();
        requests.extend(origin.attribute(runtime.component.take_paint_requests()));
    }
    requests
}

fn tree_has_error_placeholder(node: &mesh_core_elements::WidgetNode) -> bool {
    node.is_error_placeholder() || node.children.iter().any(tree_has_error_placeholder)
}

/// Restores the calling shell locale preferences after checking profiles.
pub(super) struct LocalePreferencesGuard {
    cycle: Option<mesh_core_locale::HourCycle>,
    start: mesh_core_locale::WeekStart,
}

impl LocalePreferencesGuard {
    pub(super) fn capture() -> Self {
        Self {
            cycle: mesh_core_locale::hour_cycle_preference(),
            start: mesh_core_locale::week_start(),
        }
    }
}

impl Drop for LocalePreferencesGuard {
    fn drop(&mut self) {
        mesh_core_locale::set_hour_cycle(self.cycle);
        mesh_core_locale::set_week_start(self.start);
    }
}
