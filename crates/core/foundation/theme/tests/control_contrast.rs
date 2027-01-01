use mesh_core_theme::{ThemeCatalog, ThemePackDescriptor, css::parse_color_rgba};
use serde_json::Value;
use std::{fs, path::Path};

/// The shipped theme catalog, read the way the graph reads it, so derived
/// themes load composed over the themes they extend.
fn shipped_catalog() -> ThemeCatalog {
    let packs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../modules/themes");
    let mut descriptors = Vec::new();
    for entry in fs::read_dir(packs).unwrap() {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let manifest: Value =
            serde_json::from_slice(&fs::read(path.join("module.json")).unwrap()).unwrap();
        let module = manifest["name"].as_str().unwrap();
        for pack in manifest["mesh"]["contributes"]["themes"].as_array().unwrap() {
            let id = pack["id"].as_str().unwrap();
            let modes = pack["modes"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(mode, file)| (mode.clone(), file.as_str().unwrap().to_string()));
            descriptors.push(
                ThemePackDescriptor::new(
                    format!("{module}:{id}"),
                    module,
                    id,
                    None,
                    &path,
                    modes,
                    pack["default_mode"].as_str().map(str::to_owned),
                )
                .unwrap()
                .with_extends(pack["extends"].as_str().map(str::to_owned))
                .unwrap(),
            );
        }
    }
    ThemeCatalog::from_descriptors(descriptors).unwrap()
}

fn composite(foreground: [u8; 4], backdrop: [f64; 3]) -> [f64; 3] {
    let alpha = f64::from(foreground[3]) / 255.0;
    std::array::from_fn(|i| f64::from(foreground[i]) / 255.0 * alpha + backdrop[i] * (1.0 - alpha))
}

fn luminance(rgb: [f64; 3]) -> f64 {
    let [r, g, b] = rgb.map(|channel| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn contrast(foreground: [u8; 4], background: [f64; 3]) -> f64 {
    let fg = luminance(composite(foreground, background));
    let bg = luminance(background);
    (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05)
}

/// The colors a background paints: itself, or every stop of a linear gradient
/// of hex colors.
fn fills(background: &str) -> Vec<String> {
    let Some(stops) =
        background.strip_prefix("linear-gradient(").and_then(|rest| rest.strip_suffix(')'))
    else {
        return vec![background.to_owned()];
    };
    stops
        .split(',')
        .map(str::trim)
        .filter(|stop| stop.starts_with('#'))
        .map(|stop| stop.split_whitespace().next().unwrap().to_owned())
        .collect()
}

#[test]
fn shipped_controls_are_legible_on_the_theme_surface() {
    let catalog = shipped_catalog();
    let mut failures = Vec::new();
    for descriptor in catalog.iter() {
        let id = descriptor.local_id.as_str();
        {
            for mode in descriptor.modes.keys() {
                let theme = catalog.load_pack(&descriptor.id, mode).unwrap();
                let resolve = |raw: &str| {
                    let value = theme.resolve_token_references(raw).unwrap();
                    parse_color_rgba(&value)
                        .unwrap_or_else(|| panic!("{id}/{mode}: invalid color {value}"))
                };
                let backdrop = composite(resolve("var(--color-background)"), [0.0; 3]);
                let surface = composite(resolve("var(--color-surface)"), backdrop);
                let highlight = composite(resolve("var(--color-selection-background)"), surface);
                let selected_text =
                    contrast(resolve("var(--color-selection-foreground)"), highlight);
                if selected_text < 4.5 {
                    failures.push(format!("{id}/{mode} selected text: {selected_text:.2}"));
                }
                let base_ink = theme
                    .component_defaults("base")
                    .unwrap()
                    .get("color")
                    .unwrap();
                for tag in ["input", "button"] {
                    let defaults = theme.component_defaults(tag).unwrap();
                    let ink = defaults.get("color").unwrap_or(base_ink);
                    let fills = fills(
                        &theme
                            .resolve_token_references(defaults.get("background").unwrap())
                            .unwrap(),
                    )
                    .iter()
                    .map(|stop| composite(resolve(stop), surface))
                    .collect::<Vec<_>>();
                    let fill = fills[0];
                    let text = fills
                        .iter()
                        .map(|fill| contrast(resolve(ink), *fill))
                        .fold(f64::INFINITY, f64::min);
                    if text < 4.5 {
                        failures.push(format!("{id}/{mode} {tag} text: {text:.2}"));
                    }
                    if tag == "input" {
                        let edge = contrast(resolve(defaults.get("border-color").unwrap()), fill);
                        if edge < 3.0 {
                            failures.push(format!("{id}/{mode} input outline: {edge:.2}"));
                        }
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn bubblegum_accents_contrast_with_light_surfaces_and_filled_controls() {
    let theme = shipped_catalog()
        .load_pack("@bubblegum/theme:bubblegum", "light")
        .unwrap();
    let resolve = |role: &str| {
        let value = theme
            .resolve_token_references(&format!("var(--color-{role})"))
            .unwrap();
        parse_color_rgba(&value).unwrap()
    };
    let check = |ink: &str, fill: &str| {
        let ratio = contrast(resolve(ink), composite(resolve(fill), [1.0; 3]));
        assert!(ratio >= 4.5, "{ink} on {fill}: {ratio:.2}");
    };
    for accent in ["primary", "secondary", "tertiary", "link"] {
        for surface in [
            "surface-container-lowest",
            "surface",
            "surface-container",
            "surface-container-high",
            "surface-container-highest",
            "primary-container",
            "primary-fixed-dim",
        ] {
            check(accent, surface);
        }
        check(&format!("on-{accent}"), accent);
    }
    for accent in ["primary", "secondary"] {
        let fill = format!("{accent}-fixed-dim");
        check(&format!("on-{accent}-fixed"), &fill);
        check(&fill, "inverse-surface");
    }
}

/// Every text role on the surface it is meant for (WCAG 2.1 AA: 4.5:1), and
/// the focus ring on the surfaces it is drawn over (3:1).
#[test]
fn shipped_token_pairs_meet_wcag_aa() {
    const PAIRS: &[(&str, &str, f64)] = &[
        ("on-background", "background", 4.5),
        ("on-surface", "surface", 4.5),
        ("on-surface", "surface-container", 4.5),
        ("on-surface", "surface-container-high", 4.5),
        ("on-surface-variant", "surface", 4.5),
        ("on-surface-variant", "surface-container", 4.5),
        ("on-primary", "primary", 4.5),
        ("on-primary-container", "primary-container", 4.5),
        ("on-secondary", "secondary", 4.5),
        ("on-secondary-container", "secondary-container", 4.5),
        ("on-tertiary", "tertiary", 4.5),
        ("on-error", "error", 4.5),
        ("on-error-container", "error-container", 4.5),
        ("on-success", "success", 4.5),
        ("on-warning", "warning", 4.5),
        ("on-info", "info", 4.5),
        ("link", "surface", 4.5),
        ("focus-ring", "surface", 3.0),
        ("focus-ring", "surface-container", 3.0),
    ];
    let catalog = shipped_catalog();
    let mut failures = Vec::new();
    for descriptor in catalog.iter() {
        for mode in descriptor.modes.keys() {
            let theme = catalog.load_pack(&descriptor.id, mode).unwrap();
            let resolve = |role: &str| {
                let value = theme
                    .resolve_token_references(&format!("var(--color-{role}, var(--color-primary))"))
                    .unwrap();
                parse_color_rgba(&value)
            };
            let Some(background) = resolve("background") else {
                continue;
            };
            let backdrop = composite(background, [0.0; 3]);
            for &(ink, fill, needed) in PAIRS {
                let (Some(ink_color), Some(fill_color)) = (resolve(ink), resolve(fill)) else {
                    continue;
                };
                let ratio = contrast(ink_color, composite(fill_color, backdrop));
                if ratio < needed {
                    failures.push(format!(
                        "{}/{mode} {ink} on {fill}: {ratio:.2} (needs {needed})",
                        descriptor.local_id
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
