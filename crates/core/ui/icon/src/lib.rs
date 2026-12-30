use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

mod bindings;
mod fallback;
mod host_theme;
mod registry;
mod xdg;

pub use bindings::{
    FontAsset, FrontendIconBindings, IconMapping, IconPackBindings, parse_target,
    validate_canonical_identity,
};
pub use fallback::{
    BuiltInIconFallback, MISSING_ICON_SVG, fallback_stage, semantic_fallback_names,
};
pub use registry::{
    IconPackValidation, IconRegistry, IconResolution, IconResolutionProvenance,
    NEGATIVE_LOOKUP_LIFETIME, ResolvedTarget, SupportedAxes, validate_icon_mapping,
    validate_icon_pack,
};
pub use xdg::{
    MAX_FONT_BYTES, MAX_GLYPH_MAP_BYTES, MAX_GLYPH_MAP_ENTRIES, parse_glyph_map_bytes,
    parse_glyph_map_bytes_with_cancellation, validate_font_bytes, warm_host_theme_index,
};

/// Bounds applied before a manifest becomes part of a resource snapshot.
/// Keeping these limits in the icon contract makes shell and tooling agree on
/// the maximum amount of mapping metadata a candidate may retain.
pub const MAX_ICON_PACK_MAPPINGS: usize = 100_000;
pub const MAX_ICON_PACK_VOCABULARY_OWNERS: usize = 10_000;
pub const MAX_ICON_PACK_FONT_REQUIREMENTS: usize = 256;
pub const MAX_ICON_PACK_THEME_REQUIREMENTS: usize = 256;
pub const MAX_ICON_MAPPING_NAME_BYTES: usize = 512;
pub const MAX_ICON_MAPPING_TARGET_BYTES: usize = 2_048;

pub type IconRegistryHandle = Arc<Mutex<IconRegistry>>;

static DEFAULT_REGISTRY: OnceLock<RwLock<IconRegistryHandle>> = OnceLock::new();

fn default_registry() -> IconRegistryHandle {
    DEFAULT_REGISTRY
        .get_or_init(|| RwLock::new(Arc::new(Mutex::new(IconRegistry::empty()))))
        .read()
        .expect("default icon registry lock is not poisoned")
        .clone()
}

static MODULE_REGISTRY_PINS: OnceLock<RwLock<std::collections::HashMap<String, IconRegistryHandle>>> =
    OnceLock::new();

fn module_registry_pins() -> &'static RwLock<std::collections::HashMap<String, IconRegistryHandle>> {
    MODULE_REGISTRY_PINS.get_or_init(Default::default)
}

/// The registry module-scoped lookups for `module_id` use: a pinned one, else
/// the default.
fn registry_for_module(module_id: &str) -> IconRegistryHandle {
    let pins = module_registry_pins()
        .read()
        .expect("icon registry pins lock is not poisoned");
    match pins.get(module_id) {
        Some(registry) => registry.clone(),
        None => {
            drop(pins);
            default_registry()
        }
    }
}

/// Keep resolving `modules` against `registry` after the default registry is
/// replaced, until [`clear_module_registry_pins`]. A profile switch pins the
/// outgoing modules to the registry they were mounted with, so their exit
/// frames keep their own pack chains while the incoming registry lacks them.
/// Replaces any earlier pins.
pub fn pin_module_registries(
    modules: impl IntoIterator<Item = String>,
    registry: IconRegistryHandle,
) {
    let mut pins = module_registry_pins()
        .write()
        .expect("icon registry pins lock is not poisoned");
    pins.clear();
    pins.extend(modules.into_iter().map(|module| (module, registry.clone())));
}

/// Drop every pin made by [`pin_module_registries`].
pub fn clear_module_registry_pins() {
    module_registry_pins()
        .write()
        .expect("icon registry pins lock is not poisoned")
        .clear();
}

/// Atomically publish the complete graph/profile-authorized icon registry.
///
/// Readers that already hold the previous handle finish against that
/// last-known-good snapshot. New readers observe the candidate as a whole,
/// including its explicit host resource catalog and all module bindings.
pub fn replace_default_registry(registry: IconRegistryHandle) {
    *DEFAULT_REGISTRY
        .get_or_init(|| RwLock::new(Arc::new(Mutex::new(IconRegistry::empty()))))
        .write()
        .expect("default icon registry lock is not poisoned") = registry;
    mesh_core_resources::advance_resource_revision();
}

/// Whether a file icon preserves its source colours. Symbolic assets inherit tint.
pub fn file_icon_is_multicolor(path: &Path) -> bool {
    let name = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    !name.ends_with("-symbolic")
        && !name.ends_with(".symbolic")
        && !path.components().any(|part| part.as_os_str() == "symbolic")
}

/// Resolve an icon name to a file path using the active committed icon
/// registry. Before a graph/profile publishes its resource snapshot, the
/// default registry is intentionally empty.
///
/// Explicit file paths are still accepted for compatibility with older callers.
/// Semantic names therefore resolve only from graph/profile-authorized packs
/// and the host catalog captured by that snapshot.
pub fn resolve_icon(name: &str, size: u32) -> Option<PathBuf> {
    resolve_icon_result(name, size).path()
}

/// Resolve an icon name using the shared default registry and preserve
/// diagnostic details for missing semantic icons.
pub fn resolve_icon_result(name: &str, size: u32) -> IconResolution {
    let p = Path::new(name);
    if p.is_file() {
        return IconResolution::Found {
            semantic_name: name.into(),
            candidate: p.display().to_string(),
            target: ResolvedTarget::File(p.to_path_buf()),
            multicolor: file_icon_is_multicolor(p),
            provenance: IconResolutionProvenance {
                owner_module: None,
                pack_id: None,
                candidate: p.display().to_string(),
                fallback_stage: "direct-path".into(),
            },
        };
    }

    default_registry().lock().unwrap().resolve(name, size)
}

/// Resolve an icon using an explicit registry.
pub fn resolve_icon_with_registry(
    registry: &mut IconRegistry,
    name: &str,
    size: u32,
) -> IconResolution {
    registry.resolve(name, size)
}

/// Resolve an icon synchronously for a module via the shared default registry.
/// Module bindings (declared mappings, user overrides and preferred pack) take
/// precedence over shell-wide profile defaults.
pub fn resolve_icon_for_module(module_id: &str, name: &str, size: u32) -> IconResolution {
    let p = Path::new(name);
    if p.is_file() {
        return IconResolution::Found {
            semantic_name: name.into(),
            candidate: p.display().to_string(),
            target: ResolvedTarget::File(p.to_path_buf()),
            multicolor: file_icon_is_multicolor(p),
            provenance: IconResolutionProvenance {
                owner_module: None,
                pack_id: None,
                candidate: p.display().to_string(),
                fallback_stage: "direct-path".into(),
            },
        };
    }
    registry_for_module(module_id)
        .lock()
        .unwrap()
        .resolve_for_module(module_id, name, size)
}

/// Resolve from cached targets and prepared bindings without filesystem access.
/// A busy registry or an unprepared higher-priority candidate returns `None`.
pub fn prepared_icon_for_module(module_id: &str, name: &str, size: u32) -> Option<IconResolution> {
    registry_for_module(module_id)
        .try_lock()
        .ok()?
        .prepared_resolution(module_id, name, size)
}

/// A module's icon lookup bound to the registry that module resolves against
/// when the lookup is made. A worker that runs it later keeps that registry,
/// so a retiring profile surface's queued lookups still resolve against its
/// own pack chains after the hand-off clears its pin.
#[derive(Clone)]
pub struct ModuleIconLookup {
    registry: IconRegistryHandle,
    module_id: String,
}

impl ModuleIconLookup {
    pub fn new(module_id: impl Into<String>) -> Self {
        let module_id = module_id.into();
        Self {
            registry: registry_for_module(&module_id),
            module_id,
        }
    }

    /// Resolve on a private binding snapshot so blocking host lookup never
    /// holds the committed registry lock. Only matching-generation results
    /// enter its cache.
    pub fn resolve_on_worker(&self, name: &str, size: u32) -> IconResolution {
        self.resolve_on_snapshot(name, size, false)
    }

    /// [`Self::resolve_on_worker`] for a name last resolved as `Missing` at
    /// least [`NEGATIVE_LOOKUP_LIFETIME`] ago: the host themes are searched
    /// again instead of answering from cached misses.
    pub fn recheck_on_worker(&self, name: &str, size: u32) -> IconResolution {
        self.resolve_on_snapshot(name, size, true)
    }

    fn resolve_on_snapshot(&self, name: &str, size: u32, recheck_misses: bool) -> IconResolution {
        let module_id = self.module_id.as_str();
        let revision = mesh_core_resources::resource_revision();
        let snapshot = {
            let registry = self.registry.lock().unwrap();
            if recheck_misses {
                registry.rechecking_snapshot()
            } else {
                registry.resolution_snapshot()
            }
        };
        let path = Path::new(name);
        let resolution = if path.is_file() {
            IconResolution::Found {
                semantic_name: name.into(),
                candidate: name.into(),
                target: ResolvedTarget::File(path.to_path_buf()),
                multicolor: file_icon_is_multicolor(path),
                provenance: IconResolutionProvenance {
                    owner_module: None,
                    pack_id: None,
                    candidate: name.into(),
                    fallback_stage: "direct-path".into(),
                },
            }
        } else {
            snapshot.resolve_uncached(module_id, name, size)
        };
        self.registry.lock().unwrap().publish_resolution(
            &snapshot,
            revision,
            module_id,
            name,
            size,
            &resolution,
        );
        resolution
    }
}

/// Install or replace a frontend's icon resolution context on the shared
/// default registry. Called by the shell after composing the effective
/// pack chain (frontend deps + user `use_packs` override + shell
/// default).
pub fn set_default_frontend_bindings(module_id: impl Into<String>, bindings: FrontendIconBindings) {
    let current = default_registry();
    let mut candidate = current.lock().unwrap().clone();
    candidate.set_frontend_bindings(module_id, bindings);
    replace_default_registry(Arc::new(Mutex::new(candidate)));
}

pub fn remove_default_frontend_bindings(module_id: &str) {
    let current = default_registry();
    let mut candidate = current.lock().unwrap().clone();
    candidate.remove_frontend_bindings(module_id);
    replace_default_registry(Arc::new(Mutex::new(candidate)));
}

/// Install or replace a loaded icon-pack module's bindings.
pub fn set_default_icon_pack(bindings: IconPackBindings) {
    let current = default_registry();
    let mut candidate = current.lock().unwrap().clone();
    candidate.set_icon_pack(bindings);
    replace_default_registry(Arc::new(Mutex::new(candidate)));
}

/// Atomically replace graph-authorized icon-pack and frontend bindings while
/// retaining the registry's explicitly captured host resource catalog.
pub fn replace_default_bindings(
    icon_packs: Vec<IconPackBindings>,
    frontends: Vec<(String, FrontendIconBindings)>,
    shell_default_pack: Option<String>,
) -> anyhow::Result<()> {
    let current = default_registry();
    let mut candidate = current.lock().unwrap().clone();
    candidate.replace_bindings(icon_packs, frontends, shell_default_pack)?;
    replace_default_registry(Arc::new(Mutex::new(candidate)));
    Ok(())
}

pub fn remove_default_icon_pack(module_id: &str) {
    let current = default_registry();
    let mut candidate = current.lock().unwrap().clone();
    candidate.remove_icon_pack(module_id);
    replace_default_registry(Arc::new(Mutex::new(candidate)));
}

/// Set the user's chosen shell-default icon-pack module id.
pub fn set_default_shell_pack(module_id: Option<String>) {
    let current = default_registry();
    let mut candidate = current.lock().unwrap().clone();
    candidate.set_shell_default_pack(module_id);
    replace_default_registry(Arc::new(Mutex::new(candidate)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write_svg(path: &Path) {
        fs::write(
            path,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="black"/></svg>"#,
        )
        .unwrap();
    }

    #[test]
    fn resolves_local_png() {
        let td = tempfile::tempdir().unwrap();
        let icons = td.path().join("icons");
        fs::create_dir_all(&icons).unwrap();
        let file = icons.join("testicon.png");
        fs::write(&file, b"PNGDATA").unwrap();

        let user_icons = td.path().join(".icons");
        fs::create_dir_all(&user_icons).unwrap();
        let ui = user_icons.join("testicon.png");
        fs::write(&ui, b"PNG").unwrap();

        let got = resolve_icon(&ui.to_string_lossy(), 24);
        assert!(got.is_some());
    }

    /// Pins are process-wide and every pin call replaces them all.
    fn pins_test_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn pinned_modules_resolve_against_their_registry_until_cleared() {
        let _pins = pins_test_lock();
        let outgoing: IconRegistryHandle = Arc::new(Mutex::new(IconRegistry::empty()));
        pin_module_registries(["@test/outgoing-pinned".to_string()], outgoing.clone());
        assert!(Arc::ptr_eq(&registry_for_module("@test/outgoing-pinned"), &outgoing));
        assert!(!Arc::ptr_eq(&registry_for_module("@test/incoming"), &outgoing));
        clear_module_registry_pins();
        assert!(!Arc::ptr_eq(&registry_for_module("@test/outgoing-pinned"), &outgoing));
    }

    #[test]
    fn a_worker_lookup_made_while_pinned_outlives_the_pin() {
        let _pins = pins_test_lock();
        let td = tempfile::tempdir().unwrap();
        let theme = td.path().join("files/scalable");
        fs::create_dir_all(&theme).unwrap();
        fs::write(
            td.path().join("files/index.theme"),
            "[Icon Theme]\nName=Test theme\nDirectories=scalable\n\n[scalable]\nSize=16\nType=Scalable\nMinSize=1\nMaxSize=512\n",
        )
        .unwrap();
        write_svg(&theme.join("power.svg"));
        let mut registry = IconRegistry::from_catalog(Arc::new(
            mesh_core_resources::SystemResourceCatalog::from_icon_dirs(vec![td.path().into()]),
        ))
        .unwrap();
        registry
            .replace_bindings(
                vec![IconPackBindings {
                    pack_id: "outgoing".into(),
                    module_id: "@test/outgoing-pack".into(),
                    mappings: std::collections::HashMap::from([(
                        "system-shutdown".into(),
                        "files/power".into(),
                    )]),
                    vocabularies: std::collections::HashMap::new(),
                    axes: SupportedAxes::default(),
                    font_aliases: std::collections::HashMap::new(),
                }],
                vec![(
                    "@test/retiring-bar".into(),
                    FrontendIconBindings {
                        declared_pack_chain: vec!["@test/outgoing-pack".into()],
                        ..FrontendIconBindings::default()
                    },
                )],
                None,
            )
            .unwrap();
        let outgoing: IconRegistryHandle = Arc::new(Mutex::new(registry));
        pin_module_registries(["@test/retiring-bar".to_string()], outgoing);

        // The surface paints during its exit fade and queues the lookup; the
        // hand-off then ends before the worker runs it.
        let queued = ModuleIconLookup::new("@test/retiring-bar");
        clear_module_registry_pins();
        let resolution = std::thread::spawn(move || queued.resolve_on_worker("system-shutdown", 16))
            .join()
            .unwrap();

        assert!(
            matches!(resolution, IconResolution::Found { .. }),
            "{resolution:?}"
        );
    }

    #[test]
    fn default_registry_replacement_retains_last_known_good_candidate() {
        let td = tempfile::tempdir().unwrap();
        let theme = td.path().join("files/scalable");
        fs::create_dir_all(&theme).unwrap();
        fs::write(
            td.path().join("files/index.theme"),
            "[Icon Theme]\nName=Test theme\nDirectories=scalable\n\n[scalable]\nSize=16\nType=Scalable\nMinSize=1\nMaxSize=512\n",
        )
        .unwrap();
        write_svg(&theme.join("home.svg"));

        let mut registry = IconRegistry::from_catalog(Arc::new(
            mesh_core_resources::SystemResourceCatalog::from_icon_dirs(vec![td.path().into()]),
        ))
        .unwrap();
        registry
            .replace_bindings(
                vec![IconPackBindings {
                    pack_id: "stable".into(),
                    module_id: "@test/stable".into(),
                    mappings: std::collections::HashMap::from([(
                        "home".into(),
                        "files/home".into(),
                    )]),
                    vocabularies: std::collections::HashMap::new(),
                    axes: SupportedAxes::default(),
                    font_aliases: std::collections::HashMap::new(),
                }],
                vec![("frontend".into(), FrontendIconBindings::default())],
                Some("@test/stable".into()),
            )
            .unwrap();
        replace_default_registry(Arc::new(Mutex::new(registry)));

        assert!(matches!(
            resolve_icon_for_module("frontend", "home", 16),
            IconResolution::Found { .. }
        ));

        let error = replace_default_bindings(
            vec![
                IconPackBindings {
                    pack_id: "duplicate".into(),
                    module_id: "@test/one".into(),
                    mappings: std::collections::HashMap::new(),
                    vocabularies: std::collections::HashMap::new(),
                    axes: SupportedAxes::default(),
                    font_aliases: std::collections::HashMap::new(),
                },
                IconPackBindings {
                    pack_id: "duplicate".into(),
                    module_id: "@test/two".into(),
                    mappings: std::collections::HashMap::new(),
                    vocabularies: std::collections::HashMap::new(),
                    axes: SupportedAxes::default(),
                    font_aliases: std::collections::HashMap::new(),
                },
            ],
            Vec::new(),
            None,
        )
        .unwrap_err();
        assert!(error.to_string().contains("duplicate icon pack id"));
        assert!(matches!(
            resolve_icon_for_module("frontend", "home", 16),
            IconResolution::Found { .. }
        ));

        replace_default_registry(Arc::new(Mutex::new(IconRegistry::empty())));
    }
}
