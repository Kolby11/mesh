use super::*;
use crate::component::catalog::{FrontendCatalog, FrontendCatalogHandle};
use mesh_core_diagnostics::Diagnostics;
use mesh_core_frontend_shell_adapter::ComponentContext;
use mesh_core_module::lifecycle::ModuleInstance;
use mesh_core_render::PixelBuffer;
use mesh_core_theme::default_theme;
use std::path::Path;

const KIT_ID: &str = "@mesh/test-kit";
const HOST_ID: &str = "@mesh/test-host";

const KIT_MANIFEST: &str = r#"{
  "name": "@mesh/test-kit",
  "version": "0.1.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "ui",
    "entry": "src/main.mesh",
    "provides": {
      "components": { "mixer": { "entry": "src/mixer.mesh" } }
    }
  }
}"#;

const HOST_MANIFEST: &str = r#"{
  "name": "@mesh/test-host",
  "version": "0.1.0",
  "mesh": {
    "apiVersion": "0.1",
    "kind": "ui",
    "entry": "src/main.mesh",
    "uses": { "modules": { "@mesh/test-kit": ">=0.1.0" } }
  }
}"#;

const MIXER: &str = r##"<template>
<column class="mixer">
  <text class="mixer-title">{title}</text>
  <Tick />
  <slot />
</column>
</template>
<script lang="luau">
local Tick = require("./tick.mesh")
title = ""
</script>
<style>.mixer-title { background-color: #00ff00; }</style>
"##;

const HOST: &str = r##"<template>
<column>
  <Mixer title="Named"><text class="mine">projected</text></Mixer>
  <Kit />
</column>
</template>
<script lang="luau">
local Kit = require("@mesh/test-kit")
local Mixer = require("@mesh/test-kit/mixer")
</script>
<style>.mixer-title { background-color: #ff0000; }</style>
"##;

fn write(root: &Path, path: &str, contents: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

fn workspace(host_source: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "kit/module.json", KIT_MANIFEST);
    write(
        root.path(),
        "kit/src/main.mesh",
        r#"<template><text class="kit-default">default</text></template>"#,
    );
    write(root.path(), "kit/src/mixer.mesh", MIXER);
    write(
        root.path(),
        "kit/src/tick.mesh",
        r#"<template><text class="tick">tick</text></template>"#,
    );
    write(root.path(), "host/module.json", HOST_MANIFEST);
    write(root.path(), "host/src/main.mesh", host_source);
    root
}

fn modules(root: &Path) -> HashMap<String, ModuleInstance> {
    ["kit", "host"]
        .into_iter()
        .map(|name| {
            let dir = root.join(name).canonicalize().unwrap();
            let loaded = mesh_core_module::manifest::load_canonical_manifest(&dir).unwrap();
            (
                loaded.manifest.package.id.clone(),
                ModuleInstance::new(loaded.manifest, dir, loaded.path, loaded.source),
            )
        })
        .collect()
}

fn mount(catalog: FrontendCatalog) -> FrontendSurfaceComponent {
    let host = catalog.modules[HOST_ID].clone();
    let mut component = FrontendSurfaceComponent::new_for_test(
        host.compiled,
        host.module_dir,
        catalog,
        InterfaceCatalog::default(),
        test_settings_store(),
    );
    component
        .mount(ComponentContext {
            component_id: HOST_ID.into(),
            surface_id: HOST_ID.into(),
            diagnostics: Diagnostics::new(HOST_ID),
        })
        .unwrap();
    component.visible = true;
    reduce_motion(&mut component);
    let mut buffer = PixelBuffer::new(240, 200);
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(240, 200),
            &mut buffer,
            1.0,
        )
        .unwrap();
    component
}

fn texts(component: &FrontendSurfaceComponent) -> Vec<String> {
    rendered_text(component)
        .into_iter()
        .filter(|text| !text.trim().is_empty())
        .collect()
}

#[test]
fn named_export_renders_beside_the_default_component() {
    let root = workspace(HOST);
    let catalog = FrontendCatalog::from_modules(&modules(root.path()), None).unwrap();
    assert!(catalog.diagnostics().is_empty(), "{:?}", catalog.diagnostics());

    let component = mount(catalog);
    assert_eq!(
        texts(&component),
        ["Named", "tick", "projected", "default"]
    );

    // The export is a component of the kit: its nodes carry the kit's id and
    // take the kit's module-scoped rule, not the host's for the same class.
    let tree = component.last_tree.as_ref().unwrap();
    let title = first_node_by_class(tree, "mixer-title").unwrap();
    assert_eq!(title.module_id(), Some(KIT_ID));
    assert_eq!(
        title.computed_style.background_color,
        mesh_core_elements::style::Color { r: 0, g: 255, b: 0, a: 255 }
    );
    assert_eq!(
        first_node_by_class(tree, "mine").unwrap().module_id(),
        Some(HOST_ID)
    );
}

#[test]
fn export_sources_are_watched_and_reloaded_with_their_importer() {
    let root = workspace(HOST);
    let modules = modules(root.path());
    let catalog = FrontendCatalog::from_modules(&modules, None).unwrap();
    let kit_dir = &modules[KIT_ID].path;
    for file in ["src/mixer.mesh", "src/tick.mesh"] {
        assert!(
            catalog
                .watched_source_paths_for_host(HOST_ID, None)
                .contains(&kit_dir.join(file)),
            "{file} must be in the host's watch set"
        );
    }

    write(
        root.path(),
        "kit/src/mixer.mesh",
        &MIXER.replace("<Tick />", "<Tick /><text>edited</text>"),
    );
    let host = &modules[HOST_ID];
    let (_, published) = FrontendCatalogHandle::from(catalog)
        .reload_module(HOST_ID, &host.manifest, &host.path)
        .unwrap();
    let component = mount((*published.catalog).clone());
    assert_eq!(
        texts(&component),
        ["Named", "tick", "edited", "projected", "default"]
    );
}

#[test]
fn importing_an_undeclared_export_is_a_composition_error() {
    let root = workspace(
        r#"<template><Missing /></template>
<script lang="luau">local Missing = require("@mesh/test-kit/missing")</script>"#,
    );
    let catalog = FrontendCatalog::from_modules(&modules(root.path()), None).unwrap();
    let failure = catalog
        .module_failure(HOST_ID)
        .expect("the importer is rejected");
    assert!(
        failure.message.contains(
            "module '@mesh/test-kit' exports no component named 'missing'; its named exports are: mixer"
        ),
        "{}",
        failure.message
    );
    assert!(catalog.modules.contains_key(KIT_ID));
}

#[test]
fn projected_content_must_target_a_slot_the_export_declares() {
    let root = workspace(
        r#"<template><Mixer><text slot="footer">x</text></Mixer></template>
<script lang="luau">local Mixer = require("@mesh/test-kit/mixer")</script>"#,
    );
    let catalog = FrontendCatalog::from_modules(&modules(root.path()), None).unwrap();
    let failure = catalog
        .module_failure(HOST_ID)
        .expect("the importer is rejected");
    assert!(
        failure
            .message
            .contains("unknown_slot: component `Mixer` has no slot `footer`"),
        "{}",
        failure.message
    );
}

#[test]
fn changing_a_bound_prop_on_a_named_export_patches_child_without_rebuilding_parent() {
    let root = workspace(
        r##"<template>
<column style="width: 240px; height: 200px">
  <Mixer title={heading} />
  <Kit />
</column>
</template>
<script lang="luau">
local Kit = require("@mesh/test-kit")
local Mixer = require("@mesh/test-kit/mixer")
heading = "Initial"
function rename()
  heading = "Updated"
end
</script>
<style>.mixer-title { background-color: #ff0000; }</style>
"##,
    );
    let catalog = FrontendCatalog::from_modules(&modules(root.path()), None).unwrap();
    assert!(catalog.diagnostics().is_empty(), "{:?}", catalog.diagnostics());

    let mut component = mount(catalog);
    let theme = default_theme();
    let extent = SurfaceExtent::unpadded(240, 200);
    let mut buffer = PixelBuffer::new(240, 200);
    component.invalidate_script_state();
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    assert_eq!(texts(&component), ["Initial", "tick", "default"]);

    component.take_invalidation_snapshot();
    component.call_namespaced_handler("rename", &[]).unwrap();
    assert!(
        !component
            .dirty_types
            .contains(ComponentDirtyFlags::SCRIPT_NARROW),
        "named export prop write should patch in place without scheduling a parent rebuild"
    );
    component
        .paint_raster(&theme, extent, &mut buffer, 1.0)
        .unwrap();
    let snapshot = component.take_invalidation_snapshot().unwrap();
    assert!(!snapshot.full_rebuild);
    assert_eq!(snapshot.component.script_narrow, 0);
    assert!(snapshot.patched_node_count >= 1);
    assert_eq!(texts(&component), ["Updated", "tick", "default"]);

    // The patched binding must retain the exporting module's identity and style scope.
    let tree = component.last_tree.as_ref().unwrap();
    let title = first_node_by_class(tree, "mixer-title").unwrap();
    assert_eq!(title.module_id(), Some(KIT_ID));
    assert_eq!(
        title.computed_style.background_color,
        mesh_core_elements::style::Color {
            r: 0,
            g: 255,
            b: 0,
            a: 255,
        }
    );

    let patched_pixels = buffer.data().to_vec();
    let mut fresh_buffer = PixelBuffer::new(240, 200);
    component.invalidate_script_state();
    component
        .paint_raster(&theme, extent, &mut fresh_buffer, 1.0)
        .unwrap();
    assert_eq!(patched_pixels, fresh_buffer.data());
}

#[test]
fn one_edit_can_add_a_prop_to_an_import_and_pass_it() {
    let root = workspace(
        r#"<template><Kit /></template>
<script lang="luau">local Kit = require("@mesh/test-kit")</script>"#,
    );
    let catalog = FrontendCatalog::from_modules(&modules(root.path()), None).unwrap();
    let mut component = mount(catalog);

    write(
        root.path(),
        "kit/src/main.mesh",
        r#"<props>{ word = { type = "string", default = "" } }</props>
<template><text>{props.word}</text></template>"#,
    );
    write(
        root.path(),
        "host/src/main.mesh",
        r#"<template><Kit word="added" /></template>
<script lang="luau">local Kit = require("@mesh/test-kit")</script>"#,
    );
    assert!(component.reload_source().unwrap());
}

#[test]
fn an_imported_module_reaches_only_its_own_elements() {
    let probe = |names: [&str; 2]| {
        let [other, own] = names;
        format!(
            "function probe()\n\
                 other = refs.{other} ~= nil and refs.{other}.present and refs.{other}.value or \"absent\"\n\
                 own = refs.{own}.value\n\
                 refs.{other}.value = \"overwritten\"\n\
             end"
        )
    };
    let root = workspace(&format!(
        r#"<template><column>
  <input ref="host_field" value="host text" />
  <Mixer />
</column></template>
<script lang="luau">
local Mixer = require("@mesh/test-kit/mixer")
other = ""
own = ""
{}
</script>"#,
        probe(["kit_secret", "host_field"])
    ));
    write(
        root.path(),
        "kit/src/mixer.mesh",
        &format!(
            r#"<template><column>
  <password ref="kit_secret" />
</column></template>
<script lang="luau">
other = ""
own = ""
function fill() refs.kit_secret.value = "hunter2" end
{}
</script>"#,
            probe(["host_field", "kit_secret"])
        ),
    );
    let mut component = mount(FrontendCatalog::from_modules(&modules(root.path()), None).unwrap());
    let call = |component: &FrontendSurfaceComponent, module: &str, handler: &str| {
        let mut runtimes = component.runtimes.lock().unwrap();
        let runtime = runtimes
            .values_mut()
            .find(|runtime| runtime.package_id == module)
            .expect("a component of the module is mounted");
        runtime.script_ctx.call_handler(handler, &[]).unwrap();
        ["other", "own"].map(|name| {
            let value = runtime.script_ctx.state().get(name);
            value.and_then(|value| value.as_str().map(str::to_owned)).unwrap_or_default()
        })
    };
    let repaint = |component: &mut FrontendSurfaceComponent| {
        component.apply_element_actions().unwrap();
        component
            .paint_raster(
                &default_theme(),
                SurfaceExtent::unpadded(240, 200),
                &mut PixelBuffer::new(240, 200),
                1.0,
            )
            .unwrap();
    };
    call(&component, KIT_ID, "fill");
    repaint(&mut component);

    assert_eq!(call(&component, KIT_ID, "probe"), ["absent", "hunter2"]);
    component.apply_element_actions().unwrap();
    assert!(!component.input_values.values().any(|value| value == "overwritten"));

    // The surface composed the kit, so it may fill the field but not read it.
    assert_eq!(call(&component, HOST_ID, "probe"), ["absent", "host text"]);
    component.apply_element_actions().unwrap();
    assert!(component.input_values.values().any(|value| value == "overwritten"));
}
