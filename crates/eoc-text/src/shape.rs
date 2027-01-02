use std::collections::{HashMap, VecDeque};
use std::mem::{size_of, size_of_val};
use std::ops::Range;
use std::sync::Arc;

use eoc_model::memory::{Category, Charge};
use rustybuzz::{
    BufferFlags, Direction, Face, GlyphBuffer, Language, Script, ShapePlan, UnicodeBuffer,
};
use ttf_parser::Tag;
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    Axis, Baseline, Feature, FontId, Fonts, Glyph, Glyphs, LayoutError, LineMetrics, Shift,
    TextStyle,
};

mod reuse;
pub(crate) use reuse::Candidates;

#[cfg(test)]
mod tests;

const CACHE_BYTES: usize = 8 * 1024 * 1024;
// rustybuzz 0.20.1 stores the nearest five Unicode scalars on either side.
const CONTEXT_LENGTH: usize = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Shaped {
    pub bytes: Range<usize>,
    pub glyphs: Glyphs,
    pub advance: i64,
    pub size_emu: i64,
    pub x_size_emu: i64,
    pub metrics: LineMetrics,
    /// As if the text were not raised or lowered. The other ones are cut off at the baseline.
    pub(crate) level: LineMetrics,
    pub rise_emu: i64,
}

#[derive(Clone, Copy)]
pub(crate) struct Request<'a> {
    pub text: &'a str,
    pub before: &'a str,
    pub after: &'a str,
    pub font: FontId,
    pub style: &'a TextStyle,
    pub script: [u8; 4],
    pub rtl: bool,
    pub upright: bool,
}

/// Everything a shaping plan depends on.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Setup {
    font: FontId,
    axes: Box<[([u8; 4], u32)]>,
    features: Box<[Feature]>,
    script: [u8; 4],
    language: Language,
    direction: Direction,
}

#[derive(PartialEq, Eq, Hash)]
struct Key {
    text: Box<str>,
    before: Box<str>,
    after: Box<str>,
    setup: Setup,
    size_emu: i64,
    baseline: Baseline,
    width_percent: u16,
    rise_emu: i64,
}

impl Setup {
    fn script(&self) -> Result<Script, LayoutError> {
        Script::from_iso15924_tag(Tag::from_bytes(&self.script)).ok_or(LayoutError::InvalidStyle)
    }

    fn features(&self, face: &Face<'_>) -> Vec<rustybuzz::Feature> {
        let mut features: Vec<_> = self
            .features
            .iter()
            .map(|f| rustybuzz::Feature::new(Tag::from_bytes(&f.tag), f.value, ..))
            .collect();
        let kern = Tag::from_bytes(b"kern");
        if self.direction != Direction::TopToBottom
            && features.iter().any(|f| f.tag == kern && f.value == 0)
        {
            // Without any kerning rustybuzz 0.20.1 returns text from right to left in reverse for an old
            // kern table. Marks between Arabic words that run from left to right are shaped like that too.
            // A range behind every text keeps its normal way and kerns nothing.
            let behind = u32::MAX as usize - 1..u32::MAX as usize;
            features.push(rustybuzz::Feature::new(kern, 1, behind));
        }
        if self.direction == Direction::TopToBottom {
            let vert = Tag::from_bytes(b"vert");
            let vrt2 = Tag::from_bytes(b"vrt2");
            let explicit = |tag| features.iter().find(|f| f.tag == tag).map(|f| f.value);
            // rustybuzz enables vert automatically. OpenType excludes simultaneous vrt2.
            if explicit(vrt2).is_some_and(|v| v != 0) && explicit(vert).is_none() {
                features.push(rustybuzz::Feature::new(vert, 0, ..));
            } else if explicit(vert).is_none()
                && explicit(vrt2).is_none()
                && face.tables().gsub.is_some_and(|table| {
                    table.features.find(vert).is_none() && table.features.find(vrt2).is_some()
                })
            {
                features.push(rustybuzz::Feature::new(vrt2, 1, ..));
            }
        }
        features
    }

    fn face<'a>(&self, bytes: &'a [u8]) -> Result<Face<'a>, LayoutError> {
        let mut face = Face::from_slice(bytes, self.font.index).ok_or(LayoutError::InvalidFont)?;
        for &(tag, bits) in &self.axes {
            face.set_variation(Tag::from_bytes(&tag), f32::from_bits(bits))
                .ok_or(LayoutError::InvalidFont)?;
        }
        Ok(face)
    }
}

impl Key {
    fn new(req: Request<'_>, axes: &[Axis]) -> Result<Self, LayoutError> {
        if !(1..=i64::from(i32::MAX)).contains(&req.style.size_emu) {
            return Err(LayoutError::InvalidMetric);
        }
        // Keep both byte offsets and buffer length within rustybuzz's input bounds.
        if req.text.len() > 0x3fff_ffff {
            return Err(LayoutError::ResourceLimit);
        }
        let before = req
            .before
            .char_indices()
            .rev()
            .nth(CONTEXT_LENGTH - 1)
            .map_or(0, |(i, _)| i);
        let after = req
            .after
            .char_indices()
            .nth(CONTEXT_LENGTH)
            .map_or(req.after.len(), |(i, _)| i);
        let mut features = req.style.features.clone().into_boxed_slice();
        features.sort_unstable_by_key(|feature| feature.tag);
        let direction = if req.upright {
            Direction::TopToBottom
        } else if req.rtl {
            Direction::RightToLeft
        } else {
            Direction::LeftToRight
        };
        Ok(Self {
            text: req.text.into(),
            before: req.before[before..].into(),
            after: req.after[..after].into(),
            setup: Setup {
                font: req.font,
                axes: axes.iter().map(|a| (a.tag, a.value.to_bits())).collect(),
                features,
                script: req.script,
                language: req
                    .style
                    .language
                    .parse()
                    .map_err(|_| LayoutError::InvalidStyle)?,
                direction,
            },
            size_emu: req.style.size_emu,
            baseline: match (req.style.baseline, req.style.scripts) {
                (Baseline::Super, Some([shift, _])) | (Baseline::Sub, Some([_, shift])) => {
                    Baseline::Shifted(shift)
                }
                (baseline, _) => baseline,
            },
            width_percent: req.style.width_percent,
            rise_emu: req.style.rise_emu,
        })
    }

    fn buffer(&self) -> Result<UnicodeBuffer, LayoutError> {
        let mut buffer = UnicodeBuffer::new();
        buffer.set_script(self.setup.script()?);
        buffer.set_language(self.setup.language.clone());
        buffer.set_direction(self.setup.direction);
        // The shaper may join multiple graphemes but cannot split our editing units.
        for (start, grapheme) in self.text.grapheme_indices(true) {
            for ch in grapheme.chars() {
                buffer.add(ch, start as u32);
            }
        }
        buffer.set_pre_context(&self.before);
        buffer.set_post_context(&self.after);
        let mut flags = BufferFlags::empty();
        flags.set(BufferFlags::BEGINNING_OF_TEXT, self.before.is_empty());
        flags.set(BufferFlags::END_OF_TEXT, self.after.is_empty());
        buffer.set_flags(flags);
        Ok(buffer)
    }

    fn shape(&self, face: &Face<'_>, plan: &ShapePlan) -> Result<Arc<[Shaped]>, LayoutError> {
        let metrics = self.metrics(face)?;
        let output = rustybuzz::shape_with_plan(face, plan, self.buffer()?);
        self.clusters(output, face.units_per_em(), metrics)
    }

    fn metrics(&self, face: &ttf_parser::Face<'_>) -> Result<Metrics, LayoutError> {
        // Read OS/2 and MVAR at the same design coordinates used for shaping.
        let units = i32::from(face.units_per_em());
        let upright = self.setup.direction == Direction::TopToBottom;
        let scale = |value: i16| scale_metric(i32::from(value), self.size_emu, units);
        let (x, y_size, inset, shift) = if self.baseline == Baseline::Normal {
            (self.size_emu, self.size_emu, 0, 0)
        } else if let Baseline::Shifted(Shift { size, rise }) = self.baseline {
            let part = |share: i64| {
                let value = i128::from(self.size_emu) * i128::from(share);
                i64::try_from((value + value.signum() * 50_000) / 100_000)
                    .map_err(|_| LayoutError::InvalidMetric)
            };
            let size = part(i64::from(size))?;
            (size, size, 0, part(i64::from(rise))?)
        } else {
            let script = if self.baseline == Baseline::Super {
                face.superscript_metrics()
            } else {
                face.subscript_metrics()
            }
            .ok_or(LayoutError::InvalidMetric)?;
            let y = scale(script.y_offset)?;
            let rise = if self.baseline == Baseline::Sub {
                -y
            } else {
                y
            };
            (
                scale(script.x_size)?,
                scale(script.y_size)?,
                scale(script.x_offset)?,
                rise,
            )
        };
        let percent = |v| scale_metric(i32::from(self.width_percent), v, 100);
        let x_size = percent(x)?;
        let valid = 1..=i64::from(i32::MAX);
        if !valid.contains(&x_size) || !valid.contains(&y_size) {
            return Err(LayoutError::InvalidMetric);
        }
        let shift = shift
            .checked_add(self.rise_emu)
            .ok_or(LayoutError::InvalidMetric)?;
        let (x_offset, y_offset) = if upright {
            (shift, -inset)
        } else {
            (percent(inset)?, shift)
        };
        let vertical = upright
            .then(|| {
                face.vertical_ascender()
                    .zip(face.vertical_descender())
                    .zip(face.vertical_line_gap())
            })
            .flatten();
        let ((ascent, descent), gap) =
            vertical.unwrap_or_else(|| ((face.ascender(), face.descender()), face.line_gap()));
        let em = if upright { x_size } else { y_size };
        let above = scale_metric(i32::from(ascent), em, units)?;
        let below = scale_metric(-i32::from(descent), em, units)?;
        let level = LineMetrics {
            ascent: above.max(0),
            descent: below.max(0),
            line_gap: scale_metric(i32::from(gap), em, units)?.max(0),
        };
        let line = LineMetrics {
            ascent: above
                .checked_add(shift)
                .ok_or(LayoutError::InvalidMetric)?
                .max(0),
            descent: below
                .checked_sub(shift)
                .ok_or(LayoutError::InvalidMetric)?
                .max(0),
            line_gap: scale_metric(i32::from(gap), em, units)?.max(0),
        };
        line.ascent
            .checked_add(line.descent)
            .and_then(|height| height.checked_add(line.line_gap))
            .ok_or(LayoutError::InvalidMetric)?;
        Ok(Metrics {
            x_size,
            y_size,
            x_offset,
            y_offset,
            line,
            level,
            rise: shift,
        })
    }

    fn clusters(
        &self,
        output: GlyphBuffer,
        units: i32,
        metrics: Metrics,
    ) -> Result<Arc<[Shaped]>, LayoutError> {
        let scale_x = |value| scale_metric(value, metrics.x_size, units);
        let scale_y = |value| scale_metric(value, metrics.y_size, units);
        let infos = output.glyph_infos();
        let mut positions = output.glyph_positions().iter();
        let mut result = Vec::new();
        for group in infos.chunk_by(|a, b| a.cluster == b.cluster) {
            let start = group[0].cluster as usize;
            let mut glyphs = Glyphs::default();
            glyphs.try_reserve_exact(group.len())?;
            let mut advance = 0i64;
            for info in group {
                let pos = positions.next().ok_or(LayoutError::InvalidFont)?;
                let glyph = Glyph {
                    id: u16::try_from(info.glyph_id).map_err(|_| LayoutError::InvalidFont)?,
                    x_advance: scale_x(pos.x_advance)?,
                    y_advance: scale_y(pos.y_advance)?,
                    x_offset: scale_x(pos.x_offset)?
                        .checked_add(metrics.x_offset)
                        .ok_or(LayoutError::InvalidMetric)?,
                    y_offset: scale_y(pos.y_offset)?
                        .checked_add(metrics.y_offset)
                        .ok_or(LayoutError::InvalidMetric)?,
                };
                let delta = if self.setup.direction == Direction::TopToBottom {
                    glyph.y_advance
                } else {
                    glyph.x_advance
                };
                advance = advance
                    .checked_add(delta)
                    .ok_or(LayoutError::InvalidMetric)?;
                glyphs.push(glyph);
            }
            result.push(Shaped {
                bytes: start..self.text.len(),
                glyphs,
                advance: advance.checked_abs().ok_or(LayoutError::InvalidMetric)?,
                size_emu: metrics.y_size,
                x_size_emu: metrics.x_size,
                metrics: metrics.line,
                level: metrics.level,
                rise_emu: metrics.rise,
            });
        }
        // Restore logical order without reversing the glyphs inside an RTL cluster.
        if self.setup.direction == Direction::RightToLeft {
            result.reverse();
        }
        let mut end = self.text.len();
        for cluster in result.iter_mut().rev() {
            let start = cluster.bytes.start;
            if start >= end || !self.text.is_char_boundary(start) {
                return Err(LayoutError::InvalidRange);
            }
            cluster.bytes.end = end;
            end = start;
        }
        // Some fonts lack a space glyph, so leading default ignorables can disappear.
        if let Some(first) = result.first_mut() {
            first.bytes.start = 0;
        } else if !self.text.is_empty() {
            result.push(Shaped {
                bytes: 0..self.text.len(),
                glyphs: Glyphs::default(),
                advance: 0,
                size_emu: metrics.y_size,
                x_size_emu: metrics.x_size,
                metrics: metrics.line,
                level: metrics.level,
                rise_emu: metrics.rise,
            });
        }
        Ok(result.into())
    }

    fn cost(&self, clusters: &[Shaped]) -> usize {
        // Charge both owned buffers and per-entry overhead for the hash table, queue and Arcs.
        let mut bytes = size_of::<Self>()
            + 160
            + self.text.len()
            + self.before.len()
            + self.after.len()
            + self.setup.language.as_str().len()
            + size_of_val(&*self.setup.axes)
            + size_of_val(&*self.setup.features)
            + size_of_val(clusters);
        for cluster in clusters {
            bytes += cluster.glyphs.heap_bytes();
        }
        bytes
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Metrics {
    pub(crate) x_size: i64,
    pub(crate) y_size: i64,
    x_offset: i64,
    y_offset: i64,
    pub(crate) line: LineMetrics,
    pub(crate) level: LineMetrics,
    pub(crate) rise: i64,
}

// Round signed design coordinates symmetrically, with a wide intermediate for large EMU sizes.
pub(crate) fn scale_metric(value: i32, size_emu: i64, units: i32) -> Result<i64, LayoutError> {
    let scaled = i128::from(value) * i128::from(size_emu);
    let units = i128::from(units);
    let rounded = (scaled + scaled.signum() * (units / 2)) / units;
    i64::try_from(rounded).map_err(|_| LayoutError::InvalidMetric)
}

#[derive(Default)]
pub(crate) struct Cache {
    entries: HashMap<Arc<Key>, Arc<[Shaped]>>,
    order: VecDeque<(Arc<Key>, usize)>,
    bytes: usize,
    charge: Charge,
    pub(crate) reused: reuse::Reused,
}

impl Cache {
    fn insert(&mut self, key: Key, value: Arc<[Shaped]>, budget: usize) {
        let cost = key.cost(&value);
        if cost > budget {
            return;
        }
        while self.bytes > budget - cost {
            let Some((old, size)) = self.order.pop_front() else {
                return;
            };
            self.entries.remove(&old);
            self.bytes -= size;
        }
        let key = Arc::new(key);
        self.order.push_back((key.clone(), cost));
        self.entries.insert(key, value);
        self.bytes += cost;
    }

    pub(crate) fn remove(&mut self, id: FontId) {
        self.order.retain(|(key, cost)| {
            if key.setup.font != id {
                return true;
            }
            self.entries.remove(key);
            self.bytes -= *cost;
            false
        });
        self.charge.shrink(self.bytes as u64);
    }
}

impl Fonts {
    pub(crate) fn run_metrics(
        &self,
        font: FontId,
        style: &TextStyle,
        upright: bool,
        axes: &[Axis],
    ) -> Result<Metrics, LayoutError> {
        let request = Request {
            text: "",
            before: "",
            after: "",
            font,
            style,
            script: style.script.unwrap_or(*b"Zyyy"),
            rtl: false,
            upright,
        };
        let key = Key::new(request, axes)?;
        if let Some(known) = self.cache.lock().reused.metrics(&key) {
            return Ok(known);
        }
        let face = key.setup.face(self.bytes(font)?)?;
        let metrics = key.metrics(&face)?;
        self.keep(reuse::METRICS_BYTES, |reused| {
            reused.keep_metrics(key, metrics)
        });
        Ok(metrics)
    }

    pub fn cache_entries(&self) -> usize {
        self.cache.lock().entries.len()
    }

    pub(crate) fn shape(&mut self, req: Request<'_>) -> Result<Arc<[Shaped]>, LayoutError> {
        let axes = self
            .info(req.font)?
            .resolve_axes(req.style.style, &req.style.axes)?;
        let key = Key::new(req, &axes)?;
        let scope = self.scope().cloned();
        if let Some(hit) = self.cache.lock().entries.get(&key) {
            return Ok(hit.clone());
        }
        let face = key.setup.face(self.bytes(req.font)?)?;
        let plan = self.plan(&key.setup, &face)?;
        let output = key.shape(&face, &plan)?;
        // The result is complete either way. Under pressure it is returned without being kept.
        let charge = match scope {
            Some(scope) => scope.optional(Category::Fonts, key.cost(&output) as u64),
            None => Some(Charge::default()),
        };
        if let Some(charge) = charge {
            let mut cache = self.cache.lock();
            cache.insert(key, output.clone(), CACHE_BYTES);
            cache.charge.merge(charge);
            let bytes = cache.bytes as u64;
            cache.charge.shrink(bytes);
        }
        Ok(output)
    }
}
