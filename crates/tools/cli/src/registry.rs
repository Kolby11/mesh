//! `mesh-shell search`, `info` and installs by module id.

use mesh_core_module::package::{
    CompositorSupport, CompositorSupportLevel, ModuleKind, ModuleManifest, Registry, RegistryIndex,
    RegistryPackage, RegistryPlan, RegistryVersion, compositor_support, parse_registry_request,
    registry_cache_dir, running_compositor,
};
use std::collections::BTreeMap;
use std::fmt::Write as _;

const MAX_SEARCH_RESULTS: usize = 40;

/// Describe the exact staged members and union of requested permissions.
pub fn describe_review(
    staged: &[mesh_core_module::package::StagedModuleSource],
    steps: &[(ModuleManifest, mesh_core_module::package::InstallReview)],
) -> String {
    let mut output = String::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut permissions = BTreeMap::<(String, &str), Vec<String>>::new();
    for (source, (manifest, review)) in staged.iter().zip(steps) {
        if let Some(bundle) = source.bundle()
            && seen.insert(&bundle.name)
        {
            let signature = bundle
                .locked
                .signature
                .as_ref()
                .map(|s| s.key_id.as_str())
                .unwrap_or("unsigned");
            let _ = writeln!(
                output,
                "Bundle {} {} · {} · {}",
                bundle.name,
                bundle.locked.version,
                super::count("module", bundle.locked.members.len()),
                plain(signature)
            );
            let _ = writeln!(output, "  {}", bundle.locked.digest);
            if let Some(shell) = &bundle.locked.shell {
                let _ = writeln!(output, "  Desktop {shell}");
            }
            for (id, range) in &bundle.locked.requires {
                let _ = writeln!(output, "  Requires {id} {}", plain(range));
            }
        }
        let kind = if manifest.mesh.kind == ModuleKind::Backend {
            "BACKEND".into()
        } else {
            kind_name(manifest.mesh.kind)
        };
        let _ = writeln!(
            output,
            "  {kind}  {} {} · {:?} · {}",
            manifest.name, manifest.version, review.trust, review.digest
        );
        for cap in &review.capabilities {
            let suffix = if cap.required { "" } else { " (optional)" };
            permissions
                .entry((cap.level.to_string(), &cap.id))
                .or_default()
                .push(format!("{}{suffix}", manifest.name));
        }
    }
    if !permissions.is_empty() {
        let _ = writeln!(output, "Permissions requested");
        for ((tier, id), members) in permissions {
            let _ = writeln!(output, "  {tier}  {} · {}", plain(id), members.join(", "));
        }
    }
    output
}

pub fn load() -> Result<Registry, String> {
    load_from(&Registry::default_location())
}

pub fn load_from(location: &str) -> Result<Registry, String> {
    let registry = Registry::load(location, registry_cache_dir().as_deref())
        .map_err(|error| error.to_string())?;
    if let Some(reason) = &registry.stale {
        eprintln!("{reason}\nusing the copy from the last successful read");
    }
    Ok(registry)
}

/// Text from other people's manifests must not move the cursor or recolour
/// the terminal, least of all above an approval prompt.
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn kind_name(kind: ModuleKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

pub fn search(args: &[String]) -> Result<String, String> {
    const USAGE: &str = "usage: mesh-shell search [<words>...] [--kind <kind>]";
    let mut words = Vec::new();
    let mut kind = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--kind" {
            let value = args.next().ok_or(USAGE)?;
            kind = Some(
                serde_json::from_value::<ModuleKind>(serde_json::json!(value))
                    .map_err(|_| format!("unknown module kind '{value}'\n{USAGE}"))?,
            );
        } else if arg.starts_with('-') {
            return Err(format!("unknown search option: {arg}\n{USAGE}"));
        } else {
            words.push(arg.as_str());
        }
    }
    let registry = load()?;
    let found = registry.index.search(&words.join(" "), kind);
    if found.is_empty() {
        return Ok("no modules found\n".into());
    }
    let mut out = String::new();
    for (id, package) in found.iter().take(MAX_SEARCH_RESULTS) {
        let _ = writeln!(
            out,
            "{id} {}  ({}{})",
            package.latest,
            kind_name(package.kind),
            if package.bundled {
                ", included with MESH"
            } else {
                ""
            }
        );
        if let Some(description) = &package.description {
            let _ = writeln!(out, "    {}", plain(description));
        }
    }
    if found.len() > MAX_SEARCH_RESULTS {
        let _ = writeln!(
            out,
            "and {} more; add words to narrow the search",
            found.len() - MAX_SEARCH_RESULTS
        );
    }
    Ok(out)
}

pub fn info(args: &[String]) -> Result<String, String> {
    let [request] = args else {
        return Err("usage: mesh-shell info <module-id>".into());
    };
    let (id, _) = parse_registry_request(request).map_err(|error| error.to_string())?;
    let registry = load()?;
    let package = registry
        .index
        .packages
        .get(&id)
        .ok_or_else(|| format!("{id} is not in the registry"))?;
    Ok(format_info(&registry.index, &id, package))
}

fn format_info(index: &RegistryIndex, id: &str, package: &RegistryPackage) -> String {
    let mut out = format!("{id} {}  ({})\n", package.latest, kind_name(package.kind));
    if let Some(description) = &package.description {
        let _ = writeln!(out, "{}", plain(description));
    }
    let _ = writeln!(out, "\nsource:   {}", plain(&package.repository));
    if let Some(license) = &package.license {
        let _ = writeln!(out, "license:  {}", plain(license));
    }
    let _ = writeln!(
        out,
        "versions: {}",
        package
            .versions
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    );
    let _ = writeln!(
        out,
        "install:  {}",
        if package.bundled {
            "included with MESH".into()
        } else {
            format!("mesh-shell install {id}")
        }
    );
    for theme in &package.themes {
        if let Some(composition) = &theme.composition {
            let _ = writeln!(out, "theme {}: made for {composition}", plain(&theme.label));
        }
    }
    let Some(version) = package.versions.get(&package.latest) else {
        return out;
    };
    if !version.dependencies.is_empty() {
        out.push_str("\nneeds:\n");
        for (dependency, range) in &version.dependencies {
            let _ = writeln!(
                out,
                "  {dependency} {range}{}",
                if index.packages.contains_key(dependency) {
                    ""
                } else {
                    "  (not in the registry)"
                }
            );
        }
    }
    out.push_str(&format_requirements([(id, version)].into_iter()));
    if !version.compositors.is_empty() {
        out.push_str("\ncompositors:\n");
        for (compositor, support) in &version.compositors {
            out.push_str(&format_compositor(compositor, support));
        }
    }
    out
}

fn format_requirements<'a>(
    versions: impl Iterator<Item = (&'a str, &'a RegistryVersion)> + Clone,
) -> String {
    let mut out = String::new();
    let mut binaries = BTreeMap::new();
    for (_, version) in versions.clone() {
        for binary in &version.binaries {
            let entry = binaries.entry(&binary.name).or_insert(binary);
            if entry.optional && !binary.optional {
                *entry = binary;
            }
        }
    }
    if !binaries.is_empty() {
        out.push_str("\nprograms (from your distribution):\n");
        for binary in binaries.values() {
            let packages = binary
                .packages
                .iter()
                .map(|(distribution, package)| format!("{distribution}: {package}"))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(
                out,
                "  {}{}{}",
                plain(&binary.name),
                if binary.optional { " (optional)" } else { "" },
                if packages.is_empty() {
                    String::new()
                } else {
                    format!("  [{}]", plain(&packages))
                }
            );
        }
    }
    let mut permissions = versions
        .flat_map(|(id, version)| version.capabilities.iter().map(move |cap| (id, cap)))
        .filter(|(_, capability)| capability.level != "standard")
        .peekable();
    if permissions.peek().is_some() {
        out.push_str("\npermissions to approve:\n");
        for (id, capability) in permissions {
            let _ = writeln!(
                out,
                "  {:<8} {}{}  ({id})",
                plain(&capability.level),
                plain(&capability.description),
                if capability.required {
                    ""
                } else {
                    " (optional)"
                }
            );
        }
    }
    out
}

fn format_compositor(compositor: &str, support: &CompositorSupport) -> String {
    let name = if compositor == "*" {
        "others"
    } else {
        compositor
    };
    let level = match support.support {
        CompositorSupportLevel::Full => "supported",
        CompositorSupportLevel::Partial => "partly supported",
        CompositorSupportLevel::None => "not supported",
    };
    let mut out = format!("  {name}: {level}");
    if let Some(version) = &support.version {
        let _ = write!(out, ", version {version}");
    }
    if let Some(notes) = &support.notes {
        let _ = write!(out, ". {}", plain(notes));
    }
    out.push('\n');
    for plugin in &support.plugins {
        let _ = write!(
            out,
            "    {} plugin {}",
            if plugin.required {
                "needs"
            } else {
                "recommends"
            },
            plain(&plugin.name)
        );
        if let Some(reason) = &plugin.reason {
            let _ = write!(out, ": {}", plain(reason));
        }
        out.push('\n');
        for (label, value) in plugin
            .packages
            .iter()
            .map(|(distribution, package)| (distribution.as_str(), package))
            .chain(plugin.install.iter().map(|command| ("run", command)))
            .chain(plugin.homepage.iter().map(|url| ("see", url)))
        {
            let _ = writeln!(out, "      {}: {}", plain(label), plain(value));
        }
    }
    out
}

/// What installing `plan` brings, printed before anything is fetched.
pub fn describe_plan(index: &RegistryIndex, plan: &RegistryPlan) -> String {
    let mut out = String::from("installing:\n");
    for step in &plan.steps {
        let _ = writeln!(
            out,
            "  {} {}  from {}",
            step.module_id,
            step.version,
            plain(&step.source.describe())
        );
    }
    out.push_str(&format_requirements(plan.steps.iter().filter_map(|step| {
        let version = index
            .packages
            .get(&step.module_id)?
            .versions
            .get(&step.version)?;
        Some((step.module_id.as_str(), version))
    })));
    for (interface, providers) in &plan.missing_interfaces {
        let _ = writeln!(
            out,
            "\nnothing installed provides {interface}; {}",
            if providers.is_empty() {
                "the registry has no provider either".into()
            } else {
                format!("install one of: {}", providers.join(", "))
            }
        );
    }
    out
}

/// Compositor advice for the session the command runs in, over a module and
/// everything it uses. Empty when there is nothing to say.
pub fn compositor_advice<'a>(manifests: impl IntoIterator<Item = &'a ModuleManifest>) -> String {
    let Some(compositor) = running_compositor() else {
        return String::new();
    };
    advice_for(&compositor, manifests)
}

fn advice_for<'a>(
    compositor: &str,
    manifests: impl IntoIterator<Item = &'a ModuleManifest>,
) -> String {
    let mut out = String::new();
    for manifest in manifests {
        let Some(support) = compositor_support(&manifest.mesh.compositors, compositor) else {
            continue;
        };
        let plain_support = support.support == CompositorSupportLevel::Full
            && support.plugins.is_empty()
            && support.notes.is_none()
            && support.version.is_none();
        if !plain_support {
            let _ = write!(
                out,
                "{}\n{}",
                manifest.name,
                format_compositor(compositor, support)
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advice_names_the_plugin_for_the_running_compositor_only() {
        let manifest = ModuleManifest::from_json_str(
            r#"{"name":"@me/theme","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"theme",
              "compositors":{"hyprland":{"plugins":[{"name":"mesh-titlebars","required":true,
                "reason":"Draws title bars.","install":"./install"}]}}}}"#,
        )
        .unwrap();
        let advice = advice_for("hyprland", [&manifest]);
        assert!(advice.contains("needs plugin mesh-titlebars: Draws title bars."));
        assert!(advice.contains("run: ./install"));
        assert_eq!(advice_for("sway", [&manifest]), "");
    }

    #[test]
    fn index_text_cannot_control_the_terminal() {
        assert_eq!(plain("a\u{1b}[2Jb\r\nc"), "a [2Jb  c");
    }
}
