//! Source files: one JSON file per public repository, added by its owner.

use mesh_core_module::package::{
    CORE_SCOPE, ModuleId, ModuleRelativePath, validate_repository_url,
};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

/// The only repository whose modules ship with MESH.
const CORE_REPOSITORY: &str = "https://github.com/Kolby11/mesh";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Source {
    pub repository: String,
    /// Branch or tag to read; the default branch when absent.
    #[serde(default, rename = "ref")]
    pub reference: Option<String>,
    /// Module scopes this repository owns, such as `@alice`.
    pub scopes: Vec<String>,
    /// Directories searched for modules; the whole repository when empty.
    #[serde(default)]
    pub paths: Vec<String>,
    /// The modules ship with MESH.
    #[serde(default)]
    pub bundled: bool,
}

/// Read and check every source file in `directory`. All problems are
/// returned together so one review round shows them all.
pub fn load_sources(directory: &Path) -> Result<Vec<Source>, Vec<String>> {
    let mut problems = Vec::new();
    let mut files = match std::fs::read_dir(directory) {
        Ok(entries) => entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .collect::<Vec<_>>(),
        Err(error) => return Err(vec![format!("{}: {error}", directory.display())]),
    };
    files.sort();
    let mut sources = Vec::new();
    for path in files {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        match std::fs::read_to_string(&path)
            .map_err(|error| error.to_string())
            .and_then(|input| {
                serde_json::from_str::<Source>(&input).map_err(|error| error.to_string())
            }) {
            Ok(source) => sources.push((name, source)),
            Err(error) => problems.push(format!("{name}: {error}")),
        }
    }
    problems.extend(check_sources(&sources));
    if problems.is_empty() {
        Ok(sources.into_iter().map(|(_, source)| source).collect())
    } else {
        Err(problems)
    }
}

fn check_sources(sources: &[(String, Source)]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut owners = BTreeMap::<String, &str>::new();
    let mut repositories = BTreeMap::<String, &str>::new();
    for (name, source) in sources {
        let mut problem = |message: String| problems.push(format!("{name}: {message}"));
        if let Err(error) = validate_repository_url(&source.repository) {
            problem(error.to_string());
        }
        let core = source.repository == CORE_REPOSITORY;
        if source.bundled && !core {
            problem("only MESH's own repository can be marked bundled".into());
        }
        let repository = source
            .repository
            .trim_end_matches('/')
            .trim_end_matches(".git")
            .to_lowercase();
        if let Some(other) = repositories.insert(repository, name) {
            problem(format!("{other} already lists this repository"));
        }
        if source.scopes.is_empty() {
            problem("list at least one scope".into());
        }
        for scope in &source.scopes {
            if ModuleId::parse(&format!("{scope}/x")).is_err() {
                problem(format!("'{scope}' is not a module scope such as @alice"));
            } else if format!("{scope}/").eq_ignore_ascii_case(CORE_SCOPE) && !core {
                problem(format!("{scope} is reserved for modules shipped with MESH"));
            } else if let Some(other) = owners.insert(scope.to_lowercase(), name) {
                problem(format!("{scope} already belongs to {other}"));
            }
        }
        for path in &source.paths {
            if let Err(error) = ModuleRelativePath::parse("paths", path) {
                problem(error.to_string());
            }
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(sources: &[serde_json::Value]) -> String {
        let sources = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                (
                    format!("{index}.json"),
                    serde_json::from_value(source.clone()).unwrap(),
                )
            })
            .collect::<Vec<_>>();
        check_sources(&sources).join("\n")
    }

    #[test]
    fn a_scope_belongs_to_one_repository() {
        let alice =
            serde_json::json!({"repository": "https://example.org/a", "scopes": ["@alice"]});
        let other =
            serde_json::json!({"repository": "https://example.org/b", "scopes": ["@Alice"]});
        assert_eq!(check(&[alice.clone()]), "");
        assert_eq!(
            check(&[alice, other]),
            "1.json: @Alice already belongs to 0.json"
        );
    }

    #[test]
    fn claims_on_core_and_unusable_entries_are_refused() {
        for (source, message) in [
            (
                serde_json::json!({"repository": "https://example.org/a", "scopes": ["@mesh"]}),
                "reserved",
            ),
            (
                serde_json::json!({"repository": "https://example.org/a", "scopes": ["@MESH"]}),
                "reserved",
            ),
            (
                serde_json::json!({"repository": "https://example.org/a", "scopes": ["@a"], "bundled": true}),
                "bundled",
            ),
            (
                serde_json::json!({"repository": "git://example.org/a", "scopes": ["@a"]}),
                "https://",
            ),
            (
                serde_json::json!({"repository": "https://example.org/a", "scopes": ["a"]}),
                "not a module scope",
            ),
            (
                serde_json::json!({"repository": "https://example.org/a", "scopes": []}),
                "at least one",
            ),
            (
                serde_json::json!({"repository": "https://example.org/a", "scopes": ["@a"], "paths": ["../x"]}),
                "contained",
            ),
        ] {
            let problems = check(&[source]);
            assert!(problems.contains(message), "{problems}");
        }
    }

    #[test]
    fn the_same_repository_is_listed_once() {
        let problems = check(&[
            serde_json::json!({"repository": "https://example.org/a", "scopes": ["@a"]}),
            serde_json::json!({"repository": "https://example.org/A.git", "scopes": ["@b"]}),
        ]);
        assert!(
            problems.contains("already lists this repository"),
            "{problems}"
        );
    }
}
