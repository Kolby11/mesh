# MESH Shell CSS Style Profile

MESH shell CSS is the bounded CSS-like style profile for XML/.mesh surfaces. It is not arbitrary HTML/CSS/DOM/browser compatibility. The parser accepts a focused authoring subset, `StyleResolver` resolves values against `mesh-core-theme` and local custom properties, layout consumes layout fields, and render/display-list code consumes backend-neutral visual fields.

Unsupported properties produce style diagnostics or parser errors instead of hidden browser-style fallback behavior. The executable source of truth for property support lives next to `supported_css_properties()` in `crates/core/ui/elements/src/style/types.rs`.

## Status Vocabulary

| Status | Meaning |
|---|---|
| implemented | Parsed/resolved by the current MESH style path and represented in backend-neutral style/render data where applicable. |
| diagnostic-only | Recognized as an author-facing compatibility case, but not accepted as supported shell CSS. Authors should get diagnostics or no support claim. |
| deferred | Represented or under consideration, but not part of the current author contract. |
| out-of-scope | Browser/Web platform behavior that MESH does not intend to implement for shell CSS. |

## Support Matrix

| Category | Status | Profile |
|---|---|---|
| color | implemented | `background`, `background-color`, and `color` resolve from literals, local variables, and theme tokens into `ComputedStyle` colors. `currentColor` is accepted by `color`, `background`, `background-color`, gradient stops, the border color properties and shorthands, `outline`/`outline-color`, `box-shadow` and `text-shadow`, directly or through a local variable or theme token; it resolves against the using element's own or inherited `color` and follows it through restyles and `color` transitions. `color: currentColor` is the inherited color, like `color: inherit`. A `border` or `border-<side>` shorthand that names a line style but no color, and a `box-shadow` layer with no color, use `currentColor`. It is not accepted inside color functions such as `color-mix()` ([04 §12](spec/04-styling.md#12-background-gradients-and-box-shadows)). |
| size | implemented | `width`, `height`, `min-width`, `max-width`, `min-height`, and `max-height` feed retained layout dimensions. All six accept lengths, percentages, `auto`, `fit-content` and the font-relative units `em`, `ch` and `ex`; the four `min-`/`max-` properties also accept `none`. An `input` with `height: auto` is at least one line of its text tall (`font-size` × `line-height`, plus its padding and border); a larger `min-height` or an explicit `height` replaces that. |
| spacing | implemented | `padding`, `padding-*`, `padding-x`, `padding-y`, `padding-inline`, `padding-block`, `margin`, `margin-*`, `margin-x`, `margin-y`, `margin-inline`, and `margin-block` resolve into edge values. |
| border | implemented | `border`, `border-color`, `border-*-color`, `border-width`, `border-*-width`, and the side shorthands `border-top`, `border-right`, `border-bottom` and `border-left` resolve into backend-neutral per-side border color and width fields. `border-color` takes one to four colors in `top right bottom left` order; a side shorthand sets only its side's width and color. Sides with different colors meet along a mitre from the outer corner through the padding-box corner, including across a rounded corner; a zero-width or transparent side draws nothing. A border whose visible sides share one color is drawn as a single ring. |
| border | diagnostic-only | Browser-specific `border-style` is not part of the executable supported-property list; practical shell border shorthands accept solid-style syntax as a compatibility parse detail. |
| radius | implemented | `border-radius` and corner-specific radius properties resolve into `Corners`; `corner-shape` (`round`, `scoop`) and its per-corner longhands resolve into `CornerShapes` ([04 §12.1](spec/04-styling.md#121-corner-shapes-corner-shape)). |
| opacity | implemented | `opacity` resolves into a numeric style field and remains backend-neutral. |
| transform | implemented | `transform` parses the supported MESH transform subset. Translation is the current reliable visual/hit-test path; broader transform painting remains bounded by later painter work. |
| transform | deferred | `transform-origin` is tracked in the matrix because it is accepted by the current support list, but full origin-aware painting is not a Phase 52 promise. |
| shadow | implemented | `box-shadow` parses and resolves into backend-neutral shadow data. Skia-backed shadow execution belongs to a later painter phase. |
| shadow | implemented | `text-shadow` takes `none` or comma-separated `offset-x offset-y [blur] [color]` layers whose color comes from a literal, a local variable or theme token, or `currentColor` (the default). It inherits, paints beneath the glyphs of `text` elements on the CPU and GPU paths, past the element box, and widens damage by its offset and blur. A `text-shadow` transition or keyframe interpolates the first layer. Inputs and tooltips do not paint it ([04 §12](spec/04-styling.md#12-background-gradients-and-box-shadows)). |
| filter | implemented | `filter: blur()` executes as a real subtree layer: the element and its descendants rasterize into one offscreen, blur as a unit, and spill past the element box ([spec 04 §9](spec/04-styling.md)). Quality is `shell.render.blur`. `backdrop-filter` becomes compositor blur regions (`ext-background-effect-v1`, else `org_kde_kwin_blur`); with neither, it blurs MESH's own content beneath the element ([spec 04 §10](spec/04-styling.md)). |
| backdrop refraction | implemented | `backdrop-filter: blur() refract(<depth> [<edge>]) dispersion() saturate() brightness()` paints the shell backdrop image (`shell.render.backdrop.image`) refracted at the element's rim through a Skia runtime shader ([spec 04 §11](spec/04-styling.md)). `exclusive-zone: ignore` and a `height: 100%` top/bottom root make a full-output wallpaper surface. |
| compositing | implemented | `mix-blend-mode` (`normal`, `multiply`, `screen`) resolves into `ComputedStyle` and is applied by the Skia painter when compositing an element's background fill with the backdrop. |
| mask | implemented | `mask-image` (`none`, one `linear-gradient(...)` or one `radial-gradient(...)`) masks an element and its descendants as one group by the stops' alpha over its border box; stop positions take percentages, `px` lengths and `calc(<percentage> ± <length>)`. `scroll-fade: <length>` fades a scroll container's edges only where content is scrolled past them. Image masks, mask layers and the `mask-*` longhands are not supported ([04 §12.4](spec/04-styling.md#124-alpha-masks-mask-image-scroll-fade)). |
| image | implemented | `background-image: url(...)` resolves module-relative image paths and lowers them to painter image commands; unsupported forms diagnose. `background-size` (`auto`, `cover`, `contain`, one or two lengths or percentages) and `background-repeat` (`repeat`, `no-repeat`, `repeat-x`, `repeat-y`, `space`, `round`, one or two keywords) lay out images and gradients as in CSS, with tiles anchored at the box's top-left corner. The initial `auto` draws an image at its own size, so a full-box image needs `background-size: 100% 100%` or `cover`. The `background` shorthand resets both and does not accept them; there is no `background-position`, `background-origin`, `background-clip` or multi-layer background ([04 §12](spec/04-styling.md#12-background-gradients-and-box-shadows)). |
| gradient | implemented | `linear-gradient(...)` (any direction/angle, multi-stop, positioned percentage stops) and `radial-gradient(...)` (shape/extent keywords, `at` position) resolve into backend-neutral gradient data and painter commands; the plain `to bottom` evenly spaced form keeps its compact legacy lowering ([04 §12](spec/04-styling.md)). |
| color interpolation | implemented | `color-interpolation-method` (`auto`, `in srgb`, `in oklab`, `in oklch [shorter\|longer\|increasing\|decreasing hue]`) selects the space color transitions and keyframes mix in; `linear-gradient()` and `radial-gradient()` take the same method inline. MESH-specific as a property; output stays sRGB ([04 §12.5](spec/04-styling.md#125-color-interpolation-color-interpolation-method)). |
| animation | implemented | `animation` and its longhands store constrained animation metadata. Keyframes are percentage-only and limited to transition-safe visual properties. |
| transition | implemented | `transition` and its longhands store constrained transition metadata for supported visual properties. |
| layout | implemented | `display`, `visibility`, flex properties, `aspect-ratio`, `gap`, `row-gap`, `column-gap`, `gap-x`, positioning, `inset`, and `z-index` feed retained layout/render state. Insets (`top`, `right`, `bottom`, `left`, `inset`) accept lengths and percentages of the containing block, measured from its padding box. The gap properties also accept `em`, resolved against the node's own (possibly inherited) font size; no other length accepts `em`. A gap in `em` takes the target font size at once while `font-size` transitions. An embedded component's root is a flex item of the element containing the component, so its flex-item properties and percentage sizes act there ([03 §2.2](spec/03-components.md#22-an-embedded-components-root-is-the-parents-flex-item)). |
| interaction | implemented | `pointer-events` (`auto`, `none`) and `cursor` (CSS keywords) are inherited; hit testing skips `none` targets and the shell shows the target's cursor through `wp_cursor_shape_v1` ([04 §6.1](spec/04-styling.md#pointer-targets-pointer-events-cursor)). |
| layout | out-of-scope | CSS Grid, floats, multicolumn layout, browser box model modes, full media queries, and arbitrary layout algorithms are not MESH shell CSS. |
| font | implemented | `font`, `font-family`, `font-size`, `font-weight`, `font-style`, `line-height`, `letter-spacing`, `text-transform`, `font-feature-settings`, `font-size-adjust`, `text-align`, `text-overflow`, `white-space` (`normal`, `nowrap`), `line-clamp` (alias `-webkit-line-clamp`), and text `direction` resolve into text style fields. Text wraps at its width, including its own `max-width` inside content-sized containers. `text-overflow: ellipsis` keeps the text to one line ending in an ellipsis; `line-clamp: N` wraps it to at most N lines (fewer when the box is shorter) and ends the last kept line in an ellipsis. `color`, `font-family`, `font-size`, `font-weight`, `font-style`, `line-height`, `letter-spacing`, `text-transform`, `font-feature-settings`, `font-size-adjust`, `text-align`, `direction` and `text-shadow` inherit from the parent unless the node sets them. `text-transform` (`none`, `uppercase`, `lowercase`, `capitalize`) changes the string that is shaped, so it changes the measured width. `font-feature-settings` takes quoted OpenType tags (`"tnum"`, `"tnum", "zero"`, `"liga" 0`); a `font-features` attribute on the element wins over it. `letter-spacing` takes px, `em`, `ch` and `ex`. Units, metrics and spacing rules: [06 §3.1](spec/06-fonts.md#31-metrics-measures-and-spacing). Text is centred vertically in its content box and clipped to its box; a line taller than the content box moves up into the top padding until its descenders fit, where CSS would let it overflow. |
| font | out-of-scope | Browser text-flow controls such as `text-wrap` and `word-break`, and `white-space` values other than `normal` and `nowrap`, are not part of the bounded profile. |
| selectors | implemented | Universal, tag, class, ID, compound selectors, selector lists, and the supported state pseudo-classes participate in style matching. Component `<style>` blocks also accept descendant (`.a .b`) and child (`.a > .b`) combinators; theme stylesheets and `@module` blocks do not ([04 §6.1](spec/04-styling.md#61-selector-support--cascade-order)). |
| selectors | out-of-scope | Sibling, attribute, relational (`:has()`) and structural pseudo-class selectors, and pseudo-elements other than native control parts, are outside MESH shell CSS. |
| theme variables | implemented | `var(--...)` resolves through local custom properties first, then through `mesh-core-theme` for supported declaration values. |
| custom properties | implemented | CSS custom properties beginning with `--` are local variables resolved by `StyleResolver`; theme CSS also compiles root custom properties into design tokens. A cycle, a reference chain deeper than 64 levels, or more than 4,096 references resolved for one value falls back to the reference's fallback when it has one. |

## Practical Syntax

Shorthands are practical shell shorthands rather than full browser-compatible shorthands:

```css
.card {
    --surface: var(--color-surface);
    background: var(--surface);
    padding: var(--spacing-md);
    margin: 4px 8px;
    border: 1px solid var(--color-outline);
    border-radius: var(--radius-md);
    display: flex;
    flex-direction: column;
    gap: 6px;
    overflow: hidden;
    transition: background-color var(--animation-duration-short) var(--animation-curves-bezier-standard),
                border-color var(--animation-duration-short) var(--animation-curves-bezier-standard);
    animation: pulse 250ms ease-in-out 50ms 2 alternate both paused;
}
```

`transition-timing-function` accepts `linear`, `ease`, `ease-in`, `ease-out`, `ease-in-out`, and `cubic-bezier(x1, y1, x2, y2)`.

Every entry of a comma-separated `transition` runs on its own timeline, with its own duration, delay, and easing. The `transition-*` longhands also accept comma-separated lists: the property list determines the entry count, shorter timing lists repeat, and longer timing lists are truncated. Where two entries name the same property, the later one wins it.

Icon transitions also accept `--icon-fill`, `--icon-weight`, `--icon-grade`, and
`--icon-optical-size`. See [icon axes](spec/05-icons.md#7-variable-axes--style-tokens).

The current shell animator interpolates this practical visual set:

- `background` / `background-color`
- `border-color` and `border-<side>-color`
- `border-radius`
- `border-width`
- `color`
- `opacity`
- `width`
- `height`
- `padding`
- `margin`
- `transform`

`@keyframes` supports numeric percentage stops over its validated visual property set. `from` and `to` aliases are rejected. Unsupported keyframe properties reject the keyframes rule. Keyframe stop values do not support `var(...)` in this release. A stop may also declare `animation-timing-function`; its validated easing applies to the segment starting at that stop.

## Tokens And Custom Properties

Theme variables are first-class MESH theme values:

```css
.surface {
    background: var(--color-surface);
    padding: var(--spacing-md);
}
```

Theme variable resolution belongs to `mesh-core-theme` and `StyleResolver`. Values can be full declaration values or embedded in practical literals such as `border: 1px solid var(--color-outline)`.

CSS custom properties are local variables:

```css
.surface {
    --surface: var(--color-surface);
    background: var(--surface);
}
```

Custom properties are not theme tokens, are not exported to the theme registry, and are not a full browser cascade or inheritance model.

## Explicit Browser CSS Exclusions

These examples are out-of-scope browser CSS and must not be documented or tested as implemented MESH shell CSS:

- `grid-template-columns`
- `float`
- `container-type`
- `text-wrap`
- arbitrary HTML elements, DOM APIs, generated content, full media queries, and browser layout compatibility modes

Component `<style>` blocks accept three at-rules: `@keyframes`, `@container` and the MESH-specific `@context (key: value) [and (key: value)]…`, which gates rules on the node's inherited context set ([04 §6.1](spec/04-styling.md#context-rules-context)). `@media` and every other at-rule are rejected by the component parser. Unsupported declaration names flow through style diagnostics.

## Backend boundary

Style profile data must stay backend-neutral. Skia belongs behind the painter backend boundary, not in style/profile structs, retained display-list data, or public author-facing style APIs.
