# Publishing modules and running the library

The contract is in [02 §6](../spec/02-installation.md#6-the-module-library).

## Publish a module

The site's own page has the full walkthrough
(`crates/tools/registry/site/publish.html`). In short:

1. Give `module.json` a scope you own, a `description`, `license`, `keywords`
   and `screenshots`, and state what each compositor needs in
   `mesh.compositors` ([01 §3.6](../spec/01-module-system.md#36-compositor-support-meshcompositors)).
2. Add `registry/sources/<you>.json` to this repository in a pull request.
3. To release, raise `version` and push to your own repository. The library
   rebuilds every four hours.

Check your repository before the pull request:

```sh
cargo run -p mesh-tools-registry -- build --sources <dir with your source file> --out /tmp/library
MESH_REGISTRY=/tmp/library/index.json mesh-shell install @you/module
```

## Preview the whole library

```sh
cargo run -p mesh-tools-registry -- build --local https://github.com/Kolby11/mesh=. --out target/library
python3 -m http.server --directory target/library
```

The pages read `index.json`, so they need a server; opening the files directly
does not work.

Cover images of the shipped desktops come from `tools/library-covers [name...]`.
It runs them in a headless session with drawn wallpapers, a fixed weather city
and made-up applications, so nothing of your machine is in the pictures. Do not
use screenshots of a real session.

## Turn on the public site

`.github/workflows/library.yml` builds and publishes it. It stays off until the
repository's owner

1. sets Settings → Pages → Source to **GitHub Actions**, and
2. adds the repository variable `MESH_LIBRARY` with the value `enabled`.

The site is then `https://<owner>.github.io/<repository>/`. `mesh-shell` reads
`https://kolby11.github.io/mesh/index.json` (`DEFAULT_REGISTRY`); change both
together.
