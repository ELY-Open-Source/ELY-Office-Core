mod notdef;

use crate::face::name_key;
use crate::memory::{FontData, Store, held, hold};
use crate::{FaceInfo, FontStyle, LayoutError};
use eoc_model::memory::{Category, Scope};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use ttf_parser::{Face, PlatformId, Tag, cmap};

const FILE_BYTES: u64 = 256 * 1024 * 1024;
const FACE_LIMIT: u32 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FontId {
    pub digest: [u8; 32],
    pub index: u32,
    pub embedded: bool,
}

type FamilyNames = Arc<BTreeSet<String>>;
type RegisteredFaces = Arc<[(FontId, FamilyNames)]>;

/// Immutable matching inputs, independent of registration order and shaping caches.
#[derive(Clone, Eq, PartialEq)]
pub struct FontEnvironment {
    faces: RegisteredFaces,
    aliases: Arc<HashMap<String, String>>,
}

impl fmt::Debug for FontEnvironment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontEnvironment")
            .field("faces", &self.faces.len())
            .field("aliases", &self.aliases.len())
            .finish_non_exhaustive()
    }
}

struct Source {
    path: Option<PathBuf>,
    data: OnceLock<FontData>,
    // Copies of a font set share this file, so the set that registered it pays for its bytes.
    home: Option<Scope>,
}

#[derive(Clone)]
struct Record {
    info: FaceInfo,
    source: Arc<Source>,
    cmap: Arc<[u8]>,
    subtable: u16,
    symbol: bool,
    names: FamilyNames,
}

#[derive(Default)]
pub struct Fonts {
    records: BTreeMap<FontId, Record>,
    registered: OnceLock<RegisteredFaces>,
    aliases: Arc<HashMap<String, String>>,
    pub(crate) cache: Arc<Store>,
    pub(crate) home: OnceLock<Scope>,
}

#[derive(Debug, Default)]
pub struct Discovery {
    pub faces: Vec<FontId>,
    pub failures: Vec<(PathBuf, LayoutError)>,
}

// Use rustybuzz's nominal map for both coverage and shaping.
fn select_cmap(table: cmap::Table<'_>) -> Result<(u16, bool), LayoutError> {
    use PlatformId::{Unicode, Windows};
    let order = [
        (Windows, 0),
        (Windows, 10),
        (Unicode, 6),
        (Unicode, 4),
        (Windows, 1),
        (Unicode, 3),
        (Unicode, 2),
        (Unicode, 1),
        (Unicode, 0),
    ];
    for (platform, encoding) in order {
        if let Some(index) = table
            .subtables
            .into_iter()
            .position(|sub| sub.platform_id == platform && sub.encoding_id == encoding)
        {
            return Ok((index as u16, platform == Windows && encoding == 0));
        }
    }
    Err(LayoutError::InvalidFont)
}

fn read(path: &Path, scope: Option<&Scope>) -> Result<Arc<[u8]>, LayoutError> {
    let file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    if size > FILE_BYTES {
        return Err(LayoutError::ResourceLimit);
    }
    // The buffer and its shared copy exist side by side while the copy is made.
    let _room = scope
        .map(|scope| scope.reserve(Category::Scratch, size * 2))
        .transpose()?;
    let mut data = Vec::new();
    data.try_reserve_exact(size as usize)
        .map_err(|_| LayoutError::ResourceLimit)?;
    file.take(FILE_BYTES + 1).read_to_end(&mut data)?;
    if data.len() as u64 > FILE_BYTES {
        return Err(LayoutError::ResourceLimit);
    }
    Ok(data.into())
}

impl From<std::io::Error> for LayoutError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.kind())
    }
}

impl Fonts {
    /// Copy the registered faces and aliases with an empty shaping cache.
    pub fn fork(&self) -> Self {
        Self {
            records: self.records.clone(),
            registered: self.registered.clone(),
            aliases: self.aliases.clone(),
            cache: Arc::default(),
            home: OnceLock::new(),
        }
    }

    /// Capture all registered faces and aliases, including unnamed fallback candidates.
    pub fn environment(&self) -> FontEnvironment {
        let faces = self.registered.get_or_init(|| {
            self.records
                .iter()
                .map(|(&id, record)| (id, record.names.clone()))
                .collect()
        });
        FontEnvironment {
            faces: faces.clone(),
            aliases: self.aliases.clone(),
        }
    }

    pub fn add_embedded(&mut self, bytes: Arc<[u8]>) -> Result<Vec<FontId>, LayoutError> {
        self.register(bytes, None, None)
    }

    pub fn add_embedded_as(
        &mut self,
        family: &str,
        bytes: Arc<[u8]>,
    ) -> Result<Vec<FontId>, LayoutError> {
        if family.contains(char::is_control) || name_key(family).is_empty() {
            return Err(LayoutError::InvalidStyle);
        }
        self.register(bytes, None, Some(family))
    }

    pub fn load_file(&mut self, path: &Path) -> Result<Vec<FontId>, LayoutError> {
        let path = path.canonicalize()?;
        self.register(read(&path, self.scope())?, Some(path), None)
    }

    fn register(
        &mut self,
        bytes: Arc<[u8]>,
        path: Option<PathBuf>,
        declared: Option<&str>,
    ) -> Result<Vec<FontId>, LayoutError> {
        let count = ttf_parser::fonts_in_collection(&bytes).unwrap_or(1);
        if count == 0 {
            return Err(LayoutError::InvalidFont);
        }
        if count > FACE_LIMIT || bytes.len() as u64 > FILE_BYTES {
            return Err(LayoutError::ResourceLimit);
        }
        let digest = Sha256::digest(&bytes).into();
        let source = Arc::new(Source {
            home: self.scope().cloned(),
            data: OnceLock::new(),
            path,
        });
        let mut records = Vec::with_capacity(count as usize);
        let mut cmap_bytes = 0;
        for index in 0..count {
            let face = Face::parse(&bytes, index).map_err(|_| LayoutError::InvalidFont)?;
            let info = FaceInfo::read(&face)?;
            let names = Arc::new(info.names.iter().map(|s| name_key(s)).collect());
            let table = face
                .raw_face()
                .table(Tag::from_bytes(b"cmap"))
                .ok_or(LayoutError::InvalidFont)?;
            cmap_bytes += table.len() as u64;
            if cmap_bytes > FILE_BYTES {
                return Err(LayoutError::ResourceLimit);
            }
            let cmap = cmap::Table::parse(table).ok_or(LayoutError::InvalidFont)?;
            let (subtable, symbol) = select_cmap(cmap)?;
            let id = FontId {
                digest,
                index,
                embedded: source.path.is_none(),
            };
            records.push((
                id,
                Record {
                    info,
                    names,
                    cmap: table.into(),
                    subtable,
                    symbol,
                    source: source.clone(),
                },
            ));
        }
        if let Some(path) = &source.path {
            let stale: Vec<_> = self
                .records
                .iter()
                .filter_map(|(&id, record)| {
                    (id.digest != digest && record.source.path.as_ref() == Some(path)).then_some(id)
                })
                .collect();
            for id in stale {
                self.remove(id);
            }
        } else {
            source
                .data
                .set(hold(source.home.as_ref(), digest, bytes)?)
                .map_err(|_| LayoutError::InvalidFont)?;
        }
        let family = declared.map(name_key);
        if count > 1
            && let Some(key) = &family
            && !records.iter().any(|(_, r)| r.names.contains(key))
        {
            return Err(LayoutError::InvalidFont);
        }
        let mut ids = Vec::with_capacity(records.len());
        for (id, record) in records {
            if id.embedded {
                let entry = self.records.entry(id).or_insert_with(|| {
                    self.registered.take();
                    record
                });
                if count == 1
                    && let (Some(name), Some(key)) = (declared, &family)
                    && !entry.names.contains(key)
                {
                    self.registered.take();
                    Arc::make_mut(&mut entry.names).insert(key.clone());
                    entry.info.names.push(name.to_owned());
                }
            } else if self.records.insert(id, record).is_none() {
                self.registered.take();
            }
            ids.push(id);
        }
        Ok(ids)
    }

    pub fn info(&self, id: FontId) -> Result<&FaceInfo, LayoutError> {
        self.records
            .get(&id)
            .map(|record| &record.info)
            .ok_or(LayoutError::MissingFont)
    }

    pub fn bytes(&self, id: FontId) -> Result<&[u8], LayoutError> {
        Ok(self.source(id)?.as_ref())
    }

    pub fn shared_bytes(&self, id: FontId) -> Result<Arc<[u8]>, LayoutError> {
        self.source(id).cloned()
    }

    fn source(&self, id: FontId) -> Result<&Arc<[u8]>, LayoutError> {
        let source = &self
            .records
            .get(&id)
            .ok_or(LayoutError::MissingFont)?
            .source;
        if let Some(data) = source.data.get() {
            return Ok(&data.0);
        }
        let home = source.home.as_ref();
        if let Some(data) = held(home, id.digest) {
            return Ok(&source.data.get_or_init(|| data).0);
        }
        let path = source.path.as_deref().ok_or(LayoutError::InvalidFont)?;
        let data = read(path, home)?;
        if <[u8; 32]>::from(Sha256::digest(&data)) != id.digest {
            return Err(LayoutError::FontChanged);
        }
        let data = hold(home, id.digest, data)?;
        Ok(&source.data.get_or_init(|| data).0)
    }

    pub fn faces(&self) -> impl Iterator<Item = (FontId, &FaceInfo)> {
        self.records.iter().map(|(&id, record)| (id, &record.info))
    }

    pub fn remove(&mut self, id: FontId) -> bool {
        if self.records.remove(&id).is_none() {
            return false;
        }
        self.registered.take();
        self.cache.lock().remove(id);
        true
    }

    pub fn alias(&mut self, alias: &str, family: &str) -> Result<(), LayoutError> {
        if alias.contains(char::is_control) || family.contains(char::is_control) {
            return Err(LayoutError::InvalidStyle);
        }
        let from = name_key(alias);
        let to = name_key(family);
        if from.is_empty() || to.is_empty() {
            return Err(LayoutError::InvalidStyle);
        }
        let mut name = to.as_str();
        loop {
            if name == from {
                return Err(LayoutError::InvalidStyle);
            }
            let Some(next) = self.aliases.get(name) else {
                break;
            };
            name = next;
        }
        if self.aliases.get(&from) != Some(&to) {
            Arc::make_mut(&mut self.aliases).insert(from, to);
        }
        Ok(())
    }

    pub fn candidates(
        &self,
        families: &[String],
        style: FontStyle,
    ) -> Vec<(FontId, Option<usize>)> {
        let keys: Vec<_> = families
            .iter()
            .map(|s| {
                let mut key = name_key(s);
                while let Some(other) = self.aliases.get(&key) {
                    key = other.to_owned();
                }
                key
            })
            .collect();
        let mut matches: Vec<_> = self
            .records
            .iter()
            .filter_map(|(&id, record)| {
                let family = keys.iter().position(|key| record.names.contains(key));
                (!record.symbol || family.is_some()).then(|| (id, family, record.info.rank(style)))
            })
            .collect();
        matches
            .sort_by_key(|(id, family, rank)| (family.unwrap_or(usize::MAX), !id.embedded, *rank));
        matches
            .into_iter()
            .map(|(id, family, _)| (id, family))
            .collect()
    }

    pub fn covers(&self, id: FontId, c: char) -> Result<bool, LayoutError> {
        let record = self.records.get(&id).ok_or(LayoutError::MissingFont)?;
        let cmap = cmap::Table::parse(&record.cmap).ok_or(LayoutError::InvalidFont)?;
        let map = cmap
            .subtables
            .get(record.subtable)
            .ok_or(LayoutError::InvalidFont)?;
        let cp = u32::from(c);
        let mut glyph = map.glyph_index(cp);
        if glyph.is_none() && record.symbol && cp <= 0xff {
            glyph = map.glyph_index(0xf000 + cp);
        }
        Ok(glyph.is_some_and(|id| id.0 != 0))
    }

    pub fn discover(&mut self, dir: &Path) -> Discovery {
        self.scan(vec![dir.to_owned()], false)
    }

    pub fn discover_system(&mut self) -> Discovery {
        self.scan(system_dirs(), true)
    }

    fn scan(&mut self, mut queue: Vec<PathBuf>, optional: bool) -> Discovery {
        let mut visited = BTreeSet::new();
        let mut faces = BTreeSet::new();
        let mut report = Discovery::default();
        let roots = queue.clone();
        while let Some(path) = queue.pop() {
            let mut visit = || -> Result<(), LayoutError> {
                let target = path.canonicalize()?;
                if !visited.insert(target.clone()) {
                    return Ok(());
                }
                let meta = target.metadata()?;
                if meta.is_dir() {
                    for entry in fs::read_dir(target)? {
                        match entry {
                            Ok(found) => queue.push(found.path()),
                            Err(e) => report.failures.push((path.clone(), e.into())),
                        }
                    }
                } else if meta.is_file()
                    && target
                        .extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|ext| {
                            ["ttf", "otf", "ttc", "otc"]
                                .iter()
                                .any(|x| ext.eq_ignore_ascii_case(x))
                        })
                {
                    faces.extend(self.load_file(&target)?);
                }
                Ok(())
            };
            if let Err(error) = visit() {
                if optional
                    && error == LayoutError::Io(ErrorKind::NotFound)
                    && roots.contains(&path)
                {
                    continue;
                }
                report.failures.push((path, error));
            }
        }
        report.faces = faces.into_iter().collect();
        report.failures.sort_by(|a, b| a.0.cmp(&b.0));
        report
    }
}

#[cfg(windows)]
fn system_dirs() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(dir) = std::env::var_os("SystemRoot") {
        paths.push(PathBuf::from(dir).join("Fonts"))
    }
    for name in ["LOCALAPPDATA", "APPDATA"] {
        if let Some(dir) = std::env::var_os(name) {
            paths.push(PathBuf::from(dir).join(r"Microsoft\Windows\Fonts"))
        }
    }
    paths
}

#[cfg(target_os = "macos")]
fn system_dirs() -> Vec<PathBuf> {
    let mut paths = vec![
        PathBuf::from("/Library/Fonts"),
        PathBuf::from("/System/Library/Fonts"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        paths.push(PathBuf::from(home).join("Library/Fonts"))
    }
    paths
}

#[cfg(not(any(windows, target_os = "macos")))]
fn system_dirs() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(value) = std::env::var_os("XDG_DATA_DIRS").filter(|s| !s.is_empty()) {
        paths.extend(
            std::env::split_paths(&value)
                .filter(|p| p.is_absolute())
                .map(|p| p.join("fonts")),
        );
    } else {
        paths.extend([
            PathBuf::from("/usr/local/share/fonts"),
            PathBuf::from("/usr/share/fonts"),
        ]);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(path) = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        paths.push(path.join("fonts"));
    } else if let Some(home) = &home {
        paths.push(home.join(".local/share/fonts"));
    }
    if let Some(home) = home {
        paths.push(home.join(".fonts"))
    }
    paths
}
