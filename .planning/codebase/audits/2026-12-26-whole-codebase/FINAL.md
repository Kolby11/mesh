# MESH audit · 26 December 2026

The [inventory](00-coverage.md) assigns 2,029 text inputs across 33 workspace packages and the surrounding modules, tools and configuration. This was a repository-wide automated scan and a targeted source review. It was not a line-by-line audit. The 59 listed source paths are the explicit evidence sample. The historical audit procedure calls for more independent reviewers than were available.

## Correctness and recovery

- **Newly identified.** Empty integer ranges could alternate between invalid values. Large integer bounds could collapse during compatibility checks. Locale extensions skipped valid parent catalogs. Nonfinite Bézier coefficients and an unstable overdamped spring could propagate invalid animation values.
- **Newly identified.** A nested loop could miss structural growth when a normal binding shared the same expression. Disabled provider preferences could lose access to their own schema. A visual comparison could accept an invalid difference ratio. The harness also needed stronger fixture path checks.
- **Found during implementation.** A retained Luau factory kept context environments alive. Strict GC tests remained in place while changing ownership. An unrecognized package argument type and stale compiler fixture expectations were corrected and rerun.
- **Existing work.** Registry dependency expansion, input-to-display attribution, stale Settings images and parallel GPU test hangs were already recorded. Renderer tests now serialize competing EGL lifetimes while allowing related contexts inside one test. The signed-origin regression covers the older text and input finding.

## Performance and code debt

The workload gate now rejects malformed, empty and duplicate input instead of accepting meaningless runs. The audit removed duplicate test loaders, unused retained-tree and element test scaffolding and redundant activation data. A failed profiling decode now closes both its pipe and error file. There is no release timing claim.

## Architecture and recommended order

The [cross-section review](cross-section-findings.md) traces authorization, lifecycle and rollback boundaries. Keep scripted policy and UI separate from the core transaction, rendering, resource and timing mechanisms. The next verification order is isolated compositor and portal testing, then release timing and broad manual review. The [project backlog](../../../../docs/BACKLOG.md) is authoritative for open work.

## Run evidence

| Check | Result |
| --- | --- |
| Debug workspace excluding the separately tested renderer, four test threads, including integration and documentation tests | 4,759 passed, 142 ignored |
| Renderer library with renderer-gpu and MESH_REQUIRE_GPU=1, four test threads | 603 passed, 63 ignored |
| Settings component suite | 114 passed initially. Two outdated accent images passed after pinning the fixture font and refreshing the reviewed 1200×876 frames. The new high-risk library review test also passed. |
| Layout Editor | 8 passed, including a public part style preview and draft generation |
| Profile and contract checks | 47 profiles passed with both hour cycles. No required state fields lack defaults. |
| Other image checks | The dock and volume glyph matched their stored references. |
| Python tooling | 37 passed across five suites. The profiling report suite was also rerun with resource warnings enabled. |

Counts omit nested subprocess summaries. Earlier failures and timeouts are recorded in the [monthly log](../../../log/2026-12.md). The release performance gates, live registry, real user shortcuts, physical output changes and a live portal stream were not exercised. Renderer import of a fenced texture succeeded independently of PipeWire. Capture still copies shared-memory buffers.

## Section coverage

The second column counts assigned files. The third counts evidence paths named in each report. An input may be covered by an executable test without a manual source trace.

| Section | Scanned | Source sample |
| --- | ---: | ---: |
| [01 · Core foundation contracts](sections/01-core-foundation-contracts.md) | 16 | 3 |
| [02 · Module system and installation](sections/02-module-system-and-installation.md) | 102 | 3 |
| [03 · Service contracts](sections/03-service-contracts.md) | 50 | 2 |
| [04 · Themes](sections/04-themes.md) | 103 | 1 |
| [05 · Localization and i18n](sections/05-localization-i18n.md) | 195 | 1 |
| [06 · Host resources and icon packs](sections/06-host-resources-and-icon-packs.md) | 29 | 1 |
| [07 · Component language](sections/07-component-language.md) | 19 | 1 |
| [08 · UI element core](sections/08-ui-element-core.md) | 63 | 4 |
| [09 · Interaction and motion](sections/09-interaction-and-motion.md) | 23 | 2 |
| [10 · Frontend compiler and host](sections/10-frontend-compiler-and-host.md) | 788 | 10 |
| [11 · Luau runtime and sandbox](sections/11-luau-runtime-and-sandbox.md) | 198 | 7 |
| [12 · Rendering and paint](sections/12-rendering-and-paint.md) | 100 | 4 |
| [13 · Surface policy and configuration](sections/13-surface-policy-and-configuration.md) | 5 | 2 |
| [14 · Wayland platform and presentation](sections/14-wayland-platform-and-presentation.md) | 50 | 3 |
| [15 · Shell core and orchestration](sections/15-shell-core-and-orchestration.md) | 188 | 8 |
| [16 · Developer and authoring tools](sections/16-developer-and-authoring-tools.md) | 100 | 7 |
| Total | 2,029 | 59 |
