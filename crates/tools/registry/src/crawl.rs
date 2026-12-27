//! Turns source repositories into index entries. Module code is hashed and
//! copied, never run.

use crate::palette;
use crate::readme;
use crate::source::Source;
use mesh_core_capability::{CapabilityCatalog, describe_capability};
use mesh_core_module::package::{
    BinaryRequirement, ModuleManifest, REGISTRY_SCHEMA_VERSION, RegistryCapability, RegistryIndex,
    RegistryPackage, RegistryTheme, RegistryVersion, StagedBundle, candidate_catalog,
    checkout_repository, dependency_spec_to_string, load_module_manifest, module_tree_digest,
    required_modules, review_capabilities, validate_module_tree,
};
use mesh_core_service::{canonical_interface_name, parse_contract_version};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_DEPTH: usize = 8;
const MAX_MODULES: usize = 2000;
const MAX_MODULE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SCREENSHOTS: usize = 8;
const MAX_SCREENSHOT_BYTES: u64 = 3 * 1024 * 1024;

/// What a build publishes beside the index.
#[derive(Debug, Default)]
pub struct Library {
    pub index: RegistryIndex,
    /// Module id → rendered README.
    pub readmes: BTreeMap<String, String>,
    /// Path in the site → image bytes.
    pub images: BTreeMap<String, Vec<u8>>,
    /// What was left out and why, for the authors.
    pub notes: Vec<String>,
}

struct Module {
    manifest: ModuleManifest,
    distribution: Option<StagedBundle>,
    other_members: Vec<ModuleManifest>,
    directory: PathBuf,
    path: String,
    digest: String,
    repository: String,
    revision: String,
    bundled: bool,
}

impl Module {
    fn id(&self) -> &str {
        self.distribution
            .as_ref()
            .map_or(&self.manifest.name, |bundle| &bundle.name)
    }

    fn members(&self) -> impl Iterator<Item = &ModuleManifest> {
        std::iter::once(&self.manifest).chain(&self.other_members)
    }
}

/// Read every source and build the library. `local` maps a repository URL to
/// a working copy to read instead of fetching. `previous` is the last
/// published index: its versions stay as they are, and a repository that
/// cannot be read keeps its entries.
pub fn build(
    sources: &[Source],
    local: &BTreeMap<String, PathBuf>,
    previous: &RegistryIndex,
    work: &Path,
    now: u64,
) -> Library {
    let mut library = Library {
        index: RegistryIndex {
            schema_version: REGISTRY_SCHEMA_VERSION,
            generated_at: now,
            packages: BTreeMap::new(),
        },
        ..Library::default()
    };
    let mut modules = Vec::new();
    for (number, source) in sources.iter().enumerate() {
        match read_source(
            source,
            local,
            &work.join(number.to_string()),
            &mut library.notes,
        ) {
            Ok(found) => modules.extend(found),
            Err(error) => {
                library.notes.push(format!(
                    "{}: {error}; keeping its published modules",
                    source.repository
                ));
                library.index.packages.extend(
                    previous
                        .packages
                        .iter()
                        .filter(|(_, package)| package.repository == source.repository)
                        .map(|(id, package)| (id.clone(), package.clone())),
                );
            }
        }
    }

    let catalog = modules
        .iter()
        .flat_map(Module::members)
        .fold(CapabilityCatalog::builtin(), |catalog, manifest| {
            candidate_catalog(&catalog, manifest)
        });
    let themes = theme_styles(&modules);
    for module in &modules {
        let id = &module.id().to_owned();
        match describe(module, &catalog, &themes, previous.packages.get(id), now) {
            Ok((mut package, note)) => {
                library.notes.extend(note);
                package.screenshots = screenshots(module, &mut library);
                if let Some(html) = render_readme(module) {
                    library.readmes.insert(id.clone(), html);
                }
                library.index.packages.insert(id.clone(), package);
            }
            Err(error) => {
                library.notes.push(format!("{id}: {error}"));
                if let Some(package) = previous.packages.get(id) {
                    library.index.packages.insert(id.clone(), package.clone());
                }
            }
        }
    }
    for (id, package) in &library.index.packages {
        let Some(version) = package.versions.get(&package.latest) else {
            continue;
        };
        for dependency in version.dependencies.keys() {
            if !library.index.packages.contains_key(dependency) {
                library.notes.push(format!(
                    "{id}: needs {dependency}, which is not in the library, so it cannot be installed"
                ));
            }
        }
    }
    library
}

fn read_source(
    source: &Source,
    local: &BTreeMap<String, PathBuf>,
    checkout: &Path,
    notes: &mut Vec<String>,
) -> Result<Vec<Module>, String> {
    let (root, revision) = match local.get(&source.repository) {
        Some(root) => (root.clone(), head_revision(root)?),
        None => {
            let revision =
                checkout_repository(&source.repository, source.reference.as_deref(), checkout)
                    .map_err(|error| error.to_string())?;
            fs::remove_dir_all(checkout.join(".git")).map_err(|error| error.to_string())?;
            (checkout.to_path_buf(), revision)
        }
    };
    let mut directories = Vec::new();
    if source.paths.is_empty() {
        find_modules(&root, 0, &mut directories);
    }
    for path in &source.paths {
        let directory = mesh_core_module::package::contained_path(&root, path, "paths")
            .map_err(|error| error.to_string())?;
        if !directory.is_dir() {
            return Err(format!("it has no directory '{path}'"));
        }
        find_modules(&directory, 0, &mut directories);
    }
    directories.sort();
    directories.dedup();

    let mut modules = BTreeMap::<String, Module>::new();
    for directory in directories {
        let path = directory
            .strip_prefix(&root)
            .unwrap_or(Path::new(""))
            .to_string_lossy()
            .into_owned();
        let shown = if path.is_empty() {
            "module.json"
        } else {
            &path
        };
        let mut skip = |reason: String| {
            notes.push(format!("{} {shown}: {reason}", source.repository));
        };
        if directory.join("bundle.json").is_file() {
            match read_distribution(&directory, source, &path, &revision) {
                Ok(package) => {
                    let id = package.id().to_owned();
                    if let Some(other) = modules.get(&id) {
                        skip(format!("{id} is also at {}, using that one", other.path));
                    } else {
                        modules.insert(id, package);
                    }
                }
                Err(error) => skip(error),
            }
            continue;
        }
        let manifest = match load_module_manifest(&directory) {
            Ok(loaded) => std::sync::Arc::unwrap_or_clone(loaded.manifest),
            // A root graph is a module.json that is not a module.
            Err(_) if is_root_graph(&directory) => continue,
            Err(error) => {
                skip(error.to_string());
                continue;
            }
        };
        let id = manifest.name.clone();
        let scope = id.split('/').next().unwrap_or("");
        if manifest.private {
            continue;
        }
        if !source.scopes.iter().any(|owned| owned == scope) {
            skip(format!("{id} is outside this repository's scopes"));
            continue;
        }
        let digest = tree_size(&directory)
            .and_then(|size| {
                if size > MAX_MODULE_BYTES {
                    Err(format!("larger than {} MiB", MAX_MODULE_BYTES >> 20))
                } else {
                    Ok(())
                }
            })
            .and_then(|()| module_tree_digest(&directory).map_err(|error| error.to_string()));
        let digest = match digest {
            Ok(digest) => digest,
            Err(error) => {
                skip(format!("{id}: {error}"));
                continue;
            }
        };
        if let Some(other) = modules.get(&id) {
            skip(format!("{id} is also at {}; using that one", other.path));
            continue;
        }
        modules.insert(
            id,
            Module {
                manifest,
                distribution: None,
                other_members: Vec::new(),
                directory,
                path,
                digest,
                repository: source.repository.clone(),
                revision: revision.clone(),
                bundled: source.bundled,
            },
        );
    }
    Ok(modules.into_values().collect())
}

fn read_distribution(
    directory: &Path,
    source: &Source,
    path: &str,
    revision: &str,
) -> Result<Module, String> {
    if tree_size(directory)? > MAX_MODULE_BYTES {
        return Err(format!("bundle larger than {} MiB", MAX_MODULE_BYTES >> 20));
    }
    let bundle = StagedBundle::from_directory(directory)
        .map_err(|error| error.to_string())?
        .ok_or("missing bundle.json")?;
    let scope = bundle.name.split('/').next().unwrap_or("");
    if !source.scopes.iter().any(|owned| owned == scope) {
        return Err(format!(
            "{} is outside this repository's scopes",
            bundle.name
        ));
    }
    let primary = bundle
        .locked
        .shell
        .as_ref()
        .or_else(|| bundle.locked.members.keys().next())
        .ok_or("empty bundle")?;
    let mut manifests = BTreeMap::new();
    for (name, member) in &bundle.locked.members {
        let loaded =
            load_module_manifest(&directory.join(member)).map_err(|error| error.to_string())?;
        manifests.insert(
            name.clone(),
            std::sync::Arc::unwrap_or_clone(loaded.manifest),
        );
    }
    let manifest = manifests.remove(primary).ok_or("bundle entry is missing")?;
    Ok(Module {
        manifest,
        other_members: manifests.into_values().collect(),
        directory: directory.to_path_buf(),
        path: path.into(),
        digest: bundle.locked.digest.clone(),
        distribution: Some(bundle),
        repository: source.repository.clone(),
        revision: revision.into(),
        bundled: source.bundled,
    })
}

fn head_revision(root: &Path) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "HEAD"])
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().into())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().into())
    }
}

/// Directories holding a `module.json`. A module's own subdirectories may
/// hold further modules; links are not followed.
fn find_modules(directory: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH || found.len() >= MAX_MODULES {
        return;
    }
    if directory.join("bundle.json").is_file() {
        found.push(directory.to_path_buf());
        return;
    }
    if directory.join("module.json").is_file() {
        found.push(directory.to_path_buf());
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if entry.file_type().is_ok_and(|kind| kind.is_dir())
            && !name.starts_with('.')
            && !matches!(&*name, "node_modules" | "target" | "tests")
        {
            find_modules(&entry.path(), depth + 1, found);
        }
    }
}

fn is_root_graph(directory: &Path) -> bool {
    fs::read_to_string(directory.join("module.json"))
        .ok()
        .and_then(|input| serde_json::from_str::<serde_json::Value>(&input).ok())
        .is_some_and(|document| {
            document["mesh"].get("kind").is_none() && document["mesh"]["modulesDir"].is_string()
        })
}

fn tree_size(directory: &Path) -> Result<u64, String> {
    validate_module_tree(directory).map_err(|error| error.to_string())?;
    let mut total = 0;
    let mut queue = vec![directory.to_path_buf()];
    while let Some(directory) = queue.pop() {
        for entry in fs::read_dir(&directory)
            .map_err(|error| error.to_string())?
            .flatten()
        {
            let metadata = entry.metadata().map_err(|error| error.to_string())?;
            if metadata.is_dir() {
                if entry.file_name() == ".git" {
                    continue;
                }
                queue.push(entry.path());
            } else {
                total += metadata.len();
            }
        }
    }
    Ok(total)
}

/// The index entry for a module, and a note for its author.
fn describe(
    module: &Module,
    catalog: &CapabilityCatalog,
    themes: &BTreeMap<String, ThemeStyle>,
    previous: Option<&RegistryPackage>,
    now: u64,
) -> Result<(RegistryPackage, Option<String>), String> {
    let manifest = &module.manifest;
    let mesh = &manifest.mesh;
    let bundle = module.distribution.as_ref();
    let version = bundle.map_or(&manifest.version, |b| &b.locked.version);
    let mut current = RegistryVersion {
        revision: module.revision.clone(),
        path: module.path.clone(),
        digest: module.digest.clone(),
        published: previous
            .and_then(|package| package.versions.get(version))
            .filter(|version| version.digest == module.digest)
            .map_or(now, |version| version.published),
        shell: bundle.and_then(|b| b.locked.shell.clone()),
        dependencies: bundle
            .map(|b| b.locked.requires.clone())
            .unwrap_or_default(),
        ..RegistryVersion::default()
    };
    let mut capabilities = BTreeMap::<String, RegistryCapability>::new();
    for member in module.members() {
        if bundle.is_some() {
            current
                .members
                .insert(member.name.clone(), member.mesh.kind);
        }
        current.min_runtime = current.min_runtime.max(member.mesh.min_runtime);
        for (id, range) in required_modules(member) {
            if bundle.is_some_and(|b| b.locked.members.contains_key(&id)) {
                continue;
            }
            let required = current
                .dependencies
                .entry(id)
                .or_insert_with(|| range.clone());
            if *required == "*" {
                required.clone_from(&range);
            } else if *required != range && range != "*" {
                *required = format!("{required}, {range}");
            }
        }
        for (id, spec) in &member.mesh.dependencies.modules {
            if spec.is_optional() && !bundle.is_some_and(|b| b.locked.members.contains_key(id)) {
                current
                    .optional_dependencies
                    .insert(id.clone(), dependency_spec_to_string(spec));
            }
        }
        for (name, range) in &member.mesh.dependencies.backend {
            current
                .interfaces
                .insert(canonical_interface_name(name), range.clone());
        }
        for cap in review_capabilities(catalog, member).map_err(|error| error.to_string())? {
            capabilities
                .entry(cap.id.clone())
                .and_modify(|item| item.required |= cap.required)
                .or_insert_with(|| RegistryCapability {
                    description: describe_capability(&cap.id),
                    level: cap.level.to_string(),
                    required: cap.required,
                    id: cap.id,
                });
        }
        for binary in &member.mesh.dependencies.binaries {
            let item = BinaryRequirement::from(binary);
            if !current.binaries.contains(&item) {
                current.binaries.push(item);
            }
        }
        current.compositors.extend(member.mesh.compositors.clone());
    }
    current
        .optional_dependencies
        .retain(|id, _| !current.dependencies.contains_key(id));
    current.capabilities = capabilities.into_values().collect();

    // A published version never changes: what was reviewed and installed
    // under a number stays what that number means.
    let mut versions = previous
        .filter(|package| package.repository == module.repository && !module.bundled)
        .map(|package| package.versions.clone())
        .unwrap_or_default();
    let mut note = None;
    match versions.get(version) {
        Some(published) if published.digest != current.digest => {
            note = Some(format!(
                "{} changed without a new version; {} stays as first published. Raise `version` to publish the change",
                module.id(),
                version
            ));
        }
        Some(_) => {}
        None => {
            versions.insert(version.clone(), current);
        }
    }
    let latest = versions
        .keys()
        .filter_map(|version| Some((parse_contract_version(version)?, version)))
        .max_by(|(left, _), (right, _)| {
            left.pre
                .is_empty()
                .cmp(&right.pre.is_empty())
                .then_with(|| left.cmp(right))
        })
        .map(|(_, version)| version.clone())
        .ok_or("it has no usable version")?;

    let package = RegistryPackage {
        kind: mesh.kind,
        description: bundle
            .and_then(|b| b.description.clone())
            .or_else(|| manifest.description.clone()),
        license: bundle
            .and_then(|b| b.license.clone())
            .or_else(|| manifest.license.clone()),
        homepage: manifest.homepage.clone(),
        keywords: manifest.keywords.clone(),
        repository: module.repository.clone(),
        bundled: module.bundled,
        latest,
        versions,
        themes: module
            .members()
            .flat_map(|m| &m.mesh.contributes.themes)
            .map(|theme| RegistryTheme {
                id: theme.id.clone(),
                label: theme.label.as_ref().map_or_else(
                    || theme.id.clone(),
                    |label| label.fallback_text().to_string(),
                ),
                modes: sorted(theme.modes.keys().cloned()),
                composition: theme.recommends.composition.clone(),
                fonts: theme.recommends.fonts.clone(),
                icons: theme.recommends.icons.clone(),
                colors: theme_colors(&format!("{}:{}", manifest.name, theme.id), themes),
            })
            .collect(),
        implements: module
            .members()
            .flat_map(|m| m.mesh.implementations())
            .map(|declaration| {
                (
                    canonical_interface_name(&declaration.interface),
                    declaration.version.clone().unwrap_or_else(|| "1.0".into()),
                )
            })
            .collect(),
        screenshots: Vec::new(),
    };
    Ok((package, note))
}

fn sorted(values: impl Iterator<Item = String>) -> Vec<String> {
    let mut values = values.collect::<Vec<_>>();
    values.sort();
    values
}

struct ThemeStyle {
    css: String,
    extends: Option<String>,
}

/// The default mode's CSS of every theme, by scoped id.
fn theme_styles(modules: &[Module]) -> BTreeMap<String, ThemeStyle> {
    let mut styles = BTreeMap::new();
    for module in modules {
        for theme in &module.manifest.mesh.contributes.themes {
            let file = theme
                .default_mode
                .as_ref()
                .and_then(|mode| theme.modes.get(mode))
                .or_else(|| theme.modes.values().min());
            let css = file
                .and_then(|file| {
                    mesh_core_module::package::contained_path(&module.directory, file, "theme").ok()
                })
                .and_then(|path| fs::read_to_string(path).ok())
                .unwrap_or_default();
            styles.insert(
                format!("{}:{}", module.manifest.name, theme.id),
                ThemeStyle {
                    css,
                    extends: theme.extends.clone(),
                },
            );
        }
    }
    styles
}

fn theme_colors(id: &str, themes: &BTreeMap<String, ThemeStyle>) -> BTreeMap<String, String> {
    let mut chain = Vec::new();
    let mut next = Some(id);
    while let Some(theme) = next.and_then(|id| themes.get(id)) {
        if chain.len() > 16 {
            break;
        }
        chain.push(theme);
        next = theme.extends.as_deref();
    }
    let mut values = BTreeMap::new();
    for theme in chain.iter().rev() {
        palette::read_root_properties(&theme.css, &mut values);
    }
    palette::preview_colors(&values)
}

fn screenshots(module: &Module, library: &mut Library) -> Vec<String> {
    let id = module.id();
    let mut published = Vec::new();
    let files = module
        .distribution
        .as_ref()
        .map_or(&module.manifest.screenshots, |b| &b.preview);
    for (number, file) in files.iter().take(MAX_SCREENSHOTS).enumerate() {
        let image =
            mesh_core_module::package::contained_path(&module.directory, file, "screenshot")
                .map_err(|error| error.to_string())
                .and_then(|path| {
                    let size = fs::metadata(&path)
                        .map_err(|error| error.to_string())?
                        .len();
                    if size > MAX_SCREENSHOT_BYTES {
                        return Err(format!("larger than {} MiB", MAX_SCREENSHOT_BYTES >> 20));
                    }
                    fs::read(&path).map_err(|error| error.to_string())
                })
                .and_then(|bytes| {
                    let extension =
                        image_extension(&bytes).ok_or("not a PNG, JPEG or WebP image")?;
                    Ok((bytes, extension))
                });
        match image {
            Ok((bytes, extension)) => {
                let path = format!("images/{}/{number}.{extension}", &id[1..]);
                library.images.insert(path.clone(), bytes);
                published.push(path);
            }
            Err(error) => library
                .notes
                .push(format!("{id}: screenshot {file}: {error}")),
        }
    }
    published
}

/// By content: the name an author gave the file is not evidence.
fn image_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("jpg")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("webp")
    } else {
        None
    }
}

fn render_readme(module: &Module) -> Option<String> {
    let path = module.directory.join("README.md");
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > readme::MAX_README_BYTES {
        return None;
    }
    let markdown = fs::read_to_string(path).ok()?;
    let mut base = format!("{}/blob/{}", module.repository, module.revision);
    if !module.path.is_empty() {
        base = format!("{base}/{}", module.path);
    }
    Some(readme::render(&markdown, &base))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    struct Workspace(PathBuf);

    impl Workspace {
        fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("mesh-registry-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("repository")).unwrap();
            let workspace = Self(root);
            workspace.git(&["init", "--quiet"]);
            workspace
        }
        fn repository(&self) -> PathBuf {
            self.0.join("repository")
        }
        fn git(&self, arguments: &[&str]) {
            let status = Command::new("git")
                .arg("-C")
                .arg(self.repository())
                .args(["-c", "user.name=t", "-c", "user.email=t@example.org"])
                .args(arguments)
                .status()
                .unwrap();
            assert!(status.success());
        }
        fn write(&self, path: &str, content: impl AsRef<[u8]>) {
            let path = self.repository().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        fn module(&self, name: &str, version: &str, mesh: serde_json::Value) {
            let mut mesh = mesh;
            mesh["apiVersion"] = "0.1".into();
            self.write(
                &format!("{name}/module.json"),
                serde_json::json!({"name": format!("@me/{name}"), "version": version, "mesh": mesh,
                    "screenshots": ["shot.png", "fake.png"]})
                .to_string(),
            );
        }
        fn commit(&self) {
            self.git(&["add", "-A"]);
            self.git(&["commit", "--quiet", "-m", "x"]);
        }
        fn build(&self, previous: &RegistryIndex, now: u64) -> Library {
            let source = Source {
                repository: self.repository().display().to_string(),
                reference: None,
                scopes: vec!["@me".into()],
                paths: Vec::new(),
                bundled: false,
            };
            build(
                &[source],
                &BTreeMap::new(),
                previous,
                &self.0.join(format!("work-{now}")),
                now,
            )
        }
    }

    impl Drop for Workspace {
        fn drop(&mut self) {
            // Installed and stored modules are read-only.
            let _ = Command::new("chmod")
                .arg("-R")
                .arg("u+w")
                .arg(&self.0)
                .status();
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_repository_becomes_pinned_packages() {
        let workspace = Workspace::new("packages");
        workspace.module(
            "ink",
            "1.0.0",
            serde_json::json!({"kind": "theme",
                "compositors": {"hyprland": {"plugins": [{"name": "bars", "required": true}]}},
                "contributes": {"themes": [
                    {"id": "base", "modes": {"dark": "base.css"}, "default_mode": "dark"},
                    {"id": "blue", "label": "Blue", "modes": {"dark": "blue.css"},
                     "default_mode": "dark", "extends": "@me/ink:base",
                     "recommends": {"composition": "@me/desk"}}]}}),
        );
        workspace.write(
            "ink/base.css",
            ":root { --color-primary: var(--accent); --accent: #111111; }",
        );
        workspace.write("ink/blue.css", ":root { --accent: #0000ff; }");
        workspace.write("ink/shot.png", b"\x89PNG\r\n\x1a\nrest");
        workspace.write("ink/fake.png", "<svg onload=alert(1)>");
        workspace.write("ink/README.md", "Hello <b>there</b>");
        workspace.module(
            "desk",
            "1.0.0",
            serde_json::json!({"kind": "composition",
            "compose": {"resources": {"theme": "@me/ink"}, "backgroundServices": ["@me/gone"]}}),
        );
        workspace.write("other/module.json",
            r#"{"name":"@you/stolen","version":"1.0.0","mesh":{"apiVersion":"0.1","kind":"library"}}"#);
        workspace.write(
            "config/module.json",
            r#"{"mesh":{"modulesDir":"../modules"}}"#,
        );
        workspace.write("bad/module.json", "{");
        workspace.commit();

        let library = workspace.build(&RegistryIndex::default(), 5);
        let packages = &library.index.packages;
        assert_eq!(
            packages.keys().map(String::as_str).collect::<Vec<_>>(),
            ["@me/desk", "@me/ink"]
        );
        let ink = &packages["@me/ink"];
        assert_eq!(ink.themes[1].colors["primary"], "#0000ff");
        assert_eq!(ink.themes[1].composition.as_deref(), Some("@me/desk"));
        assert_eq!(ink.screenshots, ["images/me/ink/0.png"]);
        let version = &ink.versions["1.0.0"];
        assert_eq!((version.path.as_str(), version.published), ("ink", 5));
        assert_eq!(version.revision.len(), 40);
        assert_eq!(
            version.digest,
            module_tree_digest(&workspace.repository().join("ink")).unwrap()
        );
        assert!(version.compositors["hyprland"].plugins[0].required);
        assert!(!library.readmes["@me/ink"].contains("<b>"));
        let notes = library.notes.join("\n");
        for expected in [
            "@you/stolen is outside",
            "fake.png: not a PNG",
            "bad: ",
            "needs @me/gone",
        ] {
            assert!(notes.contains(expected), "{expected}: {notes}");
        }
        assert!(!notes.contains("config"), "{notes}");
        RegistryIndex::from_json(&serde_json::to_string(&library.index).unwrap()).unwrap();
    }

    #[test]
    fn a_published_version_never_changes() {
        let workspace = Workspace::new("versions");
        workspace.module("kit", "1.0.0", serde_json::json!({"kind": "library"}));
        workspace.commit();
        let first = workspace.build(&RegistryIndex::default(), 1).index;

        workspace.write("kit/extra.luau", "return 1");
        workspace.commit();
        let edited = workspace.build(&first, 2);
        assert_eq!(
            edited.index.packages["@me/kit"].versions,
            first.packages["@me/kit"].versions
        );
        assert!(edited.notes.join("\n").contains("Raise `version`"));

        workspace.module(
            "kit",
            "2.0.0-beta.1",
            serde_json::json!({"kind": "library"}),
        );
        workspace.commit();
        let beta = workspace.build(&edited.index, 3).index;
        let kit = &beta.packages["@me/kit"];
        assert_eq!(kit.latest, "1.0.0");
        assert_eq!(kit.versions.len(), 2);
        assert_eq!(kit.versions["1.0.0"].published, 1);
        assert_eq!(kit.versions["2.0.0-beta.1"].published, 3);
    }

    #[test]
    fn an_unreachable_repository_keeps_its_entries() {
        let workspace = Workspace::new("unreachable");
        workspace.module("kit", "1.0.0", serde_json::json!({"kind": "library"}));
        workspace.commit();
        let first = workspace.build(&RegistryIndex::default(), 1).index;
        fs::remove_dir_all(workspace.repository()).unwrap();
        let next = workspace.build(&first, 2);
        assert_eq!(next.index.packages, first.packages);
        assert!(next.notes[0].contains("keeping its published modules"));
    }

    /// The whole path a user takes: an author's repository, the built index,
    /// the plan, and the installed files.
    #[test]
    fn bundle_index_publishes_only_the_explicit_set_and_installs_one_generation() {
        use mesh_core_module::package::{
            InstallApproval, MeshLock, PackageOperation, PackageOwner, PackageTransaction,
        };
        let workspace = Workspace::new("distribution");
        workspace.write(
            "base/module.json",
            serde_json::json!({
                "name":"@me/base","version":"1.1.0","mesh":{"apiVersion":"0.1","kind":"library"}
            })
            .to_string(),
        );
        workspace.write(
            "studio/bundle.json",
            serde_json::json!({
                "schemaVersion":1, "name":"@me/studio", "version":"2.2.0", "shell":"@me/studio",
                "modules":["shell","kits/clock"], "description":"A complete desk",
                "requires":{"@me/base":"^1"}, "sources":{"@me/base":{"index":"mesh"}}
            })
            .to_string(),
        );
        workspace.write(
            "studio/shell/module.json",
            serde_json::json!({
                "name":"@me/studio","version":"1.0.0","mesh":{
                    "apiVersion":"0.1","kind":"composition","compose":{},
                    "uses":{"modules":{"@me/studio-clock":"^1"}}
                }
            })
            .to_string(),
        );
        workspace.write(
            "studio/kits/clock/module.json",
            serde_json::json!({
                "name":"@me/studio-clock", "private":true,"version":"1.1.0","mesh":{
                    "apiVersion":"0.1","kind":"ui","entry":"src/main.mesh","minRuntime":2,
                    "uses":{"capabilities":["locale.read"]}
                }
            })
            .to_string(),
        );
        workspace.write("studio/kits/clock/src/main.mesh", "<text>Clock</text>");
        workspace.write("studio/unlisted/module.json", "not a member");
        workspace.commit();
        let library = workspace.build(&RegistryIndex::default(), 1);
        assert!(library.notes.is_empty(), "{:?}", library.notes);
        assert_eq!(library.index.packages.len(), 2);
        let package = &library.index.packages["@me/studio"];
        assert_eq!(package.latest, "2.2.0");
        assert_eq!(package.description.as_deref(), Some("A complete desk"));
        let version = &package.versions["2.2.0"];
        assert_eq!(version.path, "studio");
        assert_eq!(version.members.len(), 2);
        assert_eq!(version.shell.as_deref(), Some("@me/studio"));
        assert_eq!(version.min_runtime, Some(2));
        assert_eq!(version.capabilities[0].id, "locale.read");
        assert_eq!(version.dependencies.len(), 1);
        assert_eq!(version.dependencies["@me/base"], "^1");

        workspace.write("studio/kits/clock/src/main.mesh", "<text>Unreleased</text>");
        workspace.commit();
        let republished = workspace.build(&library.index, 2);
        assert!(
            republished
                .notes
                .iter()
                .any(|note| { note.contains("@me/studio") && note.contains("Raise `version`") })
        );
        assert_eq!(
            republished.index.packages["@me/studio"].versions["2.2.0"],
            *version
        );
        let plan = republished
            .index
            .plan_install("index.json", "@me/studio", &[])
            .unwrap();
        assert_eq!(plan.steps.len(), 2);
        let config = workspace.0.join("config");
        fs::create_dir_all(config.join("modules")).unwrap();
        let root = config.join("module.json");
        fs::write(
            &root,
            r#"{"mesh":{"schemaVersion":1,"modulesDir":"modules"}}"#,
        )
        .unwrap();
        let mut tx =
            PackageTransaction::begin(&config, PackageOwner::Cli, PackageOperation::Install)
                .unwrap();
        let result = tx
            .install_registry_plan(&root, &plan, None, true, InstallApproval::default())
            .unwrap();
        assert_eq!(result.dependencies.len(), 2);
        tx.commit().unwrap();
        let lock = MeshLock::from_path(&config.join("mesh.lock")).unwrap();
        assert_eq!(lock.generation, 1);
        assert_eq!(lock.modules.len(), 3);
        assert_eq!(
            fs::read_to_string(config.join("modules/me/studio-clock/src/main.mesh")).unwrap(),
            "<text>Clock</text>"
        );
        assert_eq!(
            lock.bundles["@me/studio"].members["@me/studio-clock"],
            "kits/clock"
        );
        let mut tx =
            PackageTransaction::begin(&config, PackageOwner::Shell, PackageOperation::Uninstall)
                .unwrap();
        assert!(tx.uninstall_package(&root, "@me/base", false).is_err());
        tx.uninstall_package(&root, "@me/studio", false).unwrap();
        tx.commit().unwrap();
        let lock = MeshLock::from_path(&config.join("mesh.lock")).unwrap();
        assert_eq!(lock.generation, 2);
        assert_eq!(lock.modules.keys().collect::<Vec<_>>(), ["@me/base"]);
    }

    #[test]
    fn a_public_module_installs_with_what_it_needs() {
        use mesh_core_module::package::{
            InstallApproval, MeshLock, ModuleSource, PackageOperation, PackageOwner,
            PackageTransaction, RootModuleGraphManifest,
        };

        let workspace = Workspace::new("install");
        workspace.module("kit", "1.2.0", serde_json::json!({"kind": "library"}));
        workspace.write("kit/kit.luau", "return {}");
        workspace.module(
            "ink",
            "0.3.0",
            serde_json::json!({"kind": "theme",
                "uses": {"modules": {"@me/kit": "^1.0"}},
                "contributes": {"themes": [
                    {"id": "ink", "modes": {"dark": "ink.css"}, "default_mode": "dark"}]}}),
        );
        workspace.write("ink/ink.css", ":root { --color-primary: #112233; }");
        workspace.commit();
        let library = workspace.build(&RegistryIndex::default(), 1);
        // The author moves on; the index still names the commit it read.
        workspace.write("ink/ink.css", "broken");
        workspace.commit();

        let config = workspace.0.join("config");
        fs::create_dir_all(config.join("modules")).unwrap();
        let root_path = config.join("module.json");
        fs::write(
            &root_path,
            r#"{"mesh":{"schemaVersion":1,"modulesDir":"modules"}}"#,
        )
        .unwrap();
        let install = |index: &RegistryIndex| {
            let plan = index.plan_install("index.json", "@me/ink", &[]).unwrap();
            assert_eq!(
                plan.steps
                    .iter()
                    .map(|step| step.module_id.as_str())
                    .collect::<Vec<_>>(),
                ["@me/kit", "@me/ink"]
            );
            let mut transaction =
                PackageTransaction::begin(&config, PackageOwner::Cli, PackageOperation::Install)
                    .unwrap();
            let result = transaction.install_registry_plan(
                &root_path,
                &plan,
                None,
                true,
                InstallApproval::default(),
            );
            match result {
                Ok(installed) => {
                    transaction.commit().unwrap();
                    Ok(installed)
                }
                Err(error) => {
                    transaction.abort().unwrap();
                    Err(error.to_string())
                }
            }
        };

        let mut tampered = library.index.clone();
        tampered
            .packages
            .get_mut("@me/ink")
            .unwrap()
            .versions
            .get_mut("0.3.0")
            .unwrap()
            .digest = "sha256:0000".into();
        let error = install(&tampered).err().unwrap();
        assert!(error.contains("does not match the registry"), "{error}");
        assert_eq!(fs::read_dir(config.join("modules")).unwrap().count(), 0);
        assert!(!config.join("mesh.lock").exists());

        let installed = install(&library.index).unwrap();
        assert_eq!(installed.manifest.name, "@me/ink");
        assert_eq!(installed.dependencies.len(), 1);
        let root = RootModuleGraphManifest::from_path(&root_path).unwrap();
        let place = |id: &str| {
            root.installed_module_path(&config.join("modules"), id)
                .unwrap()
        };
        assert!(
            fs::read_to_string(place("@me/ink").join("ink.css"))
                .unwrap()
                .contains("#112233")
        );
        assert!(place("@me/kit").join("kit.luau").is_file());
        let lock = MeshLock::from_path(&config.join("mesh.lock")).unwrap();
        assert_eq!(lock.generation, 1);
        let entry = &lock.modules["@me/kit"];
        assert_eq!(entry.version, "1.2.0");
        assert!(matches!(&entry.source, ModuleSource::Registry { path, .. } if path == "kit"));
        assert_eq!(
            entry.revision.as_deref(),
            Some(
                library.index.packages["@me/kit"].versions["1.2.0"]
                    .revision
                    .as_str()
            )
        );
    }
}
