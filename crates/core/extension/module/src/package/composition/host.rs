use super::{CompositionSpec, ModuleKind, ModuleManifest, ModuleManifestError, composition_chain};
use mesh_core_service::canonical_interface_name;
use std::collections::HashMap;

/// Collect machine bindings, checking every ancestor before a derived preset
/// can hide an invalid declaration.
pub(super) fn defaults(
    host: &str,
    compositions: &HashMap<&str, &ModuleManifest>,
) -> Result<CompositionSpec, ModuleManifestError> {
    let chain = composition_chain(host, compositions).map_err(|error| match error {
        // The graph loader explains why the composition is absent.
        ModuleManifestError::MissingComposition { .. } => error,
        error => ModuleManifestError::Validation(format!("invalid host preset {host}: {error}")),
    })?;
    let mut defaults = CompositionSpec::default();
    for id in chain.iter().rev() {
        let manifest = compositions[id.as_str()];
        let Some(spec) = manifest.mesh.compose.as_ref() else {
            return Err(ModuleManifestError::Validation(format!(
                "host preset {id} needs mesh.compose"
            )));
        };
        if !is_wiring_only(manifest, spec) {
            return Err(ModuleManifestError::Validation(format!(
                "host preset {id} may declare only provider and background service defaults in mesh.compose.providers and mesh.compose.backgroundServices"
            )));
        }
        defaults.providers.extend(spec.providers.clone());
        defaults
            .background_services
            .extend(spec.background_services.iter().cloned());
    }
    Ok(defaults)
}

pub(super) fn is_wiring_only(manifest: &ModuleManifest, spec: &CompositionSpec) -> bool {
    let mesh = &manifest.mesh;
    let deps = &mesh.dependencies;
    let contributes = &mesh.contributes;
    spec.default_host.is_none()
        && spec.roots.is_empty()
        && spec.remove_background_services.is_empty()
        && spec.remove_providers.is_empty()
        && spec.resources == Default::default()
        && spec.slots.is_empty()
        && spec.node_slots.is_empty()
        && spec.settings.is_empty()
        && spec.context.is_empty()
        && deps.modules.is_empty()
        && deps.backend.is_empty()
        && deps.optional_backend.is_empty()
        && deps.icons.is_empty()
        && deps.fonts.is_empty()
        && deps.i18n.is_empty()
        && deps.themes.is_empty()
        && deps.binaries.is_empty()
        && mesh.uses.sources.is_empty()
        && mesh.extension_points.is_empty()
        && mesh.hosts.is_empty()
        && mesh.theme.is_none()
        && mesh.icons.is_none()
        && mesh.fonts.is_none()
        && mesh.font_pack.is_none()
        && mesh.sound_pack.is_none()
        && mesh.icon_requirements.required.is_empty()
        && mesh.icon_requirements.optional.is_empty()
        && mesh.accessibility.is_none()
        && mesh.compositors.is_empty()
        && mesh.experimental.is_null()
        && mesh.interfaces.is_empty()
        && mesh.interface.is_none()
        && contributes.layout.is_empty()
        && contributes.extension_points.is_empty()
        && contributes.settings.is_none()
        && contributes.themes.is_empty()
        && contributes.icons.is_empty()
        && contributes.fonts.is_empty()
        && contributes.i18n.is_empty()
        && contributes.libraries.is_empty()
        && contributes.components.is_empty()
        && contributes.keybinds.is_empty()
        && contributes.actions.is_empty()
}

/// Fill gaps left by the shell and profile. Replaced machine defaults
/// remain optional even after the original backend is uninstalled.
pub(super) fn supply_defaults(
    host: &str,
    effective: &mut CompositionSpec,
    compositions: &HashMap<&str, &ModuleManifest>,
    manifests: &[&ModuleManifest],
) -> Result<(), ModuleManifestError> {
    let defaults = defaults(host, compositions)?;
    let backend = |id: &str| {
        manifests
            .iter()
            .copied()
            .find(|m| m.name == id && m.mesh.kind == ModuleKind::Backend)
            .ok_or_else(|| {
                ModuleManifestError::Validation(format!(
                    "host preset {host} references {id}, which is not an installed backend"
                ))
            })
    };
    for service in defaults.background_services {
        if !effective.remove_background_services.contains(&service) {
            backend(&service)?;
            effective.background_services.insert(service);
        }
    }
    for (interface, provider) in defaults.providers {
        // Preserve service-ID opt-outs when a service moves from a shell's
        // background list to a machine provider binding.
        if effective.remove_providers.contains(&interface)
            || effective.remove_background_services.contains(&provider)
            || effective.providers.contains_key(&interface)
        {
            continue;
        }
        let target = backend(&provider)?;
        if interface.is_empty()
            || !target
                .mesh
                .implementations()
                .any(|item| canonical_interface_name(&item.interface) == interface)
        {
            return Err(ModuleManifestError::Validation(format!(
                "host preset {host} binds {interface} to {provider}, which does not implement that interface"
            )));
        }
        effective.providers.insert(interface, provider);
    }
    Ok(())
}
