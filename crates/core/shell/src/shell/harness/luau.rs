//! Runs a module's `tests/**/*.test.luau` files.
//!
//! Each file runs in its own Luau state, apart from the component's realm:
//! a test reaches the component only through the harness table it receives.

use super::component::{ComponentHarness, HarnessError, MountOptions, PointerAction};
use super::measure::Measurement;
use super::pixels::Image;
use super::query::{ElementQuery, ElementSnapshot};
use mlua::{Lua, LuaSerdeExt, Table, Value};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const PRELUDE: &str = include_str!("prelude.luau");

thread_local! {
    /// The harness the running test mounted. Luau callbacks must be `Send`,
    /// and a harness holds this thread's clock, so they reach it here.
    static ACTIVE: RefCell<Option<ComponentHarness>> = const { RefCell::new(None) };
    /// The root graph, module directory and module id the running file tests.
    static TARGET: RefCell<Option<(PathBuf, PathBuf, String)>> = const { RefCell::new(None) };
    /// What the running test measured with `ui:measure`.
    static MEASUREMENTS: RefCell<Vec<Measurement>> = const { RefCell::new(Vec::new()) };
}

/// Set by `mesh-shell test --update-images`: `expect_image` rewrites its
/// reference instead of comparing.
pub const UPDATE_IMAGES_ENV: &str = "MESH_TEST_UPDATE_IMAGES";
const DEFAULT_IMAGE_TOLERANCE: u8 = 2;

const DEFAULT_MEASURE_RUNS: usize = 10;
const DEFAULT_MEASURE_WARMUP: usize = 2;

/// The result of one test.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TestOutcome {
    pub name: String,
    pub passed: bool,
    /// Why it failed: the failed expectation or error, with its source line.
    pub message: Option<String>,
    pub millis: f64,
    /// What the test measured with `ui:measure`, in order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub measurements: Vec<Measurement>,
}

/// The results of one test file.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TestReport {
    pub file: PathBuf,
    pub outcomes: Vec<TestOutcome>,
    /// Set when the file itself failed to load; it then has no outcomes.
    pub error: Option<String>,
}

/// Run every test file under `module_dir/tests` against `module_id` from the
/// root graph at `graph_path`. `filter` keeps tests whose name contains it.
pub fn run_module_tests(
    graph_path: &Path,
    module_dir: &Path,
    module_id: &str,
    filter: Option<&str>,
) -> Vec<TestReport> {
    let mut files = Vec::new();
    collect_test_files(&module_dir.join("tests"), &mut files);
    files.sort();
    TARGET.set(Some((
        graph_path.to_path_buf(),
        module_dir.to_path_buf(),
        module_id.to_string(),
    )));
    let reports = files
        .into_iter()
        .map(|file| {
            let label = file.strip_prefix(module_dir).unwrap_or(&file).to_path_buf();
            run_file(&file, &label, filter)
        })
        .collect();
    TARGET.set(None);
    reports
}

fn collect_test_files(dir: &Path, files: &mut Vec<PathBuf>) {
    if dir.is_symlink() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            collect_test_files(&path, files);
        } else if kind.is_file() && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".test.luau"))
        {
            files.push(path);
        }
    }
}

fn run_file(file: &Path, label: &Path, filter: Option<&str>) -> TestReport {
    let failed = |error: String| TestReport {
        file: label.to_path_buf(),
        outcomes: Vec::new(),
        error: Some(error),
    };
    let source = match std::fs::read_to_string(file) {
        Ok(source) => source,
        Err(error) => return failed(format!("cannot read: {error}")),
    };
    let lua = Lua::new();
    let library = match load_library(&lua) {
        Ok(library) => library,
        Err(error) => return failed(format!("mesh.test did not load: {}", message(&error))),
    };
    if let Err(error) = lua
        .load(source)
        .set_name(format!("@{}", label.display()))
        .exec()
    {
        return failed(message(&error));
    }
    let tests: Table = match library.get("tests") {
        Ok(tests) => tests,
        Err(error) => return failed(message(&error)),
    };
    let mut outcomes = Vec::new();
    for entry in tests.sequence_values::<Table>().flatten() {
        let Ok(name) = entry.get::<String>("name") else {
            continue;
        };
        if filter.is_some_and(|filter| !name.contains(filter)) {
            continue;
        }
        let started = Instant::now();
        let result = entry.get::<mlua::Function>("body").and_then(|body| {
            let harness = harness_table(&lua, &library)?;
            body.call::<()>(harness)
        });
        ACTIVE.set(None);
        outcomes.push(TestOutcome {
            name,
            passed: result.is_ok(),
            message: result.err().map(|error| message(&error)),
            millis: started.elapsed().as_secs_f64() * 1000.0,
            measurements: MEASUREMENTS.take(),
        });
    }
    TestReport {
        file: label.to_path_buf(),
        outcomes,
        error: None,
    }
}

fn load_library(lua: &Lua) -> mlua::Result<Table> {
    let library: Table = lua.load(PRELUDE).set_name("=mesh.test").eval()?;
    let provided = library.clone();
    lua.globals().set(
        "require",
        lua.create_function(move |lua, name: String| -> mlua::Result<Value> {
            if name == "mesh.test" {
                return Ok(Value::Table(provided.clone()));
            }
            match module_library_source(&name) {
                Some(source) => lua
                    .load(source)
                    .set_name(format!("={name}"))
                    .eval::<Value>(),
                None => Err(mlua::Error::runtime(format!(
                    "a test can require only \"mesh.test\" or a library the module under test provides, not {name:?}"
                ))),
            }
        })?,
    )?;
    Ok(library)
}

/// The source of `name` when the module under test provides it through
/// `mesh.provides.libraries` (`<namespace>/<file>` under the library's path).
fn module_library_source(name: &str) -> Option<String> {
    let (_, module_dir, _) = TARGET.with_borrow(Clone::clone)?;
    let manifest: serde_json::Value =
        serde_json::from_str(&mesh_core_files::ContainedFile::new(&module_dir, "module.json")
            .ok()?.read_utf8_bounded(1024 * 1024).ok()?).ok()?;
    let libraries = manifest.pointer("/mesh/provides/libraries")?.as_array()?;
    libraries.iter().find_map(|library| {
        let namespace = library.get("namespace")?.as_str()?;
        let path = library.get("path")?.as_str()?;
        let file = name.strip_prefix(namespace)?.strip_prefix('/')?;
        if file.is_empty() || file.contains("..") {
            return None;
        }
        mesh_core_files::ContainedFile::new(&module_dir, Path::new(path).join(format!("{file}.luau")))
            .ok()?.read_utf8_bounded(4 * 1024 * 1024).ok()
    })
}

/// The table a test receives as `h`.
fn harness_table(lua: &Lua, library: &Table) -> mlua::Result<Table> {
    let harness = lua.create_table()?;
    harness.set("expect", library.get::<mlua::Function>("expect")?)?;
    harness.set(
        "mount",
        lua.create_function(|lua, options: Option<Value>| {
            let options = mount_options(lua, "h.mount", options)?.unwrap_or_default();
            let (graph, module_dir, module) = TARGET
                .with_borrow(Clone::clone)
                .ok_or_else(|| mlua::Error::runtime("no module under test"))?;
            ACTIVE.set(None);
            let mounted =
                ComponentHarness::mount(&graph, &module_dir, &module, &options).map_err(runtime)?;
            ACTIVE.set(Some(mounted));
            surface_table(lua)
        })?,
    )?;
    harness.set(
        "remount",
        lua.create_function(|lua, options: Option<Value>| {
            let options = mount_options(lua, "h.remount", options)?;
            let mounted = ACTIVE
                .take()
                .ok_or_else(|| mlua::Error::runtime("mount the component first: h.mount()"))?;
            ACTIVE.set(Some(mounted.remount(options).map_err(runtime)?));
            surface_table(lua)
        })?,
    )?;
    harness.set("none", Value::NULL)?;
    harness.set(
        "now",
        lua.create_function(|_, ()| {
            Ok(mesh_core_scripting::clock::wall_now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs_f64())
                .unwrap_or_default())
        })?,
    )?;
    harness.set(
        "service",
        lua.create_function(|lua, (interface, state): (String, Value)| {
            let state: serde_json::Map<String, serde_json::Value> = lua
                .from_value(state)
                .map_err(|error| mlua::Error::runtime(format!("h.service state: {error}")))?;
            with_harness(|harness| harness.set_service_state(&interface, state))
        })?,
    )?;
    harness.set(
        "emit",
        lua.create_function(
            |lua, (interface, event, payload): (String, String, Value)| {
                let payload: serde_json::Value = lua.from_value(payload)?;
                with_harness(|harness| harness.emit(&interface, &event, payload))
            },
        )?,
    )?;
    harness.set(
        "reply",
        lua.create_function(
            |lua, (interface, method, result): (String, String, Value)| {
                let result: serde_json::Value = lua.from_value(result)?;
                with_harness(|harness| {
                    harness.set_reply(&interface, &method, result);
                    Ok(())
                })
            },
        )?,
    )?;
    harness.set(
        "health",
        lua.create_function(|lua, (module_id, report): (String, Value)| {
            let report: serde_json::Value = lua.from_value(report)?;
            with_harness(|harness| harness.set_module_health(&module_id, report))
        })?,
    )?;
    harness.set(
        "advance",
        lua.create_function(|_, milliseconds: f64| {
            if !milliseconds.is_finite() || milliseconds < 0.0 {
                return Err(mlua::Error::runtime(
                    "h.advance(ms) needs a non-negative number",
                ));
            }
            with_harness(|harness| harness.advance(Duration::from_secs_f64(milliseconds / 1000.0)))
        })?,
    )?;
    Ok(harness)
}

fn mount_options(
    lua: &Lua,
    call: &str,
    options: Option<Value>,
) -> mlua::Result<Option<MountOptions>> {
    options
        .map(|value| {
            lua.from_value(value)
                .map_err(|error| mlua::Error::runtime(format!("{call} options: {error}")))
        })
        .transpose()
}

/// The table `h.mount` returns; its functions are called with `:`.
fn surface_table(lua: &Lua) -> mlua::Result<Table> {
    let surface = lua.create_table()?;
    for (action, visible) in [("show", true), ("hide", false)] {
        surface.set(
            action,
            lua.create_function(move |_, _: Value| {
                with_harness(|harness| harness.set_visible(visible))
            })?,
        )?;
    }
    surface.set(
        "text",
        lua.create_function(|lua, _: Value| {
            let text = with_harness(|harness| Ok(harness.text()))?;
            lua.to_value(&text)
        })?,
    )?;
    surface.set(
        "all",
        lua.create_function(|lua, (_, query): (Value, Value)| {
            let query = element_query(lua, query)?;
            let found = with_harness(|harness| Ok(harness.query_all(&query)))?;
            let list = lua.create_table()?;
            for element in found {
                list.push(element_table(lua, element)?)?;
            }
            Ok(list)
        })?,
    )?;
    surface.set(
        "query",
        lua.create_function(|lua, (_, query): (Value, Value)| {
            let query = element_query(lua, query)?;
            match single(&query)? {
                Some(element) => Ok(Value::Table(element_table(lua, element)?)),
                None => Ok(Value::Nil),
            }
        })?,
    )?;
    surface.set(
        "find",
        lua.create_function(|lua, (_, query): (Value, Value)| {
            let query = element_query(lua, query)?;
            let element = single(&query)?.ok_or_else(|| {
                mlua::Error::runtime(format!("no element matches {}", describe(&query)))
            })?;
            element_table(lua, element)
        })?,
    )?;
    surface.set(
        "calls",
        lua.create_function(|lua, (_, interface): (Value, Option<String>)| {
            let interface =
                interface.map(|name| mesh_core_service::canonical_interface_name(&name));
            let calls = with_harness(|harness| Ok(harness.calls()))?;
            let list = lua.create_table()?;
            for call in calls.into_iter().filter(|call| {
                interface
                    .as_ref()
                    .is_none_or(|wanted| &call.interface == wanted)
            }) {
                let entry = lua.create_table()?;
                entry.set("interface", call.interface)?;
                entry.set("method", call.method)?;
                entry.set("args", lua.to_value(&call.payload)?)?;
                entry.set("status", call.status)?;
                list.push(entry)?;
            }
            Ok(list)
        })?,
    )?;
    surface.set(
        "surface_requests",
        lua.create_function(|lua, (_, action): (Value, Option<String>)| {
            let requests = with_harness(|harness| Ok(harness.surface_requests()))?;
            let list = lua.create_table()?;
            for request in requests
                .into_iter()
                .filter(|request| action.as_deref().is_none_or(|wanted| request.action == wanted))
            {
                let entry = lua.create_table()?;
                entry.set("action", request.action)?;
                entry.set("surface", request.surface)?;
                list.push(entry)?;
            }
            Ok(list)
        })?,
    )?;
    surface.set(
        "popups",
        lua.create_function(|lua, _: Value| {
            let popups = with_harness(|harness| Ok(harness.popups()))?;
            lua.to_value(&popups)
        })?,
    )?;
    surface.set(
        "screenshot",
        lua.create_function(|_, (_, path, surface): (Value, String, Option<String>)| {
            let path = module_path(&path)?;
            let image = with_harness(|harness| harness.screenshot(surface.as_deref()))?;
            image.write_png(&path).map_err(runtime)
        })?,
    )?;
    surface.set(
        "expect_image",
        lua.create_function(|_, (_, path, options): (Value, String, Option<Table>)| {
            let reference = module_path(&path)?;
            let tolerance = match &options {
                Some(options) => options
                    .get::<Option<u8>>("tolerance")?
                    .unwrap_or(DEFAULT_IMAGE_TOLERANCE),
                None => DEFAULT_IMAGE_TOLERANCE,
            };
            let max_ratio = match &options {
                Some(options) => options.get::<Option<f64>>("max_diff_ratio")?.unwrap_or(0.0),
                None => 0.0,
            };
            validate_diff_ratio(max_ratio)?;
            let strict = match &options {
                Some(options) => options.get::<Option<bool>>("require_reference")?.unwrap_or(false),
                None => false,
            };
            let surface = match &options {
                Some(options) => options.get::<Option<String>>("surface")?,
                None => None,
            };
            let actual = with_harness(|harness| harness.screenshot(surface.as_deref()))?;
            let update = std::env::var_os(UPDATE_IMAGES_ENV).is_some();
            let missing = !reference.try_exists().map_err(mlua::Error::external)?;
            if strict && missing && !update {
                return Err(mlua::Error::runtime(format!("missing image reference {path}")));
            }
            if missing || update {
                return actual.write_png(&reference).map_err(runtime);
            }
            let expected = Image::read_png(&reference).map_err(runtime)?;
            let mismatch = match expected.diff(&actual, tolerance) {
                None => Some(format!(
                    "is {}×{}, the reference {}×{}",
                    actual.width, actual.height, expected.width, expected.height
                )),
                Some(diff) if diff.differing as f64 > max_ratio * diff.total as f64 => {
                    Some(format!(
                        "differs in {} of {} pixels (largest channel difference {}, tolerance {tolerance})",
                        diff.differing, diff.total, diff.max_delta
                    ))
                }
                Some(_) => None,
            };
            let written = reference.with_extension("actual.png");
            let Some(mismatch) = mismatch else {
                let _ = std::fs::remove_file(&written);
                return Ok(());
            };
            actual.write_png(&written).map_err(runtime)?;
            Err(mlua::Error::runtime(format!(
                "the screenshot {mismatch} from {path}; wrote {} (rerun with --update-images to accept it)",
                written.display()
            )))
        })?,
    )?;
    surface.set(
        "press",
        lua.create_function(|_, (_, key, mods): (Value, String, Option<Table>)| {
            let mods = key_mods(mods)?;
            with_harness(|harness| harness.press(&key, mods))
        })?,
    )?;
    surface.set(
        "type",
        lua.create_function(|_, (_, text): (Value, String)| {
            with_harness(|harness| harness.type_text(&text))
        })?,
    )?;
    surface.set(
        "hover",
        lua.create_function(|_, (_, x, y, on): (Value, f32, f32, Option<String>)| {
            with_harness(|harness| harness.pointer_on(on.as_deref(), x, y, PointerAction::Move))
        })?,
    )?;
    surface.set(
        "tap",
        lua.create_function(|_, (_, x, y, on): (Value, f32, f32, Option<String>)| {
            with_harness(|harness| harness.pointer_on(on.as_deref(), x, y, PointerAction::Click))
        })?,
    )?;
    surface.set(
        "drag",
        lua.create_function(
            |_,
             (_, x0, y0, x1, y1, steps, on): (
                Value,
                f32,
                f32,
                f32,
                f32,
                Option<u32>,
                Option<String>,
            )| {
                with_harness(|harness| {
                    harness.drag_on(on.as_deref(), x0, y0, x1, y1, steps.unwrap_or(4))
                })
            },
        )?,
    )?;
    surface.set(
        "wheel",
        lua.create_function(
            |_, (_, x, y, dy, dx, on): (Value, f32, f32, f32, Option<f32>, Option<String>)| {
                let dx = dx.unwrap_or(0.0);
                with_harness(|harness| {
                    harness.pointer_on(on.as_deref(), x, y, PointerAction::Scroll { dx, dy })
                })
            },
        )?,
    )?;
    surface.set(
        "leave",
        lua.create_function(|_, (_, on): (Value, Option<String>)| {
            with_harness(|harness| harness.pointer_leave(on.as_deref()))
        })?,
    )?;
    surface.set(
        "measure",
        lua.create_function(
            |lua, (_, label, action, options): (Value, String, mlua::Function, Option<Table>)| {
                let option = |name: &str, default: usize| -> mlua::Result<usize> {
                    Ok(match &options {
                        Some(options) => options.get::<Option<usize>>(name)?.unwrap_or(default),
                        None => default,
                    })
                };
                let runs = option("runs", DEFAULT_MEASURE_RUNS)?.max(1);
                let warmup = option("warmup", DEFAULT_MEASURE_WARMUP)?;
                let mut samples = Vec::with_capacity(runs);
                for run in 0..warmup + runs {
                    with_harness(ComponentHarness::begin_sample)?;
                    action.call::<()>(())?;
                    let sample = with_harness(ComponentHarness::end_sample)?;
                    if run >= warmup {
                        samples.push(sample);
                    }
                }
                let measurement = Measurement::summarize(&label, &samples);
                let value = lua.to_value(&measurement)?;
                MEASUREMENTS.with_borrow_mut(|measurements| measurements.push(measurement));
                Ok(value)
            },
        )?,
    )?;
    surface.set(
        "accessibility_issues",
        lua.create_function(|lua, (_, options): (Value, Option<mlua::Table>)| {
            let keyboard = match options {
                Some(options) => options.get::<Option<bool>>("keyboard")?.unwrap_or(false),
                None => false,
            };
            let findings = with_harness(|harness| harness.accessibility_issues(keyboard))?;
            lua.to_value(&findings)
        })?,
    )?;
    surface.set(
        "diagnostics",
        lua.create_function(|lua, _: Value| {
            let issues = with_harness(|harness| Ok(harness.diagnostics()))?;
            let list = lua.create_table()?;
            for issue in issues {
                let entry = lua.create_table()?;
                entry.set("code", issue.issue_code)?;
                entry.set("severity", format!("{:?}", issue.severity).to_lowercase())?;
                entry.set("message", issue.message)?;
                list.push(entry)?;
            }
            Ok(list)
        })?,
    )?;
    Ok(surface)
}

/// The one element `query` matches; an error when several do.
fn single(query: &ElementQuery) -> mlua::Result<Option<ElementSnapshot>> {
    let mut found = with_harness(|harness| Ok(harness.query_all(query)))?;
    if found.len() > 1 {
        return Err(mlua::Error::runtime(format!(
            "{} elements match {}; narrow the query or use all()",
            found.len(),
            describe(query)
        )));
    }
    Ok(found.pop())
}

fn element_query(lua: &Lua, query: Value) -> mlua::Result<ElementQuery> {
    match query {
        Value::String(name) => Ok(ElementQuery {
            name: Some(name.to_str()?.to_string()),
            ..ElementQuery::default()
        }),
        Value::Table(_) => lua
            .from_value(query)
            .map_err(|error| mlua::Error::runtime(format!("element query: {error}"))),
        Value::Nil => Ok(ElementQuery::default()),
        other => Err(mlua::Error::runtime(format!(
            "an element query is a name or a table, not a {}",
            other.type_name()
        ))),
    }
}

fn describe(query: &ElementQuery) -> String {
    let fields = [
        ("ref", &query.reference),
        ("role", &query.role),
        ("name", &query.name),
        ("text", &query.text),
        ("class", &query.class),
        ("tag", &query.tag),
        ("key", &query.key),
    ];
    let parts: Vec<String> = fields
        .iter()
        .filter_map(|(field, value)| value.as_ref().map(|value| format!("{field} = {value:?}")))
        .collect();
    format!("{{ {} }}", parts.join(", "))
}

fn element_table(lua: &Lua, element: ElementSnapshot) -> mlua::Result<Table> {
    let key = element.key.clone();
    let options = mlua::SerializeOptions::new().serialize_none_to_null(false);
    let table = match lua.to_value_with(&element, options)? {
        Value::Table(table) => table,
        _ => return Err(mlua::Error::runtime("element snapshot is not a table")),
    };
    let click_key = key.clone();
    table.set(
        "click",
        lua.create_function(move |_, _: Value| with_harness(|harness| harness.click(&click_key)))?,
    )?;
    for action in ["focus", "blur", "scroll_into_view"] {
        let key = key.clone();
        table.set(
            action,
            lua.create_function(move |_, _: Value| {
                with_harness(|harness| harness.act(&key, action, serde_json::json!([])))
            })?,
        )?;
    }
    let press_key = key.clone();
    table.set(
        "press",
        lua.create_function(move |_, (_, name, mods): (Value, String, Option<Table>)| {
            let mods = key_mods(mods)?;
            with_harness(|harness| {
                harness.act(&press_key, "focus", serde_json::json!([]))?;
                harness.press(&name, mods)
            })
        })?,
    )?;
    let type_key = key.clone();
    table.set(
        "type",
        lua.create_function(move |_, (_, text): (Value, String)| {
            with_harness(|harness| {
                harness.act(&type_key, "focus", serde_json::json!([]))?;
                harness.type_text(&text)
            })
        })?,
    )?;
    for (name, action) in [
        ("hover", PointerAction::Move),
        ("tap", PointerAction::Click),
    ] {
        let key = key.clone();
        table.set(
            name,
            lua.create_function(move |_, _: Value| {
                with_harness(|harness| {
                    let (surface, x, y) = harness.element_centre(&key)?;
                    harness.pointer_on(surface.as_deref(), x, y, action)
                })
            })?,
        )?;
    }
    let wheel_key = key.clone();
    table.set(
        "wheel",
        lua.create_function(move |_, (_, dy, dx): (Value, f32, Option<f32>)| {
            let dx = dx.unwrap_or(0.0);
            with_harness(|harness| {
                let (surface, x, y) = harness.element_centre(&wheel_key)?;
                harness.pointer_on(surface.as_deref(), x, y, PointerAction::Scroll { dx, dy })
            })
        })?,
    )?;
    let drag_key = key.clone();
    table.set(
        "drag_by",
        lua.create_function(move |_, (_, dx, dy, steps): (Value, f32, f32, Option<u32>)| {
            with_harness(|harness| {
                let (surface, x, y) = harness.element_centre(&drag_key)?;
                harness.drag_on(
                    surface.as_deref(),
                    x,
                    y,
                    x + dx,
                    y + dy,
                    steps.unwrap_or(4),
                )
            })
        })?,
    )?;
    let value_key = key.clone();
    table.set(
        "set_value",
        lua.create_function(move |lua, (_, value): (Value, Value)| {
            let value: serde_json::Value = lua.from_value(value)?;
            with_harness(|harness| harness.act(&value_key, "set_value", serde_json::json!([value])))
        })?,
    )?;
    table.set(
        "scroll_to",
        lua.create_function(move |_, (_, top, left): (Value, f64, Option<f64>)| {
            let mut args = vec![serde_json::json!(top)];
            if let Some(left) = left {
                args.push(serde_json::json!(left));
            }
            with_harness(|harness| harness.act(&key, "scroll_to", serde_json::Value::Array(args)))
        })?,
    )?;
    Ok(table)
}

/// `path` under the directory of the module being tested.
fn module_path(path: &str) -> mlua::Result<PathBuf> {
    let relative = Path::new(path);
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(mlua::Error::runtime(format!(
            "{path:?} must be a path inside the module, such as \"tests/images/idle.png\""
        )));
    }
    let mut resolved = TARGET
        .with_borrow(|target| target.as_ref().map(|(_, dir, _)| dir.clone()))
        .ok_or_else(|| mlua::Error::runtime("no module under test"))?;
    if relative.file_name().is_none() {
        return Err(mlua::Error::runtime("expected an image filename"));
    }
    for part in relative.components() {
        resolved.push(part);
        match resolved.symlink_metadata() {
            Ok(meta) if meta.is_symlink() || (!meta.is_file() && !meta.is_dir()) => {
                return Err(mlua::Error::runtime("expected an ordinary module image path"));
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(mlua::Error::external(error));
            }
            _ => {}
        }
    }
    Ok(resolved)
}

fn validate_diff_ratio(ratio: f64) -> mlua::Result<()> {
    if !(0.0..=1.0).contains(&ratio) {
        return Err(mlua::Error::runtime("max_diff_ratio must be between 0 and 1"));
    }
    Ok(())
}

#[cfg(test)]
mod regression_tests {
    use super::*;

    #[test]
    fn visual_regression_limits_and_module_paths_are_enforced() {
        for ratio in [f64::NAN, f64::INFINITY, -0.01, 1.01] {
            assert!(validate_diff_ratio(ratio).is_err());
        }
        for ratio in [0.0, 0.5, 1.0] {
            validate_diff_ratio(ratio).unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let tests = dir.path().join("tests");
        std::fs::create_dir(&tests).unwrap();
        std::os::unix::fs::symlink(&tests, tests.join("loop")).unwrap();
        std::fs::write(tests.join("file.test.luau"), "").unwrap();
        let mut files = Vec::new();
        collect_test_files(&tests, &mut files);
        assert_eq!(files, vec![tests.join("file.test.luau")]);
        TARGET.set(Some((PathBuf::new(), dir.path().into(), "fixture".into())));
        assert!(module_path("tests/loop/file.png").is_err());
        assert!(module_path("tests/../file.png").is_err());
        assert_eq!(module_path("tests/new/file.png").unwrap(), tests.join("new/file.png"));
        TARGET.set(None);
    }
}

fn key_mods(mods: Option<Table>) -> mlua::Result<mesh_core_presentation::KeyMods> {
    let flag = |name: &str| -> mlua::Result<bool> {
        Ok(match &mods {
            Some(mods) => mods.get::<Option<bool>>(name)?.unwrap_or(false),
            None => false,
        })
    };
    Ok(mesh_core_presentation::KeyMods {
        ctrl: flag("ctrl")?,
        shift: flag("shift")?,
        alt: flag("alt")?,
    })
}

fn with_harness<R>(
    operation: impl FnOnce(&mut ComponentHarness) -> Result<R, HarnessError>,
) -> mlua::Result<R> {
    ACTIVE.with_borrow_mut(|active| match active {
        Some(harness) => operation(harness).map_err(runtime),
        None => Err(mlua::Error::runtime("mount the component first: h.mount()")),
    })
}

fn runtime(error: HarnessError) -> mlua::Error {
    mlua::Error::runtime(error.to_string())
}

/// The message of a Luau error without mlua's wrapping.
fn message(error: &mlua::Error) -> String {
    match error {
        mlua::Error::CallbackError { cause, .. } => message(cause),
        mlua::Error::RuntimeError(message) | mlua::Error::SyntaxError { message, .. } => message
            .split_once("\nstack traceback:")
            .map_or(message.as_str(), |(message, _)| message)
            .to_string(),
        other => other.to_string(),
    }
}
