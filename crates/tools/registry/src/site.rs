//! Writes the website: static files that work from any directory of any host.

use crate::crawl::Library;
use crate::readme::escape;
use mesh_core_module::package::RegistryPackage;
use std::fs;
use std::io;
use std::path::Path;

const STYLE: &str = include_str!("../site/library.css");
const SCRIPT: &str = include_str!("../site/library.js");
const PUBLISH: &str = include_str!("../site/publish.html");

/// Nothing on a page may load or run anything but the site's own files, so
/// text that slipped past escaping still could not act.
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
                      connect-src 'self'; base-uri 'none'; form-action 'none'";

struct Page<'a> {
    title: &'a str,
    description: &'a str,
    /// Path from the page back to the site's root, ending in `/` or empty.
    root: &'a str,
    /// Absolute URL of the preview image.
    image: Option<String>,
    body: &'a str,
}

pub fn write(library: &Library, url: Option<&str>, out: &Path) -> io::Result<()> {
    // Built beside the target, so a failed build leaves the last one alone.
    let name = out.file_name().unwrap_or_default().to_string_lossy();
    let pending = out.with_file_name(format!(".{name}.new"));
    if pending.exists() {
        fs::remove_dir_all(&pending)?;
    }
    fs::create_dir_all(&pending)?;
    let put = |path: &str, content: &[u8]| {
        let path = pending.join(path);
        fs::create_dir_all(path.parent().expect("site files have a directory"))?;
        fs::write(path, content)
    };

    put("index.json", &serde_json::to_vec(&library.index)?)?;
    put("library.css", STYLE.as_bytes())?;
    put("library.js", SCRIPT.as_bytes())?;
    // GitHub Pages would otherwise drop files its site generator reserves.
    put(".nojekyll", b"")?;
    let report = library.notes.join("\n") + "\n";
    put("report.txt", report.as_bytes())?;
    for (path, image) in &library.images {
        put(path, image)?;
    }
    put(
        "index.html",
        page(&Page {
            title: "MESH library",
            description: "Desktops, themes and parts for the MESH shell.",
            root: "",
            image: None,
            body: "<main id=\"browse\"></main>",
        })
        .as_bytes(),
    )?;
    put(
        "publish/index.html",
        page(&Page {
            title: "Publish a module · MESH library",
            description: "List your repository in the MESH library.",
            root: "../",
            image: None,
            body: PUBLISH,
        })
        .as_bytes(),
    )?;
    for (id, package) in &library.index.packages {
        let html = package_page(id, package, library.readmes.get(id), url);
        put(&format!("m/{}/index.html", &id[1..]), html.as_bytes())?;
    }

    if out.exists() {
        fs::remove_dir_all(out)?;
    }
    fs::rename(&pending, out)
}

fn package_page(
    id: &str,
    package: &RegistryPackage,
    readme: Option<&String>,
    url: Option<&str>,
) -> String {
    let description = package.description.as_deref().unwrap_or("");
    let body = format!(
        "<main id=\"module\" data-module=\"{id}\"><h1>{id}</h1><p>{}</p></main>{}",
        escape(description),
        readme.map_or_else(String::new, |html| {
            format!("<article id=\"readme\" class=\"readme\">{html}</article>")
        }),
        id = escape(id),
    );
    page(&Page {
        title: &format!("{id} · MESH library"),
        description,
        root: "../../../",
        image: url
            .zip(package.screenshots.first())
            .map(|(url, image)| format!("{}/{image}", url.trim_end_matches('/'))),
        body: &body,
    })
}

fn page(page: &Page<'_>) -> String {
    let title = escape(page.title);
    let description = escape(page.description);
    let root = page.root;
    let image = page.image.as_ref().map_or_else(String::new, |image| {
        format!(
            "<meta property=\"og:image\" content=\"{}\">\n",
            escape(image)
        )
    });
    format!(
        "<!doctype html>\n<html lang=\"en\" data-root=\"{root}\">\n<head>\n\
         <meta charset=\"utf-8\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"{POLICY}\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"color-scheme\" content=\"light dark\">\n\
         <meta name=\"referrer\" content=\"no-referrer\">\n\
         <title>{title}</title>\n\
         <meta name=\"description\" content=\"{description}\">\n\
         <meta property=\"og:title\" content=\"{title}\">\n\
         <meta property=\"og:description\" content=\"{description}\">\n{image}\
         <link rel=\"stylesheet\" href=\"{root}library.css\">\n\
         <script src=\"{root}library.js\" defer></script>\n</head>\n<body>\n\
         <header class=\"top\"><a class=\"home\" href=\"{root}index.html\">MESH library</a>\
         <nav><a href=\"{root}publish/index.html\">Publish a module</a>\
         <a href=\"https://github.com/Kolby11/mesh\">Get MESH</a></nav></header>\n\
         {}\n\
         <noscript><p class=\"notice\">Browsing the library needs JavaScript. \
         <a href=\"{root}index.json\">The index</a> is plain JSON.</p></noscript>\n\
         </body>\n</html>\n",
        page.body
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authored_text_is_escaped_in_the_page() {
        let html = page(&Page {
            title: "</title><script>",
            description: "\"><img src=x>",
            root: "",
            image: Some("https://example.org/a\"b.png".into()),
            body: "",
        });
        assert!(!html.contains("<script>"));
        assert!(!html.contains("<img"));
        assert!(!html.contains("a\"b.png"));
    }
}
