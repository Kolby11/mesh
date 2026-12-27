use super::super::*;
use mesh_core_capability::CapabilitySet;
use mesh_core_elements::VariableStore;
use std::time::{Duration, Instant};

fn context(source: &str) -> ScriptContext {
    let mut ctx = ScriptContext::new("@mesh/test", CapabilitySet::default()).unwrap();
    ctx.load_script(source).unwrap();
    ctx
}

fn later(ms: u64) -> Instant {
    Instant::now() + Duration::from_millis(ms)
}

#[cfg(feature = "manual-clock")]
#[test]
fn task_now_tracks_fractional_wall_seconds_across_a_second_boundary() {
    let clock =
        crate::clock::ManualClock::hold_at(std::time::UNIX_EPOCH + Duration::from_millis(10_875));
    let mut ctx = context(
        r#"
sample = task.now()
function read_clock()
    delta = task.now() - sample
    whole = os.time()
end
"#,
    );
    clock.advance(Duration::from_millis(250));
    ctx.call_handler("read_clock", &[]).unwrap();
    assert_eq!(ctx.state.get("sample"), Some(serde_json::json!(10.875)));
    assert_eq!(ctx.state.get("delta"), Some(serde_json::json!(0.25)));
    assert_eq!(ctx.state.get("whole").unwrap().as_f64(), Some(11.0));
}

#[test]
fn delay_runs_its_callback_once_the_deadline_passes() {
    let mut ctx = context(
        r#"
fired = 0
function schedule()
    task.delay(50, function()
        fired += 1
    end)
end
"#,
    );
    ctx.call_handler("schedule", &[]).unwrap();
    assert_eq!(ctx.pending_task_count(), 1);
    let deadline = ctx.next_task_deadline().expect("pending deadline");

    assert!(ctx.run_due_tasks(Instant::now()).is_empty());
    assert_eq!(ctx.state.get("fired"), Some(serde_json::json!(0)));

    assert!(ctx.run_due_tasks(deadline).is_empty());
    assert_eq!(ctx.state.get("fired"), Some(serde_json::json!(1)));
    assert_eq!(ctx.pending_task_count(), 0);
    assert_eq!(ctx.next_task_deadline(), None);
}

#[test]
fn cancel_is_local_and_publishes_nothing() {
    let mut ctx = context(
        r#"
fired = false
local pending
function schedule()
    pending = task.delay(10, function()
        fired = true
    end)
end
function cancel()
    cancelled = pending:cancel()
    cancelled_again = task.cancel(pending)
end
"#,
    );
    ctx.call_handler("schedule", &[]).unwrap();
    ctx.call_handler("cancel", &[]).unwrap();
    assert!(ctx.drain_published_events().is_empty());
    assert_eq!(ctx.state.get("cancelled"), Some(serde_json::json!(true)));
    assert_eq!(
        ctx.state.get("cancelled_again"),
        Some(serde_json::json!(false))
    );
    assert_eq!(ctx.next_task_deadline(), None);
    assert!(ctx.run_due_tasks(later(1_000)).is_empty());
    assert_eq!(ctx.state.get("fired"), Some(serde_json::json!(false)));
}

#[test]
fn due_tasks_run_in_deadline_order() {
    let mut ctx = context(
        r#"
order = ""
function schedule()
    task.delay(30, function() order ..= "c" end)
    task.delay(10, function() order ..= "a" end)
    task.delay(20, function() order ..= "b" end)
end
"#,
    );
    ctx.call_handler("schedule", &[]).unwrap();
    assert!(ctx.run_due_tasks(later(1_000)).is_empty());
    assert_eq!(ctx.state.get("order"), Some(serde_json::json!("abc")));
}

#[test]
fn spawn_and_sleep_resume_a_coroutine_at_its_deadline() {
    let mut ctx = context(
        r#"
step = 0
function start()
    task.spawn(function(first)
        step = first
        task.sleep(25)
        step = 2
        task.sleep(25)
        step = 3
    end, 1)
end
"#,
    );
    ctx.call_handler("start", &[]).unwrap();
    assert_eq!(ctx.state.get("step"), Some(serde_json::json!(1)));
    assert_eq!(ctx.pending_task_count(), 1);

    let first = ctx.next_task_deadline().unwrap();
    assert!(ctx.run_due_tasks(first).is_empty());
    assert_eq!(ctx.state.get("step"), Some(serde_json::json!(2)));
    // A resumption that sleeps again is queued for later, not re-run now.
    assert_eq!(ctx.pending_task_count(), 1);

    let second = ctx.next_task_deadline().unwrap();
    assert!(second > first);
    assert!(ctx.run_due_tasks(second).is_empty());
    assert_eq!(ctx.state.get("step"), Some(serde_json::json!(3)));
    assert_eq!(ctx.pending_task_count(), 0);
}

#[test]
fn a_spawned_task_can_be_cancelled_while_it_sleeps() {
    let mut ctx = context(
        r#"
finished = false
local handle
function start()
    handle = task.spawn(function()
        task.sleep(10)
        finished = true
    end)
end
function stop()
    handle:cancel()
end
"#,
    );
    ctx.call_handler("start", &[]).unwrap();
    ctx.call_handler("stop", &[]).unwrap();
    assert!(ctx.run_due_tasks(later(1_000)).is_empty());
    assert_eq!(ctx.state.get("finished"), Some(serde_json::json!(false)));
}

#[test]
fn sleep_outside_a_task_and_bad_delays_raise_at_the_call() {
    let mut ctx = context(
        r#"
function sleep_in_handler()
    task.sleep(10)
end
function negative()
    task.delay(-1, function() end)
end
function not_a_number()
    task.delay("soon", function() end)
end
function infinite()
    task.delay(math.huge, function() end)
end
function stray_yield()
    task.spawn(function()
        coroutine.yield("not a sleep")
    end)
end
"#,
    );
    for handler in [
        "sleep_in_handler",
        "negative",
        "not_a_number",
        "infinite",
        "stray_yield",
    ] {
        assert!(
            ctx.call_handler(handler, &[]).is_err(),
            "{handler} should raise"
        );
    }
    assert_eq!(ctx.pending_task_count(), 0);
}

#[test]
fn a_failing_task_is_reported_and_the_rest_still_run() {
    let mut ctx = context(
        r#"
ran = false
function schedule()
    task.delay(1, function() error("boom") end)
    task.delay(2, function() ran = true end)
end
"#,
    );
    ctx.call_handler("schedule", &[]).unwrap();
    let errors = ctx.run_due_tasks(later(1_000));
    assert_eq!(errors.len(), 1);
    assert!(errors[0].to_string().contains("boom"), "{}", errors[0]);
    assert_eq!(ctx.state.get("ran"), Some(serde_json::json!(true)));
}

#[test]
fn pending_tasks_are_bounded() {
    let mut ctx = context(
        r#"
function flood()
    for _ = 1, 10000 do
        task.delay(1000, function() end)
    end
end
"#,
    );
    let error = ctx.call_handler("flood", &[]).unwrap_err();
    assert!(
        error.to_string().contains("too many pending tasks"),
        "{error}"
    );
}

#[test]
fn every_repeats_after_a_failing_run() {
    let mut ctx = context(
        r#"
count = 0
function start()
    task.every(100, function()
        count += 1
        if count == 1 then error("first run fails") end
    end)
end
"#,
    );
    ctx.call_handler("start", &[]).unwrap();
    let first = ctx.next_task_deadline().expect("every is queued");

    let errors = ctx.run_due_tasks(first);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].to_string().contains("first run fails"), "{}", errors[0]);
    assert_eq!(ctx.state.get("count"), Some(serde_json::json!(1)));

    let second = ctx.next_task_deadline().expect("a failed run keeps the schedule");
    assert_eq!(second, first + Duration::from_millis(100));
    assert!(ctx.run_due_tasks(second).is_empty());
    assert_eq!(ctx.state.get("count"), Some(serde_json::json!(2)));
    assert_eq!(ctx.pending_task_count(), 1);
}

#[test]
fn every_skips_missed_beats_instead_of_bursting() {
    let mut ctx = context(
        r#"
count = 0
function start()
    task.every(100, function() count += 1 end)
end
"#,
    );
    ctx.call_handler("start", &[]).unwrap();
    let first = ctx.next_task_deadline().unwrap();
    let late = first + Duration::from_millis(1_000);
    assert!(ctx.run_due_tasks(late).is_empty());
    assert_eq!(ctx.state.get("count"), Some(serde_json::json!(1)));
    assert_eq!(
        ctx.next_task_deadline(),
        Some(late + Duration::from_millis(100))
    );
}

#[test]
fn every_stops_when_cancelled_from_inside_or_outside() {
    let mut ctx = context(
        r#"
inner = 0
outer = 0
local outer_handle
function start()
    local inner_handle
    inner_handle = task.every(50, function()
        inner += 1
        if inner == 2 then inner_handle:cancel() end
    end)
    outer_handle = task.every(50, function() outer += 1 end)
end
function stop()
    stopped = task.cancel(outer_handle)
end
"#,
    );
    ctx.call_handler("start", &[]).unwrap();
    let base = ctx.next_task_deadline().unwrap();
    for beat in 0..3 {
        let now = base + Duration::from_millis(50 * beat + 5);
        assert!(ctx.run_due_tasks(now).is_empty());
    }
    assert_eq!(ctx.state.get("inner"), Some(serde_json::json!(2)));
    assert_eq!(ctx.state.get("outer"), Some(serde_json::json!(3)));
    assert_eq!(ctx.pending_task_count(), 1);

    ctx.call_handler("stop", &[]).unwrap();
    assert_eq!(ctx.state.get("stopped"), Some(serde_json::json!(true)));
    assert_eq!(ctx.pending_task_count(), 0);
    assert_eq!(ctx.next_task_deadline(), None);
}

#[test]
fn every_counts_once_against_the_task_limit() {
    let mut ctx = context(
        r#"
function start()
    task.every(20, function() end)
end
function fill()
    for _ = 1, 255 do
        task.delay(60000, function() end)
    end
end
function one_more()
    task.every(20, function() end)
end
"#,
    );
    ctx.call_handler("start", &[]).unwrap();
    for _ in 0..3 {
        let due = ctx.next_task_deadline().unwrap();
        assert!(ctx.run_due_tasks(due).is_empty());
        assert_eq!(ctx.pending_task_count(), 1);
    }
    ctx.call_handler("fill", &[]).unwrap();
    assert_eq!(ctx.pending_task_count(), 256);
    let error = ctx.call_handler("one_more", &[]).unwrap_err();
    assert!(error.to_string().contains("too many pending tasks"), "{error}");
}

#[test]
fn every_rejects_short_intervals_and_unknown_alignments() {
    let mut ctx = context(
        r#"
function too_fast()
    task.every(10, function() end)
end
function bad_align()
    task.every(1000, function() end, { align = "hour" })
end
function fastest()
    task.every(16, function() end)
end
"#,
    );
    let error = ctx.call_handler("too_fast", &[]).unwrap_err();
    assert!(error.to_string().contains("at least 16 ms"), "{error}");
    let error = ctx.call_handler("bad_align", &[]).unwrap_err();
    assert!(error.to_string().contains("align"), "{error}");
    assert_eq!(ctx.pending_task_count(), 0);
    ctx.call_handler("fastest", &[]).unwrap();
    assert_eq!(ctx.pending_task_count(), 1);
}

#[cfg(feature = "manual-clock")]
#[test]
fn aligned_every_wakes_on_wall_clock_boundaries() {
    use crate::clock::{ManualClock, now};
    // 58.250 s into a minute.
    let wall = std::time::UNIX_EPOCH + Duration::from_millis(60_000 * 20_000_000 + 58_250);
    let clock = ManualClock::hold_at(wall);
    let start = now();
    let mut ctx = context(
        r#"
seconds = 0
minutes = 0
function start()
    task.every(1000, function() seconds += 1 end, { align = "second" })
    task.every(60000, function() minutes += 1 end, { align = "minute" })
end
"#,
    );
    ctx.call_handler("start", &[]).unwrap();
    assert_eq!(
        ctx.next_task_deadline(),
        Some(start + Duration::from_millis(750))
    );

    clock.advance(Duration::from_millis(750));
    assert!(ctx.run_due_tasks(now()).is_empty());
    assert_eq!(ctx.state.get("seconds"), Some(serde_json::json!(1)));
    assert_eq!(ctx.state.get("minutes"), Some(serde_json::json!(0)));
    assert_eq!(
        ctx.next_task_deadline(),
        Some(start + Duration::from_millis(1_750))
    );

    // A run that starts late still lands the next one on the boundary.
    clock.advance(Duration::from_millis(1_030));
    assert!(ctx.run_due_tasks(now()).is_empty());
    assert_eq!(ctx.state.get("seconds"), Some(serde_json::json!(2)));
    assert_eq!(ctx.state.get("minutes"), Some(serde_json::json!(1)));
    assert_eq!(
        ctx.next_task_deadline(),
        Some(start + Duration::from_millis(2_750))
    );

    // Falling a whole interval behind resumes on the next boundary.
    clock.advance(Duration::from_millis(5_500));
    assert!(ctx.run_due_tasks(now()).is_empty());
    assert_eq!(ctx.state.get("seconds"), Some(serde_json::json!(3)));
    assert_eq!(
        ctx.next_task_deadline(),
        Some(start + Duration::from_millis(7_750))
    );
}

#[test]
fn tasks_are_dropped_with_the_context() {
    let mut ctx = context(
        r#"
function schedule()
    task.delay(10, function() end)
end
"#,
    );
    ctx.call_handler("schedule", &[]).unwrap();
    assert_eq!(ctx.pending_task_count(), 1);
    ctx.uninit();
    assert_eq!(ctx.pending_task_count(), 0);
    assert_eq!(ctx.next_task_deadline(), None);
}

#[test]
fn removed_scheduler_channels_name_their_replacement() {
    let mut ctx = context(
        r#"
function old()
    mesh.events.publish("shell.schedule-handler", { key = "k", handler = "h", delay_ms = 10 })
end
"#,
    );
    let error = ctx.call_handler("old", &[]).unwrap_err();
    assert!(error.to_string().contains("task.delay"), "{error}");
}

fn audio_context(source: &str) -> ScriptContext {
    let caps = CapabilitySet::from_ids(["service.audio.read", "service.audio.control"]);
    let mut ctx = ScriptContext::new("@mesh/test", caps).unwrap();
    ctx.set_interface_catalog(super::common::audio_catalog());
    ctx.load_script(source).unwrap();
    ctx
}

fn published_call_id(ctx: &mut ScriptContext) -> u64 {
    ctx.drain_published_events()
        .iter()
        .find_map(|event| event.call_id)
        .expect("service call should publish a call id")
}

#[test]
fn await_suspends_a_task_until_its_service_call_completes() {
    let mut ctx = audio_context(
        r#"
local audio = require("mesh.audio@>=1.0")
step = "idle"
result_percent = -1
function start()
    task.spawn(function()
        step = "calling"
        local done = audio:set_volume("default", 40):await()
        step = done.status
        result_percent = done.result.percent
    end)
end
"#,
    );
    ctx.call_handler("start", &[]).unwrap();
    let call_id = published_call_id(&mut ctx);
    assert_eq!(ctx.state.get("step"), Some(serde_json::json!("calling")));
    assert_eq!(ctx.pending_task_count(), 1);
    assert_eq!(
        ctx.next_task_deadline(),
        None,
        "an awaiting task has no deadline"
    );

    assert!(ctx.complete_service_call(
        call_id,
        "ok",
        serde_json::json!({ "ok": true, "percent": 40 })
    ));
    let due = ctx
        .next_task_deadline()
        .expect("completion makes the task due");
    assert!(ctx.run_due_tasks(due).is_empty());
    assert_eq!(ctx.state.get("step"), Some(serde_json::json!("ok")));
    assert_eq!(ctx.state.get("result_percent"), Some(serde_json::json!(40)));
    assert_eq!(ctx.pending_task_count(), 0);
}

#[test]
fn await_outside_a_task_returns_the_snapshot_without_blocking() {
    let mut ctx = audio_context(
        r#"
local audio = require("mesh.audio@>=1.0")
function call()
    local snapshot = audio:set_volume("default", 40).await()
    done = snapshot.done
end
"#,
    );
    ctx.call_handler("call", &[]).unwrap();
    assert_eq!(ctx.state.get("done"), Some(serde_json::json!(false)));
    assert_eq!(ctx.pending_task_count(), 0);
}

#[test]
fn cancelling_an_awaiting_task_drops_it() {
    let mut ctx = audio_context(
        r#"
local audio = require("mesh.audio@>=1.0")
resumed = false
local handle
function start()
    handle = task.spawn(function()
        audio:set_volume("default", 40):await()
        resumed = true
    end)
end
function stop()
    cancelled = handle:cancel()
end
"#,
    );
    ctx.call_handler("start", &[]).unwrap();
    let call_id = published_call_id(&mut ctx);
    ctx.call_handler("stop", &[]).unwrap();
    assert_eq!(ctx.state.get("cancelled"), Some(serde_json::json!(true)));
    assert_eq!(ctx.pending_task_count(), 0);

    ctx.complete_service_call(call_id, "ok", serde_json::json!({ "ok": true }));
    assert_eq!(ctx.next_task_deadline(), None);
    assert_eq!(ctx.state.get("resumed"), Some(serde_json::json!(false)));
}

#[test]
fn dispatch_defers_zero_delay_resumes_and_preserves_sibling_cancellation() {
    let mut ctx = context(
        r#"
steps = 0
function start()
    local sibling
    task.delay(0, function()
        sibling:cancel()
        for i = 1, 3 do
            steps += 1
            task.sleep(0)
        end
    end)
    sibling = task.delay(0, function() error("cancelled sibling ran") end)
end
"#,
    );
    ctx.call_handler("start", &[]).unwrap();
    let now = later(1_000);
    for expected in [1, 2, 3, 3] {
        assert!(ctx.run_due_tasks(now).is_empty());
        assert_eq!(ctx.state.get("steps"), Some(serde_json::json!(expected)));
    }
    assert_eq!(ctx.pending_task_count(), 0);
}

#[test]
fn cancelling_uses_the_handle_instead_of_a_script_supplied_id() {
    let mut ctx = context(
        r#"
function start()
    local a = task.delay(0, function() error("cancelled task ran") end)
    local b = task.delay(0, function() fired = true end)
    assert(not task.cancel({id = b.id}))
    a.id = b.id
    assert(task.cancel(a))
    assert(a:cancelled() and not a:pending())
    assert(b:pending() and not b:cancelled())
end
"#,
    );
    ctx.call_handler("start", &[]).unwrap();
    assert!(ctx.run_due_tasks(later(1_000)).is_empty());
    assert_eq!(ctx.state.get("fired"), Some(serde_json::json!(true)));
}

#[test]
fn job_polls_progress_result_failure_and_cancellation() {
    let mut ctx = context(
        r#"
local job, cancelled, failed
function start()
    job = task.job(function(report, a, b, c)
        report(0.5, "reading")
        task.sleep(0)
        assert(b == nil)
        return a + c
    end, 2, nil, 3)
    assert(job:poll().status == "queued" and not job:poll().done)
    cancelled = task.job(function(report)
        report(0.25)
        task.sleep(0)
        error("cancelled job resumed")
    end)
    failed = task.job(function(report) report(0/0) end)
end
function cancel()
    local s = job:poll()
    assert(s.status == "running" and s.progress == 0.5 and s.message == "reading")
    assert(task.cancel(cancelled))
    assert(cancelled:poll().status == "cancelled" and cancelled:poll().done)
    assert(failed:poll().status == "failed" and failed:poll().error ~= nil)
end
function check()
    local s = job:poll()
    assert(s.done and s.status == "completed" and s.progress == 1 and s.result == 5)
    assert(not job:cancel())
end
"#,
    );
    ctx.call_handler("start", &[]).unwrap();
    let errors = ctx.run_due_tasks(later(1_000));
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].to_string().contains("job progress"), "{errors:?}");
    ctx.call_handler("cancel", &[]).unwrap();
    assert!(ctx.run_due_tasks(later(1_000)).is_empty());
    ctx.call_handler("check", &[]).unwrap();
    assert_eq!(ctx.pending_task_count(), 0);
}

#[test]
fn yielding_cannot_exceed_the_queue_limit_after_scheduling_other_tasks() {
    let mut ctx = context(
        r#"
function start()
    task.delay(0, function()
        for _ = 1, 256 do task.delay(60000, function() end) end
        task.sleep(0)
    end)
end
"#,
    );
    ctx.call_handler("start", &[]).unwrap();
    let errors = ctx.run_due_tasks(later(1_000));
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].to_string().contains("too many pending tasks"));
    assert_eq!(ctx.pending_task_count(), 256);
}
