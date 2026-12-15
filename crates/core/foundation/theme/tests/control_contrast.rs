use mesh_core_theme::{ThemeSourceHandle, css::parse_color_rgba, load_theme_from_source};
use serde_json::Value;
use std::{fs, path::Path};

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

#[test]
fn shipped_controls_are_legible_on_the_theme_surface() {
    let packs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../modules/themes");
    let mut failures = Vec::new();
    for entry in fs::read_dir(packs).unwrap() {
        let path = entry.unwrap().path();
        if !path.is_dir() {
            continue;
        }
        let manifest: Value =
            serde_json::from_slice(&fs::read(path.join("module.json")).unwrap()).unwrap();
        for pack in manifest["mesh"]["contributes"]["themes"]
            .as_array()
            .unwrap()
        {
            let id = pack["id"].as_str().unwrap();
            for (mode, file) in pack["modes"].as_object().unwrap() {
                let source = ThemeSourceHandle::new(&path, file.as_str().unwrap()).unwrap();
                let theme = load_theme_from_source(&source, id, id).unwrap();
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
                    let fill = composite(resolve(defaults.get("background").unwrap()), surface);
                    let text = contrast(resolve(ink), fill);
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
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../modules/themes/bubblegum");
    let source = ThemeSourceHandle::new(&path, "theme.css").unwrap();
    let theme = load_theme_from_source(&source, "bubblegum", "Bubblegum").unwrap();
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
