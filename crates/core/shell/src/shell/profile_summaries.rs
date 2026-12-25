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
    #[cfg(test)]
    pub(super) resolved: usize,
}

struct Entry {
    file: FileIdentity,
    /// `None` for a profile that does not load or resolve.
    summary: Option<ProfileSummary>,
}

pub(super) struct ProfileSummary {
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
    ) {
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
                .map(ProfileSummary::of);
            self.entries.insert(id.clone(), Entry { file, summary });
        }
    }

    pub(super) fn get(&self, id: &str) -> Option<&ProfileSummary> {
        self.entries.get(id)?.summary.as_ref()
    }
}

impl ProfileSummary {
    fn of(profile: ShellProfile) -> Self {
        Self {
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
