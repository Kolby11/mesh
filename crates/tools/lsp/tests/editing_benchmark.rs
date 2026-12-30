//! Per-keystroke cost of editing the largest shipped component.
//!
//! cargo test -p mesh-tools-lsp --release --test editing_benchmark -- --ignored --nocapture

use std::time::{Duration, Instant};

use mesh_core_component::{
    ComponentFile,
    parser::{ParseError, parse_component, parse_component_for_editor, parse_component_for_tooling},
};
use mesh_tools_lsp::{
    diagnostics, document::Document, module_registry::ModuleRegistry, semantic_tokens,
};
use tower_lsp::lsp_types::Url;

const COMPONENT: &str = "modules/frontend/settings/src/components/prefs-page.mesh";
const ROUNDS: usize = 5;

/// What `Document::new` did before the single-pass editor parse: a memoized
/// strict parse, then a second whole parse when the first one fails.
fn two_passes(source: &str) -> (Option<ComponentFile>, Option<ParseError>) {
    match parse_component(source) {
        Ok(component) => (Some(component), None),
        Err(error) => (parse_component_for_tooling(source).ok(), Some(error)),
    }
}

fn range(samples: &mut [Duration]) -> String {
    samples.sort();
    format!(
        "{:.2}–{:.2} ms",
        samples[0].as_secs_f64() * 1e3,
        samples[samples.len() - 1].as_secs_f64() * 1e3
    )
}

#[test]
#[ignore]
fn editing_the_largest_shipped_component() {
    let root = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.."))
        .canonicalize()
        .unwrap();
    let path = root.join(COMPONENT);
    let source = std::fs::read_to_string(&path).unwrap();
    let uri = Url::from_file_path(&path).unwrap();
    let registry = ModuleRegistry::discover(&root);
    let local_tokens = registry.local_theme_tokens(&path);
    let independent = registry.theme_independent(&path);
    println!("{COMPONENT}: {} bytes", source.len());

    let scenarios = [
        ("text in the template", "<template>", "\n<text>hello there</text>"),
        ("an unfinished tag in the template", "<template>", "\n<box><text class=\"typed"),
        ("a statement in the script", "<script lang=\"luau\">", "\nlocal typed = 12345"),
        ("an unfinished rule in the style", "<style>", "\n.typed { opacity: 0.5"),
    ];
    for (label, anchor, typed) in scenarios {
        let at = source.find(anchor).expect("anchor") + anchor.len();
        // Every round types different text, so no round finds an earlier one
        // in the strict parser's memo.
        let texts = |round: usize| {
            let typed = typed.replace("typed", &format!("typed{round}")).replace("hello", &format!("hello{round}"));
            (1..=typed.len())
                .filter(|end| typed.is_char_boundary(*end))
                .map(|end| format!("{}{}{}", &source[..at], &typed[..end], &source[at..]))
                .collect::<Vec<_>>()
        };
        let mut before = Vec::new();
        let mut after = Vec::new();
        let mut document = Vec::new();
        let mut diagnose = Vec::new();
        let mut tokens = Vec::new();
        let mut errors = 0;
        let mut keystrokes = 0;
        for round in 0..ROUNDS {
            let texts = texts(round);
            keystrokes = texts.len() as u32;
            let (first, second) = texts.split_at(texts.len() / 2);
            // Alternate which parser sees which half so neither always runs first.
            let mut old = Duration::ZERO;
            let mut new = Duration::ZERO;
            for (index, text) in first.iter().chain(second).enumerate() {
                let old_first = (index + round) % 2 == 0;
                for run_old in [old_first, !old_first] {
                    let started = Instant::now();
                    if run_old {
                        let parsed = two_passes(text);
                        old += started.elapsed();
                        errors += usize::from(parsed.1.is_some());
                    } else {
                        let parsed = parse_component_for_editor(text);
                        new += started.elapsed();
                        std::hint::black_box(parsed);
                    }
                }
            }
            before.push(old / keystrokes);
            after.push(new / keystrokes);

            let mut build = Duration::ZERO;
            let mut diagnostics_time = Duration::ZERO;
            let mut tokens_time = Duration::ZERO;
            for text in &texts {
                let started = Instant::now();
                let doc = Document::new(uri.clone(), text.clone());
                build += started.elapsed();
                let started = Instant::now();
                std::hint::black_box(diagnostics::from_document_with_theme_context(
                    &doc,
                    &local_tokens,
                    independent,
                ));
                diagnostics_time += started.elapsed();
                let started = Instant::now();
                std::hint::black_box(semantic_tokens::full(&doc));
                tokens_time += started.elapsed();
            }
            document.push(build / keystrokes);
            diagnose.push(diagnostics_time / keystrokes);
            tokens.push(tokens_time / keystrokes);
        }
        println!(
            "{label} ({} of {} texts have a parse error)\n  parse, two passes: {}\n  parse, one pass:   {}\n  Document::new:     {}\n  diagnostics:       {}\n  semantic tokens:   {}",
            errors / ROUNDS,
            keystrokes,
            range(&mut before),
            range(&mut after),
            range(&mut document),
            range(&mut diagnose),
            range(&mut tokens),
        );
    }
}
