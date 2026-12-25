//! Module grain report: how the installed modules are cut and shared.
//!
//! It measures the symptoms the grain rule names (spec 02 §5.4): modules
//! only one other module consumes, UI modules rooted by a single composition,
//! wide capability requests, and domain interfaces read without a shared
//! model. It is advisory; nothing here changes loading.

use super::{InstalledModuleGraph, ModuleKind, ModuleManifest};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// One module as the grain report sees it.
pub struct GrainInput<'a> {
    pub id: &'a str,
    pub manifest: &'a ModuleManifest,
    /// The module directory; its text files are counted as the module's size.
    pub root: Option<&'a Path>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GrainReport {
    pub modules: usize,
    pub kinds: BTreeMap<String, usize>,
    /// UI, library and interface modules exactly one other non-composition
    /// module imports or reads.
    pub single_consumer: Vec<GrainConsumer>,
    /// Every UI module with the compositions whose `compose.roots` mount it.
    pub ui_rooting: Vec<GrainUiModule>,
    /// Domain interface contracts and the UI modules that read them.
    pub domains: Vec<GrainDomain>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GrainConsumer {
    pub module: String,
    pub kind: String,
    pub consumer: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GrainUiModule {
    pub module: String,
    pub compositions: Vec<String>,
    pub lines: usize,
    pub capabilities: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GrainDomain {
    pub interface: String,
    /// Modules exporting a `model` library for this interface.
    pub models: Vec<String>,
    pub readers: Vec<String>,
    /// Readers that do not use any of `models`.
    pub without_model: Vec<String>,
}

impl GrainReport {
    /// UI modules grouped by how many compositions root them:
    /// `(rooting count, modules, lines)`, ascending by count.
    pub fn rooting_histogram(&self) -> Vec<(usize, usize, usize)> {
        let mut buckets = BTreeMap::<usize, (usize, usize)>::new();
        for module in &self.ui_rooting {
            let bucket = buckets.entry(module.compositions.len()).or_default();
            bucket.0 += 1;
            bucket.1 += module.lines;
        }
        buckets
            .into_iter()
            .map(|(count, (modules, lines))| (count, modules, lines))
            .collect()
    }

    /// Median and maximum required-capability count over UI modules rooted
    /// by exactly one composition.
    pub fn single_shell_capabilities(&self) -> Option<(f64, usize)> {
        let mut counts = self
            .ui_rooting
            .iter()
            .filter(|module| module.compositions.len() == 1)
            .map(|module| module.capabilities)
            .collect::<Vec<_>>();
        if counts.is_empty() {
            return None;
        }
        counts.sort_unstable();
        let middle = counts.len() / 2;
        let median = if counts.len() % 2 == 0 {
            (counts[middle - 1] + counts[middle]) as f64 / 2.0
        } else {
            counts[middle] as f64
        };
        Some((median, *counts.last().unwrap_or(&0)))
    }
}

impl InstalledModuleGraph {
    /// The grain report over every installed module, enabled or not.
    pub fn grain_report(&self) -> GrainReport {
        let inputs = self
            .modules()
            .into_iter()
            .map(|node| GrainInput {
                id: &node.id,
                manifest: &node.manifest,
                root: node.manifest_path.parent(),
            })
            .collect::<Vec<_>>();
        grain_report(&inputs)
    }
}

pub fn grain_report(inputs: &[GrainInput<'_>]) -> GrainReport {
    let manifests = inputs
        .iter()
        .map(|input| {
            let mut manifest = input.manifest.clone();
            manifest.normalize();
            (input.id, manifest, input.root)
        })
        .collect::<Vec<_>>();

    let mut report = GrainReport {
        modules: manifests.len(),
        ..GrainReport::default()
    };
    for (_, manifest, _) in &manifests {
        *report
            .kinds
            .entry(kind_name(manifest.mesh.kind))
            .or_default() += 1;
    }

    let contract_of = manifests
        .iter()
        .filter(|(_, manifest, _)| manifest.mesh.kind == ModuleKind::Interface)
        .filter_map(|(id, manifest, _)| Some((*id, manifest.mesh.interface.as_ref()?.name.clone())))
        .collect::<BTreeMap<_, _>>();
    let reads = |manifest: &ModuleManifest| -> BTreeSet<String> {
        let dependencies = &manifest.mesh.dependencies;
        dependencies
            .backend
            .keys()
            .chain(dependencies.optional_backend.keys())
            .cloned()
            .collect()
    };

    // Compositions select modules rather than import them; a module only one
    // shell mounts shows up in the rooting section instead.
    let mut consumers = BTreeMap::<&str, BTreeSet<&str>>::new();
    for (id, manifest, _) in &manifests {
        if manifest.mesh.kind == ModuleKind::Composition {
            continue;
        }
        for dependency in manifest.mesh.dependencies.modules.keys() {
            if dependency != id {
                consumers.entry(dependency.as_str()).or_default().insert(id);
            }
        }
        let read = reads(manifest);
        for (interface_module, contract) in &contract_of {
            if interface_module != id && read.contains(contract) {
                consumers.entry(interface_module).or_default().insert(id);
            }
        }
    }
    for (id, manifest, _) in &manifests {
        if !matches!(
            manifest.mesh.kind,
            ModuleKind::Ui | ModuleKind::Library | ModuleKind::Interface
        ) {
            continue;
        }
        if let Some(found) = consumers.get(id)
            && found.len() == 1
        {
            report.single_consumer.push(GrainConsumer {
                module: id.to_string(),
                kind: kind_name(manifest.mesh.kind),
                consumer: found.iter().next().unwrap().to_string(),
            });
        }
    }

    let mut rooted_by = BTreeMap::<String, BTreeSet<String>>::new();
    for (id, manifest, _) in &manifests {
        let Some(compose) = &manifest.mesh.compose else {
            continue;
        };
        for (instance, root) in &compose.roots {
            let module = if root.module.is_empty() {
                instance
                    .split_once('#')
                    .map_or(instance.as_str(), |(module, _)| module)
            } else {
                root.module.as_str()
            };
            rooted_by
                .entry(module.to_string())
                .or_default()
                .insert(id.to_string());
        }
    }
    for (id, manifest, root) in &manifests {
        if manifest.mesh.kind != ModuleKind::Ui {
            continue;
        }
        report.ui_rooting.push(GrainUiModule {
            module: id.to_string(),
            compositions: rooted_by
                .get(*id)
                .map(|set| set.iter().cloned().collect())
                .unwrap_or_default(),
            lines: root.map(text_lines).unwrap_or(0),
            capabilities: manifest.mesh.capabilities.required.len(),
        });
    }

    let models = manifests
        .iter()
        .filter(|(_, manifest, _)| {
            matches!(manifest.mesh.kind, ModuleKind::Ui | ModuleKind::Library)
        })
        .filter_map(|(id, manifest, root)| {
            let root = (*root)?;
            let exports_model = manifest
                .mesh
                .contributes
                .libraries
                .iter()
                .any(|library| root.join(&library.path).join("model.luau").is_file());
            exports_model.then(|| (*id, reads(manifest)))
        })
        .collect::<Vec<_>>();
    for contract in contract_of.values().collect::<BTreeSet<_>>() {
        let domain_models = models
            .iter()
            .filter(|(_, read)| read.contains(contract))
            .map(|(id, _)| id.to_string())
            .collect::<Vec<_>>();
        let mut domain = GrainDomain {
            interface: contract.clone(),
            models: domain_models.clone(),
            readers: Vec::new(),
            without_model: Vec::new(),
        };
        for (id, manifest, _) in &manifests {
            if manifest.mesh.kind != ModuleKind::Ui
                || domain_models.iter().any(|model| model == id)
                || !reads(manifest).contains(contract)
            {
                continue;
            }
            domain.readers.push(id.to_string());
            let uses_model = domain_models
                .iter()
                .any(|model| manifest.mesh.dependencies.modules.contains_key(model));
            if !uses_model {
                domain.without_model.push(id.to_string());
            }
        }
        if !domain.readers.is_empty() {
            report.domains.push(domain);
        }
    }
    report
}

fn kind_name(kind: ModuleKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Lines across the module's UTF-8 files, skipping hidden directories such as
/// a tracked fork's `.mesh-fork` snapshot.
fn text_lines(root: &Path) -> usize {
    let mut pending = vec![PathBuf::from(root)];
    let mut lines = 0;
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                if !entry.file_name().to_string_lossy().starts_with('.') {
                    pending.push(path);
                }
            } else if file_type.is_file()
                && let Ok(bytes) = std::fs::read(&path)
                && let Ok(text) = std::str::from_utf8(&bytes)
            {
                lines += text.lines().count();
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(json: serde_json::Value) -> ModuleManifest {
        ModuleManifest::from_json_str(&json.to_string()).unwrap()
    }

    fn module(name: &str, mesh: serde_json::Value) -> ModuleManifest {
        manifest(serde_json::json!({ "name": name, "version": "0.1.0", "mesh": mesh }))
    }

    fn report(modules: &[(&str, &ModuleManifest)]) -> GrainReport {
        let inputs = modules
            .iter()
            .map(|(id, manifest)| GrainInput {
                id,
                manifest,
                root: None,
            })
            .collect::<Vec<_>>();
        grain_report(&inputs)
    }

    #[test]
    fn reports_modules_with_a_single_consumer() {
        let widget = module(
            "@t/widget",
            serde_json::json!({"apiVersion":"0.1","kind":"ui"}),
        );
        let shared = module(
            "@t/shared",
            serde_json::json!({"apiVersion":"0.1","kind":"ui"}),
        );
        let bar = module(
            "@t/bar",
            serde_json::json!({"apiVersion":"0.1","kind":"ui",
                "uses":{"modules":{"@t/widget":"*","@t/shared":"*"}}}),
        );
        let dock = module(
            "@t/dock",
            serde_json::json!({"apiVersion":"0.1","kind":"ui","uses":{"modules":{"@t/shared":"*"}}}),
        );
        let shell = module(
            "@t/shell",
            serde_json::json!({"apiVersion":"0.1","kind":"composition",
                "uses":{"modules":{"@t/widget":"*"}},"compose":{}}),
        );
        let report = report(&[
            ("@t/widget", &widget),
            ("@t/shared", &shared),
            ("@t/bar", &bar),
            ("@t/dock", &dock),
            ("@t/shell", &shell),
        ]);
        assert_eq!(
            report.single_consumer,
            vec![GrainConsumer {
                module: "@t/widget".into(),
                kind: "ui".into(),
                consumer: "@t/bar".into(),
            }],
            "a composition selecting the widget is not a second consumer"
        );
    }

    #[test]
    fn counts_rooting_compositions_and_capabilities() {
        let bar = module(
            "@t/bar",
            serde_json::json!({"apiVersion":"0.1","kind":"ui",
                "uses":{"capabilities":["shell.surface","service.audio.read"]}}),
        );
        let menu = module(
            "@t/menu",
            serde_json::json!({"apiVersion":"0.1","kind":"ui"}),
        );
        let compose = |name: &str, roots: serde_json::Value| {
            module(
                name,
                serde_json::json!({"apiVersion":"0.1","kind":"composition","compose":{"roots":roots}}),
            )
        };
        let one = compose(
            "@t/one",
            serde_json::json!({"@t/bar#default":{"module":"@t/bar"},"@t/menu#default":{"module":"@t/menu"}}),
        );
        let two = compose(
            "@t/two",
            serde_json::json!({"@t/menu#default":{"module":"@t/menu"}}),
        );
        let report = report(&[
            ("@t/bar", &bar),
            ("@t/menu", &menu),
            ("@t/one", &one),
            ("@t/two", &two),
        ]);
        let bar = report
            .ui_rooting
            .iter()
            .find(|m| m.module == "@t/bar")
            .unwrap();
        assert_eq!(bar.compositions, vec!["@t/one".to_string()]);
        assert_eq!(bar.capabilities, 2);
        assert_eq!(report.rooting_histogram(), vec![(1, 1, 0), (2, 1, 0)]);
        assert_eq!(report.single_shell_capabilities(), Some((2.0, 2)));
    }

    #[test]
    fn domain_readers_without_a_model_are_listed() {
        let contract = module(
            "@t/audio-interface",
            serde_json::json!({"apiVersion":"0.1","kind":"interface",
                "interface":{"name":"t.audio","version":"1.0","contract":{"state":{}}}}),
        );
        let reader = |name: &str| {
            module(
                name,
                serde_json::json!({"apiVersion":"0.1","kind":"ui",
                    "uses":{"optionalInterfaces":{"t.audio":"^1.0"}}}),
            )
        };
        let bar = reader("@t/bar");
        let dock = reader("@t/dock");
        let report = report(&[
            ("@t/audio-interface", &contract),
            ("@t/bar", &bar),
            ("@t/dock", &dock),
        ]);
        assert_eq!(report.domains.len(), 1);
        let domain = &report.domains[0];
        assert_eq!(domain.interface, "t.audio");
        assert!(domain.models.is_empty());
        assert_eq!(
            domain.readers,
            vec!["@t/bar".to_string(), "@t/dock".to_string()]
        );
        assert_eq!(domain.without_model, domain.readers);
        assert!(
            report.single_consumer.is_empty(),
            "an interface read by two modules has two consumers"
        );
    }
}
