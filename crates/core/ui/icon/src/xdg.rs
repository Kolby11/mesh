use mesh_core_resources::{
    ResourceFingerprint, ResourcePreparationToken, SystemResourceCatalog, resource_fingerprint,
    resource_revision,
};
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use crate::host_theme::HostIcons;

pub const MAX_GLYPH_MAP_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_GLYPH_MAP_ENTRIES: usize = 100_000;
pub const MAX_FONT_BYTES: usize = 64 * 1024 * 1024;

static XDG_ICON_LOOKUP_CACHE: OnceLock<Mutex<XdgIconLookupCache>> = OnceLock::new();
/// The parsed `index.theme` set of the host icon directories. Building it
/// reads every theme's index, which cost a cold lookup tens of milliseconds
/// when it ran per name; the first Settings open queued two dozen of them.
static XDG_THEME_INDEX: OnceLock<Mutex<Option<XdgThemeIndex>>> = OnceLock::new();
const XDG_ICON_LOOKUP_CACHE_CAPACITY: usize = 2048;
const XDG_ICON_LOOKUP_CACHE_MAX_BYTES: usize = 512 * 1024;
/// Distinct host catalogs answered at once: the committed one and those a
/// profile hand-off or a preview still resolves against.
const XDG_ICON_LOOKUP_SCOPES: usize = 4;
/// Stands in for the size in the cache key of a name no size finds: a miss
/// searched every directory of the chain, so it holds for every size.
const ANY_SIZE: u32 = 0;

type FontFreshness = ResourceFingerprint;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct XdgIconLookupKey {
    theme: String,
    asset_name: String,
    size: u32,
}

impl XdgIconLookupKey {
    fn new(theme: &str, asset_name: &str, size: u32) -> Self {
        Self {
            theme: theme.into(),
            asset_name: asset_name.into(),
            size: size.max(1),
        }
    }

    fn any_size(&self) -> Self {
        Self {
            size: ANY_SIZE,
            ..self.clone()
        }
    }
}

struct XdgThemeIndex {
    revision: u64,
    icon_dirs: Vec<PathBuf>,
    icons: Arc<HostIcons>,
}

/// The host themes of `icon_dirs`, parsed again after each resource
/// revision. Between revisions [`HostIcons`] follows the disk itself.
fn theme_index(icon_dirs: &[PathBuf], revision: u64) -> Arc<HostIcons> {
    let index = XDG_THEME_INDEX.get_or_init(|| Mutex::new(None));
    let mut guard = index.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(current) = guard.as_ref()
        && current.revision == revision
        && current.icon_dirs == icon_dirs
    {
        return Arc::clone(&current.icons);
    }
    let icons = Arc::new(HostIcons::new(icon_dirs));
    *guard = Some(XdgThemeIndex {
        revision,
        icon_dirs: icon_dirs.to_vec(),
        icons: Arc::clone(&icons),
    });
    icons
}

/// Parses the host icon themes' indexes on a background thread, so the first
/// surface that asks for a host icon (Settings, opened later) does not wait
/// for every `index.theme` to be read. Later lookups share the result.
pub fn warm_host_theme_index(catalog: &SystemResourceCatalog) {
    if catalog.icon_dirs.is_empty() {
        return;
    }
    let icon_dirs = catalog.icon_dirs.clone();
    let revision = resource_revision();
    let _ = std::thread::Builder::new()
        .name("mesh-icon-index".into())
        .spawn(move || {
            theme_index(&icon_dirs, revision);
        });
}

struct XdgLookupEntry {
    path: Option<PathBuf>,
    used: u64,
}

/// Answers for one host catalog at one resource revision. Keeping the catalog
/// out of each key leaves a hit one hash of the theme and name; with the
/// directory list in every key, and a recency queue searched for it, a hit
/// among 512 entries cost about 40 µs.
struct XdgLookupScope {
    revision: u64,
    icon_dirs: Vec<PathBuf>,
    entries: HashMap<XdgIconLookupKey, XdgLookupEntry>,
    bytes: usize,
    used: u64,
}

#[derive(Default)]
struct XdgIconLookupCache {
    scopes: Vec<XdgLookupScope>,
    clock: u64,
}

impl XdgIconLookupCache {
    fn scope(&mut self, icon_dirs: &[PathBuf], revision: u64) -> &mut XdgLookupScope {
        self.clock += 1;
        let clock = self.clock;
        let same_dirs = |scope: &XdgLookupScope| {
            scope.icon_dirs.len() == icon_dirs.len()
                && scope
                    .icon_dirs
                    .iter()
                    .zip(icon_dirs)
                    .all(|(known, asked)| known.as_os_str() == asked.as_os_str())
        };
        let index = match self.scopes.iter().position(same_dirs) {
            Some(index) => index,
            None => {
                if self.scopes.len() >= XDG_ICON_LOOKUP_SCOPES
                    && let Some(oldest) = (0..self.scopes.len())
                        .min_by_key(|index| self.scopes[*index].used)
                {
                    self.scopes.swap_remove(oldest);
                }
                self.scopes.push(XdgLookupScope {
                    revision,
                    icon_dirs: icon_dirs.to_vec(),
                    entries: HashMap::new(),
                    bytes: 0,
                    used: clock,
                });
                self.scopes.len() - 1
            }
        };
        let scope = &mut self.scopes[index];
        if scope.revision != revision {
            scope.revision = revision;
            scope.entries.clear();
            scope.bytes = 0;
        }
        scope.used = clock;
        scope
    }
}

impl XdgLookupScope {
    /// The answer for `key`, or for its name at every size.
    fn get(&mut self, key: &XdgIconLookupKey) -> Option<Option<PathBuf>> {
        let used = self.used;
        if let Some(entry) = self.entries.get_mut(key) {
            entry.used = used;
            return Some(entry.path.clone());
        }
        let miss = self.entries.get_mut(&key.any_size())?;
        miss.used = used;
        Some(None)
    }

    fn insert(&mut self, key: XdgIconLookupKey, path: Option<PathBuf>) {
        let weight = xdg_lookup_cache_weight(&key, path.as_ref());
        if weight > XDG_ICON_LOOKUP_CACHE_MAX_BYTES {
            return;
        }
        if let Some(previous) = self.entries.remove(&key) {
            self.bytes = self
                .bytes
                .saturating_sub(xdg_lookup_cache_weight(&key, previous.path.as_ref()));
        }
        if self.entries.len() >= XDG_ICON_LOOKUP_CACHE_CAPACITY
            || self.bytes.saturating_add(weight) > XDG_ICON_LOOKUP_CACHE_MAX_BYTES
        {
            self.evict_least_recent(weight);
        }
        self.bytes = self.bytes.saturating_add(weight);
        self.entries.insert(
            key,
            XdgLookupEntry {
                path,
                used: self.used,
            },
        );
    }

    /// Drop the least recently used eighth, and more while `incoming` bytes
    /// still do not fit, so a full cache pays for one scan per many inserts.
    fn evict_least_recent(&mut self, incoming: usize) {
        let mut by_use: Vec<_> = self
            .entries
            .iter()
            .map(|(key, entry)| (entry.used, key.clone()))
            .collect();
        by_use.sort_unstable_by_key(|(used, _)| *used);
        let batch = (XDG_ICON_LOOKUP_CACHE_CAPACITY / 8).max(1);
        for (evicted, (_, key)) in by_use.into_iter().enumerate() {
            if evicted >= batch
                && self.bytes.saturating_add(incoming) <= XDG_ICON_LOOKUP_CACHE_MAX_BYTES
            {
                break;
            }
            if let Some(previous) = self.entries.remove(&key) {
                self.bytes = self
                    .bytes
                    .saturating_sub(xdg_lookup_cache_weight(&key, previous.path.as_ref()));
            }
        }
    }
}

fn xdg_lookup_cache_weight(key: &XdgIconLookupKey, value: Option<&PathBuf>) -> usize {
    size_of::<XdgIconLookupKey>()
        .saturating_add(key.theme.len())
        .saturating_add(key.asset_name.len())
        .saturating_add(size_of::<XdgLookupEntry>())
        .saturating_add(value.map_or(0, |path| path.as_os_str().len()))
        .max(1)
}

/// Look up a glyph codepoint by name from a font pack's codepoints file.
/// Used by the binding resolver when a mapping target points at a font
/// alias declared in `mesh.contributes.icons[].requires.fonts`.
pub fn lookup_glyph_codepoint(glyph_map_path: &Path, glyph_name: &str) -> Option<u32> {
    lookup_codepoint(glyph_map_path, glyph_name)
}

/// Parse a complete glyph map during resource preparation. JSON maps contain
/// one Unicode scalar per glyph; the text fallback is Google's `name hex`
/// format. A malformed entry rejects the complete map so a candidate cannot
/// publish a pack whose aliases only fail later during rendering.
pub fn parse_glyph_map_bytes(bytes: &[u8]) -> Result<HashMap<String, u32>, String> {
    parse_glyph_map_bytes_with_cancellation(bytes, &ResourcePreparationToken::new())
}

/// Parse a glyph map while allowing a superseded resource candidate to stop
/// cooperatively. The input remains bounded by [`MAX_GLYPH_MAP_BYTES`], and
/// the token is checked for every entry/line so a large valid map does not
/// monopolize the preparation worker after cancellation.
pub fn parse_glyph_map_bytes_with_cancellation(
    bytes: &[u8],
    cancellation: &ResourcePreparationToken,
) -> Result<HashMap<String, u32>, String> {
    if cancellation.is_cancelled() {
        return Err("resource preparation cancelled".into());
    }
    if bytes.len() > MAX_GLYPH_MAP_BYTES {
        return Err(format!("glyph map exceeds {} bytes", MAX_GLYPH_MAP_BYTES));
    }
    let raw = std::str::from_utf8(bytes).map_err(|_| "glyph map is not UTF-8".to_string())?;
    let trimmed = raw.trim_start();
    if trimmed.starts_with('{') {
        let mut json = serde_json::Deserializer::from_str(raw);
        let result = serde::Deserializer::deserialize_any(&mut json, JsonGlyphMap { cancellation })
            .and_then(|result| json.end().map(|()| result))
            .map_err(|error| format!("glyph map JSON is invalid: {error}"))?;
        if result.is_empty() {
            return Err("glyph map contains no entries".into());
        }
        return Ok(result);
    }

    let mut result = HashMap::new();
    for (line_number, line) in raw.lines().enumerate() {
        if cancellation.is_cancelled() {
            return Err("resource preparation cancelled".into());
        }
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let name = parts
            .next()
            .ok_or_else(|| format!("glyph map line {} is missing a name", line_number + 1))?;
        let codepoint = parts
            .next()
            .ok_or_else(|| format!("glyph map line {} is missing a codepoint", line_number + 1))?;
        if parts.next().is_some() {
            return Err(format!(
                "glyph map line {} has more than two fields",
                line_number + 1
            ));
        }
        if result.len() >= MAX_GLYPH_MAP_ENTRIES {
            return Err(format!(
                "glyph map contains more than {} entries",
                MAX_GLYPH_MAP_ENTRIES
            ));
        }
        if name.trim().is_empty() {
            return Err(format!(
                "glyph map line {} has an empty name",
                line_number + 1
            ));
        }
        let codepoint = u32::from_str_radix(codepoint, 16).map_err(|_| {
            format!(
                "glyph map line {} has an invalid codepoint",
                line_number + 1
            )
        })?;
        if codepoint > char::MAX as u32
            || (0xD800..=0xDFFF).contains(&codepoint)
            || char::from_u32(codepoint).is_none()
        {
            return Err(format!(
                "glyph map line {} has an invalid Unicode codepoint",
                line_number + 1
            ));
        }
        if result.insert(name.to_string(), codepoint).is_some() {
            return Err(format!("glyph map contains duplicate glyph '{name}'"));
        }
    }
    if result.is_empty() {
        return Err("glyph map contains no entries".into());
    }
    Ok(result)
}

/// Reads a JSON glyph map entry by entry, so a repeated name is seen before
/// a map type could collapse it.
struct JsonGlyphMap<'a> {
    cancellation: &'a ResourcePreparationToken,
}

impl<'de> serde::de::Visitor<'de> for JsonGlyphMap<'_> {
    type Value = HashMap<String, u32>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("an object of glyph names to single characters")
    }

    fn visit_map<A>(self, mut entries: A) -> Result<Self::Value, A::Error>
    where
        A: serde::de::MapAccess<'de>,
    {
        use serde::de::Error;

        let mut result = HashMap::new();
        while let Some(name) = entries.next_key::<String>()? {
            if self.cancellation.is_cancelled() {
                return Err(A::Error::custom("resource preparation cancelled"));
            }
            if result.len() >= MAX_GLYPH_MAP_ENTRIES {
                return Err(A::Error::custom(format!(
                    "glyph map contains more than {MAX_GLYPH_MAP_ENTRIES} entries"
                )));
            }
            if name.trim().is_empty() {
                return Err(A::Error::custom("glyph map contains an empty glyph name"));
            }
            let value = entries.next_value::<serde_json::Value>()?;
            let Some(value) = value.as_str() else {
                return Err(A::Error::custom(format!(
                    "glyph '{name}' must map to one Unicode character"
                )));
            };
            let mut chars = value.chars();
            let Some(character) = chars.next() else {
                return Err(A::Error::custom(format!(
                    "glyph '{name}' maps to an empty value"
                )));
            };
            if chars.next().is_some() {
                return Err(A::Error::custom(format!(
                    "glyph '{name}' must map to exactly one Unicode character"
                )));
            }
            if result.contains_key(&name) {
                return Err(A::Error::custom(format!(
                    "glyph map contains duplicate glyph '{name}'"
                )));
            }
            result.insert(name, character as u32);
        }
        Ok(result)
    }
}

/// Validate a complete font file while the resource candidate is being
/// prepared. Rendering still owns rasterization, but it should never be the
/// first code path to discover that a published pack is not a font.
pub fn validate_font_bytes(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > MAX_FONT_BYTES {
        return Err(format!("font file exceeds {MAX_FONT_BYTES} bytes"));
    }
    let face = ttf_parser::Face::parse(bytes, 0)
        .map_err(|error| format!("font file is invalid: {error:?}"))?;
    if face.number_of_glyphs() == 0 {
        return Err("font file contains no glyphs".into());
    }
    Ok(())
}

pub(crate) fn prepared_icon_in_theme(
    catalog: &SystemResourceCatalog,
    theme: &str,
    name: &str,
    size: u32,
) -> Option<Option<PathBuf>> {
    let key = XdgIconLookupKey::new(theme, name, size);
    let mut cache = XDG_ICON_LOOKUP_CACHE.get()?.try_lock().ok()?;
    cache
        .scope(&catalog.icon_dirs, resource_revision())
        .get(&key)
}

pub fn find_icon_in_theme_with_catalog(
    catalog: &SystemResourceCatalog,
    theme: &str,
    asset_name: &str,
    size: u32,
) -> Option<PathBuf> {
    find_icon_in_theme(catalog, theme, asset_name, size, false)
}

/// [`find_icon_in_theme_with_catalog`], except that a name cached as absent
/// is searched for again. Host icon directories are not watched, so only a
/// caller can tell that a miss is old enough to doubt.
pub(crate) fn recheck_icon_in_theme(
    catalog: &SystemResourceCatalog,
    theme: &str,
    asset_name: &str,
    size: u32,
) -> Option<PathBuf> {
    find_icon_in_theme(catalog, theme, asset_name, size, true)
}

fn find_icon_in_theme(
    catalog: &SystemResourceCatalog,
    theme: &str,
    asset_name: &str,
    size: u32,
    recheck_misses: bool,
) -> Option<PathBuf> {
    let revision = resource_revision();
    let key = XdgIconLookupKey::new(theme, asset_name, size);
    let cache = XDG_ICON_LOOKUP_CACHE.get_or_init(|| Mutex::new(XdgIconLookupCache::default()));
    if let Ok(mut guard) = cache.lock()
        && let Some(cached) = guard.scope(&catalog.icon_dirs, revision).get(&key)
        && (cached.is_some() || !recheck_misses)
    {
        return cached;
    }

    let path = theme_index(&catalog.icon_dirs, revision).find_icon(asset_name, key.size, theme);

    if let Ok(mut guard) = cache.lock() {
        let key = if path.is_some() { key } else { key.any_size() };
        guard
            .scope(&catalog.icon_dirs, revision)
            .insert(key, path.clone());
    }
    path
}

static CODEPOINTS_CACHE: OnceLock<Mutex<CodepointsCache>> = OnceLock::new();
const CODEPOINTS_CACHE_CAPACITY: usize = 128;
const CODEPOINTS_CACHE_MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CodepointsCacheKey {
    path: PathBuf,
    revision: u64,
    fingerprint: FontFreshness,
}

#[derive(Debug, Default)]
struct CodepointsCache {
    entries: HashMap<CodepointsCacheKey, HashMap<String, u32>>,
    order: VecDeque<CodepointsCacheKey>,
    bytes: usize,
}

impl CodepointsCache {
    fn get(&mut self, key: &CodepointsCacheKey, glyph_name: &str) -> Option<Option<u32>> {
        let value = self
            .entries
            .get(key)
            .map(|codepoints| codepoints.get(glyph_name).copied());
        if value.is_some() {
            self.order.retain(|existing| existing != key);
            self.order.push_back(key.clone());
        }
        value
    }

    fn insert(&mut self, key: CodepointsCacheKey, value: HashMap<String, u32>) {
        let weight = codepoints_cache_weight(&key, &value);
        if weight > CODEPOINTS_CACHE_MAX_BYTES {
            return;
        }
        if let Some(previous) = self.entries.remove(&key) {
            self.bytes = self
                .bytes
                .saturating_sub(codepoints_cache_weight(&key, &previous));
        }
        self.order.retain(|existing| existing != &key);
        while self.entries.len() >= CODEPOINTS_CACHE_CAPACITY
            || self.bytes.saturating_add(weight) > CODEPOINTS_CACHE_MAX_BYTES
        {
            let Some(evicted) = self.order.pop_front() else {
                break;
            };
            if let Some(value) = self.entries.remove(&evicted) {
                self.bytes = self
                    .bytes
                    .saturating_sub(codepoints_cache_weight(&evicted, &value));
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, value);
        self.bytes = self.bytes.saturating_add(weight);
    }
}

fn codepoints_cache_weight(key: &CodepointsCacheKey, value: &HashMap<String, u32>) -> usize {
    let key_bytes = size_of::<CodepointsCacheKey>()
        .saturating_add(key.path.as_os_str().len())
        .saturating_add(2 * size_of::<usize>());
    let map_bytes = size_of::<HashMap<String, u32>>()
        .saturating_add(value.capacity().saturating_mul(size_of::<(String, u32)>()));
    let names = value
        .keys()
        .map(|name| name.capacity().saturating_add(size_of::<String>()))
        .fold(0usize, usize::saturating_add);
    key_bytes
        .saturating_add(map_bytes)
        .saturating_add(names)
        .max(1)
}

fn lookup_codepoint(path: &Path, glyph_name: &str) -> Option<u32> {
    let fingerprint = font_freshness(path)?;
    let key = CodepointsCacheKey {
        path: path.to_path_buf(),
        revision: resource_revision(),
        fingerprint,
    };
    let cache = CODEPOINTS_CACHE.get_or_init(|| Mutex::new(CodepointsCache::default()));
    {
        let mut guard = cache.lock().ok()?;
        if let Some(codepoint) = guard.get(&key, glyph_name) {
            return codepoint;
        }
    }
    let parsed = parse_codepoints_file(path)?;
    let codepoint = parsed.get(glyph_name).copied();
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, parsed);
    }
    codepoint
}

fn parse_codepoints_file(path: &Path) -> Option<HashMap<String, u32>> {
    let bytes = read_bounded_file(path, MAX_GLYPH_MAP_BYTES)?;
    parse_glyph_map_bytes(&bytes).ok()
}

fn read_bounded_file(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.by_ref()
        .take(u64::try_from(max_bytes.saturating_add(1)).ok()?)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= max_bytes).then_some(bytes)
}

/// Inspect the font's `fvar` table to discover which variable-font axes
/// it actually exposes. Returns conservative defaults (everything off)
/// when the font can't be parsed; the painter then silently ignores
/// CSS `--icon-*` properties that don't match.
fn font_freshness(path: &Path) -> Option<FontFreshness> {
    resource_fingerprint(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_glyph_maps_reject_repeated_names_and_trailing_content() {
        let error =
            parse_glyph_map_bytes(br#"{"settings":"a","close":"b","settings":"c"}"#).unwrap_err();
        assert!(error.contains("duplicate glyph 'settings'"), "{error}");
        assert!(parse_glyph_map_bytes(br#"{"settings":"a"} {"close":"b"}"#).is_err());
        assert!(parse_glyph_map_bytes(b"{}").unwrap_err().contains("no entries"));
    }

    #[test]
    fn parses_json_glyph_maps_without_truncating_unicode() {
        let glyphs =
            parse_glyph_map_bytes(r#"{"settings":"\uE000","wide":"😀"}"#.as_bytes()).unwrap();
        assert_eq!(glyphs.get("settings"), Some(&0xE000));
        assert_eq!(glyphs.get("wide"), Some(&0x1F600));
    }

    #[test]
    fn rejects_multi_character_json_values() {
        let error = parse_glyph_map_bytes(br#"{"settings":"ab"}"#).unwrap_err();
        assert!(error.contains("exactly one Unicode character"));
    }

    #[test]
    fn rejects_malformed_middle_text_entries() {
        let error =
            parse_glyph_map_bytes(b"settings e000\nvolume not-hex\nclose e001").unwrap_err();
        assert!(error.contains("line 2"));
    }

    #[test]
    fn cancelled_glyph_map_preparation_does_not_return_partial_entries() {
        let cancellation = ResourcePreparationToken::new();
        cancellation.cancel();
        let error = parse_glyph_map_bytes_with_cancellation(
            br#"{"settings":"\uE000","volume":"\uE001"}"#,
            &cancellation,
        )
        .unwrap_err();
        assert_eq!(error, "resource preparation cancelled");
    }

    /// A miss searched every directory, so it answers prepared lookups at
    /// other sizes; a hit stays size-specific.
    #[test]
    fn misses_are_cached_for_every_size() {
        let temp = tempfile::tempdir().unwrap();
        let theme = temp.path().join("hicolor");
        std::fs::create_dir_all(theme.join("16x16/apps")).unwrap();
        std::fs::write(
            theme.join("index.theme"),
            "[Icon Theme]\nName=hicolor\nComment=test\nDirectories=16x16/apps\n\n[16x16/apps]\nSize=16\nType=Fixed\n",
        )
        .unwrap();
        std::fs::write(theme.join("16x16/apps/present.png"), "png").unwrap();
        let catalog = SystemResourceCatalog::from_icon_dirs(vec![temp.path().into()]);

        // Other tests advance the shared resource revision, which empties
        // the cache; retry until one attempt runs within a single revision.
        for _ in 0..100 {
            let revision = resource_revision();
            assert_eq!(find_icon_in_theme_with_catalog(&catalog, "hicolor", "absent", 24), None);
            let absent = prepared_icon_in_theme(&catalog, "hicolor", "absent", 16);
            assert!(find_icon_in_theme_with_catalog(&catalog, "hicolor", "present", 24).is_some());
            let present = prepared_icon_in_theme(&catalog, "hicolor", "present", 24);
            let other_size = prepared_icon_in_theme(&catalog, "hicolor", "present", 16);
            if resource_revision() != revision {
                continue;
            }
            assert_eq!(absent, Some(None));
            assert!(present.is_some_and(|path| path.is_some()));
            assert_eq!(other_size, None);
            return;
        }
        panic!("the resource revision never held still");
    }

    #[test]
    #[ignore = "release cost of a cached host lookup"]
    fn cached_host_lookup_cost() {
        let temp = tempfile::tempdir().unwrap();
        let dirs: Vec<PathBuf> = (0..8)
            .map(|index| temp.path().join(format!("data-{index}/share/icons")))
            .collect();
        let theme = dirs[0].join("hicolor");
        std::fs::create_dir_all(theme.join("16x16/apps")).unwrap();
        std::fs::write(
            theme.join("index.theme"),
            "[Icon Theme]\nName=hicolor\nComment=test\nDirectories=16x16/apps\n\n[16x16/apps]\nSize=16\nType=Fixed\n",
        )
        .unwrap();
        let catalog = SystemResourceCatalog::from_icon_dirs(dirs);
        let mut names = Vec::new();
        for entries in [64usize, 512, 2000] {
            while names.len() < entries {
                let name = format!("absent-app-{}", names.len());
                assert_eq!(find_icon_in_theme_with_catalog(&catalog, "hicolor", &name, 24), None);
                names.push(name);
            }
            let rounds = (4_000 / entries).max(1);
            let started = std::time::Instant::now();
            for _ in 0..rounds {
                for name in &names {
                    assert_eq!(find_icon_in_theme_with_catalog(&catalog, "hicolor", name, 24), None);
                }
            }
            let worker = started.elapsed().as_nanos() as f64 / (rounds * entries) as f64;
            let started = std::time::Instant::now();
            for _ in 0..rounds {
                for name in &names {
                    assert_eq!(prepared_icon_in_theme(&catalog, "hicolor", name, 24), Some(None));
                }
            }
            let prepared = started.elapsed().as_nanos() as f64 / (rounds * entries) as f64;
            eprintln!(
                "cached host lookup: {entries} entries, {worker:.0} ns per worker hit, {prepared:.0} ns per prepared hit"
            );
        }
    }

    #[test]
    fn a_rechecked_miss_finds_an_icon_installed_since() {
        let temp = tempfile::tempdir().unwrap();
        let apps = temp.path().join("hicolor/16x16/apps");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(
            temp.path().join("hicolor/index.theme"),
            "[Icon Theme]\nName=hicolor\nComment=test\nDirectories=16x16/apps\n\n[16x16/apps]\nSize=16\nType=Fixed\n",
        )
        .unwrap();
        let catalog = SystemResourceCatalog::from_icon_dirs(vec![temp.path().into()]);
        let find = || find_icon_in_theme_with_catalog(&catalog, "hicolor", "installed-later", 16);
        assert_eq!(find(), None);

        let installed = apps.join("installed-later.png");
        std::fs::write(&installed, "png").unwrap();
        std::thread::sleep(crate::host_theme::LISTING_RECHECK);
        assert_eq!(
            recheck_icon_in_theme(&catalog, "hicolor", "installed-later", 16),
            Some(installed.clone())
        );
        assert_eq!(find(), Some(installed), "the recheck replaces the cached miss");
    }

    #[test]
    fn the_lookup_cache_stays_bounded_and_keeps_recent_answers() {
        let mut cache = XdgIconLookupCache::default();
        let dirs = [PathBuf::from("/nonexistent/mesh-icons")];
        let key = |index: usize| XdgIconLookupKey::new("hicolor", &format!("name-{index}"), 16);
        for index in 0..XDG_ICON_LOOKUP_CACHE_CAPACITY * 3 {
            let scope = cache.scope(&dirs, 1);
            scope.insert(key(index).any_size(), None);
            // The first name is asked for throughout.
            assert_eq!(cache.scope(&dirs, 1).get(&key(0)), Some(None));
        }
        let scope = cache.scope(&dirs, 1);
        assert!(scope.entries.len() <= XDG_ICON_LOOKUP_CACHE_CAPACITY);
        assert!(scope.bytes <= XDG_ICON_LOOKUP_CACHE_MAX_BYTES);
        assert_eq!(
            scope.get(&key(XDG_ICON_LOOKUP_CACHE_CAPACITY * 3 - 1)),
            Some(None)
        );
        assert_eq!(scope.get(&key(1)), None);

        assert_eq!(cache.scope(&dirs, 2).get(&key(0)), None);
        for index in 0..XDG_ICON_LOOKUP_SCOPES * 2 {
            cache.scope(&[PathBuf::from(format!("/nonexistent/{index}"))], 2);
        }
        assert_eq!(cache.scopes.len(), XDG_ICON_LOOKUP_SCOPES);
    }

    #[test]
    #[ignore = "release cost of preparing the shipped glyph map"]
    fn glyph_map_parse_cost() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../modules/icon-packs/material-symbols/codepoints.json");
        let bytes = std::fs::read(path).unwrap();
        for _ in 0..5 {
            let started = std::time::Instant::now();
            let glyphs = parse_glyph_map_bytes(&bytes).unwrap();
            eprintln!(
                "glyph map: {} bytes, {} glyphs, parsed in {:.2} ms",
                bytes.len(),
                glyphs.len(),
                started.elapsed().as_secs_f64() * 1e3
            );
        }
    }

    #[test]
    fn rejects_invalid_font_bytes() {
        let error = validate_font_bytes(b"not a font").unwrap_err();
        assert!(error.contains("invalid"));
    }

    #[test]
    fn resource_revision_invalidates_cached_glyph_maps() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("codepoints.json");
        std::fs::write(&path, r#"{"settings":"\uE000"}"#).unwrap();
        assert_eq!(lookup_glyph_codepoint(&path, "settings"), Some(0xE000));

        std::fs::write(&path, r#"{"settings":"\uE001"}"#).unwrap();
        mesh_core_resources::advance_resource_revision();
        assert_eq!(lookup_glyph_codepoint(&path, "settings"), Some(0xE001));
    }
}
