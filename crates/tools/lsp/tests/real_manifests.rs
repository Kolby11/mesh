//! Regression guard: every `module.json` shipped in the workspace must validate
//! cleanly against the LSP editor metadata and canonical runtime manifest
//! contract. If this fails, either a real manifest drifted or an authoring
//! surface fell out of sync with `mesh_core_module`.

use mesh_tools_lsp::manifest::{ManifestDocument, diagnostics};
use tower_lsp::lsp_types::Url;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../..");

fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            // Root profiles/ holds generated benchmarks with synthetic manifests.
            // Modules may have legitimate nested directories named profiles.
            let skip = p
                .file_name()
                .map(|n| {
                    n == "target" || n == ".git" || n == ".claude"
                        || (n == "profiles" && dir == std::path::Path::new(ROOT))
                })
                .unwrap_or(false);
            if !skip {
                walk(&p, out);
            }
        } else if p.file_name().map(|n| n == "module.json").unwrap_or(false) {
            out.push(p);
        }
    }
}

#[test]
fn shipped_manifests_validate_cleanly() {
    let mut files = Vec::new();
    walk(std::path::Path::new(ROOT), &mut files);
    assert!(
        !files.is_empty(),
        "expected to find shipped module.json files"
    );

    let mut failures = Vec::new();
    for f in &files {
        let src = std::fs::read_to_string(f).unwrap();
        let doc = ManifestDocument::new(Url::parse("file:///x/module.json").unwrap(), src);
        let diags = diagnostics(&doc);
        if !diags.is_empty() {
            failures.push(format!(
                "{} ({:?}):\n{}",
                f.display(),
                doc.flavor,
                diags
                    .iter()
                    .map(|d| format!("  [{:?}] {}", d.severity.unwrap(), d.message))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
    }

    assert!(
        failures.is_empty(),
        "shipped manifests produced diagnostics:\n{}",
        failures.join("\n")
    );
}
