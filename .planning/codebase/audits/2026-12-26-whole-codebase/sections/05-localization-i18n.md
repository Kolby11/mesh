# Section 05 — Localization and i18n

## Scope and coverage

Scanned 195 assigned inputs. The 1 files below identify the source paths traced for this report. Source review is partial.

## Process tree

Requested locale → locale_parents → ordered fallback chain → catalog lookup → translation.

## Performance findings

Parent enumeration runs on locale resolution. No per-frame performance conclusion.

## Dead code and redundancy

Active and fallback locales both use complete_fallback_chain.

## Logic and core mechanics

S05-LOGIC-01 · Confirmed, newly identified. Removing a Unicode extension also skipped the base catalog. Preserve en-GB before en for en-GB-u-hc-h12 and preserve sk for sk-u-nu-latn.

## Existing backlog or audit overlap

This correction concerns parent selection, independently of missing translations.

## Refuted suspicions

This is a parent selection defect. Translation strings themselves need no migration.

## Tests and benchmarks needed

locale_extensions_keep_the_base_catalog_in_both_fallback_chains. See [run evidence](../FINAL.md) for what was executed.

## File coverage

[All assigned files and exclusions](../00-coverage.md#section-05). Paths outside this sample remain for manual review.

- `crates/core/foundation/locale/src/lib.rs`
