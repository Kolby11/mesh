//! Person-facing projections of diagnostic records.
//!
//! Issue messages are written for logs and the debug inspector: they name
//! instance keys, phases and containment policy. A placeholder card or a toast
//! needs the module in human terms and the one line that says what broke.

/// Maximum characters of a [`summarize_issue_message`] result, ellipsis
/// included. Sized to wrap to about three lines in a 420px card.
pub const MAX_ISSUE_SUMMARY_CHARS: usize = 160;

/// Wrapper prefixes the runtime puts in front of the underlying error. `*`
/// matches a quoted value or phase up to the next literal piece.
const WRAPPER_PREFIXES: &[&[&str]] = &[
    &["frontend runtime '", "*", "' failed during ", "*", ": "],
    &[
        "component runtime '",
        "*",
        "' failed for module '",
        "*",
        "' instance '",
        "*",
        "': ",
    ],
    &["component '", "*", "' script error: "],
    &["component '", "*", "' failed: "],
    &["script error in ", "*", ": "],
    &["script init failed: "],
    &["Luau error: "],
    &["runtime error: "],
    &["callback error: "],
];

/// Containment policy appended to recorded messages. Everything from the
/// marker on describes what the shell did, not what broke.
const POLICY_SUFFIXES: &[&str] = &[
    "; the failed work was contained",
    "; retaining the last-known-good",
];

const MAX_EXPRESSION_CHARS: usize = 40;

/// A person-facing name for a module id: the package name without its scope
/// or instance suffix, dashes and underscores as spaces, first letter in
/// upper case (`@mesh/glass-widgets#default` → `Glass widgets`).
pub fn readable_module_name(module_id: &str) -> String {
    let id = module_id.split('#').next().unwrap_or(module_id);
    let name = id.rsplit('/').next().unwrap_or(id);
    let words = name
        .split(['-', '_'])
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => module_id.to_string(),
    }
}

/// The one line of a diagnostic message that says what broke: the first line,
/// without runtime wrapper prefixes or containment policy, with absolute paths
/// shortened to their file name (keeping any `:line`), bounded to
/// [`MAX_ISSUE_SUMMARY_CHARS`]. The full message stays in the issue record.
pub fn summarize_issue_message(message: &str) -> String {
    let mut text = message.trim_start();
    if let Some(end) = text.find('\n') {
        text = &text[..end];
    }
    for suffix in POLICY_SUFFIXES {
        if let Some(end) = text.find(suffix) {
            text = &text[..end];
        }
    }

    let mut expression = None;
    if let Some((expr, rest)) = template_expression_failure(text) {
        expression = Some(expr);
        text = rest;
    }
    loop {
        let before = text.len();
        for pattern in WRAPPER_PREFIXES {
            if let Some(rest) = strip_pattern(text, pattern) {
                text = rest;
            }
        }
        if text.len() == before {
            break;
        }
    }

    let mut summary = shorten_paths(text.trim());
    if let Some(expression) = expression {
        summary = format!("{}: {summary}", bounded_chars(expression, MAX_EXPRESSION_CHARS));
    }
    if summary.is_empty() {
        summary = shorten_paths(message.lines().next().unwrap_or_default().trim());
    }
    bounded_chars(&summary, MAX_ISSUE_SUMMARY_CHARS)
}

/// `template expression '<expr>' failed for frontend runtime '<key>': <error>`
/// keeps the expression, which says where the failure is, and drops the key.
fn template_expression_failure(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix("template expression '")?;
    let marker = "' failed for frontend runtime '";
    let split = rest.find(marker)?;
    let expression = &rest[..split];
    let after = &rest[split + marker.len()..];
    let error = &after[after.find("': ")? + 3..];
    Some((expression, error))
}

fn strip_pattern<'a>(text: &'a str, pattern: &[&str]) -> Option<&'a str> {
    let mut rest = text;
    let mut pieces = pattern.iter().peekable();
    while let Some(piece) = pieces.next() {
        if *piece == "*" {
            let next = pieces.peek()?;
            let end = rest.find(*next)?;
            rest = &rest[end..];
        } else {
            rest = rest.strip_prefix(*piece)?;
        }
    }
    Some(rest)
}

/// Replaces each absolute path with its last component and unwraps Luau's
/// `[string "chunk"]` chunk names.
fn shorten_paths(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("[string \"") {
        out.push_str(&shorten_bare_paths(&rest[..start]));
        let after = &rest[start + "[string \"".len()..];
        match after.find("\"]") {
            Some(end) => {
                out.push_str(&shorten_bare_paths(&after[..end]));
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&shorten_bare_paths(&rest[start..]));
                rest = "";
            }
        }
    }
    out.push_str(&shorten_bare_paths(rest));
    out
}

fn shorten_bare_paths(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices().peekable();
    let mut previous: Option<char> = None;
    while let Some((index, ch)) = chars.next() {
        let starts_path = ch == '/'
            && previous.is_none_or(|previous| {
                previous.is_whitespace() || matches!(previous, '\'' | '"' | '(' | '[' | '`' | '=')
            });
        if !starts_path {
            out.push(ch);
            previous = Some(ch);
            continue;
        }
        let end = text[index..]
            .find(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | ')' | ']' | '`' | ','))
            .map_or(text.len(), |offset| index + offset);
        let path = &text[index..end];
        // `/a/b/file.luau:42:` keeps `file.luau:42:`; the line belongs to the file.
        let (file_part, line_part) = match path.find(':') {
            Some(colon) => path.split_at(colon),
            None => (path, ""),
        };
        let file = file_part.rsplit('/').next().unwrap_or(file_part);
        if file.is_empty() {
            out.push_str(path);
        } else {
            out.push_str(file);
            out.push_str(line_part);
        }
        while chars.peek().is_some_and(|(next, _)| *next < end) {
            chars.next();
        }
        previous = path.chars().last();
    }
    out
}

fn bounded_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut bounded = text
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect::<String>()
        .trim_end()
        .to_string();
    bounded.push('…');
    bounded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readable_names_drop_scope_instance_and_dashes() {
        assert_eq!(readable_module_name("@mesh/glass-widgets"), "Glass widgets");
        assert_eq!(
            readable_module_name("@mesh/glass-widgets#default"),
            "Glass widgets"
        );
        assert_eq!(readable_module_name("weather_card"), "Weather card");
        assert_eq!(readable_module_name("@acme/"), "@acme/");
    }

    #[test]
    fn runtime_failure_summary_is_the_underlying_error() {
        let message = "frontend runtime '@mesh/glass-widgets#default' failed during render: \
            component '@mesh/glass-widgets' script error: script init failed: runtime error: \
            [string \"/home/user/projects/mesh/modules/frontend/glass-widgets/src/main.mesh\"]:42: \
            attempt to index nil with 'title'\nstack traceback:\n\t[C]: in ?; the failed work was \
            contained and the last successful tree or a bounded error placeholder is retained";
        assert_eq!(
            summarize_issue_message(message),
            "main.mesh:42: attempt to index nil with 'title'"
        );
    }

    #[test]
    fn template_failure_summary_keeps_the_expression() {
        let message = "template expression 'weather.now.temp' failed for frontend runtime \
            '@mesh/glass-widgets#default': attempt to index nil with 'temp'; retaining the \
            last-known-good tree or showing a bounded error placeholder until the expression recovers";
        assert_eq!(
            summarize_issue_message(message),
            "weather.now.temp: attempt to index nil with 'temp'"
        );
    }

    #[test]
    fn plain_messages_shorten_paths_and_stay_bounded() {
        assert_eq!(
            summarize_issue_message("cannot read /home/user/.config/mesh/theme.css (missing)"),
            "cannot read theme.css (missing)"
        );
        assert_eq!(
            summarize_issue_message("missing embedded module '@mesh/clock'"),
            "missing embedded module '@mesh/clock'"
        );
        let long = summarize_issue_message(&"x ".repeat(400));
        assert_eq!(long.chars().count(), MAX_ISSUE_SUMMARY_CHARS);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn collector_runtime_wrapper_is_stripped() {
        let message = "component runtime 'tick' failed for module '@mesh/clock' instance 'bar': \
            boom; the failed work was contained";
        assert_eq!(summarize_issue_message(message), "boom");
    }
}
