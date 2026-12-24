//! Keyed-loop row memoization.
//!
//! A structural change to a keyed `{#for}` (rows added, removed or moved)
//! rebuilds the loop. When every expression in the loop body reads only the
//! loop item, a row is a function of its item and of the inputs all rows of
//! the loop share, so rows built before are reused for equal items and only
//! new or changed rows are built.
//!
//! The compiler decides which loops qualify and reports the shared inputs it
//! knows ([`KeyedRowInputs`]); this module adds the active theme and the
//! instance's callback epoch, which covers the handlers rows bind. A loop
//! whose inputs differ from the remembered ones forgets its rows.
//!
//! Like component memo entries, remembered rows receive finalized styles and
//! semantics from the live tree after a rebuild. A live node is matched to
//! its row through the address of the loop identity string they share.
//!
//! Rows the last build did not use stay for a later one, up to
//! [`RETAINED_ROWS`] per loop, so filtering a list and widening it again
//! rebuilds nothing. A loop that builds more than [`MAX_REMEMBERED_ROWS`]
//! rows is not remembered.

use std::collections::HashMap;
use std::sync::Arc;

use mesh_core_elements::{ComputedStyle, WidgetNode};
use mesh_core_frontend::KeyedRowInputs;

use super::FrontendSurfaceComponent;
use super::memo::MemoEffectMarks;

/// Rows kept per loop beyond those its last build used.
const RETAINED_ROWS: usize = 64;

/// Rows one build of a loop may use before the loop stops being remembered.
const MAX_REMEMBERED_ROWS: usize = 512;

#[derive(Default)]
pub(super) struct KeyedRowMemo {
    loops: HashMap<Arc<str>, HashMap<usize, LoopRows>>,
    /// Address of a remembered node's loop identity to that node.
    by_identity: HashMap<usize, RowNode>,
    build: u64,
    /// Side-effect marks taken when the row being built was not found.
    marks: Option<MemoEffectMarks>,
    #[cfg(test)]
    pub(super) hits: u64,
}

struct RowNode {
    instance: Arc<str>,
    loop_start: usize,
    row: Arc<str>,
    node: usize,
}

struct LoopRows {
    inputs: LoopInputs,
    rows: HashMap<Arc<str>, RowEntry>,
    /// The build in progress; rows it used carry the same number.
    build: u64,
    used: usize,
}

struct LoopInputs {
    template: usize,
    parent_style: ComputedStyle,
    container: (u32, u32),
    style_props: u64,
    style_rules: usize,
    namespace_handlers: bool,
    windowed: bool,
    theme: usize,
    callback_epoch: u64,
}

struct RowEntry {
    item: serde_json::Value,
    nodes: Vec<WidgetNode>,
    used: u64,
}

fn identity_address(node: &WidgetNode) -> Option<usize> {
    node.loop_identity().map(|identity| identity.as_ptr() as usize)
}

fn refresh_class_tokens(node: &mut WidgetNode) {
    node.refresh_class_tokens_cache();
    node.children.iter_mut().for_each(refresh_class_tokens);
}

impl KeyedRowMemo {
    pub(super) fn clear(&mut self) {
        self.loops.clear();
        self.by_identity.clear();
        self.marks = None;
    }

    /// Forget every row of `instance`: its live rows were changed in place,
    /// or its runtime is gone.
    pub(super) fn forget_instance(&mut self, instance: &str) {
        if self.loops.remove(instance).is_some() {
            self.by_identity
                .retain(|_, node| node.instance.as_ref() != instance);
        }
    }

    fn unindex(by_identity: &mut HashMap<usize, RowNode>, entry: &RowEntry) {
        for node in &entry.nodes {
            if let Some(address) = identity_address(node) {
                by_identity.remove(&address);
            }
        }
    }

    fn begin(
        &mut self,
        instance: &Arc<str>,
        inputs: &KeyedRowInputs<'_>,
        theme: usize,
        callback_epoch: u64,
    ) {
        self.build = self.build.wrapping_add(1);
        let loop_start = inputs.loop_start;
        let container = (
            inputs.container.container_width.to_bits(),
            inputs.container.container_height.to_bits(),
        );
        let loops = self.loops.entry(Arc::clone(instance)).or_default();
        if let Some(rows) = loops.get_mut(&loop_start)
            && rows.inputs.template == inputs.template
            && rows.inputs.container == container
            && rows.inputs.style_props == inputs.style_props
            && rows.inputs.style_rules == inputs.style_rules
            && rows.inputs.namespace_handlers == inputs.namespace_handlers
            && rows.inputs.windowed == inputs.windowed
            && rows.inputs.theme == theme
            && rows.inputs.callback_epoch == callback_epoch
            && rows.inputs.parent_style == *inputs.parent_style
        {
            rows.build = self.build;
            rows.used = 0;
            return;
        }
        let inputs = LoopInputs {
            template: inputs.template,
            parent_style: inputs.parent_style.clone(),
            container,
            style_props: inputs.style_props,
            style_rules: inputs.style_rules,
            namespace_handlers: inputs.namespace_handlers,
            windowed: inputs.windowed,
            theme,
            callback_epoch,
        };
        if let Some(stale) = loops.remove(&loop_start) {
            for entry in stale.rows.values() {
                Self::unindex(&mut self.by_identity, entry);
            }
        }
        loops.insert(
            loop_start,
            LoopRows {
                inputs,
                rows: HashMap::new(),
                build: self.build,
                used: 0,
            },
        );
    }

    fn reuse(
        &mut self,
        instance: &str,
        loop_start: usize,
        row: &str,
        item: &serde_json::Value,
    ) -> Option<Vec<WidgetNode>> {
        let rows = self.loops.get_mut(instance)?.get_mut(&loop_start)?;
        rows.used += 1;
        let entry = rows.rows.get_mut(row)?;
        // A row already used by this build repeats a key; the second
        // occurrence is built with its positional identity.
        if entry.used == rows.build || entry.item != *item {
            return None;
        }
        entry.used = rows.build;
        #[cfg(test)]
        {
            self.hits += 1;
        }
        Some(entry.nodes.clone())
    }

    fn store(
        &mut self,
        instance: &str,
        loop_start: usize,
        row: &str,
        item: &serde_json::Value,
        nodes: &[WidgetNode],
    ) {
        let Some((instance, _)) = self.loops.get_key_value(instance) else {
            return;
        };
        let instance = Arc::clone(instance);
        let Some(rows) = self
            .loops
            .get_mut(&instance)
            .and_then(|loops| loops.get_mut(&loop_start))
        else {
            return;
        };
        if rows.rows.get(row).is_some_and(|entry| entry.used == rows.build)
            || nodes.is_empty()
            || nodes.iter().any(|node| node.loop_identity().is_none())
        {
            return;
        }
        if let Some(previous) = rows.rows.remove(row) {
            Self::unindex(&mut self.by_identity, &previous);
        }
        let row: Arc<str> = Arc::from(row);
        let mut entry = RowEntry {
            item: item.clone(),
            nodes: nodes.to_vec(),
            used: rows.build,
        };
        // A reused node keeps its finalized style and is not matched again,
        // which is what fills a built node's class tokens.
        entry.nodes.iter_mut().for_each(refresh_class_tokens);
        for (index, node) in entry.nodes.iter().enumerate() {
            if let Some(address) = identity_address(node) {
                self.by_identity.insert(
                    address,
                    RowNode {
                        instance: Arc::clone(&instance),
                        loop_start,
                        row: Arc::clone(&row),
                        node: index,
                    },
                );
            }
        }
        rows.rows.insert(row, entry);
    }

    fn end(&mut self, instance: &str, loop_start: usize) {
        let Some(loops) = self.loops.get_mut(instance) else {
            return;
        };
        let Some(rows) = loops.get_mut(&loop_start) else {
            return;
        };
        if rows.used > MAX_REMEMBERED_ROWS {
            for entry in rows.rows.values() {
                Self::unindex(&mut self.by_identity, entry);
            }
            loops.remove(&loop_start);
            return;
        }
        let build = rows.build;
        let unused = rows.rows.values().filter(|entry| entry.used != build).count();
        if unused <= RETAINED_ROWS {
            return;
        }
        let mut ages: Vec<u64> = rows
            .rows
            .values()
            .filter(|entry| entry.used != build)
            .map(|entry| build.wrapping_sub(entry.used))
            .collect();
        ages.sort_unstable();
        let oldest_kept = ages[RETAINED_ROWS - 1];
        let by_identity = &mut self.by_identity;
        rows.rows.retain(|_, entry| {
            let keep = build.wrapping_sub(entry.used) <= oldest_kept;
            if !keep {
                Self::unindex(by_identity, entry);
            }
            keep
        });
    }

    /// Copy `live`'s finalized projections into the remembered node it was
    /// cloned from. Returns whether `live` is such a node, whose subtree is
    /// then covered.
    pub(super) fn retain_finalization(&mut self, live: &WidgetNode) -> bool {
        let Some(indexed) = identity_address(live).and_then(|address| self.by_identity.get(&address))
        else {
            return false;
        };
        let (instance, loop_start, row) = (
            Arc::clone(&indexed.instance),
            indexed.loop_start,
            Arc::clone(&indexed.row),
        );
        let node = indexed.node;
        let Some(rows) = self
            .loops
            .get_mut(&instance)
            .and_then(|loops| loops.get_mut(&loop_start))
        else {
            return true;
        };
        let retained = rows
            .rows
            .get_mut(&row)
            .and_then(|entry| entry.nodes.get_mut(node))
            .is_some_and(|node| node.retain_finalization_from(live));
        if !retained && let Some(entry) = rows.rows.remove(&row) {
            Self::unindex(&mut self.by_identity, &entry);
        }
        true
    }
}

impl FrontendSurfaceComponent {
    pub(super) fn begin_keyed_row_memo(
        &self,
        instance_key: &str,
        inputs: &KeyedRowInputs<'_>,
    ) -> bool {
        #[cfg(test)]
        if self.force_full_template_build || std::env::var_os("MESH_KEYED_ROW_MEMO_OFF").is_some()
        {
            return false;
        }
        let Some(callback_epoch) = self
            .runtimes
            .lock()
            .ok()
            .and_then(|runtimes| Some(runtimes.get(instance_key)?.script_ctx.callback_epoch()))
        else {
            return false;
        };
        let instance = self.instance_keys.borrow_mut().intern(instance_key);
        self.keyed_row_memo.borrow_mut().begin(
            &instance,
            inputs,
            Arc::as_ptr(&self.active_theme.borrow()) as usize,
            callback_epoch,
        );
        true
    }

    pub(super) fn reuse_keyed_row_memo(
        &self,
        instance_key: &str,
        loop_start: usize,
        row: &str,
        item: &serde_json::Value,
    ) -> Option<Vec<WidgetNode>> {
        let mut memo = self.keyed_row_memo.borrow_mut();
        let nodes = memo.reuse(instance_key, loop_start, row, item);
        memo.marks = nodes.is_none().then(|| self.memo_effect_marks());
        nodes
    }

    pub(super) fn store_keyed_row_memo(
        &self,
        instance_key: &str,
        loop_start: usize,
        row: &str,
        item: &serde_json::Value,
        nodes: &[WidgetNode],
    ) {
        let mut memo = self.keyed_row_memo.borrow_mut();
        // A row whose build failed an expression or wrote surface state must
        // be built again so the effect replays or the expression recovers.
        if memo
            .marks
            .take()
            .is_some_and(|before| before == self.memo_effect_marks())
        {
            memo.store(instance_key, loop_start, row, item, nodes);
        }
    }

    pub(super) fn end_keyed_row_memo(&self, instance_key: &str, loop_start: usize) {
        self.keyed_row_memo.borrow_mut().end(instance_key, loop_start);
    }
}
