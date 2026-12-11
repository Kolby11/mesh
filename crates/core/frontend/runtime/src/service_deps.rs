use mesh_core_elements::{NodeId, WidgetNode};
use std::collections::{HashMap, HashSet};

/// Index of widget nodes that read each service field.
#[derive(Debug, Default)]
pub struct NodeServiceFieldDependencies {
    /// service → field → set of node_ids that read it. The nested shape keeps
    /// reverse lookups borrowed, avoiding two temporary String allocations for
    /// every service update field comparison.
    reverse: HashMap<String, HashMap<String, HashSet<NodeId>>>,
}

impl NodeServiceFieldDependencies {
    /// Build the dependency index from a fully-annotated WidgetNode tree.
    /// Must be called after `annotate_runtime_tree()` so `node.id` values are stable.
    pub fn build(root: &WidgetNode) -> Self {
        let mut deps = Self::default();
        collect_node_service_deps(root, &mut deps);
        deps
    }

    /// Returns node IDs that read `(service, field)`. Empty set if none.
    pub fn nodes_reading_field(&self, service: &str, field: &str) -> &HashSet<NodeId> {
        static EMPTY: std::sync::OnceLock<HashSet<NodeId>> = std::sync::OnceLock::new();
        self.reverse
            .get(service)
            .and_then(|fields| fields.get(field))
            .unwrap_or_else(|| EMPTY.get_or_init(HashSet::new))
    }
}

fn collect_node_service_deps(node: &WidgetNode, deps: &mut NodeServiceFieldDependencies) {
    for (service, field) in &node.service_field_reads {
        deps.reverse
            .entry(service.clone())
            .or_default()
            .entry(field.clone())
            .or_default()
            .insert(node.id);
    }
    for child in &node.children {
        collect_node_service_deps(child, deps);
    }
}

#[cfg(test)]
#[path = "service_deps_tests.rs"]
mod tests;
