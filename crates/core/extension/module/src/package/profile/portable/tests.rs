use super::*;
use crate::package::LockedBundle;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("mesh-transfer-{}-{nonce}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::create_dir_all(dir.join("profiles")).unwrap();
        fs::write(dir.join("active-profile"), "local\n").unwrap();
        fs::write(
            dir.join("module.json"),
            r#"{"mesh":{"modulesDir":"modules"}}"#,
        )
        .unwrap();
        for (id, mut spec) in [
            (
                "base",
                json!({"kind":"backend","entry":"src/main.luau",
                   "provides":{"settings":{"namespace":"@demo/base","schema":{
                      "compact":{"type":"boolean","portable":true}
                   }}}
                }),
            ),
            (
                "bar",
                json!({
                    "kind":"ui","entry":"src/main.mesh","surface":{"anchor":"top"},
                    "accessibility":{"role":"toolbar"}
                }),
            ),
            (
                "desk",
                json!({
                    "kind":"composition",
                    "uses":{"modules":{"@demo/bar":"^1.0", "@demo/service":"^1.0"}},
                    "compose":{"roots":{"@demo/bar#main":{"module":"@demo/bar"}},"backgroundServices":["@demo/service"]}
                }),
            ),
            (
                "service",
                json!({
                    "kind":"backend","entry":"src/main.luau",
                    "provides":{"settings":{"namespace":"@demo/service","schema":{
                        "group":{"type":"boolean","portable":true},
                        "style":{"type":"string","enum":["compact","full"],"portable":true},
                        "private":{"type":"string","secret":true,"portable":true,"enum":["token-843"]},
                        "scale":{"type":"number","minimum":1,"maximum":4,"portable":true},
                        "other":{"type":"boolean"},
                        "message":{"type":"string","portable":true}
                    }}}
                }),
            ),
        ] {
            let path = dir.join("modules/demo").join(id);
            fs::create_dir_all(&path).unwrap();
            spec["apiVersion"] = json!("0.1");
            fs::write(
                path.join("module.json"),
                json!({
                    "name":format!("@demo/{id}"),"version":"1.0.2","mesh":spec
                })
                .to_string(),
            )
            .unwrap();
        }
        let profile = json!({
            "schemaVersion":3, "revision":19, "from":{"module":"@demo/desk","version":"1.0.2"},
            "roots":{"@demo/bar#main":{"surface":{"anchor":"bottom","output":"DP-17","keyboard_mode":"exclusive"}}},
            "settings":{
                "shell":{
                    "layout":{"dock_side":"left","banner_position":"bottom-left"},
                    "fonts":{"base_size":17,"ui_family":"private-font"},
                    "theme":{"tokens":{"color-primary":"#123456","color-surface":"url(private-path)"},"stylesheet":"private-sheet"},
                    "keyboard":{"sticky_keys":true}, "i18n":{"locale":"sk"},
                    "automation":{"clients":{"my-client":{"grant":true}}},
                    "render":{"backdrop":{"image":"/home/private/images/wall.png"}}
                },
                "@demo/bar#main":{"surface":{"layer":"top","output":"primary","aliases":["private-app"]}},
                "@demo/service":{"group":true,"style":"compact","private":"token-843","scale":2,"other":true,"message":"private-message"}
            },
            "context":{"@demo/bar.custom":"private-custom"}
        });
        fs::write(dir.join("profiles/local.json"), profile.to_string()).unwrap();
        Self(dir)
    }

    fn root(&self) -> PathBuf {
        self.0.join("module.json")
    }
    fn file(&self) -> PathBuf {
        self.0.join("shared.profile.json")
    }
    fn export(&self) -> ProfileTransfer {
        export_portable_profile(&self.root(), "local", &self.file()).unwrap()
    }
    fn import(&self, name: &str, dry_run: bool) -> Result<ProfileTransfer, Error> {
        import_portable_profile(&self.root(), &self.file(), Some(name), dry_run)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn shipped_layouts_resolve_without_lock_sources_or_host_requirements() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../config/module.json");
    let graph = load_installed_module_graph_for_profile(&root, &ShellProfile::new()).unwrap();
    let lock = MeshLock::default();
    let hosts = graph.machine_host();
    for node in graph.modules_by_kind(crate::package::ModuleKind::Composition) {
        if hosts == Some(&node.id) {
            continue;
        }
        let id = &node.id;
        let mut profile =
            ShellProfile::from_json_str(&json!({"from": {"module": id}}).to_string()).unwrap();
        profile.settings.insert(
            "shell".into(),
            json!({
                "theme":{"active":"@mesh/windows-xp:luna"},
                "i18n":{"locale":"sk"}
            }),
        );
        profile.settings = preferences::portable_settings(&graph, &profile.settings);
        assert_eq!(
            profile.settings["shell"],
            json!({"theme":{"active":"@mesh/windows-xp:luna"}})
        );
        let required = Requirements::for_profile(&profile, &graph, &lock)
            .unwrap_or_else(|error| panic!("{id} {error}"));
        assert!(required.modules.contains_key(id));
        assert!(required.modules.contains_key("@mesh/windows-xp"));
        assert!(
            hosts.is_none_or(|host| !required.modules.contains_key(host)),
            "{id}"
        );
        assert!(required.bundles.is_empty());
        required.check(&graph, &lock).unwrap();
    }
}

#[test]
fn export_drops_machine_state_and_import_preserves_inactive_sparse_deltas() {
    let source = Fixture::new();
    let target = Fixture::new();
    let report = source.export();
    assert!(report.omitted_local_preferences);
    assert_eq!(
        fs::metadata(source.file()).unwrap().permissions().mode() & 0o077,
        0
    );
    assert_eq!((report.modules, report.bundles), (3, 0));
    let bytes = fs::read_to_string(source.file()).unwrap();
    let doc: Value = serde_json::from_str(&bytes).unwrap();
    assert_eq!(doc["requires"]["modules"]["@demo/desk"], "=1.0.2");
    assert_eq!(doc["requires"]["modules"]["@demo/bar"], "^1.0.2");
    for local in [
        "private",
        "843",
        "keyboard",
        "home/",
        "i18n",
        "automation",
        "DP-17",
        "grant",
        "revision",
    ] {
        assert!(
            !bytes.contains(local),
            "{local} leaked into the exchange file"
        );
    }
    let exported = &doc["profile"];
    assert_eq!(
        exported["settings"]["shell"]["theme"]["tokens"],
        json!({"color-primary":"#123456"})
    );
    assert_eq!(
        exported["settings"]["@demo/service"],
        json!({"group":true,"style":"compact","scale":2})
    );
    assert_eq!(
        exported["settings"]["@demo/bar#main"],
        json!({"surface":{"layer":"top","output":"primary"}})
    );
    assert_eq!(
        exported["settings"]["shell"]["fonts"],
        json!({"base_size":17})
    );
    assert_eq!(exported["settings"]["shell"]["layout"]["dock_side"], "left");
    assert_eq!(
        exported["roots"]["@demo/bar#main"]["surface"],
        json!({"anchor":"bottom"})
    );
    assert_eq!(exported["backgroundServices"], json!([]));
    fs::copy(source.file(), target.file()).unwrap();
    let before = fs::read(target.0.join("profiles/local.json")).unwrap();
    assert!(target.import("copy", true).is_ok());
    assert!(!target.0.join("profiles/copy.json").exists());
    assert!(!target.0.join(".mesh-control-plane.lock").exists());
    assert_eq!(target.import("copy", false).unwrap().id, "copy");
    let paths = ProfilePaths::from_root_graph(&target.root()).unwrap();
    assert_eq!(paths.active_profile_id().unwrap().as_deref(), Some("local"));
    assert_eq!(paths.load("copy").unwrap().revision, 1);
    assert_eq!(
        fs::metadata(paths.profile_path("copy").unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o077,
        0
    );
    assert_eq!(
        fs::read(target.0.join("profiles/local.json")).unwrap(),
        before
    );
    assert!(!target.0.join("mesh.lock").exists());
    let again = target.0.join("repeat.json");
    assert!(
        !export_portable_profile(&target.root(), "copy", &again)
            .unwrap()
            .omitted_local_preferences
    );
    let mut redoc: Value = serde_json::from_slice(&fs::read(again).unwrap()).unwrap();
    redoc["id"] = json!("local");
    assert_eq!(redoc, doc);
}

#[test]
fn transfer_never_overwrites_or_activates_a_stale_pointer() {
    let fixture = Fixture::new();
    fixture.export();
    let existing = fixture.0.join("profiles/local.json");
    let original = fs::read(&existing).unwrap();
    assert!(export_portable_profile(&fixture.root(), "local", &fixture.file()).is_err());
    assert!(
        export_portable_profile(
            &fixture.root(),
            "local",
            &fixture.0.join("profiles/new.json")
        )
        .is_err()
    );
    assert!(import_portable_profile(&fixture.root(), &fixture.file(), None, false).is_err());
    assert_eq!(fs::read(&existing).unwrap(), original);
    fs::write(fixture.0.join("profiles/zero.json"), "{}").unwrap();
    assert!(fixture.import("zero", false).is_err());
    assert!(fixture.import("../escape", false).is_err());
    fs::write(fixture.0.join("active-profile"), "stale").unwrap();
    assert!(fixture.import("stale", false).is_err());
    assert!(!fixture.0.join("profiles/stale.json").exists());
    assert!(write_atomically(&existing, b"race", false).is_err());
    assert_eq!(fs::read(&existing).unwrap(), original);
}

#[test]
fn transfer_rejects_nonportable_content_wrong_versions_and_unmet_requirements() {
    let fixture = Fixture::new();
    fixture.export();
    let original: Value = serde_json::from_slice(&fs::read(fixture.file()).unwrap()).unwrap();
    for (path, value) in [
        ("/version", json!(5)),
        ("/requires/modules", json!({})),
        ("/profile/settings/@demo~1service", json!({"scale":9})),
        ("/id", json!("../other")),
        (
            "/profile/settings/shell",
            json!({"automation":{"clients":{"x":true}}}),
        ),
        (
            "/profile/settings/@demo~1service",
            json!({"private":"token-843"}),
        ),
        (
            "/profile/settings/@demo~1service",
            json!({"style":"unknown"}),
        ),
        (
            "/profile/roots/@demo~1bar#main/surface",
            json!({"output":"eDP-1"}),
        ),
        ("/requires/modules/@demo~1bar", json!("^1.1")),
        ("/requires/modules", json!({"@demo/not-installed":"^1.0"})),
        (
            "/requires",
            json!({"modules":{},"bundles":{"@demo/missing":"^1.2"}}),
        ),
        (
            "/requires",
            json!({"modules":{},"sources":{"demo":"https://example.invalid"}}),
        ),
    ] {
        let mut edited = original.clone();
        *edited.pointer_mut(path).unwrap() = value;
        fs::write(fixture.file(), edited.to_string()).unwrap();
        let error = fixture.import("copy", false).expect_err(path);
        if path.ends_with("modules/@demo~1bar") {
            assert!(error.to_string().contains("@demo/bar@^1.1"), "{error}");
        }
        assert!(!fixture.0.join("profiles/copy.json").exists());
    }
}

#[test]
fn exchange_keeps_ordered_slots_without_arbitrary_component_state() {
    let mut profile = ShellProfile::from_json_str(
        &json!({
            "slots":{"mesh.actions":{"order":["@demo/one","@demo/two"]}},
            "nodeSlots":{"@demo/bar#main":{"mesh.middle":{"nodes":[
                {"id":"first","use":"@demo/time:clock","props":{"alarm":"home address"}},
                {"id":"second","use":"@demo/weather:summary"}
            ]}}}
        })
        .to_string(),
    )
    .unwrap();
    assert!(preferences::filter_placements(&mut profile).unwrap());
    assert!(!preferences::filter_placements(&mut profile).unwrap());
    assert_eq!(
        profile.slots["mesh.actions"].order,
        ["@demo/one", "@demo/two"]
    );
    let nodes = &profile.node_slots["@demo/bar#main"]["mesh.middle"].nodes;
    assert_eq!(nodes[0].contribution, "@demo/time:clock");
    assert!(nodes[0].props.is_empty());
    assert_eq!(nodes[1].id, "second");
    profile
        .slots
        .get_mut("mesh.actions")
        .unwrap()
        .order
        .push("../bad".into());
    assert!(preferences::filter_placements(&mut profile).is_err());
}

#[test]
fn exchange_limits_file_size_and_rejects_indirect_files() {
    let fixture = Fixture::new();
    fixture.export();
    symlink(fixture.file(), fixture.0.join("link")).unwrap();
    symlink(
        fixture.0.join("missing"),
        fixture.0.join("profiles/redirect.json"),
    )
    .unwrap();
    assert!(fixture.import("redirect", false).is_err());
    assert!(Document::read(&fixture.0.join("link")).is_err());
    assert!(Document::read(&fixture.0).is_err());
    fs::write(fixture.file(), vec![b' '; FILE_LIMIT as usize + 1]).unwrap();
    assert!(
        Document::read(&fixture.file())
            .unwrap_err()
            .to_string()
            .contains("2 MiB")
    );
}

#[test]
fn requirements_follow_only_relevant_bundles_without_copying_trust_or_paths() {
    let fixture = Fixture::new();
    let mut profile = ShellProfile::from_path(&fixture.0.join("profiles/local.json")).unwrap();
    let mut lock = MeshLock::default();
    let (graph, _) = project(&fixture.root(), &mut profile, None, &lock).unwrap();
    for (name, module) in [
        ("primary", "desk"),
        ("foundation", "base"),
        ("other", "unused"),
    ] {
        lock.bundles.insert(
            format!("@demo/{name}"),
            LockedBundle {
                version: "2.3.0".into(),
                digest: "private-digest".into(),
                signature: None,
                shell: None,
                members: BTreeMap::from([(format!("@demo/{module}"), "private-path".into())]),
                requires: if name == "primary" {
                    BTreeMap::from([
                        ("@demo/base".into(), "^1".into()),
                        ("@demo/service".into(), "^1".into()),
                    ])
                } else {
                    BTreeMap::new()
                },
            },
        );
    }
    let needs = Requirements::for_profile(&profile, &graph, &lock).unwrap();
    assert_eq!(needs.bundles.len(), 2);
    assert_eq!(needs.modules["@demo/base"], "^1.0.2");
    assert_eq!(needs.bundles["@demo/foundation"], "^2.3.0");
    assert!(!serde_json::to_string(&needs).unwrap().contains("private"));
    needs.check(&graph, &lock).unwrap();
    lock.bundles.remove("@demo/foundation");
    assert!(needs.check(&graph, &lock).is_err());
}

#[test]
fn read_only_bundle_requirements_are_portable_without_the_package_manager_path() {
    let fixture = Fixture::new();
    let directory = fixture.0.join("external");
    let distribution = directory.join("demo");
    fs::create_dir_all(&distribution).unwrap();
    fs::rename(
        fixture.0.join("modules/demo/desk"),
        distribution.join("shell"),
    )
    .unwrap();
    fs::write(
        distribution.join("bundle.json"),
        json!({
            "name":"@demo/desk","version":"2.2.0","schemaVersion":1,"modules":["shell"],
            "shell":"@demo/desk", "requires":{"@demo/base":"^1"}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        fixture.root(),
        json!({"mesh":{"modulesDir":"modules","readOnlyRoots":[directory]}}).to_string(),
    )
    .unwrap();
    let report = fixture.export();
    assert_eq!(report.bundles, 1);
    let doc = Document::read(&fixture.file()).unwrap();
    assert_eq!(doc.requires.bundles["@demo/desk"], "^2.2.0");
    assert!(doc.requires.modules.contains_key("@demo/base"));
    assert!(
        !serde_json::to_string(&doc)
            .unwrap()
            .contains(directory.to_str().unwrap())
    );
    assert!(fixture.import("copy", true).is_ok());
    assert!(!fixture.0.join("mesh.lock").exists());
}

#[test]
fn local_bundle_uses_real_staging_and_keeps_the_parent_composition() {
    use crate::package::{PackageOperation, PackageOwner, PackageTransaction};
    let fixture = Fixture::new();
    let output = fixture.0.join("saved");
    let summary = bundle_profile(&fixture.root(), "local", "@alice/saved", &output).unwrap();
    assert!(summary.omitted_local_preferences);
    let source = fs::read_to_string(output.join("shell/module.json")).unwrap();
    for local in [
        "private",
        "DP-17",
        "keyboard",
        "capabilities",
        "sources",
        "i18n",
    ] {
        assert!(!source.contains(local), "{local}");
    }
    let json: Value = serde_json::from_str(&source).unwrap();
    assert_eq!(json["mesh"]["extends"], "@demo/desk");
    assert_eq!(json["mesh"]["uses"]["modules"]["@demo/desk"], "=1.0.2");
    assert!(json["mesh"]["uses"]["modules"].get("@demo/base").is_none());
    let compose = &json["mesh"]["compose"];
    assert_eq!(
        compose["roots"]["@demo/bar#main"]["surface"]["anchor"],
        "bottom"
    );
    assert!(compose["settings"]["shell"].get("theme").is_none());
    assert!(compose["settings"]["shell"].get("layout").is_none());
    assert_eq!(compose["settings"]["@demo/service"]["group"], true);
    let transaction =
        PackageTransaction::begin(&fixture.0, PackageOwner::Cli, PackageOperation::Install)
            .unwrap();
    let staged = transaction
        .stage_package_source(output.to_str().unwrap())
        .unwrap();
    let review = transaction
        .preview_install(&fixture.root(), &staged)
        .unwrap();
    assert_eq!(review.len(), 1);
    assert_eq!(review[0].0.name, "@alice/saved");
    assert!(review[0].1.capabilities.is_empty());
    assert_eq!(
        staged[0].bundle().unwrap().locked.shell.as_deref(),
        Some("@alice/saved")
    );
    transaction.abort().unwrap();
    assert_eq!(
        fs::read_to_string(fixture.0.join("active-profile")).unwrap(),
        "local\n"
    );
    assert!(!fixture.0.join("mesh.lock").exists());
    assert!(!fixture.0.join("modules/alice").exists());
}

#[test]
fn local_bundle_never_replaces_files_or_uses_a_live_module_location() {
    let fixture = Fixture::new();
    let dir = fixture.0.join("out");
    for name in ["@mesh/reserved", "@demo/bar", "bad-name"] {
        assert!(bundle_profile(&fixture.root(), "local", name, &dir).is_err());
        assert!(!dir.exists());
    }
    for dir in [
        fixture.0.join("modules/inventory"),
        fixture.0.join("profiles/new"),
        fixture.0.join("modules/demo/live"),
    ] {
        assert!(bundle_profile(&fixture.root(), "local", "@alice/new", &dir).is_err());
        assert!(!dir.exists());
    }
    let inventory = fixture.0.join("modules/demo/stray.json");
    assert!(export_portable_profile(&fixture.root(), "local", &inventory).is_err());
    assert!(!inventory.exists());
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("bundle.json"), "user data").unwrap();
    assert!(bundle_profile(&fixture.root(), "local", "@alice/new", &dir).is_err());
    assert_eq!(
        fs::read_to_string(dir.join("bundle.json")).unwrap(),
        "user data"
    );
    let mut profile = ShellProfile::from_path(&fixture.0.join("profiles/local.json")).unwrap();
    profile
        .dependency_forks
        .insert("@demo/desk".into(), "@alice/desk".into());
    fs::write(
        fixture.0.join("profiles/fork.json"),
        serde_json::to_string(&profile).unwrap(),
    )
    .unwrap();
    let error = bundle_profile(
        &fixture.root(),
        "fork",
        "@alice/new",
        &fixture.0.join("fresh"),
    )
    .unwrap_err();
    assert!(error.to_string().contains("profile export"), "{error}");
}

#[test]
fn rejected_packages_cannot_classify_preferences_or_satisfy_exchange_requirements() {
    let f = Fixture::new();
    f.export();
    fs::write(
        f.root(),
        json!({"mesh":{"modulesDir":"modules","trustPolicy":{"minimum":"community"}}}).to_string(),
    )
    .unwrap();
    fs::write(
        f.0.join("profiles/empty.json"),
        json!({"settings":{"@demo/base":{"compact":true}}}).to_string(),
    )
    .unwrap();
    let file = f.0.join("empty.profile.json");
    let report = export_portable_profile(&f.root(), "empty", &file).unwrap();
    assert!(report.omitted_local_preferences);
    let exported = Document::read(&file).unwrap();
    assert!(exported.profile.settings.is_empty());
    assert!(exported.requires.modules.is_empty());
    for dry_run in [true, false] {
        let error = f.import("copy", dry_run).unwrap_err();
        assert!(error.to_string().contains("trust policy"), "{error}");
    }
    assert!(!f.0.join("profiles/copy.json").exists());
    assert!(bundle_profile(&f.root(), "local", "@me/bundle", &f.0.join("out")).is_err());
    assert!(!f.0.join("out").exists());
}

#[test]
fn exchange_cannot_occupy_a_package_journal_or_a_transaction_workspace() {
    let f = Fixture::new();
    let workspace = f.0.join(".mesh-package-transaction-private");
    fs::create_dir(&workspace).unwrap();
    for destination in [
        f.0.join(".mesh-package-transaction.json"),
        f.0.join(".mesh-package.lock"),
        workspace.join("state"),
    ] {
        assert!(export_portable_profile(&f.root(), "local", &destination).is_err());
        assert!(bundle_profile(&f.root(), "local", "@demo/new", &destination).is_err());
        assert!(!destination.exists());
    }
}

#[test]
fn install_dir_rejects_profile_and_bundle_exports_into_either_inventory() {
    let f = Fixture::new();
    fs::write(
        f.root(),
        json!({"mesh":{"modulesDir":"modules","installDir":"managed/apps"}}).to_string(),
    )
    .unwrap();
    let managed = f.0.join("managed");
    let apps = managed.join("apps");
    assert!(export_portable_profile(&f.root(), "local", &managed).is_err());
    assert!(!managed.exists());
    fs::create_dir(&managed).unwrap();
    assert!(bundle_profile(&f.root(), "local", "@me/bundle", &apps).is_err());
    assert!(!apps.exists());
    fs::create_dir(&apps).unwrap();
    for location in [apps.join("out"), f.0.join("modules/out")] {
        assert!(export_portable_profile(&f.root(), "local", &location).is_err());
        assert!(bundle_profile(&f.root(), "local", "@me/bundle", &location).is_err());
        assert!(!location.exists());
    }
    f.export();
}

#[test]
fn composition_design_converts_layout_and_theme_pins_without_flattening() {
    use crate::package::{EffectiveComposition, LayoutRoot, ProfileRootInstance, ShellRole};
    let mut effective = EffectiveComposition::default();
    for (module, role, edge) in [
        ("dock", ShellRole::Dock, "right"),
        ("notices", ShellRole::Notifications, "top-right"),
        ("panel", ShellRole::Panel, "top"),
    ] {
        let id = format!("@demo/{module}#main");
        effective.spec.roots.insert(
            id.clone(),
            ProfileRootInstance {
                module: format!("@demo/{module}"),
                ..Default::default()
            },
        );
        effective.layout.roots.push(LayoutRoot {
            id,
            role: Some(role),
            anchor: Some(edge),
            pinned: false,
        });
    }
    let mut profile = ShellProfile::new();
    profile.settings.insert(
        "shell".into(),
        json!({
            "theme":{"active":"@demo/theme:current","context":{"density":"compact"},"mode":"dark"},
            "layout":{"dock_side":"left","banner_position":"bottom-left"}
        }),
    );
    assert!(scaffold::design(&mut profile, &effective).unwrap());
    assert_eq!(profile.resources.theme.as_deref(), Some("@demo/theme"));
    assert_eq!(profile.context["density"], "compact");
    assert!(profile.settings.is_empty());
    assert_eq!(profile.roots.len(), 2);
    for (id, edge) in [
        ("@demo/dock#main", "left"),
        ("@demo/notices#main", "bottom-left"),
    ] {
        assert_eq!(profile.roots[id].active, None);
        assert_eq!(
            profile.roots[id]
                .surface
                .as_ref()
                .unwrap()
                .anchor
                .as_deref(),
            Some(edge)
        );
    }
}

#[test]
fn checking_a_dormant_provider_preference_does_not_activate_it() {
    use crate::package::ModuleManifest;
    let fixture = Fixture::new();
    let source = fixture.0.join("profiles/local.json");
    let mut profile = ShellProfile::from_path(&source).unwrap();
    profile
        .settings
        .insert("@demo/base".into(), json!({"compact":true}));
    fs::write(&source, serde_json::to_string(&profile).unwrap()).unwrap();

    let graph = load_installed_module_graph_for_profile(&fixture.root(), &profile).unwrap();
    assert!(!graph.module("@demo/base").unwrap().enabled);
    fixture.export();
    fixture.import("copy", false).unwrap();
    let copy = ShellProfile::from_path(&fixture.0.join("profiles/copy.json")).unwrap();
    assert_eq!(copy.settings["@demo/base"]["compact"], true);

    let output = fixture.0.join("saved");
    bundle_profile(&fixture.root(), "local", "@alice/saved", &output).unwrap();
    let descriptor: Value =
        serde_json::from_slice(&fs::read(output.join("bundle.json")).unwrap()).unwrap();
    assert_eq!(descriptor["requires"]["@demo/base"], "^1.0.2");
    let module = ModuleManifest::from_path(&output.join("shell/module.json")).unwrap();
    assert!(!module.mesh.uses.modules.contains_key("@demo/base"));
    let derived = ShellProfile::from_json_str(r#"{"from":{"module":"@alice/saved"}}"#).unwrap();
    let active = derived
        .active_module_ids(
            graph
                .modules()
                .into_iter()
                .map(|node| node.manifest.as_ref())
                .chain([&module]),
        )
        .unwrap();
    assert!(!active.contains("@demo/base"));
    assert!(active.contains("@demo/service"));
}
