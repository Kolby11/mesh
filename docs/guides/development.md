# Development

## Local setup

```bash
git clone git@github.com:Kolby11/mesh.git
cd mesh
nix develop
cargo check --workspace
```

The Nix shell provides Rust, `rustfmt`, Clippy, native Wayland/font/PipeWire
libraries, Clang/libclang for PipeWire bindings, `dbus-daemon` for isolated
subscription tests, and Linux profiling tools. GPU capture uses explicit
DRM timelines when built with PipeWire 1.6 or newer and supported by the
device. Implicit synchronization and shared memory remain available.

## Build and run commands

| Command | Purpose |
| --- | --- |
| `cargo check --workspace` | Type-check the complete Cargo workspace |
| `cargo build --workspace` | Build all workspace crates |
| `cargo run --release -p mesh-tools-cli --bin mesh-shell -- start` | Run the optimized development shell |
| `cargo run -p mesh-tools-cli --bin mesh-shell -- start` | Run the debug shell for debugging |
| `cargo run -p mesh-tools-cli --bin mesh-shell -- help` | Show current CLI commands |
| `cargo run -p mesh-tools-mcp --bin mesh-mcp -- --help` | Run the [MCP server](mcp.md) over stdio |
| `cargo run -p mesh-tools-lsp --bin mesh-tools-lsp` | Run the language server over stdio |
| `cargo fmt --all --check` | Check Rust formatting |
| `cargo clippy --workspace --all-targets` | Run Clippy across workspace targets |
| `cargo test --workspace` | Run the workspace test suite |
| `cargo test -p mesh-core-shell --lib --features gpu private_pipewire_stream_publishes_pixels -- --ignored` | Check frame delivery and shutdown on a private PipeWire server with `pw-link` and SPA `videotestsrc` |
| `MESH_REQUIRE_GPU=1 cargo test -p mesh-core-render --features renderer-gpu --lib -- gpu::capture gpu::dmabuf_import gpu::sync_timeline` | Test GPU capture and DRM fences on a render node without accessing desktop windows |
| `./tools/check-performance` | Compare configured performance workloads with stored tolerances |
| `./tools/module-index` | Regenerate the module index in `docs/modules/README.md` after a manifest changes; `--check` fails when it is stale |
| `python3 tools/test-module-index.py` | Test the generator and that the committed index is current |
| `python3 tools/test-insights-collect.py` | Test the `modern-insights` collector's daily history, hour split and stored-data handling |

Prefix commands with `nix develop -c` when not already inside the development
shell.

The language server loads the workspace module registry at initialization and
refreshes it after saves. A successful refresh also updates diagnostics for
open documents that use the registry. Unsaved changes use the latest
successfully loaded registry.

## Codex implementation loop

`./scripts/codex-backlog-runner.sh` runs one backlog item per turn and requires
the item to be complete before accepting the turn:

```bash
./scripts/codex-backlog-runner.sh --once
./scripts/codex-backlog-runner.sh --max-features 5
```

Both runners require Git, Bash, jq and Python 3. Each turn selects the first
unchecked item from the starting commit on `main`, including its indented
continuation lines. The agent must report the hash of the single new commit
directly following that starting commit. Its backlog change must remove the
selected item and preserve the other entries. The feature commit must append a
record to the monthly log for its commit date or to the performance log.
The runner checks these changes in the commit before preserving any additional
worktree changes in a separate recovery commit. A clean worktree is required
unless `--allow-dirty` is explicitly supplied.

## Claude Code implementation loop

`./scripts/claude-backlog-runner.sh` provides the same unattended backlog loop
for Claude Code. It uses Claude's stream JSON output and structured result
schema, starts a fresh session for each item, and applies the same commit and
planning-record gates:

```bash
./scripts/claude-backlog-runner.sh --once
./scripts/claude-backlog-runner.sh --max-features 5
```

Use `CLAUDE_MODEL` to override the configured model. The runner always passes
`--dangerously-skip-permissions`; the remaining options and dirty-worktree
behavior mirror the Codex runner. Usage-limit and rate-limit responses are
retried indefinitely; set `CLAUDE_USAGE_RETRY_SECONDS` to change the polling
interval from its 300-second default.

## Code style

Rust code follows `rustfmt`. The workspace uses Rust edition 2024 and declares
Rust `1.85` as its minimum version. Luau formatting in the LSP is backed by
StyLua. Preserve established crate boundaries and avoid introducing
service-specific behavior into generic core crates.

## Working with modules

- Keep the canonical manifest at the module root as `module.json`.
- Put MESH declarations under the top-level `mesh` key.
- Frontends depend on interface contracts, not backend provider IDs.
- Service-specific state derivation belongs in modules, not Rust core branches.
- Public module text should use localization records where the schema requires
  them.
- Add focused tests for manifest normalization, interface validation, component
  compilation, and real shipped-surface behavior as appropriate.

## Documentation rules

- `docs/spec/` defines public shipped and target contracts.
- `docs/` describes current implementation and author/maintainer workflows.
- `.planning/` contains historical plans, evidence, and design records.
- `docs/BACKLOG.md` is the single unfinished-work backlog.

When a specification includes unshipped behavior, mark it `Target`. Do not put
future behavior in current guides without the same qualification.

## Branches and pull requests

No repository-specific branch naming or pull-request template is currently
defined. Keep changes scoped, include verification evidence, and avoid combining
unrelated dirty-tree changes in one commit.
