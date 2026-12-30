# 02 — Installation & Health

> Part of the [MESH Specification](README.md).

Installation lands a module on disk in a state the shell can load; health
makes every gap after that visible and fixable. Both read the **same
declarations** in `module.json` — there is no duplication between "what the
installer checks" and "what the runtime verifies".

## 1. Installer — library, path and Git, editable source

**Status: shipped.** Local-path and Git installation, composition
installation, capability gates, kind-aware activation, profile commands,
validation, `mesh.lock` v4 (bundle membership, version, direct dependency requirements, source,
resolved revision, content digest, requesters, and active composition),
`update`/`rollback`/`uninstall`/`lock verify`, the interface
compatibility gate, and capability re-approval are available through
`mesh-shell` and the typed `mesh.packages` service. The authoritative transaction
machinery is core-owned; CLI adapters and ordinary package/settings components
consume that boundary. UI module identity confers no management privilege. Package transactions acquire
`.mesh-package.lock` before `.mesh-control-plane.lock` and retain both through
commit or rollback. Interrupted-journal recovery takes the same locks in that
order. Profile revisions and the active-profile pointer cannot be committed by
another writer while a package snapshot can still be restored. See
[Platform Philosophy §2](00-philosophy.md#2-core-owns-platform-invariants-modules-own-experiences).

CLI and shell share core install/uninstall plans. Removal checks installed
dependents, inferred as well as explicit active providers, the active layout,
and inherited references in every profile before changing files. Forced
composition removal preserves resolved profile contents as described in
[01 §5.3](01-module-system.md#53-shell-profiles-and-live-switching).

During authoring reload, a last-valid manifest is retained only while the
non-manifest source digest remains unchanged and any readable manifest name
still matches the committed module identity. Changed source, added/deleted
files, symlinks, or a different identity prevent retention. Cold starts never
retain a manifest.

Modules come from the public library (§6), a local directory or a Git
repository. There are no package archives. Detached module signing is supported
through `module.sig` and root-graph trust anchors.

```
mesh search [<words>...] [--kind <kind>]  # find modules in the library
mesh info <module-id>            # what a library module is, needs and asks for
mesh install <@scope/name>[@<range>]  # install it with every module it needs
mesh install <path>              # copy a local module directory into the modules dir
mesh install <git-url>[#ref]     # clone a module repo into the modules dir
mesh update [<module-id>|--all]  # fetch candidates, gate, then commit (§1.3)
     [--dry-run] [--keep|--replace]
mesh rollback [<generation>]     # restore a previous lock generation
mesh gc [--dry-run]              # delete unreferenced stored generations (§1.6)
mesh lock verify                 # recompute digests and report local edits
mesh sign <module-or-bundle-dir> --key-id <id> --key <private.der>
mesh uninstall <module-id>       # refuses while something still requires it
mesh profile create <profile> [composition]  # an empty profile, or one started
                                 # from an installed composition
mesh profile export <profile> --out <file>  # write a new portable document
mesh profile import <file> [--as <id>] [--dry-run]  # validate or create inactive
mesh profile bundle <profile> --as <@scope/name> --out <directory>  # local source
mesh profile add <profile> <module-id>     # add a root or provider choice
mesh profile remove <profile> <module#instance>  # delete an added root, reset an
                                 # override, or disable an inherited root
mesh profile enable|disable <profile> <module#instance>  # works on inherited roots
mesh list                        # installed modules, kinds, versions, health
mesh providers [<interface>]     # implementers + active provider; set with:
mesh providers <profile> <interface> <module-id>
mesh doctor --health [--json]    # health records of the running shell (§5.8)
mesh doctor --grain [--json]     # how modules are cut and shared (§5.4)
mesh doctor --contracts [--json] # required state fields without a default (§5.5)
mesh doctor --runtime [--json]   # runtime revisions and modules that need a newer one (§5.6)
mesh new <kind> <name>           # scaffold a module from a kind template
```

Semantics:

- **Install = copy/clone + validate.** The module directory is placed under
  the active dotfiles modules directory, its manifest is validated (closed-core schema,
  dependency buckets, kind-scoped sections), and graph diagnostics run once.
  Nothing else is written inside the module. Installed source remains directly
  editable.
- **Profiles hold composition decisions.** Root components, provider choices,
  resources, and scoped overrides belong to named profiles
  ([01 §5.2](01-module-system.md)). The modules directory is available source,
  not a list of running units.
- **Updates preserve edits.** `mesh.lock` records a content digest of the
  installed tree, so *"has the user edited this?"* is decidable rather than
  assumed. An update never silently discards local changes: it refuses by
  default and requires `--keep` (pin it) or `--replace` (discard) explicitly.
- **Dependencies are fetched only from the library.** Installing by module id
  fetches the modules it needs with it (§6.3). A path or Git install fetches
  nothing else: it validates that `mesh.uses.modules` and
  `mesh.uses.interfaces` are satisfiable by what is installed and prints what is
  missing, with the module ids that need it.
- **System dependencies are detected, never installed.** Binaries
  (`mesh.uses.binaries`), native libraries, and fonts are the system package
  manager's job. The installer probes (`$PATH` lookup or explicit executable
  path, fontconfig) and prints per-distro hints from the manifest's
  `packages` map. This is a trust boundary: MESH does not run package
  managers. Compositor plugins (`mesh.compositors`,
  [01 §3.6](01-module-system.md#36-compositor-support-meshcompositors)) are
  treated the same: an install prints what the running compositor needs and
  never installs or loads it.
- **Capability review.** Install prints the module's requested capabilities
  grouped by privilege level; `elevated` requires confirmation, `high`
  requires explicit opt-in ([01 §7](01-module-system.md)).

### Sharing a profile

**Shipped in runtime revision 7.** A portable JSON file has `format`
`mesh.profile`, `version` 1, an `id`, a sparse `profile` and `requires`.
The profile keeps its composition reference, root overrides, provider and
resource choices, slot order and [portable preferences](08-settings.md#portable-preferences).
The receiving machine supplies the host. Module code, package sources,
signatures, trust decisions and capability approvals stay on their original
machine.

`requires.modules` maps module IDs to compatible semantic version ranges.
An explicit composition version pin requires that exact version. Export
follows required dependencies, including the packs and interface contracts
used by the layout. If a local lock or a read-only distribution names
bundles containing those modules, `requires.bundles` also lists their IDs
and compatible ranges. The external modules required by each bundle are
included in turn. The shipped catalog works without a lock.

Import checks this list, verifies that it covers the profile's direct
references and resolves the candidate against the local catalog before
saving. Required modules must pass local signature and trust checks on
each machine. Review and install any missing requirements through the
ordinary installer, then retry. Import never fetches a source, grants a
permission or switches profiles. `--dry-run` performs the same checks
without writing. A successful import starts at revision one with the
document ID or the name supplied by `--as`. A name already selected by the
active pointer is reserved even if its file is missing.

Both operations require a fresh destination and refuse symlinks. The
exchange document must be a regular file no larger than 2 MiB. Keep
exports outside `profiles/`, the installed module trees and the package
store. MESH reserves `.mesh-*` names under the configuration directory
for package operations and creates exported files with owner-only permissions.

#### Creating local bundle source

`profile bundle` writes `bundle.json` and `shell/module.json` into a new
directory outside the module trees. The bundle and its single composition
use the supplied scoped ID and start at version `0.1.0`. The composition
declares the current runtime revision. It extends the source profile's
`from.module` when present. The bundle lists direct external module
requirements. The composition activates only its structural dependencies.
Storing a preference for a provider requires that provider's schema without
activating it on another host. A hand-built profile contributes its
roots directly. The command performs no installation, registry publication
or network access.

The same portability filters apply. Since a composition reserves the user's
theme and layout settings, dock and banner positions become explicit anchors
only where they move a root. A theme pin selects a theme module in
`compose.resources.theme`. Its exact variant, mode, policy and token overrides
stay with the user. Public theme context becomes `compose.context`. Existing
composition context wins on a conflict. Dependency forks and orphaned
overrides cannot be represented faithfully and block creation. Use
`profile export` to preserve them. A shell bundle requires an active root.

### 1.0 Distributing a set of modules

**Shipped in runtime revision 6.** A source root may contain one `bundle.json`
or one `module.json`. A bundle declares which directories to distribute
together. Each member still has its own `module.json`, identity, settings,
privileges and runtime. A bundle has no runtime entry point or grants.

```json
{
  "schemaVersion": 1,
  "name": "@alice/studio",
  "version": "2.1.0",
  "modules": ["shell", "widgets/clock"],
  "shell": "@alice/studio",
  "meshApi": ">=0.1",
  "requires": { "@alice/tools": "^1.0.0" },
  "sources": { "@alice/tools": { "index": "mesh" } },
  "preview": ["desktop.webp"]
}
```

- Required fields are `schemaVersion`, `name`, `version` and `modules`.
  The list has one to 256 distinct, non-overlapping relative directories.
  Each must contain a valid module. Every member id equals the bundle name
  or starts with its name followed by a hyphen, such as `@alice/studio-clock`.
  The installer rejects traversal, symbolic links, duplicate ids, incomplete
  sets, and a module already installed or owned by another bundle.
- Optional `shell` names a member composition. Only that composition can
  be selected by a default install. With no `shell` or with `--available-only`,
  every member becomes available without changing the profile.
- Optional `meshApi` restricts the host API range. `requires` maps external
  module ids to version ranges. The only supported `sources` hint is the
  configured `mesh` index for a declared requirement. A path or Git install
  needs those requirements installed first. A registry plan resolves them.
- Optional `description`, `repository`, `license` and `preview` describe the
  release. Preview paths must name files inside the source. Extra directories
  are never implicitly installed. Unknown descriptor fields are rejected.

The language server uses the same descriptor parser for unsaved
`bundle.json` text. It offers field completion, registry index suggestions,
hover help and diagnostics for IDs, version ranges, paths and source hints.
It does not read the source tree while typing. The installer checks actual
member manifests, file existence, ownership and trust during staging.

Review expands the exact staged set in deterministic order and checks
permissions separately for every member against the combined catalog. The
optional composition comes last. One journal, one lock generation and at
most one profile activation cover the whole install. A change to the source
or the reviewed permissions invalidates the Settings confirmation.

Updating a bundle or any member resolves the whole source. A local edit
in one member stops the group, `--keep` skips the group and `--replace`
allows replacement. A change of bundle name, membership or designated
shell requires a fresh install review. Removal names the bundle and checks
all references from outside the group first. A failed operation restores all
members. Rollback checks the locked member paths, revisions, digests and
signatures. A changed local source cannot reproduce an old release unless
the exact locked content is still available.

### Distribution roots

**Shipped in runtime revision 8.** The checkout keeps authored modules
in `modulesDir: "../modules"` and puts package writes in
`installDir: "modules"` relative to `config/module.json`. This arrangement
keeps installs, updates, rollback, removal and local forks under the
configuration directory. The package journal, generations and lock cover
the writable inventory. Updates check their candidates against the combined
catalog. The original source files still participate in development reloads.

The optional `mesh.installDir` requires automatic discovery and an existing
`modulesDir`. Choose a relative directory below the graph directory with
no symbolic links or overlap with the original modules, external sources,
profiles or package state. A preview leaves an absent install directory
absent. An approved install or local fork can create it. The original
distribution alone can supply the reserved `@mesh` scope. Neither tree
can shadow the other, including disabled modules and IDs reserved by a
lock or newer runtime. `mesh-shell list` labels the original distribution.
Configurations without `installDir` continue using `modulesDir` for both
discovery and package writes. Adding this field never moves existing
files. Keep an existing single-tree setup until its managed packages
and original distribution are in separate directories.

**Shipped in runtime revision 7.** A user may opt into externally packaged
modules through [`mesh.readOnlyRoots`](01-module-system.md#5-providers-and-the-root-graph). MESH searches
only the directories the user names. Roots must be existing absolute
directories below `/`, with no parent traversal, symbolic links or overlap
with each other, the writable module tree or package state.

Discovery stops at the first package in each branch. A `module.json`
identifies one standalone module. A `bundle.json` selects its exact
member set and hides any other modules within the package. Bundle path,
identity, version and dependency checks match those on install. Every
requirement must resolve in the combined catalog. A duplicate module ID or
bundle name fails graph loading, including collisions with disabled modules,
other distribution roots and writable lock entries. Search order gives no
source priority. An external standalone module requiring a newer runtime
reserves its ID even when inactive.

External packages cannot claim the core `@mesh` scope. Unsigned modules
have local provenance. Bundle and member trust are checked independently.
No grant is added by discovery. `mesh-shell list` shows each external
module's root and its bundle name and version when applicable.

The external package manager owns replacements and removals. MESH resolves
files from the installed graph, keeps external sources out of its lock and
content store, and refuses operations that would replace or remove them.
For local changes, [create a tracked fork](#41-tracked-forks) in the writable
module tree. A distribution module can be the upstream of a fork. The
editable copy must have a separate, unclaimed ID.

### 1.1 Activation after installation

Installation and activation are separate state transitions presented as one
kind-aware user action. A direct frontend install defaults to **install and
add**: it creates an active `#default` root in the selected profile and inherits
the module's declared placement and props without copying them into user
overrides. Dependency installs never create roots.

| Installed kind | Default composition action |
| --- | --- |
| `frontend` | Add/re-enable one active `#default` root instance. |
| `backend` | Select only when it is the sole provider required by the profile; a second provider stays available and inactive. |
| `component`, `interface`, `library` | Make available to dependency resolution; no independent enabled state. |
| `theme`, `icon-pack`, `font-pack`, `sound-pack`, `language-pack` | Make available; applying/reordering a resource is a separate explicit action. |

Modules requiring unapproved elevated/high capabilities are never activated.
The package service stages source, validates the candidate graph and capability
decision, commits source/lock/profile changes, and asks the profile service to
apply the candidate. Failure before the visible commit leaves the old profile
active; the downloaded module may remain installed and available with the
activation error reported.

### 1.2 Multi-provider installs

Installing a second provider for an interface is a feature, not a conflict:

```
$ mesh install ~/src/pulseaudio-audio
→ @mesh/pulseaudio-audio provides mesh.audio.
  mesh.audio is already provided by @mesh/pipewire-audio (active).
  @mesh/pulseaudio-audio is installed and inactive.
  Bind in a profile with:
  mesh providers desktop mesh.audio @mesh/pulseaudio-audio
```

The sole compatible implementer of an interface may be auto-selected; an
explicit profile binding is required where several modules implement one
interface.

### 1.3 The update transaction

**Status: shipped.**

An update is a transaction with a pre-commit refusal point, not a fetch. Every
step before the commit can refuse without touching the running shell:

1. **Resolve candidates.** For each git source, fetch the ref and read
   `git show <rev>:module.json` — the candidate version without a checkout. A
   revision is reproducible but has no update semantics; the version is what
   answers *"is there a compatible newer release"*.
   For a local module or bundle, MESH stages a copy of the recorded
   directory. It compares file digests and detached signatures, so a change
   with the same version still goes through review. A relative lock path
   resolves from the directory containing `mesh.lock`. Missing or linked
   sources, a source overlapping its installed copy, and a change of module
   ID or package type stop the update. A local path never falls back to Git.
2. **Build the candidate closure** (one version per module id, [01 §5.2](01-module-system.md)).
   Resolve changed registry releases together by registry, including new
   transitive dependencies. Already installed dependencies stay fixed unless
   selected for update. Conflicting ranges and competing registries for one
   new dependency stop the transaction. A new dependency requiring elevated
   or high privileges must be reviewed and installed separately. Dry runs
   list new dependencies. Successful updates publish them in the same lock
   generation without adding them to a profile.
3. **Interface compatibility gate.** For every consumer, diff the
   `InterfaceContract` between locked and candidate. Because contracts are
   **data**, this runs without executing a line of module code:

   | Change | Class |
   | --- | --- |
   | added state field / method / event / optional trailing argument | additive |
   | removed or renamed state field, method, event, or payload field | breaking |
   | changed type of an existing field, argument, or return | breaking |
   | required argument added | breaking |
   | newly required consumer capability | breaking |

4. **Capability diff.** New `elevated`/`high` capabilities anywhere in the
   closure require explicit re-approval, exactly as at install.
5. **Local-edit gate.** An installed tree or detached signature that
   differs from the lock stops the update. `--keep` skips the edited
   module or its entire bundle. `--replace` restores the staged source,
   including when its version has stayed the same. The staged graph uses
   the active objects and trust records of retained modules. An edit
   outside the update cannot change their locked dependencies. Before
   publishing the reviewed lock, MESH rechecks each replacement and
   addition against its reviewed digest and detached signature.
6. **Commit**, in order: source, then the lock generation, then the profile
   switch. A **lock write failure fails the transaction** — the lock is the
   rollback record, so a composition whose lock did not land cannot be rolled
   back. This is why the earlier warn-and-continue behavior was removed.
7. **Rollback.** `mesh rollback` restores a previous lock generation and
   re-materializes its revisions. Trees are re-fetched by revision rather than
   archived: git is content-addressed, so the revision is an exact and cheap way
   back. History lives beside `mesh.lock` in `lock-history/`. Rollback
   refuses to overwrite a locally edited tree, changed signature or unlocked
   destination. Local modules and bundle members can reuse a matching
   installed copy even if their source directory moved. Both the digest
   and detached signature must match the target generation. Restored
   signatures must still satisfy current trust policy.
   Unlocked inventory entries unrelated to the selected generation survive.
   Rollback restores the exact selected generation number; without one it
   selects the newest archived generation other than the active one. The ten
   newest generations stay archived, and always the one just replaced. The next package
   commit chooses a number above the active lock, archived locks and every
   published activation snapshot, including snapshots published before an
   interruption. Gaps are valid. A change after rollback preserves newer
   generations and never overwrites an earlier snapshot.

Install and update reviews use a private staging directory. A refusal
before the first write leaves no live files to restore. Each mutation
journals its destination before changing it. Backups cover the affected
module trees and control files, including lock history when an operation
archives a lock. Other module trees and profile files remain untouched.

On failure or interrupted execution, recovery restores those destinations
in reverse order. It removes newly created parent directories only while
they remain empty. A missing backup or invalid journal path stops recovery
before it removes a live tree. `rollback` rejects an argument that is
not a generation number.

Update, lock verification, rollback and store publication use the current root
inventory's explicit module paths. A module without an inventory entry uses
its standard installation path. Rollback preserves current path overrides.
Older lock generations record revisions and digests, so a restored module with
no current inventory entry uses the standard installation path.

`--dry-run` prints the resolution, normalized graph diff (module additions,
removals, updates, enable/disable changes, provider selection, and profile
layout/slot effects), contract diff, and capability diff without changing live
source, lock, or profile state. It is the primary review surface.

### 1.4 `mesh.lock`

**Status: shipped.**

```json
{
  "schemaVersion": 4,
  "generation": 7,
  "composition": { "module": "@alice/desk", "version": "2.1.0" },
  "modules": {
    "@mesh/navigation-bar": {
      "version": "3.1.0",
      "source": { "kind": "git", "url": "https://github.com/mesh/navigation-bar", "reference": "v3" },
      "revision": "abc123…",
      "digest": "sha256:…",
      "dependencies": { "@mesh/shell-ui": "^1.0.0" },
      "requestedBy": ["@alice/desk"]
    }
  }
}
```

`digest` hashes relative path, executable bit, and bytes of every source file in
sorted order, excluding `.git` and the detached `module.sig` sidecar. Compiled
output lives in `~/.cache/mesh` and never inside a module directory, so an
ordinary shell run cannot make a module read as edited. `requestedBy` is what
lets `uninstall` refuse safely. A module from the library has
`"source": { "kind": "registry", "registry": "<index>", "repository": "https://…",
"path": "modules/bar" }`; its `revision` and `digest` are the ones the index
published, so rollback refetches exactly that tree. Versions 2 and 3 load into
version 4 in memory. The next successful package transaction persists the
migrated schema and direct dependency metadata.

The optional top-level `bundles` map records each bundle by name with
`version`, `digest` and `members` (module id to relative directory). It
preserves the optional `shell`, `requires` and detached `signature`. All
members must appear in `modules` with the same source and revision. Every
locked module has at most one owner. A bundle digest covers the source
tree, including the descriptor and member signatures, excluding the root
`bundle.sig` sidecar.

### 1.5 Immutable activation objects

**Status: shipped.** Each successful package transaction also publishes every
locked module into `.mesh-store/objects/sha256/<digest>` and records the module
set, versions, composition, and lock generation in an immutable activation
snapshot under `.mesh-store/activations/<generation>/`. The active generation is
advanced only after the matching lock bytes land. Graph and shell discovery use
the active object paths when a snapshot exists, while the installed module tree
remains the directly editable authoring source and is retained for update and
local-edit checks.

Snapshot publication and activation verify each object's digest, manifest
name and version. Discovery checks the generation, composition, module set
and identities against `mesh.lock`. A stale pointer, or a missing pointer
for an already published generation, stops loading that candidate. An
installation predating the store can still load its editable trees.

**Snapshot schema 2.** For Git and registry sources, a new revision requires
the commit observed at checkout and the digest of the staged module at that
repository location. A registry must name the full commit returned by Git.
The snapshot records the commit, a fingerprint of the repository location
and member path, and whether the checkout was verified. It stores no source
URLs. Unchanged objects can reuse this evidence offline. A local directory
has no Git revision.

Schema 1 snapshots remain readable and can be selected by rollback.
An unchanged repository entry inherited from a lock without checkout
evidence remains explicitly unverified until staged again. A verified
revision establishes the source of the selected bytes. Publisher identity
and authorization still require the usual signature and trust checks.

Explicit and discovered inventories can mix managed and unlocked sources.
Each managed module uses its immutable object, even alongside editable
modules. Install planning combines the existing inventory with reviewed
manifests. Install and removal validate the graph after publishing the
matching generation inside the transaction. Removal fails if discovery
would reactivate another copy with the same ID.

Graph diffs compare the complete normalized manifest, so same-version edits
to dependencies, capabilities, entrypoints and contributions request
activation.

### 1.6 Store collection

**Status: shipped** as the explicit `mesh gc` command. Nothing runs it
automatically.

Every package commit adds a generation, and an update adds one object per
changed module. `mesh gc` deletes the generations and objects that nothing can
read again. It keeps:

- the active generation and the generation `mesh.lock` names;
- every generation in `lock-history/`, which is the rollback window of the ten
  most recent archived locks;
- every generation a running MESH process has loaded. A process records each
  generation it loads in `.mesh-store/pins/` and holds a shared lock on its
  pin file until it exits, so a shell that kept an older graph, or holds a
  module back for `mesh.minRuntime`, keeps its objects. A pin whose process is
  gone is unlocked; the next process to pin, or the next collection, deletes
  it;
- the highest published generation, activated or not, so its number is never
  assigned again;
- every object named by a kept snapshot, by `mesh.lock` or by an archived lock.

The command takes the package and control-plane locks like any package
operation, so it waits for a running install, update or rollback and no
generation is published while it runs. It first recovers an interrupted
transaction, which restores the lock, lock history and active pointer that
transaction replaced. A shell started from a binary that predates store
collection pins nothing; restart it before collecting if it has been running
across more than ten package commits.

Collection fails closed. An unreadable lock, archived lock, kept snapshot or
pin, or a store entry of the wrong type, stops it before anything is removed.
Names the store did not create are left in place. Each removal is one rename
into `.mesh-store/trash/`, generations before objects, and the trash is
emptied afterwards; an interrupted collection therefore never leaves a partly
deleted object under its digest or a kept snapshot without its objects, and
the next collection finishes it. Staging directories older than one hour are
removed too. `--dry-run` reports the same counts and removes nothing.

## 2. Directories

```
~/.config/mesh/modules/         directly editable installed module source
~/.config/mesh/profiles/        saved shell compositions
~/.config/mesh/active-profile   selected profile id
~/.config/mesh/mesh.lock        source provenance and resolved revisions
~/.config/mesh/overrides/       optional user-owned cross-module overrides
~/.local/state/mesh/            durable service state, logs, and health
~/.cache/mesh/                  compiled components and rebuildable indexes
```

The development workspace currently uses `config/` plus `modules/` in-repo;
the profile directory shape is target behavior. Default MESH modules are copied
or cloned into the same editable module tree as third-party modules. They are
preinstalled defaults, not privileged system units, and can be removed from a
profile or replaced.

## 3. Validation at install and load

The same installed-graph diagnostics run at install time and on every shell
start ([01 §9](01-module-system.md)). Severity policy:

| Finding | Effect |
| ------- | ------ |
| Invalid/legacy manifest, ambiguous manifest files | Module fails to load; replacement diagnostic |
| `mesh.minRuntime` above the binary's runtime revision | Install and update are refused. A running shell keeps the version it had loaded (`module_runtime_held`) or leaves the module out (`module_runtime_incompatible`) and reports whether a restart or a MESH update fixes it ([01 §3.5](01-module-system.md#35-runtime-compatibility-meshminruntime)) (shipped) |
| Missing required interface provider (none installed) | Consumer loads; its UI sees interface health `unavailable` |
| Required interface with installed providers that cannot serve it (version, ambiguity, no typed contract) | Consumer blocked (`interface_dependency_blocked`); unrelated modules unaffected |
| Missing required binary | Module loads; health `unavailable` until present |
| Missing optional binary / optional icon / pack coverage gap | Health `degraded` or informational diagnostic |
| Capability misdeclaration, undeclared events, unknown shell channels | Non-fatal typed diagnostics with author actions |
| Frontend source that fails to parse or compile | That module is left out of the frontend catalog with a diagnostic; a profile root using it is not mounted (`frontend_load_failed`) and the rest of the profile activates; components importing it load and show a bounded error widget where it would render (shipped) |

Missing things degrade visibly; they do not block unrelated modules.

## 4. Development loop

```
mesh dev <path>        # load a module from a working directory with hot reload
```

**Status: partially shipped** — source/settings watching and reload exist in
the shell; the dedicated `dev` entry is target. Dev modules load at the
`local` trust tier. Hot reload preserves `self.storage`; UI state is
best-effort.

### 4.1 Tracked forks

**Shipped.** Updates refuse to discard local edits unless given `--replace`.
Use `--keep` to skip edited modules. The CLI names each skipped module or
bundle. Before publishing, MESH rechecks installed copies for edits saved
during planning and stops if a copy outside the replacement list changed.
`mesh-shell module fork <id> [--as <new-id>]` copies the module to
`<installDir>/<new-id>` when configured, otherwise `<modulesDir>/<new-id>`.
The default ID is `@local/<name>`. The `@mesh` scope remains reserved.
MESH changes the name in `module.json` and keeps the remaining bytes intact.
It builds the copy in a hidden staging directory and publishes it with one
rename. It copies upstream's capability approvals and stores the upstream
ID, version and a snapshot of its tree in
`.mesh-fork/` (module discovery never loads that snapshot). The active
profile is rewired to the copy: roots, background services and providers that used upstream, and
`upstream:<contribution>` placements in customizable slots — including host
defaults the profile had not overridden — now name the fork. An active root
`<upstream>#<name>` moves to `<fork>#<name>` with its settings and node slots;
the old key is deleted, or deactivated when the composition supplies it. The profile's
`dependencyForks` map also resolves declared module dependencies, component
imports, Luau library namespaces and token families to that tracked fork.
Other profiles retain their own choices. Candidate activation rejects missing
or untracked forks, mismatched kinds or library namespaces, incompatible required
versions, ambiguous mappings, replacement chains and dependency cycles. The
authored dependency and installed sources remain unchanged. Upstream stays
installed as the fallback; without an active profile nothing is rewired.
Interface modules cannot be forked, since the copy would declare a second
contract under the same interface name.

Forking a package from a read-only store creates an owner-writable copy
while preserving executable bits. A detached `module.sig` authenticates the
upstream ID. It stays with the original package and is excluded from fork
snapshots, diffs and rebases. The copy has local provenance. Fork creation
and rebase require an accepted upstream, a compatible runtime and a trust
policy that allows local code.

`mesh-shell module diff <fork-id> [--stat]` shows upstream's changes (snapshot
→ current upstream) and the fork's own (snapshot → fork) as unified diffs.
`mesh-shell module rebase <fork-id>` merges upstream's changes line by line:
files only upstream changed are taken, files both changed merge when the edits
do not overlap, and overlapping edits get `<<<<<<< fork` / `>>>>>>> upstream`
markers (binary files keep the fork's version beside `<file>.upstream`). The
snapshot and recorded version then advance to the current upstream. A rebase
is a transaction: it computes every result, stages the new snapshot and the
originals of each file it rewrites under `.mesh-fork/rebase/`, and commits by
advancing the record last. A failure restores the fork, its snapshot and its
record; an interrupted rebase is rolled back (or, once its record advanced,
completed) by the next `diff` or `rebase` of that fork.
`mesh-shell module forks` lists forks and whether upstream moved.

## 5. Health

**Status: shipped** for the runtime contract: the three-state record, the
load-time dependency probe and its periodic re-check, provider runtime reports,
propagation to interface health, change-only publication, and the `mesh-shell
doctor --health` report over these records ([§5.8](#58-health-report)).
**Target:** the install-time probe, a report without a running shell, probes
of native libraries, fonts and binary versions, runtime reports from frontend
components, and `unsupported_operation` reporting `degraded` on its own.

Every active module has a health state — a first-class runtime primitive frontends
can subscribe to, so a missing daemon becomes "Audio unavailable: install
playerctl", not a silently broken widget.

| State | Meaning |
| ----- | ------- |
| `healthy` | All required deps present, declared features available. |
| `degraded` | Running; one or more optional features unavailable. |
| `unavailable` | Cannot run: required dep missing, daemon down, or unrecoverable error. Loaded but inert. |

The health record carries structured context:

| Field | Value |
| --- | --- |
| `state` | `healthy`, `degraded` or `unavailable`. |
| `reason` | One line saying what is wrong; null when healthy. |
| `fix_suggestion` | What the user can do about it, or null. |
| `missing[]` | Declared dependencies a probe did not find: `kind` (`binary`), `name`, `version`, `optional`, and per-distro `packages`. |
| `degraded_features[]` | Names of the features that do not work. |
| `since` | Unix seconds at which the module entered this state. It changes only when the state does. |
| `recoverable` | Whether the state can end without a shell restart or a configuration change. A quarantined provider is not recoverable, nor is an interface whose providers are all quarantined, nor a module waiting for a newer runtime. |

For a missing dependency, `reason` and `fix_suggestion` come from the
manifest's dependency declarations (`reason`, `packages`) — authors write them
once.

### 5.1 Layers and precedence

Core keeps one record per module, in three layers, and one authority projects
them:

| Layer | Set by | Cleared by |
| --- | --- | --- |
| Dependencies | The installed graph and the dependency probe. | The next graph commit or probe result. |
| Supervision | The lifecycle of the module's runtime: start, callback failure, crash, quarantine, unload ([01 §8](01-module-system.md#8-module-lifecycle)). | The next lifecycle transition. |
| Report | The module's own running script. | That run ending: a restarted or reloaded provider starts with no report. |

The effective state is the worst of the three. Between layers in the same
state the dependency layer wins, because it names what to install, then
supervision, then the report. A report therefore cannot hide a missing
dependency or a crash, and a restart cannot hide a missing dependency.

Not every graph finding is a fault of the module:

- An interface the shell itself serves is available without a provider module.
- An optional interface without a selected provider does not affect health: the
  desktop does without it. A selected provider that cannot run makes the
  consumer `degraded`.
- A semantic icon no pack maps makes the module `degraded`; it paints the
  missing marker.
- A surface without `mesh.accessibility` is a graph diagnostic only.
- A module the active profile does not use has no health state.

A module whose files on disk need a newer runtime than this process
([01 §3.5](01-module-system.md#35-runtime-compatibility-meshminruntime)) has
a dependency-layer record that only a restart ends, so it is not recoverable:

| Graph result | Record |
| --- | --- |
| `held`: the earlier version keeps running | `degraded`, unless another finding already degrades the module or makes it unavailable. |
| `excluded`: the module is left out | `unavailable`. The record is published although no module instance exists. |

`fix_suggestion` is "Restart MESH to load it" when the MESH binary on disk
provides the revision and "Update MESH, then restart it" when it does not; the
record changes with the binary on disk and keeps its `since`.

### 5.2 How health is set

1. **Load-time probe.** After every graph commit a worker thread looks up the
   declared `dependencies.binaries` of each active module on `PATH`. A missing
   required binary makes the module `unavailable`; a missing optional one
   makes it `degraded`. One probe runs at a time and looks up at most 256
   binaries.
2. **Runtime reports.** A backend provider reports on itself:

   ```luau
   mesh.diagnostics.healthy()
   mesh.diagnostics.degraded(reason, { fix_suggestion = "...", features = { "seek" } })
   mesh.diagnostics.unavailable(reason, { fix_suggestion = "...", recoverable = true })
   ```

   `reason` is required for the last two and the details table is optional;
   unknown detail keys are errors. Text is cut at 512 bytes and at most 16
   feature names are kept. A provider may repeat its report on every poll:
   only a changed report leaves the provider's runtime. A report travels with
   the provider's state publications, in order, and applies only while the
   runtime that sent it is the interface's active one.
3. **Periodic re-check.** While a probed module is missing a required binary
   the probe runs again every 30 s; while only optional ones are missing,
   every 5 min. A shell whose modules have all their dependencies sets no
   timer. When a required binary returns, a provider that was not started for
   want of it is started under the ordinary supervision rules: a failing start
   is retried and quarantined like any other, a quarantined provider stays
   benched, and an interface another provider now serves is left alone.
   Script-reported and supervision states are not re-probed: the script
   reports its own recovery, and supervision restarts what it supervises.
   The committed graph keeps the binary findings it was built with
   (`missing_required_binary` and the provider and interface statuses that
   follow from it). The debug inspector's graph view and the automation
   module graph read those findings as the latest probe leaves them: a
   returned binary removes the module's finding and its consumers'
   `required_interface_unavailable`, and a lost one adds the provider's.
4. **Propagation.** Interface health = active provider health: the worst of
   the interface's lifecycle state, its provider's dependency layer and that
   provider's report. A frontend consuming `mesh.audio` from an `unavailable`
   backend sees the *interface* as unavailable; "no provider" and "broken
   provider" are one case.

An unavailable selected backend does not silently switch the shell to another
provider. The active profile remains deterministic and exposes the failure;
the user, distribution, or an explicitly configured policy service may choose
another provider. Failover after a provider exhausts its supervised restarts
is the one exception ([01 §8](01-module-system.md#8-module-lifecycle)). Providers advertise
supported optional contract features at registration; unsupported calls raise
`unsupported_operation`.

### 5.3 Where health is published

Scripts have no free-form event bus to subscribe to, so health uses the two
mechanisms they do have: interface state and interface events. Only changes
are published.

| What | Where |
| --- | --- |
| One interface's health | The `health` event of that interface, `require("mesh.audio").events.health`. Every interface has it without declaring it; the last one is replayed to a consumer that mounts later. Payload: `interface`, `provider_id` and the record fields. |
| One module's health | The `ModuleHealth` event of `mesh.diagnostics`, fired for every change of any module, including its return to `healthy`. Payload: `module_id`, `module_name` and the record fields. |
| Every interface's health | The `InterfaceHealth` event of `mesh.diagnostics`, with the same payload as `health`. |
| The current picture | `mesh.diagnostics` state: `modules` and `interfaces` hold the records that are not `healthy` (up to 50 each, unavailable first) and `unhealthy_count` the number of such modules. |

```luau
local audio = require("mesh.audio")
audio.events.health:on(function(h)
  service_available = h.state ~= "unavailable"
  health_reason = h.reason or ""
end)

local diagnostics = require("mesh.diagnostics")
diagnostics.events.ModuleHealth:on(function(h)
  if h.module_id == "@mesh/pipewire-audio" then provider_state = h.state end
end)
```

The Settings Diagnostics page lists `modules` with each record's reason,
missing dependencies and fix suggestion. `mesh.diagnostics` also publishes the
active issue records on change, each with a readable module name and a
one-line summary ([01 §5.4](01-module-system.md#54-core-provided-interfaces)):
the page lists them with their full detail and source path and can dismiss
one, and Glass notifications toast each new error with a "Details" action that
opens that page. A failed component shows a bounded card that names it and
points there (01 §8).

An optional interface with no provider still resolves: `require` returns a
proxy whose `available` reads `false`, whose fields read their contract
`default` (nil only for an optional `T?` field), and which has no event
deliveries. Check
`svc.available == false` instead of wrapping `require` in `pcall`. A required
interface whose provider is missing still raises from `require`.

### 5.4 Grain report

**Status: shipped** as `mesh-shell doctor --grain [--json]`; the rest of
`doctor` above remains target. The report reads every installed module's
manifest, enabled or not, and prints four measures of how the tree is cut:

| Section | What it counts |
| --- | --- |
| Modules with one consumer | UI, library and interface modules that exactly one other module imports (`mesh.uses.modules`) or, for an interface module, reads through its contract. Compositions are not counted as consumers; a module only one shell mounts appears in the next section. |
| UI modules by rooting compositions | For each UI module, the compositions whose `compose.roots` mount it, grouped by count with the lines of text in each group. Roots reached only through `extends`, slots or imports count as zero. |
| Capabilities | Median and maximum `uses.capabilities` of UI modules rooted by exactly one composition, and the ten widest requesters. |
| Domain interfaces read without the domain model | For each interface contract, the UI modules that declare it in `uses.interfaces` or `optionalInterfaces`, and how many of them do not import a module exporting that domain's `model` library (a library whose directory holds `model.luau`). |

The report is advisory and always exits 0. `--json` prints the same data for
scripts that compare runs.

### 5.5 Contract defaults

**Status: shipped** as `mesh-shell doctor --contracts [--json]`. It compiles
every installed interface contract and prints one warning per required state
field (not typed `T?`) that declares no `default`, since a consumer reads nil
for it before the first publication and when no provider is installed
([01 §4](01-module-system.md#4-interfaces)). Runtime metadata fields such as
`source_module` and `available`, which the runtime derives from provider
presence, are not listed. The command is advisory and always exits 0;
`--json` prints `{ interface, field, type }` records.

### 5.6 Runtime revisions

**Status: shipped** as `mesh-shell doctor --runtime [--json]`. It prints this
binary's runtime revision, the running shell's (asked over IPC; a shell from
before runtime revisions reports as predating them), whether the running shell
is older than the binary, and every installed module whose `mesh.minRuntime`
this binary cannot satisfy
([01 §3.5](01-module-system.md#35-runtime-compatibility-meshminruntime)). It
exits 1 when such a module exists, since only a MESH update fixes that.
`--json` prints `{ runtime_revision, running_revision, restart_needed,
modules: [{ module_id, required_revision, manifest }] }`.

`mesh install` and `mesh update` are run by the binary on disk. They refuse a
module that binary cannot run, and after a successful change they name each
module the running shell is too old for, with the restart command.
`mesh-shell version` prints the runtime revision; `version --json` is the
report a running shell reads from a replaced binary.

### 5.7 Accessibility

**Status: shipped** as `mesh-shell doctor --accessibility [profile...]
[--json]`: the accessibility check of [09 §6](09-accessibility.md#6-diagnostics)
over the named profiles, or all of them. It never touches a running shell.

### 5.8 Health report

**Status: shipped** as `mesh-shell doctor --health [--json]`. It asks the
running shell (`shell:health` on the control socket) for its health records
as of that turn and prints every module that is not healthy with its state,
reason, missing dependencies, features that do not work and fix suggestion,
then the interfaces those modules leave degraded or unavailable. `--json`
prints `{ active_modules, unhealthy_count, modules, interfaces }`, with the
records of [§5.3](#53-where-health-is-published): every unhealthy module,
unavailable first, and up to 50 interfaces.

It exits 1 when a module or interface is `unavailable` and 0 otherwise;
`degraded` is reported without failing. Health is the state of a running
shell, so without one the command says so and exits 1; a report computed from
the files alone waits for the install-time probe.

## 6. The module library

**Status: shipped**, except where marked. The public site is off until its
owner enables it (`docs/guides/publishing-modules.md`).

The library is an index of public Git repositories and a website built from it.
Authors keep their modules in their own repositories; the library stores no
packages and has no accounts.

### 6.1 Sources

`registry/sources/<name>.json` lists one repository, added by its owner in a
pull request:

```json
{ "repository": "https://github.com/alice/mesh-modules", "scopes": ["@alice"],
  "ref": "main", "paths": ["modules"] }
```

`repository` is a public `https://` URL. `ref` (default branch when absent) and
`paths` (the whole repository when absent) are optional. A scope belongs to one
repository, compared without case; `@mesh` belongs to MESH. `mesh-registry
check` enforces this.

### 6.2 The index

`mesh-registry build` reads each repository, finds module and bundle roots, and
writes `index.json` (`schemaVersion` 1) and the site. It hashes and copies
files and never runs module code. Discovery stops at a bundle root. Its
release lists only explicitly declared members and combines their external
requirements, capabilities and minimum runtime. Member directories do not
generate independent registry entries.

- A version names one commit, the module's directory and the content digest
  (§1.4) of that tree. **A published version never changes.** A build starts
  from the published index: files changed without a new `version` are reported
  and not published.
- A repository that cannot be read keeps its entries.
- Modules marked `"private": true`, outside the repository's scopes, over
  64 MiB, or with an invalid manifest are left out. `report.txt` says why.
- `latest` is the newest version that is not a prerelease, if there is one.
- Text and images come from strangers. READMEs are rendered with authored HTML
  as text, links only to `https://` and no images; screenshots are PNG, JPEG or
  WebP by content; pages load nothing from other hosts.

### 6.3 Installing by module id

`mesh install @alice/bar` reads the index at `MESH_REGISTRY` (a URL or file;
the public library by default) and keeps the last good copy for when it cannot
be reached. It then:

1. chooses the newest version of the module and of everything it requires that
   satisfies every range: `mesh.uses.modules`, theme `extends`, and what a
   composition extends, mounts, binds and starts. An installed module is never
   changed; one outside a needed range stops the install and is named;
2. prints the modules, their sources, programs and permissions, and any
   required interface nothing provides, with modules that would;
3. fetches each commit, and refuses a tree whose digest, name or version is not
   what the index recorded;
4. reviews every module's capabilities, then installs all of them in one
   transaction and one lock generation, or none.

Dependencies become available without joining the profile. `mesh update` moves
a library module to the index's `latest` through the gates in §1.3. The shell's
`mesh.packages.install` accepts the same library IDs and version ranges
at runtime revision 3. In a running shell a worker loads the configured
index, resolves dependencies and stages the reviewed transaction. Path
and Git installs and removals also use that worker. The shell publishes
the result through normal activation and rolls back a rejected candidate.
A concurrent package change is refused while the first write is pending.
Registry configuration and capability approval stay with the owner.

Runtime revision 4 exposes `mesh.packages` 1.5. Its asynchronous methods
require `service.packages.control`. The library UI in Settings → Modules is
an ordinary scripted component. The registry is contacted only on request.

| Method | Fields on a successful ticket result |
| --- | --- |
| `search(query, offset?, limit?)` | `packages` with module ID, description, kind, latest release and bundled flag, plus `total` and `next_offset`. Empty text browses the registry. Pages default to 24 and cap at 50. |
| `info(module_id)` | `module_id` and the registry's `package` metadata including all releases. |
| `plan_install(source)` | `steps` in installation order, `missing_interfaces` with provider suggestions for registry plans, and `review_id`. Each step includes the actual staged version, digest, source, revision, trust and requested permissions with privilege and required status. |
| `install(source, profile_id?, available_only?, allow_elevated?, allow_high?, review_id?)` | When supplied, `review_id` must match the freshly staged plan. Any change requires a new review. Privilege checks still apply. |

Registry responses include `stale` when a saved copy was used. A preview
stages and verifies the sources in a private transaction and discards it
without placing a module or granting permissions. Settings always supplies
the review ID and installs into the available inventory. Applying a module
to a profile is a separate action. Settings → Modules → Install from source
accepts local directories and Git references. Since runtime revision 6, a
bundle member's step has a `bundle` object with `name`, `version`, `digest`,
`directory` and optional `shell`. The review ID covers these fields.

The `operations` array exposes active work with `operation`, `phase`,
`completed` and `total`. Counts refer to fetched, verified module trees.
Zero total means the plan is still unknown. A caller can cancel its ticket
during staging. Ticket cancellation and shell shutdown interrupt waits for the
package and control-plane locks, active registry downloads and Git commands,
including helpers in the same process group. CLI lock acquisition stays blocking.
File copies and validation finish their current step before checking for
cancellation. A final check precedes live publication.
An already published change cannot be withdrawn through that ticket.

### 6.4 Trust

Being listed is not a review. The index protects against content changing after
publication and against one author taking another's scope; it does not vouch
for an author. Library modules carry the `community` trust tier.

- `mesh-shell sign <module-or-bundle-dir> --key-id <id> --key <private.der>` accepts
  an Ed25519 PKCS#8 DER private key outside the module. Use a regular file
  with owner-only permissions and no additional hard links. The command
  writes `module.sig` or `bundle.sig` atomically and prints the public key
  entry as JSON. Sign member modules first. Bundle and module signatures
  are assessed independently against the configured minimum tier. Removing
  the distribution's trust anchor blocks its members at graph load.
  Only the owner configures trusted keys. Signing never changes trust policy.
- Signing attaches at the module-directory boundary in `module.sig`, a
  detached Ed25519 signature over the canonical module id/version/digest
  payload. Root-graph `trustPolicy.keys` provide the local trust anchors, each
  a PEM `PUBLIC KEY` block holding an Ed25519 key. Every graph load verifies
  each signature again, inside the process; no external tool is needed;
  unsigned sources retain `local`/`community` tier behavior.
- Lock provenance carries a typed `trust` tier and optional detached
  `signature` record. The root graph's optional `trustPolicy.minimum` is
  enforced before activation and candidate graph review reports blocked tiers;
  candidate planning and graph activation verify signatures before accepting a
  `verified` tier. Distributing author keys through the library is a
  **Target**.
- Update flows must re-show capability diffs and require re-approval when a
  new version adds `elevated`/`high` capabilities.
