//! Theme colours for the library's previews, read from the theme's CSS as
//! text. Values the preview cannot resolve are left out.

use std::collections::BTreeMap;

/// Tokens the previews draw with.
pub const PREVIEW_TOKENS: &[&str] = &[
    "color-background",
    "color-surface",
    "color-surface-container",
    "color-surface-container-high",
    "color-on-surface",
    "color-on-surface-variant",
    "color-primary",
    "color-on-primary",
    "color-secondary",
    "color-tertiary",
    "color-outline",
    "color-outline-variant",
];

/// Custom properties of the unconditional `:root` rules of `css`, added over
/// `values`.
pub fn read_root_properties(css: &str, values: &mut BTreeMap<String, String>) {
    let css = strip_comments(css);
    let mut rest = css.as_str();
    while let Some(open) = rest.find('{') {
        let selector = rest[..open].rsplit([';', '}']).next().unwrap_or("").trim();
        let body = &rest[open + 1..];
        let end = matching_brace(body);
        if selector == ":root" {
            for declaration in body[..end].split(';') {
                if let Some((name, value)) = declaration.split_once(':')
                    && let Some(name) = name.trim().strip_prefix("--")
                {
                    values.insert(name.to_string(), value.trim().to_string());
                }
            }
        }
        rest = body.get(end + 1..).unwrap_or("");
    }
}

fn matching_brace(body: &str) -> usize {
    let mut depth = 1;
    for (index, byte) in body.bytes().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return index;
                }
            }
            _ => {}
        }
    }
    body.len()
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = match rest[start + 2..].find("*/") {
            Some(end) => &rest[start + 2 + end + 2..],
            None => "",
        };
    }
    out.push_str(rest);
    out
}

/// The preview tokens as `#rrggbb` or `#rrggbbaa`.
pub fn preview_colors(values: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    PREVIEW_TOKENS
        .iter()
        .filter_map(|token| {
            let [r, g, b, a] = resolve(values, values.get(*token)?, 0)?;
            let name = token.trim_start_matches("color-").to_string();
            Some((
                name,
                if a == 255 {
                    format!("#{r:02x}{g:02x}{b:02x}")
                } else {
                    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
                },
            ))
        })
        .collect()
}

fn resolve(values: &BTreeMap<String, String>, value: &str, depth: u8) -> Option<[u8; 4]> {
    if depth > 16 {
        return None;
    }
    let value = value.trim();
    if let Some(inner) = value.strip_prefix("var(").and_then(|v| v.strip_suffix(')')) {
        let (name, fallback) = match inner.split_once(',') {
            Some((name, fallback)) => (name, Some(fallback)),
            None => (inner, None),
        };
        return name
            .trim()
            .strip_prefix("--")
            .and_then(|name| values.get(name))
            .and_then(|value| resolve(values, value, depth + 1))
            .or_else(|| resolve(values, fallback?, depth + 1));
    }
    mesh_core_theme::css::parse_color_rgba(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_root_rules_win_and_references_resolve() {
        let mut values = BTreeMap::new();
        read_root_properties(
            ":root { --blue: #123456; --color-primary: var(--blue) }",
            &mut values,
        );
        read_root_properties(
            "/* :root { --blue: red } */ button { --blue: #fff; }\n\
             @context density(compact) { :root { --blue: #000; } }\n\
             :root { --blue: #654321; --color-surface: var(--none, #0102037f); \
             --color-outline: var(--color-outline); --color-tertiary: calc(1px) }",
            &mut values,
        );
        assert_eq!(
            preview_colors(&values),
            BTreeMap::from([
                ("primary".into(), "#654321".into()),
                ("surface".into(), "#0102037f".into()),
            ])
        );
    }

    #[test]
    fn unfinished_css_is_read_without_panicking() {
        for css in [":root {", ":root { --a", "/* ", "}{", ":root { --a: { }"] {
            read_root_properties(css, &mut BTreeMap::new());
        }
    }
}
