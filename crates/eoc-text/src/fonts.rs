mod notdef;
mod office;
mod scan;
mod system;

pub use office::{DeclaredFont, EmojiColors, FontKind, OfficeApp, OfficeFonts};

use crate::face::name_key;
use crate::memory::{FontData, Store, held, hold};
use crate::{Cluster, FaceInfo, FontStyle, LayoutError};
use eoc_model::memory::{Category, Charge, Scope};
use sha2::{Digest, Sha256};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs;
use std::io::Read;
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

/// Text that a chart shows when its file leaves the wording to the application.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChartWord {
    Title,
    AxisTitle,
    Increase,
    Decrease,
    Total,
}

/// Immutable matching inputs, independent of registration order and shaping caches.
#[derive(Clone, Eq, PartialEq)]
pub struct FontEnvironment {
    faces: RegisteredFaces,
    aliases: Arc<HashMap<String, String>>,
    office: Option<Arc<OfficeFonts>>,
    substitutes: Arc<HashMap<String, String>>,
    chart_words: [Arc<str>; 5],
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
    office: Option<Arc<OfficeFonts>>,
    substitutes: Arc<HashMap<String, String>>,
    unlisted: UnlistedFonts,
    chart_words: [Arc<str>; 5],
    pub(crate) cache: Arc<Store>,
    pub(crate) home: OnceLock<Scope>,
}

/// Fonts whose files lie in the fonts folder although the system does not list them.
#[derive(Clone, Debug, Default)]
pub struct UnlistedFonts(Arc<BTreeMap<String, PathBuf>>);

impl UnlistedFonts {
    pub fn file(&self, family: &str) -> Option<&Path> {
        self.0.get(&name_key(family)).map(PathBuf::as_path)
    }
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

/// Read a file over `data`. The returned charge covers that many `copies` of its size.
fn read_into(
    path: &Path,
    scope: Option<&Scope>,
    copies: u64,
    data: &mut Vec<u8>,
) -> Result<Option<Charge>, LayoutError> {
    let file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    if size > FILE_BYTES {
        return Err(LayoutError::ResourceLimit);
    }
    let room = scope
        .map(|scope| scope.reserve(Category::Scratch, size * copies))
        .transpose()?;
    data.clear();
    data.try_reserve_exact(size as usize)
        .map_err(|_| LayoutError::ResourceLimit)?;
    file.take(FILE_BYTES + 1).read_to_end(data)?;
    if data.len() as u64 > FILE_BYTES {
        return Err(LayoutError::ResourceLimit);
    }
    Ok(room)
}

fn read(path: &Path, scope: Option<&Scope>) -> Result<Arc<[u8]>, LayoutError> {
    let mut data = Vec::new();
    // The buffer and its shared copy exist side by side while the copy is made.
    let _room = read_into(path, scope, 2, &mut data)?;
    Ok(data.into())
}

/// The faces of one file, validated but not registered yet.
struct Parsed {
    source: Arc<Source>,
    digest: [u8; 32],
    records: Vec<(FontId, Record)>,
}

impl Parsed {
    fn new(bytes: &[u8], path: Option<PathBuf>, home: Option<Scope>) -> Result<Self, LayoutError> {
        let count = ttf_parser::fonts_in_collection(bytes).unwrap_or(1);
        if count == 0 {
            return Err(LayoutError::InvalidFont);
        }
        if count > FACE_LIMIT || bytes.len() as u64 > FILE_BYTES {
            return Err(LayoutError::ResourceLimit);
        }
        let digest = Sha256::digest(bytes).into();
        let source = Arc::new(Source {
            home,
            data: OnceLock::new(),
            path,
        });
        let mut records = Vec::with_capacity(count as usize);
        let mut cmap_bytes = 0;
        for index in 0..count {
            let face = Face::parse(bytes, index).map_err(|_| LayoutError::InvalidFont)?;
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
        Ok(Self {
            source,
            digest,
            records,
        })
    }

    fn load(
        path: PathBuf,
        home: Option<&Scope>,
        buffer: &mut Vec<u8>,
    ) -> Result<Self, LayoutError> {
        let _room = read_into(&path, home, 1, buffer)?;
        Self::new(buffer, Some(path), home.cloned())
    }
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
            office: self.office.clone(),
            substitutes: self.substitutes.clone(),
            unlisted: self.unlisted.clone(),
            chart_words: self.chart_words.clone(),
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
            office: self.office.clone(),
            substitutes: self.substitutes.clone(),
            chart_words: self.chart_words.clone(),
        }
    }

    /// Sets a word in the language of the user. Every one is empty at first.
    pub fn set_chart_word(&mut self, word: ChartWord, text: &str) {
        self.chart_words[word as usize] = text.into();
    }

    pub fn chart_word(&self, word: ChartWord) -> &str {
        &self.chart_words[word as usize]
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
        let parsed = Parsed::load(path, self.scope(), &mut Vec::new())?;
        self.publish(parsed, None)
    }

    fn register(
        &mut self,
        bytes: Arc<[u8]>,
        path: Option<PathBuf>,
        declared: Option<&str>,
    ) -> Result<Vec<FontId>, LayoutError> {
        let parsed = Parsed::new(&bytes, path, self.scope().cloned())?;
        if parsed.source.path.is_none() {
            let data = hold(parsed.source.home.as_ref(), parsed.digest, bytes)?;
            parsed
                .source
                .data
                .set(data)
                .map_err(|_| LayoutError::InvalidFont)?;
        }
        self.publish(parsed, declared)
    }

    fn publish(
        &mut self,
        parsed: Parsed,
        declared: Option<&str>,
    ) -> Result<Vec<FontId>, LayoutError> {
        let Parsed {
            source,
            digest,
            records,
        } = parsed;
        let count = records.len();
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
        self.faces_changed();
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

    /// The file that a face was read from. An embedded face has none.
    pub fn file(&self, id: FontId) -> Option<&Path> {
        self.records.get(&id)?.source.path.as_deref()
    }

    /// Faces of which several files were loaded, each with the one in use first.
    pub fn versions(&self) -> Vec<Vec<FontId>> {
        let mut named = BTreeMap::<_, Vec<_>>::new();
        for (&id, record) in self.records.iter().filter(|(id, _)| !id.embedded) {
            if let Some(name) = &record.info.identity {
                named
                    .entry(name)
                    .or_default()
                    .push((Reverse(record.info.revision), id));
            }
        }
        let several = named.into_values().filter(|files| files.len() > 1);
        several
            .map(|mut files| {
                files.sort_unstable();
                files.into_iter().map(|(_, id)| id).collect()
            })
            .collect()
    }

    pub fn remove(&mut self, id: FontId) -> bool {
        if self.records.remove(&id).is_none() {
            return false;
        }
        self.registered.take();
        self.faces_changed();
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
            self.faces_changed();
        }
        Ok(())
    }

    /// Replaces missing fonts from now on as an Office program does.
    pub fn follow_office(&mut self, fonts: OfficeFonts) {
        self.office = Some(Arc::new(fonts));
        self.faces_changed();
    }

    /// Office does not use these fonts, and neither does a layout.
    pub fn unlisted(&self) -> &UnlistedFonts {
        &self.unlisted
    }

    /// The names that the system replaces by others, in place of those known so far.
    /// `discover_system` sets them on Windows.
    pub fn set_substitutes(&mut self, names: impl IntoIterator<Item = (String, String)>) {
        let keys = names
            .into_iter()
            .map(|(name, other)| (name_key(&name), name_key(&other)));
        self.substitutes = Arc::new(keys.collect());
        self.faces_changed();
    }

    /// The rule for a text. A workbook has another one for its drawings than for its cells.
    fn office(&self, drawing: bool) -> Option<&OfficeFonts> {
        let office = self.office.as_deref()?;
        Some(if drawing {
            office.for_drawings()
        } else {
            office
        })
    }

    /// How much wider each letter of a bold becomes that its face lacks: one font unit in Word and
    /// PowerPoint. Excel is measured on paper only, see `Paragraph::print_percent`.
    pub(crate) fn stroke_advance(&self, c: &Cluster, drawing: bool) -> Result<i64, LayoutError> {
        if !c.synthesis.bold {
            return Ok(0);
        }
        match self.office(drawing) {
            Some(office) if office.measures_on_printer() => Ok(0),
            _ => self.info(c.font)?.unit(c.x_size_emu),
        }
    }

    /// Smaller is better. Office prefers a bold face that it has to slant to an italic one that it
    /// has to stroke.
    fn order(&self, info: &FaceInfo, style: FontStyle) -> ([u32; 2], bool, [u32; 6]) {
        let rank = info.rank(style);
        let light = self.office.is_some() && info.lacks(style).bold;
        ([rank[0], rank[1]], light, rank)
    }

    /// What stands in for a family, and whether it does so although the family is installed.
    fn stand_in(&self, key: &str, drawing: bool) -> Option<(String, bool)> {
        let office = self.office(drawing)?;
        let installed = |key: &str| self.records.values().any(|r| r.names.contains(key));
        let mut named = self.records.values().filter(|r| r.names.contains(key));
        let present = named.any(|r| office.finds(key, r.info.pages));
        let substitute = self
            .substitutes
            .get(key)
            .filter(|other| (!present || office.replaces_installed()) && installed(other));
        match substitute {
            Some(other) => Some((other.clone(), installed(key))),
            None if present => None,
            None => Some((name_key(office.stand_in(key)), installed(key))),
        }
    }

    /// The family that labels the rows and columns of a printed sheet where this one, its Normal font, is
    /// missing. None where the font is there.
    pub fn heading_family(&self, family: &str) -> Option<String> {
        let mut key = name_key(family);
        while let Some(other) = self.aliases.get(&key) {
            key = other.to_owned();
        }
        let (other, _) = self.stand_in(&key, false)?;
        let office = self.office(false)?;
        // A substitute that Windows names itself does not depend on what the file says.
        Some(if other == name_key(office.stand_in(&key)) {
            name_key(office.heading_stand_in(&key))
        } else {
            other
        })
    }

    /// Whether Word takes a family for an East Asian one. An installed font says so by its code pages.
    /// For a missing one the font counts that stands in for it, and names that Word knows.
    pub fn east_asian_family(&self, family: &str) -> bool {
        let mut key = name_key(family);
        while let Some(other) = self.aliases.get(&key) {
            key = other.to_owned();
        }
        let installed = |key: &str| {
            let mut named = self.records.values().filter(|r| r.names.contains(key));
            named.next().map(|r| r.info.is_east_asian())
        };
        if let Some(known) = installed(&key) {
            return known;
        }
        if office::east_asian_name(&key) {
            return true;
        }
        let Some((other, _)) = self.stand_in(&key, false) else {
            return false;
        };
        installed(&other).unwrap_or_else(|| office::east_asian_name(&other))
    }

    /// The faces that Office takes when the face of a text lacks characters of a script.
    pub(crate) fn helpers(
        &self,
        font: FontId,
        text: ([u8; 4], char),
        style: FontStyle,
        drawing: bool,
    ) -> Vec<FontId> {
        let (Some(office), Some(record)) = (self.office(drawing), self.records.get(&font)) else {
            return Vec::new();
        };
        let families = office.helpers(text, &record.names, &record.info);
        let best = |family: &&str| {
            let key = name_key(family);
            let named = self.records.iter().filter(|(_, r)| r.names.contains(&key));
            named
                .min_by_key(|(id, r)| {
                    (
                        !id.embedded,
                        self.order(&r.info, style),
                        Reverse(r.info.revision),
                        **id,
                    )
                })
                .map(|(&id, _)| id)
        };
        families.iter().filter_map(best).collect()
    }

    /// The colours of emoji in the program that the document follows.
    pub fn emoji_colors(&self) -> EmojiColors {
        let office = self.office.as_deref();
        office.map_or(EmojiColors::Shaded, OfficeFonts::emoji)
    }

    /// Whether missing fonts and characters are replaced as an Office program does.
    pub fn follows_office(&self) -> bool {
        self.office.is_some()
    }

    /// Faces for `families`, each with the place of its family in the list, the best one first.
    /// A face that stands in for a missing first family has the place after the last one.
    pub fn candidates(
        &self,
        families: &[String],
        style: FontStyle,
    ) -> Vec<(FontId, Option<usize>)> {
        self.ranked(families, style, false).to_vec()
    }

    pub(crate) fn rank(
        &self,
        families: &[String],
        style: FontStyle,
        drawing: bool,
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
        let stand_in = keys.first().and_then(|key| self.stand_in(key, drawing));
        let mut matches: Vec<_> = self
            .records
            .iter()
            .filter_map(|(&id, record)| {
                let replaced = stand_in.as_ref().is_some_and(|(_, present)| *present);
                let skipped = usize::from(replaced);
                let named = keys
                    .iter()
                    .skip(skipped)
                    .position(|key| record.names.contains(key));
                let stands_in = stand_in
                    .as_ref()
                    .is_some_and(|(key, _)| record.names.contains(key));
                let family = if stands_in {
                    Some(keys.len())
                } else {
                    named.map(|at| at + skipped)
                };
                // Of two installed versions of a font the newer one counts.
                let age = family
                    .filter(|_| !id.embedded)
                    .map(|_| Reverse(record.info.revision));
                (!record.symbol || family.is_some())
                    .then(|| (id, family, (self.order(&record.info, style), age)))
            })
            .collect();
        matches.sort_by_key(|(id, family, rank)| {
            // What stands in for the first family comes before the second one.
            let place = family.map_or(usize::MAX, |at| if at == keys.len() { 0 } else { at });
            (place, !id.embedded, *rank)
        });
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
}
