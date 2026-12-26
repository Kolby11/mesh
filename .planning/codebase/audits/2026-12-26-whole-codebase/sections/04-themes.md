# Section 04 — Themes

## Scope and coverage

Scanned 103 assigned inputs. The 1 files below identify the source paths traced for this report. Source review is partial.

## Process tree

Public stylesheet → parse_user_stylesheet → scoped part rules → candidate theme → activation or discard.

## Performance findings

The stylesheet is capped at 256 KiB. Preview validation uses the combined sheet, including appended rules.

## Dead code and redundancy

Keep theme declaration parsing shared with the style compiler.

## Logic and core mechanics

No new defect confirmed in the scoped rule parser. Layout previews now call it before making a profile change.

## Existing backlog or audit overlap

Existing theme inheritance and crossfade items remain open.

## Refuted suspicions

The parser validates module scope, part names and states. It does not expose arbitrary global selectors.

## Tests and benchmarks needed

composition_edit_previews_cancel_confirm_and_replay_across_mounts with valid and invalid CSS. See [run evidence](../FINAL.md) for what was executed.

## File coverage

[All assigned files and exclusions](../00-coverage.md#section-04). Paths outside this sample remain for manual review.

- `crates/core/foundation/theme/src/parts.rs`
