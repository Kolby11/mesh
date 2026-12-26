//! Sound themes: semantic cue names resolved to audio files
//! (`docs/spec/13-sounds.md`).

use super::{ResourceAssetError, ResourceAssetHandle};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Largest audio file a cue may name. Cues last a few seconds; anything
/// bigger is music or a mistake.
pub const MAX_SOUND_BYTES: u64 = 2 * 1024 * 1024;

/// The XDG sound theme every chain ends in.
pub const FALLBACK_HOST_THEME: &str = "freedesktop";

/// How many alias steps one lookup follows inside a pack.
const MAX_ALIAS_DEPTH: usize = 8;

/// The cue names MESH itself uses, with the cues that stand in for each when
/// a theme has no sound of its own for it. Names come from the freedesktop
/// Sound Naming Specification where it has one.
const CUES: &[(&str, &[&str])] = &[
    (
        "notification",
        &[
            "message-new-instant",
            "message",
            "dialog-information",
            "bell",
        ],
    ),
    ("notification-low", &["notification"]),
    ("notification-critical", &["notification", "dialog-warning"]),
    ("message-new-instant", &["message", "notification"]),
    ("message-new-email", &["message-new-instant"]),
    ("phone-incoming-call", &[]),
    ("complete", &["dialog-information"]),
    ("complete-download", &["complete"]),
    ("alarm-clock-elapsed", &["complete"]),
    ("audio-volume-change", &[]),
    ("brightness-change", &["audio-volume-change"]),
    ("screen-capture", &["camera-shutter"]),
    ("camera-shutter", &["screen-capture"]),
    ("screen-recording-start", &["device-added"]),
    ("screen-recording-stop", &["device-removed"]),
    ("device-added", &["service-login"]),
    ("device-removed", &["service-logout"]),
    ("network-connectivity-established", &["device-added"]),
    ("network-connectivity-lost", &["device-removed"]),
    ("battery-low", &["battery-caution", "dialog-warning"]),
    ("battery-caution", &["battery-low", "dialog-warning"]),
    ("battery-full", &["complete"]),
    ("power-plug", &["device-added"]),
    ("power-unplug", &["device-removed"]),
    ("desktop-login", &["service-login"]),
    ("desktop-logout", &["service-logout"]),
    ("desktop-screen-lock", &["desktop-logout"]),
    ("desktop-screen-unlock", &["desktop-login"]),
    ("authentication-error", &["dialog-error"]),
    ("dialog-information", &["message", "bell"]),
    ("dialog-question", &["dialog-information"]),
    ("dialog-warning", &["bell"]),
    ("dialog-error", &["dialog-warning"]),
    ("bell", &["bell-window-system", "bell-terminal"]),
    ("bell-terminal", &["bell"]),
    ("bell-window-system", &["bell"]),
    ("window-new", &[]),
    ("window-close", &[]),
    ("menu-popup", &[]),
    ("menu-popdown", &[]),
    ("button-pressed", &[]),
    ("trash-empty", &[]),
    ("theme-demo", &["desktop-login"]),
];

/// The cue names MESH uses, in documentation order.
pub fn sound_cue_names() -> impl Iterator<Item = &'static str> {
    CUES.iter().map(|(name, _)| *name)
}

/// Whether `name` is a well-formed cue name: lowercase words, digits and
/// inner hyphens, at most 64 bytes.
pub fn valid_sound_cue(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// `name`, then what may stand in for it inside one theme: the built-in
/// fallbacks, then the name with trailing `-segment`s removed, breadth first.
fn cue_ladder(name: &str) -> Vec<String> {
    let mut ladder = Vec::new();
    let mut queue = VecDeque::from([name.to_owned()]);
    while let Some(candidate) = queue.pop_front() {
        if ladder.contains(&candidate) {
            continue;
        }
        if let Some((_, fallbacks)) = CUES.iter().find(|(cue, _)| *cue == candidate) {
            queue.extend(fallbacks.iter().map(|fallback| (*fallback).to_owned()));
        }
        if let Some((shorter, _)) = candidate.rsplit_once('-') {
            queue.push_back(shorter.to_owned());
        }
        ladder.push(candidate);
    }
    ladder
}

#[derive(Debug, thiserror::Error)]
pub enum SoundFileError {
    #[error(transparent)]
    Asset(#[from] ResourceAssetError),
    #[error("{path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{0} is not a regular file")]
    NotAFile(PathBuf),
    #[error("{path} is {bytes} bytes; a sound may have at most {MAX_SOUND_BYTES}")]
    TooLarge { path: PathBuf, bytes: u64 },
    #[error("{0} is not an Ogg, FLAC or WAV file")]
    Format(PathBuf),
}

fn check_open_sound(mut file: std::fs::File, path: &Path) -> Result<(), SoundFileError> {
    let read_error = |source| SoundFileError::Read {
        path: path.to_owned(),
        source,
    };
    let metadata = file.metadata().map_err(read_error)?;
    if !metadata.is_file() {
        return Err(SoundFileError::NotAFile(path.to_owned()));
    }
    if metadata.len() > MAX_SOUND_BYTES {
        return Err(SoundFileError::TooLarge {
            path: path.to_owned(),
            bytes: metadata.len(),
        });
    }
    let mut header = Vec::with_capacity(12);
    (&mut file)
        .take(12)
        .read_to_end(&mut header)
        .map_err(read_error)?;
    let known = header.starts_with(b"OggS")
        || header.starts_with(b"fLaC")
        || header.starts_with(b"RIFF") && header.get(8..12) == Some(b"WAVE".as_slice());
    if known {
        Ok(())
    } else {
        Err(SoundFileError::Format(path.to_owned()))
    }
}

/// Check an audio file named by something other than a sound pack, such as a
/// notification's `sound-file` hint, and return its canonical path. The path
/// must be absolute and lead to a regular Ogg, FLAC or WAV file of at most
/// [`MAX_SOUND_BYTES`].
pub fn check_sound_file(path: &Path) -> Result<PathBuf, SoundFileError> {
    use std::os::unix::fs::OpenOptionsExt;

    let read_error = |source| SoundFileError::Read {
        path: path.to_owned(),
        source,
    };
    if !path.is_absolute() {
        return Err(SoundFileError::NotAFile(path.to_owned()));
    }
    let canonical = path.canonicalize().map_err(read_error)?;
    // A FIFO or device named by the sender must not block the caller.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(&canonical)
        .map_err(read_error)?;
    check_open_sound(file, &canonical)?;
    Ok(canonical)
}

/// Check one audio file a sound pack ships and return its path.
pub fn check_pack_sound(handle: &ResourceAssetHandle) -> Result<PathBuf, SoundFileError> {
    let path = handle.candidate_path();
    let file = handle
        .source
        .open_regular(|| false)
        .map_err(ResourceAssetError::from)?;
    check_open_sound(file, &path)?;
    Ok(path)
}

/// What a sound pack maps one cue to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundTarget {
    /// A checked audio file.
    File(PathBuf),
    /// Another cue, looked up in the same pack.
    Cue(String),
    /// A named sound of an installed XDG sound theme.
    Host { theme: String, name: String },
    /// Deliberately silent; the lookup ends here.
    Silent,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SoundBinding {
    pub target: SoundTarget,
    /// Linear gain applied on top of the listener's volume.
    pub gain: f32,
}

/// One installed sound-pack module, ready to resolve.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundPackBindings {
    pub module_id: String,
    pub pack_id: String,
    pub label: String,
    /// XDG sound theme asked for the cues this pack has nothing for.
    pub inherits: Option<String>,
    pub cues: BTreeMap<String, SoundBinding>,
}

/// One XDG sound theme installed on the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSoundTheme {
    pub id: String,
    pub name: String,
    pub inherits: Vec<String>,
    pub hidden: bool,
    /// Sound name to file; `None` for a `<name>.disabled` marker.
    sounds: BTreeMap<String, Option<PathBuf>>,
}

/// The file a cue plays and why.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResolvedSound {
    pub path: PathBuf,
    pub gain: f32,
    /// The sound pack's module id or the XDG theme's id that served the cue.
    pub source: String,
    /// The name the sound was found under: the cue or its stand-in.
    pub name: String,
}

/// An entry of the sound theme picker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SoundThemeSummary {
    /// Value for `shell.sounds.theme`.
    pub id: String,
    pub name: String,
    /// `pack` for a sound-pack module, `host` for an XDG theme.
    pub kind: &'static str,
}

/// Every installed sound theme and the composition's ordered chain. The
/// registry is immutable; which theme is selected is an argument of each
/// lookup, so a settings change needs no new registry.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundRegistry {
    packs: Arc<BTreeMap<String, SoundPackBindings>>,
    chain: Vec<String>,
    host: Arc<BTreeMap<String, HostSoundTheme>>,
}

enum Lookup {
    Found(ResolvedSound),
    Silent,
    Missing,
}

impl SoundRegistry {
    /// `chain` holds sound-pack module ids, most preferred first.
    pub fn new(
        packs: Vec<SoundPackBindings>,
        chain: Vec<String>,
        host: Vec<HostSoundTheme>,
    ) -> Self {
        Self {
            packs: Arc::new(
                packs
                    .into_iter()
                    .map(|pack| (pack.module_id.clone(), pack))
                    .collect(),
            ),
            chain,
            host: Arc::new(
                host.into_iter()
                    .map(|theme| (theme.id.clone(), theme))
                    .collect(),
            ),
        }
    }

    /// Whether `id` names an installed sound pack or XDG sound theme.
    pub fn contains(&self, id: &str) -> bool {
        self.packs.contains_key(id) || self.host.contains_key(id)
    }

    /// Selectable themes: packs by label, then visible XDG themes.
    pub fn themes(&self) -> Vec<SoundThemeSummary> {
        let mut packs = self
            .packs
            .values()
            .map(|pack| SoundThemeSummary {
                id: pack.module_id.clone(),
                name: pack.label.clone(),
                kind: "pack",
            })
            .collect::<Vec<_>>();
        packs.sort_by(|left, right| (&left.name, &left.id).cmp(&(&right.name, &right.id)));
        packs.extend(
            self.host
                .values()
                .filter(|theme| !theme.hidden)
                .map(|theme| SoundThemeSummary {
                    id: theme.id.clone(),
                    name: theme.name.clone(),
                    kind: "host",
                }),
        );
        packs
    }

    /// The theme ids a lookup asks, in order: the installed `preferred` ones,
    /// the composition's chain, the XDG themes a pack inherits, and
    /// [`FALLBACK_HOST_THEME`].
    pub fn effective_chain(&self, preferred: &[&str]) -> Vec<String> {
        let mut chain = Vec::new();
        let mut push = |id: &str| {
            if self.contains(id) && !chain.iter().any(|known| known == id) {
                chain.push(id.to_owned());
            }
        };
        for id in preferred {
            push(id);
            if let Some(inherits) = self
                .packs
                .get(*id)
                .and_then(|pack| pack.inherits.as_deref())
            {
                push(inherits);
            }
        }
        for id in &self.chain {
            push(id);
        }
        for id in &self.chain {
            if let Some(inherits) = self.packs.get(id).and_then(|pack| pack.inherits.as_deref()) {
                push(inherits);
            }
        }
        push(FALLBACK_HOST_THEME);
        chain
    }

    /// Resolve one cue. Each theme of the chain is asked for the cue and all
    /// its stand-ins before the next theme, so a theme keeps its own voice
    /// for a cue it only covers generally.
    pub fn resolve(&self, preferred: &[&str], cue: &str) -> Option<ResolvedSound> {
        self.resolve_in(&self.effective_chain(preferred), cue)
    }

    fn resolve_in(&self, chain: &[String], cue: &str) -> Option<ResolvedSound> {
        if !valid_sound_cue(cue) {
            return None;
        }
        let ladder = cue_ladder(cue);
        for theme in chain {
            for name in &ladder {
                let found = match self.packs.get(theme) {
                    Some(pack) => self.lookup_pack(pack, name),
                    None => self.lookup_host(theme, name),
                };
                match found {
                    Lookup::Found(sound) => return Some(sound),
                    Lookup::Silent => return None,
                    Lookup::Missing => {}
                }
            }
        }
        None
    }

    /// Every cue that resolves to a sound: the built-in names, the names the
    /// chain's packs add and the names of the chain's XDG themes.
    pub fn table(&self, preferred: &[&str]) -> BTreeMap<String, ResolvedSound> {
        let chain = self.effective_chain(preferred);
        let mut names = sound_cue_names()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        for theme in &chain {
            if let Some(pack) = self.packs.get(theme) {
                names.extend(pack.cues.keys().cloned());
            } else if let Some(host) = self.host.get(theme) {
                names.extend(host.sounds.keys().cloned());
            }
        }
        names
            .into_iter()
            .filter_map(|name| {
                let sound = self.resolve_in(&chain, &name)?;
                Some((name, sound))
            })
            .collect()
    }

    fn lookup_pack(&self, pack: &SoundPackBindings, name: &str) -> Lookup {
        let mut gain = 1.0;
        let mut current = name;
        for _ in 0..MAX_ALIAS_DEPTH {
            let Some(binding) = pack.cues.get(current) else {
                return Lookup::Missing;
            };
            gain *= binding.gain;
            match &binding.target {
                SoundTarget::File(path) => {
                    return Lookup::Found(ResolvedSound {
                        path: path.clone(),
                        gain,
                        source: pack.module_id.clone(),
                        name: current.to_owned(),
                    });
                }
                SoundTarget::Host { theme, name } => {
                    return match self.lookup_host(theme, name) {
                        Lookup::Found(sound) => Lookup::Found(ResolvedSound {
                            gain: gain * sound.gain,
                            ..sound
                        }),
                        other => other,
                    };
                }
                SoundTarget::Cue(next) => current = next,
                SoundTarget::Silent => return Lookup::Silent,
            }
        }
        Lookup::Missing
    }

    /// One name in an XDG theme and the themes it inherits.
    fn lookup_host(&self, theme: &str, name: &str) -> Lookup {
        let mut seen = HashSet::new();
        let mut queue = VecDeque::from([theme]);
        while let Some(id) = queue.pop_front() {
            if !seen.insert(id) {
                continue;
            }
            let Some(theme) = self.host.get(id) else {
                continue;
            };
            match theme.sounds.get(name) {
                Some(Some(path)) => {
                    return Lookup::Found(ResolvedSound {
                        path: path.clone(),
                        gain: 1.0,
                        source: id.to_owned(),
                        name: name.to_owned(),
                    });
                }
                Some(None) => return Lookup::Silent,
                None => queue.extend(theme.inherits.iter().map(String::as_str)),
            }
        }
        Lookup::Missing
    }
}

/// Read the XDG sound themes under each `<data dir>/sounds`. A theme split
/// over several data directories is merged, with the earlier directory
/// winning per sound.
pub fn discover_sound_themes(data_dirs: &[PathBuf]) -> Vec<HostSoundTheme> {
    let mut themes = BTreeMap::<String, HostSoundTheme>::new();
    for base in data_dirs {
        let Ok(entries) = std::fs::read_dir(base.join("sounds")) else {
            continue;
        };
        for path in entries.flatten().map(|entry| entry.path()) {
            let Some(id) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if !path.is_dir() {
                continue;
            }
            let index = std::fs::read_to_string(path.join("index.theme")).ok();
            let parsed = index.as_deref().map(parse_index_theme).unwrap_or_default();
            let directories = if parsed.directories.is_empty() {
                vec!["stereo".to_owned()]
            } else {
                parsed.directories
            };
            let theme = themes
                .entry(id.to_owned())
                .or_insert_with(|| HostSoundTheme {
                    id: id.to_owned(),
                    name: id.to_owned(),
                    inherits: Vec::new(),
                    // Without an index in any directory this is not a theme a
                    // user can pick, only overrides for one that is not installed.
                    hidden: true,
                    sounds: BTreeMap::new(),
                });
            if index.is_some() && theme.hidden && theme.inherits.is_empty() {
                theme.name = parsed.name.unwrap_or_else(|| id.to_owned());
                theme.inherits = parsed.inherits;
                theme.hidden = parsed.hidden;
            }
            for directory in directories {
                merge_sound_directory(&path, &directory, &mut theme.sounds);
            }
        }
    }
    themes.into_values().collect()
}

fn merge_sound_directory(
    theme: &Path,
    directory: &str,
    sounds: &mut BTreeMap<String, Option<PathBuf>>,
) {
    let relative = Path::new(directory);
    if !relative
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return;
    }
    let Ok(entries) = std::fs::read_dir(theme.join(relative)) else {
        return;
    };
    let mut found = BTreeMap::<String, (usize, Option<PathBuf>)>::new();
    for path in entries.flatten().map(|entry| entry.path()) {
        let (Some(name), Some(extension)) = (
            path.file_stem().and_then(|name| name.to_str()),
            path.extension().and_then(|extension| extension.to_str()),
        ) else {
            continue;
        };
        // The specification's extension order, with the marker that turns an
        // inherited sound off first.
        let Some(rank) = ["disabled", "oga", "ogg", "wav"]
            .iter()
            .position(|known| *known == extension)
        else {
            continue;
        };
        if !path.is_file() || found.get(name).is_some_and(|(known, _)| *known <= rank) {
            continue;
        }
        let target = (rank > 0).then(|| path.clone());
        found.insert(name.to_owned(), (rank, target));
    }
    for (name, (_, target)) in found {
        sounds.entry(name).or_insert(target);
    }
}

#[derive(Default)]
struct ParsedSoundIndex {
    name: Option<String>,
    inherits: Vec<String>,
    directories: Vec<String>,
    hidden: bool,
}

fn parse_index_theme(raw: &str) -> ParsedSoundIndex {
    let mut parsed = ParsedSoundIndex::default();
    let mut section = "";
    let mut profiles = BTreeMap::<&str, &str>::new();
    let list = |value: &str| {
        value
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    for line in raw.lines().map(str::trim) {
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            section = name;
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match (section, key.trim()) {
            ("Sound Theme", "Name") => parsed.name = Some(value.to_owned()),
            ("Sound Theme", "Inherits") => parsed.inherits = list(value),
            ("Sound Theme", "Directories") => parsed.directories = list(value),
            ("Sound Theme", "Hidden") => parsed.hidden = value.eq_ignore_ascii_case("true"),
            (directory, "OutputProfile") => {
                profiles.insert(directory, value);
            }
            _ => {}
        }
    }
    parsed.directories.retain(|directory| {
        profiles
            .get(directory.as_str())
            .is_none_or(|profile| *profile == "stereo")
    });
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    const OGG: &[u8] = b"OggS\0\0\0\0\0\0\0\0rest";

    fn file(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn binding(target: SoundTarget) -> SoundBinding {
        SoundBinding { target, gain: 1.0 }
    }

    fn pack(id: &str, cues: Vec<(&str, SoundBinding)>) -> SoundPackBindings {
        SoundPackBindings {
            module_id: format!("@test/{id}"),
            pack_id: id.into(),
            label: id.into(),
            inherits: None,
            cues: cues
                .into_iter()
                .map(|(name, binding)| (name.into(), binding))
                .collect(),
        }
    }

    fn path(name: &str) -> SoundTarget {
        SoundTarget::File(PathBuf::from(format!("/{name}.oga")))
    }

    fn resolved(registry: &SoundRegistry, preferred: &[&str], cue: &str) -> Option<String> {
        registry
            .resolve(preferred, cue)
            .map(|sound| sound.path.display().to_string())
    }

    #[test]
    fn a_theme_answers_with_its_stand_ins_before_the_next_theme() {
        let registry = SoundRegistry::new(
            vec![
                pack("first", vec![("notification", binding(path("first-note")))]),
                pack(
                    "second",
                    vec![
                        ("notification-critical", binding(path("second-critical"))),
                        ("window-new", binding(path("second-window"))),
                    ],
                ),
            ],
            vec!["@test/first".into(), "@test/second".into()],
            Vec::new(),
        );
        assert_eq!(
            resolved(&registry, &[], "notification-critical").as_deref(),
            Some("/first-note.oga")
        );
        assert_eq!(
            resolved(&registry, &[], "window-new").as_deref(),
            Some("/second-window.oga")
        );
        assert_eq!(
            resolved(&registry, &["@test/second"], "notification-critical").as_deref(),
            Some("/second-critical.oga")
        );
        assert_eq!(
            resolved(&registry, &["@test/missing"], "message-new-email").as_deref(),
            Some("/first-note.oga")
        );
        assert_eq!(resolved(&registry, &[], "audio-volume-change"), None);
        assert_eq!(resolved(&registry, &[], "../notification"), None);
    }

    #[test]
    fn aliases_multiply_gain_and_loops_and_silence_end_the_lookup() {
        let quiet = SoundBinding {
            target: SoundTarget::Cue("notification".into()),
            gain: 0.5,
        };
        let note = SoundBinding {
            target: path("note"),
            gain: 0.5,
        };
        let registry = SoundRegistry::new(
            vec![pack(
                "p",
                vec![
                    ("notification", note),
                    ("notification-low", quiet),
                    (
                        "window-new",
                        binding(SoundTarget::Cue("window-close".into())),
                    ),
                    (
                        "window-close",
                        binding(SoundTarget::Cue("window-new".into())),
                    ),
                    ("dialog-error", binding(SoundTarget::Silent)),
                    ("dialog-warning", binding(path("warning"))),
                ],
            )],
            vec!["@test/p".into()],
            Vec::new(),
        );
        assert_eq!(
            registry.resolve(&[], "notification-low").unwrap().gain,
            0.25
        );
        assert!(registry.resolve(&[], "window-new").is_none());
        assert!(registry.resolve(&[], "dialog-error").is_none());
        assert!(registry.resolve(&[], "authentication-error").is_none());
        let table = registry.table(&[]);
        assert!(table.contains_key("battery-low") && !table.contains_key("dialog-error"));
    }

    #[test]
    fn host_themes_merge_directories_inherit_and_honour_disabled_markers() {
        let temp = tempfile::tempdir().unwrap();
        let user = temp.path().join("user");
        let system = temp.path().join("system");
        let stereo = |root: &Path, theme: &str, name: &str| {
            root.join("sounds").join(theme).join("stereo").join(name)
        };
        file(
            &system.join("sounds/freedesktop/index.theme"),
            b"[Sound Theme]\nName=Default\nDirectories=stereo,surround\n[stereo]\nOutputProfile=stereo\n[surround]\nOutputProfile=surround51\n",
        );
        file(&stereo(&system, "freedesktop", "bell.oga"), OGG);
        file(&stereo(&system, "freedesktop", "message.oga"), OGG);
        file(&stereo(&system, "freedesktop", "message.wav"), OGG);
        file(&stereo(&system, "freedesktop", "complete.oga"), OGG);
        file(
            &system.join("sounds/freedesktop/surround/trash-empty.oga"),
            OGG,
        );
        file(&stereo(&user, "freedesktop", "message.wav"), OGG);
        file(&stereo(&user, "freedesktop", "complete.disabled"), b"");
        file(
            &system.join("sounds/ocean/index.theme"),
            b"[Sound Theme]\nName=Ocean\nInherits=freedesktop\nDirectories=stereo\n",
        );
        file(&stereo(&system, "ocean", "window-new.ogg"), OGG);

        let registry = SoundRegistry::new(
            Vec::new(),
            Vec::new(),
            discover_sound_themes(&[user.clone(), system.clone()]),
        );
        let find = |preferred: &[&str], cue| registry.resolve(preferred, cue).map(|s| s.path);
        assert_eq!(
            find(&[], "message"),
            Some(stereo(&user, "freedesktop", "message.wav"))
        );
        assert_eq!(find(&[], "complete"), None, "the user turned it off");
        assert_eq!(find(&[], "trash-empty"), None, "not a stereo directory");
        assert_eq!(find(&[], "window-new"), None);
        assert!(find(&["ocean"], "window-new").is_some());
        assert_eq!(
            find(&["ocean"], "bell"),
            Some(stereo(&system, "freedesktop", "bell.oga"))
        );
        let names = registry
            .themes()
            .into_iter()
            .map(|theme| theme.name)
            .collect::<Vec<_>>();
        assert_eq!(names, ["Default", "Ocean"]);
    }

    #[test]
    fn a_pack_inherits_a_host_theme_ahead_of_the_default_one() {
        let temp = tempfile::tempdir().unwrap();
        for theme in ["freedesktop", "ocean"] {
            let root = temp.path().join("sounds").join(theme);
            file(&root.join("index.theme"), b"[Sound Theme]\nName=T\n");
            file(&root.join("stereo/trash-empty.oga"), OGG);
        }
        let mut sea = pack("sea", vec![("notification", binding(path("wave")))]);
        sea.inherits = Some("ocean".into());
        let registry = SoundRegistry::new(
            vec![sea],
            vec!["@test/sea".into()],
            discover_sound_themes(&[temp.path().to_owned()]),
        );
        assert_eq!(
            registry.effective_chain(&[]),
            ["@test/sea", "ocean", "freedesktop"]
        );
        assert_eq!(
            registry.resolve(&[], "trash-empty").unwrap().source,
            "ocean"
        );
    }

    #[test]
    fn sound_files_are_checked_for_kind_size_and_format() {
        let temp = tempfile::tempdir().unwrap();
        let good = temp.path().join("good.oga");
        file(&good, OGG);
        let link = temp.path().join("link.oga");
        std::os::unix::fs::symlink(&good, &link).unwrap();
        assert_eq!(
            check_sound_file(&link).unwrap(),
            good.canonicalize().unwrap()
        );

        let text = temp.path().join("text.oga");
        file(&text, b"#!/bin/sh");
        assert!(matches!(
            check_sound_file(&text),
            Err(SoundFileError::Format(_))
        ));

        let huge = temp.path().join("huge.oga");
        file(&huge, OGG);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&huge)
            .unwrap()
            .set_len(MAX_SOUND_BYTES + 1)
            .unwrap();
        assert!(matches!(
            check_sound_file(&huge),
            Err(SoundFileError::TooLarge { .. })
        ));

        let fifo = temp.path().join("fifo.oga");
        let name = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: `name` is a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(matches!(
            check_sound_file(&fifo),
            Err(SoundFileError::NotAFile(_))
        ));
        assert!(check_sound_file(Path::new("good.oga")).is_err());
        assert!(check_sound_file(temp.path()).is_err());

        let module = temp.path().join("module");
        file(&module.join("sounds/a.oga"), OGG);
        std::os::unix::fs::symlink(&good, module.join("sounds/escape.oga")).unwrap();
        let handle = |path| ResourceAssetHandle::new(&module, path).unwrap();
        assert!(check_pack_sound(&handle("sounds/a.oga")).is_ok());
        assert!(check_pack_sound(&handle("sounds/escape.oga")).is_err());
        assert!(ResourceAssetHandle::new(&module, "../good.oga").is_err());
    }
}
