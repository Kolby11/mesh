use super::{
    ModuleManifestError, TrustPolicy, default_enabled, default_modules_dir, default_schema_version,
    parse_module_entrypoint, validate_module_id, validate_modules_dir, validate_relative_path,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RootModuleGraphManifest {
    pub schema_version: u32,
    #[serde(default = "default_modules_dir")]
    pub modules_dir: String,
    /// Optional writable package tree within the configuration directory.
    /// With this set, modulesDir is the distribution owned by the author.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_dir: Option<String>,
    /// Explicit package-manager roots outside the writable module inventory.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_only_roots: Vec<PathBuf>,
    #[serde(default)]
    pub modules: HashMap<String, InstalledModuleEntry>,
    /// Modules to keep disabled when the installed set is auto-discovered from
    /// `modulesDir` (i.e. when `modules` is empty). Decisions, not inventory.
    #[serde(default)]
    pub disabled: Vec<String>,
    /// Machine-level composition containing provider and background defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default)]
    pub providers: HashMap<String, String>,
    /// Explicit capability approvals keyed by module id. Required grants must
    /// be present here before activation; optional grants are denied unless
    /// they are also listed.
    #[serde(default)]
    pub capability_approvals: BTreeMap<String, Vec<String>>,
    /// Minimum provenance tier accepted into the active graph. The default is
    /// permissive for existing developer workspaces; installations may raise
    /// it to `community` or `verified` explicitly.
    #[serde(
        default,
        rename = "trustPolicy",
        skip_serializing_if = "TrustPolicy::is_default"
    )]
    pub trust_policy: TrustPolicy,
    #[serde(default)]
    pub layout: Option<RootLayoutSelection>,
    #[serde(default)]
    pub theme: Option<RootThemeSelection>,
}

impl RootModuleGraphManifest {
    pub fn from_json_str(input: &str) -> Result<Self, ModuleManifestError> {
        let parsed: RootModuleGraphJson =
            serde_json::from_str(input).map_err(|source| ModuleManifestError::Json {
                path: PathBuf::from("<inline>"),
                source,
            })?;
        let manifest = parsed.into_manifest()?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn from_path(path: &Path) -> Result<Self, ModuleManifestError> {
        super::validate_regular_file(path, "root module graph")?;
        let content = std::fs::read_to_string(path).map_err(|source| ModuleManifestError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let parsed: RootModuleGraphJson =
            serde_json::from_str(&content).map_err(|source| ModuleManifestError::Json {
                path: path.to_path_buf(),
                source,
            })?;
        let manifest = parsed.into_manifest()?;
        manifest.validate()?;
        super::distribution::validate_locations(
            &manifest,
            path.parent().unwrap_or_else(|| Path::new(".")),
        )?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), ModuleManifestError> {
        if self.schema_version != 1 {
            return Err(ModuleManifestError::Validation(format!(
                "unsupported schemaVersion {}; supported version is 1",
                self.schema_version
            )));
        }
        validate_modules_dir(&self.modules_dir)?;
        if let Some(directory) = &self.install_dir {
            super::ModuleRelativePath::parse("mesh.installDir", directory)?;
            let first = directory.split('/').next().unwrap_or_default();
            if first.starts_with(".mesh-")
                || directory.contains('\0')
                || matches!(
                    first,
                    "module.json"
                        | "active-profile"
                        | "profiles"
                        | "settings.json"
                        | "mesh.lock"
                        | "lock-history"
                )
                || directory
                    .split('/')
                    .any(|part| matches!(part, "" | "." | ".." | ".git"))
            {
                return Err(ModuleManifestError::Validation(
                    "mesh.installDir must name a separate directory below the configuration root"
                        .into(),
                ));
            }
        }
        super::distribution::validate_roots(&self.read_only_roots)?;
        for (module_id, entry) in &self.modules {
            validate_module_id(module_id)?;
            entry.validate(module_id)?;
        }
        for module_id in &self.disabled {
            validate_module_id(module_id)?;
        }
        if let Some(host) = &self.host {
            validate_module_id(host).map_err(|error| {
                ModuleManifestError::Validation(format!("invalid mesh.host: {error}"))
            })?;
        }
        for module_id in self.providers.values() {
            validate_module_id(module_id)?;
        }
        for module_id in self.capability_approvals.keys() {
            validate_module_id(module_id)?;
        }
        self.trust_policy
            .validate()
            .map_err(ModuleManifestError::Validation)?;
        if let Some(layout) = &self.layout {
            layout.validate()?;
        }
        if let Some(theme) = &self.theme {
            theme.validate()?;
        }
        Ok(())
    }

    // Graph resolution populates the modules map after discovery. Only
    // documents read from or written to disk need this structural check.
    fn validate_authored_inventory(&self) -> Result<(), ModuleManifestError> {
        if self.install_dir.is_some() && !self.modules.is_empty() {
            return Err(ModuleManifestError::Validation(
                "mesh.installDir requires automatic discovery. Remove the explicit modules map."
                    .into(),
            ));
        }
        Ok(())
    }

    /// Root of the writable package tree for a validated configuration.
    pub fn writable_modules_dir(&self, config_dir: &Path) -> PathBuf {
        config_dir.join(self.install_dir.as_deref().unwrap_or(&self.modules_dir))
    }

    /// Resolve a candidate destination without creating its parent.
    /// A contained package tree may be absent until the first approved write.
    pub fn package_destination(
        &self,
        config_dir: &Path,
        module_id: &str,
    ) -> Result<PathBuf, ModuleManifestError> {
        let directory = self.writable_modules_dir(config_dir);
        if self.install_dir.is_none() && directory.exists() {
            return self.installed_module_path(&directory, module_id);
        }
        let id = super::ModuleId::parse(module_id)?;
        if self.install_dir.is_some() {
            super::check_installable_module_id(module_id)
                .map_err(ModuleManifestError::Validation)?;
        }
        let destination = directory.join(self.relative_module_path(&id));
        let relative = destination.strip_prefix(config_dir).map_err(|_| {
            ModuleManifestError::Validation(
                "new package directory must be under the configuration root".into(),
            )
        })?;
        super::contained_path(
            config_dir,
            &relative.to_string_lossy(),
            "installed module path",
        )
    }

    fn relative_module_path<'a>(&'a self, id: &'a super::ModuleId) -> &'a str {
        self.modules
            .get(id.as_str())
            .map_or_else(|| id.relative_path(), |entry| entry.path.as_str())
    }

    /// Resolve the editable module tree using the inventory path when present.
    /// Modules without an inventory entry use the standard installation path.
    pub fn installed_module_path(
        &self,
        modules_dir: &Path,
        module_id: &str,
    ) -> Result<PathBuf, ModuleManifestError> {
        let id = super::ModuleId::parse(module_id)?;
        super::contained_path(
            modules_dir,
            self.relative_module_path(&id),
            "installed module path",
        )
    }

    /// Add an installed module to an explicit root inventory. Auto-discovered
    /// roots intentionally remain empty; package clients use this helper so
    /// they cannot disagree about when an installed source becomes visible.
    pub fn record_installed_module(&mut self, module_id: String, entry: InstalledModuleEntry) {
        if !self.modules.is_empty() {
            self.modules.insert(module_id, entry);
        }
    }

    /// Forget an uninstalled module's inventory entry and the decisions bound
    /// to its source: capability approvals and the disabled flag. A module
    /// installed later under the same id starts from a fresh review. Returns
    /// whether the root changed.
    pub fn forget_uninstalled_module(&mut self, module_id: &str) -> bool {
        let before = self.disabled.len();
        self.disabled.retain(|disabled| disabled != module_id);
        let disabled_changed = self.disabled.len() != before;
        let approvals_changed = self.capability_approvals.remove(module_id).is_some();
        let inventory_changed = self.modules.remove(module_id).is_some();
        disabled_changed || approvals_changed || inventory_changed
    }

    /// Remove every root-graph reference owned by a forcibly uninstalled
    /// module. This is shared by the CLI and shell package authorities.
    pub fn remove_module_references(&mut self, module_id: &str) {
        if self
            .layout
            .as_ref()
            .is_some_and(|layout| layout.entrypoint.split(':').next() == Some(module_id))
        {
            self.layout = None;
        }
        if self.host.as_deref() == Some(module_id) {
            self.host = None;
        }
        self.providers.retain(|_, provider| provider != module_id);
        if self
            .theme
            .as_ref()
            .is_some_and(|theme| theme.active == module_id)
        {
            self.theme = None;
        }
        self.forget_uninstalled_module(module_id);
    }

    /// Persist the inventory portion of the root graph while preserving the
    /// document's top-level metadata. The loader accepts a canonical
    /// `module.json` envelope, so writing the derived struct directly would
    /// accidentally drop the `mesh` wrapper and any author-owned fields.
    pub fn save(&self, path: &Path) -> Result<(), ModuleManifestError> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let lock = super::profile::acquire_control_plane_lock(parent)?;
        self.save_locked(path, &lock)
    }

    pub(super) fn save_locked(
        &self,
        path: &Path,
        _lock: &super::profile::ControlPlaneLock,
    ) -> Result<(), ModuleManifestError> {
        self.validate()?;
        self.validate_authored_inventory()?;
        super::distribution::validate_locations(
            self,
            path.parent().unwrap_or_else(|| Path::new(".")),
        )?;
        if path.exists() {
            super::validate_regular_file(path, "root module graph")?;
        }
        let mut document = if path.exists() {
            let content = fs::read_to_string(path).map_err(|source| ModuleManifestError::Io {
                path: path.to_path_buf(),
                source,
            })?;
            serde_json::from_str::<serde_json::Value>(&content).map_err(|source| {
                ModuleManifestError::Json {
                    path: path.to_path_buf(),
                    source,
                }
            })?
        } else {
            serde_json::json!({})
        };
        let mesh = serde_json::to_value(self).map_err(|source| ModuleManifestError::Json {
            path: path.to_path_buf(),
            source,
        })?;
        let Some(object) = document.as_object_mut() else {
            return Err(ModuleManifestError::Validation(format!(
                "root module graph {} must contain a JSON object",
                path.display()
            )));
        };
        object.insert("mesh".into(), mesh);
        let mut content = serde_json::to_string_pretty(&document).map_err(|source| {
            ModuleManifestError::Json {
                path: path.to_path_buf(),
                source,
            }
        })?;
        content.push('\n');
        super::profile::atomic_write_unlocked(path, content.as_bytes())
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RootModuleGraphJson {
    #[serde(default)]
    mesh: Option<RootMeshSection>,
}

impl RootModuleGraphJson {
    fn into_manifest(self) -> Result<RootModuleGraphManifest, ModuleManifestError> {
        let Some(mesh) = self.mesh else {
            return Err(ModuleManifestError::Validation(
                "root module graph must use canonical name/version/mesh shape".into(),
            ));
        };

        let manifest = RootModuleGraphManifest {
            schema_version: mesh.schema_version,
            modules_dir: mesh.modules_dir,
            install_dir: mesh.install_dir,
            read_only_roots: mesh.read_only_roots,
            modules: mesh.modules,
            disabled: mesh.disabled,
            host: mesh.host,
            providers: mesh.providers,
            capability_approvals: mesh.capability_approvals,
            trust_policy: mesh.trust_policy,
            layout: mesh.layout,
            theme: mesh.theme,
        };
        manifest.validate_authored_inventory()?;
        Ok(manifest)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RootMeshSection {
    #[serde(default = "default_schema_version")]
    schema_version: u32,
    #[serde(default = "default_modules_dir")]
    modules_dir: String,
    #[serde(default)]
    install_dir: Option<String>,
    #[serde(default)]
    read_only_roots: Vec<PathBuf>,
    #[serde(default)]
    modules: HashMap<String, InstalledModuleEntry>,
    #[serde(default)]
    disabled: Vec<String>,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    providers: HashMap<String, String>,
    #[serde(default, rename = "capabilityApprovals")]
    capability_approvals: BTreeMap<String, Vec<String>>,
    #[serde(default, rename = "trustPolicy")]
    trust_policy: TrustPolicy,
    #[serde(default)]
    layout: Option<RootLayoutSelection>,
    #[serde(default)]
    theme: Option<RootThemeSelection>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct InstalledModuleEntry {
    pub kind: super::ModuleKind,
    pub path: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

impl InstalledModuleEntry {
    fn validate(&self, module_id: &str) -> Result<(), ModuleManifestError> {
        if self.path.trim().is_empty() {
            return Err(ModuleManifestError::Validation(format!(
                "module {module_id} path cannot be empty"
            )));
        }
        validate_relative_path("module path", &self.path)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RootLayoutSelection {
    pub entrypoint: String,
}

impl RootLayoutSelection {
    fn validate(&self) -> Result<(), ModuleManifestError> {
        let Some((module_id, entrypoint)) = parse_module_entrypoint(&self.entrypoint) else {
            return Err(ModuleManifestError::Validation(format!(
                "layout entrypoint must use <module-id>:<entrypoint-id>: {}",
                self.entrypoint
            )));
        };
        validate_module_id(module_id)?;
        if entrypoint.contains('/') || entrypoint.contains('\\') || entrypoint.trim() != entrypoint
        {
            return Err(ModuleManifestError::Validation(format!(
                "layout entrypoint id must be a simple name: {}",
                self.entrypoint
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RootThemeSelection {
    pub active: String,
    #[serde(default)]
    pub mode: Option<String>,
}

impl RootThemeSelection {
    fn validate(&self) -> Result<(), ModuleManifestError> {
        if self.active.trim().is_empty() {
            return Err(ModuleManifestError::Validation(
                "theme.active cannot be empty".into(),
            ));
        }
        Ok(())
    }
}
