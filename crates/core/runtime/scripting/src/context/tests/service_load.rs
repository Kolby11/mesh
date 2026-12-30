//! Load on one service proxy: acquisition, method dispatch, state reads and
//! the bound on calls nobody drains.

use super::super::*;
use mesh_core_capability::CapabilitySet;
use mesh_core_service::{InterfaceCatalog, InterfaceProvider, parse_interface_contract};
use serde_json::json;

const STATE_FIELDS: usize = 50;
const OPERATIONS_PER_HANDLER: usize = 32;

/// A contract the size of the larger shipped ones: 16 methods, a named row
/// type, and enough integer state fields for the widest read workload.
fn load_catalog() -> InterfaceCatalog {
    let floats = |count: usize| {
        (0..count)
            .map(|index| format!("a{index}: float"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut state = serde_json::Map::new();
    for index in 0..STATE_FIELDS {
        state.insert(format!("f{index}"), json!("int"));
    }
    state.insert("rows".into(), json!("Row[]"));
    let mut methods = serde_json::Map::new();
    for count in [1, 8, 32] {
        methods.insert(
            format!("call{count}"),
            json!(format!("({}) -> Result", floats(count))),
        );
    }
    methods.insert("nested".into(), json!("(row: Row, rows: Row[]) -> Result"));
    for index in 0..12 {
        methods.insert(format!("other{index}"), json!("()"));
    }
    let contract = parse_interface_contract(
        "mesh.load",
        "1.0",
        &json!({
            "state": state,
            "methods": methods,
            "events": { "Changed": { "id": "int" } },
            "types": {
                "Row": {
                    "id": "int", "name": "string", "volume": "float",
                    "muted": "boolean", "port": "string?", "tags": "string[]"
                }
            }
        }),
    )
    .unwrap();
    let mut catalog = InterfaceCatalog::default();
    catalog.register_contract(contract);
    catalog.register_provider(InterfaceProvider {
        interface: "mesh.load".into(),
        version: Some("1.0".into()),
        base_module: None,
        provider_module: "@test/load-provider".into(),
        backend_name: "Load".into(),
        priority: 100,
    });
    catalog
}

fn load_state(revision: usize) -> serde_json::Value {
    let mut state = serde_json::Map::new();
    for index in 0..STATE_FIELDS {
        state.insert(format!("f{index}"), json!(index + revision));
    }
    let rows = (0..32)
        .map(|id| {
            json!({
                "id": id, "name": format!("row-{id}"), "volume": 0.5,
                "muted": false, "port": null, "tags": ["input", "output"]
            })
        })
        .collect::<Vec<_>>();
    state.insert("rows".into(), json!(rows));
    serde_json::Value::Object(state)
}

fn load_context() -> ScriptContext {
    let caps = CapabilitySet::from_ids(["service.load.read", "service.load.control"]);
    let mut ctx = ScriptContext::new("@test/load", caps).unwrap();
    ctx.set_interface_catalog(load_catalog());
    let numbers = |count: usize| {
        (1..=count)
            .map(|value| value.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    // Each read gets its own block, so the widest workload stays under
    // Luau's limit of 200 locals in a function.
    let reads = |count: usize| {
        (0..count)
            .map(|index| format!("do local value = load.f{index} end"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    ctx.load_script(&format!(
        r#"
local load = require("mesh.load@>=1.0")
local row = {{ id = 1, name = "sink", volume = 0.5, muted = false, tags = {{ "a", "b" }} }}
local rows = {{}}
for index = 1, 8 do rows[index] = row end
local N = {OPERATIONS_PER_HANDLER}

function idle() for _ = 1, N do end end
function acquire() for _ = 1, N do local proxy = require("mesh.load@>=1.0") end end
function call1() for index = 1, N do load.call1(index) end end
function call8() for _ = 1, N do load.call8({eight}) end end
function call32() for _ = 1, N do load.call32({thirty_two}) end end
function nested() for _ = 1, N do load.nested(row, rows) end end
function read1() for _ = 1, N do {read1} end end
function read10() for _ = 1, N do {read10} end end
function read50() for _ = 1, N do {read50} end end
function read_rows() for _ = 1, N do local value = load.rows end end
function one() load.call1(1) end
"#,
        eight = numbers(8),
        thirty_two = numbers(32),
        read1 = reads(1),
        read10 = reads(10),
        read50 = reads(50),
    ))
    .unwrap();
    ctx.apply_service_payload("load", &load_state(0));
    ctx
}

#[test]
fn undrained_service_calls_stop_at_the_queue_budget_and_resume_after_a_drain() {
    let mut ctx = load_context();
    let budget = mesh_core_runtime::SandboxConfig::default().queue_budget as usize;

    let mut refused = None;
    for _ in 0..=budget / OPERATIONS_PER_HANDLER {
        if let Err(error) = ctx.call_handler("call1", &[]) {
            refused = Some(error);
            break;
        }
    }
    assert!(
        matches!(
            refused,
            Some(ScriptError::ResourceLimit(crate::policy::ResourceLimit {
                kind: crate::policy::ResourceKind::Queue,
                ..
            }))
        ),
        "{refused:?}"
    );
    assert_eq!(ctx.drain_published_events().len(), budget);
    assert_eq!(ctx.retained_service_call_results(), 0);

    ctx.call_handler("one", &[]).unwrap();
    assert_eq!(ctx.drain_published_events().len(), 1);
}

fn thread_cpu_ns() -> u64 {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `now` is a valid, writable timespec for the duration of the call.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut now) };
    now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64
}

/// Per-operation thread CPU of `handler`, as (minimum, median) over the runs,
/// with a new state published before each handler call when `publish` is set.
fn handler_cost(ctx: &mut ScriptContext, handler: &str, publish: bool) -> (f64, f64) {
    const HANDLER_CALLS: usize = 200;
    const RUNS: usize = 7;
    let mut runs = (0..RUNS)
        .map(|run| {
            let started = thread_cpu_ns();
            for call in 0..HANDLER_CALLS {
                if publish {
                    ctx.apply_service_payload("load", &load_state(run * HANDLER_CALLS + call + 1));
                }
                ctx.call_handler(handler, &[]).unwrap();
                std::hint::black_box(ctx.drain_published_events());
            }
            (thread_cpu_ns() - started) as f64 / (HANDLER_CALLS * OPERATIONS_PER_HANDLER) as f64
        })
        .collect::<Vec<_>>();
    runs.sort_by(f64::total_cmp);
    (runs[0], runs[RUNS / 2])
}

// mbench cargo test -p mesh-core-scripting --release --lib -- service_proxy_load_profile --ignored --nocapture
#[test]
#[ignore = "release-only service proxy acquisition, dispatch and read workload"]
fn service_proxy_load_profile() {
    assert!(!cfg!(debug_assertions), "run with --release");
    let mut ctx = load_context();

    let (idle, idle_median) = handler_cost(&mut ctx, "idle", false);
    eprintln!("service proxy load: idle loop min={idle:.0}ns median={idle_median:.0}ns per iteration");
    for handler in [
        "acquire", "call1", "call8", "call32", "nested", "read1", "read10", "read50", "read_rows",
    ] {
        let (minimum, median) = handler_cost(&mut ctx, handler, false);
        eprintln!(
            "service proxy load: {handler} min={:.0}ns median={:.0}ns per operation",
            minimum - idle,
            median - idle_median
        );
    }
    let (published_idle, published_idle_median) = handler_cost(&mut ctx, "idle", true);
    for handler in ["read10", "read50"] {
        let (minimum, median) = handler_cost(&mut ctx, handler, true);
        eprintln!(
            "service proxy load: {handler} after a publication min={:.0}ns median={:.0}ns per operation",
            minimum - published_idle,
            median - published_idle_median
        );
    }

    // Delivery asks this once per publication for every receiving context.
    let mut checks = (0..7)
        .map(|_| {
            let started = thread_cpu_ns();
            for _ in 0..100_000 {
                assert!(std::hint::black_box(ctx.can_read_service_interface("load")));
            }
            (thread_cpu_ns() - started) as f64 / 100_000.0
        })
        .collect::<Vec<_>>();
    checks.sort_by(f64::total_cmp);
    eprintln!(
        "service proxy load: read authorization min={:.0}ns median={:.0}ns per check",
        checks[0], checks[3]
    );
}
