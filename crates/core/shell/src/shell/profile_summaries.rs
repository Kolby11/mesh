use mesh_core_module::package::{InstalledModuleGraph, ModuleManifest, ProfilePaths, ShellProfile};
use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;

/// What `mesh.packages` publishes about each installed profile. Resolving one
/// parses its document and merges its composition, so a summary is kept until
/// its file or an installed manifest changes.
#[derive(Default)]
pub(super) struct ProfileSummaries {
    /// Graph loads share the parse of an unchanged manifest, so identity
    /// stands for content.
    manifests: Vec<Arc<ModuleManifest>>,
    entries: HashMap<String, Entry>,
    shared_placement: serde_json::Value,
    #[cfg(test)]
    pub(super) resolved: usize,
}

struct Entry {
    file: FileIdentity,
    /// `None` for a profile that does not load or resolve.
    summary: Option<ProfileSummary>,
}

pub(super) struct ProfileSummary {
    pub(super) roots: Vec<serde_json::Value>,
    pub(super) composition: Option<String>,
    /// The theme the profile's own settings pin.
    pub(super) theme: Option<String>,
    pub(super) recommended_theme: Option<String>,
}

#[derive(PartialEq, Eq)]
struct FileIdentity {
    device: u64,
    inode: u64,
    length: u64,
    changed: (i64, i64),
}

impl FileIdentity {
    fn of(path: &Path) -> Option<Self> {
        let metadata = std::fs::symlink_metadata(path).ok()?;
        Some(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            length: metadata.len(),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        })
    }
}

impl ProfileSummaries {
    /// Bring the summaries of exactly `profiles` up to date.
    pub(super) fn refresh(
        &mut self,
        paths: &ProfilePaths,
        profiles: &[String],
        graph: &InstalledModuleGraph,
        shared: &mesh_core_config::SettingsStore,
    ) {
        // Only placement can invalidate a preview. Changes to fonts or other
        // settings should not require resolving every profile again.
        let mut placement =
            serde_json::json!({"shell": {"layout": shared.namespace("shell")["layout"]}});
        for id in shared.namespace_names().filter(|key| key.starts_with('@')) {
            if let Some(surface) = shared.namespace(id).get("surface") {
                placement[id] = serde_json::json!({"surface": surface});
            }
        }
        if self.shared_placement != placement {
            self.entries.clear();
            self.shared_placement = placement;
        }
        let modules = graph.modules();
        let unchanged = self.manifests.len() == modules.len()
            && self
                .manifests
                .iter()
                .zip(&modules)
                .all(|(kept, module)| Arc::ptr_eq(kept, &module.manifest));
        if !unchanged {
            self.entries.clear();
            self.manifests = modules
                .iter()
                .map(|module| Arc::clone(&module.manifest))
                .collect();
        }
        self.entries.retain(|id, _| profiles.contains(id));
        for id in profiles {
            // Read before the content, so a write in between is seen next time.
            let file = paths
                .profile_path(id)
                .ok()
                .and_then(|path| FileIdentity::of(&path));
            let Some(file) = file else {
                self.entries.remove(id);
                continue;
            };
            if self.entries.get(id).is_some_and(|entry| entry.file == file) {
                continue;
            }
            #[cfg(test)]
            {
                self.resolved += 1;
            }
            let summary = paths
                .load(id)
                .and_then(|profile| super::discovery::resolve_profile(&profile, graph))
                .ok()
                .map(|profile| ProfileSummary::of(profile, shared, graph));
            self.entries.insert(id.clone(), Entry { file, summary });
        }
    }

    pub(super) fn get(&self, id: &str) -> Option<&ProfileSummary> {
        self.entries.get(id)?.summary.as_ref()
    }
}

impl ProfileSummary {
    fn of(
        profile: ShellProfile,
        shared: &mesh_core_config::SettingsStore,
        graph: &InstalledModuleGraph,
    ) -> Self {
        let settings =
            mesh_core_module::package::effective_profile_settings(shared.clone(), Some(&profile))
                .unwrap_or_else(|_| shared.clone());
        let roots = profile
            .roots
            .iter()
            .filter(|(_, root)| root.is_active())
            .map(|(id, root)| describe_root(&profile, &settings, graph, id, root))
            .collect();
        Self {
            roots,
            theme: profile
                .settings
                .get(mesh_core_config::SHELL_NAMESPACE)
                .and_then(|shell| shell["theme"]["active"].as_str())
                .map(str::to_owned),
            composition: profile.from.map(|source| source.module),
            recommended_theme: profile.resources.theme,
        }
    }
}

pub(super) fn describe_root(
    profile: &ShellProfile,
    settings: &mesh_core_config::SettingsStore,
    graph: &InstalledModuleGraph,
    root_instance: &str,
    root: &mesh_core_module::package::ProfileRootInstance,
) -> serde_json::Value {
    let designed = profile
        .layout
        .roots
        .iter()
        .find(|designed| designed.id == root_instance);
    // A hand-built profile has no composition design. Resolve its own
    // placement against the module defaults without applying a layout preset.
    let module = graph.module(&root.module).map(|node| &node.manifest.mesh);
    let surface = module.and_then(|mesh| mesh.surface_layout.as_ref().or(mesh.surface.as_ref()));
    let defaults = root.surface.as_ref();
    let namespace = settings.namespace(root_instance);
    let placed = &namespace["surface"];
    let role = root
        .role
        .or_else(|| surface.and_then(|surface| surface.shell_role));
    let protocol_role = placed["role"]
        .as_str()
        .or_else(|| defaults.and_then(|surface| surface.role.as_deref()))
        .or_else(|| surface.and_then(|surface| surface.role.as_deref()))
        .and_then(mesh_core_module::manifest::canonical_surface_role)
        .unwrap_or("layer");
    let designed_anchor = designed.and_then(|root| root.anchor);
    let anchor = (root.is_active() && protocol_role == "layer").then(|| {
        placed["anchor"]
            .as_str()
            .or_else(|| defaults.and_then(|surface| surface.anchor.as_deref()))
            .and_then(mesh_core_module::manifest::canonical_surface_edge)
            .or(designed_anchor)
            .or_else(|| {
                surface
                    .and_then(|surface| surface.anchor.as_deref())
                    .and_then(mesh_core_module::manifest::canonical_surface_edge)
            })
            .unwrap_or("top")
    });
    serde_json::json!({
        "instance": root_instance,
        "module": root.module,
        "active": root.is_active(),
        "role": role.map(|role| role.as_str()),
        "anchor": anchor,
        "designed_anchor": designed_anchor,
    })
}
