//! Component-level render memoization.
//!
//! `render_import` re-evaluates every embedded/local component's template on
//! every surface rebuild, even when nothing that instance depends on changed.
//! This module caches each instance's built subtree and reuses it wholesale
//! when the cached inputs still hold:
//!
//! - the resolved props and typed handler calls, compared by fingerprint
//!   and then by value, so a hash collision cannot reuse another subtree,
//! - the aggregate runtime-generation stamp for the instance and every
//!   descendant (a nested child whose state changed bumps each enclosing
//!   cached subtree),
//! - the active theme (`Arc` pointer identity — `refresh_active_theme` swaps
//!   the `Arc` whenever the theme actually changes),
//! - the active locale,
//! - the container size the subtree was built against.
//!
//! Build side effects are replayed or vetoed via the mark counters on
//! `FrontendSurfaceComponent`: promoted-popover wrappers and error
//! placeholders inside a cached subtree re-set their presence flags on reuse;
//! surface-portal state writes (`pending_surface_states`) veto caching because
//! they must re-run every build.
//!
//! Cached nodes hold finalized styles and semantics before animation sampling.
//! Authored inputs remain position-independent. Runtime identity and interaction
//! annotations are refreshed by `finalize_tree`; event handlers are already
//! namespaced by instance key during attribute
//! construction. The cache is cleared by `reset_render_caches` (theme change,
//! locale change, source reload — the same sites that clear or invalidate the
//! runtimes map).
//!
//! Known contract limits (same reactivity contract as the rest of the shell):
//! only public script members are reactive. A template expression reading a
//! private `local` mutated by a handler was never guaranteed to re-render —
//! without memoization it merely re-evaluated opportunistically on unrelated
//! rebuilds. Repeated source occurrences and loop-rendered instances have
//! distinct runtime/cache identities. A `{#for}` can supply `key={expression}`
//! to retain that identity across reorders; unkeyed loops remain positional.

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use mesh_core_elements::{ComponentCompositionProps, EventHandlerCall, WidgetNode};

use super::FrontendSurfaceComponent;

pub(super) struct ComponentMemoEntry {
    props_fingerprint: u64,
    props: MemoProps,
    container_bits: (u32, u32),
    theme_ptr: usize,
    locale: String,
    /// Aggregate generation for the instance and all currently registered
    /// descendant runtimes. The runtime-generation index bumps this stamp on
    /// the affected ancestor path when a runtime changes or is added.
    subtree_generation: u64,
    /// The cached subtree contains promoted `<popover>` wrappers; reuse must
    /// re-set `has_promoted_popover_wrappers` so `finalize_tree` collapses them.
    marks_popover: bool,
    /// The cached subtree contains error placeholders; reuse must re-set
    /// `has_error_placeholders` so `finalize_tree` constrains them.
    marks_error: bool,
    /// Present when the parent projected content into this instance.
    projection: Option<ProjectionStamp>,
    node: WidgetNode,
}

/// Rows kept by [`mesh_core_frontend::FrontendCompositionResolver`], with the
/// theme and locale they were built in and the script their handlers call.
pub(super) struct KeptRows {
    callback_scope: std::sync::Weak<()>,
    theme_ptr: usize,
    locale: String,
    rows: mesh_core_frontend::BuiltRows,
}

/// What an instance's projected content was built from. The content belongs
/// to the host's template, so it is current only while nothing in the host's
/// runtime subtree has changed and the host itself has not been rebuilt
/// around different content of its own.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ProjectionStamp {
    host_generation: u64,
    host_epoch: u64,
}

pub(super) use crate::RuntimeGenerationIndex;

/// The authored inputs a memo lookup or store is keyed by.
#[derive(Clone, Copy)]
pub(super) enum MemoPropsRef<'a> {
    Component(
        &'a ComponentCompositionProps,
        &'a BTreeMap<String, EventHandlerCall>,
    ),
    Slot(&'a serde_json::Map<String, serde_json::Value>),
}

enum MemoProps {
    Component(ComponentCompositionProps, BTreeMap<String, EventHandlerCall>),
    Slot(serde_json::Map<String, serde_json::Value>),
}

impl MemoProps {
    fn new(props: MemoPropsRef<'_>) -> Self {
        match props {
            MemoPropsRef::Component(props, calls) => Self::Component(props.clone(), calls.clone()),
            MemoPropsRef::Slot(props) => Self::Slot(props.clone()),
        }
    }

    fn matches(&self, props: MemoPropsRef<'_>) -> bool {
        match (self, props) {
            (Self::Component(stored, stored_calls), MemoPropsRef::Component(props, calls)) => {
                stored == props && stored_calls == calls
            }
            (Self::Slot(stored), MemoPropsRef::Slot(props)) => stored == props,
            _ => false,
        }
    }
}

/// Snapshot of the side-effect mark counters taken before a child build.
#[derive(Clone, Copy)]
pub(super) struct MemoEffectMarks {
    popover: u64,
    error: u64,
    portal: u64,
    template_failure: u64,
}

pub(super) fn component_props_fingerprint(
    props: &ComponentCompositionProps,
    prop_handler_calls: &BTreeMap<String, EventHandlerCall>,
) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    props.values.len().hash(&mut hasher);
    for (key, value) in &props.values {
        key.hash(&mut hasher);
        value.hash(&mut hasher);
    }
    props.bindings.len().hash(&mut hasher);
    for (key, value) in &props.bindings {
        key.hash(&mut hasher);
        value.hash(&mut hasher);
    }
    props.callbacks.hash(&mut hasher);
    props.bind_this.hash(&mut hasher);
    prop_handler_calls.len().hash(&mut hasher);
    for (name, call) in prop_handler_calls {
        name.hash(&mut hasher);
        call.handler.hash(&mut hasher);
        call.args.len().hash(&mut hasher);
        for arg in &call.args {
            hash_json_value(arg, &mut hasher);
        }
    }
    hasher.finish()
}

use crate::hash_json_value;
pub(super) use crate::slot_props_fingerprint;

#[cfg(test)]
fn descendant_instance_prefix(instance_key: &str) -> String {
    let mut prefix = String::with_capacity(instance_key.len() + 1);
    prefix.push_str(instance_key);
    prefix.push('/');
    prefix
}

impl FrontendSurfaceComponent {
    pub(super) fn register_runtime_generation(&self, instance_key: &str, generation: u64) {
        self.observation_token_cache.set(None);
        self.runtime_generations
            .borrow_mut()
            .register(instance_key, generation);
    }

    pub(super) fn sync_runtime_generation(&self, instance_key: &str, generation: u64) {
        self.runtime_generations
            .borrow_mut()
            .sync(instance_key, generation);
    }

    pub(super) fn remove_runtime_generation(&self, instance_key: &str) {
        self.observation_token_cache.set(None);
        self.runtime_generations.borrow_mut().remove(instance_key);
    }

    pub(super) fn rebuild_runtime_generation_index(&self) {
        self.observation_token_cache.set(None);
        let runtimes = self.runtimes.lock().unwrap();
        let snapshot = runtimes
            .iter()
            .map(|(key, runtime)| {
                (
                    Arc::clone(key),
                    runtime.script_ctx.state().mutation_generation(),
                )
            })
            .collect::<Vec<_>>();
        drop(runtimes);
        self.runtime_generations.borrow_mut().rebuild(&snapshot);
    }

    fn ensure_runtime_generation_index(&self) {
        let runtime_count = self.runtimes.lock().unwrap().len();
        if self.runtime_generations.borrow().runtime_count() != runtime_count {
            self.rebuild_runtime_generation_index();
        }
    }

    fn runtime_subtree_generation(&self, instance_key: &str) -> Option<u64> {
        self.ensure_runtime_generation_index();
        self.runtime_generations
            .borrow()
            .subtree_generation(instance_key)
    }

    /// Returns a copy-on-write clone of the memoized subtree for `instance_key`
    /// when every cached input still holds, replaying the presence-flag side
    /// effects the cached subtree carries. Authored payload and descendant
    /// topology remain shared until runtime finalization mutates a specific
    /// node or child list. Returns `None` on any mismatch.
    pub(super) fn lookup_component_memo(
        &self,
        instance_key: &str,
        props_fingerprint: u64,
        props: MemoPropsRef<'_>,
        projection_host: Option<&str>,
        container_width: f32,
        container_height: f32,
    ) -> Option<WidgetNode> {
        let memo = self.component_memo.borrow();
        let entry = memo.get(instance_key)?;
        if entry.props_fingerprint != props_fingerprint
            || !entry.props.matches(props)
            || entry.container_bits != (container_width.to_bits(), container_height.to_bits())
            || entry.theme_ptr != std::sync::Arc::as_ptr(&self.active_theme.borrow()) as usize
            || entry.locale != self.locale.current()
        {
            return None;
        }
        if entry.subtree_generation != self.runtime_subtree_generation(instance_key)? {
            return None;
        }
        if entry.projection != projection_host.and_then(|host| self.projection_stamp(host))
            || (projection_host.is_some() && entry.projection.is_none())
        {
            return None;
        }
        if entry.marks_popover {
            self.has_promoted_popover_wrappers.set(true);
            self.popover_wrapper_marks
                .set(self.popover_wrapper_marks.get().wrapping_add(1));
        }
        if entry.marks_error {
            self.has_error_placeholders.set(true);
            self.error_placeholder_marks
                .set(self.error_placeholder_marks.get().wrapping_add(1));
        }
        self.component_memo_hits
            .set(self.component_memo_hits.get().wrapping_add(1));
        let node = entry.node.clone();
        drop(memo);
        if let Some(host) = projection_host {
            self.record_projected_memo_entry(instance_key, host);
        }
        Some(node)
    }

    pub(super) fn memo_effect_marks(&self) -> MemoEffectMarks {
        MemoEffectMarks {
            popover: self.popover_wrapper_marks.get(),
            error: self.error_placeholder_marks.get(),
            portal: self.portal_state_writes.get(),
            template_failure: self.template_expression_failure_marks.get(),
        }
    }

    /// Stores the built subtree for `instance_key` unless the build performed
    /// side effects that cannot be replayed from cache (surface-portal state
    /// writes or template expression failures). Popover-wrapper and
    /// error-placeholder marks are recorded on the entry so reuse re-sets the
    /// corresponding presence flags.
    pub(super) fn store_component_memo(
        &self,
        instance_key: &str,
        props_fingerprint: u64,
        props: MemoPropsRef<'_>,
        projection_host: Option<&str>,
        container_width: f32,
        container_height: f32,
        marks_before: MemoEffectMarks,
        node: &mut WidgetNode,
    ) {
        let instance = self.instance_keys.borrow_mut().intern(instance_key);
        node.set_memo_instance(instance.clone());
        if self.portal_state_writes.get() != marks_before.portal
            || self.template_expression_failure_marks.get() != marks_before.template_failure
        {
            // A nested surface portal published visibility state or a template
            // expression errored during this build; the subtree must re-run on
            // later builds so side effects replay and recovered expressions heal.
            self.component_memo.borrow_mut().remove(instance_key);
            return;
        }
        let Some(subtree_generation) = self.runtime_subtree_generation(instance_key) else {
            return;
        };
        let projection = projection_host.and_then(|host| self.projection_stamp(host));
        if projection_host.is_some() && projection.is_none() {
            self.component_memo.borrow_mut().remove(instance_key);
            return;
        }
        self.component_memo.borrow_mut().insert(
            instance,
            ComponentMemoEntry {
                props_fingerprint,
                props: MemoProps::new(props),
                container_bits: (container_width.to_bits(), container_height.to_bits()),
                theme_ptr: std::sync::Arc::as_ptr(&self.active_theme.borrow()) as usize,
                locale: self.locale.current().to_string(),
                subtree_generation,
                marks_popover: self.popover_wrapper_marks.get() != marks_before.popover,
                marks_error: self.error_placeholder_marks.get() != marks_before.error,
                projection,
                node: node.clone(),
            },
        );
        if let Some(host) = projection_host {
            self.record_projected_memo_entry(instance_key, host);
        }
    }

    /// Publish pre-animation projections only. Layout and runtime identities
    /// are refreshed on reuse; styles and semantics carry their own validity.
    pub(super) fn finalize_component_memo(&self, tree: &WidgetNode) {
        fn visit(node: &WidgetNode, memo: &mut HashMap<Arc<str>, ComponentMemoEntry>) {
            // A queued child-prop refresh splices a rebuilt child into its
            // ancestors' live nodes, so an ancestor's entry can still hold the
            // child's older shape. Its generation stamp already rules out
            // reuse; the entry is dropped rather than copied into.
            if let Some(key) = node.memo_instance()
                && let Some(entry) = memo.get_mut(key)
                && !entry.node.retain_finalization_from(node)
            {
                memo.remove(key);
            }
            for child in &node.children {
                visit(child, memo);
            }
        }
        visit(tree, &mut self.component_memo.borrow_mut());
    }

    fn callback_scope(&self, instance_key: &str) -> Option<std::sync::Weak<()>> {
        let runtimes = self.runtimes.lock().unwrap();
        Some(runtimes.get(instance_key)?.script_ctx.callback_scope())
    }

    pub(super) fn take_kept_rows(
        &self,
        instance_key: &str,
        loop_start: usize,
    ) -> Option<mesh_core_frontend::BuiltRows> {
        #[cfg(test)]
        if self.force_full_template_build {
            return None;
        }
        let instance = self.instance_keys.borrow_mut().intern(instance_key);
        if self
            .rows_kept_this_build
            .borrow()
            .contains(&(instance, loop_start))
        {
            return None;
        }
        self.built_rows
            .borrow_mut()
            .get_mut(instance_key)?
            .remove(&loop_start)
            .filter(|kept| {
                self.callback_scope(instance_key)
                    .is_some_and(|scope| scope.ptr_eq(&kept.callback_scope))
                    && kept.theme_ptr == Arc::as_ptr(&self.active_theme.borrow()) as usize
                    && kept.locale == self.locale.current()
            })
            .map(|kept| kept.rows)
    }

    pub(super) fn keep_rows(
        &self,
        instance_key: &str,
        loop_start: usize,
        rows: mesh_core_frontend::BuiltRows,
    ) {
        // A failing expression must run again to report its recovery.
        if self
            .template_expression_failures_this_pass
            .borrow()
            .iter()
            .any(|(instance, _)| instance == instance_key)
        {
            return;
        }
        let Some(callback_scope) = self.callback_scope(instance_key) else {
            return;
        };
        let instance = self.instance_keys.borrow_mut().intern(instance_key);
        self.rows_kept_this_build
            .borrow_mut()
            .insert((instance.clone(), loop_start));
        self.built_rows.borrow_mut().entry(instance).or_default().insert(
            loop_start,
            KeptRows {
                callback_scope,
                theme_ptr: Arc::as_ptr(&self.active_theme.borrow()) as usize,
                locale: self.locale.current().to_string(),
                rows,
            },
        );
    }

    pub(super) fn clear_component_memo(&self) {
        self.built_rows.borrow_mut().clear();
        self.component_memo.borrow_mut().clear();
        self.projection_epochs.borrow_mut().clear();
        self.projected_memo_entries_this_build.borrow_mut().clear();
    }

    fn record_projected_memo_entry(&self, instance_key: &str, host_instance_key: &str) {
        self.ensure_runtime_generation_index();
        let Some(host_own_generation) = self
            .runtime_generations
            .borrow()
            .own_generation(host_instance_key)
        else {
            return;
        };
        let mut interner = self.instance_keys.borrow_mut();
        let instance = interner.intern(instance_key);
        let host = interner.intern(host_instance_key);
        drop(interner);
        self.projected_memo_entries_this_build.borrow_mut().push((
            instance,
            host,
            host_own_generation,
        ));
    }

    /// Reconcile `ProjectionStamp`s recorded during this build once every
    /// sibling prop sync has settled. Mid-build `bump_path` calls from later
    /// siblings advance their shared host's `subtree_generation` without
    /// changing the host's own runtime state; refreshing entries whose host's
    /// own generation is unchanged keeps them consistent with the post-build
    /// index.
    pub(super) fn settle_projected_memo_stamps(&self) {
        let recorded = std::mem::take(&mut *self.projected_memo_entries_this_build.borrow_mut());
        if recorded.is_empty() {
            return;
        }
        self.ensure_runtime_generation_index();
        let mut memo = self.component_memo.borrow_mut();
        for (instance_key, host_key, host_own_generation) in recorded {
            if self.runtime_generations.borrow().own_generation(&host_key)
                != Some(host_own_generation)
            {
                continue;
            }
            if let Some(entry) = memo.get_mut(&instance_key)
                && entry.projection.is_some()
            {
                entry.projection = self.projection_stamp(&host_key);
            }
        }
    }

    fn projection_stamp(&self, host_instance_key: &str) -> Option<ProjectionStamp> {
        Some(ProjectionStamp {
            host_generation: self.runtime_subtree_generation(host_instance_key)?,
            host_epoch: self
                .projection_epochs
                .borrow()
                .get(host_instance_key)
                .copied()
                .unwrap_or(0),
        })
    }

    /// Record that `instance_key` is being rebuilt with projected content.
    /// Children it forwards that content to compare this epoch, because the
    /// rebuild leaves their own host's runtime generations untouched. Epochs
    /// never repeat, so an instance that was absent for several rebuilds
    /// cannot match a stale entry.
    pub(super) fn begin_projected_build(&self, instance_key: &Arc<str>) {
        let epoch = self.projection_epoch.get().wrapping_add(1);
        self.projection_epoch.set(epoch);
        self.projection_epochs
            .borrow_mut()
            .insert(Arc::clone(instance_key), epoch);
    }

    pub(super) fn clear_runtime_generation_index(&self) {
        self.observation_token_cache.set(None);
        self.runtime_generations.borrow_mut().clear();
    }

    #[cfg(test)]
    pub(super) fn component_memo_hit_count(&self) -> u64 {
        self.component_memo_hits.get()
    }

    #[cfg(test)]
    pub(super) fn component_memo_shares_authored_payload(
        &self,
        instance_key: &str,
        node: &WidgetNode,
    ) -> bool {
        self.component_memo
            .borrow()
            .get(instance_key)
            .is_some_and(|entry| entry.node.contains_shared_authored_payload_with(node))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descendant_instance_prefix_matches_legacy_format() {
        assert_eq!(
            descendant_instance_prefix("@mesh/panel/local:Toolbar"),
            "@mesh/panel/local:Toolbar/"
        );
    }

    // cargo test -p mesh-core-frontend-runtime --release -- runtime_generation_index_beats_descendant_scan --ignored --nocapture
    #[test]
    #[ignore = "release-only runtime-generation index benchmark"]
    fn runtime_generation_index_beats_descendant_scan() {
        let mut index = RuntimeGenerationIndex::default();
        let keys = (0..4096)
            .map(|index| Arc::<str>::from(format!("root/local:Child{index}")))
            .collect::<Vec<_>>();
        index.register("root", 1);
        for key in &keys {
            index.register(key, 1);
        }

        let iterations = 100_000;
        let scan_started = std::time::Instant::now();
        let mut scan_total = 0u64;
        for _ in 0..iterations {
            for key in &keys {
                scan_total = scan_total.wrapping_add(key.len() as u64);
            }
        }
        let scan_time = scan_started.elapsed();

        let index_started = std::time::Instant::now();
        let mut index_total = 0u64;
        for _ in 0..iterations {
            index_total = index_total
                .wrapping_add(index.subtree_generation("root").expect("root generation"));
        }
        let index_time = index_started.elapsed();

        eprintln!(
            "runtime-generation index: descendant scan {scan_time:?}; aggregate lookup {index_time:?}; ratio {:.2}x",
            scan_time.as_secs_f64() / index_time.as_secs_f64()
        );
        assert_ne!(scan_total, 0);
        assert_ne!(index_total, 0);
        assert!(index_time < scan_time);
    }
}
