use super::super::luau_scan;
use mesh_core_component::{
    Attribute, AttributeValue, ComponentFile, SourceTag, TemplateNode, parse_component_shared,
};
use std::path::{Path, PathBuf};

fn extract_icon_names_from_component(component: &ComponentFile) -> Vec<String> {
    let mut names = Vec::new();
    let Some(template) = &component.template else {
        return names;
    };

    for node in &template.root {
        collect_icon_names_from_template_node(node, &mut names);
    }
    names.sort();
    names.dedup();
    names
}

fn collect_icon_names_from_template_node(node: &TemplateNode, names: &mut Vec<String>) {
    match node {
        TemplateNode::Element(element) => {
            if element.tag_kind == SourceTag::Icon {
                for attribute in &element.attributes {
                    if attribute.name == "name"
                        && let AttributeValue::Static(name) = &attribute.value
                        && !name.is_empty()
                    {
                        names.push(name.clone());
                    }
                }
            }
            for child in &element.children {
                collect_icon_names_from_template_node(child, names);
            }
        }
        TemplateNode::If(node) => {
            for child in &node.then_children {
                collect_icon_names_from_template_node(child, names);
            }
            for child in &node.else_children {
                collect_icon_names_from_template_node(child, names);
            }
        }
        TemplateNode::For(node) => {
            for child in &node.children {
                collect_icon_names_from_template_node(child, names);
            }
        }
        TemplateNode::Component(component) => {
            for child in &component.children {
                collect_icon_names_from_template_node(child, names);
            }
        }
        TemplateNode::Slot(slot) => {
            for child in &slot.children {
                collect_icon_names_from_template_node(child, names);
            }
        }
        TemplateNode::Text(_) | TemplateNode::Expr(_) => {}
    }
}

/// Static call arguments a `.mesh` file's Luau supplies to the calls graph
/// scanning cross-checks.
#[derive(Debug, Default)]
pub(crate) struct MeshStaticCalls {
    /// Keys passed to `t("...")`.
    pub(crate) t_keys: Vec<String>,
    /// Channels passed to `mesh.events.publish("...")`.
    pub(crate) publish_channels: Vec<String>,
}

const MESH_SCANNED_CALLEES: [&str; 2] = ["t", "mesh.events.publish"];

/// Scan one `.mesh` file's Luau in a single parse pass.
///
/// Both halves of the file run Luau — the `<script>` chunk and every template
/// expression (`{t('nav.volume') .. suffix}`) — so both are collected and
/// handed to the parser together.
fn extract_mesh_static_calls_from_component(component: &ComponentFile) -> MeshStaticCalls {
    let mut sources = luau_scan::LuauSources::default();
    if let Some(script) = &component.script {
        sources.chunks.push(script.source.as_str());
    }
    if let Some(template) = &component.template {
        for node in &template.root {
            collect_luau_expressions_from_template_node(node, &mut sources.expressions);
        }
    }

    let mut found = luau_scan::static_call_string_arguments(&sources, &MESH_SCANNED_CALLEES);
    let publish_channels = found.pop().unwrap_or_default();
    let mut t_keys = found.pop().unwrap_or_default();
    if let Some(props) = &component.props {
        for prop in &props.props {
            for label in [&prop.label, &prop.description] {
                if let Some(mesh_core_component::LocalizedLabel::Translation { key, .. }) = label {
                    t_keys.push(key.clone());
                }
            }
        }
    }
    t_keys.sort();
    t_keys.dedup();
    MeshStaticCalls {
        t_keys,
        publish_channels,
    }
}

#[cfg(test)]
pub(crate) fn extract_t_keys_from_mesh_source(content: &str) -> Vec<String> {
    scan_mesh_source(content).static_calls.t_keys
}

#[cfg(test)]
pub(crate) fn extract_mesh_event_publish_channels(content: &str) -> Vec<String> {
    scan_mesh_source(content).static_calls.publish_channels
}

/// Interface events a backend `.luau` file emits through a provider-owned
/// `self.EventName:fire(...)` handle with a static name. Backend entrypoints are
/// plain Luau chunks, with no template half.
pub(crate) fn extract_backend_event_names(content: &str) -> Vec<String> {
    luau_scan::static_self_event_names_in_chunk(content)
}

fn collect_luau_expressions_from_template_node<'a>(
    node: &'a TemplateNode,
    expressions: &mut Vec<&'a str>,
) {
    match node {
        TemplateNode::Element(element) => {
            collect_luau_expressions_from_attributes(&element.attributes, expressions);
            for child in &element.children {
                collect_luau_expressions_from_template_node(child, expressions);
            }
        }
        TemplateNode::Component(component) => {
            collect_luau_expressions_from_attributes(&component.props, expressions);
            for child in &component.children {
                collect_luau_expressions_from_template_node(child, expressions);
            }
        }
        TemplateNode::Expr(expr) => expressions.push(expr.expression.as_str()),
        TemplateNode::If(node) => {
            expressions.push(node.condition.as_str());
            for child in node.then_children.iter().chain(&node.else_children) {
                collect_luau_expressions_from_template_node(child, expressions);
            }
        }
        TemplateNode::For(node) => {
            expressions.push(node.iterable.as_str());
            for child in &node.children {
                collect_luau_expressions_from_template_node(child, expressions);
            }
        }
        TemplateNode::Slot(slot) => {
            for child in &slot.children {
                collect_luau_expressions_from_template_node(child, expressions);
            }
        }
        TemplateNode::Text(_) => {}
    }
}

fn collect_luau_expressions_from_attributes<'a>(
    attributes: &'a [Attribute],
    expressions: &mut Vec<&'a str>,
) {
    for attribute in attributes {
        match &attribute.value {
            AttributeValue::Binding(expression) => expressions.push(expression.as_str()),
            AttributeValue::EventHandlerExpression { source, .. } => expressions.push(source),
            AttributeValue::EventHandlerCall { args, .. } => {
                expressions.extend(args.iter().map(String::as_str));
            }
            // A handler name, a bound variable name, and static text are not
            // expressions.
            AttributeValue::Static(_)
            | AttributeValue::TwoWayBinding(_)
            | AttributeValue::InstanceBinding(_)
            | AttributeValue::EventHandler(_) => {}
        }
    }
}

pub(crate) fn extract_frontend_interface_event_subscriptions(
    content: &str,
) -> Vec<(String, String)> {
    if !mesh_core_component::parser::may_have_interface_event_subscriptions(content) {
        return Vec::new();
    }
    let Ok(component) = parse_component_shared(content) else {
        return Vec::new();
    };
    let Some(script) = component.script.as_ref() else {
        return Vec::new();
    };
    let mut subscriptions = script.metadata.interface_event_subscriptions.clone();
    subscriptions.sort();
    subscriptions.dedup();
    subscriptions
}

fn extract_keybind_subscriptions_from_component(component: &ComponentFile) -> Vec<(String, bool)> {
    let mut subscriptions = Vec::new();
    let Some(template) = &component.template else {
        return subscriptions;
    };

    for node in &template.root {
        collect_keybind_subscriptions_from_template_node(node, &mut subscriptions);
    }
    subscriptions.sort();
    subscriptions.dedup();
    subscriptions
}

#[derive(Debug, Default)]
pub(crate) struct MeshSourceScan {
    pub(crate) color_literals: Vec<mesh_core_component::ComponentColorLiteral>,
    pub(crate) accessibility: Vec<mesh_core_component::AccessibilityLint>,
    pub(crate) token_reads: Vec<mesh_core_component::ThemeTokenRead>,
    pub(crate) icon_names: Vec<String>,
    pub(crate) static_calls: MeshStaticCalls,
    pub(crate) keybind_subscriptions: Vec<(String, bool)>,
}

pub(crate) fn scan_mesh_source(content: &str) -> MeshSourceScan {
    let Ok(component) = parse_component_shared(content) else {
        return MeshSourceScan::default();
    };
    MeshSourceScan {
        color_literals: mesh_core_component::component_color_literals(&component, content),
        accessibility: mesh_core_component::component_accessibility_lints(&component),
        token_reads: mesh_core_component::unknown_theme_token_reads(&component, content, &[]),
        icon_names: extract_icon_names_from_component(&component),
        static_calls: extract_mesh_static_calls_from_component(&component),
        keybind_subscriptions: extract_keybind_subscriptions_from_component(&component),
    }
}

fn collect_keybind_subscriptions_from_template_node(
    node: &TemplateNode,
    subscriptions: &mut Vec<(String, bool)>,
) {
    match node {
        TemplateNode::Element(element) => {
            collect_keybind_subscription_from_attributes(&element.attributes, subscriptions);
            for child in &element.children {
                collect_keybind_subscriptions_from_template_node(child, subscriptions);
            }
        }
        TemplateNode::If(node) => {
            for child in &node.then_children {
                collect_keybind_subscriptions_from_template_node(child, subscriptions);
            }
            for child in &node.else_children {
                collect_keybind_subscriptions_from_template_node(child, subscriptions);
            }
        }
        TemplateNode::For(node) => {
            for child in &node.children {
                collect_keybind_subscriptions_from_template_node(child, subscriptions);
            }
        }
        TemplateNode::Component(component) => {
            collect_keybind_subscription_from_attributes(&component.props, subscriptions);
            for child in &component.children {
                collect_keybind_subscriptions_from_template_node(child, subscriptions);
            }
        }
        TemplateNode::Slot(slot) => {
            for child in &slot.children {
                collect_keybind_subscriptions_from_template_node(child, subscriptions);
            }
        }
        TemplateNode::Text(_) | TemplateNode::Expr(_) => {}
    }
}

fn collect_keybind_subscription_from_attributes(
    attributes: &[Attribute],
    subscriptions: &mut Vec<(String, bool)>,
) {
    let has_handler = attributes
        .iter()
        .any(|attribute| attribute.name == "onkeybind");
    let Some(attribute) = attributes
        .iter()
        .find(|attribute| attribute.name == "keybind")
    else {
        return;
    };

    let action_id = match &attribute.value {
        AttributeValue::Static(value) => {
            let value = value.trim();
            (!value.is_empty() && !value.contains(['{', '}', '.'])).then_some(value)
        }
        AttributeValue::Binding(expression) => expression
            .trim()
            .strip_prefix("this.keybinds.")
            .and_then(|action| action.strip_suffix(".id"))
            .filter(|action| !action.is_empty() && !action.contains('.')),
        _ => None,
    };
    if let Some(action_id) = action_id {
        subscriptions.push((action_id.to_string(), has_handler));
    }
}

pub(super) fn is_declared_shell_event_channel(channel: &str) -> bool {
    matches!(
        channel,
        "shell.set-theme"
            | "shell.set-provider"
            | "shell.set-module-enabled"
            | "shell.set-module-prop"
            | "shell.unset-module-prop"
            | "shell.toggle-debug-overlay"
            | "shell.toggle-debug-layout-bounds"
            | "shell.toggle-debug-profiling"
            | "shell.run-debug-benchmark"
            | "shell.brightness-down"
            | "shell.brightness-up"
            | "shell.set-brightness"
            | "shell.toggle-calendar"
    )
}

/// Shell channels replaced by typed host calls (`mesh.shell.*`, `task.*`,
/// `mesh.locale.set`). Publishing one raises an error at runtime.
pub(super) fn is_removed_shell_event_channel(channel: &str) -> bool {
    matches!(
        channel,
        "shell.show-surface"
            | "shell.hide-surface"
            | "shell.toggle-surface"
            | "shell.hide-popover"
            | "shell.set-surface-role"
            | "shell.toggle-surface-role"
            | "shell.promote-widget"
            | "shell.demote-widget"
            | "shell.set-widget-role"
            | "shell.position-surface"
            | "shell.activate-popover"
            | "shell.set-locale"
            | "shell.schedule-handler"
            | "shell.cancel-handler"
    )
}

/// Largest single source file read during a module scan. The largest
/// shipped `.mesh` file is ~44 KiB; the budget leaves authoring headroom
/// while bounding what a malformed or hostile module can force into memory.
pub(super) const MAX_SOURCE_FILE_BYTES: u64 = 1024 * 1024;
/// Aggregate source bytes read from one module's scan root (shipped maximum
/// ~106 KiB across 7 files).
pub(super) const MAX_MODULE_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
/// Matching source files read from one module's scan root.
pub(super) const MAX_MODULE_SOURCE_FILES: usize = 2048;
/// Directory levels below the scan root that are walked.
pub(super) const MAX_SCAN_DEPTH: usize = 32;
/// Directory entries of any kind examined under one scan root.
pub(super) const MAX_SCAN_ENTRIES: usize = 16 * 1024;
/// Individually recorded rejections; further ones are counted in one summary.
pub(super) const MAX_SCAN_REJECTIONS: usize = 64;

/// Sources read from one scan root, plus the paths refused by the budgets
/// above with a one-line reason each.
#[derive(Debug, Default)]
pub(super) struct ScannedSources {
    pub(super) files: Vec<(PathBuf, String)>,
    pub(super) rejected: Vec<(PathBuf, String)>,
}

#[derive(Default)]
struct ScanBudget {
    bytes: u64,
    files: usize,
    entries: usize,
    omitted_rejections: usize,
    entries_exhausted: bool,
}

impl ScanBudget {
    fn reject(&mut self, results: &mut ScannedSources, path: PathBuf, reason: String) {
        if results.rejected.len() < MAX_SCAN_REJECTIONS {
            results.rejected.push((path, reason));
        } else {
            self.omitted_rejections += 1;
        }
    }
}

pub(super) fn scan_mesh_files_recursive(dir: &Path) -> Vec<(std::path::PathBuf, String)> {
    scan_files_recursive(dir, "mesh")
}

pub(super) fn scan_mesh_sources(dir: &Path) -> ScannedSources {
    scan_sources(dir, "mesh")
}

pub(super) fn scan_files_recursive(
    dir: &Path,
    extension: &str,
) -> Vec<(std::path::PathBuf, String)> {
    scan_sources(dir, extension).files
}

pub(super) fn scan_sources(dir: &Path, extension: &str) -> ScannedSources {
    let mut results = ScannedSources::default();
    let Ok(root_metadata) = std::fs::symlink_metadata(dir) else {
        return results;
    };
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return results;
    }
    let mut budget = ScanBudget::default();
    scan_files_recursive_into(dir, 0, extension, &mut budget, &mut results);
    if budget.entries_exhausted {
        budget.reject(
            &mut results,
            dir.to_path_buf(),
            format!(
                "module exceeds the {MAX_SCAN_ENTRIES}-entry scan budget; the rest was not scanned"
            ),
        );
    }
    if budget.omitted_rejections > 0 {
        results.rejected.push((
            dir.to_path_buf(),
            format!(
                "{} more sources were rejected by the scan budgets",
                budget.omitted_rejections
            ),
        ));
    }
    results
}

/// Links are skipped, so the walk stays under its root and meets each
/// directory once.
fn scan_files_recursive_into(
    dir: &Path,
    depth: usize,
    extension: &str,
    budget: &mut ScanBudget,
    results: &mut ScannedSources,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if budget.entries >= MAX_SCAN_ENTRIES {
            budget.entries_exhausted = true;
            return;
        }
        budget.entries += 1;
        let path = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            if depth >= MAX_SCAN_DEPTH {
                budget.reject(
                    results,
                    path,
                    format!(
                        "directory is nested deeper than the {MAX_SCAN_DEPTH}-level scan budget"
                    ),
                );
                continue;
            }
            scan_files_recursive_into(&path, depth + 1, extension, budget, results);
        } else if metadata.is_file() && path.extension().and_then(|e| e.to_str()) == Some(extension)
        {
            if budget.files >= MAX_MODULE_SOURCE_FILES {
                budget.reject(
                    results,
                    path,
                    format!("module exceeds the {MAX_MODULE_SOURCE_FILES}-file source budget"),
                );
                continue;
            }
            if metadata.len() > MAX_SOURCE_FILE_BYTES {
                budget.reject(
                    results,
                    path,
                    format!(
                        "source file is {} bytes, over the {MAX_SOURCE_FILE_BYTES}-byte budget",
                        metadata.len()
                    ),
                );
                continue;
            }
            let remaining = MAX_MODULE_SOURCE_BYTES.saturating_sub(budget.bytes);
            if metadata.len() > remaining {
                budget.reject(
                    results,
                    path,
                    format!("module exceeds the {MAX_MODULE_SOURCE_BYTES}-byte source budget"),
                );
                continue;
            }
            // Bound the read itself: the file may grow between stat and read.
            match read_bounded(&path, MAX_SOURCE_FILE_BYTES.min(remaining)) {
                Some(Ok(content)) => {
                    budget.files += 1;
                    budget.bytes += content.len() as u64;
                    results.files.push((path, content));
                }
                Some(Err(reason)) => budget.reject(results, path, reason),
                None => {}
            }
        }
    }
}

/// Read a UTF-8 file of at most `limit` bytes. `None` for an unreadable file
/// (skipped silently, as before); `Some(Err)` when it outgrew the budget.
fn read_bounded(path: &Path, limit: u64) -> Option<Result<String, String>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut content = String::new();
    file.take(limit + 1).read_to_string(&mut content).ok()?;
    if content.len() as u64 > limit {
        return Some(Err(format!(
            "source file grew past the {limit}-byte budget"
        )));
    }
    Some(Ok(content))
}

/// Facts read from each source file of a module, kept while the module's source
/// digest stays the same, so a graph load reads and parses only the modules
/// that changed since the last one.
pub(super) struct ModuleSourceMemo<T> {
    extension: &'static str,
    extract: fn(&str) -> T,
    by_root: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<PathBuf, (String, SourceFacts<T>)>>,
    >,
}

pub(super) type SourceFacts<T> = std::sync::Arc<Vec<(PathBuf, T)>>;

impl<T> ModuleSourceMemo<T> {
    const fn new(extension: &'static str, extract: fn(&str) -> T) -> Self {
        Self {
            extension,
            extract,
            by_root: std::sync::LazyLock::new(Default::default),
        }
    }

    /// One entry per source file under the module's `src` directory, or under
    /// the module itself when it has none.
    pub(super) fn get(&self, module: &super::InstalledModuleNode) -> SourceFacts<T> {
        let module_dir = module.manifest_path.parent().unwrap_or(Path::new("."));
        if let Some(digest) = &module.source_digest
            && let Ok(memo) = self.by_root.lock()
            && let Some((known, facts)) = memo.get(module_dir)
            && known == digest
        {
            return std::sync::Arc::clone(facts);
        }
        let src = module_dir.join("src");
        let scan_root = if src.is_dir() { &src } else { module_dir };
        let facts = scan_files_recursive(scan_root, self.extension)
            .into_iter()
            .map(|(path, content)| {
                let facts = (self.extract)(&content);
                (path, facts)
            })
            .collect::<Vec<_>>();
        let facts = std::sync::Arc::new(facts);
        if let Some(digest) = &module.source_digest
            && let Ok(mut memo) = self.by_root.lock()
        {
            memo.insert(
                module_dir.to_path_buf(),
                (digest.clone(), std::sync::Arc::clone(&facts)),
            );
        }
        facts
    }
}

/// Interface events a frontend module's components subscribe to.
pub(super) static FRONTEND_EVENT_SUBSCRIPTIONS: ModuleSourceMemo<Vec<(String, String)>> =
    ModuleSourceMemo::new("mesh", extract_frontend_interface_event_subscriptions);

/// Events a backend module's scripts publish.
pub(super) static BACKEND_EVENT_NAMES: ModuleSourceMemo<Vec<String>> =
    ModuleSourceMemo::new("luau", extract_backend_event_names);

#[cfg(test)]
mod source_budget_tests {
    use super::*;

    #[test]
    fn oversized_sources_are_rejected_with_reasons() {
        let dir = std::env::temp_dir().join(format!(
            "mesh-scan-budget-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        std::fs::write(dir.join("small.mesh"), "<box/>").unwrap();
        std::fs::write(
            dir.join("nested/huge.mesh"),
            vec![b'x'; MAX_SOURCE_FILE_BYTES as usize + 1],
        )
        .unwrap();
        std::fs::write(dir.join("ignored.txt"), "not a source").unwrap();

        let scanned = scan_mesh_sources(&dir);
        assert_eq!(scanned.files.len(), 1);
        assert!(scanned.files[0].0.ends_with("small.mesh"));
        assert_eq!(scanned.rejected.len(), 1);
        assert!(scanned.rejected[0].0.ends_with("huge.mesh"));
        assert!(scanned.rejected[0].1.contains("budget"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mesh-scan-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn deep_trees_stop_at_the_depth_budget() {
        let dir = scratch_dir("depth");
        let mut deepest = dir.clone();
        for level in 0..MAX_SCAN_DEPTH + 4 {
            deepest = deepest.join(format!("d{level}"));
        }
        std::fs::create_dir_all(&deepest).unwrap();
        std::fs::write(deepest.join("unreachable.mesh"), "<box/>").unwrap();
        std::fs::write(dir.join("d0/shallow.mesh"), "<box/>").unwrap();

        let scanned = scan_mesh_sources(&dir);
        assert_eq!(scanned.files.len(), 1);
        assert!(scanned.files[0].0.ends_with("shallow.mesh"));
        assert_eq!(scanned.rejected.len(), 1);
        assert!(scanned.rejected[0].1.contains("scan budget"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn non_source_entries_count_against_the_entry_budget() {
        let dir = scratch_dir("entries");
        for index in 0..MAX_SCAN_ENTRIES + 8 {
            std::fs::write(dir.join(format!("{index}.txt")), "").unwrap();
        }

        let scanned = scan_mesh_sources(&dir);
        assert!(scanned.files.is_empty());
        assert_eq!(scanned.rejected.len(), 1);
        assert!(scanned.rejected[0].1.contains("entry scan budget"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn many_rejected_sources_are_summarized() {
        let dir = scratch_dir("rejections");
        for index in 0..MAX_SCAN_REJECTIONS + 10 {
            std::fs::File::create(dir.join(format!("{index}.mesh")))
                .unwrap()
                .set_len(MAX_SOURCE_FILE_BYTES + 1)
                .unwrap();
        }

        let scanned = scan_mesh_sources(&dir);
        assert_eq!(scanned.rejected.len(), MAX_SCAN_REJECTIONS + 1);
        assert_eq!(
            scanned.rejected.last().unwrap().1,
            "10 more sources were rejected by the scan budgets"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
