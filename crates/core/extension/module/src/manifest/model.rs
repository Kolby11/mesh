use mesh_core_capability::Capability;
use mesh_core_elements::style::is_supported_css_property;
use mesh_core_surface_policy::{
    SURFACE_ROLE_FIELD_METADATA, SurfaceFieldScope, SurfaceRoleField, SurfaceRoleFieldMetadata,
};
use mesh_core_theme::TokenValue;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// The normalized contents of a module manifest, regardless of source format.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub package: ModuleSection,
    #[serde(default)]
    pub compatibility: CompatibilitySection,
    #[serde(default)]
    pub dependencies: DependenciesSection,
    #[serde(default)]
    pub capabilities: CapabilitiesSection,
    #[serde(default)]
    pub entrypoints: EntrypointsSection,
    #[serde(default)]
    pub accessibility: Option<AccessibilitySection>,
    #[serde(default)]
    pub keybinds: KeybindsSection,
    /// Actions another process may invoke by id, keyed by that id.
    #[serde(default)]
    pub actions: BTreeMap<String, ActionContribution>,
    #[serde(default)]
    pub i18n: Option<I18nSection>,
    #[serde(default)]
    pub theme: Option<ThemeSection>,
    #[serde(default)]
    pub service: Option<ServiceSection>,
    #[serde(default)]
    pub provides: Vec<ProvidedInterface>,
    #[serde(default)]
    pub interface: Option<InterfaceSection>,
    /// Inline `mesh.interfaces` contracts: the low-friction carrier for
    /// single-provider domains.
    #[serde(default)]
    pub interfaces: Vec<InterfaceSection>,
    #[serde(default)]
    pub extensions: Vec<ExtensionSection>,
    #[serde(default)]
    pub exports: ExportsSection,
    /// Extension points this module hosts, keyed by contract name.
    #[serde(default)]
    pub hosted_extension_points: HashMap<String, HostedExtensionPoint>,
    /// Contributions this module makes, keyed by extension point contract name.
    #[serde(default)]
    pub extension_point_contributions: HashMap<String, Vec<ExtensionPointContribution>>,
    #[serde(default)]
    pub assets: Option<AssetsSection>,
    #[serde(default)]
    pub icons: Option<IconsSection>,
    #[serde(default)]
    pub icon_pack: Option<IconPackSection>,
    #[serde(default)]
    pub icon_requirements: IconRequirementsSection,
    #[serde(default)]
    pub translations: HashMap<String, HashMap<String, String>>,
    #[serde(default)]
    pub surface_layout: Option<SurfaceLayoutSection>,
}

impl Manifest {
    /// Return normalized backend/interface declarations.
    pub fn declared_provides(&self) -> Vec<ProvidedInterface> {
        if !self.provides.is_empty() {
            return self.provides.clone();
        }

        self.service
            .as_ref()
            .map(|service| {
                vec![ProvidedInterface {
                    interface: service.provides.clone(),
                    version: None,
                    base_module: None,
                    backend_name: Some(service.backend_name.clone()),
                    priority: service.priority,
                    optional_capabilities: Vec::new(),
                }]
            })
            .unwrap_or_default()
    }

    /// The primary service declaration, synthesized from `provides` if absent.
    pub fn primary_service(&self) -> Option<ServiceSection> {
        if let Some(service) = &self.service {
            return Some(service.clone());
        }

        self.provides.first().map(|provided| ServiceSection {
            provides: provided.interface.clone(),
            backend_name: provided
                .backend_name
                .clone()
                .unwrap_or_else(|| self.package.id.clone()),
            priority: provided.priority,
        })
    }

    pub fn required_module_dependencies(&self) -> Vec<String> {
        self.dependencies
            .modules
            .iter()
            .filter(|(_, spec)| !spec.is_optional())
            .map(|(module_id, _)| module_id.clone())
            .collect()
    }

    pub fn exported_component_tag(&self) -> Option<&str> {
        self.exports
            .component
            .as_ref()
            .map(|component| component.tag.as_str())
    }

    /// True when the module declares its own top-level surface. A module that
    /// only exports an embeddable component has no surface of its own.
    pub fn declares_surface(&self) -> bool {
        self.surface_layout.is_some()
    }

    /// True when the module exports a component and declares no `mesh.surface`,
    /// so it is embedded into a host surface rather than owning one. The shell
    /// creates no layer surface for it; its `<popover>` content is promoted
    /// into a child surface of the embedding host. Requiring an export as well
    /// as an absent surface keeps a frontend that merely forgot its surface
    /// block from being silently treated as embeddable.
    pub fn is_embeddable_component(&self) -> bool {
        self.exports.component.is_some() && !self.declares_surface()
    }

    pub fn validate_keybinds(&self) -> Result<(), String> {
        self.keybinds.validate()
    }
}

fn validate_theme_token_key(token_name: &str) -> Result<(), String> {
    if token_name.trim().is_empty() {
        return Err("mesh.theme.tokens cannot contain empty names".into());
    }
    if !token_name.contains('.') {
        return Err(format!(
            "mesh.theme.tokens entry '{token_name}' must use a dotted namespace"
        ));
    }
    let canonical = mesh_core_theme::module_token_name(token_name);
    let namespace = canonical.split('.').next().unwrap_or_default();
    if mesh_core_theme::is_standard_token_namespace(namespace) {
        return Err(format!(
            "mesh.theme.tokens entry '{token_name}' uses the semantic contract group '{namespace}'; module tokens need their own namespace so they cannot shadow contract roles"
        ));
    }
    Ok(())
}

fn validate_theme_value_references(value: &str) -> Result<(), String> {
    let mut rest = value;
    while let Some(start) = rest.find("var(") {
        let variable_start = start + "var(".len();
        let variable_end = rest[variable_start..]
            .find(')')
            .map(|offset| variable_start + offset)
            .ok_or_else(|| format!("invalid var() reference in '{value}'"))?;
        let variable_name = rest[variable_start..variable_end].trim();
        if variable_name.is_empty() {
            return Err(format!("empty var() reference in '{value}'"));
        }
        if !variable_name.starts_with("--") {
            return Err(format!(
                "var() reference '{variable_name}' must use a CSS custom property name"
            ));
        }
        if variable_name.contains("--@") {
            return Err(format!(
                "var() reference '{variable_name}' must not use explicit module token syntax"
            ));
        }
        rest = &rest[variable_end + 1..];
    }

    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleSection {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub version: String,
    #[serde(rename = "type")]
    pub module_type: ModuleType,
    pub api_version: String,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub repository: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccessibilitySection {
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModuleType {
    Surface,
    Widget,
    Backend,
    Theme,
    LanguagePack,
    IconPack,
    FontPack,
    SoundPack,
    Interface,
    Library,
    Component,
    Composition,
}

impl std::fmt::Display for ModuleType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Surface => write!(f, "surface"),
            Self::Widget => write!(f, "widget"),
            Self::Backend => write!(f, "backend"),
            Self::Theme => write!(f, "theme"),
            Self::LanguagePack => write!(f, "language-pack"),
            Self::IconPack => write!(f, "icon-pack"),
            Self::FontPack => write!(f, "font-pack"),
            Self::SoundPack => write!(f, "sound-pack"),
            Self::Interface => write!(f, "interface"),
            Self::Library => write!(f, "library"),
            Self::Component => write!(f, "component"),
            Self::Composition => write!(f, "composition"),
        }
    }
}

/// Single-service declaration, collapsed from `mesh.provides` when a module
/// provides exactly one interface.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceSection {
    pub provides: String,
    pub backend_name: String,
    #[serde(default)]
    pub priority: u32,
}

/// One `mesh.provides` entry: an interface this backend implements.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProvidedInterface {
    pub interface: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub base_module: Option<String>,
    #[serde(default)]
    pub backend_name: Option<String>,
    #[serde(default)]
    pub priority: u32,
    #[serde(default)]
    pub optional_capabilities: Vec<String>,
}

/// When a backend provider does periodic work, declared per implementation
/// as `mesh.implements[].demand`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderDemand {
    /// Polls on its own schedule whether or not anything consumes it.
    #[default]
    Always,
    /// Polls only while a consumer holds demand for the interface; the
    /// runtime reports changes through `mesh.service.has_consumers()` and
    /// `on_demand(self, active)`.
    Consumers,
}

impl ProviderDemand {
    pub fn is_always(&self) -> bool {
        *self == Self::Always
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CompatibilitySection {
    #[serde(default)]
    pub mesh: Option<String>,
    #[serde(default)]
    pub compositors: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DependenciesSection {
    #[serde(default)]
    pub modules: HashMap<String, DependencySpec>,
    #[serde(default)]
    pub interfaces: Vec<InterfaceDependency>,
    #[serde(default)]
    pub icon_packs: OptionalDependencyGroup,
    #[serde(default)]
    pub language_packs: OptionalDependencyGroup,
    #[serde(default)]
    pub themes: OptionalDependencyGroup,
    #[serde(default)]
    pub native_libs: Vec<NativeDependency>,
    #[serde(default)]
    pub binaries: Vec<BinaryDependency>,
    #[serde(default)]
    pub fonts: Vec<FontDependency>,
}

impl DependenciesSection {
    pub fn is_empty(&self) -> bool {
        self.modules.is_empty()
            && self.interfaces.is_empty()
            && self.icon_packs.is_empty()
            && self.language_packs.is_empty()
            && self.themes.is_empty()
            && self.native_libs.is_empty()
            && self.binaries.is_empty()
            && self.fonts.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DependencySpec {
    Simple(String),
    Detailed {
        version: String,
        #[serde(default)]
        optional: Option<bool>,
    },
}

impl DependencySpec {
    pub fn is_optional(&self) -> bool {
        matches!(
            self,
            Self::Detailed {
                optional: Some(true),
                ..
            }
        )
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OptionalDependencyGroup {
    #[serde(default)]
    pub required: Vec<String>,
    #[serde(default)]
    pub optional: Vec<String>,
}

impl OptionalDependencyGroup {
    pub fn is_empty(&self) -> bool {
        self.required.is_empty() && self.optional.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InterfaceDependency {
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeDependency {
    pub name: String,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BinaryDependency {
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub packages: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FontDependency {
    pub family: String,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CapabilitiesSection {
    #[serde(default)]
    pub required: Vec<String>,
    #[serde(default)]
    pub optional: Vec<String>,
}

impl CapabilitiesSection {
    pub fn required_capabilities(&self) -> Vec<Capability> {
        self.required.iter().map(Capability::new).collect()
    }

    pub fn optional_capabilities(&self) -> Vec<Capability> {
        self.optional.iter().map(Capability::new).collect()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EntrypointsSection {
    #[serde(default)]
    pub main: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum LocalizedText {
    Literal(String),
    Translation {
        #[serde(rename = "t")]
        key: String,
        fallback: String,
    },
}

impl<'de> Deserialize<'de> for LocalizedText {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum RawLocalizedText {
            Literal(String),
            Translation { t: String, fallback: String },
        }

        match RawLocalizedText::deserialize(deserializer)? {
            RawLocalizedText::Literal(value) => Ok(Self::Literal(value)),
            RawLocalizedText::Translation { t, fallback } => {
                Ok(Self::Translation { key: t, fallback })
            }
        }
    }
}

impl LocalizedText {
    pub fn fallback_text(&self) -> &str {
        match self {
            Self::Literal(value) => value,
            Self::Translation { fallback, .. } => fallback,
        }
    }

    pub fn translation_key(&self) -> Option<&str> {
        match self {
            Self::Literal(_) => None,
            Self::Translation { key, .. } => Some(key),
        }
    }

    pub fn validate(&self, field_path: &str) -> Result<(), String> {
        match self {
            Self::Literal(value) if value.trim().is_empty() => {
                Err(format!("{field_path} cannot be empty"))
            }
            Self::Translation { key, .. } if key.trim().is_empty() => {
                Err(format!("{field_path}.t cannot be empty"))
            }
            Self::Translation { fallback, .. } if fallback.trim().is_empty() => {
                Err(format!("{field_path}.fallback cannot be empty"))
            }
            _ => Ok(()),
        }
    }

    pub fn is_suspicious_raw_i18n_key(&self) -> bool {
        match self {
            Self::Literal(value) => value.contains('.') && !value.chars().any(char::is_whitespace),
            Self::Translation { .. } => false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KeybindsSection {
    #[serde(default, flatten)]
    pub actions: HashMap<String, KeybindAction>,
}

impl KeybindsSection {
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }

    pub fn validate(&self) -> Result<(), String> {
        self.validate_at("mesh.keybinds")
    }

    pub fn validate_at(&self, field_path: &str) -> Result<(), String> {
        for (action_id, action) in &self.actions {
            if action_id.trim().is_empty() {
                return Err(format!("{field_path} cannot contain empty action ids"));
            }
            action.validate(action_id, field_path)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeybindAction {
    #[serde(default)]
    pub scope: KeybindScope,
    #[serde(default)]
    pub label: Option<LocalizedText>,
    #[serde(default)]
    pub description: Option<LocalizedText>,
    #[serde(default)]
    pub category: Option<LocalizedText>,
    #[serde(default)]
    pub trigger: KeybindTrigger,
    #[serde(default, rename = "localizedTriggers")]
    pub localized_triggers: HashMap<String, KeybindTrigger>,
}

impl KeybindAction {
    fn validate(&self, action_id: &str, field_path: &str) -> Result<(), String> {
        validate_optional_keybind_text(action_id, field_path, "label", self.label.as_ref())?;
        validate_optional_keybind_text(
            action_id,
            field_path,
            "description",
            self.description.as_ref(),
        )?;
        validate_optional_keybind_text(action_id, field_path, "category", self.category.as_ref())?;
        self.trigger.validate(action_id, field_path)?;
        for (locale, trigger) in &self.localized_triggers {
            if locale.trim().is_empty() {
                return Err(format!(
                    "{field_path}.{action_id}.localized_triggers cannot contain empty locale ids"
                ));
            }
            trigger.validate_modifiers(action_id, field_path)?;
        }
        Ok(())
    }
}

impl Default for KeybindAction {
    fn default() -> Self {
        Self {
            scope: KeybindScope::default(),
            label: None,
            description: None,
            category: None,
            trigger: KeybindTrigger::default(),
            localized_triggers: HashMap::new(),
        }
    }
}

fn validate_optional_keybind_text(
    action_id: &str,
    field_path: &str,
    field: &str,
    value: Option<&LocalizedText>,
) -> Result<(), String> {
    if let Some(value) = value {
        value.validate(&format!("{field_path}.{action_id}.{field}"))?;
    }
    Ok(())
}

/// One `mesh.contributes.actions` entry: a function of the module's entry
/// component that another process may call by action id.
///
/// The declaration is the whole public surface. A caller names the action and
/// supplies nothing else, so `handler` only ever receives `args`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionContribution {
    pub label: LocalizedText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<LocalizedText>,
    pub handler: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<serde_json::Value>,
    /// Show the surface if it is hidden and give it the keyboard once the
    /// handler ran, unless the handler returned `false`.
    #[serde(default)]
    pub focus: bool,
}

impl ActionContribution {
    pub fn validate(&self, action_id: &str, field_path: &str) -> Result<(), String> {
        let mut id = action_id.bytes();
        // ':' separates the surface from the action in the IPC command.
        if !id.next().is_some_and(|first| first.is_ascii_lowercase())
            || !id.all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
            })
        {
            return Err(format!(
                "{field_path} id '{action_id}' must start with a lowercase letter and contain \
                 only lowercase letters, digits, '-' and '_'"
            ));
        }
        let mut handler = self.handler.bytes();
        if !handler
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
            || !handler.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err(format!(
                "{field_path}.{action_id}.handler '{}' must be the name of a script function",
                self.handler
            ));
        }
        self.label
            .validate(&format!("{field_path}.{action_id}.label"))?;
        validate_optional_keybind_text(
            action_id,
            field_path,
            "description",
            self.description.as_ref(),
        )
    }
}

/// A key with its modifiers. `"key": "ctrl+Tab"` and
/// `"key": "Tab", "modifiers": ["ctrl"]` load as the same trigger.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "AuthoredKeybindTrigger")]
pub struct KeybindTrigger {
    #[serde(default)]
    pub kind: KeybindTriggerKind,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub modifiers: Vec<String>,
}

#[derive(Deserialize)]
struct AuthoredKeybindTrigger {
    #[serde(default)]
    kind: KeybindTriggerKind,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    modifiers: Vec<String>,
}

impl From<AuthoredKeybindTrigger> for KeybindTrigger {
    fn from(authored: AuthoredKeybindTrigger) -> Self {
        let AuthoredKeybindTrigger {
            kind,
            mut key,
            mut modifiers,
        } = authored;
        if let Some((prefix, last)) = key.as_deref().and_then(|key| key.rsplit_once('+'))
            && !prefix.trim().is_empty()
            && !last.trim().is_empty()
        {
            for modifier in prefix.split('+').map(|part| part.trim().to_ascii_lowercase()) {
                if !modifiers
                    .iter()
                    .any(|existing| existing.trim().eq_ignore_ascii_case(&modifier))
                {
                    modifiers.push(modifier);
                }
            }
            key = Some(last.trim().to_string());
        }
        Self {
            kind,
            key,
            modifiers,
        }
    }
}

impl KeybindTrigger {
    fn validate(&self, action_id: &str, field_path: &str) -> Result<(), String> {
        match self.kind {
            KeybindTriggerKind::Auto | KeybindTriggerKind::Ordinal => {
                if self.key.is_some() {
                    let kind = if self.kind == KeybindTriggerKind::Auto { "auto" } else { "ordinal" };
                    return Err(format!(
                        "{field_path}.{action_id}.trigger.key must be omitted for an {kind} trigger"
                    ));
                }
            }
            KeybindTriggerKind::Shortcut | KeybindTriggerKind::AccessKey => {
                if self.key.as_ref().is_some_and(|key| key.trim().is_empty()) {
                    return Err(format!(
                        "{field_path}.{action_id}.trigger.key cannot be empty"
                    ));
                }
            }
        }

        self.validate_modifiers(action_id, field_path)
    }

    fn validate_modifiers(&self, action_id: &str, field_path: &str) -> Result<(), String> {
        for modifier in &self.modifiers {
            if modifier.trim().is_empty() {
                return Err(format!(
                    "{field_path}.{action_id}.trigger.modifiers cannot contain empty values"
                ));
            }
            match modifier.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "shift" | "alt" | "option" => {}
                other => {
                    return Err(format!(
                        "{field_path}.{action_id}.trigger.modifiers contains unsupported modifier '{other}'"
                    ));
                }
            }
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeybindScope {
    #[default]
    Surface,
    Access,
    /// Active only while focus is inside the subscribing element.
    Focus,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeybindTriggerKind {
    #[default]
    Shortcut,
    AccessKey,
    /// No fixed key: the shell assigns one from the user's key priority list.
    Auto,
    /// Number the first nine eligible subscribers in tree order.
    Ordinal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct I18nSection {
    pub default_locale: String,
    pub bundled: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeSection {
    #[serde(default)]
    pub tokens: HashMap<String, TokenValue>,
    #[serde(default)]
    pub defaults: ThemeDefaultsSection,
    #[serde(default)]
    pub tokens_used: Vec<String>,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub modes: HashMap<String, String>,
    #[serde(default)]
    pub default_mode: Option<String>,
    #[serde(default)]
    pub extends: Option<String>,
    /// The module deliberately ignores the active theme (a brand mark, an art
    /// piece). Package and coverage views show it instead of letting users
    /// discover it.
    #[serde(default)]
    pub independent: bool,
}

impl ThemeSection {
    pub fn validate(&self) -> Result<(), String> {
        for (token_name, value) in &self.tokens {
            validate_theme_token_key(token_name)?;
            if let TokenValue::String(value) = value {
                validate_theme_value_references(value)?;
            }
        }

        for (component_name, defaults) in &self.defaults.components {
            if component_name.trim().is_empty() {
                return Err("mesh.theme.defaults.components keys cannot be empty".into());
            }
            for (property, value) in defaults {
                if !is_supported_css_property(property) {
                    return Err(format!(
                        "mesh.theme.defaults.components.{component_name} uses unsupported CSS property '{property}'"
                    ));
                }
                validate_theme_value_references(value)?;
            }
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ThemeDefaultsSection {
    #[serde(default)]
    pub components: HashMap<String, HashMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InterfaceSection {
    pub name: String,
    pub version: String,
    /// Inline contract JSON or the resolved contents of a module-relative
    /// contract file, parsed by `mesh_core_service::parse_interface_contract`.
    #[serde(default)]
    pub contract: Option<serde_json::Value>,
    #[serde(default)]
    pub extends: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionSection {
    pub interface: String,
    pub version: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExportsSection {
    #[serde(default)]
    pub component: Option<ComponentExport>,
    /// Named component exports (`mesh.provides.components`), from export name
    /// to the entry file relative to the module.
    #[serde(default)]
    pub components: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentExport {
    pub tag: String,
}

/// A UI extension point this module hosts.
///
/// The key is the point's contract name (`mesh.settings.page`), never a module
/// id, so a host can be replaced without breaking its contributors. Hosting is
/// declared explicitly because a host renders another module's UI inside its
/// own surface — that is a trust decision, not an inference.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HostedExtensionPoint {
    /// Accepted contract version range; `None` means any version.
    #[serde(default)]
    pub version: Option<String>,
    /// How the host lays contributions out: `row` (default), `column`, `stack`.
    #[serde(default)]
    pub layout: Option<String>,
    /// Cap on rendered contributions.
    #[serde(default)]
    pub max: Option<u32>,
    /// Defaults for named customizable slots in the host component.
    #[serde(default)]
    pub slots: std::collections::BTreeMap<String, CustomizableHostSlot>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomizableHostSlot {
    /// Stable contribution references in module-id:contribution-id form.
    #[serde(default)]
    pub defaults: Vec<String>,
}

/// One module's contribution to an extension point.
///
/// `entry` is a module-relative `.mesh` component compiled as an alternate root
/// of the contributing module. It renders inside the host's tree but executes
/// in its own private script environment with the contributing module's
/// capability grants and settings namespace; that environment may share the
/// surface's Luau VM (spec 00 §7).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ExtensionPointContribution {
    pub id: String,
    pub entry: String,
    #[serde(default)]
    pub order: Option<i64>,
    #[serde(default)]
    pub props: serde_json::Map<String, serde_json::Value>,
}

/// The typed home for the author-facing `mesh.surface` block.
///
/// Core owns the canonical defaults (`generic_surface_layout_fallback` in
/// `mesh-core-surface-config`); authors declare only overrides.
///
/// Placement only. Sizing and the show/hide transition live in the component's
/// CSS on the surface root and are measured at paint time — see
/// `docs/spec/03-components.md` §2.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SurfaceLayoutSection {
    /// `"layer"` (default, `zwlr_layer_shell_v1` chrome) or `"window"`
    /// (`xdg_toplevel`).
    ///
    /// Fields that belong to the other role are rejected as manifest
    /// diagnostics rather than ignored — the compositor, not MESH, places a
    /// toplevel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// What the surface is to the user (`"dock"`, `"panel"`,
    /// `"notifications"`, `"dashboard"`, `"wallpaper"`), as opposed to `role`, its protocol
    /// role. A composition or profile root overrides it with its own `role`.
    /// Author-only: never a user setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_role: Option<crate::package::ShellRole>,
    /// Whether the surface may move between roles while running ("pop out" a
    /// panel widget into a window and dock it back).
    ///
    /// The one case where declaring *both* field sets is meaningful, so the
    /// role-mismatch diagnostic does not apply. Runtime role changes are
    /// refused without this: a component laid out for one role can look wrong
    /// in the other, so the author opts in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promotable: Option<bool>,
    /// Well-known names (`launcher`, `control-center`, …) that surface IPC
    /// commands accept in place of the module or instance id, so a compositor
    /// keybind keeps working whichever profile provides the surface. A name
    /// addresses every active root surface that declares it. Author-only:
    /// never a user setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aliases: Option<Vec<String>>,
    /// Mutually exclusive overlays: showing a root surface hides every other
    /// visible root surface whose manifest names the same group. Author-only:
    /// never a user setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclusive_group: Option<String>,
    /// Screen edge or fixed corner from [`SURFACE_EDGE_VALUES`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    /// Layer-shell stacking layer: "background" | "bottom" | "top" | "overlay"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    /// Whether this surface starts visible when Mesh boots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_on_start: Option<bool>,
    /// "none" | "on_demand" | "exclusive" (durable default; runtime may override)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyboard_mode: Option<String>,
    /// Request whole-surface compositor blur by rule: gives the surface a
    /// `:blur`-suffixed layer-shell namespace that one compositor rule can
    /// target (Hyprland: `layerrule = blur, :blur$`). Element-precise blur of
    /// `backdrop-filter` regions goes through a blur protocol instead
    /// (styling spec §10) and needs no flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blur: Option<bool>,
    /// Center a `left`/`right` layer surface on its edge instead of pinning it
    /// to the top corner. Ignored for other anchors and for windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<bool>,
    /// Which outputs a layer surface is shown on: `"follow"` (the profile's
    /// `shell.outputs.mode`, the default), `"every"`, `"primary"` or a
    /// connector name such as `"DP-1"`. A connector belongs in a profile's
    /// placement, not in a module manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Window title (`role: "window"` only). Localizable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<LocalizedText>,
    /// `xdg_toplevel.set_app_id` (`role: "window"` only). Defaults to the
    /// module id so compositor window rules have something stable to match.
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "appId")]
    pub app_id: Option<String>,
    /// Whether the user may resize the window (`role: "window"` only).
    /// Defaults to true; false pins the window to its CSS-measured size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resizable: Option<bool>,
    /// `"client"` (default, MESH draws its own chrome) or `"server"`
    /// (`role: "window"` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decorations: Option<String>,
}

impl SurfaceLayoutSection {
    /// Author-facing fields that only apply to `role: "layer"`, and were set.
    /// Drives the manifest diagnostic that rejects layer placement on a window
    /// rather than silently dropping it.
    pub fn layer_only_fields(&self) -> Vec<&'static str> {
        self.role_only_fields(SurfaceFieldScope::Layer)
    }

    /// The mirror of [`Self::layer_only_fields`]: set fields that only apply
    /// to `role: "window"`.
    pub fn window_only_fields(&self) -> Vec<&'static str> {
        self.role_only_fields(SurfaceFieldScope::Window)
    }

    fn role_only_fields(&self, scope: SurfaceFieldScope) -> Vec<&'static str> {
        SURFACE_ROLE_FIELD_METADATA
            .iter()
            .filter(|metadata| metadata.scope == scope)
            .filter(|metadata| self.has_role_field(metadata))
            .map(|metadata| metadata.manifest_key)
            .collect()
    }

    fn has_role_field(&self, metadata: &SurfaceRoleFieldMetadata) -> bool {
        match metadata.field {
            SurfaceRoleField::Title => self.title.is_some(),
            SurfaceRoleField::AppId => self.app_id.is_some(),
            SurfaceRoleField::Resizable => self.resizable.is_some(),
            SurfaceRoleField::Decorations => self.decorations.is_some(),
            SurfaceRoleField::Anchor => self.anchor.is_some(),
            SurfaceRoleField::Center => self.center.is_some(),
            SurfaceRoleField::Layer => self.layer.is_some(),
            SurfaceRoleField::KeyboardMode => self.keyboard_mode.is_some(),
            SurfaceRoleField::Blur => self.blur.is_some(),
        }
    }
}

/// Canonical values accepted by the author-facing `mesh.surface` enums.
///
/// These parsers intentionally live with the manifest model rather than in a
/// runtime resolver so graph validation and every downstream consumer agree on
/// aliases and the normalized values.
pub const SURFACE_ROLE_VALUES: &[&str] = &["layer", "window", "lock", "auth-prompt"];
pub const WINDOW_DECORATIONS_VALUES: &[&str] = &["client", "server"];
pub const SURFACE_EDGE_VALUES: &[&str] = &[
    "top", "bottom", "left", "right", "top-left", "top-right", "bottom-left", "bottom-right",
];
pub const SURFACE_LAYER_VALUES: &[&str] = &["background", "bottom", "top", "overlay"];
pub const KEYBOARD_MODE_VALUES: &[&str] = &["none", "exclusive", "on_demand"];

pub fn canonical_surface_role(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "layer" => Some("layer"),
        "window" | "toplevel" => Some("window"),
        "lock" => Some("lock"),
        "auth-prompt" => Some("auth-prompt"),
        _ => None,
    }
}

pub fn canonical_window_decorations(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "client" | "client_side" | "csd" => Some("client"),
        "server" | "server_side" | "ssd" => Some("server"),
        _ => None,
    }
}

pub fn canonical_surface_edge(value: &str) -> Option<&'static str> {
    SURFACE_EDGE_VALUES
        .iter()
        .copied()
        .find(|edge| edge.eq_ignore_ascii_case(value.trim()))
}

pub fn canonical_surface_layer(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "background" => Some("background"),
        "bottom" => Some("bottom"),
        "top" => Some("top"),
        "overlay" => Some("overlay"),
        _ => None,
    }
}

pub fn canonical_keyboard_mode(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "none" => Some("none"),
        "exclusive" => Some("exclusive"),
        "on_demand" | "ondemand" | "on-demand" => Some("on_demand"),
        _ => None,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AssetsSection {
    #[serde(default)]
    pub icons: Option<IconAssets>,
}

/// Module-shipped icons. `"icons": "assets/icons"` is shorthand for
/// `{ "path": "assets/icons", "kind": "xdg" }`.
///
/// Font-glyph packs (Nerd Fonts and similar) use the object form with
/// `kind = "font"`. The shell registers the pack at `<module_id>`, so its
/// assets are referenced as `<module_id>:audio-volume-muted`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum IconAssets {
    Path(String),
    Detailed(DetailedIconAssets),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetailedIconAssets {
    pub path: String,
    #[serde(default)]
    pub kind: IconAssetsKind,
    /// Required when `kind = "font"`. Path to the font file relative to
    /// `path`. Ignored for `kind = "xdg"`.
    #[serde(default)]
    pub font_file: Option<String>,
    /// Required when `kind = "font"`. Path to the JSON glyph map relative
    /// to `path`. Ignored for `kind = "xdg"`.
    #[serde(default)]
    pub glyph_map: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IconAssetsKind {
    #[default]
    Xdg,
    Font,
}

impl IconAssets {
    pub fn path(&self) -> &str {
        match self {
            Self::Path(path) => path,
            Self::Detailed(details) => &details.path,
        }
    }
}

/// Frontend-side icon configuration. Mappings belong in icon-pack modules;
/// frontends declare only per-icon overrides — an escape hatch for pinning a
/// glyph regardless of the active pack chain — and an opt-out from the shell's
/// implicit default pack. Overrides use the `<pack-id>/<asset-name>` syntax.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IconsSection {
    #[serde(default)]
    pub overrides: HashMap<String, String>,
    /// When `true`, the shell's `icons.default_pack` is **not** prepended
    /// to this frontend's effective icon-pack chain. Frontends typically
    /// leave this `false` so the user's chosen default applies.
    #[serde(default)]
    pub ignore_shell_default: bool,
}

impl IconsSection {
    pub fn is_empty(&self) -> bool {
        self.overrides.is_empty() && !self.ignore_shell_default
    }
}

/// Frontend-side font configuration. Font-pack mappings stay owned by
/// `FontPackSection`; a frontend may only choose an ordered chain and pin a
/// role to another role/family reference.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FontsSection {
    #[serde(default)]
    pub overrides: HashMap<String, String>,
}

impl FontsSection {
    pub fn is_empty(&self) -> bool {
        self.overrides.is_empty()
    }
}

/// Icon-pack module section (`mesh.kind = "icon-pack"`): mapping table and
/// metadata only, no shipped assets.
///
/// - `id` — short alias for pack-qualified syntax (`<pack-id>/<asset-name>`),
///   kept distinct from the module id so it can stay short and stable.
/// - `kind` — the asset-source kind behind this pack: `xdg`, `font`, or
///   `file`.
/// - `covers` — advisory vocabulary coverage and version constraints.
/// - `requires` — system assets the pack resolves against. All version
///   constraints are **soft**: a missing or older asset warns at discovery but
///   never blocks loading.
/// - `axes` — variable-font axes the assets expose; the painter gates CSS
///   `--icon-*` custom properties on these.
/// - `mappings` — flat logical name → typed `<asset-pack>/<asset-name>` target,
///   where `multicolor` controls source-color preservation.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IconPackSection {
    pub id: String,
    #[serde(default)]
    pub kind: IconPackSourceKind,
    #[serde(default)]
    pub covers: HashMap<String, String>,
    #[serde(default)]
    pub requires: IconPackRequires,
    #[serde(default)]
    pub axes: IconPackAxes,
    #[serde(default)]
    pub mappings: HashMap<String, IconMappingTarget>,
    #[serde(default)]
    pub vocabularies: HashMap<String, HashMap<String, IconMappingTarget>>,
}

impl IconPackSection {
    /// Validate the resource-pack contract shared with prepared icon bindings.
    pub fn validate(&self) -> Result<(), String> {
        mesh_core_icon::validate_icon_pack(&mesh_core_icon::IconPackValidation {
            pack_id: &self.id,
            mappings: self
                .mappings
                .iter()
                .map(|(name, mapping)| (name.as_str(), mapping.target.as_str()))
                .collect(),
            vocabularies: self
                .vocabularies
                .iter()
                .map(|(owner, mappings)| {
                    (
                        owner.as_str(),
                        mappings
                            .iter()
                            .map(|(name, mapping)| (name.as_str(), mapping.target.as_str()))
                            .collect(),
                    )
                })
                .collect(),
            fonts: self
                .requires
                .fonts
                .iter()
                .map(|font| (font.alias.as_str(), font.family.as_str()))
                .collect(),
            theme_count: self.requires.themes.len(),
        })
        .map_err(|error| error.to_string())
    }
}

/// Font-pack module section. Mappings are semantic role names (for example
/// `body` or `mono`) to exact installed family names; chain composition and
/// pack-qualified resolution belong to the resource runtime.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FontPackSection {
    pub id: String,
    #[serde(default)]
    pub covers: HashMap<String, String>,
    #[serde(default)]
    pub requires: FontPackRequires,
    #[serde(default)]
    pub faces: Vec<FontPackFace>,
    #[serde(default)]
    pub mappings: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FontPackFace {
    pub family: String,
    pub file: String,
    #[serde(default = "default_font_face_weight")]
    pub weight: u16,
    #[serde(default)]
    pub style: FontPackFaceStyle,
    #[serde(default = "default_font_face_stretch")]
    pub stretch: u16,
    #[serde(default)]
    pub coverage: Vec<String>,
}

fn default_font_face_weight() -> u16 {
    400
}

fn default_font_face_stretch() -> u16 {
    100
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontPackFaceStyle {
    #[default]
    Normal,
    Italic,
    Oblique,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FontPackRequires {
    #[serde(default)]
    pub fonts: Vec<FontPackFontRequirement>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FontPackFontRequirement {
    pub family: String,
    #[serde(default)]
    pub version: Option<String>,
}

/// Sound-pack module section: semantic cue names to the module's audio
/// files, other cues, or sounds of an installed XDG sound theme
/// (`docs/spec/13-sounds.md`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundPackSection {
    pub id: String,
    /// Name shown in the sound theme picker; the id when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// XDG sound theme asked for cues this pack has no sound for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherits: Option<String>,
    #[serde(default)]
    pub cues: BTreeMap<String, SoundCue>,
}

/// One cue: a module-relative audio file, or an object with exactly one of
/// `file`, `cue`, `host` and `silent`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum SoundCue {
    File(String),
    Detailed(SoundCueDetail),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SoundCueDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Another cue of the same pack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cue: Option<String>,
    /// `<theme>/<name>` in an installed XDG sound theme.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub silent: bool,
    /// Linear gain from 0 to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gain: Option<f32>,
}

impl SoundPackSection {
    /// Check everything that needs no file access. Whether the audio files
    /// exist and are sounds is checked when the pack is prepared.
    pub fn validate(&self) -> Result<(), String> {
        if self.id.trim().is_empty() || self.id.contains('/') {
            return Err("mesh.sound_pack.id must be a non-empty name without '/'".into());
        }
        if self.cues.is_empty() {
            return Err("mesh.sound_pack.cues must map at least one cue".into());
        }
        for text in [&self.label, &self.inherits].into_iter().flatten() {
            if text.trim().is_empty() {
                return Err("mesh.sound_pack label and inherits must not be empty".into());
            }
        }
        for (name, cue) in &self.cues {
            let refuse = |reason: &str| Err(format!("mesh.sound_pack.cues '{name}' {reason}"));
            if !mesh_core_resources::valid_sound_cue(name) {
                return refuse("must be lowercase words joined by hyphens");
            }
            let detail = match cue {
                SoundCue::File(file) => &SoundCueDetail {
                    file: Some(file.clone()),
                    ..Default::default()
                },
                SoundCue::Detailed(detail) => detail,
            };
            let targets = [
                detail.file.is_some(),
                detail.cue.is_some(),
                detail.host.is_some(),
                detail.silent,
            ];
            if targets.into_iter().filter(|set| *set).count() != 1 {
                return refuse("needs exactly one of file, cue, host and silent");
            }
            if let Some(file) = &detail.file {
                let path = std::path::Path::new(file);
                let contained = !file.is_empty()
                    && path
                        .components()
                        .all(|part| matches!(part, std::path::Component::Normal(_)));
                if !contained {
                    return refuse("must name a file inside the module");
                }
                let known = path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| matches!(extension, "oga" | "ogg" | "flac" | "wav"));
                if !known {
                    return refuse("must name an .oga, .ogg, .flac or .wav file");
                }
            }
            if let Some(alias) = &detail.cue
                && (alias == name || !self.cues.contains_key(alias))
            {
                return refuse("aliases a cue this pack does not map");
            }
            if let Some(host) = &detail.host
                && !host.split_once('/').is_some_and(|(theme, sound)| {
                    !theme.is_empty() && mesh_core_resources::valid_sound_cue(sound)
                })
            {
                return refuse("host must be '<theme>/<sound>'");
            }
            if detail
                .gain
                .is_some_and(|gain| !gain.is_finite() || !(0.0..=1.0).contains(&gain))
            {
                return refuse("gain must be between 0 and 1");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IconPackSourceKind {
    #[default]
    Xdg,
    Font,
    File,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct IconMappingTarget {
    pub target: String,
    #[serde(default)]
    pub multicolor: bool,
}

impl From<String> for IconMappingTarget {
    fn from(target: String) -> Self {
        Self {
            target,
            multicolor: false,
        }
    }
}

impl From<&str> for IconMappingTarget {
    fn from(target: &str) -> Self {
        target.to_string().into()
    }
}

impl<'de> Deserialize<'de> for IconMappingTarget {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Shorthand(String),
            Detailed {
                target: String,
                #[serde(default)]
                multicolor: bool,
            },
        }

        match Wire::deserialize(deserializer)? {
            Wire::Shorthand(target) => Ok(target.into()),
            Wire::Detailed { target, multicolor } => Ok(Self { target, multicolor }),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IconPackRequires {
    #[serde(default)]
    pub fonts: Vec<IconPackFontRequirement>,
    #[serde(default)]
    pub themes: Vec<IconPackThemeRequirement>,
}

/// One `requires.fonts` entry: `alias` names the font in mapping targets
/// (`<alias>/<glyph-name>`), `family` is the fontconfig fallback, `file` may
/// point at a bundled font, and `glyph_map` resolves glyph names to codepoints.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IconPackFontRequirement {
    pub alias: String,
    pub family: String,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub glyph_map: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IconPackThemeRequirement {
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct IconPackAxes {
    #[serde(default)]
    pub fill: bool,
    #[serde(default)]
    pub weight: bool,
    #[serde(default)]
    pub grade: bool,
    #[serde(default)]
    pub optical_size: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IconRequirementsSection {
    #[serde(default)]
    pub required: Vec<String>,
    #[serde(default)]
    pub optional: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestSource {
    CanonicalModuleJson,
}

impl std::fmt::Display for ManifestSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CanonicalModuleJson => write!(f, "module.json"),
        }
    }
}

#[cfg(test)]
mod token_validation_tests {
    use super::*;

    #[test]
    fn contract_namespaces_reject_local_extensions() {
        for token in &mesh_core_theme::semantic_token_contract().tokens {
            let name = token.name();
            let namespace = name.split('.').next().unwrap();
            let key = format!("{namespace}.custom-role");
            let error = validate_theme_token_key(&key).unwrap_err();
            assert!(error.contains(&format!("semantic contract group '{namespace}'")));
        }
        for key in ["colors.primary", "local.color.surface", "colorful.accent"] {
            validate_theme_token_key(key).unwrap();
        }
    }

    #[test]
    #[ignore = "release theme contract validation profile"]
    fn theme_validation_profile() {
        let keys: Vec<_> = (0..100).map(|id| format!("local.tint-{id}")).collect();
        for _ in 0..6 {
            let start = std::time::Instant::now();
            for _ in 0..10 {
                for key in &keys {
                    validate_theme_token_key(std::hint::black_box(key)).unwrap();
                }
            }
            eprintln!("validation {}", start.elapsed().as_nanos());
            let start = std::time::Instant::now();
            for _ in 0..100 {
                for pair in mesh_core_theme::semantic_token_defaults() {
                    std::hint::black_box(pair);
                }
            }
            eprintln!("defaults {}", start.elapsed().as_nanos());
        }
    }
}

#[cfg(test)]
mod sound_pack_tests {
    use super::SoundPackSection;
    use serde_json::json;

    fn problem(cues: serde_json::Value) -> Option<String> {
        serde_json::from_value::<SoundPackSection>(json!({ "id": "test", "cues": cues }))
            .map_err(|error| error.to_string())
            .and_then(|section| section.validate())
            .err()
    }

    #[test]
    fn every_kind_of_cue_target_is_accepted() {
        let cues = json!({
            "notification": "sounds/a.oga",
            "notification-low": { "cue": "notification", "gain": 0.5 },
            "device-added": { "host": "freedesktop/device-added" },
            "complete": { "file": "b.wav", "gain": 1 },
            "window-new": { "silent": true },
        });
        assert_eq!(problem(cues), None);
    }

    #[test]
    fn unusable_cues_are_refused() {
        for (cue, reason) in [
            (json!("../a.oga"), "inside the module"),
            (json!("/usr/share/a.oga"), "inside the module"),
            (json!("a.mp3"), ".oga"),
            (json!({}), "exactly one"),
            (json!({ "file": "a.oga", "silent": true }), "exactly one"),
            (json!({ "cue": "bell" }), "aliases"),
            (json!({ "cue": "missing" }), "aliases"),
            (json!({ "host": "freedesktop" }), "<theme>/<sound>"),
            (json!({ "host": "freedesktop/../bell" }), "<theme>/<sound>"),
            (json!({ "file": "a.oga", "gain": 1.5 }), "gain"),
        ] {
            let found = problem(json!({ "bell": cue })).unwrap_or_default();
            assert!(found.contains(reason), "{cue}: {found:?}");
        }
        assert!(problem(json!({ "Bell": "a.oga" })).is_some());
        assert!(problem(json!({})).is_some());
        assert!(problem(json!({ "bell": { "file": "a.oga", "loop": true } })).is_some());
    }
}
