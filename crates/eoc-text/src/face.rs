use std::collections::BTreeMap;

use ttf_parser::{Face, PlatformId, Style, Tag, name::Name, name_id};

use crate::{LayoutError, LineMetrics, Shift, Synthesis, shape::scale_metric};

#[cfg(test)]
mod tests;

const WEIGHT: [u8; 4] = *b"wght";
const WIDTH: [u8; 4] = *b"wdth";
const ITALIC: [u8; 4] = *b"ital";
const SLANT: [u8; 4] = *b"slnt";

// CSS Fonts 4 starts at 11 degrees clockwise, which OpenType expresses as a negative angle.
const ITALIC_SLANT: f32 = -11.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontStyle {
    /// OpenType weight from 1 through 1000.
    pub weight: u16,
    /// Width as a percentage of normal, from 1 through 1000.
    pub width: u16,
    pub italic: bool,
}

impl Default for FontStyle {
    fn default() -> Self {
        Self {
            weight: 400,
            width: 100,
            italic: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axis {
    pub tag: [u8; 4],
    pub value: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisRange {
    pub tag: [u8; 4],
    pub min: f32,
    pub default: f32,
    pub max: f32,
}

impl AxisRange {
    fn at(self, value: f32) -> Axis {
        let value = value.clamp(self.min, self.max);
        Axis {
            tag: self.tag,
            value: if value == 0.0 { 0.0 } else { value },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FaceInfo {
    /// Original localized spellings, with typographic and legacy family names first.
    pub names: Vec<String>,
    pub style: FontStyle,
    /// Design coordinates in tag order, including axes with font-specific tags.
    pub axes: Vec<AxisRange>,
    // Keep the half-percent OS/2 widths when matching an integer request.
    width: f32,
    oblique: Option<f32>,
    /// The version of the font in 65536ths, `fontRevision` of the head table.
    pub revision: i32,
    /// Whether some glyphs may be pictures without an outline.
    pub(crate) pictures: bool,
    /// The class of the design that the OS/2 table declares, zeros without one.
    pub(crate) panose: [u8; 10],
    /// The code pages that the OS/2 table declares, zero without one.
    pub(crate) pages: u32,
    /// The PostScript name, which tells one face from all others but its own versions.
    pub(crate) identity: Option<String>,
    /// What Word adds to the ascent and descent of this face, and the units of its em.
    word: [i32; 3],
    /// Ascent and descent of the glyphs alone, size and offset of superscript, then of subscript, and
    /// the units of the em.
    raised: [i32; 7],
    /// Ascent and descent of a line in Word, in hundredths of font units.
    word_line: [i32; 2],
    east_asian: bool,
    /// Whether the font kerns by its GPOS table, not only by an old kern table.
    pub(crate) kerns: bool,
    /// Whether the font says that its instructions change the widths of letters, and not from which size on
    /// they no longer do. Excel and PowerPoint draw the missing bold of such fonts narrower.
    pub(crate) uneven: bool,
    /// Mean width of the letters that the OS/2 table states, and the units of the em.
    mean: [i32; 2],
}

/// The widths of letters in a drawn bold of an uneven font: 1/1.02 of the plain ones. Excel and PowerPoint
/// 16.0.20625, 37 of 213 fonts, all with one of two bits in their head table and without an LTSH table.
pub(crate) const UNEVEN_BOLD: [i64; 2] = [50, 51];

fn uneven(face: &Face<'_>) -> bool {
    const SIZE_OR_WIDTH_CHANGES: u16 = 1 << 2 | 1 << 4;
    let table = |tag| face.raw_face().table(Tag::from_bytes(tag));
    let flags = table(b"head").and_then(|head| head.get(16..18));
    flags.is_some_and(|flags| u16::from_be_bytes([flags[0], flags[1]]) & SIZE_OR_WIDTH_CHANGES != 0)
        && table(b"LTSH").is_none()
}

impl FaceInfo {
    const KOREAN: u32 = 1 << 19 | 1 << 21;
    const CHINESE_OR_JAPANESE: u32 = 1 << 17 | 1 << 18 | 1 << 20;

    /// Word leaves half the mean letter of the font between a letter and an East Asian one after it.
    /// Measured for seven fonts at several sizes.
    pub(crate) fn gap_after(&self, size_emu: i64) -> Option<i64> {
        let [mean, units] = self.mean.map(i64::from);
        (mean > 0 && units > 0).then(|| size_emu.saturating_mul(mean) / (2 * units))
    }

    pub(crate) fn is_korean_only(&self) -> bool {
        self.pages & Self::KOREAN != 0 && self.pages & Self::CHINESE_OR_JAPANESE == 0
    }
}

/// Ascent and descent of a line in Word for an East Asian font, in hundredths of font units.
/// Measured for 13 fonts, see tests/word/fonts/line_heights.txt. Word adds 30 percent, each half in whole
/// units. That shows in fonts of 256 units such as SimSun: a line is 1.297 times their size and not 1.3.
fn east_asian_line(above: i32, below: i32) -> [i32; 2] {
    let half = (15 * (above + below) + 50) / 100 * 100;
    [100 * above + half, 100 * below + half]
}

/// Ascent and descent of a line in Word, in hundredths of font units. The line gap stands above the text.
fn word_line(face: &Face<'_>) -> [i32; 2] {
    let tables = face.tables();
    let plain = [face.ascender(), face.descender(), face.line_gap()].map(i32::from);
    let Some(os2) = tables.os2 else {
        return [100 * (plain[0] + plain[2].max(0)), -100 * plain[1]];
    };
    let above = i32::from(os2.windows_ascender());
    let below = -i32::from(os2.windows_descender());
    if east_asian(face) {
        return east_asian_line(above, below);
    }
    if typographic(face) {
        return [100 * (plain[0] + plain[2].max(0)), -100 * plain[1]];
    }
    // Only the part of the gap that the Windows height does not hold already is added.
    let hhea = tables.hhea;
    let full = i32::from(hhea.ascender) - i32::from(hhea.descender) + i32::from(hhea.line_gap);
    [100 * (above + (full - above - below).max(0)), 100 * below]
}

/// The flag USE_TYPO_METRICS. Word follows it in tables of every version, so also in version 3 of
/// Cambria Math, whose Windows height is five times its type size.
fn typographic(face: &Face<'_>) -> bool {
    let table = face.raw_face().table(Tag::from_bytes(b"OS/2"));
    let flags = table.and_then(|os2| os2.get(62..64)?.first_chunk::<2>());
    flags.is_some_and(|bytes| u16::from_be_bytes(*bytes) & 0x80 != 0)
}

/// Ascent and descent that `word_line` starts from, in font units.
fn word_ink(face: &Face<'_>) -> [i32; 2] {
    match face.tables().os2 {
        Some(os2) if east_asian(face) || !typographic(face) => [
            i32::from(os2.windows_ascender()),
            -i32::from(os2.windows_descender()),
        ],
        _ => [i32::from(face.ascender()), -i32::from(face.descender())],
    }
}

/// Word sets reduced text in half points.
pub(crate) fn half_points(size_emu: i64) -> i64 {
    const HALF: i64 = 6_350;
    ((size_emu + HALF / 2) / HALF).max(1) * HALF
}

/// Whether OS/2 names one of the code pages 932, 936, 949, 950 or 1361.
fn east_asian(face: &Face<'_>) -> bool {
    let table = face.raw_face().table(ttf_parser::Tag::from_bytes(b"OS/2"));
    let pages = table.and_then(|os2| os2.get(78..82)?.first_chunk::<4>());
    pages.is_some_and(|bytes| (u32::from_be_bytes(*bytes) >> 17) & 0x1f != 0)
}

pub(crate) fn name_key(name: &str) -> String {
    let mut key = String::with_capacity(name.len());
    for ch in name.trim().chars() {
        if ch.is_ascii() || ch == '\u{131}' {
            key.push(ch.to_ascii_lowercase());
        } else {
            // Expand sharp s and ligatures, unify both sigmas and preserve dotless i.
            key.extend(
                ch.to_lowercase()
                    .flat_map(char::to_uppercase)
                    .flat_map(char::to_lowercase),
            );
        }
    }
    key
}

fn decode_name(record: Name<'_>) -> Option<String> {
    if record.is_unicode()
        || (record.platform_id == PlatformId::Windows && record.encoding_id == 10)
    {
        if !record.name.len().is_multiple_of(2) {
            return None;
        }
        let units = record
            .name
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_be_bytes);
        return char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .ok();
    }
    if record.platform_id != PlatformId::Macintosh || record.encoding_id != 0 {
        return None;
    }
    const MAC_ROMAN: &str = concat!(
        "ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü",
        "†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø",
        "¿¡¬√ƒ≈∆«»…\u{a0}ÀÃÕŒœ–—“”‘’÷◊ÿŸ⁄€‹›ﬁﬂ",
        "‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔ\u{f8ff}ÒÚÛÙıˆ˜¯˘˙˚¸˝˛ˇ",
    );
    record
        .name
        .iter()
        .map(|&b| match b {
            0..=127 => Some(char::from(b)),
            _ => MAC_ROMAN.chars().nth(usize::from(b - 128)),
        })
        .collect()
}

fn names<'a>(records: impl IntoIterator<Item = Name<'a>>) -> Result<Vec<String>, LayoutError> {
    let mut names = BTreeMap::new();
    // Overlapping name records can otherwise expand a small embedded table many times.
    let mut budget = 1_048_576usize;
    for (index, record) in records.into_iter().enumerate() {
        let priority = match record.name_id {
            name_id::TYPOGRAPHIC_FAMILY => 0,
            name_id::FAMILY => 1,
            name_id::WWS_FAMILY => 2,
            name_id::FULL_NAME | name_id::COMPATIBLE_FULL => 3,
            name_id::POST_SCRIPT_NAME | name_id::POST_SCRIPT_CID => 4,
            _ => continue,
        };
        budget = budget
            .checked_sub(record.name.len())
            .ok_or(LayoutError::InvalidFont)?;
        let Some(decoded) = decode_name(record) else {
            continue;
        };
        let name = decoded.trim_end_matches('\0').trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            continue;
        }
        let rank = (priority, index);
        let best = names.entry(name.to_owned()).or_insert(rank);
        *best = (*best).min(rank);
    }
    if names.is_empty() {
        return Err(LayoutError::InvalidFont);
    }
    let mut ordered: Vec<_> = names.into_iter().collect();
    ordered.sort_unstable_by_key(|&(_, rank)| rank);
    Ok(ordered.into_iter().map(|(name, _)| name).collect())
}

impl FaceInfo {
    pub(crate) fn read(face: &Face<'_>) -> Result<Self, LayoutError> {
        // ttf-parser 0.25.1 cannot set variations when the axis count reaches 64.
        if face.variation_axes().len() >= 64 {
            return Err(LayoutError::InvalidFont);
        }
        let mut axes: Vec<_> = face
            .variation_axes()
            .into_iter()
            .map(|axis| AxisRange {
                tag: axis.tag.to_bytes(),
                min: axis.min_value,
                default: axis.def_value,
                max: axis.max_value,
            })
            .collect();
        axes.sort_unstable_by_key(|axis| axis.tag);
        if axes.windows(2).any(|pair| pair[0].tag == pair[1].tag)
            || axes
                .iter()
                .any(|axis| !axis.tag.iter().all(|b| (32..=126).contains(b)))
        {
            return Err(LayoutError::InvalidFont);
        }
        let default = |tag| axes.iter().find(|axis| axis.tag == tag).map(|a| a.default);
        let widths = [50.0, 62.5, 75.0, 87.5, 100.0, 112.5, 125.0, 150.0, 200.0];
        let width = default(WIDTH).unwrap_or(widths[usize::from(face.width().to_number() - 1)]);
        let weight = default(WEIGHT).unwrap_or_else(|| f32::from(face.weight().to_number()));
        let italic = default(ITALIC).is_some_and(|v| v > 0.0)
            || default(SLANT).is_some_and(|v| v != 0.0)
            || face.is_italic()
            || face.is_oblique();
        let oblique =
            (italic && face.style() != Style::Italic).then(|| match face.italic_angle() {
                0.0 => -14.0,
                angle => angle,
            });
        let records = face.names();
        let revision = face
            .raw_face()
            .table(Tag::from_bytes(b"head"))
            .and_then(|head| head.get(4..8)?.try_into().ok())
            .map_or(0, i32::from_be_bytes);
        let os2 = face.raw_face().table(Tag::from_bytes(b"OS/2"));
        let panose = os2
            .and_then(|table| table.get(32..42)?.try_into().ok())
            .unwrap_or_default();
        let pages = os2
            .and_then(|table| table.get(78..82)?.try_into().ok())
            .map_or(0, u32::from_be_bytes);
        let identity = (0..records.len())
            .filter_map(|index| records.get(index))
            .filter(|record| record.name_id == name_id::POST_SCRIPT_NAME)
            .find_map(decode_name)
            .map(|name| name_key(&name));
        Ok(Self {
            names: names((0..records.len()).filter_map(|i| records.get(i)))?,
            style: FontStyle {
                weight: weight.round().clamp(1.0, 1000.0) as u16,
                width: width.round().clamp(1.0, 1000.0) as u16,
                italic,
            },
            axes,
            width,
            oblique,
            revision,
            mean: [
                os2.and_then(|table| table.get(2..4)?.try_into().ok())
                    .map_or(0, |bytes| i32::from(i16::from_be_bytes(bytes))),
                i32::from(face.units_per_em()),
            ],
            pictures: [b"SVG ", b"sbix", b"CBDT"]
                .iter()
                .any(|tag| face.raw_face().table(Tag::from_bytes(tag)).is_some()),
            panose,
            pages,
            identity,
            word: {
                let [above, below] = word_line(face);
                [
                    above - 100 * i32::from(face.ascender()),
                    below + 100 * i32::from(face.descender()),
                    100 * i32::from(face.units_per_em()),
                ]
            },
            word_line: word_line(face),
            raised: {
                let [above, below] = word_ink(face);
                let script = |found: Option<ttf_parser::ScriptMetrics>| {
                    found.map_or([0; 2], |m| [m.y_size, m.y_offset].map(i32::from))
                };
                let [size, rise] = script(face.superscript_metrics());
                let [low_size, fall] = script(face.subscript_metrics());
                let units = i32::from(face.units_per_em());
                [above, below, size, rise, low_size, fall, units]
            },
            east_asian: east_asian(face),
            uneven: uneven(face),
            kerns: face.tables().gpos.is_some_and(|table| {
                let kern = ttf_parser::Tag::from_bytes(b"kern");
                table.features.find(kern).is_some()
            }),
        })
    }

    /// Whether the font names an East Asian code page. Word draws underlines of such fonts by other rules.
    pub fn is_east_asian(&self) -> bool {
        self.east_asian
    }

    /// Size and rise of superscript or subscript in Word 16.0.20625, both in half points. They come
    /// from the font, and the text stays within the ascent and descent of its line.
    pub(crate) fn word_script(
        &self,
        size_emu: i64,
        lowered: bool,
    ) -> Result<Option<Shift>, LayoutError> {
        let [above, below, size, rise, low_size, fall, units] = self.raised;
        let [line_above, line_below] = self.word_line;
        let (own, offset, ink, line) = if lowered {
            (low_size, fall, below, line_below)
        } else {
            (size, rise, above, line_above)
        };
        if own <= 0 || size_emu <= 0 {
            return Ok(None);
        }
        let small = half_points(scale_metric(own, size_emu, units)?);
        let line = scale_metric(line, size_emu, self.word[2])?;
        let room = (line - scale_metric(ink, small, units)?).max(0);
        let shift = match scale_metric(offset, size_emu, units)?.clamp(0, room) {
            0 => 0,
            shift => half_points(shift),
        };
        let share = |value: i64| i32::try_from((value * 100_000 + size_emu / 2) / size_emu);
        let invalid = |_| LayoutError::InvalidMetric;
        let rise = share(shift).map_err(invalid)?;
        Ok(Some(Shift {
            size: share(small).map_err(invalid)?.unsigned_abs(),
            rise: if lowered { -rise } else { rise },
        }))
    }

    /// Turns the plain metrics of a run in this face into those that Word gives its line.
    pub(crate) fn word_metrics(
        &self,
        line: &mut LineMetrics,
        size_emu: i64,
    ) -> Result<(), LayoutError> {
        let [above, below, units] = self.word;
        let add = |now: i64, more| -> Result<i64, LayoutError> {
            Ok((now + scale_metric(more, size_emu, units)?).max(0))
        };
        line.ascent = add(line.ascent, above)?;
        line.descent = add(line.descent, below)?;
        line.line_gap = 0;
        Ok(())
    }

    fn axis(&self, tag: [u8; 4]) -> Option<AxisRange> {
        self.axes.iter().find(|a| a.tag == tag).copied()
    }

    fn slope(&self, italic: bool) -> Axis {
        let slant = self.axis(SLANT);
        let prefer_italic = |axis: &AxisRange| {
            slant.is_none() || (italic && axis.max > 0.0) || (!italic && axis.default != 0.0)
        };
        if let Some(axis) = self.axis(ITALIC).filter(prefer_italic) {
            return axis.at(if italic { 1.0 } else { 0.0 });
        }
        if let Some(axis) = slant {
            return axis.at(if italic { ITALIC_SLANT } else { 0.0 });
        }
        if let Some(angle) = self.oblique {
            return Axis {
                tag: SLANT,
                value: angle,
            };
        }
        Axis {
            tag: ITALIC,
            value: if self.style.italic { 1.0 } else { 0.0 },
        }
    }

    /// What of a bold or italic style this face cannot give. Windows leaves a semibold as it is.
    pub(crate) fn lacks(&self, requested: FontStyle) -> Synthesis {
        const BOLD: u16 = 600;
        let wanted = f32::from(requested.weight);
        let weight = self
            .axis(WEIGHT)
            .map_or(f32::from(self.style.weight), |a| a.at(wanted).value);
        Synthesis {
            bold: requested.weight >= BOLD && weight < f32::from(BOLD),
            italic: requested.italic && self.slope(true).value == 0.0,
            black: false,
        }
    }

    /// Whether the font calls itself monospaced, in the fourth number of its PANOSE class.
    pub(crate) fn monospaced(&self) -> bool {
        self.panose[3] == 9
    }

    /// One font unit at this type size.
    pub(crate) fn unit(&self, size_emu: i64) -> Result<i64, LayoutError> {
        scale_metric(100, size_emu, self.word[2])
    }

    /// CSS Fonts 4 selects width, slope and weight in that order.
    pub(crate) fn rank(&self, requested: FontStyle) -> [u32; 6] {
        let target = f32::from(requested.width);
        let width = self.axis(WIDTH).map_or(self.width, |a| a.at(target).value);
        let width_group = if target <= 100.0 {
            width > target
        } else {
            width < target
        };
        let width_distance = distance(width, target);
        let (slope_group, slope_distance) =
            slope_rank(self.slope(requested.italic), requested.italic);

        let target = f32::from(requested.weight);
        let weight = self
            .axis(WEIGHT)
            .map_or(f32::from(self.style.weight), |a| a.at(target).value);
        let weight_group = match requested.weight {
            ..400 => u32::from(weight > target),
            400..=500 if weight > 500.0 => 2,
            _ => u32::from(weight < target),
        };
        [
            u32::from(width_group),
            width_distance,
            slope_group,
            slope_distance,
            weight_group,
            distance(weight, target),
        ]
    }

    pub(crate) fn resolve_axes(
        &self,
        requested: FontStyle,
        axes: &[Axis],
    ) -> Result<Vec<Axis>, LayoutError> {
        if axes.iter().any(|axis| !axis.value.is_finite()) {
            return Err(LayoutError::InvalidStyle);
        }
        let slope = self.slope(requested.italic);
        let mut resolved = Vec::with_capacity(self.axes.len());
        for &axis in &self.axes {
            let automatic = match axis.tag {
                WEIGHT => f32::from(requested.weight),
                WIDTH => f32::from(requested.width),
                tag if tag == slope.tag => slope.value,
                _ => axis.default,
            };
            let explicit = axes.iter().find(|a| a.tag == axis.tag);
            resolved.push(axis.at(explicit.map_or(automatic, |a| a.value)));
        }
        Ok(resolved)
    }
}

// Nonnegative finite f32 bit patterns sort by value, retaining fractional coordinates.
fn distance(a: f32, b: f32) -> u32 {
    (a - b).abs().to_bits()
}

fn slope_rank(axis: Axis, italic: bool) -> (u32, u32) {
    let v = axis.value;
    match (italic, axis.tag) {
        (true, ITALIC) if v > 0.0 => (0, distance(v, 1.0)),
        (true, SLANT) if v <= ITALIC_SLANT => (1, distance(v, ITALIC_SLANT)),
        (true, SLANT) if v < 0.0 => (2, distance(v, ITALIC_SLANT)),
        (true, _) if v == 0.0 => (3, 0),
        (true, _) => (4, distance(v, 0.0)),
        (false, _) if v == 0.0 => (0, 0),
        (false, SLANT) if v < 0.0 => (1, distance(v, 0.0)),
        (false, ITALIC) => (2, distance(v, 0.0)),
        (false, _) => (3, distance(v, 0.0)),
    }
}
