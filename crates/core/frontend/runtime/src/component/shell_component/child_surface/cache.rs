use super::*;
use mesh_core_elements::{FrameSnapshot, LayoutRect, NodeId};

/// The rect a promoted popup's painted geometry stays within while a layout
/// animation resizes it, in the parent tree's layout coordinates.
pub(in crate::component) type PopupEnvelope<'a> = &'a dyn Fn(NodeId) -> Option<LayoutRect>;

fn visit() {
    mesh_core_elements::frame_work::visit(
        mesh_core_elements::frame_work::Pass::ChildSurfaceRequests,
    );
}

fn reference_names(node: &WidgetNode) -> impl Iterator<Item = &str> {
    node.mesh_key().into_iter().chain(node.bind_this()).chain(
        [Prop::Ref, Prop::Id]
            .into_iter()
            .filter_map(|prop| node.attributes.text(prop)),
    )
}

fn is_candidate(node: &WidgetNode) -> bool {
    node.is_promoted_window()
        || source_element_tag(node) == "popover"
        || node.computed_style.position == mesh_core_elements::style::Position::Absolute
}

fn is_fixed(node: &WidgetNode) -> bool {
    node.computed_style.position == mesh_core_elements::style::Position::Fixed
}

fn nodes_at_path<'a>(root: &'a WidgetNode, path: &[usize]) -> Option<Vec<&'a WidgetNode>> {
    let mut nodes = vec![root];
    visit();
    for &index in path {
        visit();
        nodes.push(nodes.last()?.children.get(index)?);
    }
    Some(nodes)
}

#[derive(Default)]
struct Candidate {
    path: Vec<usize>,
    dependencies: HashSet<NodeId>,
    /// Every node beneath the candidate is a dependency. Kept as a flag so a
    /// large popover does not index each descendant.
    subtree: bool,
    explicit: Vec<ChildSurfaceRequest>,
    overflow: Vec<ChildSurfaceRequest>,
    diagnostics: Vec<ChildSurfaceDiagnostic>,
}

/// Requests retain their dependencies on trigger geometry, ancestor policy
/// and descendant paint extents. Revisions publish with the finalized frame.
#[derive(Default)]
pub(in crate::component) struct ChildSurfaceCache {
    root: Option<NodeId>,
    revision: Option<u64>,
    candidates: HashMap<NodeId, Candidate>,
    dependents: HashMap<NodeId, HashSet<NodeId>>,
    subtree_candidates: HashSet<NodeId>,
    fixed: HashSet<NodeId>,
    /// `fixed` nodes and their ancestors; padding walks skip covered clips
    /// everywhere else.
    may_contain_fixed: HashSet<NodeId>,
    /// Every popover anchor reference in the tree. Only these names are
    /// resolved, so other nodes' names are neither stored nor compared.
    wanted: HashSet<String>,
    /// The first node in tree order holding each wanted reference.
    references: HashMap<String, (NodeId, Vec<usize>)>,
    /// The wanted references each node in `references` resolves.
    held: HashMap<NodeId, Vec<String>>,
    known: HashSet<NodeId>,
    requests: Vec<ChildSurfaceRequest>,
    diagnostics: Vec<ChildSurfaceDiagnostic>,
    /// The shadow reserve measured when each popup's current envelope began.
    /// Painted descendants move every frame; re-measuring would reconfigure
    /// the popup each frame instead of once per envelope.
    envelope_reserves: HashMap<NodeId, (LayoutRect, (u32, u32, u32, u32))>,
}

impl ChildSurfaceCache {
    pub(in crate::component) fn matches(&self, tree: &WidgetNode, revision: u64) -> bool {
        self.root == Some(tree.id) && self.revision == Some(revision)
    }

    pub(in crate::component) fn requests(&self) -> &[ChildSurfaceRequest] {
        &self.requests
    }
    pub(in crate::component) fn diagnostics(&self) -> &[ChildSurfaceDiagnostic] {
        &self.diagnostics
    }

    pub(in crate::component) fn update(
        &mut self,
        tree: &WidgetNode,
        snapshot: Option<&FrameSnapshot>,
        dirty: &HashSet<NodeId>,
        structural: bool,
        revision: u64,
        envelope: PopupEnvelope<'_>,
    ) {
        let mut rebuild = structural || self.root != Some(tree.id) || self.revision.is_none();
        let mut affected = HashSet::new();
        let mut inserted = Vec::new();
        if !rebuild && !dirty.is_empty() {
            // Visit a shared ancestor only once. An affected subtree stays
            // affected for the whole batch, even when later paths reuse it.
            let mut paths = smallvec::SmallVec::<[(&[usize], NodeId); 8]>::new();
            for &id in dirty {
                let Some(path) = snapshot.and_then(|snapshot| snapshot.node_path(id)) else {
                    rebuild = true;
                    break;
                };
                paths.push((path, id));
            }
            paths.sort_unstable_by_key(|&(path, _)| path);
            let mut stack = smallvec::SmallVec::<[&WidgetNode; 8]>::new();
            let mut previous: &[usize] = &[];
            'paths: for (path, id) in paths {
                let shared = previous.iter().zip(path).take_while(|(a, b)| a == b).count();
                stack.truncate(shared + 1);
                if stack.is_empty() {
                    visit();
                    stack.push(tree);
                    if self.subtree_candidates.contains(&tree.id) {
                        affected.insert(tree.id);
                    }
                }
                let mut node = *stack.last().unwrap();
                for &index in &path[shared..] {
                    visit();
                    let Some(child) = node.children.get(index) else {
                        rebuild = true;
                        break 'paths;
                    };
                    if self.subtree_candidates.contains(&child.id) {
                        affected.insert(child.id);
                    }
                    node = child;
                    stack.push(node);
                }
                previous = path;
                if node.id != id
                    || !self.known.contains(&id)
                    || !self.references_unchanged(node, path)
                    || is_fixed(node) != self.fixed.contains(&id)
                {
                    rebuild = true;
                    break;
                }
                if let Some(candidates) = self.dependents.get(&id) {
                    affected.extend(candidates);
                }
                if is_candidate(node) && !self.candidates.contains_key(&id) {
                    inserted.push((id, path.to_vec()));
                }
            }
        }
        if rebuild {
            affected.clear();
            self.candidates.clear();
            self.dependents.clear();
            self.subtree_candidates.clear();
            self.fixed.clear();
            self.may_contain_fixed.clear();
            self.wanted.clear();
            self.references.clear();
            self.held.clear();
            self.known.clear();
            self.requests.clear();
            self.diagnostics.clear();
            /// First holder of each name in tree order, with its path's
            /// range in a shared buffer.
            type Seen<'t> = HashMap<&'t str, (NodeId, std::ops::Range<usize>)>;
            fn record<'t>(
                cache: &mut ChildSurfaceCache,
                node: &'t WidgetNode,
                path: &mut Vec<usize>,
                ancestors: &mut Vec<NodeId>,
                seen: &mut Seen<'t>,
                paths: &mut Vec<usize>,
            ) {
                visit();
                cache.known.insert(node.id);
                if is_fixed(node) {
                    cache.fixed.insert(node.id);
                    cache.may_contain_fixed.insert(node.id);
                    for ancestor in ancestors.iter().rev() {
                        if !cache.may_contain_fixed.insert(*ancestor) {
                            break;
                        }
                    }
                }
                if let Some(reference) = node.popover_anchor_reference()
                    && !cache.wanted.contains(reference)
                {
                    cache.wanted.insert(reference.to_owned());
                }
                for name in reference_names(node) {
                    seen.entry(name).or_insert_with(|| {
                        let start = paths.len();
                        paths.extend_from_slice(path);
                        (node.id, start..paths.len())
                    });
                }
                if is_candidate(node) {
                    cache.candidates.insert(
                        node.id,
                        Candidate {
                            path: path.clone(),
                            ..Default::default()
                        },
                    );
                }
                ancestors.push(node.id);
                for (index, child) in node.children.iter().enumerate() {
                    path.push(index);
                    record(cache, child, path, ancestors, seen, paths);
                    path.pop();
                }
                ancestors.pop();
            }
            let (mut seen, mut paths) = (HashMap::new(), Vec::new());
            record(self, tree, &mut Vec::new(), &mut Vec::new(), &mut seen, &mut paths);
            for reference in &self.wanted {
                if let Some((id, range)) = seen.get(reference.as_str()) {
                    self.references
                        .insert(reference.clone(), (*id, paths[range.clone()].to_vec()));
                    self.held.entry(*id).or_default().push(reference.clone());
                }
            }
            affected.extend(self.candidates.keys().copied());
        } else {
            for (id, path) in inserted {
                self.candidates.insert(
                    id,
                    Candidate {
                        path,
                        ..Default::default()
                    },
                );
                affected.insert(id);
            }
        }
        for id in affected.iter().copied() {
            let Some(mut candidate) = self.candidates.remove(&id) else {
                continue;
            };
            for dependency in &candidate.dependencies {
                if let Some(dependents) = self.dependents.get_mut(dependency) {
                    dependents.remove(&id);
                }
            }
            candidate.dependencies.clear();
            candidate.subtree = false;
            self.subtree_candidates.remove(&id);
            candidate.explicit.clear();
            candidate.overflow.clear();
            candidate.diagnostics.clear();
            if let Some(nodes) = nodes_at_path(tree, &candidate.path) {
                let node = *nodes.last().unwrap();
                if node.id == id && is_candidate(node) {
                    self.evaluate(tree, &nodes, &mut candidate, envelope);
                    for dependency in &candidate.dependencies {
                        self.dependents.entry(*dependency).or_default().insert(id);
                    }
                    if candidate.subtree {
                        self.subtree_candidates.insert(id);
                    }
                    self.candidates.insert(id, candidate);
                }
            }
        }
        if rebuild || !affected.is_empty() {
            let mut ordered: Vec<_> = self.candidates.values().collect();
            ordered.sort_by(|a, b| a.path.cmp(&b.path));
            self.requests.clear();
            self.diagnostics.clear();
            if let Some(root) = ordered
                .first()
                .filter(|candidate| candidate.path.is_empty())
            {
                self.requests.extend(root.explicit.iter().cloned());
            }
            // An overflow copy paints its node's whole subtree, so escaping
            // descendants of a copied node get no copy of their own. Paths
            // are in tree order: a copied ancestor precedes its descendants.
            let mut copied: Option<&[usize]> = None;
            for candidate in &ordered {
                if candidate.overflow.is_empty()
                    || copied.is_some_and(|ancestor| candidate.path.starts_with(ancestor))
                {
                    continue;
                }
                copied = Some(&candidate.path);
                self.requests.extend(candidate.overflow.iter().cloned());
            }
            for candidate in &ordered {
                if !candidate.path.is_empty() {
                    self.requests.extend(candidate.explicit.iter().cloned());
                }
                self.diagnostics
                    .extend(candidate.diagnostics.iter().cloned());
            }
        }
        self.root = Some(tree.id);
        self.revision = Some(revision);
    }

    fn evaluate(
        &mut self,
        tree: &WidgetNode,
        nodes: &[&WidgetNode],
        candidate: &mut Candidate,
        envelope: PopupEnvelope<'_>,
    ) {
        let node = *nodes.last().unwrap();
        let ancestors = &nodes[..nodes.len() - 1];
        // A closed popup and every candidate beneath it map nothing. Only
        // reopening that boundary can make outer geometry relevant again.
        if let Some(closed) = nodes.iter().rev().find(|ancestor| {
            ancestor.id != tree.id
                && source_element_tag(ancestor) == "popover"
                && !ancestor.is_promoted_window()
                && !ancestor.is_popover_open()
        }) {
            candidate.dependencies.insert(closed.id);
            candidate.dependencies.insert(node.id);
            return;
        }
        candidate
            .dependencies
            .extend(nodes.iter().map(|node| node.id));
        if nodes.iter().any(|node| node.is_render_target()) {
            return;
        }
        let Some(key) = node.mesh_key() else {
            return;
        };
        let path = candidate.path.clone();
        // A popover inside a promoted wrapper is excluded from parent hit
        // testing, so an anchorless one anchors at its own laid-out box.
        let bounds = || {
            mesh_core_interaction::find_node_bounds_by_path(tree, &path, node.id, visit).or_else(
                || {
                    ancestors.last().filter(|parent| parent.is_promoted_popover())?;
                    let (x, y) = ancestors.iter().fold((0.0, 0.0), |(x, y), ancestor| {
                        let scroll = ancestor.resolved_scroll_metrics();
                        (x - scroll.x, y - scroll.y)
                    });
                    Some((
                        node.layout.x + x,
                        node.layout.y + y,
                        node.layout.x + x + node.layout.width,
                        node.layout.y + y + node.layout.height,
                    ))
                },
            )
        };
        let explicit_blocked = ancestors.iter().any(|ancestor| {
            ancestor.is_promoted_window()
                || (source_element_tag(ancestor) == "popover"
                    && !ancestor.is_popover_open()
                    && ancestor.id != tree.id)
        });
        let overflow_blocked = tree.is_promoted_window()
            || ancestors.iter().any(|ancestor| {
                (source_element_tag(ancestor) == "popover" && ancestor.id != tree.id)
                    || ancestor.computed_style.overflow_x.clips_contents()
                    || ancestor.computed_style.overflow_y.clips_contents()
            });
        let popup_extents = !explicit_blocked
            && !node.is_promoted_window()
            && source_element_tag(node) == "popover"
            && (node.is_popover_open() || node.id == tree.id);
        let overflow_extents = !candidate.path.is_empty()
            && !overflow_blocked
            && source_element_tag(node) != "popover"
            && node.computed_style.position == mesh_core_elements::style::Position::Absolute;
        candidate.subtree = popup_extents || overflow_extents;
        if !explicit_blocked {
            if node.is_promoted_window() {
                candidate.explicit.push(ChildSurfaceRequest {
                    node_key: key.to_owned(),
                    kind: ChildSurfaceKind::Window,
                    anchor_rect: bounds_to_i32_rect((
                        node.layout.x,
                        node.layout.y,
                        node.layout.x + node.layout.width,
                        node.layout.y + node.layout.height,
                    )),
                    content_size: content_size(node),
                    content_padding: (0, 0, 0, 0),
                    placement: PopoverPlacement::default(),
                    popover_trigger: None,
                });
            } else if source_element_tag(node) == "popover"
                && (node.is_popover_open() || node.id == tree.id)
            {
                self.popover_request(tree, node, candidate, bounds, envelope);
            }
        }
        if !candidate.path.is_empty()
            && !overflow_blocked
            && source_element_tag(node) != "popover"
            && node.computed_style.position == mesh_core_elements::style::Position::Absolute
            && let Some(bounds) = bounds()
            && bounds_escape_container(
                bounds,
                (
                    tree.layout.x,
                    tree.layout.y,
                    tree.layout.x + tree.layout.width,
                    tree.layout.y + tree.layout.height,
                ),
            )
        {
            let anchor_rect = bounds_to_i32_rect(bounds);
            let mut placement = PopoverPlacement::default();
            placement.anchor = mesh_core_elements::PopoverAnchor::TopLeft;
            placement.gravity = mesh_core_elements::PopoverGravity::TopLeft;
            candidate.overflow.push(ChildSurfaceRequest {
                node_key: key.to_owned(),
                kind: ChildSurfaceKind::Overflow,
                anchor_rect,
                content_size: (anchor_rect.2 as u32, anchor_rect.3 as u32),
                content_padding: self.padding(node),
                placement,
                popover_trigger: None,
            });
        }
    }

    fn popover_request(
        &mut self,
        tree: &WidgetNode,
        node: &WidgetNode,
        candidate: &mut Candidate,
        own_bounds: impl FnOnce() -> Option<(f32, f32, f32, f32)>,
        envelope: PopupEnvelope<'_>,
    ) {
        let key = node.mesh_key().unwrap();
        let placement = match PopoverPlacement::from_node(node) {
            Ok(placement) => placement,
            Err(diagnostics) => {
                candidate
                    .diagnostics
                    .extend(diagnostics.into_iter().map(|diagnostic| {
                        ChildSurfaceDiagnostic::Placement {
                            node_key: key.to_owned(),
                            diagnostic,
                        }
                    }));
                return;
            }
        };
        let trigger = node
            .popover_anchor_reference()
            .map(|reference| PopoverTriggerReference {
                reference: reference.to_owned(),
            });
        if trigger.is_none()
            && let Some(reference) = popover_anchor_attribute_value(node)
        {
            candidate
                .diagnostics
                .push(ChildSurfaceDiagnostic::MissingTrigger {
                    node_key: key.to_owned(),
                    reference: PopoverTriggerReference {
                        reference: reference.to_owned(),
                    },
                });
            return;
        }
        let bounds = if let Some(trigger) = &trigger {
            self.references
                .get(&trigger.reference)
                .and_then(|(_, path)| {
                    let nodes = nodes_at_path(tree, path)?;
                    candidate
                        .dependencies
                        .extend(nodes.iter().map(|node| node.id));
                    let node = *nodes.last()?;
                    let (mut x, mut y) = (0.0, 0.0);
                    for ancestor in &nodes[..nodes.len() - 1] {
                        let scroll = ancestor.resolved_scroll_metrics();
                        x -= scroll.x;
                        y -= scroll.y;
                    }
                    Some((
                        node.layout.x + x,
                        node.layout.y + y,
                        node.layout.x + x + node.layout.width,
                        node.layout.y + y + node.layout.height,
                    ))
                })
        } else {
            own_bounds()
        };
        if let Some(bounds) = bounds {
            let content_padding = self.enveloped_padding(node, envelope(node.id));
            candidate.explicit.push(ChildSurfaceRequest {
                node_key: key.to_owned(),
                kind: ChildSurfaceKind::Popover,
                anchor_rect: bounds_to_i32_rect(bounds),
                content_size: content_size(node),
                content_padding,
                placement,
                popover_trigger: trigger,
            });
        } else if let Some(reference) = trigger {
            candidate
                .diagnostics
                .push(ChildSurfaceDiagnostic::MissingTrigger {
                    node_key: key.to_owned(),
                    reference,
                });
        }
    }
}

impl ChildSurfaceCache {
    /// Whether a dirty node's names leave every wanted reference resolving
    /// to the same node. Tree order is fixed between rebuilds, so a holder
    /// later than the resolved one cannot displace it.
    fn references_unchanged(&self, node: &WidgetNode, path: &[usize]) -> bool {
        node.popover_anchor_reference()
            .is_none_or(|reference| self.wanted.contains(reference))
            && reference_names(node).all(|name| {
                !self.wanted.contains(name)
                    || self.references.get(name).is_some_and(|(holder, holder_path)| {
                        *holder == node.id || holder_path.as_slice() < path
                    })
            })
            && self.held.get(&node.id).is_none_or(|held| {
                held.iter()
                    .all(|reference| reference_names(node).any(|name| name == reference))
            })
    }

    fn padding(&self, node: &WidgetNode) -> (u32, u32, u32, u32) {
        popover_content_padding_with(node, |node| self.may_contain_fixed.contains(&node.id))
    }

    /// The popup keeps its final content size, so the compositor places,
    /// constrains and accepts input over the final box; the room an animated
    /// box needs around it joins the transparent padding. The popup is
    /// configured once when an envelope begins and once when it ends.
    fn enveloped_padding(
        &mut self,
        node: &WidgetNode,
        envelope: Option<LayoutRect>,
    ) -> (u32, u32, u32, u32) {
        let Some(envelope) = envelope else {
            self.envelope_reserves.remove(&node.id);
            return self.padding(node);
        };
        let reserve = match self.envelope_reserves.get(&node.id) {
            Some((recorded, reserve)) if *recorded == envelope => *reserve,
            _ => {
                let reserve = self.padding(node);
                self.envelope_reserves.insert(node.id, (envelope, reserve));
                reserve
            }
        };
        let layout = node.layout;
        let slack = |extent: f32| extent.max(0.0).ceil() as u32;
        (
            reserve.0 + slack(layout.x - envelope.x),
            reserve.1 + slack(layout.y - envelope.y),
            reserve.2 + slack(envelope.x + envelope.width - layout.x - layout.width),
            reserve.3 + slack(envelope.y + envelope.height - layout.y - layout.height),
        )
    }
}

fn content_size(node: &WidgetNode) -> (u32, u32) {
    let scale = mesh_core_render::FractionalScale::identity();
    (
        scale.physical_extent_f32(node.layout.width),
        scale.physical_extent_f32(node.layout.height),
    )
}

#[cfg(test)]
mod tests;
