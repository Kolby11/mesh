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

## Performance regression checks

The repository stores workload tolerances in
`config/performance-baseline.tsv`. Run:

```bash
nix develop -c ./tools/check-performance
```

The `Performance regression` GitHub Actions workflow runs this command for pull
requests, pushes to `main`, and manual dispatches.

## Coverage

No line, branch, or function coverage threshold is configured in the
repository. Verification is based on test behavior and explicit performance
workloads.
