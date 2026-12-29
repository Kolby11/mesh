# Testing

## Test framework

MESH uses Rust's built-in test harness across the Cargo workspace. Tests are
primarily colocated in crate `src/` trees, with additional integration and
performance scenarios under crate `tests/` directories.

Use the Nix development environment so native Wayland and font dependencies are
available.

## Running tests

Run the complete workspace:

```bash
nix develop -c cargo test --workspace
```

Cover optional features with this matrix. The CLI's Tracy and allocation
profilers use different global allocators and must be tested separately:

```bash
nix develop -c cargo test --workspace --exclude mesh-tools-cli --all-features
nix develop -c cargo test -p mesh-tools-cli --features allocation-profiling
nix develop -c cargo test -p mesh-tools-cli --features perf-tracy
```

Run one crate:

```bash
nix develop -c cargo test -p mesh-core-module
nix develop -c cargo test -p mesh-core-shell --lib
```

Run one named test:

```bash
nix develop -c cargo test -p mesh-core-shell test_name -- --exact
```

Run ignored release-mode performance tests explicitly:

```bash
nix develop -c cargo test --release --workspace -- --ignored --nocapture
```

## Writing tests

- Place focused unit tests in a local `tests` module or adjacent `tests.rs`.
- Put larger crate integration scenarios in the crate's `tests/` directory.
- Module authors test their own components with `mesh-shell test`; see
  [component tests](component-tests.md). Shipped modules can carry such tests
  too (`modules/frontend/volume-widget/tests/`), and
  `shipped_volume_widget_tests_pass` runs them in the shell suite.
- Component and shipped-module tests live under
  `crates/core/frontend/runtime/src/component/tests/`; their shared fixtures are
  in `component/testing.rs`. Fixtures use temporary storage roots.
- Shell orchestration, live presentation and replay tests stay in
  `crates/core/shell/src/shell/component_integration/` and consume the runtime's
  optional `test-support` fixture API. They do not access private host fields.
- For module contracts, test both accepted normalization and diagnostic failure
  paths.
- For renderer or interaction changes, include behavior assertions rather than
  relying only on snapshots or timing.
- A test that samples an animation or a script task across frames, or compares
  two surfaces that may be animating, holds the thread's clock with
  `mesh_core_scripting::clock::ManualClock` (enabled by `test-support`) and
  advances it per frame instead of sleeping. Frame times, transitions,
  keyframes, layout animations and `task.delay`/`task.every`/`task.sleep`
  deadlines all read that clock; `ManualClock::hold_at` also fixes the wall
  time that `task.every` alignment reads.

## Scrolling contract checks

The `Scrolling contract` workflow runs on pull requests, pushes to `main`, and
manual dispatches. It checks core defaults with an empty theme, repeated wheel
and touchpad input across all three scroll tags, horizontal and vertical axes,
three display scales, boundary reversal, padded launcher pixels and geometry,
momentum, popup progress while its parent is blocked, and clipped visual bounds.
The shell checks compile with `gpu` enabled and use headless raster fixtures;
the same workflow also checks asynchronous scene submission and completion
recovery with the deterministic presentation backend. The gate covers successful
commits, failed-frame repaint requests and completion draining without a GPU or
compositor. Hardware GPU workload coverage remains in the performance workflow.

Run the generic handler-free input matrix locally:

```bash
nix develop -c cargo test -p mesh-core-frontend-runtime --features gpu --lib scroll_contract
```

## Headless sessions for visual and UX checks

`tools/headless-shell` runs the release shell in a private headless sway
session, so profiles can be screenshotted and clicked through without touching
the desktop the developer is using:

```bash
export MESH_HEADLESS_NAME=demo          # several sessions can run side by side
./tools/headless-shell up glass         # sway + MESH at 1920x1080 (args: profile WxH scale)
./tools/headless-shell click 1880 37    # pointer and keyboard: move, scroll, type, key
./tools/headless-shell click-text "Do not disturb"   # a control by its accessible name
./tools/headless-shell shot out.png
./tools/headless-shell profile zenith   # switch the test shell's profile
./tools/headless-shell down
```

Each session copies `config/` into `target/headless/<name>/config` and has its
own runtime directory, IPC socket, settings file and D-Bus session and system
buses. Host tools that would change the machine (power and session actions,
backlight, radios, volume, app launches, screen recording) are replaced by
`tools/headless-guard`, which lets read-only calls through and records the rest
in the session's `logs/blocked.log`. Hyprland-only services are unavailable.
`tools/headless-input-anchor.py` keeps one virtual pointer on the seat so
`wlrctl` clicks are not lost while the client re-binds its pointer.

`click-text` finds a control in the semantic tree and sends it `element.click`
over the session's own automation socket ([11 §4.1](../spec/11-automation-ipc.md#41-element-actions)),
granting its client `headless-shell` on first use. The name must match exactly
and name one clickable control; `--contains`, `--role`, `--surface` and `--nth`
narrow it, `--wait` waits for it to appear and `--list` only prints the
matches. It runs the handler a press runs, toggles a native choice and opens a
trigger's popover, but it moves no pointer: hover and pressed styles,
`onpointerdown` handlers, focus on press and hit testing (a control covered by
another surface is still activated) need `click <x> <y>`. Output-space
coordinates of a named control are not available, because the shell does not
know where the compositor placed its layer surfaces and popups.
`tools/test-headless-click-text.py` covers the matching rules.

`MESH_GPU_INJECT_FAULT=stall:40:3000 ./tools/headless-shell up glass` stalls
the scene worker once; `./tools/headless-shell run mesh-shell debug render-path`
(with the session's binary first on `PATH`, or `headless-shell ipc
shell:render_path`) then shows the GPU path suspended and, after the next
paint past the backoff, active again with the fault recorded.

`up` returns once the shell is idle (its own CPU time settles, so a loaded
host only makes it slower), and `wait-idle` waits the same way after any
action. It fails when the session has no running shell. `restart` keeps the
compositor; after `down` it starts one again at the last output size and scale.
`tools/test-headless-shell.py` covers how the tool recognizes its own shell.
`status` reports whether the session is running and whether its
sandbox and binary are current:

- **Sandbox freshness.** The copy records a fingerprint of `config/` and every
  module manifest. When the checkout changed since (a merge added a capability
  or grant), `up` and `restart` re-copy it and say so, which resets the
  session's settings. `MESH_HEADLESS_KEEP_SANDBOX=1` keeps the old copy and
  prints a warning instead; graph or capability-grant errors from a stale copy
  are not real blockers.
- **Binary freshness.** `up` warns when the shell binary is older than the
  last commit, or an uncommitted edit, touching `crates/`, `Cargo.toml` or
  `Cargo.lock`; `MESH_HEADLESS_STRICT=1` makes that an error. Point
  `MESH_HEADLESS_BINARY` at a fresh build. It compares timestamps, so a
  binary built just before the commit of the same sources is also flagged.
- **Nix lookups.** The dev shell's `LD_LIBRARY_PATH` (`nix develop`), any
  missing tools from nixpkgs and the xkb keymap are resolved once and shared
  by all sessions and worktrees in `~/.cache/mesh-headless`, keyed by
  `flake.lock` and `flake.nix`. A lock makes concurrent sessions wait for one
  lookup, and each nix call times out after `MESH_HEADLESS_NIX_TIMEOUT`
  seconds (300) with the command to run by hand. `MESH_HEADLESS_LDPATH` skips
  the lookup.

On slow hosts raise `MESH_HEADLESS_START_TIMEOUT` (120 s),
`MESH_HEADLESS_IDLE_TIMEOUT` (90 s) or `MESH_HEADLESS_SWITCH_TIMEOUT` (180 s).

### Profile gallery

`gallery` is the quick regression sweep for UX work. It switches one session
through the given profiles (or `all`), waits for idle after each switch,
and saves a screenshot, the shell log written during that profile and its
warning and error lines:

```bash
MESH_HEADLESS_NAME=sweep ./tools/headless-shell gallery all
MESH_HEADLESS_NAME=sweep ./tools/headless-shell gallery -o /tmp/sweep glass zenith
```

It starts the session when none is running (with the first profile, at
`MESH_HEADLESS_SIZE`/`MESH_HEADLESS_SCALE`) and stops it afterwards; a running
session is reused and left running. The summary (`summary.tsv` in the output
directory, default `target/headless/<name>/gallery-<time>/`) lists each
profile's switch outcome (`ok`, `started`, `rejected` with the shell's reason,
`timeout`, `crashed`, `busy` when it never settled), seconds, error and
warning counts, RSS and the first error. A crash restarts the shell with the
next profile. A rejected switch leaves the previous profile on screen, so its
screenshot shows that profile.

The session copies your own `shell.layout.dock_side`, so layouts with a side
dock normally appear only on the side you chose. `--dock-side left`, `right` or
`layout` (as designed) overrides it for the sweep, and `--dock-side both` saves
`<profile>-left.png` and `<profile>-right.png` for layouts whose dock sits on a
side edge and one screenshot for the rest:

```bash
MESH_HEADLESS_NAME=sweep ./tools/headless-shell gallery --dock-side both all
```

In a session started with `up`, `headless-shell dock-side left` moves the active
profile's dock and `dock-side restore` puts the copied choice back. Only the
session's copy of `config/` changes. `tools/test-headless-dock-side.py` covers
the override without starting a session.

`mesh-shell lock` answers with the lock outcome, so `headless-shell ipc
shell:lock` reports `locked` or the refusal reason rather than `ok`.

## Performance regression checks

The repository stores workload tolerances in
`config/performance-baseline.tsv`. Run:

```bash
nix develop -c ./tools/check-performance
```

It builds every test binary once, in one release build, and runs all gates from
them. A failed gate, or a package that does not build, is reported at the end
and does not stop the others. The run refuses to start with less than 6 GB free
where the target directory lives; `MESH_PERF_MIN_FREE_GB` changes that limit,
for example when most of the build is already there.
`tools/test-performance-gates.py` checks this behaviour with a stand-in for
cargo.

The `Performance regression` GitHub Actions workflow runs this command for pull
requests, pushes to `main`, and manual dispatches.

## Coverage

No line, branch, or function coverage threshold is configured in the
repository. Verification is based on test behavior and explicit performance
workloads.
