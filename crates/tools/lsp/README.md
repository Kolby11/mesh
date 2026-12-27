# mesh-tools-lsp

Language server for the MESH authoring formats. It speaks LSP over stdio and
supports these authoring formats.

## `.mesh` single-file components

Inside `<template>`, `<script lang="luau">`, and `<style>` blocks:

- **Completion** for core element tags and attributes, CSS properties/values
  and `var()` tokens (semantic roles, local custom properties, and the owning
  module's declared tokens and imported families),
  the `mesh.*` host API, `refs.<name>` element references, and interface proxies
  bound via `require("mesh.<service>")`.
- **Hover** documentation for elements, attributes, and service fields/commands.
- **Diagnostics** for parse errors, unknown `refs`, and invalid element fields.

Element knowledge comes from the shared `mesh-core-elements` model, and service
members come from validated interface contracts. Services without a contract
have no member suggestions; backend return values and synthetic callbacks are
not service API declarations.

Imported component tags offer declared public `<props>` and callback attributes.
Live references created with `bind:this` offer the child's public script members.

## Luau backend scripts

Standalone `.luau` provider scripts sent to the server receive host API
completion and hover help, including `mesh.service.has_consumers()` and
the `on_demand(self, active)` hook after `function`. The client can leave
Luau diagnostics and formatting to its Luau language tools.

## Package documents

The language server recognizes three kinds of JSON document.

- **Per-module manifests** use the `name`, `version` and `mesh` envelope in
  `module.json`, with `mesh.kind`, `mesh.apiVersion`, `mesh.uses`,
  `mesh.provides` and `mesh.implements`.
- **The workspace root** in `config/module.json` selects `mesh.modulesDir`,
  optional `mesh.installDir` and `mesh.readOnlyRoots`, host defaults,
  providers, layout and theme.
- **Distribution descriptors** in `bundle.json` list member directories,
  external requirements and an optional shell. Completion, hover and
  validation use the descriptor text even before the file has been saved.
  Run `mesh-shell install ./bundle-directory --dry-run` to check member files,
  ownership, required versions and permissions together.

Completion suggests keys and enum values at the cursor. Hover explains fields.
Diagnostics report syntax, unknown keys, missing required fields, structural
type errors and runtime validation failures. Capabilities are suggestions.

`src/manifest/schema.rs` describes the editor help. Core declarations supply
keys, kinds and capabilities. The runtime validates document semantics through
`ModuleManifest`, `RootModuleGraphManifest` and
`StagedBundle::validate_descriptor`. The `tests/real_manifests.rs` guard
checks shipped `module.json` files against both layers.

## Editor setup

The server is a generic stdio LSP. Point your editor's language client at the
`mesh-tools-lsp` binary for `*.mesh`, `module.json` and `bundle.json` files in
a MESH workspace. Legacy manifest filenames may receive migration diagnostics
but are not public alternatives. The client-supplied workspace root URI is
used to discover modules and their interface contracts. Clients may omit
`rootUri` and provide `workspaceFolders` instead; the first file-backed folder
is used. Open-document versions and refresh generations keep rapid `didChange`
notifications ordered, so an older snapshot or diagnostic cannot replace a
newer one.
