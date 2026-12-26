use super::super::*;
use crate::manifest::CapabilitiesSection;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

static ENV_LOCK: Mutex<()> = Mutex::new(());

pub(super) struct EnvGuard {
    key: &'static str,
    old: Option<String>,
    _lock: MutexGuard<'static, ()>,
}

impl EnvGuard {
    pub(super) fn set(key: &'static str, value: Option<&str>) -> Self {
        let lock = ENV_LOCK.lock().unwrap();
        let old = std::env::var(key).ok();
        unsafe {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
        Self {
            key,
            old,
            _lock: lock,
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        unsafe {
            match &self.old {
                Some(value) => std::env::set_var(self.key, value),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

pub(super) fn temp_dir(name: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "mesh-{name}-{}-{nonce}-{sequence}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

pub(super) fn interface_relationship_manifest(
    relationship: Option<&str>,
    extends: Option<&str>,
) -> String {
    let relationship_json = relationship
        .map(|relationship| format!(r#","relationship":"{relationship}""#))
        .unwrap_or_default();
    let extends_json = extends
        .map(|extends| format!(r#","extends":"{extends}""#))
        .unwrap_or_default();
    format!(
        r#"{{
  "name": "@alice/example-interface",
  "version": "1.0.0",
  "mesh": {{
    "apiVersion": "0.1",
    "kind": "interface",
    "interface": {{
      "name": "alice.example",
      "version": "1.0",
      "file": "interface.toml",
      "domain": "example"{extends_json}{relationship_json}
    }}
  }}
}}"#
    )
}

pub(super) fn obvious_semantic_icon_literals(source: &str) -> std::collections::HashSet<String> {
    let prefixes = [
        "audio-volume-",
        "battery-",
        "media-playback-",
        "preferences-",
        "weather-",
        "window-",
    ];
    source
        .split('"')
        .skip(1)
        .step_by(2)
        .filter(|literal| prefixes.iter().any(|prefix| literal.starts_with(prefix)))
        .filter(|literal| {
            !literal.ends_with("-widget")
                && !literal.ends_with("-button")
                && !literal.ends_with("-glyph")
                && !literal.ends_with("-value")
        })
        .map(str::to_string)
        .collect()
}

pub(super) fn loaded_module(
    name: &str,
    kind: ModuleKind,
    dependencies: MeshDependencies,
    provides: Vec<MeshProvidesDeclaration>,
    contributes: MeshContributes,
) -> LoadedModuleManifest {
    LoadedModuleManifest {
        manifest: std::sync::Arc::new(ModuleManifest {
            name: name.into(),
            version: "0.1.0".into(),
            description: None,
            license: None,
            repository: None,
            keywords: Vec::new(),
            homepage: None,
            screenshots: Vec::new(),
            private: false,
            mesh: MeshModuleSection {
                normalized: false,
                api_version: "0.1".into(),
                min_runtime: None,
                kind,
                entry: None,
                uses: MeshUses::default(),
                compositors: Default::default(),
                capabilities: CapabilitiesSection::default(),
                i18n: MeshI18nSupport::default(),
                entrypoints: MeshEntrypoints::default(),
                keybinds: crate::manifest::KeybindsSection::default(),
                dependencies,
                provides: MeshProvides::default(),
                implements: provides,
                interface: None,
                interfaces: Vec::new(),
                extension_points: Default::default(),
                compose: None,
                extends: None,
                hosts: Default::default(),
                contributes,
                icons: None,
                fonts: None,
                icon_pack: None,
                font_pack: None,
                sound_pack: None,
                icon_requirements: crate::manifest::IconRequirementsSection::default(),
                accessibility: None,
                surface: None,
                surface_layout: (kind == ModuleKind::Ui).then(Default::default),
                theme: None,
                experimental: serde_json::Value::Null,
            },
        }),
        path: PathBuf::from(format!("{name}/module.json")),
        source: ModuleManifestSource::CanonicalModuleJson,
        diagnostics: Vec::new(),
        source_digest: None,
    }
}

pub(super) fn declare_frontend_surface_contract(module: &mut LoadedModuleManifest) {
    std::sync::Arc::make_mut(&mut module.manifest).mesh.accessibility = Some(crate::manifest::AccessibilitySection {
        role: Some("application".into()),
        label: None,
        description: None,
    });
    std::sync::Arc::make_mut(&mut module.manifest).mesh.surface_layout = Some(crate::manifest::SurfaceLayoutSection {
        keyboard_mode: Some("on_demand".into()),
        ..Default::default()
    });
}

pub(super) fn root_with_modules(
    modules: &[(&str, ModuleKind)],
    providers: &[(&str, &str)],
    layout: Option<&str>,
) -> RootModuleGraphManifest {
    RootModuleGraphManifest {
        schema_version: 1,
        modules_dir: "modules".into(),
        capability_approvals: Default::default(),
        trust_policy: Default::default(),
        modules: modules
            .iter()
            .map(|(id, kind)| {
                (
                    (*id).into(),
                    InstalledModuleEntry {
                        kind: *kind,
                        path: format!("modules/{id}"),
                        enabled: true,
                    },
                )
            })
            .collect(),
        disabled: Vec::new(),
        providers: providers
            .iter()
            .map(|(interface, module_id)| ((*interface).into(), (*module_id).into()))
            .collect(),
        layout: layout.map(|entrypoint| RootLayoutSelection {
            entrypoint: entrypoint.into(),
        }),
        theme: None,
    }
}

/// Give a backend fixture an inline typed declaration for each interface it
/// implements: every runnable service needs an explicit contract.
pub(super) fn with_inline_contracts(mut module: LoadedModuleManifest) -> LoadedModuleManifest {
    let declarations = module
        .manifest
        .mesh
        .implements
        .iter()
        .map(|provided| MeshInterfaceDeclaration {
            name: provided.interface.clone(),
            version: Some(provided.version.clone().unwrap_or_else(|| "1.0".into())),
            contract: Some(serde_json::json!({})),
            ..Default::default()
        })
        .collect::<Vec<_>>();
    std::sync::Arc::make_mut(&mut module.manifest).mesh.interfaces.extend(declarations);
    module
}

/// [`with_inline_contracts`] over a whole fixture module list.
pub(super) fn typed(modules: Vec<LoadedModuleManifest>) -> Vec<LoadedModuleManifest> {
    modules.into_iter().map(with_inline_contracts).collect()
}

pub(super) fn audio_modules() -> Vec<LoadedModuleManifest> {
    vec![
        with_inline_contracts(loaded_module(
            "@mesh/pipewire-audio",
            ModuleKind::Backend,
            MeshDependencies::default(),
            vec![MeshProvidesDeclaration {
                interface: "mesh.audio".into(),
                version: None,
                base_module: None,
                provider: Some("pipewire".into()),
                label: Some(crate::manifest::LocalizedText::Literal(
                    "PipeWire".to_string(),
                )),
                priority: 100,
                features: Vec::new(),
                demand: Default::default(),
            }],
            MeshContributes::default(),
        )),
        loaded_module(
            "@mesh/pulseaudio-audio",
            ModuleKind::Backend,
            MeshDependencies::default(),
            vec![MeshProvidesDeclaration {
                interface: "mesh.audio".into(),
                version: None,
                base_module: None,
                provider: Some("pulseaudio".into()),
                label: Some(crate::manifest::LocalizedText::Literal(
                    "PulseAudio".to_string(),
                )),
                priority: 50,
                features: Vec::new(),
                demand: Default::default(),
            }],
            MeshContributes::default(),
        ),
    ]
}

pub(super) fn interface_module(
    module_id: &str,
    name: &str,
    domain: &str,
    relationship: InterfaceRelationship,
    extends: Option<&str>,
) -> LoadedModuleManifest {
    let mut module = loaded_module(
        module_id,
        ModuleKind::Interface,
        MeshDependencies::default(),
        Vec::new(),
        MeshContributes::default(),
    );
    std::sync::Arc::make_mut(&mut module.manifest).version = "1.0.0".into();
    std::sync::Arc::make_mut(&mut module.manifest).mesh.interface = Some(MeshInterfaceDeclaration {
        name: name.into(),
        version: Some("1.0".into()),
        contract: Some(serde_json::json!({})),
        domain: Some(domain.into()),
        extends: extends.map(str::to_string),
        relationship: Some(relationship),
        reason: None,
    });
    module
}

pub(super) fn collect_mesh_files(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_mesh_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "mesh") {
            out.push(path);
        }
    }
}

/// Legacy inventory fixtures must not inherit the developer's active profile.
pub(super) fn shipped_graph_path() -> &'static std::path::Path {
    static GRAPH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    GRAPH.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../..")
            .canonicalize()
            .unwrap();
        let dir = temp_dir("shipped-graph");
        let mut graph: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("config/module.json")).unwrap()).unwrap();
        graph["mesh"]["modulesDir"] = PathBuf::from("../".repeat(dir.ancestors().count() - 1))
            .join(root.strip_prefix("/").unwrap())
            .join("modules")
            .to_string_lossy()
            .into_owned()
            .into();
        let path = dir.join("module.json");
        fs::write(&path, serde_json::to_vec(&graph).unwrap()).unwrap();
        path
    })
}
