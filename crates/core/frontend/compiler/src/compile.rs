use crate::{CompiledFrontendModule, CompiledFrontendRevision};

use mesh_core_component::{
    ComponentFile, ComponentImportTarget, ParseDiagnosticCategory, PropDef, PropValue, SourceSpan,
    normalized_public_prop_schema, parse_component_shared, referenced_identifiers,
    template::{Attribute, AttributeValue, TemplateNode},
};
use mesh_core_module::{Manifest, ModuleType};

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum CompileFrontendError {
    #[error("module '{module_id}' is not a frontend module")]
    NotFrontendModule { module_id: String },

    #[error("module '{module_id}' is missing a .mesh frontend entrypoint")]
    MissingFrontendEntrypoint { module_id: String },

    #[error("failed to read component source {path}: {source}")]
    ReadSource {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse component source {path} at bytes {span:?}: {source}")]
    ParseSource {
        path: PathBuf,
        span: SourceSpan,
        #[source]
        source: mesh_core_component::ParseError,
    },

    #[error("invalid component source path {path}: {message}")]
    InvalidSourcePath { path: PathBuf, message: String },

    #[error(
        "component import alias '{alias}' in {owner} is declared with multiple targets ({existing} and {incoming})"
    )]
    ConflictingImportAlias {
        alias: String,
        owner: PathBuf,
        existing: String,
        incoming: String,
    },

    #[error("component import cycle detected: {cycle}")]
    ImportCycle { cycle: ImportCyclePath },

    #[error("standalone component validation failed for {path} at bytes {span:?}: {message}")]
    StandaloneComponentViolation {
        path: PathBuf,
        message: String,
        span: SourceSpan,
    },

    #[error("unsupported pseudo-state :{state} in component source {path} at bytes {span:?}")]
    UnsupportedPseudoState {
        path: PathBuf,
        state: String,
        span: SourceSpan,
    },

    #[error(
        "unknown control part {selector} in component source {path} at bytes {span:?}; {host} exposes {known}"
    )]
    UnknownPseudoElement {
        path: PathBuf,
        selector: String,
        host: String,
        known: String,
        span: SourceSpan,
    },

    #[error(
        "unsupported attribute `{attribute}` on <{tag}> in component source {path} at bytes {span:?}; {action}"
    )]
    UnsupportedElementAttribute {
        path: PathBuf,
        tag: String,
        attribute: String,
        action: String,
        span: SourceSpan,
    },

    #[error("unknown element tag <{tag}> in component source {path} at bytes {span:?}")]
    UnknownElementTag {
        path: PathBuf,
        tag: String,
        span: SourceSpan,
    },
}

/// Stable categories emitted by frontend compilation. Parser categories are
/// preserved instead of being flattened into a generic compiler failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrontendDiagnosticCategory {
    Module,
    Source,
    Syntax,
    Template,
    Style,
    Props,
    Semantics,
    I18n,
    Import,
    Validation,
}

impl FrontendDiagnosticCategory {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Module => "module",
            Self::Source => "source",
            Self::Syntax => "syntax",
            Self::Template => "template",
            Self::Style => "style",
            Self::Props => "props",
            Self::Semantics => "semantics",
            Self::I18n => "i18n",
            Self::Import => "import",
            Self::Validation => "validation",
        }
    }
}

impl CompileFrontendError {
    pub fn category(&self) -> FrontendDiagnosticCategory {
        match self {
            Self::NotFrontendModule { .. } | Self::MissingFrontendEntrypoint { .. } => {
                FrontendDiagnosticCategory::Module
            }
            Self::ReadSource { .. } | Self::InvalidSourcePath { .. } => {
                FrontendDiagnosticCategory::Source
            }
            Self::ParseSource { source, .. } => match source.category() {
                ParseDiagnosticCategory::Syntax => FrontendDiagnosticCategory::Syntax,
                ParseDiagnosticCategory::Template => FrontendDiagnosticCategory::Template,
                ParseDiagnosticCategory::Style => FrontendDiagnosticCategory::Style,
                ParseDiagnosticCategory::Props => FrontendDiagnosticCategory::Props,
                ParseDiagnosticCategory::Semantics => FrontendDiagnosticCategory::Semantics,
                ParseDiagnosticCategory::I18n => FrontendDiagnosticCategory::I18n,
                ParseDiagnosticCategory::Import => FrontendDiagnosticCategory::Import,
            },
            Self::ConflictingImportAlias { .. } | Self::ImportCycle { .. } => {
                FrontendDiagnosticCategory::Import
            }
            Self::StandaloneComponentViolation { .. }
            | Self::UnsupportedPseudoState { .. }
            | Self::UnknownPseudoElement { .. }
            | Self::UnsupportedElementAttribute { .. }
            | Self::UnknownElementTag { .. } => FrontendDiagnosticCategory::Validation,
        }
    }

    /// Return the source range associated with a component-level failure.
    /// Filesystem, module-graph, and import-cycle failures intentionally have
    /// no component source range.
    pub fn source_span(&self) -> Option<SourceSpan> {
        match self {
            Self::ParseSource { span, .. }
            | Self::StandaloneComponentViolation { span, .. }
            | Self::UnsupportedPseudoState { span, .. }
            | Self::UnknownPseudoElement { span, .. }
            | Self::UnsupportedElementAttribute { span, .. }
            | Self::UnknownElementTag { span, .. } => Some(*span),
            Self::NotFrontendModule { .. }
            | Self::MissingFrontendEntrypoint { .. }
            | Self::ReadSource { .. }
            | Self::InvalidSourcePath { .. }
            | Self::ConflictingImportAlias { .. }
            | Self::ImportCycle { .. } => None,
        }
    }

    /// Return the source file that owns this diagnostic when one is known.
    pub fn source_path(&self) -> Option<&Path> {
        match self {
            Self::ReadSource { path, .. }
            | Self::ParseSource { path, .. }
            | Self::InvalidSourcePath { path, .. }
            | Self::StandaloneComponentViolation { path, .. }
            | Self::UnsupportedPseudoState { path, .. }
            | Self::UnknownPseudoElement { path, .. }
            | Self::UnsupportedElementAttribute { path, .. }
            | Self::UnknownElementTag { path, .. } => Some(path),
            Self::ConflictingImportAlias { owner, .. } => Some(owner),
            Self::NotFrontendModule { .. }
            | Self::MissingFrontendEntrypoint { .. }
            | Self::ImportCycle { .. } => None,
        }
    }
}

pub fn is_frontend_module(manifest: &Manifest) -> bool {
    matches!(
        manifest.package.module_type,
        ModuleType::Surface | ModuleType::Widget | ModuleType::Component
    )
}

pub fn compile_frontend_module(
    manifest: &Manifest,
    module_dir: &Path,
) -> Result<CompiledFrontendModule, CompileFrontendError> {
    if !is_frontend_module(manifest) {
        return Err(CompileFrontendError::NotFrontendModule {
            module_id: manifest.package.id.clone(),
        });
    }

    let entrypoint = manifest
        .entrypoints
        .main
        .as_deref()
        .filter(|path| path.ends_with(".mesh"))
        .ok_or_else(|| CompileFrontendError::MissingFrontendEntrypoint {
            module_id: manifest.package.id.clone(),
        })?;

    compile_entrypoint(manifest, module_dir, entrypoint, &manifest.exports.components)
}

/// Compile a frontend module and publish it as an immutable content revision.
pub fn compile_frontend_module_revision(
    manifest: &Manifest,
    module_dir: &Path,
) -> Result<CompiledFrontendRevision, CompileFrontendError> {
    compile_frontend_module(manifest, module_dir).map(CompiledFrontendRevision::from_module)
}

/// Compile a declared frontend `.mesh` entrypoint using the owning module's
/// manifest and import rules.  Besides a module's primary surface entrypoint,
/// the shell uses this for optional module-owned UI such as `settings_ui`.
pub fn compile_frontend_entrypoint(
    manifest: &Manifest,
    module_dir: &Path,
    entrypoint: &str,
) -> Result<CompiledFrontendModule, CompileFrontendError> {
    compile_entrypoint(manifest, module_dir, entrypoint, &Default::default())
}

/// `exports` are the module's named component exports, from export name to
/// entry file. Each is compiled into this root as a component other modules
/// reach through [`CompiledFrontendModule::component_export`], so it shares
/// the root's watch set, source revision and reload.
fn compile_entrypoint(
    manifest: &Manifest,
    module_dir: &Path,
    entrypoint: &str,
    exports: &std::collections::BTreeMap<String, String>,
) -> Result<CompiledFrontendModule, CompileFrontendError> {
    if !is_frontend_module(manifest) {
        return Err(CompileFrontendError::NotFrontendModule {
            module_id: manifest.package.id.clone(),
        });
    }
    if !entrypoint.ends_with(".mesh") {
        return Err(CompileFrontendError::MissingFrontendEntrypoint {
            module_id: manifest.package.id.clone(),
        });
    }

    let source_path = resolve_module_entrypoint_path(module_dir, entrypoint)?;
    let mut source_bytes = HashMap::new();
    let component = parse_component_file_recorded(&source_path, &mut source_bytes)?;
    let mut local_components: HashMap<String, Arc<ComponentFile>> = HashMap::new();
    let mut module_component_imports = HashMap::new();
    let mut seen_local_paths = HashSet::new();
    let mut parsed_components = HashMap::from([(source_path.clone(), component.clone())]);
    let mut import_bindings = HashMap::new();
    let mut ancestry = vec![source_path.clone()];
    collect_imports(
        &component,
        &source_path,
        module_dir,
        &mut local_components,
        &mut module_component_imports,
        &mut seen_local_paths,
        &mut parsed_components,
        &mut source_bytes,
        &mut import_bindings,
        &mut ancestry,
    )?;
    for (name, entry) in exports {
        let export_path = resolve_module_entrypoint_path(module_dir, entry)?;
        let export = if let Some(parsed) = parsed_components.get(&export_path) {
            parsed.clone()
        } else {
            let parsed = parse_component_file_recorded(&export_path, &mut source_bytes)?;
            parsed_components.insert(export_path.clone(), parsed.clone());
            parsed
        };
        insert_local_component(
            &source_path,
            &crate::component_export_alias(name),
            &export_path,
            export.clone(),
            &mut local_components,
        );
        if seen_local_paths.insert(export_path.clone()) {
            // Two entries, so the export's own module imports are recorded
            // under its path instead of as the root's.
            let mut ancestry = vec![source_path.clone(), export_path.clone()];
            collect_imports(
                &export,
                &export_path,
                module_dir,
                &mut local_components,
                &mut module_component_imports,
                &mut seen_local_paths,
                &mut parsed_components,
                &mut source_bytes,
                &mut import_bindings,
                &mut ancestry,
            )?;
        }
        validate_standalone_imports(&export, &export_path, module_dir, &local_components)?;
    }
    validate_standalone_imports(&component, &source_path, module_dir, &local_components)?;
    validate_customizable_slots(manifest, &component, &source_path)?;

    tracing::debug!(
        "compiled frontend module '{}' from {}",
        manifest.package.id,
        source_path.display()
    );

    // The entrypoint plus every locally-imported component's source path —
    // dedup'd via `seen_local_paths`. This is what the hot-reload watcher
    // mtimes so editing any constituent .mesh file triggers a recompile.
    let mut watched_paths = Vec::with_capacity(seen_local_paths.len() + 1);
    watched_paths.push(source_path.clone());
    for path in &seen_local_paths {
        if path != &source_path {
            watched_paths.push(path.clone());
        }
    }

    let public_props = normalized_public_prop_schema(component.props.as_ref());
    Ok(CompiledFrontendModule {
        manifest: manifest.clone(),
        source_path,
        component,
        public_props,
        local_components,
        module_component_imports,
        watched_paths,
        source_bytes,
    })
}

/// Compile a declared frontend root and publish it as an immutable content
/// revision. Primary and contribution roots use the same compiler path.
pub fn compile_frontend_entrypoint_revision(
    manifest: &Manifest,
    module_dir: &Path,
    entrypoint: &str,
) -> Result<CompiledFrontendRevision, CompileFrontendError> {
    compile_frontend_entrypoint(manifest, module_dir, entrypoint)
        .map(CompiledFrontendRevision::from_module)
}

#[derive(Debug, Clone)]
pub struct ImportCyclePath(Vec<PathBuf>);

impl std::fmt::Display for ImportCyclePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (index, path) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str(" -> ")?;
            }
            write!(f, "{}", path.display())?;
        }
        Ok(())
    }
}

fn validate_customizable_slots(
    manifest: &Manifest,
    component: &ComponentFile,
    source_path: &Path,
) -> Result<(), CompileFrontendError> {
    fn visit<'a>(
        nodes: &'a [TemplateNode],
        out: &mut Vec<&'a mesh_core_component::template::SlotNode>,
    ) {
        for node in nodes {
            match node {
                TemplateNode::Slot(slot) => {
                    out.push(slot);
                    visit(&slot.children, out);
                }
                TemplateNode::Element(node) => visit(&node.children, out),
                TemplateNode::Component(node) => visit(&node.children, out),
                TemplateNode::If(node) => {
                    visit(&node.then_children, out);
                    visit(&node.else_children, out);
                }
                TemplateNode::For(node) => visit(&node.children, out),
                TemplateNode::Text(_) | TemplateNode::Expr(_) => {}
            }
        }
    }

    let mut slots = Vec::new();
    if let Some(template) = &component.template {
        visit(&template.root, &mut slots);
    }
    let mut names = HashSet::new();
    for slot in slots.into_iter().filter(|slot| slot.customizable) {
        let name = slot.name.as_deref().unwrap_or_default();
        if !names.insert(name) {
            return Err(CompileFrontendError::StandaloneComponentViolation {
                path: source_path.to_path_buf(),
                message: format!("duplicate customizable slot name '{name}'"),
                span: slot.span,
            });
        }
        let Some(point) = slot.extension_point.as_deref() else {
            return Err(CompileFrontendError::StandaloneComponentViolation {
                path: source_path.to_path_buf(),
                message: format!("customizable slot '{name}' requires an extension-point"),
                span: slot.span,
            });
        };
        let Some(hosted) = manifest.hosted_extension_points.get(point) else {
            return Err(CompileFrontendError::StandaloneComponentViolation {
                path: source_path.to_path_buf(),
                message: format!(
                    "customizable slot '{name}' hosts undeclared extension point '{point}'"
                ),
                span: slot.span,
            });
        };
        if !hosted.slots.contains_key(name) {
            return Err(CompileFrontendError::StandaloneComponentViolation {
                path: source_path.to_path_buf(),
                message: format!(
                    "customizable slot '{name}' has no mesh.hosts.{point}.slots.{name} declaration"
                ),
                span: slot.span,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
fn parse_component_file(path: &Path) -> Result<Arc<ComponentFile>, CompileFrontendError> {
    parse_component_file_recorded(path, &mut HashMap::new())
}

fn parse_component_file_recorded(
    path: &Path,
    source_bytes: &mut HashMap<PathBuf, Vec<u8>>,
) -> Result<Arc<ComponentFile>, CompileFrontendError> {
    let source =
        std::fs::read_to_string(path).map_err(|source| CompileFrontendError::ReadSource {
            path: path.to_path_buf(),
            source,
        })?;
    source_bytes.insert(path.to_path_buf(), source.as_bytes().to_vec());
    let mut component =
        parse_component_shared(&source).map_err(|source| CompileFrontendError::ParseSource {
            path: path.to_path_buf(),
            span: source.span(),
            source,
        })?;
    // Relative `url(...)` assets resolve against the component file's
    // directory, like GTK: a module ships its images next to the `.mesh`
    // source that names them. The shared parse is source-only, so a component
    // that names an asset gets its own copy with this file's base, and one
    // that names none keeps sharing the parse with the memo.
    if component
        .style
        .as_ref()
        .is_some_and(mesh_core_component::StyleBlock::mentions_url)
    {
        let asset_base = path.parent().unwrap_or(Path::new("/")).to_path_buf();
        if let Some(style) = Arc::make_mut(&mut component).style.as_mut() {
            style.absolutize_urls(&asset_base);
        }
    }
    validate_component_pseudo_states(path, &component)?;
    Ok(component)
}

/// Elements that expose control parts, for validating untagged hosts.
const CONTROL_PART_HOSTS: &[&str] = &[
    "slider", "progress", "meter", "checkbox", "radio", "switch", "scroll", "input",
];

fn validate_component_pseudo_states(
    path: &Path,
    component: &ComponentFile,
) -> Result<(), CompileFrontendError> {
    fn visit(
        selector: &mesh_core_component::style::Selector,
        path: &Path,
        span: SourceSpan,
    ) -> Result<(), CompileFrontendError> {
        match selector {
            mesh_core_component::style::Selector::State(_, state) => {
                if mesh_core_elements::PseudoState::from_name(state).is_none() {
                    return Err(CompileFrontendError::UnsupportedPseudoState {
                        path: path.to_path_buf(),
                        state: state.clone(),
                        span,
                    });
                }
                Ok(())
            }
            mesh_core_component::style::Selector::Compound(parts) => {
                for part in parts {
                    visit(part, path, span)?;
                }
                Ok(())
            }
            mesh_core_component::style::Selector::PseudoElement(host, part) => {
                visit(host, path, span)?;
                validate_pseudo_element(selector, host, part, path, span)
            }
            mesh_core_component::style::Selector::Complex(ancestor, _, subject) => {
                visit(ancestor, path, span)?;
                visit(subject, path, span)
            }
            mesh_core_component::style::Selector::Universal
            | mesh_core_component::style::Selector::Tag(_)
            | mesh_core_component::style::Selector::Class(_)
            | mesh_core_component::style::Selector::Id(_)
            | mesh_core_component::style::Selector::Module(_) => Ok(()),
        }
    }

    /// A tagged host must expose the part; an untagged one (`.volume::thumb`)
    /// must name a part some control exposes.
    fn validate_pseudo_element(
        selector: &mesh_core_component::style::Selector,
        host: &mesh_core_component::style::Selector,
        part: &str,
        path: &Path,
        span: SourceSpan,
    ) -> Result<(), CompileFrontendError> {
        use mesh_core_component::style::Selector;
        let host_tag = match host {
            Selector::Tag(tag) | Selector::State(tag, _) if tag != "*" => Some(tag.as_str()),
            Selector::Compound(parts) => parts.iter().find_map(|part| match part {
                Selector::Tag(tag) | Selector::State(tag, _) if tag != "*" => Some(tag.as_str()),
                _ => None,
            }),
            _ => None,
        };
        let (known, host_name): (Vec<&str>, String) = match host_tag {
            Some(tag) => (
                mesh_core_elements::control_part_names(tag).to_vec(),
                format!("<{tag}>"),
            ),
            None => (
                CONTROL_PART_HOSTS
                    .iter()
                    .flat_map(|tag| mesh_core_elements::control_part_names(tag).iter().copied())
                    .collect(),
                "a control".to_string(),
            ),
        };
        if known.contains(&part) {
            return Ok(());
        }
        Err(CompileFrontendError::UnknownPseudoElement {
            path: path.to_path_buf(),
            selector: selector.to_string(),
            host: host_name,
            known: if known.is_empty() {
                "no parts".to_string()
            } else {
                known
                    .iter()
                    .map(|name| format!("::{name}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            },
            span,
        })
    }

    let Some(style) = &component.style else {
        return Ok(());
    };
    for rule in &style.rules {
        visit(&rule.selector, path, style.span)?;
    }
    Ok(())
}

fn collect_imports(
    component: &ComponentFile,
    component_path: &Path,
    module_dir: &Path,
    local_components: &mut HashMap<String, Arc<ComponentFile>>,
    module_component_imports: &mut HashMap<String, String>,
    seen_local_paths: &mut HashSet<PathBuf>,
    parsed_components: &mut HashMap<PathBuf, Arc<ComponentFile>>,
    source_bytes: &mut HashMap<PathBuf, Vec<u8>>,
    import_bindings: &mut HashMap<(PathBuf, String), ImportBindingTarget>,
    ancestry: &mut Vec<PathBuf>,
) -> Result<(), CompileFrontendError> {
    for import in &component.imports {
        match &import.target {
            ComponentImportTarget::ComponentLocal(source) => {
                let target_path = resolve_local_component_file(source, component_path, module_dir)?;
                insert_import_binding(
                    component_path,
                    &import.alias,
                    ImportBindingTarget::Local(target_path.clone()),
                    import_bindings,
                )?;
                let parsed = if let Some(parsed) = parsed_components.get(&target_path) {
                    parsed.clone()
                } else {
                    let parsed = parse_component_file_recorded(&target_path, source_bytes)?;
                    parsed_components.insert(target_path.clone(), parsed.clone());
                    parsed
                };
                insert_local_component(
                    component_path,
                    &import.alias,
                    &target_path,
                    parsed.clone(),
                    local_components,
                );
                if ancestry.iter().any(|path| path == &target_path) {
                    let start = ancestry
                        .iter()
                        .position(|path| path == &target_path)
                        .unwrap_or(0);
                    let mut cycle = ancestry[start..].to_vec();
                    cycle.push(target_path);
                    return Err(CompileFrontendError::ImportCycle {
                        cycle: ImportCyclePath(cycle),
                    });
                }
                if seen_local_paths.insert(target_path.clone()) {
                    ancestry.push(target_path.clone());
                    collect_imports(
                        &parsed,
                        &target_path,
                        module_dir,
                        local_components,
                        module_component_imports,
                        seen_local_paths,
                        parsed_components,
                        source_bytes,
                        import_bindings,
                        ancestry,
                    )?;
                    ancestry.pop();
                }
            }
            ComponentImportTarget::ComponentModule(module_id) => {
                insert_import_binding(
                    component_path,
                    &import.alias,
                    ImportBindingTarget::Module(module_id.clone()),
                    import_bindings,
                )?;
                insert_module_component_import(
                    component_path,
                    &import.alias,
                    module_id,
                    ancestry.len() == 1,
                    module_component_imports,
                )?;
            }
            ComponentImportTarget::ModulePath { module, path } => {
                // Written as a tag, the name can only mean a named component
                // export; the catalog, which sees the module's manifest,
                // confirms it. Any other use is a library load at runtime.
                if crate::component_uses_tag(component, &import.alias) {
                    let target = format!("{module}/{path}");
                    insert_import_binding(
                        component_path,
                        &import.alias,
                        ImportBindingTarget::Module(target.clone()),
                        import_bindings,
                    )?;
                    insert_module_component_import(
                        component_path,
                        &import.alias,
                        &target,
                        ancestry.len() == 1,
                        module_component_imports,
                    )?;
                }
            }
            ComponentImportTarget::InterfaceApi { interface, version } => {
                insert_import_binding(
                    component_path,
                    &import.alias,
                    ImportBindingTarget::Interface {
                        interface: interface.clone(),
                        version: version.clone(),
                    },
                    import_bindings,
                )?;
            }
        }
    }
    Ok(())
}

fn insert_import_binding(
    owner: &Path,
    alias: &str,
    incoming: ImportBindingTarget,
    import_bindings: &mut HashMap<(PathBuf, String), ImportBindingTarget>,
) -> Result<(), CompileFrontendError> {
    let key = (owner.to_path_buf(), alias.to_string());
    if let Some(existing) = import_bindings.get(&key)
        && existing != &incoming
    {
        return Err(CompileFrontendError::ConflictingImportAlias {
            alias: alias.to_string(),
            owner: owner.to_path_buf(),
            existing: existing.describe(),
            incoming: incoming.describe(),
        });
    }
    import_bindings.insert(key, incoming);
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ImportBindingTarget {
    Local(PathBuf),
    Module(String),
    Interface {
        interface: String,
        version: Option<String>,
    },
}

impl ImportBindingTarget {
    fn describe(&self) -> String {
        match self {
            Self::Local(path) => format!("local target {}", path.display()),
            Self::Module(module_id) => format!("module target {module_id}"),
            Self::Interface { interface, version } => format!(
                "interface target {}{}",
                interface,
                version
                    .as_deref()
                    .map(|version| format!("@{version}"))
                    .unwrap_or_default()
            ),
        }
    }
}

fn insert_local_component(
    owner: &Path,
    alias: &str,
    target: &Path,
    component: Arc<ComponentFile>,
    local_components: &mut HashMap<String, Arc<ComponentFile>>,
) {
    let key = crate::scoped_local_component_key(owner, alias, target);
    local_components.entry(key).or_insert(component);
}

fn insert_module_component_import(
    owner: &Path,
    alias: &str,
    module_id: &str,
    is_root: bool,
    module_component_imports: &mut HashMap<String, String>,
) -> Result<(), CompileFrontendError> {
    if is_root {
        module_component_imports.insert(alias.to_string(), module_id.to_string());
    } else {
        module_component_imports.insert(
            crate::scoped_module_import_key(owner, alias),
            module_id.to_string(),
        );
    }
    Ok(())
}

fn resolve_module_entrypoint_path(
    module_dir: &Path,
    entrypoint: &str,
) -> Result<PathBuf, CompileFrontendError> {
    mesh_core_module::package::resolve_contained_module_file(
        module_dir,
        entrypoint,
        "frontend entrypoint",
    )
    .map_err(|source| CompileFrontendError::InvalidSourcePath {
        path: module_dir.join(entrypoint),
        message: source.to_string(),
    })
}

fn resolve_local_component_file(
    source: &str,
    component_path: &Path,
    module_dir: &Path,
) -> Result<PathBuf, CompileFrontendError> {
    mesh_core_module::package::resolve_contained_component_file(
        module_dir,
        component_path,
        source,
        "local component import",
    )
    .map_err(|error| CompileFrontendError::InvalidSourcePath {
        path: component_path.parent().unwrap_or(module_dir).join(source),
        message: error.to_string(),
    })
}

fn resolve_local_component_path(
    source: &str,
    component_path: &Path,
    module_dir: &Path,
) -> Result<PathBuf, CompileFrontendError> {
    mesh_core_module::package::resolve_contained_component_path(
        module_dir,
        component_path,
        source,
        "local component import",
    )
    .map_err(|error| CompileFrontendError::InvalidSourcePath {
        path: component_path.parent().unwrap_or(module_dir).join(source),
        message: error.to_string(),
    })
}

fn validate_standalone_imports(
    root: &ComponentFile,
    root_path: &Path,
    module_dir: &Path,
    local_components: &HashMap<String, Arc<ComponentFile>>,
) -> Result<(), CompileFrontendError> {
    let mut ancestry = Vec::new();
    validate_component_template(
        root,
        root_path,
        module_dir,
        local_components,
        true,
        &HashSet::new(),
        &mut ancestry,
    )
}

fn validate_component_template(
    component: &ComponentFile,
    path: &Path,
    module_dir: &Path,
    local_components: &HashMap<String, Arc<ComponentFile>>,
    strict_scope: bool,
    explicit_props: &HashSet<String>,
    ancestry: &mut Vec<PathBuf>,
) -> Result<(), CompileFrontendError> {
    if ancestry.iter().any(|existing| existing == path) {
        return Ok(());
    }
    ancestry.push(path.to_path_buf());

    let allowed_symbols = component_allowed_symbols(component, explicit_props);
    let local_imports = component
        .imports
        .iter()
        .filter_map(|import| match &import.target {
            ComponentImportTarget::ComponentLocal(source) => Some((import.alias.as_str(), source)),
            _ => None,
        })
        .collect::<HashMap<_, _>>();

    if let Some(template) = &component.template {
        validate_template_nodes(
            &template.root,
            path,
            module_dir,
            local_components,
            strict_scope,
            &allowed_symbols,
            &HashSet::new(),
            &local_imports,
            ancestry,
        )?;
    }

    ancestry.pop();
    Ok(())
}

fn validate_template_nodes(
    nodes: &[TemplateNode],
    path: &Path,
    module_dir: &Path,
    local_components: &HashMap<String, Arc<ComponentFile>>,
    strict_scope: bool,
    allowed_symbols: &HashSet<String>,
    loop_locals: &HashSet<String>,
    local_imports: &HashMap<&str, &String>,
    ancestry: &mut Vec<PathBuf>,
) -> Result<(), CompileFrontendError> {
    for node in nodes {
        match node {
            TemplateNode::Element(element) => {
                if mesh_core_elements::element_contract_for_tag(&element.tag).is_none() {
                    return Err(CompileFrontendError::UnknownElementTag {
                        path: path.to_path_buf(),
                        tag: element.tag.clone(),
                        span: element.span,
                    });
                }
                for attr in &element.attributes {
                    if attr.name == "position-anchor-ref"
                        && matches!(element.tag.as_str(), "popover" | "tooltip")
                    {
                        continue;
                    }
                    if let Some(diagnostic) =
                        mesh_core_elements::unsupported_attribute(&element.tag, &attr.name)
                    {
                        return Err(CompileFrontendError::UnsupportedElementAttribute {
                            path: path.to_path_buf(),
                            tag: element.tag.clone(),
                            attribute: attr.name.clone(),
                            action: diagnostic.action,
                            span: attr.span.unwrap_or(element.span),
                        });
                    }
                }
                crate::bindings::lower_value_bindings(element).map_err(|message| {
                    CompileFrontendError::StandaloneComponentViolation {
                        path: path.to_path_buf(),
                        message,
                        span: element.span,
                    }
                })?;
                for attr in &element.attributes {
                    if let AttributeValue::TwoWayBinding(target) = &attr.value {
                        if loop_locals.contains(target.trim()) {
                            return Err(CompileFrontendError::StandaloneComponentViolation {
                                path: path.to_path_buf(),
                                message: "two-way binding cannot assign a loop-local snapshot"
                                    .into(),
                                span: attr.span.unwrap_or(element.span),
                            });
                        }
                    }
                }
                if strict_scope {
                    validate_attributes(&element.attributes, path, allowed_symbols, loop_locals)?;
                }
                validate_template_nodes(
                    &element.children,
                    path,
                    module_dir,
                    local_components,
                    strict_scope,
                    allowed_symbols,
                    loop_locals,
                    local_imports,
                    ancestry,
                )?;
            }
            TemplateNode::Text(_) => {}
            TemplateNode::Slot(slot) => validate_template_nodes(
                &slot.children,
                path,
                module_dir,
                local_components,
                strict_scope,
                allowed_symbols,
                loop_locals,
                local_imports,
                ancestry,
            )?,
            TemplateNode::Expr(expr) => {
                if strict_scope {
                    validate_expression(
                        &expr.expression,
                        path,
                        allowed_symbols,
                        loop_locals,
                        expr.expression_span,
                    )?;
                }
            }
            TemplateNode::If(if_node) => {
                if strict_scope {
                    validate_expression(
                        &if_node.condition,
                        path,
                        allowed_symbols,
                        loop_locals,
                        if_node.condition_span,
                    )?;
                }
                validate_template_nodes(
                    &if_node.then_children,
                    path,
                    module_dir,
                    local_components,
                    strict_scope,
                    allowed_symbols,
                    loop_locals,
                    local_imports,
                    ancestry,
                )?;
                validate_template_nodes(
                    &if_node.else_children,
                    path,
                    module_dir,
                    local_components,
                    strict_scope,
                    allowed_symbols,
                    loop_locals,
                    local_imports,
                    ancestry,
                )?;
            }
            TemplateNode::For(for_node) => {
                if strict_scope {
                    validate_expression(
                        &for_node.iterable,
                        path,
                        allowed_symbols,
                        loop_locals,
                        for_node.iterable_span,
                    )?;
                }
                let mut child_loop_locals = loop_locals.clone();
                child_loop_locals.insert(for_node.item_name.clone());
                if strict_scope && let Some(key) = &for_node.key {
                    validate_expression(
                        key,
                        path,
                        allowed_symbols,
                        &child_loop_locals,
                        for_node.key_span.unwrap_or(for_node.span),
                    )?;
                }
                validate_template_nodes(
                    &for_node.children,
                    path,
                    module_dir,
                    local_components,
                    strict_scope,
                    allowed_symbols,
                    &child_loop_locals,
                    local_imports,
                    ancestry,
                )?;
            }
            TemplateNode::Component(component_ref) => {
                if let Some(attr) = component_ref
                    .props
                    .iter()
                    .find(|attr| matches!(attr.value, AttributeValue::TwoWayBinding(_)))
                {
                    return Err(CompileFrontendError::StandaloneComponentViolation {
                        path: path.to_path_buf(),
                        message: "two-way bindings require a native value element".into(),
                        span: attr.span.unwrap_or(component_ref.span),
                    });
                }
                if strict_scope {
                    validate_attributes(&component_ref.props, path, allowed_symbols, loop_locals)?;
                }
                validate_template_nodes(
                    &component_ref.children,
                    path,
                    module_dir,
                    local_components,
                    strict_scope,
                    allowed_symbols,
                    loop_locals,
                    local_imports,
                    ancestry,
                )?;

                if let Some(source) = local_imports.get(component_ref.name.as_str()) {
                    let child_path = resolve_local_component_path(source, path, module_dir)?;
                    let child_component = local_components
                        .get(&crate::scoped_local_component_key(
                            path,
                            &component_ref.name,
                            &child_path,
                        ))
                        .or_else(|| local_components.get(&component_ref.name));
                    let Some(child_component) = child_component else {
                        continue;
                    };
                    let public_props =
                        normalized_public_prop_schema(child_component.props.as_ref());
                    validate_component_import_props(
                        component_ref,
                        child_component,
                        &public_props,
                        path,
                    )?;
                    let explicit_props = component_ref
                        .props
                        .iter()
                        .map(|attr| attr.name.clone())
                        .collect::<HashSet<_>>();
                    validate_component_template(
                        child_component,
                        &child_path,
                        module_dir,
                        local_components,
                        true,
                        &explicit_props,
                        ancestry,
                    )?;
                }
            }
        }
    }
    Ok(())
}

/// Validate one authored component reference against the imported component's
/// public prop boundary. Dynamic expressions are checked by the runtime once
/// their value exists; static literals are fully typed here.
pub fn validate_component_import_props(
    reference: &mesh_core_component::template::ComponentRef,
    child: &ComponentFile,
    public_props: &[PropDef],
    parent_path: &Path,
) -> Result<(), CompileFrontendError> {
    let declarations = child
        .props
        .as_ref()
        .map(|block| {
            block
                .props
                .iter()
                .map(|definition| (definition.name.as_str(), definition))
                .collect::<HashMap<_, _>>()
        })
        .unwrap_or_default();
    let public_props = public_props
        .iter()
        .map(|definition| (definition.name.as_str(), definition))
        .collect::<HashMap<_, _>>();
    let public_fields = public_component_fields(child);
    validate_projected_slots(reference, child, parent_path)?;

    for attribute in &reference.props {
        if attribute.name == "bind:this" {
            continue;
        }
        if attribute.name == "render-import" {
            if !matches!(&attribute.value, AttributeValue::Static(value)
                if mesh_core_elements::RenderImport::parse(value).is_some())
            {
                return Err(component_prop_error(
                    parent_path,
                    &reference.name,
                    &attribute.name,
                    attribute.span.unwrap_or(reference.span),
                    "expected a literal list of texture exports or export=alias pairs".into(),
                ));
            }
            continue;
        }

        let Some(_definition) = declarations.get(attribute.name.as_str()) else {
            if public_fields.contains(&attribute.name) {
                continue;
            }
            return Err(component_prop_error(
                parent_path,
                &reference.name,
                &attribute.name,
                attribute.span.unwrap_or(reference.span),
                format!(
                    "child component `{}` has no public prop or field named `{}`",
                    reference.name, attribute.name
                ),
            ));
        };

        let Some(definition) = public_props.get(attribute.name.as_str()) else {
            return Err(component_prop_error(
                parent_path,
                &reference.name,
                &attribute.name,
                attribute.span.unwrap_or(reference.span),
                format!(
                    "child component `{}` prop `{}` is private (`expose: false`)",
                    reference.name, attribute.name
                ),
            ));
        };

        if let AttributeValue::Static(value) = &attribute.value {
            static_prop_value(definition, value).map_err(|message| {
                component_prop_error(
                    parent_path,
                    &reference.name,
                    &attribute.name,
                    attribute.span.unwrap_or(reference.span),
                    format!(
                        "invalid value for child prop `{}`: {message}",
                        attribute.name
                    ),
                )
            })?;
        }
    }
    Ok(())
}

fn public_component_fields(component: &ComponentFile) -> HashSet<String> {
    let mut fields = HashSet::new();
    if let Some(script) = &component.script {
        fields.extend(script.metadata.state_vars.iter().cloned());
        fields.extend(script.metadata.public_functions.iter().cloned());
    }
    fields
}

fn static_prop_value(definition: &PropDef, value: &str) -> Result<PropValue, String> {
    mesh_core_component::parse_prop_literal(definition, value).map_err(|error| {
        format!(
            "child prop `{}` has invalid literal `{value}`: {}",
            definition.name, error.message
        )
    })
}

/// A parent may fill only the projection outlets the child's template
/// declares; content for any other slot would be dropped without a trace.
fn validate_projected_slots(
    reference: &mesh_core_component::template::ComponentRef,
    child: &ComponentFile,
    parent_path: &Path,
) -> Result<(), CompileFrontendError> {
    if reference.children.is_empty() {
        return Ok(());
    }
    let declared = child
        .template
        .as_ref()
        .map(|template| mesh_core_component::template::declared_outlets(&template.root))
        .unwrap_or_default();
    for (index, node) in reference.children.iter().enumerate() {
        let slot = reference.child_slot(index);
        if declared.contains(&slot) {
            continue;
        }
        let span = match node {
            TemplateNode::Element(node) => node.span,
            TemplateNode::Component(node) => node.span,
            TemplateNode::Slot(node) => node.span,
            TemplateNode::If(node) => node.span,
            TemplateNode::For(node) => node.span,
            TemplateNode::Text(node) => node.span,
            TemplateNode::Expr(node) => node.span,
        };
        let known = if declared.is_empty() {
            "it declares no <slot>".to_owned()
        } else {
            format!("its slots are: {}", declared.join(", "))
        };
        return Err(CompileFrontendError::StandaloneComponentViolation {
            path: parent_path.to_path_buf(),
            message: format!(
                "unknown_slot: component `{}` has no slot `{slot}`; {known}",
                reference.name
            ),
            span,
        });
    }
    Ok(())
}

fn component_prop_error(
    path: &Path,
    component: &str,
    prop: &str,
    span: SourceSpan,
    message: String,
) -> CompileFrontendError {
    CompileFrontendError::StandaloneComponentViolation {
        path: path.to_path_buf(),
        message: format!("component `{component}` attribute `{prop}`: {message}"),
        span,
    }
}

fn validate_attributes(
    attrs: &[Attribute],
    path: &Path,
    allowed_symbols: &HashSet<String>,
    loop_locals: &HashSet<String>,
) -> Result<(), CompileFrontendError> {
    for attr in attrs {
        match &attr.value {
            AttributeValue::Binding(expr) | AttributeValue::TwoWayBinding(expr) => {
                validate_expression(
                    expr,
                    path,
                    allowed_symbols,
                    loop_locals,
                    attr.span.unwrap_or_default(),
                )?;
            }
            // bind:this targets a local variable by design — skip public-symbol validation.
            AttributeValue::InstanceBinding(_) => {}
            AttributeValue::EventHandlerExpression { expression, .. } => {
                for identifier in expression.referenced_identifiers() {
                    if is_handler_builtin(identifier) {
                        continue;
                    }
                    validate_identifier(
                        identifier,
                        path,
                        allowed_symbols,
                        loop_locals,
                        attr.span.unwrap_or_default(),
                    )?;
                }
            }
            AttributeValue::EventHandler(handler) => {
                validate_identifier(
                    handler,
                    path,
                    allowed_symbols,
                    loop_locals,
                    attr.span.unwrap_or_default(),
                )?;
            }
            AttributeValue::EventHandlerCall { handler, args } => {
                validate_identifier(
                    handler,
                    path,
                    allowed_symbols,
                    loop_locals,
                    attr.span.unwrap_or_default(),
                )?;
                for arg in args {
                    validate_expression(
                        arg,
                        path,
                        allowed_symbols,
                        loop_locals,
                        attr.span.unwrap_or_default(),
                    )?;
                }
            }
            AttributeValue::Static(_) => {}
        }
    }
    Ok(())
}

fn validate_expression(
    expr: &str,
    path: &Path,
    allowed_symbols: &HashSet<String>,
    loop_locals: &HashSet<String>,
    span: SourceSpan,
) -> Result<(), CompileFrontendError> {
    // The compiled expression's references respect lexical scope, so inline
    // function parameters and locals are not mistaken for component symbols.
    let identifiers = match mesh_core_expression::compile_expression(expr) {
        Ok(expression) => expression.referenced_identifiers().to_vec(),
        Err(_) => referenced_identifiers(expr),
    };
    for identifier in identifiers {
        if allowed_symbols.contains(&identifier)
            || loop_locals.contains(&identifier)
            || is_template_builtin(&identifier)
        {
            continue;
        }
        return Err(CompileFrontendError::StandaloneComponentViolation {
            path: path.to_path_buf(),
            message: format!("unknown standalone component symbol `{identifier}` in `{expr}`"),
            span,
        });
    }
    Ok(())
}

fn validate_identifier(
    identifier: &str,
    path: &Path,
    allowed_symbols: &HashSet<String>,
    loop_locals: &HashSet<String>,
    span: SourceSpan,
) -> Result<(), CompileFrontendError> {
    if allowed_symbols.contains(identifier) || loop_locals.contains(identifier) {
        return Ok(());
    }

    Err(CompileFrontendError::StandaloneComponentViolation {
        path: path.to_path_buf(),
        message: format!("unknown standalone component symbol `{identifier}`"),
        span,
    })
}

fn is_template_builtin(name: &str) -> bool {
    matches!(
        name,
        "math"
            | "string"
            | "table"
            | "utf8"
            | "bit32"
            | "buffer"
            | "type"
            | "typeof"
            | "tostring"
            | "tonumber"
            | "pairs"
            | "ipairs"
            | "next"
            | "select"
            | "unpack"
    )
}

fn is_handler_builtin(name: &str) -> bool {
    matches!(
        name,
        "mesh"
            | "self"
            | "module"
            | "require"
            | "import"
            | "task"
            | "effect"
            | "computed"
            | "math"
            | "string"
            | "table"
            | "utf8"
            | "bit32"
            | "buffer"
            | "coroutine"
            | "os"
            | "assert"
            | "error"
            | "pcall"
            | "xpcall"
            | "type"
            | "typeof"
            | "tostring"
            | "tonumber"
            | "pairs"
            | "ipairs"
            | "next"
            | "select"
            | "unpack"
            | "print"
            | "warn"
    )
}

fn component_allowed_symbols(
    component: &ComponentFile,
    explicit_props: &HashSet<String>,
) -> HashSet<String> {
    let mut allowed = HashSet::from([
        "t".to_string(),
        "this".to_string(),
        "props".to_string(),
        "slots".to_string(),
        "refs".to_string(),
        "surface".to_string(),
        "settings".to_string(),
        "elements".to_string(),
    ]);
    allowed.extend(explicit_props.iter().cloned());

    for import in &component.imports {
        if matches!(import.target, ComponentImportTarget::InterfaceApi { .. }) {
            allowed.insert(import.alias.clone());
        }
    }

    if let Some(script) = &component.script {
        allowed.extend(script.metadata.state_vars.iter().cloned());
        allowed.extend(script.metadata.lexical_bindings.iter().cloned());
        allowed.extend(
            script
                .metadata
                .service_bindings
                .iter()
                .map(|(_, local)| local.clone()),
        );
        allowed.extend(script.metadata.functions.iter().cloned());
        allowed.extend(script.metadata.required_aliases.iter().cloned());
        allowed.extend(script.metadata.interface_proxies.keys().cloned());
    }

    allowed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(name: &str) -> PathBuf {
        PathBuf::from(format!("/tmp/{name}"))
    }

    fn component(source: &str) -> ComponentFile {
        mesh_core_component::parse_component(source).unwrap()
    }

    #[test]
    fn standalone_templates_read_the_host_surface() {
        let template = component("<template><text>{surface.edge}</text></template>");
        let allowed = component_allowed_symbols(&template, &HashSet::new());
        validate_expression(
            "surface.edge",
            Path::new("test.mesh"),
            &allowed,
            &HashSet::new(),
            SourceSpan::default(),
        )
        .unwrap();
    }

    #[test]
    fn standalone_templates_accept_luau_builtins_and_reject_unknown_names() {
        let allowed = HashSet::from(["value".to_owned()]);
        for expression in [
            "type(value) == 'table'",
            "math.max(tonumber(value) or 0, 1)",
            "string.upper(tostring(value))",
        ] {
            validate_expression(
                expression,
                Path::new("test.mesh"),
                &allowed,
                &HashSet::new(),
                SourceSpan::default(),
            )
            .unwrap();
        }
        assert!(
            validate_expression(
                "unknown(value)",
                Path::new("test.mesh"),
                &allowed,
                &HashSet::new(),
                SourceSpan::default()
            )
            .is_err()
        );
    }

    #[test]
    fn known_pseudo_states_are_accepted_by_compiler_validation() {
        let source = r#"
<template><box /></template>
<style>
box:hover { opacity: 0.9; }
box:required { opacity: 0.8; }
box:selected { opacity: 0.7; }
box:expanded { opacity: 0.6; }
box:pressed { opacity: 0.5; }
box:invalid { opacity: 0.4; }
box:value { opacity: 0.3; }
</style>
"#;
        let component = component(source);
        validate_component_pseudo_states(Path::new("/tmp/states.mesh"), &component).unwrap();
    }

    #[test]
    fn unknown_template_element_has_a_source_owned_compiler_diagnostic() {
        let mut component = component("<template><box /></template>");
        let Some(TemplateNode::Element(element)) = component
            .template
            .as_mut()
            .and_then(|template| template.root.first_mut())
        else {
            panic!("test component should contain a root element");
        };
        element.tag = "not-an-element".into();
        let source_path = path("unknown-element.mesh");
        let error = validate_standalone_imports(
            &component,
            &source_path,
            Path::new("/tmp"),
            &HashMap::new(),
        )
        .unwrap_err();

        assert!(matches!(
            error,
            CompileFrontendError::UnknownElementTag { ref tag, span, .. }
                if tag == "not-an-element" && span.start < span.end
        ));
        assert_eq!(error.category(), FrontendDiagnosticCategory::Validation);
        assert_eq!(error.source_path(), Some(source_path.as_path()));
        assert!(error.source_span().is_some());
    }

    #[test]
    fn unsupported_element_attribute_is_a_compile_error_at_the_attribute() {
        let source = "<template><box>\n<text colour=\"red\">hi</text></box></template>";
        let component = component(source);
        let source_path = path("unsupported-attribute.mesh");
        let error = validate_standalone_imports(
            &component,
            &source_path,
            Path::new("/tmp"),
            &HashMap::new(),
        )
        .unwrap_err();

        let CompileFrontendError::UnsupportedElementAttribute {
            ref tag,
            ref attribute,
            span,
            ..
        } = error
        else {
            panic!("expected an unsupported attribute error, got {error:?}");
        };
        assert_eq!((tag.as_str(), attribute.as_str()), ("text", "colour"));
        assert_eq!(&source[span.start..span.start + 6], "colour");
        assert_eq!(error.category(), FrontendDiagnosticCategory::Validation);
        assert!(error.to_string().contains("unsupported attribute `colour` on <text>"));
    }

    #[test]
    fn prefixed_and_declared_element_attributes_still_compile() {
        let component = component(
            "<template><box class=\"a\" data-x=\"1\" aria-label=\"b\" hidden=\"true\"><text>hi</text></box></template>",
        );
        validate_standalone_imports(
            &component,
            &path("ok.mesh"),
            Path::new("/tmp"),
            &HashMap::new(),
        )
        .unwrap();
    }

    #[test]
    fn unknown_pseudo_states_have_a_source_owned_compiler_diagnostic() {
        let source = r#"
<template><box /></template>
<style>box:pressedly { opacity: 0.5; }</style>
"#;
        let component = component(source);
        let error = validate_component_pseudo_states(Path::new("/tmp/states.mesh"), &component)
            .unwrap_err();
        assert!(matches!(
            error,
            CompileFrontendError::UnsupportedPseudoState { ref state, span, .. }
                if state == "pressedly" && span == component.style.as_ref().unwrap().span
        ));
        assert!(error.source_span().is_some());
    }

    #[test]
    fn control_parts_are_validated_against_their_host() {
        let valid = component(
            r#"
<template><slider class="volume" /></template>
<style>
slider:active::thumb { width: 48px; }
.volume::track { height: 6px; }
</style>
"#,
        );
        validate_component_pseudo_states(Path::new("/tmp/parts.mesh"), &valid).unwrap();

        for (css, part) in [
            ("slider::knob", "slider::knob"),
            ("button::thumb", "button::thumb"),
        ] {
            let source =
                format!("<template><box /></template>\n<style>{css} {{ width: 1px; }}</style>");
            let error =
                validate_component_pseudo_states(Path::new("/tmp/parts.mesh"), &component(&source))
                    .unwrap_err();
            assert!(
                matches!(
                    error,
                    CompileFrontendError::UnknownPseudoElement { ref selector, .. }
                        if selector == part
                ),
                "{error}"
            );
        }
    }

    #[test]
    fn imported_component_cannot_read_parent_variable_implicitly() {
        let root = component(
            r#"
<template>
  <Child />
</template>
<script lang="luau">
local Child = require("./child.mesh")
theme_icon = "weather-clear"
</script>
"#,
        );
        let child = component(
            r#"
<template>
  <icon name="{theme_icon}" />
</template>
"#,
        );

        let err = validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::from([("Child".to_string(), Arc::new(child))]),
        )
        .unwrap_err();

        assert!(matches!(
            err,
            CompileFrontendError::StandaloneComponentViolation { .. }
        ));
        assert!(err.source_span().is_some_and(|span| span.start < span.end));
        assert!(err.to_string().contains("theme_icon"));
    }

    #[test]
    fn imported_component_cannot_read_parent_handler_implicitly() {
        let root = component(
            r#"
<template>
  <Child />
</template>
<script lang="luau">
local Child = require("./child.mesh")
function onThemeToggle()
end
</script>
"#,
        );
        let child = component(
            r#"
<template>
  <button onclick={onThemeToggle}>Toggle</button>
</template>
"#,
        );

        let err = validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::from([("Child".to_string(), Arc::new(child))]),
        )
        .unwrap_err();

        assert!(err.to_string().contains("onThemeToggle"));
    }

    #[test]
    fn imported_component_can_use_explicit_props() {
        let root = component(
            r#"
<template>
  <Child theme_icon="{theme_icon}" />
</template>
<script lang="luau">
local Child = require("./child.mesh")
theme_icon = "weather-clear"
</script>
"#,
        );
        let child = component(
            r#"
<props>
{
    theme_icon = { type = "icon" },
}
</props>
<template>
  <icon name="{theme_icon}" />
</template>
"#,
        );

        validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::from([("Child".to_string(), Arc::new(child))]),
        )
        .unwrap();
    }

    #[test]
    fn projected_content_must_target_a_slot_the_child_declares() {
        let child = component(
            r#"<template><column><slot /><slot name="actions"><text>{t("none")}</text></slot></column></template>"#,
        );
        let children = HashMap::from([("Card".to_owned(), Arc::new(child))]);
        let validate = |body: &str, children: &HashMap<String, Arc<ComponentFile>>| {
            let root = component(&format!(
                r#"<template><Card>{body}</Card></template>
<script lang="luau">
local Card = require("./card.mesh")
label = "x"
function save() end
</script>"#
            ));
            validate_standalone_imports(&root, &path("main.mesh"), Path::new("/tmp"), children)
        };
        validate(
            r#"<text>{label}</text><button slot="actions" onclick={save} />"#,
            &children,
        )
        .unwrap();

        let error = validate(r#"<text slot="detail">x</text>"#, &children)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(
                "unknown_slot: component `Card` has no slot `detail`; its slots are: default, actions"
            ),
            "{error}"
        );

        // Projected content is checked in the parent's scope, like the rest
        // of the parent's template.
        let error = validate(r#"<text>{missing}</text>"#, &children)
            .unwrap_err()
            .to_string();
        assert!(error.contains("missing"), "{error}");

        let sealed = HashMap::from([(
            "Card".to_owned(),
            Arc::new(component(r#"<template><box /></template>"#)),
        )]);
        let error = validate("<text>x</text>", &sealed).unwrap_err().to_string();
        assert!(
            error.contains("has no slot `default`; it declares no <slot>"),
            "{error}"
        );
    }

    #[test]
    fn slots_is_a_known_symbol_in_child_templates_and_fallback_is_child_scoped() {
        let root = component(
            r#"<template><Card /></template>
<script lang="luau">local Card = require("./card.mesh")</script>"#,
        );
        let ok = component(
            r#"<template>{#if slots.actions}<slot name="actions" />{/if}<slot><text>{note}</text></slot></template>
<script lang="luau">note = "empty"</script>"#,
        );
        validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::from([("Card".to_owned(), Arc::new(ok))]),
        )
        .unwrap();
        let bad = component(r#"<template><slot><text>{undeclared}</text></slot></template>"#);
        let error = validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::from([("Card".to_owned(), Arc::new(bad))]),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("undeclared"), "{error}");
    }

    #[test]
    fn child_texture_imports_are_literal_composition_attributes() {
        let child = component(r#"<template><box /></template>"#);
        let children = HashMap::from([("Child".to_owned(), Arc::new(child))]);
        for (value, valid) in [
            (r#""thumbnail=preview second""#, true),
            ("{imports}", false),
        ] {
            let root = component(&format!(
                r#"<template><Child render-import={value} /></template>
<script lang="luau">
local Child = require("./child.mesh")
imports = "thumbnail"
</script>"#,
            ));
            let result = validate_standalone_imports(
                &root,
                &path("main.mesh"),
                Path::new("/tmp"),
                &children,
            );
            if valid {
                result.unwrap();
            } else {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("literal list of texture exports")
                );
            }
        }
    }

    #[test]
    fn child_component_props_validate_publicity_and_static_types() {
        let root = component(
            r#"
<template>
  <Child mode="wrong" />
</template>
<script lang="luau">
local Child = require("./child.mesh")
</script>
"#,
        );
        let child = component(
            r#"
<props>
{
    mode = { type = "enum", options = {"compact", "cozy"} },
}
</props>
<template><box /></template>
"#,
        );

        let error = validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::from([("Child".to_string(), Arc::new(child))]),
        )
        .expect_err("invalid child enum value accepted");
        assert!(
            error
                .to_string()
                .contains("invalid value for child prop `mode`")
        );

        let root = component(
            r#"
<template>
  <Child secret="value" />
</template>
<script lang="luau">
local Child = require("./child.mesh")
</script>
"#,
        );
        let child = component(
            r#"
<props>
{
    secret = { type = "string", expose = false },
}
</props>
<template><box /></template>
"#,
        );
        let error = validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::from([("Child".to_string(), Arc::new(child))]),
        )
        .expect_err("private child prop accepted");
        assert!(error.to_string().contains("is private"));

        let root = component(
            r#"
<template>
  <Child missing="value" />
</template>
<script lang="luau">
local Child = require("./child.mesh")
</script>
"#,
        );
        let child = component(r#"<template><box /></template>"#);
        let error = validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::from([("Child".to_string(), Arc::new(child))]),
        )
        .expect_err("unknown child prop accepted");
        assert!(error.to_string().contains("has no public prop or field"));
    }

    #[test]
    fn child_public_script_fields_remain_valid_component_inputs() {
        let root = component(
            r#"
<template>
  <Child title="From parent" />
</template>
<script lang="luau">
local Child = require("./child.mesh")
</script>
"#,
        );
        let child = component(
            r#"
<template><text>{title}</text></template>
<script lang="luau">
title = "Default"
</script>
"#,
        );

        validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::from([("Child".to_string(), Arc::new(child))]),
        )
        .expect("public script field rejected as child input");
    }

    #[test]
    fn two_way_bindings_validate_targets_and_loop_scope() {
        for (markup, message) in [
            (r#"<input bind:value="value + 1" />"#, "variable name"),
            (r#"<text bind:value="value" />"#, "not supported"),
            (
                r#"{#for value in values}<input bind:value="value" />{/for}"#,
                "loop-local",
            ),
            (r#"<input bind:value="missing" />"#, "missing"),
        ] {
            let root = component(&format!(
                r#"<template>{markup}</template><script lang="luau">value = 1; values = {{1, 2}}</script>"#
            ));
            let error = validate_standalone_imports(
                &root,
                &path("main.mesh"),
                Path::new("/tmp"),
                &HashMap::new(),
            )
            .unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
            assert!(error.source_span().is_some());
        }
        let root = component(
            r#"<template><input bind:value="value" /></template><script lang="luau">value = "initial"</script>"#,
        );
        validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::new(),
        )
        .unwrap();
    }

    #[test]
    fn root_unknown_expression_reports_its_expression_span() {
        let root = component(r#"<template><text>{missing_root}</text></template>"#);
        let expected_span = match &root.template.as_ref().unwrap().root[0] {
            TemplateNode::Element(element) => match &element.children[0] {
                TemplateNode::Expr(expression) => expression.expression_span,
                other => panic!("expected expression child, got {other:?}"),
            },
            other => panic!("expected element root, got {other:?}"),
        };

        let error = validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::new(),
        )
        .expect_err("unknown root expression symbol accepted");

        assert!(error.to_string().contains("missing_root"));
        assert_eq!(error.source_span(), Some(expected_span));
        assert_eq!(error.category(), FrontendDiagnosticCategory::Validation);
    }

    #[test]
    fn lexical_template_helpers_remain_private_component_members() {
        let root = component(
            r#"
<template><text>{label()}</text></template>
<script lang="luau">
local function label() return "Private helper" end
</script>
"#,
        );
        validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::new(),
        )
        .expect("lexical helpers should be available to templates");
        assert!(!public_component_fields(&root).contains("label"));
    }

    #[test]
    fn root_expression_scope_allows_props_and_keyed_loop_locals() {
        let root = component(
            r#"
<props>
{
    title = { type = "string", default = "Items" },
}
</props>
<template>
  <text>{props.title}</text>
  {#for item in items key={item.id}}<text>{item.name}</text>{/for}
</template>
<script lang="luau">
items = {}
</script>
"#,
        );

        validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::new(),
        )
        .expect("root props and keyed loop locals should be in scope");
    }

    #[test]
    fn nested_keyed_loop_expression_uses_the_component_scope() {
        let root = component(
            r#"
<template><Child /></template>
<script lang="luau">
local Child = require("./child.mesh")
</script>
"#,
        );
        let child = component(
            r#"
<template>
  {#for item in items key={missing_key}}<text>{item.name}</text>{/for}
</template>
<script lang="luau">
items = {}
</script>
"#,
        );
        let expected_span = match &child.template.as_ref().unwrap().root[0] {
            TemplateNode::For(for_node) => for_node.key_span.unwrap(),
            other => panic!("expected keyed loop root, got {other:?}"),
        };

        let error = validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::from([("Child".to_string(), Arc::new(child))]),
        )
        .expect_err("unknown nested keyed-loop symbol accepted");

        assert!(error.to_string().contains("missing_key"));
        assert_eq!(error.source_span(), Some(expected_span));
    }

    #[test]
    fn imported_component_can_use_translation_builtin() {
        let root = component(
            r#"
<template>
  <Child />
</template>
<script lang="luau">
local Child = require("./child.mesh")
</script>
"#,
        );
        let child = component(
            r#"
<template>
  <text>{t("nav.current")}</text>
</template>
"#,
        );

        validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::from([("Child".to_string(), Arc::new(child))]),
        )
        .unwrap();
    }

    #[test]
    fn local_component_source_paths_are_contained_and_canonical() {
        let root = std::env::temp_dir().join(format!(
            "mesh-frontend-component-paths-{}",
            std::process::id()
        ));
        let owner = root.join("src/main.mesh");
        let child = root.join("src/components/child.mesh");
        std::fs::create_dir_all(child.parent().unwrap()).unwrap();
        std::fs::write(&owner, "").unwrap();
        std::fs::write(&child, "").unwrap();

        let resolved = resolve_local_component_file("./components/child", &owner, &root)
            .expect("contained component path");
        assert_eq!(resolved, child.canonicalize().unwrap());

        let error = resolve_local_component_file("/tmp/outside.mesh", &owner, &root)
            .expect_err("absolute component path must fail");
        assert!(matches!(
            error,
            CompileFrontendError::InvalidSourcePath { .. }
        ));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn frontend_entrypoint_paths_are_contained_and_canonical() {
        let workspace = tempfile::tempdir().unwrap();
        let directory = workspace.path().join("module");
        std::fs::create_dir_all(&directory).unwrap();
        let source = directory.join("src/main.mesh");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, "<template><box /></template>").unwrap();

        let resolved = resolve_module_entrypoint_path(&directory, "src/main.mesh")
            .expect("contained frontend entrypoint");
        assert_eq!(resolved, source.canonicalize().unwrap());

        let outside = workspace.path().join("outside.mesh");
        std::fs::write(&outside, "<template><box /></template>").unwrap();
        for entrypoint in ["../outside.mesh", outside.to_str().unwrap()] {
            assert!(
                resolve_module_entrypoint_path(&directory, entrypoint).is_err(),
                "entrypoint {entrypoint:?} must remain inside the module root"
            );
        }

        #[cfg(unix)]
        {
            let linked = directory.join("linked.mesh");
            std::os::unix::fs::symlink(&outside, &linked).unwrap();
            assert!(
                resolve_module_entrypoint_path(&directory, "linked.mesh").is_err(),
                "symlinked entrypoints must be rejected"
            );
        }
    }

    #[test]
    fn component_style_urls_resolve_against_the_component_file_directory() {
        let workspace = tempfile::tempdir().unwrap();
        let src = workspace.path().join("src");
        std::fs::create_dir_all(src.join("assets")).unwrap();
        let main = src.join("main.mesh");
        let child = src.join("child.mesh");
        std::fs::write(
            &main,
            concat!(
                "<template><Child /></template>",
                "<script lang=\"luau\">local Child = require(\"./child.mesh\")</script>",
                "<style>",
                "box { background-image: url(assets/panel.png); }",
                "card { background: #fff url(\"bg.webp\") no-repeat; }",
                "data { background-image: url(data:image/png;base64,AAA); }",
                "esc { background-image: url(../outside.png); }",
                "token { background-image: var(--panel-image); }",
                "@container (min-width: 100px) { inner { background-image: url(assets/key.png); } }",
                "</style>",
            ),
        )
        .unwrap();
        std::fs::write(
            &child,
            concat!(
                "<template><box /></template>",
                "<style>box { background-image: url(child.png); }</style>",
            ),
        )
        .unwrap();

        let manifest = mesh_core_module::Manifest {
            package: mesh_core_module::ModuleSection {
                id: "test".into(),
                version: "0.1.0".into(),
                module_type: mesh_core_module::ModuleType::Widget,
                api_version: "0.1.0".into(),
                name: None,
                license: None,
                description: None,
                authors: vec![],
                repository: None,
            },
            compatibility: Default::default(),
            dependencies: Default::default(),
            capabilities: Default::default(),
            entrypoints: mesh_core_module::manifest::EntrypointsSection {
                main: Some("src/main.mesh".into()),
            },
            accessibility: None,
            keybinds: Default::default(),
            actions: Default::default(),
            i18n: None,
            theme: None,
            service: None,
            provides: vec![],
            interface: None,
            interfaces: Vec::new(),
            extensions: vec![],
            exports: Default::default(),
            hosted_extension_points: Default::default(),
            extension_point_contributions: Default::default(),
            surface_layout: None,
            assets: None,
            icons: None,
            icon_pack: None,
            icon_requirements: Default::default(),
            translations: Default::default(),
        };
        let compiled = compile_frontend_entrypoint(&manifest, workspace.path(), "src/main.mesh")
            .expect("module compiles");
        let rule_value = |component: &ComponentFile, selector: &str| -> Option<String> {
            component
                .style
                .as_ref()?
                .rules
                .iter()
                .find(|rule| matches!(&rule.selector, mesh_core_theme::css::Selector::Tag(tag) if tag == selector))
                .and_then(|rule| {
                    rule.declarations
                        .iter()
                        .find(|declaration| declaration.property == "background-image")
                        .or_else(|| {
                            rule.declarations
                                .iter()
                                .find(|declaration| declaration.property == "background")
                        })
                })
                .and_then(|declaration| match &declaration.value {
                    mesh_core_theme::css::StyleValue::Literal(value) => Some(value.clone()),
                    _ => None,
                })
        };
        assert_eq!(
            rule_value(&compiled.component, "box").as_deref(),
            Some(format!("url({})", src.join("assets/panel.png").display()).as_str()),
            "root style url should resolve against the component file directory"
        );
        let theme = mesh_core_theme::default_theme();
        let (style, diagnostics) = mesh_core_elements::StyleResolver::new(&theme)
            .resolve_node_style_with_diagnostics(
                &compiled.component.style.as_ref().unwrap().rules,
                "box",
                &[],
                None,
                Default::default(),
                Default::default(),
            );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(
            style.background_paint,
            mesh_core_elements::style::BackgroundPaint::Image(
                mesh_core_elements::style::StyleImageSource {
                    path: src.join("assets/panel.png").to_string_lossy().into_owned(),
                }
            ),
            "the resolved url should reach the node as an image paint"
        );
        assert!(
            rule_value(&compiled.component, "card")
                .unwrap()
                .contains(&format!("url({})", src.join("bg.webp").display())),
            "quoted url should resolve"
        );
        assert_eq!(
            rule_value(&compiled.component, "data").as_deref(),
            Some("url(\"data:image/png;base64,AAA\")"),
            "data URIs pass through untouched"
        );
        assert_eq!(
            rule_value(&compiled.component, "esc").as_deref(),
            Some("url(\"../outside.png\")"),
            "escaping paths pass through untouched"
        );
        assert_eq!(
            rule_value(&compiled.component, "token"),
            None,
            "var() references keep runtime resolution"
        );
        assert!(
            compiled
                .component
                .style
                .as_ref()
                .unwrap()
                .rules
                .iter()
                .any(|rule| {
                    matches!(&rule.selector, mesh_core_theme::css::Selector::Tag(tag) if tag == "inner")
                        && rule
                            .declarations
                            .iter()
                            .any(|declaration| matches!(
                                &declaration.value,
                                mesh_core_theme::css::StyleValue::Literal(value)
                                    if value == &format!("url({})", src.join("assets/key.png").display())
                            ))
                }),
            "urls inside container rules resolve too"
        );

        let child_component = compiled
            .local_components
            .values()
            .next()
            .expect("child component");
        assert_eq!(
            rule_value(child_component, "box").as_deref(),
            Some(format!("url({})", src.join("child.png").display()).as_str()),
            "local import urls resolve against the imported file's own directory"
        );
    }

    #[test]
    fn recursive_component_imports_reject_external_paths() {
        let workspace = tempfile::tempdir().unwrap();
        let directory = workspace.path().join("module");
        std::fs::create_dir_all(&directory).unwrap();
        let owner_path = directory.join("src/main.mesh");
        std::fs::create_dir_all(owner_path.parent().unwrap()).unwrap();
        let outside = workspace.path().join("outside.mesh");
        std::fs::write(&outside, "<template><box /></template>").unwrap();

        let assert_rejected = |source: &str| {
            std::fs::write(
                &owner_path,
                format!(
                    "<template><Item /></template><script lang=\"luau\">local Item = require(\"{source}\")</script>"
                ),
            )
            .unwrap();
            let root = parse_component_file(&owner_path).unwrap();
            let mut local_components = HashMap::new();
            let mut module_component_imports = HashMap::new();
            let mut seen_local_paths = HashSet::new();
            let mut parsed_components = HashMap::from([(owner_path.clone(), root.clone())]);
            let mut import_bindings = HashMap::new();
            let mut ancestry = vec![owner_path.clone()];
            let error = collect_imports(
                &root,
                &owner_path,
                &directory,
                &mut local_components,
                &mut module_component_imports,
                &mut seen_local_paths,
                &mut parsed_components,
                &mut HashMap::new(),
                &mut import_bindings,
                &mut ancestry,
            )
            .expect_err("external component import must be rejected");
            assert!(
                matches!(error, CompileFrontendError::InvalidSourcePath { .. }),
                "unexpected error for {source:?}: {error:?}"
            );
        };

        assert_rejected("../../outside.mesh");
        assert_rejected(outside.to_str().unwrap());

        #[cfg(unix)]
        {
            let linked = directory.join("linked.mesh");
            std::os::unix::fs::symlink(&outside, &linked).unwrap();
            assert_rejected("../linked.mesh");
        }
    }

    #[test]
    fn root_component_keeps_its_own_scope() {
        let root = component(
            r#"
<template>
  <button onclick={onTap}>{label}</button>
</template>
<script lang="luau">
label = "Hello"
function onTap()
end
</script>
"#,
        );

        validate_standalone_imports(
            &root,
            &path("main.mesh"),
            Path::new("/tmp"),
            &HashMap::new(),
        )
        .unwrap();
    }

    #[test]
    fn recursive_imports_are_resolved_by_canonical_owner_and_alias() {
        let directory = tempfile::tempdir().unwrap();
        let root_path = directory.path().join("main.mesh");
        let branch_a = directory.path().join("branch-a.mesh");
        let branch_b = directory.path().join("branch-b.mesh");
        let item_a = directory.path().join("item-a.mesh");
        let item_b = directory.path().join("item-b.mesh");
        std::fs::write(
            &root_path,
            r#"
<template><BranchA /><BranchB /></template>
<script lang="luau">
local BranchA = require("./branch-a.mesh")
local BranchB = require("./branch-b.mesh")
</script>
"#,
        )
        .unwrap();
        std::fs::write(
            &branch_a,
            r#"
<template><Item /></template>
<script lang="luau">local Item = require("./item-a.mesh")</script>
"#,
        )
        .unwrap();
        std::fs::write(
            &branch_b,
            r#"
<template><Item /></template>
<script lang="luau">local Item = require("./item-b.mesh")</script>
"#,
        )
        .unwrap();
        std::fs::write(&item_a, "<template><text>A</text></template>").unwrap();
        std::fs::write(&item_b, "<template><text>B</text></template>").unwrap();

        let root = parse_component_file(&root_path).unwrap();
        let mut local_components = HashMap::new();
        let mut module_component_imports = HashMap::new();
        let mut seen_local_paths = HashSet::new();
        let mut parsed_components = HashMap::from([(root_path.clone(), root.clone())]);
        let mut import_bindings = HashMap::new();
        let mut ancestry = vec![root_path.clone()];
        collect_imports(
            &root,
            &root_path,
            directory.path(),
            &mut local_components,
            &mut module_component_imports,
            &mut seen_local_paths,
            &mut parsed_components,
            &mut HashMap::new(),
            &mut import_bindings,
            &mut ancestry,
        )
        .unwrap();

        let root_path = root_path.canonicalize().unwrap();
        let branch_a = branch_a.canonicalize().unwrap();
        let branch_b = branch_b.canonicalize().unwrap();
        let item_a = item_a.canonicalize().unwrap();
        let item_b = item_b.canonicalize().unwrap();
        assert!(
            local_components.contains_key(&crate::scoped_local_component_key(
                &branch_a, "Item", &item_a,
            ))
        );
        assert!(
            local_components.contains_key(&crate::scoped_local_component_key(
                &branch_b, "Item", &item_b,
            ))
        );
        assert!(
            !local_components.contains_key("Item"),
            "recursive aliases must not leak into an unscoped index"
        );
        assert_eq!(seen_local_paths.len(), 4);

        validate_standalone_imports(&root, &root_path, directory.path(), &local_components)
            .unwrap();
    }

    #[test]
    fn recursive_import_cycle_reports_canonical_path_chain() {
        let directory = tempfile::tempdir().unwrap();
        let root_path = directory.path().join("main.mesh");
        let first_path = directory.path().join("first.mesh");
        let second_path = directory.path().join("second.mesh");
        std::fs::write(
            &root_path,
            "<template><First /></template><script lang=\"luau\">local First = require(\"./first.mesh\")</script>",
        )
        .unwrap();
        std::fs::write(
            &first_path,
            "<template><Second /></template><script lang=\"luau\">local Second = require(\"./second.mesh\")</script>",
        )
        .unwrap();
        std::fs::write(
            &second_path,
            "<template><First /></template><script lang=\"luau\">local First = require(\"./first.mesh\")</script>",
        )
        .unwrap();

        let root = parse_component_file(&root_path).unwrap();
        let mut local_components = HashMap::new();
        let mut module_component_imports = HashMap::new();
        let mut seen_local_paths = HashSet::new();
        let mut parsed_components = HashMap::from([(root_path.clone(), root.clone())]);
        let mut import_bindings = HashMap::new();
        let mut ancestry = vec![root_path.clone()];
        let error = collect_imports(
            &root,
            &root_path,
            directory.path(),
            &mut local_components,
            &mut module_component_imports,
            &mut seen_local_paths,
            &mut parsed_components,
            &mut HashMap::new(),
            &mut import_bindings,
            &mut ancestry,
        )
        .unwrap_err();

        let first = first_path.canonicalize().unwrap();
        let second = second_path.canonicalize().unwrap();
        assert!(matches!(error, CompileFrontendError::ImportCycle { .. }));
        let message = error.to_string();
        assert!(message.contains(&first.display().to_string()));
        assert!(message.contains(&second.display().to_string()));
    }

    #[test]
    fn import_alias_collision_reports_owner_and_targets() {
        let owner = PathBuf::from("/module/src/owner.mesh");
        let mut bindings = HashMap::new();
        insert_import_binding(
            &owner,
            "Item",
            ImportBindingTarget::Local(PathBuf::from("/module/src/one.mesh")),
            &mut bindings,
        )
        .unwrap();
        let error = insert_import_binding(
            &owner,
            "Item",
            ImportBindingTarget::Module("@mesh/item".into()),
            &mut bindings,
        )
        .unwrap_err();

        assert!(matches!(
            error,
            CompileFrontendError::ConflictingImportAlias { ref alias, .. } if alias == "Item"
        ));
        assert!(error.to_string().contains("owner.mesh"));
        assert!(error.to_string().contains("@mesh/item"));
    }
}

#[cfg(test)]
mod parse_cache_tests {
    use super::*;

    fn settings_module() -> (Manifest, PathBuf) {
        let module_dir =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../modules/frontend/settings");
        let loaded = mesh_core_module::manifest::load_canonical_manifest(&module_dir)
            .expect("settings manifest should load");
        (loaded.manifest, module_dir)
    }

    #[test]
    fn identical_sources_in_different_directories_keep_their_own_asset_base() {
        let root = tempfile::tempdir().unwrap();
        let source =
            "<template><box /></template>\n<style>box { background-image: url(bg.png); }</style>\n";
        let mut parsed = Vec::new();
        for name in ["a", "b"] {
            let dir = root.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join("main.mesh");
            std::fs::write(&file, source).unwrap();
            parsed.push((dir, parse_component_file(&file).unwrap()));
        }
        for (dir, component) in parsed {
            let style = component.style.as_ref().expect("style block");
            let rendered = format!("{:?}", style.rules);
            assert!(
                rendered.contains(&dir.join("bg.png").display().to_string()),
                "{rendered}"
            );
        }
    }

    #[test]
    fn cached_parse_compiles_identically() {
        let (manifest, module_dir) = settings_module();
        let cold = compile_frontend_module(&manifest, &module_dir).expect("cold compile");
        let warm = compile_frontend_module(&manifest, &module_dir).expect("warm compile");
        assert_eq!(
            format!("{:?}", cold.component),
            format!("{:?}", warm.component)
        );
        assert_eq!(
            format!(
                "{:?}",
                cold.local_components
                    .keys()
                    .collect::<std::collections::BTreeSet<_>>()
            ),
            format!(
                "{:?}",
                warm.local_components
                    .keys()
                    .collect::<std::collections::BTreeSet<_>>()
            )
        );
        assert_eq!(cold.watched_paths.len(), warm.watched_paths.len());
    }

    #[test]
    fn one_component_imported_by_two_owners_is_one_allocation() {
        let directory = tempfile::tempdir().unwrap();
        let write = |name: &str, source: &str| {
            let path = directory.path().join(name);
            std::fs::write(&path, source).unwrap();
            path
        };
        let item_import =
            "<template><Item /></template><script lang=\"luau\">local Item = require(\"./item.mesh\")</script>";
        let root_path = write(
            "main.mesh",
            "<template><A /><B /></template><script lang=\"luau\">local A = require(\"./a.mesh\")\nlocal B = require(\"./b.mesh\")</script>",
        );
        let a = write("a.mesh", item_import);
        let b = write("b.mesh", &format!("{item_import}\n"));
        let item = write("item.mesh", "<template><text>item</text></template>");
        let root = parse_component_file(&root_path).unwrap();
        let mut local_components = HashMap::new();
        collect_imports(
            &root,
            &root_path,
            directory.path(),
            &mut local_components,
            &mut HashMap::new(),
            &mut HashSet::new(),
            &mut HashMap::from([(root_path.clone(), root.clone())]),
            &mut HashMap::new(),
            &mut HashMap::new(),
            &mut vec![root_path.clone()],
        )
        .unwrap();
        let item = item.canonicalize().unwrap();
        let from = |owner: &Path| {
            local_components[&crate::scoped_local_component_key(
                &owner.canonicalize().unwrap(),
                "Item",
                &item,
            )]
            .clone()
        };
        assert!(Arc::ptr_eq(&from(&a), &from(&b)));
    }
}
