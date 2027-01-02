pub(crate) mod property;

use std::num::NonZeroU32;
use std::ops::Range;
use std::sync::Arc;

use crate::{EditTarget, Format, Model, ModelError, Object, ObjectId, runs::map_edges};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Alignment {
    Start,
    Center,
    End,
    Justify,
    Distribute,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParagraphFormat {
    pub heading_level: Option<NonZeroU32>,
    pub alignment: Option<Alignment>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextFormat {
    pub bytes: Range<usize>,
    pub format: Format,
}

impl Format {
    pub fn overlay(&mut self, changes: &Self) {
        self.spacing = changes.spacing.or(self.spacing);
        self.width_percent = changes.width_percent.or(self.width_percent);
        self.position = changes.position.or(self.position);
        self.kern = changes.kern.or(self.kern);
        self.snap_to_grid = changes.snap_to_grid.or(self.snap_to_grid);
        if changes.language.is_some() {
            self.language.clone_from(&changes.language);
        }
        if let Some(name) = &changes.font_family {
            self.font_family = Some(name.clone());
        }
        self.bold = changes.bold.or(self.bold);
        self.italic = changes.italic.or(self.italic);
        self.hidden = changes.hidden.or(self.hidden);
        self.font_size_hundredths_pt = changes
            .font_size_hundredths_pt
            .or(self.font_size_hundredths_pt);
        self.color_rgb = changes.color_rgb.or(self.color_rgb);
        self.script = changes.script.or(self.script);
        self.highlight_rgb = changes.highlight_rgb.or(self.highlight_rgb);
        self.underline = changes.underline.or(self.underline);
        self.underline_rgb = changes.underline_rgb.or(self.underline_rgb);
        self.strike = changes.strike.or(self.strike);
        self.caps = changes.caps.or(self.caps);
        self.small_caps = changes.small_caps.or(self.small_caps);
        self.emphasis = changes.emphasis.or(self.emphasis);
        self.ligatures = changes.ligatures.or(self.ligatures);
        self.rtl = changes.rtl.or(self.rtl);
        self.baseline = changes.baseline.or(self.baseline);
        if changes.alt_language.is_some() {
            self.alt_language.clone_from(&changes.alt_language);
        }
    }

    /// The properties that differ from those in `below`. Laid over it, they give the same text,
    /// unless `below` states something that this format leaves open.
    pub fn beyond(&self, below: &Self) -> Self {
        fn own<T: PartialEq + Clone>(run: &Option<T>, below: &Option<T>) -> Option<T> {
            run.clone().filter(|_| run != below)
        }
        Self {
            spacing: own(&self.spacing, &below.spacing),
            width_percent: own(&self.width_percent, &below.width_percent),
            position: own(&self.position, &below.position),
            kern: own(&self.kern, &below.kern),
            snap_to_grid: own(&self.snap_to_grid, &below.snap_to_grid),
            bold: own(&self.bold, &below.bold),
            italic: own(&self.italic, &below.italic),
            hidden: own(&self.hidden, &below.hidden),
            language: own(&self.language, &below.language),
            font_family: own(&self.font_family, &below.font_family),
            font_size_hundredths_pt: own(
                &self.font_size_hundredths_pt,
                &below.font_size_hundredths_pt,
            ),
            color_rgb: own(&self.color_rgb, &below.color_rgb),
            script: own(&self.script, &below.script),
            highlight_rgb: own(&self.highlight_rgb, &below.highlight_rgb),
            underline: own(&self.underline, &below.underline),
            underline_rgb: own(&self.underline_rgb, &below.underline_rgb),
            rtl: own(&self.rtl, &below.rtl),
            strike: own(&self.strike, &below.strike),
            caps: own(&self.caps, &below.caps),
            small_caps: own(&self.small_caps, &below.small_caps),
            emphasis: own(&self.emphasis, &below.emphasis),
            ligatures: own(&self.ligatures, &below.ligatures),
            baseline: own(&self.baseline, &below.baseline),
            alt_language: own(&self.alt_language, &below.alt_language),
        }
    }
}

pub(super) fn append(result: &mut Vec<TextFormat>, bytes: Range<usize>, format: &Format) {
    if bytes.is_empty() || format == &Format::default() {
        return;
    }
    if let Some(last) = result.last_mut()
        && last.bytes.end == bytes.start
        && &last.format == format
    {
        last.bytes.end = bytes.end;
        return;
    }
    result.push(TextFormat {
        bytes,
        format: format.clone(),
    });
}

pub(super) fn update(old: &[TextFormat], range: &Range<usize>, format: &Format) -> Vec<TextFormat> {
    let clear = *format == Format::default();
    let mut result = Vec::new();
    let mut cursor = range.start;
    for run in old {
        let bytes = &run.bytes;
        if bytes.end <= range.start {
            append(&mut result, bytes.clone(), &run.format);
        } else if bytes.start >= range.end {
            append(&mut result, cursor..range.end, format);
            cursor = range.end;
            append(&mut result, bytes.clone(), &run.format);
        } else {
            let overlap = range.start.max(bytes.start)..range.end.min(bytes.end);
            append(&mut result, bytes.start..overlap.start, &run.format);
            append(&mut result, cursor..overlap.start, format);
            cursor = overlap.end;
            if !clear {
                let mut combined = run.format.clone();
                combined.overlay(format);
                append(&mut result, overlap, &combined);
            }
            append(&mut result, cursor..bytes.end, &run.format);
        }
    }
    append(&mut result, cursor..range.end, format);
    result
}

pub(super) fn rebase(
    formats: &mut Option<Arc<[TextFormat]>>,
    edits: &[(Range<usize>, &str)],
    before: &str,
    plain: &[Range<usize>],
) {
    let Some(runs) = formats.as_ref() else { return };
    let mut edge = map_edges(edits, before);
    let mut result = Vec::with_capacity(runs.len());
    for run in runs.iter() {
        let start = if run.bytes.start == 0 {
            0
        } else {
            edge(run.bytes.start)
        };
        append(&mut result, start..edge(run.bytes.end), &run.format);
    }
    for range in plain {
        result = update(&result, range, &Format::default());
    }
    *formats = (!result.is_empty()).then(|| result.into());
}

pub(super) fn validate_formats(text: &str, formats: &[TextFormat]) -> Result<(), ModelError> {
    let mut end = 0;
    for run in formats {
        if run.bytes.start < end
            || run.bytes.is_empty()
            || text.get(run.bytes.clone()).is_none()
            || run
                .format
                .font_family
                .as_ref()
                .is_some_and(|name| name.trim().is_empty())
        {
            return Err(ModelError::InvalidLocation);
        }
        end = run.bytes.end;
    }
    Ok(())
}

impl Model {
    pub(super) fn styled_formats<'a>(
        &self,
        id: ObjectId,
        direct: &'a [TextFormat],
    ) -> Result<std::borrow::Cow<'a, [TextFormat]>, ModelError> {
        let entry = self.entry(id)?;
        let Some(spans) = entry
            .properties
            .as_ref()
            .map(|p| &p.characters)
            .filter(|s| !s.is_empty())
        else {
            return Ok(std::borrow::Cow::Borrowed(direct));
        };
        let mut result = Vec::new();
        let paragraph = entry
            .style
            .filter(|_| self.has_word_settings())
            .map(|style| self.style_level(style))
            .transpose()?
            .unwrap_or_default();
        let mut overrides = direct.iter().peekable();
        let mut cursor = 0;
        for span in spans {
            let mut style = self.style_level(span.style)?;
            if let Some(settings) = &self.word_settings {
                let defaults = &settings.default_format;
                let toggle =
                    |base: Option<bool>, paragraph: Option<bool>, character: Option<bool>| {
                        character.map(|c| {
                            c ^ paragraph.unwrap_or(base.unwrap_or(false)) ^ base.unwrap_or(false)
                        })
                    };
                style.bold = toggle(defaults.bold, paragraph.bold, style.bold);
                style.italic = toggle(defaults.italic, paragraph.italic, style.italic);
                style.hidden = toggle(defaults.hidden, paragraph.hidden, style.hidden);
            }
            while let Some(run) = overrides.next_if(|run| run.bytes.end <= span.bytes.start) {
                append(
                    &mut result,
                    cursor.max(run.bytes.start)..run.bytes.end,
                    &run.format,
                );
            }
            if let Some(run) = overrides
                .peek()
                .filter(|run| run.bytes.start < span.bytes.start)
            {
                append(
                    &mut result,
                    cursor.max(run.bytes.start)..span.bytes.start,
                    &run.format,
                );
            }
            cursor = span.bytes.start;
            while let Some(run) = overrides
                .peek()
                .copied()
                .filter(|run| run.bytes.start < span.bytes.end)
            {
                append(&mut result, cursor..run.bytes.start, &style);
                let mut combined = style.clone();
                combined.overlay(&run.format);
                let end = run.bytes.end.min(span.bytes.end);
                append(&mut result, cursor.max(run.bytes.start)..end, &combined);
                cursor = end;
                if end == span.bytes.end {
                    break;
                }
                overrides.next();
            }
            append(&mut result, cursor..span.bytes.end, &style);
            cursor = span.bytes.end;
        }
        for run in overrides {
            append(
                &mut result,
                cursor.max(run.bytes.start)..run.bytes.end,
                &run.format,
            );
        }
        Ok(std::borrow::Cow::Owned(result))
    }

    pub fn paragraph_format(&self, id: ObjectId) -> Result<ParagraphFormat, ModelError> {
        let entry = self.entry(id)?;
        if !matches!(entry.object.as_ref(), Object::Paragraph(_)) {
            return Err(ModelError::InvalidLocation);
        }
        Ok(entry.paragraph)
    }

    pub fn set_paragraph_format(
        &mut self,
        id: ObjectId,
        format: ParagraphFormat,
    ) -> Result<(), ModelError> {
        self.paragraph_format(id)?;
        self.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .paragraph = format;
        Ok(())
    }

    /// Direct formatting overrides in ascending, disjoint byte ranges.
    pub fn text_formats(&self, id: ObjectId) -> Result<&[TextFormat], ModelError> {
        Ok(self.entry(id)?.formats.as_deref().unwrap_or_default())
    }

    /// Load ordered source runs, including format boundaries inside a grapheme cluster.
    pub fn record_text_formats(
        &mut self,
        id: ObjectId,
        formats: &[TextFormat],
    ) -> Result<(), ModelError> {
        let text = EditTarget::Object(id).text(self)?;
        if !self.text_formats(id)?.is_empty() {
            return Err(ModelError::InvalidLocation);
        }
        validate_formats(text, formats)?;
        let mut result = Vec::new();
        result
            .try_reserve_exact(formats.len())
            .map_err(|_| ModelError::ResourceLimit)?;
        for run in formats {
            append(&mut result, run.bytes.clone(), &run.format);
        }
        self.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .formats = (!result.is_empty()).then(|| result.into());
        Ok(())
    }

    /// Replaces all direct overrides of a text.
    pub(crate) fn install_formats(
        &mut self,
        id: ObjectId,
        formats: Vec<TextFormat>,
    ) -> Result<(), ModelError> {
        let old = self
            .objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .formats
            .take();
        let result = self.record_text_formats(id, &formats);
        if result.is_err()
            && let Some(entry) = self.objects.get_mut(&id)
        {
            entry.formats = old;
        }
        result
    }

    /// Set the supplied fields, or clear all direct overrides with an empty format.
    pub fn set_text_format(
        &mut self,
        id: ObjectId,
        bytes: Range<usize>,
        format: Format,
    ) -> Result<(), ModelError> {
        let text = EditTarget::Object(id).text(self)?;
        if bytes.is_empty()
            || format
                .language
                .as_ref()
                .is_some_and(|tag| tag.trim().is_empty())
            || format
                .font_family
                .as_ref()
                .is_some_and(|s| s.trim().is_empty())
        {
            return Err(ModelError::InvalidLocation);
        }
        {
            let mut boundaries = crate::document::text::boundaries(text);
            if !boundaries.any(|x| x == bytes.start) || !boundaries.any(|x| x == bytes.end) {
                return Err(ModelError::InvalidLocation);
            }
        }
        if matches!(self.object(id)?, Object::Paragraph(_)) {
            self.paragraph_properties(id)?.check_content(id, &bytes)?;
        }
        let result = update(self.text_formats(id)?, &bytes, &format);
        let entry = self
            .objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?;
        if let Some(design) = entry.box_design.as_mut()
            && !design.theme_runs.is_empty()
            && (format == Format::default()
                || format.font_family.is_some()
                || format.color_rgb.is_some())
        {
            Arc::make_mut(design).override_run(&bytes, &format);
            if **design == crate::BoxDesign::default() {
                entry.box_design = None;
            }
        }
        entry.formats = (!result.is_empty()).then(|| result.into());
        Ok(())
    }
}
