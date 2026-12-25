//! `mesh-registry` builds the module library from public repositories: the
//! index `mesh-shell` installs from and the website people browse.

mod crawl;
mod palette;
mod readme;
mod site;
mod source;

use mesh_core_module::package::{Registry, RegistryIndex};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const USAGE: &str = "\
usage:
  mesh-registry check [--sources <dir>]
  mesh-registry build [--sources <dir>] --out <dir> [--previous <index url or file>]
                      [--url <site url>] [--local <repository>=<checkout>]...

--sources defaults to registry/sources. A build replaces <dir>.";

#[derive(Debug, Default)]
struct Options {
    sources: Option<PathBuf>,
    out: Option<PathBuf>,
    previous: Option<String>,
    url: Option<String>,
    local: BTreeMap<String, PathBuf>,
}

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if let Err(error) = run(&args) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let (command, rest) = args.split_first().ok_or(USAGE)?;
    let options = parse(rest)?;
    let directory = options
        .sources
        .clone()
        .unwrap_or_else(|| PathBuf::from("registry/sources"));
    let sources = source::load_sources(&directory).map_err(|problems| problems.join("\n"))?;
    match command.as_str() {
        "check" => {
            println!("{} repositories are listed correctly", sources.len());
            Ok(())
        }
        "build" => {
            let out = options.out.clone().ok_or(USAGE)?;
            build(&sources, &options, &out)
        }
        _ => Err(USAGE.into()),
    }
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let value = args.next().ok_or(USAGE)?.clone();
        match flag.as_str() {
            "--sources" => options.sources = Some(value.into()),
            "--out" => options.out = Some(value.into()),
            "--previous" => options.previous = Some(value),
            "--url" => options.url = Some(value),
            "--local" => {
                let (repository, checkout) = value.rsplit_once('=').ok_or(USAGE)?;
                options.local.insert(repository.into(), checkout.into());
            }
            _ => return Err(USAGE.into()),
        }
    }
    Ok(options)
}

fn build(sources: &[source::Source], options: &Options, out: &Path) -> Result<(), String> {
    // Published versions are immutable, so building without the index that
    // holds them would silently republish. Only leaving the flag out does.
    let previous = match &options.previous {
        Some(location) => {
            Registry::load(location, None)
                .map_err(|error| format!("cannot read the published index: {error}"))?
                .index
        }
        None => RegistryIndex::default(),
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let work = std::env::temp_dir().join(format!("mesh-registry-{}", std::process::id()));
    let library = crawl::build(sources, &options.local, &previous, &work, now);
    let _ = std::fs::remove_dir_all(&work);
    for note in &library.notes {
        eprintln!("note: {note}");
    }
    site::write(&library, options.url.as_deref(), out)
        .map_err(|error| format!("cannot write {}: {error}", out.display()))?;
    println!(
        "{} modules from {} repositories in {}",
        library.index.packages.len(),
        sources.len(),
        out.display()
    );
    Ok(())
}
