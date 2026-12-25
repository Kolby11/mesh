//! README rendering. The text is somebody else's, so the output holds only
//! elements the renderer writes itself and links to `https://` pages.

use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, TagEnd, html};

pub const MAX_README_BYTES: u64 = 256 * 1024;

/// Render `markdown` as HTML. `base` is the web page of the module's
/// directory, which relative links are resolved against.
pub fn render(markdown: &str, base: &str) -> String {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut open_links = Vec::new();
    let events = Parser::new_ext(markdown, options).filter_map(|event| {
        Some(match event {
            Event::Html(text) | Event::InlineHtml(text) => Event::Text(text),
            // Images would let an author's server log every reader; the text
            // stays, as a link to the picture.
            Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) => {
                let nested = !open_links.is_empty();
                let target = (!nested).then(|| safe_link(&dest_url, base)).flatten();
                open_links.push(target.is_some());
                let target = target?;
                Event::Html(CowStr::from(format!(
                    "<a href=\"{}\" rel=\"nofollow noopener\">",
                    escape(&target)
                )))
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                if !open_links.pop().unwrap_or(false) {
                    return None;
                }
                Event::Html(CowStr::from("</a>"))
            }
            // The page has its own title.
            Event::Start(Tag::Heading { level, .. }) => Event::Start(Tag::Heading {
                level: lower(level),
                id: None,
                classes: Vec::new(),
                attrs: Vec::new(),
            }),
            Event::End(TagEnd::Heading(level)) => Event::End(TagEnd::Heading(lower(level))),
            other => other,
        })
    });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out
}

fn lower(level: pulldown_cmark::HeadingLevel) -> pulldown_cmark::HeadingLevel {
    use pulldown_cmark::HeadingLevel::*;
    match level {
        H1 => H2,
        H2 => H3,
        H3 => H4,
        H4 => H5,
        H5 | H6 => H6,
    }
}

fn safe_link(target: &str, base: &str) -> Option<String> {
    if target.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    if target.starts_with("https://") {
        return Some(target.into());
    }
    let relative = !target.is_empty()
        && !target.starts_with(['/', '#', '\\'])
        && !target.split(['/', '?', '#']).next()?.contains(':');
    relative.then(|| format!("{base}/{}", target.trim_start_matches("./")))
}

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authored_html_and_script_links_never_reach_the_page() {
        let html = render(
            "# Hi <script>alert(1)</script>\n\n<img src=x onerror=alert(1)>\n\n\
             [a](javascript:alert(1)) [b](data:text/html,x) [c](//evil.example) \
             ![shot](https://example.org/s.png) [d](https://example.org/\"onclick=x)",
            "https://example.org/repo",
        );
        assert!(!html.contains("<script"), "{html}");
        assert!(!html.contains("<img"), "{html}");
        assert!(!html.contains("javascript:"), "{html}");
        assert!(!html.contains("data:"), "{html}");
        assert!(!html.contains("evil.example"), "{html}");
        assert!(!html.contains("\"onclick"), "{html}");
        assert!(
            html.contains(
                "<a href=\"https://example.org/s.png\" rel=\"nofollow noopener\">shot</a>"
            )
        );
        assert!(html.contains("<h2>Hi"));
    }

    #[test]
    fn relative_links_point_into_the_repository() {
        let html = render(
            "[guide](./docs/a.md) [![x](i.png)](b.md)",
            "https://example.org/r/m",
        );
        assert!(html.contains("https://example.org/r/m/docs/a.md"), "{html}");
        assert_eq!(html.matches("<a ").count(), 2, "{html}");
        assert_eq!(html.matches("</a>").count(), 2, "{html}");
    }
}
