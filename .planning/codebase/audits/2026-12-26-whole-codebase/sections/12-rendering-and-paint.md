# Section 12 — Rendering and paint

## Scope and coverage

Scanned 100 assigned inputs. The 4 files below identify the source paths traced for this report. Source review is partial.

## Process tree

Paint source → audience or export check → GPU texture import → sample and fence → retirement. Dirty regions replay using the original mask coordinate system.

## Performance findings

A combined residency test covers targets and uploads. No frame-rate or copy-cost claim. Live PipeWire buffers still require a deferred binding and release path.

## Dead code and redundancy

blit_variant_on_canvas has test callers. The warning was resolved by matching its test-only availability.

## Logic and core mechanics

S12-LOGIC-01 · Confirmed, newly identified. Multi-plane write fencing must address the backing buffers across planes. Import checks reject invalid layouts before driver calls. Parent material exports must never re-export a private frame.

## Existing backlog or audit overlap

The existing portal target is split from the tested texture primitive. The older origin finding has separate pixel coverage.

## Refuted suspicions

A working EGL round trip does not demonstrate end-to-end DMA-BUF portal capture. Cross-context access and stream ownership are separate.

## Tests and benchmarks needed

dmabuf_import_samples_a_fenced_texture_in_an_independent_context, gpu_budget_bounds_targets_and_uploads_together and mask_image_sparse_repaint_keeps_the_gradient_origin_and_clean_gap. See [run evidence](../FINAL.md) for what was executed.

## File coverage

[All assigned files and exclusions](../00-coverage.md#section-12). Paths outside this sample remain for manual review.

- `crates/core/frontend/render/src/gpu/dmabuf_import.rs`
- `crates/core/frontend/render/src/gpu/scene.rs`
- `crates/core/frontend/render/src/surface/backdrop/tests.rs`
- `crates/core/frontend/render/src/surface/icon.rs`
