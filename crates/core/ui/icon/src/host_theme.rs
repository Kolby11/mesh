//! Icon lookup over the host's parsed XDG icon themes.
//!
//! Matches `icon::Icons::find_icon` at scale 1 (the XDG lookup order: exact
//! size directories, then every directory by size distance, through the
//! theme's inheritance chain, then standalone icons) while probing fewer
//! paths. A theme's `index.theme` lists directories for every base directory,
//! and most do not exist: hicolor lists 649, present in four base
//! directories here, of which about 690 distinct directories exist. The crate
//! stats three file names in every listed pair, twice for a miss, which cost
//! about 28 ms per name that no theme in the chain has. A chain plan keeps the
//! directories that exist, and a lookup asks each physical directory once,
//! through its canonical path, whether it holds one of the three file names.
//! Nearly all of them hold a handful of files or none, so their names are kept
//! in memory while the directory is unchanged.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const EXTENSIONS: [&str; 3] = ["png", "xpm", "svg"];

/// Directories with more entries are asked for each file instead of listed.
/// An application icon theme has a few such directories with thousands of names.
const MAX_LISTED_NAMES: usize = 512;

/// How long a listing answers before its directory's modification time is
/// compared again. A lookup that soon after an icon is installed can miss it,
/// as one just before the install does.
const LISTING_RECHECK: Duration = Duration::from_millis(250);

/// A directory changed this recently can change again within the resolution of
/// its modification time, so its listing is read again at the next recheck.
const SETTLED_AGE: Duration = Duration::from_secs(1);

/// Parsed host themes plus a lookup plan per requested theme name, built on
/// the first lookup in that theme.
pub(crate) struct HostIcons {
    icons: icon::Icons,
    chains: Mutex<HashMap<String, Arc<ThemeChain>>>,
}

/// The themes searched for one requested theme, in lookup order, with each
/// theme's existing directories.
struct ThemeChain {
    themes: Vec<PlannedTheme>,
    /// Each distinct physical directory across the chain.
    physical_dirs: Vec<PhysicalDir>,
}

struct PhysicalDir {
    /// Canonical, which skips resolving the profile symlinks (NixOS links every
    /// theme through several of them) on each access.
    path: PathBuf,
    names: Mutex<Option<Listing>>,
}

struct Listing {
    /// Names of the icon files, or `None` when the directory is too large to
    /// keep or could not be read.
    names: Option<HashSet<Box<OsStr>>>,
    /// The directory's modification time before it was read; `None` when it was
    /// not settled then.
    modified: Option<SystemTime>,
    checked: Instant,
}

impl Listing {
    fn read(directory: &Path, checked: Instant) -> Self {
        let modified = modified_time(directory).filter(|modified| {
            SystemTime::now()
                .duration_since(*modified)
                .is_ok_and(|age| age >= SETTLED_AGE)
        });
        Self {
            names: read_icon_names(directory),
            modified,
            checked,
        }
    }

    fn is_current(&mut self, directory: &Path, now: Instant) -> bool {
        if now.saturating_duration_since(self.checked) < LISTING_RECHECK {
            return true;
        }
        self.checked = now;
        self.modified.is_some() && self.modified == modified_time(directory)
    }
}

fn modified_time(directory: &Path) -> Option<SystemTime> {
    std::fs::metadata(directory).ok()?.modified().ok()
}

fn read_icon_names(directory: &Path) -> Option<HashSet<Box<OsStr>>> {
    let mut names = HashSet::new();
    for (index, entry) in std::fs::read_dir(directory).ok()?.enumerate() {
        if index >= MAX_LISTED_NAMES {
            return None;
        }
        let name = entry.ok()?.file_name();
        if Path::new(&name)
            .extension()
            .is_some_and(|extension| EXTENSIONS.iter().any(|known| extension == *known))
        {
            names.insert(name.into_boxed_os_str());
        }
    }
    Some(names)
}

impl PhysicalDir {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            names: Mutex::new(None),
        }
    }

    /// Which of `file_names` exist here.
    fn probe(&self, file_names: &[String; 3], now: Instant) -> [bool; 3] {
        let listed = {
            let mut listing = self
                .names
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !listing
                .as_mut()
                .is_some_and(|listing| listing.is_current(&self.path, now))
            {
                *listing = Some(Listing::read(&self.path, now));
            }
            match listing.as_ref().and_then(|listing| listing.names.as_ref()) {
                Some(names) if names.is_empty() => return [false; 3],
                Some(names) => file_names
                    .each_ref()
                    .map(|name| names.contains(OsStr::new(name))),
                None => [true; 3],
            }
        };
        // A listed name can be a dangling link.
        let mut present = listed;
        for (present, name) in present.iter_mut().zip(file_names) {
            *present = *present && self.path.join(name).exists();
        }
        present
    }
}

struct PlannedTheme {
    theme: Arc<icon::Theme>,
    /// Indexes into `theme.info.index.directories`, in index order, of the
    /// subdirectories present in at least one base directory.
    subdirs: Vec<PlannedSubdir>,
}

struct PlannedSubdir {
    index: usize,
    /// Existing `<base>/<subdir>` directories, in base-directory order.
    locations: Vec<PlannedLocation>,
}

struct PlannedLocation {
    path: PathBuf,
    /// Shared by every location that is the same directory on disk (a theme
    /// linked into several profile directories, or a subdirectory symlinked
    /// to another), so a lookup stats it once.
    physical: usize,
}

impl HostIcons {
    pub(crate) fn new(icon_dirs: &[PathBuf]) -> Self {
        Self {
            icons: icon::IconSearch::new_from(icon_dirs.to_vec())
                .search()
                .icons(),
            chains: Mutex::new(HashMap::new()),
        }
    }

    /// The icon file for `name` at `size` (scale 1) in `theme`, falling back
    /// to hicolor when the theme is not installed.
    pub(crate) fn find_icon(&self, name: &str, size: u32, theme: &str) -> Option<PathBuf> {
        if name.is_empty() {
            return None;
        }
        if let Some(chain) = self.chain(theme) {
            let file_names = EXTENSIONS.map(|extension| format!("{name}.{extension}"));
            let now = Instant::now();
            let mut probes = vec![Probe::Unknown; chain.physical_dirs.len()];
            for planned in &chain.themes {
                if let Some(path) =
                    planned.find_icon(&file_names, size, &chain.physical_dirs, now, &mut probes)
                {
                    return Some(path);
                }
            }
        }
        self.icons
            .find_standalone_icon(name)
            .map(|icon| icon.path().to_path_buf())
    }

    fn chain(&self, theme: &str) -> Option<Arc<ThemeChain>> {
        let mut chains = self
            .chains
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(chain) = chains.get(theme) {
            return Some(Arc::clone(chain));
        }
        let root = self
            .icons
            .theme(theme)
            .or_else(|| self.icons.theme("hicolor"))?;
        let chain = Arc::new(ThemeChain::plan(&root));
        chains.insert(theme.to_string(), Arc::clone(&chain));
        Some(chain)
    }
}

impl ThemeChain {
    fn plan(root: &Arc<icon::Theme>) -> Self {
        let mut physical = HashMap::<(u64, u64), usize>::new();
        let mut physical_dirs = Vec::new();
        let themes = std::iter::once(root)
            .chain(root.inherits_from.iter())
            .map(|theme| {
                let directories = &theme.info.index.directories;
                let subdirs = directories
                    .iter()
                    .enumerate()
                    .filter_map(|(index, directory)| {
                        let locations: Vec<_> = theme
                            .info
                            .base_dirs
                            .iter()
                            .filter_map(|base| {
                                let path = base.join(directory.directory_name.as_str());
                                let metadata = std::fs::metadata(&path).ok()?;
                                if !metadata.is_dir() {
                                    return None;
                                }
                                let physical = *physical
                                    .entry((metadata.dev(), metadata.ino()))
                                    .or_insert_with(|| {
                                        physical_dirs.push(PhysicalDir::new(
                                            std::fs::canonicalize(&path)
                                                .unwrap_or_else(|_| path.clone()),
                                        ));
                                        physical_dirs.len() - 1
                                    });
                                Some(PlannedLocation { path, physical })
                            })
                            .collect();
                        (!locations.is_empty()).then_some(PlannedSubdir { index, locations })
                    })
                    .collect();
                PlannedTheme {
                    theme: Arc::clone(theme),
                    subdirs,
                }
            })
            .collect();
        Self {
            themes,
            physical_dirs,
        }
    }
}

#[derive(Clone, Copy)]
enum Probe {
    Unknown,
    /// Which of [`EXTENSIONS`] exist in the directory.
    Known([bool; 3]),
}

impl PlannedTheme {
    fn find_icon(
        &self,
        file_names: &[String; 3],
        size: u32,
        physical_dirs: &[PhysicalDir],
        now: Instant,
        probes: &mut [Probe],
    ) -> Option<PathBuf> {
        let directories = &self.theme.info.index.directories;
        let exact = self
            .subdirs
            .iter()
            .filter(|subdir| directories[subdir.index].matches_size(size, 1));
        if let Some(found) = Self::first_in(exact, file_names, physical_dirs, now, probes) {
            return Some(found);
        }
        let mut by_distance: Vec<_> = self.subdirs.iter().collect();
        by_distance.sort_by_key(|subdir| size_distance(&directories[subdir.index], size));
        Self::first_in(
            by_distance.into_iter(),
            file_names,
            physical_dirs,
            now,
            probes,
        )
    }

    fn first_in<'a>(
        subdirs: impl Iterator<Item = &'a PlannedSubdir>,
        file_names: &[String; 3],
        physical_dirs: &[PhysicalDir],
        now: Instant,
        probes: &mut [Probe],
    ) -> Option<PathBuf> {
        for subdir in subdirs {
            for location in &subdir.locations {
                let present = match probes[location.physical] {
                    Probe::Known(present) => present,
                    Probe::Unknown => {
                        let present = physical_dirs[location.physical].probe(file_names, now);
                        probes[location.physical] = Probe::Known(present);
                        present
                    }
                };
                if let Some(position) = present.iter().position(|present| *present) {
                    return Some(location.path.join(OsStr::new(&file_names[position])));
                }
            }
        }
        None
    }
}

/// `icon::DirectoryIndex::size_distance` at scale 1, which the crate keeps
/// private.
fn size_distance(directory: &icon::DirectoryIndex, size: u32) -> u32 {
    let scale = directory.scale;
    match directory.directory_type {
        icon::DirectoryType::Fixed => (directory.size * scale).abs_diff(size),
        icon::DirectoryType::Scalable => {
            let lower = directory.min_size * scale;
            let higher = directory.max_size * scale;
            if size < lower {
                lower - size
            } else {
                size.saturating_sub(higher)
            }
        }
        icon::DirectoryType::Threshold => {
            let lower = directory.size.saturating_sub(directory.threshold) * scale;
            let higher = (directory.size + directory.threshold) * scale;
            if size < lower {
                size.abs_diff(directory.min_size * scale)
            } else if size > higher {
                size.abs_diff(directory.max_size * scale)
            } else {
                0
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write_theme(root: &Path, name: &str, inherits: &str, directories: &[(&str, &str)]) {
        let theme = root.join(name);
        fs::create_dir_all(&theme).unwrap();
        let mut index = format!(
            "[Icon Theme]\nName={name}\nComment=test\nDirectories={}\n",
            directories
                .iter()
                .map(|(directory, _)| *directory)
                .collect::<Vec<_>>()
                .join(",")
        );
        if !inherits.is_empty() {
            index.push_str(&format!("Inherits={inherits}\n"));
        }
        for (directory, section) in directories {
            index.push_str(&format!("\n[{directory}]\n{section}\n"));
        }
        fs::write(theme.join("index.theme"), index).unwrap();
    }

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "<svg/>").unwrap();
    }

    /// Every name, size and theme gives the path `icon::Icons::find_icon`
    /// gives, including directories missing from some base directories, a
    /// theme linked into two base directories, an uninstalled theme falling
    /// back to hicolor, and standalone icons.
    #[test]
    fn lookups_match_the_icon_crate() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let fixed = "Size=16\nType=Fixed";
        let large = "Size=48\nType=Fixed";
        let scalable = "Size=64\nMinSize=8\nMaxSize=512\nType=Scalable";
        let threshold = "Size=24\nThreshold=2";
        write_theme(
            &first,
            "hicolor",
            "",
            &[
                ("16x16/apps", fixed),
                ("24x24/apps", threshold),
                ("48x48/apps", large),
                ("scalable/apps", scalable),
                ("missing/apps", fixed),
            ],
        );
        write_theme(
            &first,
            "Child",
            "Parent",
            &[("16x16/actions", fixed), ("symbolic/actions", scalable)],
        );
        write_theme(
            &first,
            "Parent",
            "hicolor",
            &[("48x48/actions", large), ("24x24/actions", threshold)],
        );
        std::os::unix::fs::symlink(first.join("Parent"), second.join("Parent")).unwrap();
        fs::create_dir_all(second.join("hicolor/48x48/apps")).unwrap();

        touch(&first.join("hicolor/16x16/apps/app.png"));
        touch(&first.join("hicolor/48x48/apps/app.png"));
        touch(&second.join("hicolor/48x48/apps/large-only.svg"));
        touch(&first.join("hicolor/scalable/apps/vector.svg"));
        touch(&first.join("hicolor/24x24/apps/near.xpm"));
        touch(&first.join("hicolor/24x24/apps/near.png"));
        touch(&first.join("Child/symbolic/actions/go-next-symbolic.svg"));
        touch(&first.join("Child/16x16/actions/go-next.png"));
        touch(&first.join("Parent/48x48/actions/go-next.png"));
        touch(&first.join("Parent/24x24/actions/parent-only.svg"));
        touch(&first.join("standalone.png"));

        let dirs = vec![first.clone(), second.clone()];
        let ours = HostIcons::new(&dirs);
        let theirs = icon::IconSearch::new_from(dirs).search().icons();
        for theme in ["Child", "Parent", "hicolor", "NotInstalled"] {
            for name in [
                "app",
                "large-only",
                "vector",
                "near",
                "go-next",
                "go-next-symbolic",
                "parent-only",
                "standalone",
                "absent",
                "",
            ] {
                for size in [1, 8, 16, 22, 24, 32, 48, 96, 1024] {
                    assert_eq!(
                        ours.find_icon(name, size, theme),
                        theirs
                            .find_icon(name, size, 1, theme)
                            .map(|icon| icon.path().to_path_buf()),
                        "{theme} {name} {size}"
                    );
                }
            }
        }
    }

    #[test]
    fn listed_directories_follow_changes_on_disk() {
        let temp = tempfile::tempdir().unwrap();
        let apps = temp.path().join("hicolor/16x16/apps");
        write_theme(
            temp.path(),
            "hicolor",
            "",
            &[("16x16/apps", "Size=16\nType=Fixed")],
        );
        touch(&apps.join("old.png"));
        std::os::unix::fs::symlink(apps.join("nowhere"), apps.join("dangling.png")).unwrap();
        let icons = HostIcons::new(&[temp.path().to_path_buf()]);
        let find = |name| icons.find_icon(name, 16, "hicolor");
        assert_eq!(find("old"), Some(apps.join("old.png")));
        assert_eq!(find("new"), None);
        assert_eq!(find("dangling"), None, "a link without a target is no icon");

        fs::remove_file(apps.join("old.png")).unwrap();
        assert_eq!(find("old"), None, "a removed file is not returned");
        touch(&apps.join("new.png"));
        std::thread::sleep(LISTING_RECHECK);
        assert_eq!(find("new"), Some(apps.join("new.png")));
    }

    #[test]
    fn directories_past_the_listing_limit_are_asked_per_file() {
        let temp = tempfile::tempdir().unwrap();
        for index in 0..=MAX_LISTED_NAMES {
            fs::write(temp.path().join(format!("{index}.png")), "").unwrap();
        }
        assert!(read_icon_names(temp.path()).is_none());
        let directory = PhysicalDir::new(temp.path().to_path_buf());
        let names = |stem: &str| EXTENSIONS.map(|extension| format!("{stem}.{extension}"));
        assert_eq!(
            directory.probe(&names("7"), Instant::now()),
            [true, false, false]
        );
        assert_eq!(
            directory.probe(&names("absent"), Instant::now()),
            [false; 3]
        );
    }
}
