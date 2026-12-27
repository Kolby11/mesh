use super::count;
use mesh_core_module::package::{bundle_profile, export_portable_profile, import_portable_profile};
use std::path::Path;

const BUNDLE: &str = "mesh-shell profile bundle <profile> --as <@scope/name> --out <directory>";
const EXPORT: &str = "mesh-shell profile export <profile> --out <file>";
const IMPORT: &str = "mesh-shell profile import <file> [--as <profile>] [--dry-run]";

#[derive(Debug, PartialEq, Eq)]
enum Command<'a> {
    Export {
        id: &'a str,
        file: &'a Path,
    },
    Bundle {
        id: &'a str,
        name: &'a str,
        directory: &'a Path,
    },
    Import {
        file: &'a Path,
        id: Option<&'a str>,
        dry_run: bool,
    },
}

fn argument(value: &str) -> bool {
    !value.is_empty() && !value.starts_with("--")
}

fn parse(args: &[String]) -> Result<Command<'_>, String> {
    match args {
        [cmd, id, flag, file]
            if cmd == "export" && argument(id) && flag == "--out" && argument(file) =>
        {
            Ok(Command::Export {
                id,
                file: Path::new(file),
            })
        }
        [cmd, id, first, a, second, b]
            if cmd == "bundle" && argument(id) && argument(a) && argument(b) =>
        {
            let (name, directory) = match (first.as_str(), second.as_str()) {
                ("--as", "--out") => (a, b),
                ("--out", "--as") => (b, a),
                _ => return Err(format!("usage: {BUNDLE}")),
            };
            Ok(Command::Bundle {
                id,
                name,
                directory: Path::new(directory),
            })
        }
        [cmd, ..] if cmd == "bundle" => Err(format!("usage: {BUNDLE}")),
        [cmd, file, rest @ ..] if cmd == "import" && argument(file) => {
            let mut id = None;
            let mut dry_run = false;
            let mut args = rest.iter();
            while let Some(flag) = args.next() {
                match flag.as_str() {
                    "--dry-run" if !dry_run => dry_run = true,
                    "--as" if id.is_none() => {
                        id = Some(
                            args.next()
                                .filter(|name| argument(name))
                                .ok_or_else(|| format!("usage: {IMPORT}"))?
                                .as_str(),
                        );
                    }
                    _ => return Err(format!("usage: {IMPORT}")),
                }
            }
            Ok(Command::Import {
                file: Path::new(file),
                id,
                dry_run,
            })
        }
        [cmd, ..] if cmd == "export" => Err(format!("usage: {EXPORT}")),
        _ => Err(format!("usage: {IMPORT}")),
    }
}

fn explain_omissions() {
    println!(
        "Some preferences stayed on this computer. Profile exchange excludes paths, monitor connectors, language and keyboard settings, component props, private data and unclassified fields."
    );
}

pub(super) fn run(root: &Path, args: &[String]) -> Result<(), String> {
    match parse(args)? {
        Command::Export { id, file } => {
            let report =
                export_portable_profile(root, id, file).map_err(|error| error.to_string())?;
            println!(
                "Exported {} to {} ({}, {}).",
                report.id,
                file.display(),
                count("module", report.modules),
                count("bundle", report.bundles)
            );
            if report.omitted_local_preferences {
                explain_omissions();
            }
        }
        Command::Bundle {
            id,
            name,
            directory,
        } => {
            let report =
                bundle_profile(root, id, name, directory).map_err(|error| error.to_string())?;
            println!(
                "Wrote local bundle {} to {} with {}.",
                report.id,
                directory.display(),
                count("direct requirement", report.modules)
            );
            println!("The bundle stays on disk until you choose to install or share it.");
            println!(
                "Dock and banner preferences become root anchors. Theme pins select a theme module. Exact variants, modes and token overrides stay with the user."
            );
            if report.omitted_local_preferences {
                explain_omissions();
            }
        }
        Command::Import { file, id, dry_run } => {
            let report = import_portable_profile(root, file, id, dry_run)
                .map_err(|error| error.to_string())?;
            println!(
                "Checked {} and {}.",
                count("module", report.modules),
                count("bundle", report.bundles)
            );
            if dry_run {
                println!(
                    "{} can be imported as an inactive profile. No files changed.",
                    report.id
                );
            } else {
                println!("Imported {} as an inactive profile.", report.id);
                println!("Select it with 'mesh-shell profile use {}'.", report.id);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn requirement_counts_read_naturally_for_empty_and_single_collections() {
        assert_eq!(count("bundle", 0), "0 bundles");
        assert_eq!(count("module", 1), "1 module");
        assert_eq!(count("direct requirement", 2), "2 direct requirements");
    }

    #[test]
    fn file_exchange_distinguishes_export_validation_and_import() {
        assert_eq!(
            parse(&args("export desk --out desk.json")),
            Ok(Command::Export {
                id: "desk",
                file: Path::new("desk.json")
            })
        );
        assert_eq!(
            parse(&args("import desk.json")),
            Ok(Command::Import {
                id: None,
                file: Path::new("desk.json"),
                dry_run: false
            })
        );
        for line in [
            "import desk.json --dry-run --as copy",
            "import desk.json --as copy --dry-run",
        ] {
            assert_eq!(
                parse(&args(line)),
                Ok(Command::Import {
                    id: Some("copy"),
                    file: Path::new("desk.json"),
                    dry_run: true
                })
            );
        }
    }

    #[test]
    fn local_bundle_requires_an_explicit_id_and_output_directory() {
        for line in [
            "bundle desk --as @me/office --out office",
            "bundle desk --out office --as @me/office",
        ] {
            assert_eq!(
                parse(&args(line)),
                Ok(Command::Bundle {
                    id: "desk",
                    name: "@me/office",
                    directory: Path::new("office"),
                })
            );
        }
    }

    #[test]
    fn rejecting_extra_or_ambiguous_flags_cannot_activate_fetch_or_grant() {
        for line in [
            "export desk",
            "export desk --out",
            "export desk --out --dry-run",
            "export desk --out file --replace",
            "import",
            "import file --as",
            "import file --as --dry-run",
            "import file --as a --as b",
            "import file --dry-run --dry-run",
            "import file --use",
            "import file --allow-high",
            "import file --fetch",
            "bundle desk --as @me/desk",
            "bundle desk --out path",
            "bundle desk --out first --out second",
            "bundle desk --as @me/desk --out path --publish",
        ] {
            assert!(parse(&args(line)).is_err(), "{line}");
        }
    }
}
