use super::{Error, InstalledModuleGraph, MeshLock, ShellProfile};
use crate::package::{
    InstalledModuleNode, ModuleId, composition::resolve_layout,
    profile::version_satisfies_requirement, resolve_closure_with_forks,
};
use mesh_core_service::{parse_contract_version, parse_version_req};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Requirements {
    pub modules: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bundles: BTreeMap<String, String>,
}

fn range_for(version: &str, pinned: bool) -> Result<String, Error> {
    parse_contract_version(version)
        .map(|version| format!("{}{version}", if pinned { "=" } else { "^" }))
        .ok_or_else(|| Error::Validation("cannot export an invalid package version".into()))
}

fn check_range(id: &str, range: &str, version: Option<&str>) -> Result<bool, Error> {
    if ModuleId::parse(id).is_err()
        || range.len() > 256
        || range.chars().any(char::is_control)
        || parse_version_req(range).is_none()
    {
        return Err(Error::Validation(
            "invalid portable profile requirement".into(),
        ));
    }
    Ok(version.is_some_and(|version| version_satisfies_requirement(range, version)))
}

fn reviewed_module<'a>(
    graph: &'a InstalledModuleGraph,
    id: &str,
) -> Result<Option<&'a InstalledModuleNode>, Error> {
    let node = graph.module(id);
    if node.is_some_and(|node| !node.trust_allowed) {
        return Err(Error::Validation(format!(
            "{id} failed provenance checks under the local trust policy. Verify the installed package before sharing this profile."
        )));
    }
    Ok(node)
}

pub(super) fn composition_references(profile: &ShellProfile) -> BTreeSet<String> {
    let mut roots = BTreeSet::new();
    roots.extend(profile.from.iter().map(|from| from.module.clone()));
    roots.extend(
        profile
            .roots
            .values()
            .filter(|root| root.is_active())
            .map(|root| root.module.clone()),
    );
    roots.extend(profile.background_services.iter().cloned());
    roots.extend(profile.providers.values().cloned());
    roots.extend(profile.resources.theme.iter().cloned());
    roots.extend(profile.resources.icons.iter().flatten().cloned());
    roots.extend(profile.resources.fonts.iter().flatten().cloned());
    roots.extend(profile.resources.languages.iter().flatten().cloned());
    roots.extend(profile.resources.sounds.iter().flatten().cloned());
    roots.extend(profile.dependency_forks.keys().cloned());
    roots.extend(profile.dependency_forks.values().cloned());
    for slots in profile.node_slots.values() {
        for node in slots.values().flat_map(|slot| &slot.nodes) {
            if let Some((id, _)) = node.contribution.rsplit_once(':') {
                roots.insert(id.to_owned());
            }
        }
    }
    for slot in profile.slots.values() {
        roots.extend(slot.replace.values().cloned());
    }
    roots
}

pub(super) fn direct_references(
    profile: &ShellProfile,
    graph: &InstalledModuleGraph,
) -> BTreeSet<String> {
    let mut roots = composition_references(profile);
    if let Some(active) = profile
        .settings
        .get("shell")
        .and_then(|shell| shell.pointer("/theme/active"))
        .and_then(|v| v.as_str())
    {
        roots.insert(
            active
                .split_once(':')
                .map_or(active, |(id, _)| id)
                .to_owned(),
        );
    }
    for name in profile.settings.keys() {
        if graph.module(name).is_some_and(|node| node.trust_allowed) {
            roots.insert(name.to_owned());
        }
    }

    roots
}

impl Requirements {
    pub fn for_profile(
        profile: &ShellProfile,
        graph: &InstalledModuleGraph,
        lock: &MeshLock,
    ) -> Result<Self, Error> {
        let manifests = graph
            .modules()
            .into_iter()
            .map(|node| node.manifest.as_ref())
            .collect::<Vec<_>>();
        // A receiving machine supplies its own host. Only provider choices
        // made in the shell itself or in this profile belong in the file.
        let layout = resolve_layout(profile, manifests.iter().copied())?.to_profile();
        let mut roots = direct_references(&layout, graph);
        // Resource packs and interface contracts can themselves consume
        // modules. Reuse the normal fork and dependency closure at each step.
        let mut visited = BTreeSet::new();
        let mut requirements = Self::default();
        loop {
            let closure = resolve_closure_with_forks(
                roots.iter().map(String::as_str),
                manifests.iter().copied(),
                &profile.dependency_forks,
            );
            if !closure.is_satisfiable() {
                return Err(Error::Validation("the profile needs missing or conflicting modules. Review its dependency graph with doctor.".into()));
            }
            let n = roots.len();
            for id in closure.required_closure {
                if !visited.insert(id.clone()) {
                    continue;
                }
                let node = reviewed_module(graph, &id)?.ok_or_else(|| {
                    Error::Validation(format!("install {id} before exporting this profile"))
                })?;
                let uses = &node.manifest.mesh.uses;
                roots.extend(uses.resources.icons.iter().cloned());
                roots.extend(uses.resources.fonts.iter().cloned());
                roots.extend(uses.resources.i18n.iter().cloned());
                roots.extend(uses.resources.themes.iter().cloned());
                for interface in uses.interfaces.keys() {
                    if let Some(owner) = graph.declared_interface(interface) {
                        roots.insert(owner.module_id.clone());
                    }
                }
                let pinned = profile
                    .from
                    .as_ref()
                    .is_some_and(|from| from.module == id && from.version.is_some());
                let range = range_for(&node.manifest.version, pinned)?;
                requirements.modules.insert(id.clone(), range);
                let package = lock.bundle_for(&id).or_else(|| {
                    let owner = graph.read_only_source(&id)?.bundle.as_deref()?;
                    Some((owner, graph.read_only_bundles().get(owner)?))
                });
                if let Some((name, bundle)) = package
                    && !requirements.bundles.contains_key(name)
                {
                    bundle.check_requirements(name, |id| {
                        graph.module(id).map(|node| node.manifest.version.as_str())
                    })?;
                    requirements
                        .bundles
                        .insert(name.into(), range_for(&bundle.version, false)?);
                    // A bundle requires external modules, which may themselves
                    // be standalone, read-only or members of another bundle.
                    roots.extend(bundle.requires.keys().cloned());
                }
            }
            if roots.len() == n {
                return Ok(requirements);
            }
        }
    }

    pub fn check(&self, graph: &InstalledModuleGraph, lock: &MeshLock) -> Result<(), Error> {
        let mut missing = Vec::new();
        for (id, range) in &self.bundles {
            if !check_range(
                id,
                range,
                lock.bundles
                    .get(id)
                    .or_else(|| graph.read_only_bundles().get(id))
                    .map(|b| b.version.as_str()),
            )? {
                missing.push(format!("bundle {id}@{range}"));
            }
        }
        for (id, range) in &self.modules {
            if !check_range(
                id,
                range,
                reviewed_module(graph, id)?.map(|m| m.manifest.version.as_str()),
            )? {
                missing.push(format!("module {id}@{range}"));
            }
        }
        if !missing.is_empty() {
            return Err(Error::Validation(format!(
                "review and install {} before importing the profile",
                missing.join(", ")
            )));
        }
        Ok(())
    }
}
