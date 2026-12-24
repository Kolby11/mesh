# Google Material Symbols Rounded

The bundled variable font and codepoint data come from Google's
[`material-design-icons`](https://github.com/google/material-design-icons)
repository at commit `819d78680a849ceef4c78f863d8753e3160b7c89`.

- Font: `variablefont/MaterialSymbolsRounded[FILL,GRAD,opsz,wght].ttf`
- Codepoints: `variablefont/MaterialSymbolsRounded[FILL,GRAD,opsz,wght].codepoints`
- License: Apache License 2.0, copied to `LICENSE.google-material-icons`
- Upstream font SHA-256: `82df1d78ab3e447c7e22957747d91784b675f7a85926016215b1ee7bffc05a5b`
- Codepoints SHA-256: `f61825e9564ed6b29298b9cbd5cde3ad2f9b706229243f4de367708bd0e09993`
- Bundled font SHA-256: `2cd5b249fc20dc76af0a3a4402ebe4ed8893688438d15c9fd1bf06179618cbe5`
  (modified by MESH, see below)

Run the fetch script from this directory to reproduce the vendored assets from
the pinned upstream commit:

```sh
nix shell nixpkgs#python3Packages.fonttools -c ./fetch-codepoints.sh
```

## Changes to the font

The upstream file (15,073,268 bytes) is reduced to 10,295,928 bytes with
fontTools 4.60.1:

```sh
pyftsubset upstream.ttf --unicodes='*' --layout-features= --notdef-outline \
  --name-IDs='*' --no-glyph-names --output-file=assets/MaterialSymbolsRounded.ttf
```

Every codepoint, its outline and its variation data are kept, along with the
full `FILL`, `GRAD`, `opsz` and `wght` ranges, so `module.json` can map any name
in `codepoints.json`. Removed:

- the 2,583 `.fill` alternate glyphs, which only an OpenType `rclt`
  substitution can reach. MESH draws the glyph mapped to the codepoint and
  applies `FILL` as an axis;
- the `rlig` ligatures that turn typed names into icons, and glyph names. MESH
  resolves names through `codepoints.json`.

Use the upstream file if a program needs those features.
