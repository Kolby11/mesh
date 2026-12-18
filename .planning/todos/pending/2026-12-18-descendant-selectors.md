# Descendant and child selectors in component styles

Backlog: "Descendant selectors (`.a .b`)" in `docs/BACKLOG.md`.

## Scope

- Component `<style>` blocks accept `A B` (descendant) and `A > B` (child),
  chained (`.a .b > .c`), with a `::part` allowed on the subject
  (`.card:hover slider::thumb`). `+`, `~` and `:has()` stay rejected.
- Theme stylesheets, `@module` blocks and user part rules keep rejecting
  combinators: their matchers (theme rule indexes, user part rules) have no
  ancestry and themes style stable hooks, not structure.
- No specificity: a combinator rule sits in source order like any other.

## Scoping

Every compound of a combinator selector is scoped to the declaring module, as
compounds are today: `.a .b` from module M matches a node M authored whose
ancestor M authored matches `.a`. Nodes of other modules between them are
walked over by the descendant combinator, so slot content and local components
work; an imported module's internals never match either side. Synthetic
`surface` wrappers of embedded instances are transparent to both combinators
(`.list > .item` matches a local component whose root is `.item`).

## Matching as an inherited value

Matching never walks ancestors. The rule index collects every distinct
left-hand side ("prefix": a compound plus an optional link to an earlier
prefix) into a dense bit table (at most 128 per surface rule set). Each
resolved node records

- the ancestry it was resolved with: prefixes its parent matches (for `>`)
  and prefixes any ancestor matches (for descendants), tagged with the rule
  index revision that numbered the bits;
- the ancestry it passes to its children.

A prefix or subject with a link matches when its compound matches and the
linked bit is in the parent (child) or ancestor (descendant) set. The child
ancestry joins `ParentInheritedStyle`, so:

- an ancestor whose prefix match flips (`:hover`, class toggle) changes its
  children's inherited input, and the existing inherited-dirty propagation in
  every targeted restyle path (`restyle_targets_by_path`, `_for_ids`) restyles
  descendants, records them in `restyled`, and reports layout changes;
- finalized-style memo reuse compares parent inherited values, so a memoized
  subtree under a changed ancestor re-resolves;
- `changed_dependencies_preserve_matches` treats any class/state atom of a
  combinator selector as a changed dependency (conservative), so a node whose
  prefix match may flip is re-resolved rather than reused.

Rule sets without combinators have an empty prefix table: the ancestry stays
the default value, adds one equality check to the inherited comparison, and no
other work. A bit from a different index revision (compile-time build styles
versus the surface's runtime index) reads as empty.

## Runtime classification

State dependencies (`collect_selector_state_dependencies`), the state-rule
sort and paint-only hover classification walk every compound of a combinator
selector, so `.card:hover .label { width }` counts as a hover rule that needs
layout and `.card:hover .label { color }` stays paint-only.

## Tests

Parsing (accept/reject, display), matching (descendant, child, chain, module
scope, wrapper transparency), an ancestor `:hover` restyling a descendant
through `restyle_targets_by_path` (restyled set, no full rebuild), finalized
memo reuse under a changed ancestor, and a frontend-runtime interaction test.
