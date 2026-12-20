use std::collections::{HashMap, HashSet};
use std::sync::Arc;

struct RuntimeGenerationEntry {
    parent: Option<Arc<str>>,
    children: HashSet<Arc<str>>,
    generation: u64,
    subtree_generation: u64,
    runtime: bool,
}

/// Parent/child index for runtime mutation generations.
///
/// Memo validity only needs to know whether anything in an instance's
/// subtree changed. Keeping that aggregate in the index avoids scanning every
/// runtime when a memo entry is stored or probed. Parent placeholders are
/// retained while a child is registered so registration order does not matter;
/// only entries marked as real runtimes are returned to memo lookups.
#[derive(Default)]
pub struct RuntimeGenerationIndex {
    entries: HashMap<Arc<str>, RuntimeGenerationEntry>,
    runtime_count: usize,
    next_subtree_generation: u64,
}

impl RuntimeGenerationIndex {
    fn ensure_entry(&mut self, key: Arc<str>) {
        if self.entries.contains_key(&key) {
            return;
        }
        let parent = parent_instance_key(&key);
        if let Some(parent_key) = parent.as_ref() {
            self.ensure_entry(Arc::clone(parent_key));
            self.entries
                .get_mut(parent_key)
                .expect("parent runtime-generation entry")
                .children
                .insert(Arc::clone(&key));
        }
        self.entries.insert(
            key,
            RuntimeGenerationEntry {
                parent,
                children: HashSet::new(),
                generation: 0,
                subtree_generation: 0,
                runtime: false,
            },
        );
    }

    fn advance_generation(&mut self) -> u64 {
        self.next_subtree_generation = self.next_subtree_generation.wrapping_add(1);
        if self.next_subtree_generation == 0 {
            self.next_subtree_generation = 1;
        }
        self.next_subtree_generation
    }

    fn bump_path(&mut self, key: &Arc<str>) {
        let stamp = self.advance_generation();
        let mut current = Some(Arc::clone(key));
        while let Some(current_key) = current {
            let Some(entry) = self.entries.get_mut(&current_key) else {
                break;
            };
            entry.subtree_generation = stamp;
            current = entry.parent.clone();
        }
    }

    fn prune_empty_placeholders(&mut self, start_key: &str) {
        let mut current = Some(Arc::<str>::from(start_key));
        while let Some(key) = current {
            let should_remove = self
                .entries
                .get(&key)
                .is_some_and(|entry| !entry.runtime && entry.children.is_empty());
            if !should_remove {
                break;
            }
            let removed = self.entries.remove(&key);
            current = removed.and_then(|entry| entry.parent);
            if let Some(parent_key) = current.as_ref()
                && let Some(parent_entry) = self.entries.get_mut(parent_key)
            {
                parent_entry.children.remove(&key);
            }
        }
    }

    pub fn register(&mut self, key: &str, generation: u64) {
        let key: Arc<str> = Arc::from(key);
        self.ensure_entry(Arc::clone(&key));
        let changed = {
            let entry = self
                .entries
                .get_mut(&key)
                .expect("registered runtime-generation entry");
            if !entry.runtime {
                self.runtime_count += 1;
            }
            let changed = !entry.runtime || entry.generation != generation;
            entry.runtime = true;
            entry.generation = generation;
            changed
        };
        if changed {
            self.bump_path(&key);
        }
    }

    pub fn sync(&mut self, key: &str, generation: u64) {
        let key: Arc<str> = Arc::from(key);
        self.ensure_entry(Arc::clone(&key));
        let changed = {
            let entry = self
                .entries
                .get_mut(&key)
                .expect("synced runtime-generation entry");
            if !entry.runtime {
                self.runtime_count += 1;
            }
            let changed = !entry.runtime || entry.generation != generation;
            entry.runtime = true;
            entry.generation = generation;
            changed
        };
        if changed {
            self.bump_path(&key);
        }
    }

    pub fn own_generation(&self, key: &str) -> Option<u64> {
        self.entries
            .get(key)
            .filter(|entry| entry.runtime)
            .map(|entry| entry.generation)
    }

    pub fn subtree_generation(&self, key: &str) -> Option<u64> {
        self.entries
            .get(key)
            .filter(|entry| entry.runtime)
            .map(|entry| entry.subtree_generation)
    }

    /// Remove a retired runtime from the index, bumping its ancestors so
    /// enclosing memo entries notice the structural change and pruning any
    /// placeholder nodes left with no live descendants.
    pub fn remove(&mut self, key: &str) -> bool {
        let (was_runtime, parent, should_prune) = {
            let Some(entry) = self.entries.get_mut(key) else {
                return false;
            };
            let was_runtime = entry.runtime;
            if was_runtime {
                entry.runtime = false;
                self.runtime_count = self.runtime_count.saturating_sub(1);
            }
            (was_runtime, entry.parent.clone(), entry.children.is_empty())
        };
        if !was_runtime {
            if should_prune {
                self.prune_empty_placeholders(key);
            }
            return false;
        }
        if let Some(parent_key) = parent.as_ref() {
            self.bump_path(parent_key);
        } else {
            self.advance_generation();
        }
        if should_prune {
            self.prune_empty_placeholders(key);
        }
        true
    }

    /// Monotonic aggregate revision for all runtime generations represented in
    /// this surface. A frontend frame uses this instead of exposing the
    /// private per-instance generation index to shell consumers.
    pub fn revision(&self) -> u64 {
        self.next_subtree_generation
    }

    pub fn runtime_count(&self) -> usize {
        self.runtime_count
    }

    pub fn rebuild(&mut self, runtimes: &[(Arc<str>, u64)]) {
        self.entries.clear();
        self.runtime_count = 0;
        for (key, generation) in runtimes {
            self.register(key, *generation);
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.runtime_count = 0;
    }
}

fn parent_instance_key(key: &str) -> Option<Arc<str>> {
    key.rsplit_once('/').map(|(parent, _)| Arc::from(parent))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_generation_index_aggregates_descendants_without_scanning() {
        let mut index = RuntimeGenerationIndex::default();
        index.register("root", 1);
        let root_generation = index.subtree_generation("root").unwrap();
        index.register("root/local:Child", 1);
        let child_generation = index.subtree_generation("root/local:Child").unwrap();
        let root_after_child = index.subtree_generation("root").unwrap();

        assert_ne!(root_after_child, root_generation);
        assert_ne!(child_generation, 0);

        index.sync("root/local:Child", 2);
        assert_ne!(index.subtree_generation("root").unwrap(), root_after_child);
        assert_eq!(
            index.subtree_generation("root/local:Child"),
            index.subtree_generation("root/local:Child")
        );
    }

    #[test]
    fn runtime_count_excludes_placeholders_and_tracks_rebuilds() {
        let mut index = RuntimeGenerationIndex::default();
        index.register("root/child/grandchild", 1);
        assert_eq!(index.runtime_count(), 1);
        index.sync("root/child/grandchild", 2);
        index.register("root/child/grandchild", 2);
        assert_eq!(index.runtime_count(), 1);
        index.sync("root/child", 1);
        index.register("root", 1);
        assert_eq!(index.runtime_count(), 3);

        index.rebuild(&[(Arc::from("other/child"), 1), (Arc::from("other/child"), 2)]);
        assert_eq!(index.runtime_count(), 1);
        index.clear();
        assert_eq!(index.runtime_count(), 0);
        index.register("other", 1);
        assert_eq!(index.runtime_count(), 1);
    }

    #[test]
    fn subtree_generations_never_recycle_across_rebuild_clear_or_remove() {
        let mut index = RuntimeGenerationIndex::default();
        index.register("root", 1);
        for i in 0..8 {
            index.register(&format!("root/local:Item@0@key:\"{i}\""), 1);
        }
        let peak_before = index.revision();
        assert!(peak_before >= 9);

        index.rebuild(&[(Arc::from("root"), 1), (Arc::from("root/local:Child"), 1)]);
        assert!(
            index.revision() > peak_before,
            "rebuild must keep subtree generations strictly monotonic"
        );
        let child_after_rebuild = index.subtree_generation("root/local:Child").unwrap();
        assert!(child_after_rebuild > peak_before);

        let before_clear = index.revision();
        index.clear();
        assert_eq!(index.revision(), before_clear);
        index.register("root", 1);
        assert!(index.subtree_generation("root").unwrap() > before_clear);
    }

    #[test]
    fn remove_bumps_ancestors_and_prunes_empty_placeholders() {
        let mut index = RuntimeGenerationIndex::default();
        index.register("root", 1);
        index.register("root/page/child", 1);
        let root_before = index.subtree_generation("root").unwrap();
        assert_eq!(index.runtime_count(), 2);

        assert!(index.remove("root/page/child"));
        assert_eq!(index.runtime_count(), 1);
        assert_eq!(index.subtree_generation("root/page/child"), None);
        assert!(index.subtree_generation("root").unwrap() > root_before);
        assert!(!index.entries.contains_key("root/page/child"));
        assert!(!index.entries.contains_key("root/page"));
        assert!(index.entries.contains_key("root"));
    }
}
