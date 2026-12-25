//! What a module needs from the compositor it runs under.
//!
//! Compositor plugins are native code the user builds or installs for one
//! compositor version, so MESH reports them and never installs them
//! ([02 §1](../../../../../../docs/spec/02-installation.md)).

use super::ModuleManifestError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Key of [`MeshModuleSection::compositors`](super::MeshModuleSection) that
/// describes every compositor without an entry of its own.
pub const ANY_COMPOSITOR: &str = "*";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CompositorSupportLevel {
    /// Everything works once the required plugins are installed.
    #[default]
    Full,
    /// Usable with the gaps `notes` names.
    Partial,
    None,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompositorSupport {
    #[serde(default)]
    pub support: CompositorSupportLevel,
    /// Compositor versions this was made for, as a semver range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plugins: Vec<CompositorPlugin>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompositorPlugin {
    pub name: String,
    /// False for a recommendation the module works without.
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// Distribution → package name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub packages: BTreeMap<String, String>,
    /// The author's install command, shown to the user and never run by MESH.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<String>,
}

pub(super) fn validate_compositors(
    compositors: &BTreeMap<String, CompositorSupport>,
) -> Result<(), ModuleManifestError> {
    let fail = |message: String| Err(ModuleManifestError::Validation(message));
    for (compositor, support) in compositors {
        let named = !compositor.is_empty()
            && compositor
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
        if compositor != ANY_COMPOSITOR && !named {
            return fail(format!(
                "mesh.compositors key '{compositor}' must be a lowercase compositor name such as hyprland, or \"*\""
            ));
        }
        if let Some(version) = &support.version
            && mesh_core_service::parse_version_req(version).is_none()
        {
            return fail(format!(
                "mesh.compositors.{compositor}.version '{version}' is not a version range"
            ));
        }
        for plugin in &support.plugins {
            if plugin.name.trim().is_empty() {
                return fail(format!(
                    "mesh.compositors.{compositor}.plugins entries need a name"
                ));
            }
            if let Some(homepage) = &plugin.homepage
                && !homepage.starts_with("https://")
            {
                return fail(format!(
                    "mesh.compositors.{compositor} plugin '{}' homepage must be an https:// URL",
                    plugin.name
                ));
            }
            if plugin
                .install
                .as_ref()
                .is_some_and(|command| command.chars().any(char::is_control))
            {
                return fail(format!(
                    "mesh.compositors.{compositor} plugin '{}' install must be one printable line",
                    plugin.name
                ));
            }
        }
    }
    Ok(())
}

/// The entry of `compositors` that applies under `compositor`.
pub fn compositor_support<'a>(
    compositors: &'a BTreeMap<String, CompositorSupport>,
    compositor: &str,
) -> Option<&'a CompositorSupport> {
    compositors
        .get(compositor)
        .or_else(|| compositors.get(ANY_COMPOSITOR))
}

/// The compositor of this session, named as `mesh.compositors` names it.
pub fn running_compositor() -> Option<String> {
    let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    for (variable, compositor) in [
        ("HYPRLAND_INSTANCE_SIGNATURE", "hyprland"),
        ("NIRI_SOCKET", "niri"),
        ("SWAYSOCK", "sway"),
    ] {
        if set(variable) {
            return Some(compositor.into());
        }
    }
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok()?;
    let name = desktop.split(':').next()?.trim().to_ascii_lowercase();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(
        compositors: serde_json::Value,
    ) -> Result<super::super::ModuleManifest, ModuleManifestError> {
        super::super::ModuleManifest::from_json_str(
            &serde_json::json!({"name":"@me/theme","version":"1.0.0","mesh":{
                "apiVersion":"0.1","kind":"theme","compositors":compositors}})
            .to_string(),
        )
    }

    #[test]
    fn a_named_compositor_wins_over_the_wildcard() {
        let manifest = parse(serde_json::json!({
            "hyprland": {"plugins": [{"name": "mesh-titlebars", "required": true}]},
            "*": {"support": "partial", "notes": "Windows keep their own title bars."}
        }))
        .unwrap();
        let entries = &manifest.mesh.compositors;
        assert!(compositor_support(entries, "hyprland").unwrap().plugins[0].required);
        assert_eq!(
            compositor_support(entries, "sway").unwrap().support,
            CompositorSupportLevel::Partial
        );
        assert!(compositor_support(&BTreeMap::new(), "sway").is_none());
    }

    #[test]
    fn unusable_entries_are_rejected() {
        for (entry, message) in [
            (serde_json::json!({"Hyprland": {}}), "lowercase"),
            (
                serde_json::json!({"sway": {"version": "new"}}),
                "version range",
            ),
            (
                serde_json::json!({"sway": {"plugins": [{"name": " "}]}}),
                "need a name",
            ),
            (
                serde_json::json!({"sway": {"plugins": [{"name": "x", "homepage": "javascript:1"}]}}),
                "https://",
            ),
            (
                serde_json::json!({"sway": {"plugins": [{"name": "x", "install": "a\nb"}]}}),
                "one printable line",
            ),
            (serde_json::json!({"sway": {"plugin": []}}), "unknown field"),
        ] {
            let error = parse(entry).unwrap_err().to_string();
            assert!(error.contains(message), "{error}");
        }
    }
}
