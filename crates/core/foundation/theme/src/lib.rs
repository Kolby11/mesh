//! Token-based theme engine.
//!
//! Themes define design tokens across standard groups — colors, typography,
//! spacing, radius, elevation, borders, motion, shadows — which components
//! inherit from the active theme.
mod contract;
pub mod context;
pub mod css;
pub mod parts;
pub mod transport;
pub use contract::*;
pub use context::{
    ContextCondition, ContextError, ContextSet, ContextSetId, ContextVocabulary, ContextWrites,
    ContextWritesId,
};

use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, RwLock};

const LEGACY_DEFAULT_SHELL_ANIMATION_PREFIX: &str = "animation.default.";
pub const DEFAULT_MAX_THEME_SOURCE_BYTES: usize = css::MAX_STYLESHEET_BYTES;
static NEXT_THEME_REVISION: AtomicU64 = AtomicU64::new(1);

fn next_theme_revision() -> u64 {
    NEXT_THEME_REVISION.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ComponentDefaults {
    declarations: Vec<(String, String)>,
}

impl ComponentDefaults {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, property: String, value: String) -> Option<String> {
        let previous = self.remove(&property);
        self.declarations.push((property, value));
        previous
    }

    pub fn get(&self, property: &str) -> Option<&String> {
        self.declarations
            .iter()
            .find_map(|(name, value)| (name == property).then_some(value))
    }

    pub fn contains_key(&self, property: &str) -> bool {
        self.get(property).is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.declarations.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.declarations
            .iter()
            .map(|(property, value)| (property, value))
    }

    fn remove(&mut self, property: &str) -> Option<String> {
        let index = self
            .declarations
            .iter()
            .position(|(name, _)| name == property)?;
        Some(self.declarations.remove(index).1)
    }
}

impl Extend<(String, String)> for ComponentDefaults {
    fn extend<T: IntoIterator<Item = (String, String)>>(&mut self, iter: T) {
        for (property, value) in iter {
            self.insert(property, value);
        }
    }
}

impl FromIterator<(String, String)> for ComponentDefaults {
    fn from_iter<T: IntoIterator<Item = (String, String)>>(iter: T) -> Self {
        let mut defaults = Self::new();
        defaults.extend(iter);
        defaults
    }
}

impl IntoIterator for ComponentDefaults {
    type Item = (String, String);
    type IntoIter = std::vec::IntoIter<(String, String)>;

    fn into_iter(self) -> Self::IntoIter {
        self.declarations.into_iter()
    }
}

pub struct ComponentDefaultsIter<'a> {
    iter: std::slice::Iter<'a, (String, String)>,
}

impl<'a> Iterator for ComponentDefaultsIter<'a> {
    type Item = (&'a String, &'a String);

    fn next(&mut self) -> Option<Self::Item> {
        self.iter.next().map(|(property, value)| (property, value))
    }
}

impl<'a> IntoIterator for &'a ComponentDefaults {
    type Item = (&'a String, &'a String);
    type IntoIter = ComponentDefaultsIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        ComponentDefaultsIter {
            iter: self.declarations.iter(),
        }
    }
}

impl Serialize for ComponentDefaults {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.declarations.len()))?;
        for (property, value) in &self.declarations {
            map.serialize_entry(property, value)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for ComponentDefaults {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ComponentDefaultsVisitor;

        impl<'de> Visitor<'de> for ComponentDefaultsVisitor {
            type Value = ComponentDefaults;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map of CSS properties to values")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut defaults = ComponentDefaults::new();
                while let Some((property, value)) = map.next_entry::<String, String>()? {
                    defaults.insert(property, value);
                }
                Ok(defaults)
            }
        }

        deserializer.deserialize_map(ComponentDefaultsVisitor)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TokenValue {
    String(String),
    Number(f64),
    Bool(bool),
}

impl std::fmt::Display for TokenValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::String(s) => write!(f, "{s}"),
            Self::Number(n) => write!(f, "{n}"),
            Self::Bool(b) => write!(f, "{b}"),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ThemeDefaults {
    #[serde(default)]
    pub components: HashMap<String, ComponentDefaults>,
}

/// Theme keyframe recipes use the shared stop representation with ordered raw
/// declarations and unresolved timing functions. Consumers lower these after
/// theme token substitution.
pub type ThemeKeyframeStop = css::KeyframeStop<ComponentDefaults, String>;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ThemeModule {
    #[serde(default)]
    pub tokens: HashMap<String, TokenValue>,
    #[serde(default)]
    pub defaults: ThemeDefaults,
    #[serde(default)]
    pub rules: Vec<ThemeStyleRule>,
    #[serde(default)]
    pub context_layers: Vec<ContextTokenLayer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeStyleRule {
    pub selector: css::Selector,
    pub declarations: ComponentDefaults,
}

/// The layer which supplied an effective theme value.
///
/// Provenance is kept on the composed snapshot rather than inferred from the
/// winning value. This makes diagnostics and tooling able to explain why a
/// value won, even when two layers happen to contain the same value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeProvenance {
    BaseRecovery,
    ThemePack {
        id: String,
        mode: String,
    },
    /// A contract role the selected pack omitted, filled from its platform
    /// default.
    ContractDefault,
    ModuleContribution {
        module_id: String,
    },
    UserOverride,
    AccessibilityOverride,
    /// A theme `@context` token layer whose condition the surface-root
    /// context set satisfies.
    ContextLayer {
        condition: String,
    },
}

/// Token declarations a theme makes under `@context (…) { :root { … } }`.
/// They replace the theme's own values wherever the context set satisfies
/// the condition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextTokenLayer {
    pub condition: ContextCondition,
    /// `(custom property as written, token name, value)`, in source order.
    pub tokens: Vec<(String, String, TokenValue)>,
}

/// Rendering metadata selected together with a theme mode.
///
/// These values are explicit inputs to the rendered snapshot. Consumers must
/// not infer color scheme or contrast from a theme identifier or display name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeMetadata {
    pub mode: String,
    pub color_scheme: String,
    pub contrast: String,
}

impl Default for ThemeMetadata {
    fn default() -> Self {
        Self {
            mode: "default".into(),
            color_scheme: "unknown".into(),
            contrast: "normal".into(),
        }
    }
}

impl ThemeMetadata {
    pub fn new(
        mode: impl Into<String>,
        color_scheme: impl Into<String>,
        contrast: impl Into<String>,
    ) -> Self {
        Self {
            mode: normalize_metadata_value(mode.into(), "default"),
            color_scheme: normalize_metadata_value(color_scheme.into(), "unknown"),
            contrast: normalize_metadata_value(contrast.into(), "normal"),
        }
    }
}

/// Policy used to choose a declared theme mode before the normal theme
/// prepare/commit transaction. The policy is configuration, not a second
/// rendering path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ThemeModePolicy {
    Manual,
    FollowSystem,
    Scheduled { entries: Vec<ThemeModeSchedule> },
}

impl Default for ThemeModePolicy {
    fn default() -> Self {
        Self::Manual
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeModeSchedule {
    /// Local wall-clock time in `HH:MM` form at which this mode starts.
    pub at: String,
    pub mode: String,
}

/// A schedule clock error reported by the shared configuration and theme
/// validation boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeScheduleValidationError {
    InvalidTime {
        index: usize,
        value: String,
        reason: String,
    },
    DuplicateTime {
        index: usize,
        previous_index: usize,
        minute: u16,
    },
}

impl ThemeScheduleValidationError {
    /// Index of the schedule entry that makes the schedule invalid.
    pub fn entry_index(&self) -> usize {
        match self {
            Self::InvalidTime { index, .. } | Self::DuplicateTime { index, .. } => *index,
        }
    }
}

impl fmt::Display for ThemeScheduleValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTime { value, reason, .. } => {
                write!(formatter, "theme schedule time '{value}' {reason}")
            }
            Self::DuplicateTime { minute, .. } => write!(
                formatter,
                "theme schedule contains duplicate time {:02}:{:02}",
                minute / 60,
                minute % 60
            ),
        }
    }
}

/// Parse and validate all local wall-clock times in a theme schedule.
///
/// The returned minutes retain the input order so callers can associate them
/// with their original entries. Duplicate detection is performed after
/// parsing, independent of the order in which entries were declared.
pub fn validate_theme_schedule_times(
    entries: &[ThemeModeSchedule],
) -> Result<Vec<u16>, ThemeScheduleValidationError> {
    let mut minutes = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let minute = parse_clock_minute(&entry.at).map_err(|reason| {
            ThemeScheduleValidationError::InvalidTime {
                index,
                value: entry.at.clone(),
                reason,
            }
        })?;
        minutes.push(minute);
    }

    let mut ordered = minutes
        .iter()
        .copied()
        .enumerate()
        .map(|(index, minute)| (minute, index))
        .collect::<Vec<_>>();
    ordered.sort_by_key(|(minute, _)| *minute);
    for pair in ordered.windows(2) {
        if pair[0].0 == pair[1].0 {
            return Err(ThemeScheduleValidationError::DuplicateTime {
                index: pair[1].1,
                previous_index: pair[0].1,
                minute: pair[0].0,
            });
        }
    }

    Ok(minutes)
}

impl ThemeModePolicy {
    /// Resolve one declared mode from the policy inputs. Keeping this pure
    /// makes manual settings, system changes, and schedule ticks share the
    /// same candidate preparation path in the shell.
    pub fn select_mode(
        &self,
        modes: &BTreeMap<String, ThemeModeDescriptor>,
        default_mode: &str,
        explicit_mode: Option<&str>,
        system_color_scheme: Option<&str>,
        local_minute: u16,
    ) -> Result<String, String> {
        if !modes.contains_key(default_mode) {
            return Err(format!(
                "theme policy default mode '{default_mode}' is not declared"
            ));
        }

        match self {
            // The explicit mode is one preference shared by every theme, so a
            // theme without it resolves the mode of the same colour scheme,
            // then its default, instead of becoming unusable.
            Self::Manual => {
                let Some(mode) = explicit_mode.map(str::trim).filter(|mode| !mode.is_empty())
                else {
                    return Ok(default_mode.to_string());
                };
                if modes.contains_key(mode) {
                    return Ok(mode.to_string());
                }
                Ok(modes
                    .iter()
                    .find(|(_, descriptor)| {
                        descriptor.metadata.color_scheme.eq_ignore_ascii_case(mode)
                    })
                    .map(|(mode, _)| mode.clone())
                    .unwrap_or_else(|| default_mode.to_string()))
            }
            Self::FollowSystem => {
                let Some(system_color_scheme) = system_color_scheme
                    .map(str::trim)
                    .filter(|scheme| !scheme.is_empty())
                else {
                    return Ok(default_mode.to_string());
                };
                Ok(modes
                    .iter()
                    .find(|(_, descriptor)| {
                        descriptor
                            .metadata
                            .color_scheme
                            .eq_ignore_ascii_case(system_color_scheme)
                    })
                    .map(|(mode, _)| mode.clone())
                    .unwrap_or_else(|| default_mode.to_string()))
            }
            Self::Scheduled { entries } => {
                if entries.is_empty() {
                    return Err("theme schedule must contain at least one entry".into());
                }
                let minutes =
                    validate_theme_schedule_times(entries).map_err(|error| error.to_string())?;
                let mut parsed = entries
                    .iter()
                    .zip(minutes)
                    .map(|entry| {
                        let (entry, minute) = entry;
                        if !modes.contains_key(&entry.mode) {
                            return Err(format!(
                                "theme schedule mode '{}' is not declared",
                                entry.mode
                            ));
                        }
                        Ok((minute, entry))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                parsed.sort_by_key(|(minute, _)| *minute);
                let Some((_, selected)) = parsed
                    .iter()
                    .rev()
                    .find(|(minute, _)| *minute <= local_minute % (24 * 60))
                    .or_else(|| parsed.last())
                else {
                    return Ok(default_mode.to_string());
                };
                Ok(selected.mode.clone())
            }
        }
    }
}

fn parse_clock_minute(value: &str) -> Result<u16, String> {
    let (hour, minute) = value
        .trim()
        .split_once(':')
        .ok_or_else(|| "must use HH:MM".to_string())?;
    let hour = hour
        .parse::<u16>()
        .map_err(|_| "has an invalid hour".to_string())?;
    let minute = minute
        .parse::<u16>()
        .map_err(|_| "has an invalid minute".to_string())?;
    if hour >= 24 || minute >= 60 {
        return Err("is outside 24-hour time".into());
    }
    Ok(hour * 60 + minute)
}

/// Current local wall-clock minute for schedule policy evaluation.
#[cfg(unix)]
pub fn local_minutes_since_midnight() -> u16 {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut local = unsafe { std::mem::zeroed::<libc::tm>() };
    let result = unsafe { libc::localtime_r(&now, &mut local) };
    if result.is_null() {
        return 0;
    }
    (local.tm_hour.clamp(0, 23) as u16) * 60 + local.tm_min.clamp(0, 59) as u16
}

#[cfg(not(unix))]
pub fn local_minutes_since_midnight() -> u16 {
    0
}

/// Immutable, serializable description of the exact theme state used by the
/// renderer. The shell publishes this value as the authoritative `mesh.theme`
/// state and as the payload of revisioned theme-change events.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThemeSnapshot {
    pub id: String,
    pub name: String,
    pub mode: String,
    pub color_scheme: String,
    pub contrast: String,
    pub revision: u64,
    pub tokens: HashMap<String, TokenValue>,
    pub provenance: BTreeMap<String, ThemeProvenance>,
}

impl ThemeSnapshot {
    /// Return token identities whose effective value or winning layer differs
    /// from `previous` in deterministic order.
    pub fn changed_token_names(&self, previous: &ThemeSnapshot) -> Vec<String> {
        let names = self
            .tokens
            .keys()
            .chain(previous.tokens.keys())
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        names
            .into_iter()
            .filter(|name| {
                self.tokens.get(name) != previous.tokens.get(name)
                    || self.provenance.get(name) != previous.provenance.get(name)
            })
            .collect()
    }
}

fn normalize_metadata_value(value: String, fallback: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        fallback.into()
    } else {
        value.into()
    }
}

#[derive(Debug, Clone)]
pub struct ThemeModuleLayer {
    pub module_id: String,
    pub module: ThemeModule,
    /// Modules whose declared tokens this module reads as a shared family.
    /// Their effective values, including theme tuning, become visible inside
    /// this module's subtree unless it declares the same name itself.
    pub families: Vec<String>,
}

/// A source selected by an installed theme contribution.
///
/// The handle deliberately stores the owning module root separately from the
/// manifest-relative path. Callers must obtain it from the graph catalog;
/// free-form theme IDs never become filesystem paths. Opening the handle
/// safely against symlink and race attacks is a separate I/O boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeSourceHandle {
    source: mesh_core_files::ContainedFile,
}

impl ThemeSourceHandle {
    pub fn new(
        module_root: impl Into<PathBuf>,
        relative_path: impl AsRef<Path>,
    ) -> Result<Self, String> {
        mesh_core_files::ContainedFile::new(module_root, relative_path)
            .map(|source| Self { source })
            .map_err(|error| error.to_string())
    }

    pub fn module_root(&self) -> &Path {
        self.source.module_root()
    }

    pub fn relative_path(&self) -> &Path {
        self.source.relative_path()
    }

    /// Return the lexical candidate path for the later contained-open step.
    pub fn candidate_path(&self) -> PathBuf {
        self.source.candidate_path()
    }

    /// Return a stable content fingerprint for change detection without
    /// turning the source handle into a caller-controlled filesystem path.
    pub fn fingerprint(&self) -> Result<u64, ThemeSourceError> {
        Ok(fingerprint_bytes(
            self.read_utf8_bounded(DEFAULT_MAX_THEME_SOURCE_BYTES)?
                .as_bytes(),
        ))
    }
    pub fn read_utf8_bounded(&self, max_bytes: usize) -> Result<String, ThemeSourceError> {
        self.source.read_utf8_bounded(max_bytes).map_err(Into::into)
    }
}

/// Stable non-cryptographic fingerprint for watcher/change-detection use.
/// Module provenance and safe source opening provide the trust boundary; this
/// value only avoids treating an unchanged mtime as an unchanged source.
pub fn fingerprint_bytes(bytes: &[u8]) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;
    bytes.iter().fold(FNV_OFFSET, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(FNV_PRIME)
    })
}

#[derive(Debug, thiserror::Error)]
pub enum ThemeSourceError {
    #[error("I/O error opening theme source {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("theme source is not a regular file: {path}")]
    NotRegularFile { path: PathBuf },
    #[error("theme source exceeds {max_bytes} bytes: {path}")]
    TooLarge { path: PathBuf, max_bytes: usize },
    #[error("theme source is not valid UTF-8: {path}")]
    InvalidUtf8 { path: PathBuf },
    #[error("theme source path is unsafe: {path}")]
    UnsafePath { path: PathBuf },
    #[error("safe theme source opening is unavailable on this platform: {path}")]
    UnsupportedPlatform { path: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeModeDescriptor {
    pub name: String,
    pub source: ThemeSourceHandle,
    pub metadata: ThemeMetadata,
}

/// Resources a theme pack is designed around, in preference order. Each list
/// names exact host resources (fontconfig families, XDG icon-theme ids or icon
/// pack ids, sound-pack module ids or XDG sound-theme ids); selecting the theme
/// adopts the first one installed. Packs that
/// recommend nothing leave the user's font and icon choices untouched.
///
/// `composition` names the composition module the theme is designed for. It is
/// advisory: selecting the theme never switches profile, and surfaces use it
/// to offer the switch or to show controls only the composition supports.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ThemeRecommendations {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fonts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub icons: Vec<String>,
    /// Followed while the theme is active and the user picked no sound theme;
    /// unlike fonts and icons, selecting the theme writes no setting.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composition: Option<String>,
    /// Whether the compositor's glass plugin should draw behind MESH layer
    /// surfaces under this theme. `None` leaves the compositor as configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compositor_glass: Option<bool>,
}

impl ThemeRecommendations {
    pub fn is_empty(&self) -> bool {
        self.fonts.is_empty()
            && self.icons.is_empty()
            && self.sounds.is_empty()
            && self.composition.is_none()
            && self.compositor_glass.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemePackDescriptor {
    /// Canonical graph-scoped identity (`owner-module:local-id`).
    pub id: String,
    pub owner_module: String,
    pub local_id: String,
    pub label: Option<String>,
    pub modes: BTreeMap<String, ThemeModeDescriptor>,
    pub default_mode: String,
    pub recommends: ThemeRecommendations,
    /// Scoped identity of the theme this one extends. Its values load first
    /// and this pack's own CSS overrides them.
    pub extends: Option<String>,
    /// Context keys this design language writes at every surface root.
    pub context: ContextWrites,
}

impl ThemePackDescriptor {
    pub fn new(
        id: impl Into<String>,
        owner_module: impl Into<String>,
        local_id: impl Into<String>,
        label: Option<String>,
        module_root: impl Into<PathBuf>,
        modes: impl IntoIterator<Item = (String, String)>,
        default_mode: Option<String>,
    ) -> Result<Self, String> {
        let id = id.into();
        let owner_module = owner_module.into();
        let local_id = local_id.into();
        if id.trim().is_empty() || owner_module.trim().is_empty() || local_id.trim().is_empty() {
            return Err("theme descriptor identity and owner cannot be empty".into());
        }

        let module_root = module_root.into();
        let mut descriptors = BTreeMap::new();
        for (name, path) in modes {
            if name.trim().is_empty() {
                return Err(format!("theme {id} contains an empty mode name"));
            }
            if descriptors.contains_key(&name) {
                return Err(format!("theme {id} contains duplicate mode {name}"));
            }
            let source = ThemeSourceHandle::new(&module_root, path)?;
            descriptors.insert(
                name.clone(),
                ThemeModeDescriptor {
                    name,
                    source,
                    metadata: ThemeMetadata::default(),
                },
            );
        }
        if descriptors.is_empty() {
            return Err(format!("theme {id} must declare at least one mode"));
        }
        let default_mode = default_mode
            .or_else(|| descriptors.keys().next().cloned())
            .ok_or_else(|| format!("theme {id} has no default mode"))?;
        if !descriptors.contains_key(&default_mode) {
            return Err(format!(
                "theme {id} default mode {default_mode} is not declared"
            ));
        }

        Ok(Self {
            id,
            owner_module,
            local_id,
            label,
            modes: descriptors,
            default_mode,
            recommends: ThemeRecommendations::default(),
            extends: None,
            context: ContextWrites::default(),
        })
    }

    /// Attach the manifest's `context` object. Entries that name an unknown
    /// key or value are left out; the graph reports them.
    pub fn with_context(mut self, context: Option<&serde_json::Value>) -> Self {
        if let Some(context) = context {
            self.context = ContextWrites::from_json(context).0;
        }
        self
    }

    /// Name the scoped theme this pack extends (`owner-module:local-id`).
    pub fn with_extends(mut self, extends: Option<String>) -> Result<Self, String> {
        if let Some(parent) = &extends {
            if parse_scoped_theme_id(parent).is_none() {
                return Err(format!(
                    "theme {} extends '{parent}', which is not a scoped theme id (<module>:<theme>)",
                    self.id
                ));
            }
            if parent == &self.id {
                return Err(format!("theme {} cannot extend itself", self.id));
            }
        }
        self.extends = extends;
        Ok(self)
    }

    /// The mode of this pack that a derived pack's `mode` composes over: the
    /// same-named mode when declared, otherwise this pack's default mode.
    pub fn inherited_mode(&self, mode: &str) -> &ThemeModeDescriptor {
        self.modes
            .get(mode)
            .unwrap_or_else(|| &self.modes[&self.default_mode])
    }

    /// Attach the pack's preferred fonts and icon themes. Blank entries are
    /// rejected so a typo cannot silently fall through to the next candidate.
    pub fn with_recommendations(
        mut self,
        recommends: ThemeRecommendations,
    ) -> Result<Self, String> {
        for (kind, entries) in [
            ("font", &recommends.fonts),
            ("icon", &recommends.icons),
            ("sound", &recommends.sounds),
        ] {
            if entries.iter().any(|entry| entry.trim().is_empty()) {
                return Err(format!(
                    "theme {} recommends an empty {kind} resource",
                    self.id
                ));
            }
        }
        if recommends
            .composition
            .as_deref()
            .is_some_and(|composition| composition.trim().is_empty())
        {
            return Err(format!("theme {} recommends an empty composition", self.id));
        }
        self.recommends = recommends;
        Ok(self)
    }

    /// Attach explicit color-scheme and contrast metadata to declared modes.
    /// Unknown mode names are rejected so metadata cannot silently describe a
    /// different source than the one selected by the graph.
    pub fn with_mode_metadata(
        mut self,
        metadata: impl IntoIterator<Item = (String, ThemeMetadata)>,
    ) -> Result<Self, String> {
        for (mode, mut value) in metadata {
            let Some(descriptor) = self.modes.get_mut(&mode) else {
                return Err(format!(
                    "theme {} metadata names undeclared mode {mode}",
                    self.id
                ));
            };
            if value.color_scheme.trim().is_empty() {
                return Err(format!(
                    "theme {} mode {mode} has an empty color scheme",
                    self.id
                ));
            }
            if value.contrast.trim().is_empty() {
                return Err(format!(
                    "theme {} mode {mode} has an empty contrast",
                    self.id
                ));
            }
            value.mode = mode.clone();
            descriptor.metadata = value;
        }
        for (mode, descriptor) in &mut self.modes {
            if descriptor.metadata.mode == "default" {
                descriptor.metadata.mode = mode.clone();
            }
        }
        Ok(self)
    }

    pub fn mode(&self, name: &str) -> Option<&ThemeModeDescriptor> {
        self.modes.get(name)
    }

    pub fn default_source(&self) -> &ThemeSourceHandle {
        &self.modes[&self.default_mode].source
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThemeCatalog {
    descriptors: BTreeMap<String, ThemePackDescriptor>,
}

impl ThemeCatalog {
    pub fn from_descriptors(
        descriptors: impl IntoIterator<Item = ThemePackDescriptor>,
    ) -> Result<Self, String> {
        let mut catalog = Self::default();
        for descriptor in descriptors {
            if catalog
                .descriptors
                .insert(descriptor.id.clone(), descriptor)
                .is_some()
            {
                return Err("theme catalog contains duplicate scoped identity".into());
            }
        }
        Ok(catalog)
    }

    /// Resolve a theme by its scoped identity (`owner-module:local-id`), or by
    /// a bare local id when exactly one pack claims it, or by a module id
    /// (a profile's `resources.theme`) when that module contributes exactly
    /// one theme. Settings and
    /// hand-written configuration name themes the readable way (`nord`), while
    /// the scoped identity stays authoritative and is what a selection writes
    /// back. An ambiguous local id resolves to nothing rather than guessing an
    /// owner.
    pub fn get(&self, id: &str) -> Option<&ThemePackDescriptor> {
        if let Some(descriptor) = self.descriptors.get(id) {
            return Some(descriptor);
        }

        let unique = |claims: fn(&ThemePackDescriptor, &str) -> bool| {
            let mut matches = self
                .descriptors
                .values()
                .filter(|descriptor| claims(descriptor, id));
            let first = matches.next()?;
            matches.next().is_none().then_some(first)
        };
        unique(|descriptor, id| descriptor.local_id == id)
            .or_else(|| unique(|descriptor, id| descriptor.owner_module == id))
    }

    pub fn iter(&self) -> impl Iterator<Item = &ThemePackDescriptor> {
        self.descriptors.values()
    }

    /// The `extends` chain of a theme, base first and ending with the theme
    /// itself. A missing base or a cycle ends the chain where it breaks; the
    /// graph reports both as diagnostics.
    pub fn lineage(&self, id: &str) -> Vec<&ThemePackDescriptor> {
        let mut chain = Vec::new();
        let mut next = self.descriptors.get(id);
        while let Some(descriptor) = next {
            if chain
                .iter()
                .any(|seen: &&ThemePackDescriptor| seen.id == descriptor.id)
            {
                break;
            }
            chain.push(descriptor);
            next = descriptor
                .extends
                .as_deref()
                .and_then(|parent| self.descriptors.get(parent));
        }
        chain.reverse();
        chain
    }

    /// Fingerprint of every source [`Self::load_pack`] reads for this mode.
    /// A theme that extends nothing keeps its own source fingerprint.
    pub fn pack_fingerprint(&self, id: &str, mode: &str) -> Result<u64, ThemeError> {
        let lineage = self.lineage(id);
        let mut combined = Vec::with_capacity(lineage.len() * 8);
        for descriptor in &lineage {
            let source = &descriptor.inherited_mode(mode).source;
            let fingerprint = source.fingerprint().map_err(|error| ThemeError::Source {
                path: source.candidate_path(),
                message: error.to_string(),
            })?;
            if lineage.len() == 1 {
                return Ok(fingerprint);
            }
            combined.extend_from_slice(&fingerprint.to_le_bytes());
        }
        if combined.is_empty() {
            return Err(ThemeError::NotFound(id.to_string()));
        }
        Ok(fingerprint_bytes(&combined))
    }

    /// Load one mode of a theme with every theme it extends composed under
    /// it. Each base contributes its same-named mode, or its default mode
    /// when it has no such mode.
    pub fn load_pack(&self, id: &str, mode: &str) -> Result<Theme, ThemeError> {
        let lineage = self.lineage(id);
        let Some(selected) = lineage.last() else {
            return Err(ThemeError::NotFound(id.to_string()));
        };
        let selected_mode = selected.mode(mode).ok_or_else(|| {
            ThemeError::Composition(format!("theme '{}' has no mode '{mode}'", selected.id))
        })?;
        let mut layers = Vec::with_capacity(lineage.len());
        for descriptor in &lineage {
            let mode = if descriptor.id == selected.id {
                selected_mode
            } else {
                descriptor.inherited_mode(mode)
            };
            let (path, text) = read_theme_source(&mode.source)?;
            layers.push(PackLayer {
                id: descriptor.id.clone(),
                name: descriptor.label.as_ref().unwrap_or(&descriptor.local_id).clone(),
                mode: mode.name.clone(),
                path,
                text: text.into(),
            });
        }
        PackMemo::load(layers)
    }

    pub fn is_empty(&self) -> bool {
        self.descriptors.is_empty()
    }

    pub fn len(&self) -> usize {
        self.descriptors.len()
    }
}

/// One theme of a pack's `extends` lineage, with everything its parsed form
/// depends on.
#[derive(PartialEq, Eq)]
struct PackLayer {
    id: String,
    name: String,
    mode: String,
    path: PathBuf,
    text: Arc<str>,
}

/// Composed packs by their exact layers. Preparing a graph loads every
/// installed pack, and most graph changes leave every stylesheet as it was.
#[derive(Default)]
struct PackMemo {
    packs: HashMap<(String, String), (Vec<PackLayer>, Theme)>,
    /// Shares the text of a base among the packs that extend it.
    texts: HashMap<PathBuf, Arc<str>>,
}

impl PackMemo {
    /// Far above the installed pack modes, so a full pass never evicts itself.
    const MAX_PACKS: usize = 1024;

    fn load(mut layers: Vec<PackLayer>) -> Result<Theme, ThemeError> {
        static MEMO: LazyLock<std::sync::Mutex<PackMemo>> = LazyLock::new(Default::default);

        let selected = layers.last().expect("lineage contains the selected theme");
        let key = (selected.id.clone(), selected.mode.clone());
        if let Ok(mut memo) = MEMO.lock() {
            for layer in &mut layers {
                match memo.texts.get(&layer.path) {
                    Some(text) if *text == layer.text => layer.text = Arc::clone(text),
                    _ => {
                        memo.texts.insert(layer.path.clone(), Arc::clone(&layer.text));
                    }
                }
            }
            if let Some((loaded, theme)) = memo.packs.get(&key)
                && *loaded == layers
            {
                return Ok(theme.clone());
            }
        }
        let theme = compose_pack(&layers)?;
        if let Ok(mut memo) = MEMO.lock() {
            if memo.packs.len() >= Self::MAX_PACKS {
                *memo = Self::default();
            }
            memo.packs.insert(key, (layers, theme.clone()));
        }
        Ok(theme)
    }
}

fn compose_pack(layers: &[PackLayer]) -> Result<Theme, ThemeError> {
    let mut pack: Option<Theme> = None;
    for PackLayer { id, name, mode, path, text } in layers {
        let layer = parse_theme_source(path, id, name, text)?;
        pack = Some(match pack {
            None if layers.len() == 1 => layer,
            None => layer.with_pack_provenance(id, mode),
            Some(base) => base.inherit(layer, id, mode),
        });
    }
    Ok(pack.expect("lineage contains the selected theme"))
}

/// Surfaces retain a theme snapshot for subsequent input and restyle passes.
/// Editing one collection must preserve every previously captured snapshot.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
struct Shared<T>(Arc<T>);

impl<T> std::ops::Deref for Shared<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> std::ops::DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Theme {
    pub id: String,
    pub name: String,
    #[serde(default)]
    tokens: Shared<HashMap<String, TokenValue>>,
    #[serde(default)]
    defaults: Shared<ThemeDefaults>,
    #[serde(default)]
    pub keyframes: HashMap<String, Vec<ThemeKeyframeStop>>,
    #[serde(default)]
    metadata: ThemeMetadata,
    #[serde(default)]
    modules: Shared<HashMap<String, ThemeModule>>,
    #[serde(default)]
    rules: Shared<Vec<ThemeStyleRule>>,
    #[serde(default)]
    context_layers: Shared<Vec<ContextTokenLayer>>,
    /// What the language, the user and the composition write into every
    /// surface root's context set.
    #[serde(skip)]
    root_context: ContextWritesId,
    /// The token map before any context layer was folded into it.
    #[serde(skip)]
    unfolded_tokens: Option<Shared<HashMap<String, TokenValue>>>,
    /// Per-module token maps before any module context layer was folded into them.
    #[serde(skip)]
    unfolded_module_tokens: Option<Shared<HashMap<String, HashMap<String, TokenValue>>>>,
    #[serde(skip)]
    user_stylesheet: Shared<Vec<parts::PartRule>>,
    /// Effective-value provenance for a composed snapshot. It is deliberately
    /// not serialized because it describes the current graph/settings inputs,
    /// not portable theme-file content.
    #[serde(skip, default)]
    provenance: Shared<BTreeMap<String, ThemeProvenance>>,
    /// User token overrides that could not be applied. A bad override is
    /// skipped and reported here; it never fails composition.
    #[serde(skip, default)]
    user_override_diagnostics: Vec<String>,
    /// Monotonic identity for the style-bearing data, retained across clones
    /// so consumers can share derived style caches. Every mutable accessor
    /// advances it, so an in-place edit cannot reuse stale lowered values.
    #[serde(skip, default = "next_theme_revision")]
    revision: u64,
    #[serde(skip, default = "default_ui_scale")]
    ui_scale: f32,
    #[serde(skip, default = "default_ui_scale")]
    text_scale: f32,
    // Only existing reference-bearing tokens are retained. Snapshot clones
    // share resolutions; mutation detaches the cache before exposing data.
    #[serde(skip)]
    resolved_tokens: Arc<RwLock<HashMap<String, Result<TokenValue, ThemeTokenError>>>>,
}

/// A non-owning handle to one style revision and all its snapshot clones.
pub struct ThemeRevisionLifetime(
    std::sync::Weak<RwLock<HashMap<String, Result<TokenValue, ThemeTokenError>>>>,
);

impl ThemeRevisionLifetime {
    /// Returns false once no theme can request this revision again.
    pub fn is_live(&self) -> bool {
        self.0.strong_count() != 0
    }
}

fn default_ui_scale() -> f32 {
    1.0
}

impl Theme {
    /// Effective text scale independent of shell geometry.
    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }

    /// Set the text scale and invalidate derived styles.
    pub fn set_text_scale(&mut self, scale: f32) {
        let scale = if scale.is_finite() {
            scale.clamp(0.5, 3.0)
        } else {
            1.0
        };
        if self.text_scale != scale {
            self.text_scale = scale;
            self.invalidate_style_snapshot();
        }
    }

    /// Effective shell-wide layout scale, independent of compositor output scale.
    pub fn ui_scale(&self) -> f32 {
        self.ui_scale
    }

    /// Set the effective layout scale and invalidate derived styles.
    pub fn set_ui_scale(&mut self, scale: f32) {
        let scale = if scale.is_finite() {
            scale.clamp(0.5, 3.0)
        } else {
            1.0
        };
        if self.ui_scale != scale {
            self.ui_scale = scale;
            self.invalidate_style_snapshot();
        }
    }

    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            tokens: Shared::default(),
            defaults: Shared::default(),
            keyframes: HashMap::new(),
            metadata: ThemeMetadata::default(),
            modules: Shared::default(),
            rules: Shared::default(),
            context_layers: Shared::default(),
            root_context: ContextWritesId::NONE,
            unfolded_tokens: None,
            unfolded_module_tokens: None,
            user_stylesheet: Shared::default(),
            provenance: Shared::default(),
            user_override_diagnostics: Vec::new(),
            revision: next_theme_revision(),
            ui_scale: 1.0,
            text_scale: 1.0,
            resolved_tokens: Arc::default(),
        }
    }

    fn invalidate_style_snapshot(&mut self) {
        self.revision = next_theme_revision();
        self.resolved_tokens = Arc::default();
    }

    /// The context keys every surface root starts from.
    pub fn root_context(&self) -> ContextWritesId {
        self.root_context
    }

    /// The set a surface root has before it adds its own edge.
    pub fn root_context_set(&self) -> ContextSetId {
        ContextSetId::DEFAULT.derive(self.root_context)
    }

    pub fn context_layers(&self) -> &[ContextTokenLayer] {
        &self.context_layers
    }

    /// Whether this theme declares any `@context` token layers globally or in any module.
    pub fn has_context_layers(&self) -> bool {
        !self.context_layers.is_empty()
            || self
                .modules
                .values()
                .any(|module| !module.context_layers.is_empty())
    }

    /// Whether this theme declares any `@context` token layers affecting `module_scope`.
    pub fn has_context_layers_for_module(&self, module_scope: Option<&str>) -> bool {
        !self.context_layers.is_empty()
            || module_scope
                .and_then(|id| self.modules.get(id))
                .is_some_and(|module| !module.context_layers.is_empty())
    }

    /// Set what the language, the user and the composition write at every
    /// surface root, and fold the token layers that set satisfies into the
    /// token map. User and accessibility overrides keep their values.
    pub fn set_root_context(&mut self, writes: &ContextWrites) {
        let writes = writes.intern();
        if writes == self.root_context
            && (!self.has_context_layers() || self.unfolded_tokens.is_some())
        {
            return;
        }
        self.root_context = writes;
        self.fold_context_layers();
    }

    fn fold_context_layers(&mut self) {
        if !self.has_context_layers() {
            self.invalidate_style_snapshot();
            return;
        }
        let unfolded = self
            .unfolded_tokens
            .get_or_insert_with(|| self.tokens.clone())
            .clone();
        let unfolded_modules = self
            .unfolded_module_tokens
            .get_or_insert_with(|| {
                Shared(Arc::new(
                    self.modules
                        .iter()
                        .filter(|(_, module)| !module.context_layers.is_empty())
                        .map(|(module_id, module)| (module_id.clone(), module.tokens.clone()))
                        .collect(),
                ))
            })
            .clone();
        let set = self.root_context_set();
        let layers = self.context_layers.clone();
        for (_, token, _) in layers.iter().flat_map(|layer| &layer.tokens) {
            if self.context_layer_may_set(token) {
                match unfolded.get(token) {
                    Some(value) => self.tokens.insert(token.clone(), value.clone()),
                    None => self.tokens.remove(token),
                };
            }
        }
        for layer in layers.iter().filter(|layer| layer.condition.matches(set)) {
            for (_, token, value) in &layer.tokens {
                if self.context_layer_may_set(token) {
                    self.tokens.insert(token.clone(), value.clone());
                    self.provenance.insert(
                        token.clone(),
                        ThemeProvenance::ContextLayer {
                            condition: layer.condition.to_string(),
                        },
                    );
                }
            }
        }

        let module_ids_with_layers: Vec<String> = self
            .modules
            .iter()
            .filter(|(_, module)| !module.context_layers.is_empty())
            .map(|(module_id, _)| module_id.clone())
            .collect();
        let has_module_layers = !module_ids_with_layers.is_empty();
        for module_id in module_ids_with_layers {
            let module_layers = self
                .modules
                .get(&module_id)
                .map(|module| module.context_layers.clone())
                .unwrap_or_default();
            let base_tokens = unfolded_modules.get(&module_id);
            let mut resets = Vec::new();
            for (_, token, _) in module_layers.iter().flat_map(|layer| &layer.tokens) {
                let qualified = format!("{module_id}.{token}");
                if self.context_layer_may_set(&qualified) {
                    resets.push((
                        token.clone(),
                        base_tokens.and_then(|tokens| tokens.get(token)).cloned(),
                    ));
                }
            }
            let mut updates = Vec::new();
            for layer in module_layers
                .iter()
                .filter(|layer| layer.condition.matches(set))
            {
                let condition = layer.condition.to_string();
                for (_, token, value) in &layer.tokens {
                    let qualified = format!("{module_id}.{token}");
                    if self.context_layer_may_set(&qualified) {
                        updates.push((token.clone(), qualified, value.clone(), condition.clone()));
                    }
                }
            }
            if let Some(module) = self.modules.get_mut(&module_id) {
                for (token, original) in resets {
                    match original {
                        Some(value) => module.tokens.insert(token, value),
                        None => module.tokens.remove(&token),
                    };
                }
                for (token, _, value, _) in &updates {
                    module.tokens.insert(token.clone(), value.clone());
                }
            }
            for (_, qualified, _, condition) in updates {
                self.provenance
                    .insert(qualified, ThemeProvenance::ContextLayer { condition });
            }
        }
        if has_module_layers {
            let modules = self.modules.clone();
            flatten_module_tokens_into(&mut self.tokens, &modules);
        }
        self.invalidate_style_snapshot();
    }

    fn context_layer_may_set(&self, token: &str) -> bool {
        !matches!(
            self.provenance.get(token),
            Some(ThemeProvenance::UserOverride | ThemeProvenance::AccessibilityOverride)
        )
    }

    /// Custom properties a node with the context set `set` must define so
    /// that token layers apply to it and its descendants: every layered token
    /// whose value under `set` differs from the folded token map. Empty for
    /// the surface-root set and for themes without layers.
    pub fn context_token_overrides(&self, set: ContextSetId) -> Vec<(String, String)> {
        self.context_token_overrides_for_module(set, None)
    }

    /// Like [`Self::context_token_overrides`], also incorporating `@context`
    /// token layers declared inside `@module` for `module_scope`.
    pub fn context_token_overrides_for_module(
        &self,
        set: ContextSetId,
        module_scope: Option<&str>,
    ) -> Vec<(String, String)> {
        let Some(unfolded) = &self.unfolded_tokens else {
            return Vec::new();
        };
        let module = module_scope.and_then(|id| self.modules.get(id));
        let module_unfolded = module_scope
            .and_then(|id| self.unfolded_module_tokens.as_ref()?.get(id));

        let mut global_values: Vec<(&str, &str, Option<&TokenValue>)> = Vec::new();
        for layer in self.context_layers.iter() {
            let matches = layer.condition.matches(set);
            for (css, token, value) in &layer.tokens {
                if !self.context_layer_may_set(token) {
                    continue;
                }
                let index = match global_values.iter().position(|(_, known, _)| known == token) {
                    Some(index) => index,
                    None => {
                        global_values.push((css, token, unfolded.get(token)));
                        global_values.len() - 1
                    }
                };
                if matches {
                    global_values[index].2 = Some(value);
                }
            }
        }

        let mut overrides: Vec<(String, String)> = global_values
            .iter()
            .filter(|(_, token, _)| {
                !module.is_some_and(|module| {
                    module.tokens.contains_key(*token)
                        || module_unfolded.is_some_and(|tokens| tokens.contains_key(*token))
                })
            })
            .filter(|(_, token, value)| *value != self.tokens.get(*token))
            .filter_map(|(css, _, value)| Some(((*css).to_owned(), (*value)?.to_string())))
            .collect();

        let (Some(module_id), Some(module)) = (module_scope, module) else {
            return overrides;
        };
        if module.context_layers.is_empty() {
            return overrides;
        }

        let mut module_values: Vec<(&str, &str, Option<&TokenValue>)> = Vec::new();
        for layer in &module.context_layers {
            let matches = layer.condition.matches(set);
            for (css, token, value) in &layer.tokens {
                let qualified = format!("{module_id}.{token}");
                if !self.context_layer_may_set(&qualified) {
                    continue;
                }
                let index = match module_values.iter().position(|(_, known, _)| known == token) {
                    Some(index) => index,
                    None => {
                        let base = module_unfolded
                            .and_then(|tokens| tokens.get(token))
                            .or_else(|| {
                                global_values
                                    .iter()
                                    .find(|(_, known, _)| known == token)
                                    .and_then(|(_, _, value)| *value)
                                    .or_else(|| self.tokens.get(token))
                            });
                        module_values.push((css, token, base));
                        module_values.len() - 1
                    }
                };
                if matches {
                    module_values[index].2 = Some(value);
                }
            }
        }

        for (css, token, value) in module_values {
            let folded = module.tokens.get(token).or_else(|| self.tokens.get(token));
            if value == folded {
                continue;
            }
            let Some(value) = value else {
                continue;
            };
            let rendered = value.to_string();
            if let Some(existing) = overrides.iter_mut().find(|(name, _)| name == css) {
                existing.1 = rendered;
            } else {
                overrides.push((css.to_owned(), rendered));
            }
        }

        overrides
    }

    /// Replace user part rules atomically, preserving this snapshot on invalid CSS.
    pub fn set_user_stylesheet(&mut self, source: &str) -> Result<(), String> {
        let rules = parts::parse_user_stylesheet(source)?;
        self.user_stylesheet = Shared(Arc::new(rules));
        self.invalidate_style_snapshot();
        Ok(())
    }

    pub fn user_stylesheet(&self) -> &[parts::PartRule] {
        &self.user_stylesheet
    }

    /// Track whether derived styles can still be reused without retaining the theme.
    pub fn revision_lifetime(&self) -> ThemeRevisionLifetime {
        // The token cache detaches on every revision change and only then.
        ThemeRevisionLifetime(Arc::downgrade(&self.resolved_tokens))
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn metadata(&self) -> &ThemeMetadata {
        &self.metadata
    }

    pub fn set_render_metadata(
        &mut self,
        mode: impl Into<String>,
        color_scheme: impl Into<String>,
        contrast: impl Into<String>,
    ) {
        let metadata = ThemeMetadata::new(mode, color_scheme, contrast);
        if self.metadata != metadata {
            self.metadata = metadata;
            self.invalidate_style_snapshot();
        }
    }

    pub fn snapshot(&self) -> ThemeSnapshot {
        ThemeSnapshot {
            id: self.id.clone(),
            name: self.name.clone(),
            mode: self.metadata.mode.clone(),
            color_scheme: self.metadata.color_scheme.clone(),
            contrast: self.metadata.contrast.clone(),
            revision: self.revision,
            tokens: (*self.tokens).clone(),
            provenance: (*self.provenance).clone(),
        }
    }

    pub fn tokens(&self) -> &HashMap<String, TokenValue> {
        &self.tokens
    }

    pub fn tokens_mut(&mut self) -> &mut HashMap<String, TokenValue> {
        self.invalidate_style_snapshot();
        &mut self.tokens
    }

    pub fn set_token(
        &mut self,
        name: impl Into<String>,
        value: TokenValue,
        provenance: ThemeProvenance,
    ) {
        let name = name.into();
        self.tokens.insert(name.clone(), value);
        self.provenance.insert(name, provenance);
        self.invalidate_style_snapshot();
    }

    /// Remove generated tokens owned by a runtime resource binding.
    ///
    /// Resource-derived tokens are recomputed when the active resource
    /// snapshot changes. Removing them as a group prevents a pack-qualified
    /// font reference from retaining a family after its pack is uninstalled.
    pub fn remove_tokens_with_prefix(&mut self, prefix: &str) -> bool {
        let names = self
            .tokens
            .keys()
            .filter(|name| name.starts_with(prefix))
            .cloned()
            .collect::<Vec<_>>();
        if names.is_empty() {
            return false;
        }
        for name in names {
            self.tokens.remove(&name);
            self.provenance.remove(&name);
        }
        self.invalidate_style_snapshot();
        true
    }

    pub fn defaults(&self) -> &ThemeDefaults {
        &self.defaults
    }

    pub fn defaults_mut(&mut self) -> &mut ThemeDefaults {
        self.invalidate_style_snapshot();
        &mut self.defaults
    }

    pub fn modules(&self) -> &HashMap<String, ThemeModule> {
        &self.modules
    }

    pub fn modules_mut(&mut self) -> &mut HashMap<String, ThemeModule> {
        self.invalidate_style_snapshot();
        &mut self.modules
    }

    /// Rewrite each `var(--name)` in `value` that names a token visible in
    /// `module_id`'s scope (its own or a family's) to the explicitly
    /// qualified `var(--\@module\.token)`, so the value resolves to that
    /// module's token wherever it is used. The qualified name is written as a
    /// CSS-escaped identifier so stylesheets and inline styles accept it;
    /// [`canonical_token_name`] unescapes it. Root tokens and unknown names
    /// are left alone. `None` when nothing names a module token.
    pub fn qualify_module_token_references(&self, module_id: &str, value: &str) -> Option<String> {
        let tokens = &self.modules.get(module_id)?.tokens;
        if !module_id.starts_with('@') || tokens.is_empty() || !value.contains("var(") {
            return None;
        }
        let mut output = String::with_capacity(value.len());
        let mut rest = value;
        let mut changed = false;
        while let Some(start) = rest.find("var(") {
            let name_start = start + "var(".len();
            let after = &rest[name_start..];
            let leading = after.len() - after.trim_start().len();
            let name_start = name_start + leading;
            let name_len = rest[name_start..]
                .find(|c: char| c == ',' || c == ')' || c.is_whitespace())
                .unwrap_or(rest.len() - name_start);
            let name = &rest[name_start..name_start + name_len];
            output.push_str(&rest[..name_start]);
            let token = name
                .strip_prefix("--")
                .filter(|local| !local.starts_with('@'))
                .and_then(|local| {
                    tokens
                        .keys()
                        .find(|key| key.len() == local.len() && key.replace('.', "-") == local)
                });
            match token {
                Some(token) => {
                    output.push_str("--");
                    push_css_escaped(&mut output, &format!("@{}.{token}", &module_id[1..]));
                    changed = true;
                }
                None => output.push_str(name),
            }
            rest = &rest[name_start + name_len..];
        }
        output.push_str(rest);
        changed.then_some(output)
    }

    pub fn style_rules(&self) -> &[ThemeStyleRule] {
        &self.rules
    }

    pub fn provenance(&self) -> &BTreeMap<String, ThemeProvenance> {
        &self.provenance
    }

    pub fn provenance_for(&self, value: &str) -> Option<&ThemeProvenance> {
        self.provenance.get(value)
    }

    /// Compose one immutable style snapshot from recovery defaults, a
    /// selected graph theme pack/mode, module-owned contributions and sparse
    /// user token overrides.
    ///
    /// Contract roles the pack omits take their platform defaults. Inside a
    /// module scope the module's own declarations are defaults that the pack's
    /// `@module` block tunes, so the theme wins over the module and the user
    /// wins over both.
    pub fn compose_layers(
        base: &Theme,
        pack: &Theme,
        pack_id: impl Into<String>,
        mode: impl Into<String>,
        module_layers: impl IntoIterator<Item = ThemeModuleLayer>,
        user_overrides: &HashMap<String, TokenValue>,
    ) -> Result<Self, ThemeError> {
        Self::compose_layers_with_accessibility(
            base, pack, pack_id, mode, module_layers, user_overrides, &HashMap::new(),
        )
    }

    /// Record every value of a freshly loaded pack as coming from `id`/`mode`,
    /// so a pack composed over a base keeps each value's own origin.
    fn with_pack_provenance(mut self, id: &str, mode: &str) -> Self {
        let source = ThemeProvenance::ThemePack {
            id: id.to_string(),
            mode: mode.to_string(),
        };
        let mut keys = self.tokens.keys().cloned().collect::<Vec<_>>();
        for (component, defaults) in &self.defaults.components {
            keys.extend(defaults.iter().map(|(property, _)| format!("defaults.{component}.{property}")));
        }
        keys.extend(self.keyframes.keys().map(|name| format!("keyframes.{name}")));
        for (module_id, module) in self.modules.iter() {
            keys.extend(module.tokens.keys().map(|token| format!("{module_id}.{token}")));
            for (component, defaults) in &module.defaults.components {
                keys.extend(defaults.iter().map(|(property, _)| {
                    format!("module:{module_id}.defaults.{component}.{property}")
                }));
            }
        }
        for key in keys {
            self.provenance.insert(key, source.clone());
        }
        self
    }

    /// Compose a derived pack over this base: the derived pack's tokens,
    /// element defaults, keyframes and `@module` values win; its rules follow
    /// the base's.
    pub fn inherit(mut self, derived: Theme, id: &str, mode: &str) -> Theme {
        let source = ThemeProvenance::ThemePack {
            id: id.to_string(),
            mode: mode.to_string(),
        };
        merge_theme_layer(&mut self, &derived, &source);
        merge_theme_modules(&mut self, &derived, &source);
        self.id = derived.id.clone();
        self.name = derived.name.clone();
        self.metadata = derived.metadata.clone();
        flatten_module_tokens_into(&mut self.tokens, &self.modules);
        self.unfolded_tokens = None;
        self.unfolded_module_tokens = None;
        self.invalidate_style_snapshot();
        self
    }

    /// Apply accessibility overrides above the underlying user token layer.
    pub fn compose_layers_with_accessibility(
        base: &Theme,
        pack: &Theme,
        pack_id: impl Into<String>,
        mode: impl Into<String>,
        module_layers: impl IntoIterator<Item = ThemeModuleLayer>,
        user_overrides: &HashMap<String, TokenValue>,
        accessibility_overrides: &HashMap<String, TokenValue>,
    ) -> Result<Self, ThemeError> {
        let pack_id = pack_id.into();
        let mode = mode.into();
        if pack_id.trim().is_empty() || mode.trim().is_empty() {
            return Err(ThemeError::Composition(
                "theme pack identity and mode must not be empty".into(),
            ));
        }

        let pack_provenance = ThemeProvenance::ThemePack {
            id: pack_id.clone(),
            mode: mode.clone(),
        };
        let mut composed = base.clone();
        composed.id = pack.id.clone();
        composed.name = pack.name.clone();
        composed.metadata = pack.metadata.clone();
        composed.metadata.mode = mode.clone();
        composed.provenance = Shared::default();
        composed.user_override_diagnostics.clear();

        for token in composed.tokens.keys() {
            composed
                .provenance
                .insert(token.clone(), ThemeProvenance::BaseRecovery);
        }
        for (component, defaults) in &composed.defaults.components {
            for property in defaults.iter().map(|(property, _)| property) {
                composed.provenance.insert(
                    format!("defaults.{component}.{property}"),
                    ThemeProvenance::BaseRecovery,
                );
            }
        }
        for (name, module) in composed.modules.iter() {
            for token in module.tokens.keys() {
                composed
                    .provenance
                    .insert(format!("{name}.{token}"), ThemeProvenance::BaseRecovery);
            }
            for (component, defaults) in &module.defaults.components {
                for property in defaults.iter().map(|(property, _)| property) {
                    composed.provenance.insert(
                        format!("module:{name}.defaults.{component}.{property}"),
                        ThemeProvenance::BaseRecovery,
                    );
                }
            }
        }

        merge_theme_layer(&mut composed, pack, &pack_provenance);
        for (token, default) in semantic_token_defaults() {
            if !pack.tokens.contains_key(&token) {
                composed
                    .tokens
                    .insert(token.clone(), parse_token_value(default));
                composed
                    .provenance
                    .insert(token, ThemeProvenance::ContractDefault);
            }
        }

        let module_layers = module_layers.into_iter().collect::<Vec<_>>();
        for layer in &module_layers {
            let module_id = layer.module_id.trim();
            if module_id.is_empty() {
                return Err(ThemeError::Composition(
                    "module theme contribution has an empty owner".into(),
                ));
            }
            let provenance = ThemeProvenance::ModuleContribution {
                module_id: module_id.to_string(),
            };
            let target = composed.modules.entry(module_id.to_string()).or_default();
            merge_theme_module(
                module_id,
                target,
                &layer.module,
                &mut composed.provenance,
                &provenance,
            );
        }
        merge_theme_modules(&mut composed, pack, &pack_provenance);
        // A pack composed over the themes it extends knows which of them
        // supplied each value. Rule keys are positional and stay with the pack.
        for (key, source) in pack.provenance.iter() {
            if !key.starts_with("rules.") && composed.provenance.contains_key(key) {
                composed.provenance.insert(key.clone(), source.clone());
            }
        }
        // Overrides land before families are shared, so overriding a family
        // token (`@glass/material.glass.rim`) reaches every module that
        // uses the family, not only the family's own entry.
        for (layer, source) in [
            (user_overrides, ThemeProvenance::UserOverride),
            (accessibility_overrides, ThemeProvenance::AccessibilityOverride),
        ] {
            let mut overrides = layer.iter().collect::<Vec<_>>();
            overrides.sort_by(|left, right| left.0.cmp(right.0));
            for (token, value) in overrides {
                if let Err(error) = apply_user_token_override(&mut composed, token, value.clone(), &source) {
                    composed.user_override_diagnostics.push(error.to_string());
                }
            }
        }
        share_token_families(&mut composed, &module_layers);

        flatten_module_tokens_into(&mut composed.tokens, &composed.modules);
        composed.unfolded_tokens = None;
        composed.unfolded_module_tokens = None;
        composed.fold_context_layers();
        Ok(composed)
    }

    /// User token overrides skipped during composition, one message each.
    pub fn user_override_diagnostics(&self) -> &[String] {
        &self.user_override_diagnostics
    }

    /// Report a user override the caller could not convert to a token value.
    pub fn push_user_override_diagnostic(&mut self, message: String) {
        self.user_override_diagnostics.push(message);
    }

    /// Look up a token by dotted name, e.g. `color.primary`.
    pub fn token(&self, name: &str) -> Option<&TokenValue> {
        match split_explicit_module_token(&self.modules, name) {
            Some((module_id, local_name)) if self.modules.contains_key(module_id) => {
                self.token_in_scope(Some(module_id), local_name)
            }
            _ => self.token_in_scope(None, name),
        }
    }

    fn token_in_scope(&self, module: Option<&str>, name: &str) -> Option<&TokenValue> {
        match module {
            Some(id) => self.modules.get(id)?.tokens.get(name),
            None => self.tokens.get(name),
        }
    }

    /// Resolve a token and any `var(--...)` references it contains.
    ///
    /// Token references are resolved against the same immutable theme
    /// snapshot that supplied the token. A scoped token looks up references
    /// in its module before falling back to the global tokens.
    pub fn resolve_token_value(&self, name: &str) -> Result<Option<TokenValue>, ThemeTokenError> {
        let name = canonical_token_name(name);
        let Some(value) = self.token(&name) else {
            return Ok(None);
        };
        if !matches!(value, TokenValue::String(raw) if raw.contains("var(")) {
            return Ok(Some(value.clone()));
        }
        if let Some(resolved) = self.resolved_tokens.read().unwrap().get(&name) {
            return resolved.clone().map(Some);
        }
        // Resolve outside the lock: recursive aliases and fallback diagnostics
        // retain their root-specific paths, and concurrent readers never block
        // on a token graph traversal.
        let resolved = self.resolve_named_token(&name, &mut TokenTrail::default());
        let mut cache = self.resolved_tokens.write().unwrap();
        cache.entry(name).or_insert(resolved).clone().map(Some)
    }

    /// Resolve all `var(--...)` references embedded in a raw theme value.
    ///
    /// This is useful for consumers that parse a shorthand after token
    /// substitution, such as animation declarations. A missing reference may
    /// use the CSS fallback form `var(--missing, fallback)`.
    pub fn resolve_token_references(&self, raw: &str) -> Result<String, ThemeTokenError> {
        self.resolve_string_references(raw, &mut TokenTrail::default())
    }

    /// Every token whose dotted name starts with `group`.
    pub fn tokens_in_group(&self, group: &str) -> HashMap<&str, &TokenValue> {
        let prefix = format!("{group}.");
        self.tokens
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .map(|(k, v)| (k.as_str(), v))
            .collect()
    }

    pub fn component_defaults(&self, component: &str) -> Option<&ComponentDefaults> {
        self.defaults.components.get(component)
    }

    /// Stops of a theme-CSS `@keyframes` rule, sorted by offset.
    pub fn keyframe_stops(&self, name: &str) -> Option<&[ThemeKeyframeStop]> {
        self.keyframes.get(name).map(Vec::as_slice)
    }

    pub fn module_component_defaults(
        &self,
        module_id: &str,
        component: &str,
    ) -> Option<&ComponentDefaults> {
        self.modules
            .get(module_id)
            .and_then(|module| module.defaults.components.get(component))
    }

    fn resolve_named_token(
        &self,
        name: &str,
        stack: &mut TokenTrail,
    ) -> Result<TokenValue, ThemeTokenError> {
        match split_explicit_module_token(&self.modules, name) {
            Some((module_id, local_name)) if self.modules.contains_key(module_id) => {
                self.resolve_token_in_scope(Some(module_id), local_name, stack)
            }
            _ => self.resolve_token_in_scope(None, name, stack),
        }
    }

    fn resolve_token_in_scope(
        &self,
        module: Option<&str>,
        name: &str,
        stack: &mut TokenTrail,
    ) -> Result<TokenValue, ThemeTokenError> {
        let key = TokenKey {
            module: module.map(str::to_owned),
            name: name.to_owned(),
        };
        if let Some(position) = stack.keys.iter().position(|entry| entry == &key) {
            let mut cycle = stack.keys[position..]
                .iter()
                .map(TokenKey::display_name)
                .collect::<Vec<_>>();
            cycle.push(key.display_name());
            return Err(ThemeTokenError::Cycle(cycle));
        }

        let Some(value) = self.token_in_scope(module, name).cloned() else {
            return Err(ThemeTokenError::Missing(key.display_name()));
        };
        if stack.depth() >= MAX_TOKEN_RESOLUTION_DEPTH {
            return Err(ThemeTokenError::TooDeep(key.display_name()));
        }
        stack.keys.push(key);
        let resolved = match value {
            TokenValue::String(value) => {
                let trimmed = value.trim();
                if let Some(reference) = exact_var_reference(trimmed) {
                    self.resolve_reference_value(reference, stack)
                } else {
                    self.resolve_string_references(&value, stack)
                        .map(TokenValue::String)
                }
            }
            value => Ok(value),
        };
        // Popped on failure too: a caller may recover through a fallback and
        // keep resolving with this trail.
        stack.keys.pop();
        resolved
    }

    fn resolve_reference_value(
        &self,
        reference: &str,
        stack: &mut TokenTrail,
    ) -> Result<TokenValue, ThemeTokenError> {
        let name = canonical_token_name(reference);
        if !name.starts_with('@')
            && let Some((module_id, module)) = stack
                .keys
                .last()
                .and_then(|key| self.modules.get_key_value(key.module.as_deref()?))
            && module.tokens.contains_key(&name)
        {
            return self.resolve_token_in_scope(Some(module_id), &name, stack);
        }
        self.resolve_named_token(&name, stack)
    }

    fn resolve_string_references(
        &self,
        raw: &str,
        stack: &mut TokenTrail,
    ) -> Result<String, ThemeTokenError> {
        let mut output = String::with_capacity(raw.len());
        let mut rest = raw;
        while let Some(start) = rest.find("var(") {
            output.push_str(&rest[..start]);
            let reference_start = start + "var(".len();
            let Some(end) = find_matching_parenthesis(&rest[reference_start..]) else {
                return Err(ThemeTokenError::Malformed(raw.to_string()));
            };
            let inside = rest[reference_start..reference_start + end].trim();
            let (reference, fallback) = inside
                .split_once(',')
                .map_or((inside, None), |(reference, fallback)| {
                    (reference.trim(), Some(fallback.trim()))
                });
            if reference.is_empty() {
                return Err(ThemeTokenError::Malformed(raw.to_string()));
            }
            match self.resolve_reference_value(reference, stack) {
                Ok(value) => output.push_str(&value.to_string()),
                Err(ThemeTokenError::Missing(_)) if fallback.is_some() => {
                    let fallback = fallback.unwrap_or_default();
                    if stack.depth() >= MAX_TOKEN_RESOLUTION_DEPTH {
                        return Err(ThemeTokenError::TooDeep(reference.to_string()));
                    }
                    stack.fallbacks += 1;
                    let resolved = self.resolve_string_references(fallback, stack);
                    stack.fallbacks -= 1;
                    output.push_str(&resolved?)
                }
                Err(error) => return Err(error),
            }
            rest = &rest[reference_start + end + 1..];
        }
        output.push_str(rest);
        Ok(output)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ThemeTokenError {
    #[error("missing theme token '{0}'")]
    Missing(String),
    #[error("theme token dependency cycle: {0:?}")]
    Cycle(Vec<String>),
    #[error("malformed theme token reference in '{0}'")]
    Malformed(String),
    #[error("theme token '{0}' is nested more than {MAX_TOKEN_RESOLUTION_DEPTH} references deep")]
    TooDeep(String),
}

/// Longest chain of aliases and nested fallbacks one token may resolve
/// through. Resolution recurses, so the bound also limits native stack use.
pub const MAX_TOKEN_RESOLUTION_DEPTH: usize = 64;

/// The tokens and fallbacks currently being resolved, outermost first.
#[derive(Default)]
struct TokenTrail {
    keys: Vec<TokenKey>,
    fallbacks: usize,
}

impl TokenTrail {
    fn depth(&self) -> usize {
        self.keys.len() + self.fallbacks
    }
}

#[derive(PartialEq, Eq)]
struct TokenKey {
    module: Option<String>,
    name: String,
}

impl TokenKey {
    fn display_name(&self) -> String {
        match &self.module {
            Some(module) => format!("{module}.{}", self.name),
            None => self.name.clone(),
        }
    }
}

/// Normalize a CSS custom-property name or an existing dotted token name.
pub fn canonical_token_name(name: &str) -> String {
    let name = name.trim();
    name.strip_prefix("--")
        .map(css_custom_property_to_token_name)
        .unwrap_or_else(|| name.to_string())
}

/// Canonical name of a module-declared token. Manifests may spell a token in
/// dotted form (`glass.color.rim-hover`) or as its CSS property; both name the
/// property `--glass-color-rim-hover`, which is what components and theme
/// `@module` blocks read and write.
pub fn module_token_name(name: &str) -> String {
    let name = name.trim();
    if name.starts_with("--") {
        canonical_token_name(name)
    } else {
        canonical_token_name(&format!("--{}", name.replace('.', "-")))
    }
}

/// The token name when `value` is exactly one fallback-free `var(--x)`.
/// `var(--a) var(--b)` and `var(--a, …)` are not aliases.
fn exact_var_reference(value: &str) -> Option<&str> {
    let end = value.strip_prefix("var(")?.strip_suffix(')')?;
    if end.contains([',', '(', ')']) {
        return None;
    }
    let reference = end.trim();
    (!reference.is_empty()).then_some(reference)
}

fn find_matching_parenthesis(value: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (offset, byte) in value.bytes().enumerate() {
        match byte {
            b'(' => depth += 1,
            b')' => {
                if depth == 0 {
                    return Some(offset);
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
#[derive(Debug, Deserialize)]
struct RawTheme {
    id: String,
    name: String,
    #[serde(default)]
    tokens: HashMap<String, TokenValue>,
    #[serde(default)]
    defaults: ThemeDefaults,
    #[serde(default)]
    modules: HashMap<String, ThemeModule>,
    #[serde(default)]
    metadata: ThemeMetadata,
    #[serde(default)]
    rules: Vec<ThemeStyleRule>,
    #[serde(default)]
    default_shell_animations: HashMap<String, String>,
}

#[cfg(test)]
impl From<RawTheme> for Theme {
    fn from(raw: RawTheme) -> Self {
        let mut theme = Self {
            id: raw.id,
            name: raw.name,
            tokens: Shared(Arc::new(raw.tokens)),
            defaults: Shared(Arc::new(raw.defaults)),
            keyframes: HashMap::new(),
            metadata: raw.metadata,
            modules: Shared(Arc::new(raw.modules)),
            rules: Shared(Arc::new(raw.rules)),
            context_layers: Shared::default(),
            root_context: ContextWritesId::NONE,
            unfolded_tokens: None,
            unfolded_module_tokens: None,
            user_stylesheet: Shared::default(),
            provenance: Shared::default(),
            user_override_diagnostics: Vec::new(),
            revision: next_theme_revision(),
            ui_scale: 1.0,
            text_scale: 1.0,
            resolved_tokens: Arc::default(),
        };
        normalize_legacy_default_shell_animations(
            &mut theme,
            raw.default_shell_animations.into_iter().collect(),
        );
        flatten_module_tokens_into(&mut theme.tokens, &theme.modules);
        theme
    }
}

fn normalize_legacy_default_shell_animations(
    theme: &mut Theme,
    mut default_shell_animations: Vec<(String, String)>,
) {
    let mut base_defaults = theme.defaults.components.remove("base").unwrap_or_default();
    let mut legacy_transition_fragments = Vec::new();

    let mut legacy_animation_keys: Vec<String> = theme
        .tokens
        .keys()
        .filter_map(|key| {
            key.strip_prefix(LEGACY_DEFAULT_SHELL_ANIMATION_PREFIX)
                .map(str::to_owned)
        })
        .collect();
    legacy_animation_keys.sort();

    for animation_name in legacy_animation_keys {
        let legacy_key = format!("{LEGACY_DEFAULT_SHELL_ANIMATION_PREFIX}{animation_name}");
        let Some(TokenValue::String(value)) = theme.tokens.remove(&legacy_key) else {
            continue;
        };
        legacy_transition_fragments.push(value);
    }

    default_shell_animations.sort_by(|left, right| left.0.cmp(&right.0));
    for (_name, value) in default_shell_animations {
        legacy_transition_fragments.push(value);
    }

    if !legacy_transition_fragments.is_empty() && !base_defaults.contains_key("transition") {
        base_defaults.insert("transition".into(), legacy_transition_fragments.join(", "));
    }

    if !base_defaults.is_empty() {
        theme
            .defaults
            .components
            .insert("base".into(), base_defaults);
    }
}

fn merge_theme_layer(composed: &mut Theme, layer: &Theme, provenance: &ThemeProvenance) {
    for (token, value) in layer.tokens.iter() {
        composed.tokens.insert(token.clone(), value.clone());
        composed
            .provenance
            .insert(token.clone(), provenance.clone());
    }
    for (component, defaults) in &layer.defaults.components {
        let target = composed
            .defaults
            .components
            .entry(component.clone())
            .or_default();
        for (property, value) in defaults {
            target.insert(property.clone(), value.clone());
            composed.provenance.insert(
                format!("defaults.{component}.{property}"),
                provenance.clone(),
            );
        }
    }
    for (name, stops) in &layer.keyframes {
        composed.keyframes.insert(name.clone(), stops.clone());
        composed
            .provenance
            .insert(format!("keyframes.{name}"), provenance.clone());
    }
    composed
        .context_layers
        .extend(layer.context_layers.iter().cloned());
    let rule_start = composed.rules.len();
    composed.rules.extend_from_slice(&layer.rules);
    for (index, rule) in layer.rules.iter().enumerate() {
        for property in rule.declarations.iter().map(|(property, _)| property) {
            composed.provenance.insert(
                format!("rules.global.{0}.{property}", rule_start + index),
                provenance.clone(),
            );
        }
    }
}

fn merge_theme_modules(composed: &mut Theme, layer: &Theme, provenance: &ThemeProvenance) {
    for (module_id, module) in layer.modules.iter() {
        let target = composed.modules.entry(module_id.clone()).or_default();
        merge_theme_module(
            module_id,
            target,
            module,
            &mut composed.provenance,
            provenance,
        );
    }
}

/// Copy each family's effective tokens into the modules that read it. A
/// module's own declaration of the same name, or a theme value targeted at
/// that module, shadows the family value.
fn share_token_families(composed: &mut Theme, layers: &[ThemeModuleLayer]) {
    for layer in layers {
        let module_id = layer.module_id.trim();
        for family in &layer.families {
            if family == module_id {
                continue;
            }
            let Some((tokens, family_layers)) = composed
                .modules
                .get(family)
                .map(|family| (family.tokens.clone(), family.context_layers.clone()))
            else {
                continue;
            };
            let mut shared = Vec::new();
            let target = composed.modules.entry(module_id.to_string()).or_default();
            let owned_tokens: BTreeSet<String> = target.tokens.keys().cloned().collect();
            for (token, value) in tokens {
                if !target.tokens.contains_key(&token) {
                    target.tokens.insert(token.clone(), value);
                    shared.push(token);
                }
            }
            if !family_layers.is_empty() {
                let mut inherited_layers = Vec::new();
                for context_layer in family_layers {
                    let filtered_tokens: Vec<_> = context_layer
                        .tokens
                        .into_iter()
                        .filter(|(_, token, _)| !owned_tokens.contains(token))
                        .collect();
                    if !filtered_tokens.is_empty() {
                        inherited_layers.push(ContextTokenLayer {
                            condition: context_layer.condition,
                            tokens: filtered_tokens,
                        });
                    }
                }
                if !inherited_layers.is_empty() {
                    target.context_layers.splice(0..0, inherited_layers);
                }
            }
            for token in shared {
                if let Some(source) = composed
                    .provenance
                    .get(&format!("{family}.{token}"))
                    .cloned()
                {
                    composed
                        .provenance
                        .insert(format!("{module_id}.{token}"), source);
                }
            }
        }
    }
}

fn merge_theme_module(
    module_id: &str,
    target: &mut ThemeModule,
    layer: &ThemeModule,
    provenance: &mut BTreeMap<String, ThemeProvenance>,
    source: &ThemeProvenance,
) {
    for (token, value) in &layer.tokens {
        target.tokens.insert(token.clone(), value.clone());
        provenance.insert(format!("{module_id}.{token}"), source.clone());
    }
    for (component, defaults) in &layer.defaults.components {
        let target_defaults = target
            .defaults
            .components
            .entry(component.clone())
            .or_default();
        for (property, value) in defaults {
            target_defaults.insert(property.clone(), value.clone());
            provenance.insert(
                format!("module:{module_id}.defaults.{component}.{property}"),
                source.clone(),
            );
        }
    }
    target
        .context_layers
        .extend(layer.context_layers.iter().cloned());
    let rule_start = target.rules.len();
    target.rules.extend(layer.rules.clone());
    for (index, rule) in layer.rules.iter().enumerate() {
        for property in rule.declarations.iter().map(|(property, _)| property) {
            provenance.insert(
                format!("rules.module:{module_id}.{0}.{property}", rule_start + index),
                source.clone(),
            );
        }
    }
}

fn apply_user_token_override(
    composed: &mut Theme,
    token: &str,
    value: TokenValue,
    provenance: &ThemeProvenance,
) -> Result<(), ThemeError> {
    let token = user_override_token_name(token);
    let token = token.as_str();
    if token.is_empty() || token.split('.').any(|part| part.trim().is_empty()) {
        return Err(ThemeError::Composition(format!(
            "user theme token '{token}' must use a dotted name"
        )));
    }
    if let Some((module_id, local_name)) = split_explicit_module_token(&composed.modules, token) {
        let Some(module) = composed.modules.get_mut(module_id) else {
            return Err(ThemeError::Composition(format!(
                "user theme token '{token}' targets an unknown module"
            )));
        };
        module.tokens.insert(local_name.to_string(), value);
        composed
            .tokens
            .insert(token.to_string(), module.tokens[local_name].clone());
    } else if !token.contains('.') {
        return Err(ThemeError::Composition(format!(
            "user theme token '{token}' must use a dotted name"
        )));
    } else {
        composed.tokens.insert(token.to_string(), value);
    }
    composed
        .provenance
        .insert(token.to_string(), provenance.clone());
    Ok(())
}

/// Canonical dotted name for a user override key. Overrides may use the
/// dotted name (`color.primary`), the CSS name (`--color-primary`) or the
/// dash name the settings schema shows (`color-primary`).
fn user_override_token_name(token: &str) -> String {
    let token = token.trim();
    if let Some(css_name) = token.strip_prefix("--") {
        css_custom_property_to_token_name(css_name)
    } else if !token.contains('.') && token.contains('-') {
        css_custom_property_to_token_name(token)
    } else {
        token.to_string()
    }
}

fn flatten_module_tokens_into(
    tokens: &mut HashMap<String, TokenValue>,
    modules: &HashMap<String, ThemeModule>,
) {
    tokens.retain(|name, _| {
        !split_explicit_module_token(modules, name)
            .is_some_and(|(module_id, _)| modules.contains_key(module_id))
    });
    for (module_id, module) in modules {
        for (token_name, value) in &module.tokens {
            let name = format!("{module_id}.{token_name}");
            if !name.starts_with('@')
                || split_explicit_module_token(modules, &name) == Some((module_id, token_name))
            {
                tokens.insert(name, value.clone());
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct ThemeEngine {
    active: Theme,
    available: Vec<Theme>,
    active_snapshot: Arc<ThemeSnapshot>,
}

impl ThemeEngine {
    pub fn new(default_theme: Theme) -> Self {
        let active_snapshot = Arc::new(default_theme.snapshot());
        Self {
            active: default_theme,
            available: Vec::new(),
            active_snapshot,
        }
    }

    pub fn active(&self) -> &Theme {
        &self.active
    }

    /// Return the immutable snapshot used for shell publication and cache
    /// identity. It changes only when an active theme commit completes.
    pub fn active_snapshot(&self) -> &Arc<ThemeSnapshot> {
        &self.active_snapshot
    }

    /// Apply a controlled edit to the active theme and publish one fresh
    /// immutable snapshot after the edit completes.
    pub fn update_active(&mut self, update: impl FnOnce(&mut Theme)) {
        update(&mut self.active);
        self.active_snapshot = Arc::new(self.active.snapshot());
    }

    pub fn register_theme(&mut self, theme: Theme) -> Result<(), ThemeError> {
        let identity = theme.id.trim();
        if identity.is_empty() {
            return Err(ThemeError::InvalidIdentity(theme.id));
        }
        if self.active.id.trim() == identity
            || self
                .available
                .iter()
                .any(|candidate| candidate.id.trim() == identity)
        {
            return Err(ThemeError::DuplicateIdentity(identity.to_string()));
        }
        self.available.push(theme);
        Ok(())
    }

    pub fn set_active(&mut self, theme_id: &str) -> Result<(), ThemeError> {
        let theme = self
            .available
            .iter()
            .find(|t| t.id.trim() == theme_id.trim())
            .ok_or_else(|| ThemeError::NotFound(theme_id.to_string()))?;
        self.active = theme.clone();
        self.active_snapshot = Arc::new(self.active.snapshot());
        Ok(())
    }

    pub fn available_themes(&self) -> &[Theme] {
        &self.available
    }

    pub fn replace_active(&mut self, theme: Theme) {
        self.active = theme;
        self.active_snapshot = Arc::new(self.active.snapshot());
    }

    pub fn with_active(&self, theme: Theme) -> Self {
        let active_snapshot = Arc::new(theme.snapshot());
        Self {
            active: theme,
            available: self.available.clone(),
            active_snapshot,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ThemeError {
    #[error("theme identity is empty: {0}")]
    InvalidIdentity(String),

    #[error("theme identity is already registered: {0}")]
    DuplicateIdentity(String),

    #[error("theme not found: {0}")]
    NotFound(String),

    #[error("failed to parse theme css {path}: {message}")]
    CssParse { path: PathBuf, message: String },

    #[error("failed to open graph-authorized theme source {path}: {message}")]
    Source { path: PathBuf, message: String },

    #[error("invalid theme composition: {0}")]
    Composition(String),
}

/// Split a scoped theme id (`@scope/module:theme`) into module and theme ids.
pub fn parse_scoped_theme_id(id: &str) -> Option<(&str, &str)> {
    let (module, theme) = id.rsplit_once(':')?;
    (module.starts_with('@') && module.contains('/') && !theme.trim().is_empty() && !theme.contains('/'))
        .then_some((module, theme))
}

pub fn default_theme() -> Theme {
    // Recovery is deliberately independent from the filesystem catalog. A
    // configured or discovered path is not an activation authority, so the
    // shell starts from this embedded snapshot until a graph candidate is
    // prepared.
    static RECOVERY: LazyLock<Theme> = LazyLock::new(|| {
        let mut theme = embedded_default_theme();
        theme.set_render_metadata("default", "dark", "normal");
        theme
    });
    Theme::clone(&RECOVERY)
}

/// Load CSS through a graph-provided source handle and graph-owned identity.
/// The source handle supplies bytes only; neither the path nor adjacent
/// manifest metadata can select the active theme.
pub fn load_theme_from_source(
    source: &ThemeSourceHandle,
    id: &str,
    name: &str,
) -> Result<Theme, ThemeError> {
    let (path, content) = read_theme_source(source)?;
    parse_theme_source(&path, id, name, &content)
}

fn read_theme_source(source: &ThemeSourceHandle) -> Result<(PathBuf, String), ThemeError> {
    let path = source.candidate_path();
    match source.read_utf8_bounded(DEFAULT_MAX_THEME_SOURCE_BYTES) {
        Ok(content) => Ok((path, content)),
        Err(error) => Err(ThemeError::Source {
            path,
            message: error.to_string(),
        }),
    }
}

fn parse_theme_source(
    path: &Path,
    id: &str,
    name: &str,
    content: &str,
) -> Result<Theme, ThemeError> {
    // Relative `url(...)` assets resolve against the stylesheet's directory,
    // like GTK: a theme pack ships its images next to the CSS that names them.
    let asset_base = path.parent().unwrap_or(Path::new("/"));
    let theme = parse_theme_css_with_asset_base(id, name, content, Some(asset_base)).map_err(
        |message| ThemeError::CssParse {
            path: path.to_path_buf(),
            message,
        },
    )?;
    ModuleTargetMemo::remember(content, &theme);
    Ok(theme)
}

fn embedded_default_theme() -> Theme {
    // Tokyo Night extends Material dark; one stylesheet in that order is the
    // composed pack.
    let mut theme = parse_theme_css(
        "tokyo-night",
        "Tokyo Night",
        concat!(
            include_str!("../../../../../modules/themes/material/dark.css"),
            "\n",
            include_str!("../../../../../modules/themes/tokyo-night/theme.css"),
        ),
    )
    .expect("embedded default theme css must be valid");
    let platform = parse_theme_css(
        "platform",
        "Platform defaults",
        include_str!("platform-defaults.css"),
    )
    .expect("platform default css must be valid");
    theme.rules.splice(0..0, Arc::unwrap_or_clone(platform.rules.0));
    for (token, default) in semantic_token_defaults() {
        theme
            .tokens
            .entry(token)
            .or_insert_with(|| parse_token_value(default));
    }
    theme
}

#[cfg(test)]
fn parse_theme(content: &str) -> Result<Theme, serde_json::Error> {
    serde_json::from_str::<RawTheme>(content).map(Theme::from)
}

/// What one `@module` block of a theme stylesheet tunes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThemeModuleTarget {
    pub module_id: String,
    /// Dotted names of the module tokens the block sets.
    pub tokens: BTreeSet<String>,
    /// Element types (`node`, `button`, …) the block restyles inside the module.
    pub elements: BTreeSet<String>,
    /// Selectors that reach into the module's own classes or ids.
    pub internal_selectors: Vec<String>,
}

/// Summarize the `@module` blocks of a theme stylesheet, ordered by module id.
///
/// Successful summaries are memoized on the full source text: graph
/// diagnostics and every theme service payload ask for each installed theme,
/// and parsing them all costs hundreds of milliseconds.
pub fn theme_module_targets(source: &str) -> Result<Vec<ThemeModuleTarget>, String> {
    if let Some(targets) = ModuleTargetMemo::get(source) {
        return Ok(targets.as_ref().clone());
    }
    let theme = parse_theme_css("module-targets", "Module targets", source)?;
    Ok(ModuleTargetMemo::remember(source, &theme).as_ref().clone())
}

/// Module targets by full stylesheet text. Loading a pack fills it, so asking
/// for the coverage of loaded themes parses nothing.
struct ModuleTargetMemo;

type ModuleTargetEntries = HashMap<Arc<str>, Arc<Vec<ThemeModuleTarget>>>;
static MODULE_TARGETS: LazyLock<std::sync::Mutex<ModuleTargetEntries>> =
    LazyLock::new(Default::default);

impl ModuleTargetMemo {
    /// Far above the installed pack modes, so a full pass never evicts itself.
    const MAX_ENTRIES: usize = 1024;

    fn get(source: &str) -> Option<Arc<Vec<ThemeModuleTarget>>> {
        MODULE_TARGETS.lock().ok()?.get(source).cloned()
    }

    fn remember(source: &str, theme: &Theme) -> Arc<Vec<ThemeModuleTarget>> {
        if let Some(targets) = Self::get(source) {
            return targets;
        }
        let targets = Arc::new(module_targets(theme));
        if let Ok(mut memo) = MODULE_TARGETS.lock() {
            if memo.len() >= Self::MAX_ENTRIES {
                memo.clear();
            }
            memo.insert(source.into(), Arc::clone(&targets));
        }
        targets
    }
}

fn module_targets(theme: &Theme) -> Vec<ThemeModuleTarget> {
    let mut targets = theme
        .modules
        .iter()
        .map(|(module_id, module)| ThemeModuleTarget {
            module_id: module_id.clone(),
            tokens: module.tokens.keys().cloned().collect(),
            elements: module.defaults.components.keys().cloned().collect(),
            internal_selectors: module
                .rules
                .iter()
                .filter(|rule| rule.selector.targets_internals())
                .map(|rule| rule.selector.to_string())
                .collect(),
        })
        .collect::<Vec<_>>();
    targets.sort_by(|left, right| left.module_id.cmp(&right.module_id));
    targets
}

/// Parse a theme stylesheet held in memory. Relative `url(...)` assets stay
/// as written.
pub fn parse_theme_css(id: &str, name: &str, content: &str) -> Result<Theme, String> {
    parse_theme_css_with_asset_base(id, name, content, None)
}

fn parse_theme_css_with_asset_base(
    id: &str,
    name: &str,
    content: &str,
    asset_base: Option<&Path>,
) -> Result<Theme, String> {
    let mut theme = Theme::new(id, name);

    let stylesheet = css::parse_stylesheet(content, 0)
        .map_err(|error| format!("{} at {:?}", error.message, error.span))?;
    let stylesheet = match asset_base {
        // Relative `url(...)` assets resolve against the stylesheet's own
        // directory; embedded defaults have no declaring directory.
        Some(asset_base) => css::absolutize_stylesheet_urls(&stylesheet, asset_base),
        None => stylesheet,
    };
    lower_theme_rules(&stylesheet.rules, &mut theme, asset_base)?;
    normalize_legacy_default_shell_animations(&mut theme, Vec::new());
    flatten_module_tokens_into(&mut theme.tokens, &theme.modules);
    Ok(theme)
}

fn lower_theme_rules(
    rules: &[css::Rule],
    theme: &mut Theme,
    asset_base: Option<&Path>,
) -> Result<(), String> {
    for rule in rules {
        match rule {
            css::Rule::Style(style_rule) => lower_scoped_style_rule(
                style_rule,
                &mut theme.tokens,
                &mut theme.defaults,
                &mut theme.rules,
            )?,
            css::Rule::Keyframes(keyframes) => {
                let stops = keyframes
                    .stops
                    .iter()
                    .map(|stop| ThemeKeyframeStop {
                        offset: stop.offset,
                        declarations: stop
                            .declarations
                            .iter()
                            .map(|declaration| {
                                (declaration.property.clone(), declaration.raw_value.clone())
                            })
                            .collect(),
                        easing: stop.easing.clone(),
                    })
                    .collect();
                theme.keyframes.insert(keyframes.name.clone(), stops);
            }
            css::Rule::Container(container) => {
                return Err(format!(
                    "unsupported at-rule '@container' at {:?}",
                    container.span
                ));
            }
            css::Rule::Context(context) => {
                lower_context_token_layers(context, None, &mut theme.context_layers)?;
            }
            css::Rule::Custom(custom) if custom.name.eq_ignore_ascii_case("module") => {
                let module_id = parse_module_prelude(&custom.prelude)?;
                let block = custom
                    .block
                    .as_deref()
                    .ok_or_else(|| format!("@module '{module_id}' is missing a block"))?;
                let stylesheet =
                    css::parse_stylesheet(block, custom.block_base.unwrap_or(custom.span.start))
                        .map_err(|error| format!("{} at {:?}", error.message, error.span))?;
                // The block is parsed from its raw text, after the outer
                // stylesheet's URLs were rewritten, so it is rewritten here.
                let stylesheet = match asset_base {
                    Some(asset_base) => css::absolutize_stylesheet_urls(&stylesheet, asset_base),
                    None => stylesheet,
                };
                let mut module = theme.modules.remove(&module_id).unwrap_or_default();
                lower_theme_module_rules(&stylesheet.rules, &mut module)?;
                theme.modules.insert(module_id, module);
            }
            css::Rule::Custom(custom) => {
                return Err(format!(
                    "unsupported at-rule '@{}' at {:?}",
                    custom.name, custom.span
                ));
            }
        }
    }
    Ok(())
}

/// Lower one style rule into a scope's tokens, tag defaults and selector rules.
/// Global themes and `@module` blocks share this; only their at-rule policies
/// differ.
fn lower_scoped_style_rule(
    rule: &css::StyleRule,
    tokens: &mut HashMap<String, TokenValue>,
    defaults: &mut ThemeDefaults,
    rules: &mut Vec<ThemeStyleRule>,
) -> Result<(), String> {
    if let Some(selector) = rule
        .selectors
        .iter()
        .find(|selector| matches!(selector, css::Selector::Complex(..)))
    {
        return Err(format!(
            "theme selector `{selector}` uses a combinator at {:?}; themes style element \
             types, declared tokens and public parts, so target the element directly",
            rule.span
        ));
    }
    for selector in &rule.selectors {
        if is_root_selector(selector) {
            for declaration in &rule.declarations {
                let Some(token_name) = css_variable_to_token_name(&declaration.property) else {
                    continue;
                };
                tokens.insert(token_name, parse_token_value(&declaration.raw_value));
            }
            continue;
        }

        let component = match selector {
            css::Selector::Tag(tag) if tag == "node" => "base",
            css::Selector::Tag(tag) => tag.as_str(),
            _ => "",
        };
        let declarations = rule
            .declarations
            .iter()
            .map(|declaration| (declaration.property.clone(), declaration.raw_value.clone()))
            .collect::<ComponentDefaults>();
        if component.is_empty() {
            rules.push(ThemeStyleRule {
                selector: selector.clone(),
                declarations,
            });
        } else {
            defaults
                .components
                .entry(component.to_string())
                .or_default()
                .extend(declarations);
        }
    }
    Ok(())
}

fn lower_theme_module_rules(rules: &[css::Rule], module: &mut ThemeModule) -> Result<(), String> {
    for rule in rules {
        match rule {
            css::Rule::Style(style_rule) => lower_scoped_style_rule(
                style_rule,
                &mut module.tokens,
                &mut module.defaults,
                &mut module.rules,
            )?,
            css::Rule::Keyframes(_) => {
                return Err("keyframes are not supported inside @module".into());
            }
            css::Rule::Container(container) => {
                return Err(format!(
                    "unsupported at-rule '@container' at {:?}",
                    container.span
                ));
            }
            css::Rule::Context(context) => {
                lower_context_token_layers(context, None, &mut module.context_layers)?;
            }
            css::Rule::Custom(custom) => {
                return Err(format!(
                    "unsupported at-rule '@{}' at {:?}",
                    custom.name, custom.span
                ));
            }
        }
    }
    Ok(())
}

/// Lower a theme `@context` block: `:root` token declarations only, with
/// nested `@context` blocks adding their terms.
fn lower_context_token_layers(
    context: &css::ContextRule,
    outer: Option<&ContextCondition>,
    layers: &mut Vec<ContextTokenLayer>,
) -> Result<(), String> {
    let condition = match outer {
        Some(outer) => outer.intersect(&context.condition),
        None => context.condition.clone(),
    };
    for rule in &context.rules {
        match rule {
            css::Rule::Style(style) if style.selectors.iter().all(is_root_selector) => {
                let tokens = style
                    .declarations
                    .iter()
                    .filter_map(|declaration| {
                        Some((
                            declaration.property.clone(),
                            css_variable_to_token_name(&declaration.property)?,
                            parse_token_value(&declaration.raw_value),
                        ))
                    })
                    .collect::<Vec<_>>();
                if !tokens.is_empty() {
                    layers.push(ContextTokenLayer {
                        condition: condition.clone(),
                        tokens,
                    });
                }
            }
            css::Rule::Context(nested) => {
                lower_context_token_layers(nested, Some(&condition), layers)?;
            }
            _ => {
                return Err(format!(
                    "@context in a theme stylesheet holds only :root token declarations, at {:?}",
                    context.span
                ));
            }
        }
    }
    Ok(())
}

fn parse_module_prelude(prelude: &str) -> Result<String, String> {
    let prelude = prelude.trim();
    let Some(module_id) = prelude
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .or_else(|| {
            prelude
                .strip_prefix('\'')
                .and_then(|value| value.strip_suffix('\''))
        })
    else {
        return Err("@module requires a quoted module id".into());
    };
    if module_id.trim().is_empty() {
        return Err("@module requires a non-empty module id".into());
    }
    Ok(module_id.to_string())
}

fn is_root_selector(selector: &css::Selector) -> bool {
    matches!(selector, css::Selector::State(tag, state) if tag == "*" && state == "root")
}

fn css_variable_to_token_name(property: &str) -> Option<String> {
    let token = property.strip_prefix("--")?;
    if token.is_empty() {
        return None;
    }
    Some(css_custom_property_to_token_name(token))
}

fn css_custom_property_to_token_name(token: &str) -> String {
    if token.starts_with('@') {
        return token.to_string();
    }
    if token.starts_with("\\@") {
        return css_unescape(token);
    }
    let Some((group, rest)) = token.split_once('-') else {
        return token.to_string();
    };

    let rest = match group {
        "animation" => canonicalize_prefixed(
            rest,
            &["curves-bezier", "default", "duration", "opacity", "scale"],
        ),
        "border" => canonicalize_prefixed(rest, &["style", "width"]),
        "shadow" => canonicalize_prefixed(rest, &["colored", "umbra"]),
        "shape" => canonicalize_prefixed(rest, &["corner"]),
        "spacing" => canonicalize_prefixed(rest, &["inset"]),
        "state" => canonicalize_suffixed(rest, &["opacity"]),
        "icon" => canonicalize_prefixed(rest, &["size"]),
        "typography" => canonicalize_prefixed(
            rest,
            &[
                "family",
                "line-height",
                "scale-body-large",
                "scale-body-medium",
                "scale-body-small",
                "scale-display-large",
                "scale-display-medium",
                "scale-display-small",
                "scale-headline-large",
                "scale-headline-medium",
                "scale-headline-small",
                "scale-label-large",
                "scale-label-medium",
                "scale-label-small",
                "scale-title-large",
                "scale-title-medium",
                "scale-title-small",
                "size",
                "tracking",
                "weight",
            ],
        ),
        "color" | "elevation" | "radius" => rest.to_string(),
        _ => rest.replace('-', "."),
    };

    format!("{group}.{rest}")
}

fn canonicalize_prefixed(value: &str, prefixes: &[&str]) -> String {
    let mut prefixes = prefixes.to_vec();
    prefixes.sort_by_key(|prefix| std::cmp::Reverse(prefix.len()));
    for prefix in prefixes {
        if value == prefix {
            return prefix.to_string();
        }
        if let Some(rest) = value.strip_prefix(&format!("{prefix}-")) {
            return format!("{}.{}", prefix.replace('-', "."), rest);
        }
    }
    value.to_string()
}

fn canonicalize_suffixed(value: &str, suffixes: &[&str]) -> String {
    for suffix in suffixes {
        if let Some(rest) = value.strip_suffix(&format!("-{suffix}")) {
            return format!("{rest}.{suffix}");
        }
    }
    value.to_string()
}

fn parse_token_value(value: &str) -> TokenValue {
    match value {
        "true" => TokenValue::Bool(true),
        "false" => TokenValue::Bool(false),
        _ => value
            .parse::<f64>()
            .map(TokenValue::Number)
            .unwrap_or_else(|_| TokenValue::String(value.to_string())),
    }
}

/// Append `value` as identifier text, escaping every character an
/// identifier cannot hold literally.
fn push_css_escaped(output: &mut String, value: &str) {
    for c in value.chars() {
        if !(c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            output.push('\\');
        }
        output.push(c);
    }
}

/// Undo [`push_css_escaped`]: drop each backslash and keep the character it
/// escapes.
fn css_unescape(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => output.extend(chars.next()),
            c => output.push(c),
        }
    }
    output
}

/// Split `@scope/module.token.name` into the module ID and its local token.
///
/// Module IDs may themselves contain dots, so the longest known module ID
/// that prefixes the name wins; an unknown module falls back to the first dot.
fn split_explicit_module_token<'a>(
    modules: &HashMap<String, ThemeModule>,
    name: &'a str,
) -> Option<(&'a str, &'a str)> {
    if !name.starts_with('@') {
        return None;
    }

    let known = name
        .match_indices('.')
        .rev()
        .map(|(dot, _)| (&name[..dot], &name[dot + 1..]))
        .find(|(module_id, token_name)| !token_name.is_empty() && modules.contains_key(*module_id));
    let (module_id, token_name) = match known {
        Some(split) => split,
        None => name.split_once('.')?,
    };
    if module_id.is_empty() || token_name.is_empty() {
        return None;
    }
    Some((module_id, token_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme_with_tokens(tokens: &[(&str, &str)]) -> Theme {
        let mut theme = Theme::new("tokens", "Tokens");
        for (name, value) in tokens {
            theme.tokens.insert(
                (*name).to_string(),
                TokenValue::String((*value).to_string()),
            );
        }
        theme
    }

    #[test]
    fn module_token_references_qualify_to_the_authoring_module() {
        let mut theme = theme_with_tokens(&[("color.primary", "#111111")]);
        let mut deck = ThemeModule::default();
        deck.tokens
            .insert("deck.metal".into(), TokenValue::String("#123456".into()));
        theme.modules.insert("@mesh/deck".into(), deck);

        let qualified = theme
            .qualify_module_token_references(
                "@mesh/deck",
                "var( --deck-metal, var(--color-primary)) var(--deck-ink)",
            )
            .unwrap();
        assert_eq!(
            qualified,
            r"var( --\@mesh\/deck\.deck\.metal, var(--color-primary)) var(--deck-ink)"
        );
        assert_eq!(
            theme.resolve_token_value(r"--\@mesh\/deck\.deck\.metal"),
            Ok(Some(TokenValue::String("#123456".into())))
        );
        assert_eq!(
            theme.qualify_module_token_references("@mesh/deck", "var(--color-primary)"),
            None
        );
        assert_eq!(
            theme.qualify_module_token_references("@mesh/other", "var(--deck-metal)"),
            None
        );
    }

    #[test]
    fn scoped_tokens_resolve_for_module_ids_that_contain_dots() {
        let mut theme = Theme::new("tokens", "Tokens");
        let mut dotted = ThemeModule::default();
        dotted
            .tokens
            .insert("glass.tint".into(), TokenValue::String("#010203".into()));
        theme.modules.insert("@acme/panel.v2".into(), dotted);
        let mut plain = ThemeModule::default();
        plain
            .tokens
            .insert("v2.glass.tint".into(), TokenValue::String("#040506".into()));
        plain.tokens.insert(
            "glass.alias".into(),
            TokenValue::String("var(v2.glass.tint)".into()),
        );
        theme.modules.insert("@acme/panel".into(), plain);
        flatten_module_tokens_into(&mut theme.tokens, &theme.modules);

        assert_eq!(
            theme.token("@acme/panel.v2.glass.tint"),
            Some(&TokenValue::String("#010203".into()))
        );
        assert_eq!(
            theme.tokens().get("@acme/panel.v2.glass.tint"),
            Some(&TokenValue::String("#010203".into()))
        );
        assert_eq!(
            theme.resolve_token_value("@acme/panel.glass.alias"),
            Ok(Some(TokenValue::String("#040506".into())))
        );

        assert_eq!(
            split_explicit_module_token(&theme.modules, "@acme/other.glass.tint"),
            Some(("@acme/other", "glass.tint"))
        );

        apply_user_token_override(
            &mut theme,
            "@acme/panel.v2.glass.tint",
            TokenValue::String("#ffffff".into()),
            &ThemeProvenance::UserOverride,
        )
        .unwrap();
        assert_eq!(
            theme.modules["@acme/panel.v2"].tokens["glass.tint"],
            TokenValue::String("#ffffff".into())
        );
        assert_eq!(
            theme.modules["@acme/panel"].tokens["v2.glass.tint"],
            TokenValue::String("#040506".into())
        );
        theme
            .modules_mut()
            .get_mut("@acme/panel")
            .unwrap()
            .tokens
            .insert(
                "v2.glass.tint".into(),
                TokenValue::String("var(@acme/panel.v2.glass.tint)".into()),
            );
        assert_eq!(
            theme.resolve_token_value("@acme/panel.glass.alias"),
            Ok(Some(TokenValue::String("#ffffff".into())))
        );
    }

    #[test]
    fn alias_and_fallback_chains_are_bounded() {
        let chain = |length: usize| {
            let mut theme = Theme::new("tokens", "Tokens");
            for index in 0..length {
                let value = if index + 1 == length {
                    "#123456".to_string()
                } else {
                    format!("var(--chain-t{})", index + 1)
                };
                theme
                    .tokens
                    .insert(format!("chain.t{index}"), TokenValue::String(value));
            }
            theme
        };
        assert_eq!(
            chain(MAX_TOKEN_RESOLUTION_DEPTH)
                .resolve_token_value("chain.t0")
                .unwrap(),
            Some(TokenValue::String("#123456".into()))
        );
        assert_eq!(
            chain(5_000).resolve_token_value("chain.t0"),
            Err(ThemeTokenError::TooDeep(format!(
                "chain.t{MAX_TOKEN_RESOLUTION_DEPTH}"
            )))
        );

        let theme = theme_with_tokens(&[]);
        let mut nested = "red".to_string();
        for index in 0..5_000 {
            nested = format!("var(--missing-m{index}, {nested})");
        }
        assert!(matches!(
            theme.resolve_token_references(&nested),
            Err(ThemeTokenError::TooDeep(_))
        ));
    }

    #[test]
    fn a_failed_reference_recovered_by_a_fallback_leaves_no_false_cycle() {
        let theme = theme_with_tokens(&[
            ("color.broken", "var(--color-absent)"),
            (
                "color.pair",
                "var(--color-broken, blue) var(--color-broken, green)",
            ),
        ]);
        assert_eq!(
            theme.resolve_token_value("color.pair").unwrap(),
            Some(TokenValue::String("blue green".into()))
        );
    }

    #[test]
    fn two_var_references_are_not_one_alias() {
        let theme = theme_with_tokens(&[
            ("spacing.a", "1px"),
            ("spacing.b", "2px"),
            ("spacing.pair", "var(--spacing-a) var(--spacing-b)"),
        ]);
        assert_eq!(
            theme.resolve_token_value("spacing.pair").unwrap(),
            Some(TokenValue::String("1px 2px".into()))
        );
    }

    #[test]
    fn nested_var_fallbacks_are_resolved() {
        let theme = theme_with_tokens(&[("color.primary", "#123456")]);
        assert_eq!(
            theme
                .resolve_token_references("var(--color-missing, var(--color-primary))")
                .unwrap(),
            "#123456"
        );
    }

    #[test]
    fn bad_user_overrides_are_skipped_with_diagnostics() {
        let base = theme_with_tokens(&[("color.primary", "#000000")]);
        let overrides = HashMap::from([
            (
                "color-primary".to_string(),
                TokenValue::String("#ff6b00".into()),
            ),
            (
                "@not/installed.accent".to_string(),
                TokenValue::String("#ffffff".into()),
            ),
        ]);

        let composed =
            Theme::compose_layers(&base, &base, "pack", "dark", Vec::new(), &overrides).unwrap();

        assert_eq!(
            composed.token("color.primary"),
            Some(&TokenValue::String("#ff6b00".into()))
        );
        assert_eq!(composed.user_override_diagnostics().len(), 1);
        assert!(composed.user_override_diagnostics()[0].contains("@not/installed.accent"));
    }

    #[test]
    fn theme_css_keyframes_parse_into_sorted_stops() {
        let theme = parse_theme_css(
            "kf",
            "KF",
            r#"
            tooltip {
              animation: tooltip-enter 150ms ease-out;
            }
            @keyframes tooltip-enter {
              to { opacity: 1; transform: scale(1); animation-timing-function: ease-out; }
              from { opacity: 0; transform: scale(0.85); }
              25%, 75% { opacity: 0.5; }
            }
            "#,
        )
        .expect("theme css parses");

        let stops = theme
            .keyframe_stops("tooltip-enter")
            .expect("keyframes stored");
        assert_eq!(
            stops.iter().map(|s| s.offset).collect::<Vec<_>>(),
            vec![0.0, 0.25, 0.75, 1.0]
        );
        assert_eq!(
            stops[0].declarations.get("transform").map(String::as_str),
            Some("scale(0.85)")
        );
        assert_eq!(stops[3].easing.as_deref(), Some("ease-out"));
        assert_eq!(
            stops[1].declarations.get("opacity").map(String::as_str),
            Some("0.5")
        );
        // The keyframes rule must not leak into component defaults.
        assert!(
            theme
                .component_defaults("@keyframes tooltip-enter")
                .is_none()
        );
        assert_eq!(
            theme
                .component_defaults("tooltip")
                .and_then(|d| d.get("animation"))
                .map(String::as_str),
            Some("tooltip-enter 150ms ease-out")
        );
    }

    #[test]
    fn theme_css_keeps_supported_state_rules_for_the_shared_matcher() {
        let theme = parse_theme_css(
            "selectors",
            "Selectors",
            r#"
            button:hover { color: var(--color-primary); }
            .warning { color: #f00; }
            "#,
        )
        .expect("restricted selectors parse");

        assert_eq!(theme.style_rules().len(), 2);
        assert!(matches!(
            &theme.style_rules()[0].selector,
            css::Selector::State(_, state) if state == "hover"
        ));
        assert!(matches!(
            &theme.style_rules()[1].selector,
            css::Selector::Class(class) if class == "warning"
        ));
    }

    #[test]
    fn theme_css_rejects_combinators_at_top_level_and_in_module_blocks() {
        for source in [
            ".bar .item { color: #fff; }",
            "@module \"@mesh/clock\" { .a > .b { color: #fff; } }",
        ] {
            let error = parse_theme_css("bad", "Bad", source).unwrap_err();
            assert!(error.contains("uses a combinator"), "{source}: {error}");
        }
    }

    #[test]
    fn theme_css_rejects_unterminated_comments_and_trailing_text() {
        assert!(parse_theme_css("bad", "Bad", "/* unfinished").is_err());
        assert!(parse_theme_css("bad", "Bad", "button { color: #fff; } trailing").is_err());
        assert!(parse_theme_css("bad", "Bad", "button { color: \"unterminated; }").is_err());
    }

    #[test]
    fn explicit_module_token_lookup_reads_module_subtree() {
        let theme = parse_theme(
            r##"{
              "id": "scoped",
              "name": "Scoped",
              "tokens": {
                "color.primary": "#000000"
              },
              "modules": {
                "@mesh/weather": {
                  "tokens": {
                    "weather.color.sunny": "#f6b73c"
                  }
                }
              }
            }"##,
        )
        .expect("theme parses");

        assert_eq!(
            theme
                .token("@mesh/weather.weather.color.sunny")
                .map(ToString::to_string),
            Some("#f6b73c".into())
        );
        assert!(theme.token("weather.color.sunny").is_none());
    }

    #[test]
    fn legacy_default_shell_animation_tokens_are_extracted_into_base_transition() {
        let theme = parse_theme(
            r##"{
              "id": "legacy",
              "name": "Legacy",
              "tokens": {
                "color.primary": "#000000",
                "animation.duration.fast": 90.0,
                "animation.default.border-radius": "border-radius 90ms ease-out",
                "animation.default.opacity": "opacity 90ms ease-out"
              }
            }"##,
        )
        .expect("legacy theme parses");

        assert!(theme.token("animation.default.opacity").is_none());
        assert_eq!(
            theme
                .component_defaults("base")
                .and_then(|defaults| defaults.get("transition"))
                .map(String::as_str),
            Some("border-radius 90ms ease-out, opacity 90ms ease-out")
        );
        assert!(
            theme
                .component_defaults("base")
                .is_none_or(|defaults| !defaults.contains_key("opacity"))
        );
        assert!(theme.token("animation.duration.fast").is_some());
    }

    #[test]
    fn explicit_base_component_defaults_are_preserved() {
        let theme = parse_theme(
            r##"{
              "id": "separated",
              "name": "Separated",
              "tokens": {
                "animation.duration.fast": 90.0
              },
              "defaults": {
                "components": {
                  "base": {
                    "transition": "all var(--animation-duration-fast) ease-out"
                  }
                }
              }
            }"##,
        )
        .expect("separated theme parses");

        assert_eq!(
            theme
                .component_defaults("base")
                .and_then(|defaults| defaults.get("transition"))
                .map(String::as_str),
            Some("all var(--animation-duration-fast) ease-out")
        );
        assert!(theme.token("animation.default.hover").is_none());
    }

    #[test]
    fn css_theme_parses_tokens_and_component_defaults() {
        let theme = parse_theme_css(
            "css-theme",
            "CSS Theme",
            r#"
            :root {
              --color-on-primary: #ffffff;
              --typography-size-md: 14;
              --feature-enabled: true;
            }

            node {
              color: var(--color-on-primary);
            }

            button {
              border-radius: var(--radius-md);
            }
            "#,
        )
        .expect("css theme parses");

        assert_eq!(
            theme.token("color.on-primary").map(ToString::to_string),
            Some("#ffffff".into())
        );
        assert_eq!(
            theme.token("typography.size.md").map(ToString::to_string),
            Some("14".into())
        );
        assert_eq!(
            theme.token("feature.enabled").map(ToString::to_string),
            Some("true".into())
        );
        assert_eq!(
            theme
                .component_defaults("base")
                .and_then(|defaults| defaults.get("color"))
                .map(String::as_str),
            Some("var(--color-on-primary)")
        );
        assert_eq!(
            theme
                .component_defaults("button")
                .and_then(|defaults| defaults.get("border-radius"))
                .map(String::as_str),
            Some("var(--radius-md)")
        );
    }

    #[test]
    fn theme_token_aliases_resolve_transitively_and_keep_scalar_types() {
        let mut theme = Theme::new("aliases", "Aliases");
        theme.tokens_mut().extend([
            ("color.primary".into(), TokenValue::String("#123456".into())),
            (
                "color.accent".into(),
                TokenValue::String("var(--color-primary)".into()),
            ),
            ("spacing.small".into(), TokenValue::Number(8.0)),
            (
                "spacing.medium".into(),
                TokenValue::String("var(--spacing-small)".into()),
            ),
            (
                "animation.curves.bezier.emphasized-decelerate".into(),
                TokenValue::String("cubic-bezier(0.05, 0.7, 0.1, 1)".into()),
            ),
        ]);

        assert!(matches!(
            theme.resolve_token_value("color.accent"),
            Ok(Some(TokenValue::String(value))) if value == "#123456"
        ));
        assert!(matches!(
            theme.resolve_token_value("spacing.medium"),
            Ok(Some(TokenValue::Number(value))) if value == 8.0
        ));
        assert_eq!(
            theme
                .resolve_token_references(
                    "linear-gradient(var(--color-accent), var(--color-primary))"
                )
                .expect("aliases resolve"),
            "linear-gradient(#123456, #123456)"
        );
        assert_eq!(
            theme
                .resolve_token_references("var(--animation-curves-bezier-emphasized-decelerate)")
                .expect("hyphenated animation token resolves"),
            "cubic-bezier(0.05, 0.7, 0.1, 1)"
        );
        assert!(matches!(
            theme.resolve_token_value("animation.curves.bezier.emphasized-decelerate"),
            Ok(Some(TokenValue::String(value))) if value == "cubic-bezier(0.05, 0.7, 0.1, 1)"
        ));
    }

    #[test]
    fn theme_token_alias_cycles_are_reported_with_the_cycle_path() {
        let mut theme = Theme::new("cycles", "Cycles");
        theme.tokens_mut().extend([
            (
                "color.one".into(),
                TokenValue::String("var(--color-two)".into()),
            ),
            (
                "color.two".into(),
                TokenValue::String("var(--color-one)".into()),
            ),
        ]);

        let error = theme
            .resolve_token_value("color.one")
            .expect_err("cycle must be rejected");
        assert!(matches!(error, ThemeTokenError::Cycle(path) if path
            .iter()
            .map(String::as_str)
            .eq(["color.one", "color.two", "color.one"])));
    }

    #[test]
    fn css_theme_preserves_component_default_declaration_order() {
        let theme = parse_theme_css(
            "css-theme",
            "CSS Theme",
            r#"
            button {
              background: #000000;
              background-color: #112233;
              color: #ffffff;
            }
            "#,
        )
        .expect("css theme parses");

        let defaults = theme
            .component_defaults("button")
            .expect("button defaults parsed");
        let properties = defaults
            .iter()
            .map(|(property, _)| property.as_str())
            .collect::<Vec<_>>();
        assert_eq!(properties, vec!["background", "background-color", "color"]);
    }

    #[test]
    fn css_theme_moves_duplicate_component_default_to_latest_position() {
        let theme = parse_theme_css(
            "css-theme",
            "CSS Theme",
            r#"
            button {
              background-color: #000000;
              background: #112233;
              background-color: #445566;
            }
            "#,
        )
        .expect("css theme parses");

        let defaults = theme
            .component_defaults("button")
            .expect("button defaults parsed");
        let declarations = defaults
            .iter()
            .map(|(property, value)| (property.as_str(), value.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            declarations,
            vec![("background", "#112233"), ("background-color", "#445566")]
        );
    }

    #[test]
    fn css_theme_does_not_interpret_double_dash_as_token_separator() {
        let theme = parse_theme_css(
            "css-theme",
            "CSS Theme",
            r#"
            :root {
              --color--on-primary: #ffffff;
            }
            "#,
        )
        .expect("css theme parses");

        assert!(theme.token("color.on-primary").is_none());
        assert_eq!(
            theme.token("color.-on-primary").map(ToString::to_string),
            Some("#ffffff".into())
        );
    }

    #[test]
    fn css_theme_parses_module_scoped_contributions() {
        let theme = parse_theme_css(
            "css-theme",
            "CSS Theme",
            r#"
            :root {
              --color-primary: #000000;
            }

            @module "@mesh/weather" {
              :root {
                --weather-color-sunny: #f6b73c;
              }

              node {
                color: var(--weather-color-sunny);
              }

              weather-chip {
                background: var(--weather-color-sunny);
              }
            }
            "#,
        )
        .expect("css theme parses");

        assert_eq!(
            theme
                .token("@mesh/weather.weather.color.sunny")
                .map(ToString::to_string),
            Some("#f6b73c".into())
        );
        assert_eq!(
            theme
                .module_component_defaults("@mesh/weather", "base")
                .and_then(|defaults| defaults.get("color"))
                .map(String::as_str),
            Some("var(--weather-color-sunny)")
        );
        assert_eq!(
            theme
                .module_component_defaults("@mesh/weather", "weather-chip")
                .and_then(|defaults| defaults.get("background"))
                .map(String::as_str),
            Some("var(--weather-color-sunny)")
        );
    }

    #[test]
    fn global_and_module_scopes_lower_style_rules_identically() {
        let rules = r#"
            :root { --chip-color-fill: #111; --chip-color-fill: #222; }
            node, .card { color: red; }
            .card:hover { color: blue; color: green; }
            chip { padding: 4px; }
            chip { padding: 6px; margin: 1px; }
        "#;
        let global = parse_theme_css("global", "Global", rules).unwrap();
        let scoped = parse_theme_css(
            "scoped",
            "Scoped",
            &format!(r#"@module "@test/chip" {{ {rules} }}"#),
        )
        .unwrap();
        let module = &scoped.modules["@test/chip"];
        assert_eq!(global.tokens(), &module.tokens);
        assert_eq!(
            global.tokens.get("chip.color.fill").map(ToString::to_string),
            Some("#222".into())
        );
        assert_eq!(
            global.defaults.components, module.defaults.components,
            "tag defaults merge later declarations over earlier ones"
        );
        let selectors = |rules: &[ThemeStyleRule]| {
            rules
                .iter()
                .map(|rule| (rule.selector.to_string(), rule.declarations.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(selectors(&global.rules), selectors(&module.rules));
        assert_eq!(
            selectors(&module.rules)
                .iter()
                .map(|(selector, _)| selector.as_str())
                .collect::<Vec<_>>(),
            [".card", ".card:hover"]
        );
        let nested = r#"@module "@test/chip" { @module "@test/other" { chip { color: red; } } }"#;
        assert!(parse_theme_css("nested", "Nested", nested).is_err());
        let keyframes = r#"@module "@test/chip" { @keyframes pulse { from { opacity: 0; } } }"#;
        assert!(parse_theme_css("keyframes", "Keyframes", keyframes).is_err());
    }

    #[test]
    fn shipped_default_css_theme_exposes_expected_tokens() {
        let theme = default_theme();

        assert_eq!(theme.id, "tokyo-night");
        assert_eq!(
            theme
                .token("color.surface-container")
                .map(ToString::to_string),
            Some("#24283b".into())
        );
        assert_eq!(
            theme.token("color.on-surface").map(ToString::to_string),
            Some("#c0caf5".into())
        );
        let transition = theme
            .component_defaults("base")
            .and_then(|defaults| defaults.get("transition"))
            .expect("base transition default");
        assert!(
            transition.contains(
                "background-color var(--animation-duration-short) var(--animation-curves-bezier-standard)"
            )
        );
        assert!(
            transition.contains(
                "transform var(--animation-duration-short) var(--animation-curves-bezier-emphasized-decelerate)"
            )
        );
    }

    #[test]
    fn shipped_default_css_theme_owns_primitive_styles() {
        let theme = embedded_default_theme();

        let base = theme.component_defaults("base").expect("base defaults");
        assert_eq!(base.get("padding").map(String::as_str), Some("0"));
        assert_eq!(
            base.get("background").map(String::as_str),
            Some("transparent")
        );
        assert_eq!(
            base.get("color").map(String::as_str),
            Some("var(--color-on-surface)")
        );

        let row = theme.component_defaults("row").expect("row defaults");
        assert_eq!(row.get("padding").map(String::as_str), Some("0"));
        assert_eq!(row.get("gap").map(String::as_str), Some("8"));
        assert_eq!(row.get("width").map(String::as_str), Some("fit"));

        let button = theme.component_defaults("button").expect("button defaults");
        assert_eq!(button.get("padding").map(String::as_str), Some("10"));
        assert_eq!(
            button.get("background").map(String::as_str),
            Some("#2f334d")
        );
    }

    #[test]
    fn resolved_aliases_share_snapshot_storage_and_detach_on_mutation() {
        let mut theme = Theme::new("aliases", "Aliases");
        theme.tokens_mut().extend([
            ("base".into(), TokenValue::Number(12.0)),
            ("alias".into(), TokenValue::String("var(--base)".into())),
        ]);
        assert_eq!(
            theme.resolve_token_value("alias"),
            Ok(Some(TokenValue::Number(12.0)))
        );
        let old = theme.clone();
        assert!(Arc::ptr_eq(&theme.resolved_tokens, &old.resolved_tokens));
        theme
            .tokens_mut()
            .insert("base".into(), TokenValue::Bool(true));
        assert!(!Arc::ptr_eq(&theme.resolved_tokens, &old.resolved_tokens));
        assert_eq!(
            theme.resolve_token_value("alias"),
            Ok(Some(TokenValue::Bool(true)))
        );
        assert_eq!(
            old.resolve_token_value("alias"),
            Ok(Some(TokenValue::Number(12.0)))
        );
        let serialized = serde_json::to_string(&theme).unwrap();
        assert!(!serialized.contains("resolved_tokens"));
        let restored: Theme = serde_json::from_str(&serialized).unwrap();
        assert!(restored.resolved_tokens.read().unwrap().is_empty());
        assert_eq!(
            restored.resolve_token_value("alias"),
            theme.resolve_token_value("alias")
        );
    }

    #[test]
    fn resolved_alias_cache_preserves_root_diagnostics_and_bounds_missing_names() {
        let mut theme = theme_with_tokens(&[
            ("a", "var(--b)"),
            ("b", "var(--a)"),
            ("fallback", "var(--missing, 8)"),
            ("missing-alias", "var(--missing)"),
            ("malformed", "var("),
        ]);
        for name in ["a", "b", "fallback", "missing-alias", "malformed"] {
            let expected = theme.resolve_named_token(name, &mut TokenTrail::default()).map(Some);
            assert_eq!(theme.resolve_token_value(name), expected);
            assert_eq!(theme.resolve_token_value(name), expected);
        }
        for index in 0..1000 {
            assert_eq!(
                theme.resolve_token_value(&format!("absent.{index}")),
                Ok(None)
            );
        }
        assert_eq!(theme.resolved_tokens.read().unwrap().len(), 5);
        theme
            .tokens_mut()
            .insert("b".into(), TokenValue::Number(4.0));
        assert_eq!(
            theme.resolve_token_value("a"),
            Ok(Some(TokenValue::Number(4.0)))
        );
    }

    #[test]
    fn generated_token_removal_and_replacement_invalidate_aliases() {
        let mut theme = theme_with_tokens(&[("alias", "var(--generated.size)")]);
        theme.set_token(
            "generated.size",
            TokenValue::Number(8.0),
            ThemeProvenance::BaseRecovery,
        );
        assert_eq!(
            theme.resolve_token_value("alias"),
            Ok(Some(TokenValue::Number(8.0)))
        );
        assert!(theme.remove_tokens_with_prefix("generated."));
        assert!(matches!(
            theme.resolve_token_value("alias"),
            Err(ThemeTokenError::Missing(_))
        ));
        theme.set_token(
            "generated.size",
            TokenValue::Number(16.0),
            ThemeProvenance::BaseRecovery,
        );
        assert_eq!(
            theme.resolve_token_value("alias"),
            Ok(Some(TokenValue::Number(16.0)))
        );
    }

    #[test]
    fn resolved_module_aliases_invalidate_with_module_mutation() {
        let mut theme = theme_with_tokens(&[("alias", "var(--@mesh/example-panel.size)")]);
        theme
            .modules_mut()
            .entry("@mesh/example-panel".into())
            .or_default()
            .tokens
            .insert("size".into(), TokenValue::Number(8.0));
        assert_eq!(
            theme.resolve_token_value("alias"),
            Ok(Some(TokenValue::Number(8.0)))
        );
        theme
            .modules_mut()
            .get_mut("@mesh/example-panel")
            .unwrap()
            .tokens
            .insert("size".into(), TokenValue::Number(16.0));
        assert_eq!(
            theme.resolve_token_value("alias"),
            Ok(Some(TokenValue::Number(16.0)))
        );
    }

    #[test]
    fn recovery_theme_edits_stay_local_to_the_surface() {
        let mut surface = default_theme();
        let other = default_theme();
        assert!(std::ptr::eq(surface.tokens(), other.tokens()));
        surface.tokens_mut().clear();
        surface.keyframes.clear();
        surface.set_render_metadata("custom", "light", "normal");
        let fresh = default_theme();
        assert!(!fresh.tokens().is_empty());
        assert_eq!(fresh.revision(), other.revision());
        assert_eq!(
            serde_json::to_value(&fresh).unwrap(),
            serde_json::to_value(&other).unwrap()
        );
    }

    #[test]
    fn captured_theme_shares_collections_until_each_is_edited() {
        let mut theme = Theme::new("snapshot", "Snapshot");
        theme.tokens_mut().insert("gap".into(), TokenValue::Number(8.0));
        theme.modules_mut().insert("@mesh/card".into(), ThemeModule::default());
        let captured = theme.clone();
        let original = serde_json::to_value(&captured).unwrap();
        assert!(original["tokens"].is_object());
        assert!(original["rules"].is_array());
        assert!(std::ptr::eq(theme.tokens(), captured.tokens()));
        assert!(std::ptr::eq(theme.defaults(), captured.defaults()));
        assert!(std::ptr::eq(theme.modules(), captured.modules()));

        theme.tokens_mut().clear();
        assert!(!std::ptr::eq(theme.tokens(), captured.tokens()));
        assert!(std::ptr::eq(theme.modules(), captured.modules()));
        theme.modules_mut().clear();
        theme.defaults_mut().components.insert("row".into(), ComponentDefaults::new());
        assert!(!std::ptr::eq(theme.defaults(), captured.defaults()));
        assert_eq!(serde_json::to_value(&captured).unwrap(), original);
        let restored: Theme = serde_json::from_value(original).unwrap();
        assert_eq!(restored.tokens(), captured.tokens());
        assert!(restored.modules().contains_key("@mesh/card"));
    }

    #[test]
    fn style_revision_is_shared_by_clones_and_advanced_by_mutation() {
        let mut theme = Theme::new("revision-test", "Revision test");
        let initial = theme.revision();
        assert_eq!(theme.clone().revision(), initial);

        theme
            .tokens_mut()
            .insert("color.primary".into(), TokenValue::String("#112233".into()));
        let after_tokens = theme.revision();
        assert_ne!(after_tokens, initial);

        theme
            .defaults_mut()
            .components
            .insert("button".into(), ComponentDefaults::new());
        let after_defaults = theme.revision();
        assert_ne!(after_defaults, after_tokens);

        theme
            .modules_mut()
            .insert("@mesh/example".into(), ThemeModule::default());
        assert_ne!(theme.revision(), after_defaults);
    }

    #[test]
    fn theme_engine_publishes_immutable_snapshots_and_rejects_ambiguous_ids() {
        let mut engine = ThemeEngine::new(Theme::new("active", "Active"));
        assert!(matches!(
            engine.register_theme(Theme::new("active", "Duplicate active")),
            Err(ThemeError::DuplicateIdentity(identity)) if identity == "active"
        ));
        engine
            .register_theme(Theme::new("pack", "Pack"))
            .expect("first pack registration succeeds");
        assert!(matches!(
            engine.register_theme(Theme::new(" pack ", "Ambiguous pack")),
            Err(ThemeError::DuplicateIdentity(identity)) if identity == "pack"
        ));

        let previous = engine.active_snapshot().clone();
        engine.update_active(|theme| {
            theme.set_token(
                "color.primary",
                TokenValue::String("#123456".into()),
                ThemeProvenance::UserOverride,
            );
        });

        assert!(previous.tokens.get("color.primary").is_none());
        assert_eq!(
            engine.active_snapshot().tokens.get("color.primary"),
            Some(&TokenValue::String("#123456".into()))
        );
        assert_ne!(previous.revision, engine.active_snapshot().revision);
    }

    #[test]
    fn merged_module_rules_record_provenance_at_their_final_index() {
        let layer = |css: &str| {
            parse_theme_css("layer", "Layer", css)
                .expect("theme layer")
                .modules
                .remove("@mesh/bar")
                .expect("module block")
        };
        let first = layer(r#"@module "@mesh/bar" { .edge { color: #111; } }"#);
        let second = layer(r#"@module "@mesh/bar" { .edge { opacity: 0.5; } }"#);
        let pack = ThemeProvenance::ThemePack {
            id: "pack".into(),
            mode: "dark".into(),
        };
        let mut target = ThemeModule::default();
        let mut provenance = BTreeMap::new();
        merge_theme_module("@mesh/bar", &mut target, &first, &mut provenance, &pack);
        merge_theme_module(
            "@mesh/bar",
            &mut target,
            &second,
            &mut provenance,
            &ThemeProvenance::UserOverride,
        );

        assert_eq!(target.rules.len(), 2);
        assert_eq!(provenance.get("rules.module:@mesh/bar.0.color"), Some(&pack));
        assert_eq!(
            provenance.get("rules.module:@mesh/bar.1.opacity"),
            Some(&ThemeProvenance::UserOverride)
        );
        assert_eq!(provenance.get("rules.module:@mesh/bar.0.opacity"), None);
    }

    #[test]
    fn theme_composer_applies_layers_with_scoped_provenance() {
        let mut base = Theme::new("recovery", "Recovery");
        base.tokens_mut()
            .insert("color.primary".into(), TokenValue::String("#000".into()));

        let mut pack = Theme::new("pack", "Pack");
        pack.tokens_mut()
            .insert("color.primary".into(), TokenValue::String("#111".into()));
        pack.tokens_mut()
            .insert("color.surface".into(), TokenValue::String("#fff".into()));

        let mut module = ThemeModule::default();
        module
            .tokens
            .insert("color.accent".into(), TokenValue::String("#f00".into()));
        let mut user = HashMap::new();
        user.insert("color.surface".into(), TokenValue::String("#eee".into()));
        user.insert(
            "@mesh/weather.color.accent".into(),
            TokenValue::String("#0f0".into()),
        );

        let composed = Theme::compose_layers(
            &base,
            &pack,
            "@mesh/pack:default",
            "dark",
            [ThemeModuleLayer {
                module_id: "@mesh/weather".into(),
                module,
                families: Vec::new(),
            }],
            &user,
        )
        .expect("theme composition succeeds");

        assert_eq!(composed.token("color.primary").unwrap().to_string(), "#111");
        assert_eq!(composed.token("color.surface").unwrap().to_string(), "#eee");
        assert_eq!(
            composed
                .token("@mesh/weather.color.accent")
                .unwrap()
                .to_string(),
            "#0f0"
        );
        assert_eq!(
            composed.provenance_for("color.primary"),
            Some(&ThemeProvenance::ThemePack {
                id: "@mesh/pack:default".into(),
                mode: "dark".into(),
            })
        );
        assert_eq!(
            composed.provenance_for("@mesh/weather.color.accent"),
            Some(&ThemeProvenance::UserOverride)
        );
    }

    #[test]
    fn omitted_contract_roles_take_defaults_resolved_against_the_pack() {
        let pack = parse_theme_css(
            "pack",
            "Pack",
            ":root { --color-primary: #123456; --animation-lift-hover: -2px; }",
        )
        .unwrap();
        let composed = Theme::compose_layers(
            &default_theme(),
            &pack,
            "@mesh/pack:pack",
            "dark",
            [],
            &HashMap::new(),
        )
        .unwrap();
        assert_eq!(
            composed
                .resolve_token_value("--color-focus-ring")
                .unwrap()
                .unwrap()
                .to_string(),
            "#123456"
        );
        assert_eq!(
            composed.provenance_for("color.focus-ring"),
            Some(&ThemeProvenance::ContractDefault)
        );
        assert_eq!(
            composed.token("animation.lift-hover").unwrap().to_string(),
            "-2px"
        );
        assert!(default_theme().token("color.focus-ring").is_some());
    }

    #[test]
    fn theme_module_blocks_tune_module_and_family_tokens() {
        let pack = parse_theme_css(
            "pack",
            "Pack",
            r#":root { --color-outline: #444; }
            @module "@mesh/bar" { :root { --bar-color-edge: #f0f; } }
            @module "@mesh/material" { :root { --glass-color-rim: #0ff; } }"#,
        )
        .unwrap();
        let declared = |tokens: &[(&str, &str)]| ThemeModule {
            tokens: tokens
                .iter()
                .map(|(name, value)| ((*name).into(), TokenValue::String((*value).into())))
                .collect(),
            ..ThemeModule::default()
        };
        let layers = [
            ThemeModuleLayer {
                module_id: "@mesh/material".into(),
                module: declared(&[
                    ("glass.color.rim", "var(--color-outline)"),
                    ("glass.color.hover", "var(--color-outline)"),
                ]),
                families: Vec::new(),
            },
            ThemeModuleLayer {
                module_id: "@mesh/bar".into(),
                module: declared(&[
                    ("bar.color.edge", "var(--color-outline)"),
                    ("glass.color.hover", "#111"),
                ]),
                families: vec!["@mesh/material".into()],
            },
        ];
        let composed = Theme::compose_layers(
            &default_theme(),
            &pack,
            "@mesh/pack:pack",
            "dark",
            layers,
            &HashMap::new(),
        )
        .unwrap();
        let module_token =
            |module: &str, token: &str| composed.modules()[module].tokens[token].to_string();
        assert_eq!(module_token("@mesh/bar", "bar.color.edge"), "#f0f");
        assert_eq!(module_token("@mesh/material", "glass.color.rim"), "#0ff");
        assert_eq!(module_token("@mesh/bar", "glass.color.rim"), "#0ff");
        assert_eq!(module_token("@mesh/bar", "glass.color.hover"), "#111");
        assert_eq!(
            composed.provenance_for("@mesh/bar.bar.color.edge"),
            Some(&ThemeProvenance::ThemePack {
                id: "@mesh/pack:pack".into(),
                mode: "dark".into(),
            })
        );
        assert_eq!(
            composed.provenance_for("@mesh/bar.glass.color.hover"),
            Some(&ThemeProvenance::ModuleContribution {
                module_id: "@mesh/bar".into(),
            })
        );
    }

    #[test]
    fn user_overrides_of_family_tokens_reach_family_consumers() {
        let pack = parse_theme_css(
            "pack",
            "Pack",
            r#"@module "@mesh/material" { :root { --glass-backdrop-panel: blur(4px); } }"#,
        )
        .unwrap();
        let declared = |tokens: &[(&str, &str)]| ThemeModule {
            tokens: tokens
                .iter()
                .map(|(name, value)| ((*name).into(), TokenValue::String((*value).into())))
                .collect(),
            ..ThemeModule::default()
        };
        let layers = [
            ThemeModuleLayer {
                module_id: "@mesh/material".into(),
                module: declared(&[("glass.backdrop.panel", "blur(26px)")]),
                families: Vec::new(),
            },
            ThemeModuleLayer {
                module_id: "@mesh/settings".into(),
                module: ThemeModule::default(),
                families: vec!["@mesh/material".into()],
            },
        ];
        let overrides = HashMap::from([(
            "@mesh/material.glass.backdrop.panel".to_string(),
            TokenValue::String("blur(12px) refract(6px 4px)".into()),
        )]);
        let composed = Theme::compose_layers(
            &default_theme(),
            &pack,
            "@mesh/pack:pack",
            "dark",
            layers,
            &overrides,
        )
        .unwrap();
        assert!(composed.user_override_diagnostics().is_empty());
        for module in ["@mesh/material", "@mesh/settings"] {
            assert_eq!(
                composed.modules()[module].tokens["glass.backdrop.panel"].to_string(),
                "blur(12px) refract(6px 4px)",
                "{module}"
            );
        }
        assert_eq!(
            composed.provenance_for("@mesh/settings.glass.backdrop.panel"),
            Some(&ThemeProvenance::UserOverride)
        );
    }

    #[test]
    fn module_targets_separate_hooks_from_internal_selectors() {
        let targets = theme_module_targets(
            r#"@module "@mesh/bar" {
                :root { --bar-color-edge: #f0f; }
                button { border-radius: 4px; }
                button:hover { opacity: 0.9; }
                .pill:hover { opacity: 0.8; }
                #clock { color: red; }
            }"#,
        )
        .unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].module_id, "@mesh/bar");
        assert_eq!(
            targets[0].tokens.iter().collect::<Vec<_>>(),
            ["bar.color.edge"]
        );
        assert!(targets[0].elements.contains("button"));
        assert_eq!(targets[0].internal_selectors, [".pill:hover", "#clock"]);
    }

    fn catalog_descriptor(owner: &str, local: &str) -> ThemePackDescriptor {
        ThemePackDescriptor::new(
            format!("{owner}:{local}"),
            owner,
            local,
            None,
            format!("/modules/{owner}"),
            [("dark".into(), "theme.css".into())],
            None,
        )
        .expect("descriptor is valid")
    }

    fn extends_fixture(name: &str, files: &[(&str, &str, &str)]) -> (PathBuf, ThemeCatalog) {
        let root = std::env::temp_dir().join(format!(
            "mesh-theme-extends-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let mut descriptors = Vec::new();
        for (local, extends, css) in files {
            let dir = root.join(local);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("theme.css"), css).unwrap();
            let owner = format!("@t/{local}");
            descriptors.push(
                ThemePackDescriptor::new(
                    format!("{owner}:{local}"),
                    owner,
                    *local,
                    None,
                    dir,
                    [("dark".into(), "theme.css".into())],
                    None,
                )
                .unwrap()
                .with_extends((!extends.is_empty()).then(|| extends.to_string()))
                .unwrap(),
            );
        }
        (root, ThemeCatalog::from_descriptors(descriptors).unwrap())
    }

    #[test]
    fn an_extending_theme_composes_over_its_base() {
        let (root, catalog) = extends_fixture(
            "compose",
            &[
                (
                    "base",
                    "",
                    ":root { --color-primary: #111111; --spacing-md: 8; }\n\
                     button { padding: 10; background: var(--color-primary); }\n\
                     slider::thumb { background: #000000; }\n\
                     @module \"@t/widget\" { :root { --widget-fill: #222222; --widget-rim: #333333; } }",
                ),
                (
                    "nord",
                    "@t/base:base",
                    ":root { --color-primary: #88c0d0; }\n\
                     button { padding: 12; }\n\
                     @module \"@t/widget\" { :root { --widget-fill: #444444; } }",
                ),
            ],
        );
        assert_eq!(
            catalog
                .lineage("@t/nord:nord")
                .iter()
                .map(|descriptor| descriptor.id.as_str())
                .collect::<Vec<_>>(),
            ["@t/base:base", "@t/nord:nord"]
        );
        let pack = catalog.load_pack("@t/nord:nord", "dark").unwrap();
        assert_eq!(pack.id, "@t/nord:nord");
        let token = |name: &str| pack.resolve_token_value(name).unwrap().map(|value| value.to_string());
        assert_eq!(token("color.primary").as_deref(), Some("#88c0d0"));
        assert_eq!(token("spacing.md").as_deref(), Some("8"));
        assert_eq!(token("@t/widget.widget.fill").as_deref(), Some("#444444"));
        assert_eq!(token("@t/widget.widget.rim").as_deref(), Some("#333333"));
        let button = pack.component_defaults("button").unwrap();
        assert_eq!(button.get("padding").map(String::as_str), Some("12"));
        assert_eq!(
            button.get("background").map(String::as_str),
            Some("var(--color-primary)"),
            "the base's element rules reach the derived theme and resolve against its roles"
        );
        assert_eq!(pack.style_rules().len(), 1);

        let composed = Theme::compose_layers(
            &default_theme(),
            &pack,
            "@t/nord:nord",
            "dark",
            Vec::new(),
            &HashMap::new(),
        )
        .unwrap();
        let from = |pack: &str| ThemeProvenance::ThemePack {
            id: pack.into(),
            mode: "dark".into(),
        };
        assert_eq!(composed.provenance_for("color.primary"), Some(&from("@t/nord:nord")));
        assert_eq!(composed.provenance_for("spacing.md"), Some(&from("@t/base:base")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn loading_a_pack_answers_its_module_targets() {
        let css = ":root { --color-primary: #123123; }\n\
                   @module \"@t/targets\" { :root { --widget-fill: #222222; } button { padding: 3; } }";
        let (root, catalog) = extends_fixture("targets", &[("solo", "", css)]);
        assert!(ModuleTargetMemo::get(css).is_none());
        catalog.load_pack("@t/solo:solo", "dark").unwrap();
        let loaded = ModuleTargetMemo::get(css).expect("the pack's parse is kept");
        let fresh = parse_theme_css("module-targets", "Module targets", css).unwrap();
        assert_eq!(*loaded, module_targets(&fresh));
        assert_eq!(loaded[0].module_id, "@t/targets");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_reloaded_pack_shares_its_parse_until_a_layer_changes() {
        let (root, catalog) = extends_fixture(
            "memo",
            &[
                ("base", "", ":root { --spacing-md: 8; }"),
                ("nord", "@t/base:base", ":root { --spacing-sm: 4; }"),
            ],
        );
        let load = || catalog.load_pack("@t/nord:nord", "dark").unwrap();
        let first = load();
        assert_eq!(load().revision(), first.revision());

        let mut edited = load();
        edited.set_token("spacing.md", TokenValue::Number(1.0), ThemeProvenance::UserOverride);
        assert_eq!(load().token("spacing.md"), Some(&TokenValue::Number(8.0)));

        std::fs::write(root.join("base/theme.css"), ":root { --spacing-md: 9; }").unwrap();
        let reloaded = load();
        assert_ne!(reloaded.revision(), first.revision());
        assert_eq!(reloaded.token("spacing.md"), Some(&TokenValue::Number(9.0)));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_base_edit_changes_the_derived_pack_fingerprint() {
        let (root, catalog) = extends_fixture(
            "fingerprint",
            &[
                ("base", "", ":root { --spacing-md: 8; }"),
                ("nord", "@t/base:base", ":root { --spacing-sm: 4; }"),
                ("solo", "", ":root { --spacing-sm: 4; }"),
            ],
        );
        let before = catalog.pack_fingerprint("@t/nord:nord", "dark").unwrap();
        std::fs::write(root.join("base/theme.css"), ":root { --spacing-md: 9; }").unwrap();
        assert_ne!(catalog.pack_fingerprint("@t/nord:nord", "dark").unwrap(), before);
        let solo = catalog.lineage("@t/solo:solo")[0];
        assert_eq!(
            catalog.pack_fingerprint("@t/solo:solo", "dark").unwrap(),
            solo.default_source().fingerprint().unwrap(),
            "a theme without a base keeps its own source fingerprint"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_broken_extends_chain_loads_what_resolves() {
        let (root, catalog) = extends_fixture(
            "broken",
            &[
                ("orphan", "@t/missing:missing", ":root { --spacing-md: 8; }"),
                ("a", "@t/b:b", ":root { --spacing-md: 1; }"),
                ("b", "@t/a:a", ":root { --spacing-sm: 2; }"),
            ],
        );
        assert_eq!(catalog.lineage("@t/orphan:orphan").len(), 1);
        assert!(catalog.load_pack("@t/orphan:orphan", "dark").is_ok());
        let cycle = catalog.lineage("@t/a:a");
        assert_eq!(
            cycle.iter().map(|descriptor| descriptor.id.as_str()).collect::<Vec<_>>(),
            ["@t/b:b", "@t/a:a"]
        );
        let pack = catalog.load_pack("@t/a:a", "dark").unwrap();
        assert_eq!(pack.token("spacing.md"), Some(&TokenValue::Number(1.0)));
        assert_eq!(pack.token("spacing.sm"), Some(&TokenValue::Number(2.0)));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn extends_must_name_a_scoped_theme() {
        let descriptor = catalog_descriptor("@themes/nord", "nord");
        assert!(descriptor.clone().with_extends(Some("material".into())).is_err());
        assert!(descriptor.clone().with_extends(Some("@themes/nord:nord".into())).is_err());
        assert!(descriptor.with_extends(Some("@mesh/material:material".into())).is_ok());
    }

    #[test]
    fn theme_catalog_resolves_a_bare_local_id_when_one_pack_claims_it() {
        let catalog = ThemeCatalog::from_descriptors([catalog_descriptor("@themes/nord", "nord")])
            .expect("catalog is valid");

        assert_eq!(
            catalog.get("@themes/nord:nord").map(|d| d.id.as_str()),
            Some("@themes/nord:nord")
        );
        assert_eq!(
            catalog.get("nord").map(|d| d.id.as_str()),
            Some("@themes/nord:nord"),
            "settings name themes the readable way, so a bare local id must resolve"
        );
        assert!(catalog.get("missing").is_none());
        assert_eq!(
            catalog.get("@themes/nord").map(|d| d.id.as_str()),
            Some("@themes/nord:nord"),
            "a module contributing one theme names it"
        );
    }

    #[test]
    fn theme_catalog_refuses_to_guess_an_owner_for_an_ambiguous_local_id() {
        let catalog = ThemeCatalog::from_descriptors([
            catalog_descriptor("@themes/nord", "nord"),
            catalog_descriptor("@other/pack", "nord"),
        ])
        .expect("catalog is valid");

        assert!(
            catalog.get("nord").is_none(),
            "two packs claim this local id, so resolution must stay explicit"
        );
        assert!(catalog.get("@other/pack:nord").is_some());
    }

    #[test]
    fn theme_catalog_scopes_owner_and_selects_a_deterministic_default_mode() {
        let descriptor = ThemePackDescriptor::new(
            "@mesh/example-theme:desk",
            "@mesh/example-theme",
            "desk",
            Some("Desk".into()),
            "/modules/@mesh/example-theme",
            [
                ("light".into(), "themes/light/theme.css".into()),
                ("dark".into(), "themes/dark/theme.css".into()),
            ],
            None,
        )
        .expect("descriptor is valid");
        let catalog = ThemeCatalog::from_descriptors([descriptor]).expect("catalog is valid");
        let descriptor = catalog.get("@mesh/example-theme:desk").unwrap();

        assert_eq!(descriptor.default_mode, "dark");
        assert_eq!(descriptor.owner_module, "@mesh/example-theme");
        assert_eq!(
            descriptor.default_source().relative_path(),
            Path::new("themes/dark/theme.css")
        );
        assert_eq!(
            catalog
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["@mesh/example-theme:desk"]
        );
    }

    #[test]
    fn theme_mode_policies_share_declared_mode_selection_rules() {
        let descriptor = ThemePackDescriptor::new(
            "@mesh/example-theme:desk",
            "@mesh/example-theme",
            "desk",
            Some("Desk".into()),
            "/modules/@mesh/example-theme",
            [
                ("dark".into(), "themes/dark/theme.css".into()),
                ("light".into(), "themes/light/theme.css".into()),
            ],
            Some("dark".into()),
        )
        .unwrap()
        .with_mode_metadata([
            ("dark".into(), ThemeMetadata::new("dark", "dark", "normal")),
            (
                "light".into(),
                ThemeMetadata::new("light", "light", "normal"),
            ),
        ])
        .unwrap();

        assert_eq!(
            ThemeModePolicy::Manual
                .select_mode(
                    &descriptor.modes,
                    &descriptor.default_mode,
                    Some("light"),
                    None,
                    0
                )
                .unwrap(),
            "light"
        );
        assert_eq!(
            ThemeModePolicy::FollowSystem
                .select_mode(
                    &descriptor.modes,
                    &descriptor.default_mode,
                    None,
                    Some("light"),
                    0,
                )
                .unwrap(),
            "light"
        );
        let scheduled = ThemeModePolicy::Scheduled {
            entries: vec![
                ThemeModeSchedule {
                    at: "06:00".into(),
                    mode: "light".into(),
                },
                ThemeModeSchedule {
                    at: "18:00".into(),
                    mode: "dark".into(),
                },
            ],
        };
        assert_eq!(
            scheduled
                .select_mode(
                    &descriptor.modes,
                    &descriptor.default_mode,
                    None,
                    None,
                    12 * 60
                )
                .unwrap(),
            "light"
        );
        assert_eq!(
            scheduled
                .select_mode(
                    &descriptor.modes,
                    &descriptor.default_mode,
                    None,
                    None,
                    20 * 60
                )
                .unwrap(),
            "dark"
        );
    }

    #[test]
    fn manual_mode_missing_from_a_theme_resolves_a_declared_mode() {
        let single = ThemePackDescriptor::new(
            "@mesh/example-theme:night",
            "@mesh/example-theme",
            "night",
            None,
            "/modules/@mesh/example-theme",
            [("dark".into(), "themes/dark/theme.css".into())],
            Some("dark".into()),
        )
        .unwrap();
        assert_eq!(
            ThemeModePolicy::Manual
                .select_mode(&single.modes, &single.default_mode, Some("light"), None, 0)
                .unwrap(),
            "dark"
        );

        let named = ThemePackDescriptor::new(
            "@mesh/example-theme:paper",
            "@mesh/example-theme",
            "paper",
            None,
            "/modules/@mesh/example-theme",
            [
                ("day".into(), "themes/day/theme.css".into()),
                ("night".into(), "themes/night/theme.css".into()),
            ],
            Some("day".into()),
        )
        .unwrap()
        .with_mode_metadata([
            ("day".into(), ThemeMetadata::new("day", "light", "normal")),
            ("night".into(), ThemeMetadata::new("night", "dark", "normal")),
        ])
        .unwrap();
        assert_eq!(
            ThemeModePolicy::Manual
                .select_mode(&named.modes, &named.default_mode, Some("dark"), None, 0)
                .unwrap(),
            "night"
        );
    }

    #[test]
    fn theme_mode_schedule_rejects_invalid_and_ambiguous_entries() {
        let descriptor = ThemePackDescriptor::new(
            "@mesh/example-theme:desk",
            "@mesh/example-theme",
            "desk",
            None,
            "/modules/@mesh/example-theme",
            [("dark".into(), "themes/dark/theme.css".into())],
            Some("dark".into()),
        )
        .unwrap();
        for entries in [
            vec![ThemeModeSchedule {
                at: "noon".into(),
                mode: "dark".into(),
            }],
            vec![ThemeModeSchedule {
                at: "08:00".into(),
                mode: "missing".into(),
            }],
            vec![
                ThemeModeSchedule {
                    at: "08:00".into(),
                    mode: "dark".into(),
                },
                ThemeModeSchedule {
                    at: "08:00".into(),
                    mode: "dark".into(),
                },
            ],
        ] {
            assert!(
                ThemeModePolicy::Scheduled { entries }
                    .select_mode(&descriptor.modes, &descriptor.default_mode, None, None, 0)
                    .is_err()
            );
        }
    }

    #[test]
    fn theme_schedule_clock_validation_preserves_input_order_and_reports_entries() {
        let entries = vec![
            ThemeModeSchedule {
                at: "18:00".into(),
                mode: "dark".into(),
            },
            ThemeModeSchedule {
                at: "06:30".into(),
                mode: "light".into(),
            },
        ];
        assert_eq!(
            validate_theme_schedule_times(&entries).unwrap(),
            [1080, 390]
        );

        let invalid = vec![ThemeModeSchedule {
            at: "not-a-time".into(),
            mode: "dark".into(),
        }];
        assert_eq!(
            validate_theme_schedule_times(&invalid),
            Err(ThemeScheduleValidationError::InvalidTime {
                index: 0,
                value: "not-a-time".into(),
                reason: "must use HH:MM".into(),
            })
        );

        let duplicate = vec![
            ThemeModeSchedule {
                at: "18:00".into(),
                mode: "dark".into(),
            },
            ThemeModeSchedule {
                at: "18:00".into(),
                mode: "light".into(),
            },
        ];
        assert_eq!(
            validate_theme_schedule_times(&duplicate),
            Err(ThemeScheduleValidationError::DuplicateTime {
                index: 1,
                previous_index: 0,
                minute: 1080,
            })
        );
    }

    #[test]
    fn theme_source_handle_rejects_escape_paths() {
        assert!(ThemeSourceHandle::new("/modules/theme", "../outside.css").is_err());
        assert!(ThemeSourceHandle::new("/modules/theme", "/outside.css").is_err());
        assert!(ThemeSourceHandle::new("/modules/theme", "themes/dark/theme.css").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn graph_theme_source_open_is_bounded_utf8_and_symlink_safe() {
        use std::os::unix::fs::symlink;

        let root =
            std::env::temp_dir().join(format!("mesh-theme-source-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("themes")).unwrap();
        std::fs::write(root.join("themes/main.css"), "node { color: #fff; }").unwrap();

        let source = ThemeSourceHandle::new(&root, "themes/main.css").unwrap();
        assert_eq!(
            source.read_utf8_bounded(1024).unwrap(),
            "node { color: #fff; }"
        );
        assert!(source.read_utf8_bounded(4).is_err());

        std::fs::write(root.join("themes/binary.css"), [0xff, 0xfe]).unwrap();
        let binary = ThemeSourceHandle::new(&root, "themes/binary.css").unwrap();
        assert!(matches!(
            binary.read_utf8_bounded(1024),
            Err(ThemeSourceError::InvalidUtf8 { .. })
        ));

        symlink(root.join("themes"), root.join("link")).unwrap();
        let escaped = ThemeSourceHandle::new(&root, "link/main.css").unwrap();
        assert!(escaped.read_utf8_bounded(1024).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn theme_pack_urls_resolve_against_the_declaring_stylesheet_directory() {
        let root = std::env::temp_dir().join(format!("mesh-theme-urls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("themes/assets")).unwrap();
        std::fs::write(
            root.join("themes/dark.css"),
            concat!(
                "node { background-image: url(assets/panel.png); }",
                "card { background: #fff url(\"bg.webp\") no-repeat; }",
                "text { background-image: url(data:image/png;base64,AAA); }",
                "esc { background-image: url(../outside.png); }",
                "@module \"@mesh/bar\" { .edge { background-image: url(assets/edge.png); } }",
            ),
        )
        .unwrap();

        let source = ThemeSourceHandle::new(&root, "themes/dark.css").unwrap();
        let theme = load_theme_from_source(&source, "test", "Test").unwrap();
        let background = |theme: &Theme, component: &str| -> String {
            theme
                .defaults()
                .components
                .get(component)
                .unwrap_or_else(|| panic!("missing defaults for {component}"))
                .get("background-image")
                .or_else(|| {
                    theme
                        .defaults()
                        .components
                        .get(component)
                        .unwrap_or_else(|| panic!("missing defaults for {component}"))
                        .get("background")
                })
                .cloned()
                .unwrap_or_else(|| panic!("missing background for {component}"))
        };
        assert_eq!(
            background(&theme, "base"),
            format!("url({})", root.join("themes/assets/panel.png").display())
        );
        assert!(
            background(&theme, "card")
                .contains(&format!("url({})", root.join("themes/bg.webp").display())),
            "quoted url should resolve: {}",
            background(&theme, "card")
        );
        // Unresolvable forms pass through untouched.
        assert_eq!(background(&theme, "text"), "url(data:image/png;base64,AAA)");
        assert_eq!(background(&theme, "esc"), "url(../outside.png)");
        let module_rule = &theme.modules["@mesh/bar"].rules[0];
        assert_eq!(
            module_rule.declarations.get("background-image").map(String::as_str),
            Some(format!("url({})", root.join("themes/assets/edge.png").display()).as_str()),
            "@module blocks resolve against the theme stylesheet too"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

impl From<mesh_core_files::ContainedFileError> for ThemeSourceError {
    fn from(error: mesh_core_files::ContainedFileError) -> Self {
        use mesh_core_files::ContainedFileError as E;
        match error {
            E::Read { path, source } => Self::Io { path, source },
            E::NotRegularFile { path } => Self::NotRegularFile { path },
            E::TooLarge { path, max_bytes } => Self::TooLarge { path, max_bytes },
            E::UnsupportedPlatform { path } => Self::UnsupportedPlatform { path },
            E::UnsafePath { path, .. } => Self::UnsafePath { path },
            E::InvalidUtf8 { path } => Self::InvalidUtf8 { path },
            E::Cancelled { path } => Self::Io {
                path,
                source: std::io::Error::new(std::io::ErrorKind::Interrupted, "read cancelled"),
            },
        }
    }
}

#[cfg(test)]
mod context_layer_tests {
    use super::*;

    const PACK: &str = r#"
        :root { --spacing-md: 12px; --color-primary: #112233; }
        @context (density: compact) { :root { --spacing-md: 6px; --control-target-min: 28px; } }
        @context (orientation: vertical) {
            @context (density: compact) { :root { --spacing-md: 4px; } }
        }
    "#;

    fn composed(overrides: &HashMap<String, TokenValue>) -> Theme {
        let pack = parse_theme_css("pack", "Pack", PACK).unwrap();
        assert_eq!(pack.context_layers().len(), 2);
        Theme::compose_layers(&default_theme(), &pack, "@me/pack:pack", "dark", Vec::new(), overrides)
            .unwrap()
    }

    fn writes(json: serde_json::Value) -> ContextWrites {
        let (writes, errors) = ContextWrites::from_json(&json);
        assert!(errors.is_empty(), "{errors:?}");
        writes
    }

    #[test]
    fn layers_fold_for_the_root_set_and_report_their_origin() {
        let mut theme = composed(&HashMap::new());
        assert_eq!(theme.token("spacing.md").unwrap().to_string(), "12px");
        assert_eq!(theme.token("control.target.min").unwrap().to_string(), "32px");
        assert_eq!(
            theme.provenance_for("control.target.min"),
            Some(&ThemeProvenance::ContractDefault)
        );

        let before = theme.revision();
        theme.set_root_context(&writes(serde_json::json!({ "density": "compact" })));
        assert_ne!(theme.revision(), before);
        assert_eq!(theme.token("spacing.md").unwrap().to_string(), "6px");
        assert_eq!(theme.token("control.target.min").unwrap().to_string(), "28px");
        assert_eq!(
            theme.provenance_for("spacing.md"),
            Some(&ThemeProvenance::ContextLayer {
                condition: "(density: compact)".into()
            })
        );

        theme.set_root_context(&ContextWrites::default());
        assert_eq!(theme.token("spacing.md").unwrap().to_string(), "12px");
        assert_eq!(theme.token("control.target.min").unwrap().to_string(), "32px");
    }

    #[test]
    fn a_set_that_differs_from_the_root_gets_the_difference_as_custom_properties() {
        let mut theme = composed(&HashMap::new());
        theme.set_root_context(&writes(serde_json::json!({ "density": "compact" })));
        let root = theme.root_context_set();
        assert_eq!(theme.context_token_overrides(root), Vec::new());

        let vertical = root.with(&writes(serde_json::json!({ "orientation": "vertical" })));
        assert_eq!(
            theme.context_token_overrides(vertical),
            [("--spacing-md".to_string(), "4px".to_string())]
        );
        let mut regular = theme
            .context_token_overrides(root.with(&writes(serde_json::json!({ "density": "regular" }))));
        regular.sort();
        assert_eq!(
            regular,
            [
                ("--control-target-min".to_string(), "32px".to_string()),
                ("--spacing-md".to_string(), "12px".to_string()),
            ]
        );
    }

    #[test]
    fn user_overrides_outrank_layers_and_other_selectors_are_rejected() {
        let overrides = HashMap::from([("spacing.md".to_string(), TokenValue::String("9px".into()))]);
        let mut theme = composed(&overrides);
        theme.set_root_context(&writes(serde_json::json!({ "density": "compact" })));
        assert_eq!(theme.token("spacing.md").unwrap().to_string(), "9px");
        assert_eq!(theme.token("control.target.min").unwrap().to_string(), "28px");
        assert!(
            theme
                .context_token_overrides(ContextSetId::DEFAULT)
                .iter()
                .all(|(name, _)| name != "--spacing-md")
        );

        for css in [
            "@context (density: compact) { button { padding: 0; } }",
            "@module \"@me/a\" { @context (density: compact) { button { padding: 0; } } }",
            "@context (density: tiny) { :root { --gap: 0; } }",
        ] {
            assert!(parse_theme_css("pack", "Pack", css).is_err(), "{css}");
        }
    }

    #[test]
    fn module_context_layers_fold_for_root_set_and_respect_user_overrides() {
        let css = r#"
            :root { --spacing-md: 12px; }
            @context (density: compact) { :root { --spacing-md: 6px; } }
            @module "@me/bar" {
                :root { --bar-gap: 10px; --bar-pad: 8px; }
                @context (density: compact) {
                    :root { --bar-gap: 4px; --bar-pad: 3px; }
                }
                @context (orientation: vertical) {
                    @context (density: compact) {
                        :root { --bar-gap: 2px; }
                    }
                }
            }
        "#;
        let pack = parse_theme_css("pack", "Pack", css).unwrap();
        assert_eq!(pack.modules().get("@me/bar").unwrap().context_layers.len(), 2);

        let overrides =
            HashMap::from([("@me/bar.bar.pad".to_string(), TokenValue::String("9px".into()))]);
        let mut theme = Theme::compose_layers(
            &default_theme(),
            &pack,
            "@me/pack:pack",
            "dark",
            Vec::new(),
            &overrides,
        )
        .unwrap();

        assert_eq!(theme.token("@me/bar.bar.gap").unwrap().to_string(), "10px");
        assert_eq!(theme.token("@me/bar.bar.pad").unwrap().to_string(), "9px");
        assert_eq!(
            theme.snapshot().tokens.get("@me/bar.bar.gap").unwrap().to_string(),
            "10px"
        );

        theme.set_root_context(&writes(serde_json::json!({ "density": "compact" })));
        assert_eq!(theme.token("spacing.md").unwrap().to_string(), "6px");
        assert_eq!(theme.token("@me/bar.bar.gap").unwrap().to_string(), "4px");
        assert_eq!(theme.token("@me/bar.bar.pad").unwrap().to_string(), "9px");
        assert_eq!(
            theme.snapshot().tokens.get("@me/bar.bar.gap").unwrap().to_string(),
            "4px"
        );
        assert_eq!(
            theme.provenance_for("@me/bar.bar.gap"),
            Some(&ThemeProvenance::ContextLayer {
                condition: "(density: compact)".into()
            })
        );
        assert_eq!(
            theme.provenance_for("@me/bar.bar.pad"),
            Some(&ThemeProvenance::UserOverride)
        );

        let root = theme.root_context_set();
        assert_eq!(
            theme.context_token_overrides_for_module(root, Some("@me/bar")),
            Vec::new()
        );

        let vertical = root.with(&writes(serde_json::json!({ "orientation": "vertical" })));
        assert_eq!(
            theme.context_token_overrides_for_module(vertical, Some("@me/bar")),
            [("--bar-gap".to_string(), "2px".to_string())]
        );
        assert_eq!(theme.context_token_overrides(vertical), Vec::new());

        let mut regular = theme.context_token_overrides_for_module(
            root.with(&writes(serde_json::json!({ "density": "regular" }))),
            Some("@me/bar"),
        );
        regular.sort();
        assert_eq!(
            regular,
            [
                ("--bar-gap".to_string(), "10px".to_string()),
                ("--spacing-md".to_string(), "12px".to_string()),
            ]
        );
        assert!(regular.iter().all(|(name, _)| name != "--bar-pad"));

        theme.set_root_context(&ContextWrites::default());
        assert_eq!(theme.token("@me/bar.bar.gap").unwrap().to_string(), "10px");
        assert_eq!(theme.token("@me/bar.bar.pad").unwrap().to_string(), "9px");
    }

    #[test]
    fn module_context_layers_propagate_across_token_families() {
        let css = r#"
            @module "@me/material" {
                :root { --glass-rim: 2px; --glass-tint: #aaaaaa; }
                @context (density: compact) {
                    :root { --glass-rim: 1px; --glass-tint: #bbbbbb; }
                }
            }
            @module "@me/dock" {
                :root { --glass-tint: #111111; }
            }
        "#;
        let pack = parse_theme_css("pack", "Pack", css).unwrap();
        let module_layers = vec![ThemeModuleLayer {
            module_id: "@me/dock".into(),
            module: ThemeModule::default(),
            families: vec!["@me/material".into()],
        }];
        let mut theme = Theme::compose_layers(
            &default_theme(),
            &pack,
            "@me/pack:pack",
            "dark",
            module_layers,
            &HashMap::new(),
        )
        .unwrap();

        assert_eq!(theme.token("@me/dock.glass.rim").unwrap().to_string(), "2px");
        assert_eq!(
            theme.token("@me/dock.glass.tint").unwrap().to_string(),
            "#111111"
        );

        let compact = ContextSetId::DEFAULT.with(&writes(serde_json::json!({ "density": "compact" })));
        assert_eq!(
            theme.context_token_overrides_for_module(compact, Some("@me/dock")),
            [("--glass-rim".to_string(), "1px".to_string())]
        );

        theme.set_root_context(&writes(serde_json::json!({ "density": "compact" })));
        assert_eq!(theme.token("@me/material.glass.rim").unwrap().to_string(), "1px");
        assert_eq!(theme.token("@me/dock.glass.rim").unwrap().to_string(), "1px");
        // `@me/dock` declared its own `--glass-tint`, so the family's context layer does not override it.
        assert_eq!(
            theme.token("@me/dock.glass.tint").unwrap().to_string(),
            "#111111"
        );
    }

    #[test]
    fn module_context_layer_overrides_global_context_layer_for_same_token() {
        let css = r#"
            :root { --spacing-md: 12px; }
            @context (density: compact) { :root { --spacing-md: 6px; } }
            @module "@me/dense" {
                :root { --spacing-md: 10px; }
                @context (density: compact) { :root { --spacing-md: 4px; } }
            }
        "#;
        let pack = parse_theme_css("pack", "Pack", css).unwrap();
        let theme = Theme::compose_layers(
            &default_theme(),
            &pack,
            "@me/pack:pack",
            "dark",
            Vec::new(),
            &HashMap::new(),
        )
        .unwrap();
        let compact =
            ContextSetId::DEFAULT.with(&writes(serde_json::json!({ "density": "compact" })));
        assert_eq!(
            theme.context_token_overrides_for_module(compact, None),
            [("--spacing-md".to_string(), "6px".to_string())]
        );
        assert_eq!(
            theme.context_token_overrides_for_module(compact, Some("@me/dense")),
            [("--spacing-md".to_string(), "4px".to_string())]
        );
    }
}

#[cfg(test)]
mod dependency_measurements {
    use super::*;

    #[test]
    #[ignore = "release workload measurement"]
    fn typed_token_dependency_measurement() {
        use std::{hint::black_box, time::Instant};
        for count in [10, 100, 1000] {
            for chain in [1, 5, 20] {
                let chain = chain.min(count - 1);
                let mut theme = Theme::new("bench", "Bench");
                for index in 0..count {
                    let value = if index < chain {
                        TokenValue::String(format!("var(--bench-t{})", index + 1))
                    } else {
                        TokenValue::Number(8.0)
                    };
                    theme.set_token(
                        format!("bench.t{index}"),
                        value,
                        ThemeProvenance::UserOverride,
                    );
                }
                let before = theme.resolved_tokens.read().unwrap().len();
                assert_eq!(before, 0);
                assert_eq!(
                    theme.resolve_token_value("bench.t0").unwrap(),
                    Some(TokenValue::Number(8.0))
                );
                let clone = theme.clone();
                assert!(Arc::ptr_eq(&theme.resolved_tokens, &clone.resolved_tokens));
                for depth in [10, 50, 200] {
                    let reads = depth * 100;
                    let start = Instant::now();
                    for _ in 0..reads {
                        black_box(
                            theme
                                .resolve_named_token(black_box("bench.t0"), &mut TokenTrail::default())
                                .unwrap(),
                        );
                    }
                    let recursive = start.elapsed();
                    let start = Instant::now();
                    for _ in 0..reads {
                        black_box(clone.resolve_token_value(black_box("bench.t0")).unwrap());
                    }
                    eprintln!(
                        "tokens={count} chain={chain} consumers={depth} reads={reads} recursive_us={} shared_typed_us={} entries={} hits={reads}",
                        recursive.as_micros(),
                        start.elapsed().as_micros(),
                        theme.resolved_tokens.read().unwrap().len()
                    );
                }
                theme.set_token(
                    format!("bench.t{chain}"),
                    TokenValue::Number(16.0),
                    ThemeProvenance::UserOverride,
                );
                assert_eq!(
                    theme.resolve_token_value("bench.t0").unwrap(),
                    Some(TokenValue::Number(16.0))
                );
                assert_eq!(
                    clone.resolve_token_value("bench.t0").unwrap(),
                    Some(TokenValue::Number(8.0))
                );
            }
        }
    }
}
