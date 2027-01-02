use std::num::NonZeroU32;

use eoc_model::{
    Alignment, CharacterSpacingControl, EMU_PER_PT, GridKind, ListSuffix, Model, ObjectId,
    ParagraphFlow, ParagraphFormat, Section,
};
use eoc_text::{Feature, Justification, Paragraph, Squeeze, StyledRange, TextStyle};

use unicode_segmentation::UnicodeSegmentation;

use super::{Pager, PaginationError, Result, emu, runs::Content};
use crate::ListLabel;

/// The size every character grid is measured from, also for text of unrelated styles.
pub(super) fn normal_size(model: &Model) -> Result<Option<NonZeroU32>> {
    let named = model
        .normal_style()
        .or_else(|| model.style_by_key("Normal"));
    let Some(style) = named else {
        return Ok(None);
    };
    Ok(model.resolve_style(style)?.font_size_hundredths_pt)
}

pub(super) fn word_features(model: &Model, style: &mut TextStyle) {
    if !model.has_word_settings() {
        return;
    }
    // Word orders every run by the direction that it states, and by none but that.
    style.rtl.get_or_insert(false);
    if !matches!(model.word_settings().mode(), 11 | 12 | 14 | 15) {
        return;
    }
    let settings = model.word_settings();
    // Word 16.0.20625 takes the switch in every mode, and in the newest one it is on unless it is turned off.
    let switch = settings.compatibility.get("enableOpenTypeFeatures");
    let enabled = switch.copied().unwrap_or(settings.mode() == 15);
    // MS-DOC sprmCHpsKern and ISO 29500 §17.3.2.19 require an explicit kerning threshold.
    if !style.features.iter().any(|f| f.tag == *b"kern") {
        style.features.push(Feature {
            tag: *b"kern",
            value: 0,
        });
    }
    // Ligatures form only where the text asks for them, see `Format::ligatures`.
    for tag in [*b"liga", *b"clig", *b"calt"] {
        if !style.features.iter().any(|feature| feature.tag == tag) {
            style.features.push(Feature { tag, value: 0 });
        }
    }
    if enabled {
        return;
    }
    style.opentype = false;
    // MS-DOCX §2.3.3 gates optional typography. Required script shaping stays enabled. Word 16.0.20625
    // kerns without the switch as well, in every mode.
    for f in &mut style.features {
        if matches!(
            &f.tag,
            b"liga" | b"clig" | b"calt" | b"dlig" | b"hlig" | b"lnum" | b"onum" | b"tnum" | b"pnum"
        ) || f.tag.starts_with(b"ss") && f.tag[2..].iter().all(u8::is_ascii_digit)
        {
            f.value = 0;
        }
    }
}

impl Pager<'_> {
    /// The properties of a paragraph, with its indents measured on the grid of its section.
    pub(super) fn resolved_paragraph(
        &self,
        id: ObjectId,
    ) -> Result<(ParagraphFormat, ParagraphFlow)> {
        let (format, mut flow) = self.model.resolved_paragraph(id)?;
        self.model
            .measure_indents(id, self.section.grid.as_ref(), &mut flow)?;
        Ok((format, flow))
    }

    /// A mark or blank line takes the ascii font of the document when its style names none.
    pub(super) fn mark_fonts(&self, style: &TextStyle) -> TextStyle {
        let mut style = style.clone();
        if style.families == self.options.default_style.families
            && let Some(family) = self
                .model
                .default_fonts()
                .and_then(|faces| faces.family('\r', self.model.theme()))
        {
            style.families.insert(0, family.to_owned());
        }
        style
    }

    pub(super) fn mark_metrics(
        &mut self,
        style: &TextStyle,
    ) -> Result<(eoc_text::LineMetrics, Option<eoc_text::FontId>)> {
        let style = self.mark_fonts(style);
        let word = self.model.has_word_settings();
        Ok(self
            .fonts
            .style_metrics_for_printer(&style, self.options.printer.as_deref(), word)?)
    }

    /// Splits text without a declared family by the script fonts of the document.
    pub(super) fn script_fonts(&self, text: &str, base: &TextStyle, ranges: &mut Vec<StyledRange>) {
        let Some(faces) = self.model.default_fonts() else {
            return;
        };
        let host = &self.options.default_style.families;
        let covered = ranges.iter().map(|r| r.bytes.len()).sum::<usize>() == text.len();
        if covered && ranges.iter().all(|r| &r.style.families != host) {
            return;
        }
        let mut result: Vec<StyledRange> = Vec::new();
        let mut styles = ranges.iter().peekable();
        for (at, cluster) in text.grapheme_indices(true) {
            while styles.next_if(|r| r.bytes.end <= at).is_some() {}
            let mut style = styles
                .peek()
                .filter(|r| r.bytes.start <= at)
                .map_or(base, |r| &r.style)
                .clone();
            if &style.families == host
                && let Some(family) = cluster
                    .chars()
                    .next()
                    .and_then(|c| faces.family(c, self.model.theme()))
            {
                style.families.insert(0, family.to_owned());
            }
            let end = at + cluster.len();
            match result.last_mut() {
                Some(last) if last.style == style => last.bytes.end = end,
                _ => result.push(StyledRange {
                    bytes: at..end,
                    style,
                }),
            }
        }
        *ranges = result;
    }

    pub(super) fn number_offset(
        &mut self,
        content: &Content,
        label: Option<&ListLabel>,
        flow: &ParagraphFlow,
    ) -> Result<i64> {
        let (Some(label), Some(numbering)) = (label, flow.numbering.as_ref()) else {
            return Ok(0);
        };
        let rule = &numbering.levels[usize::from(numbering.level)];
        let alignment = rule.alignment.unwrap_or(Alignment::Start);
        if alignment == Alignment::Start || label.text.is_empty() {
            return Ok(0);
        }
        let mut p = self.paragraph(content, i64::MAX, 0, flow, Alignment::Start, None)?;
        p.hanging = false;
        let mut style = self.options.default_style.clone();
        let mut ranges = content.styles_in(&(0..label.text.len()));
        for style in std::iter::once(&mut style).chain(ranges.iter_mut().map(|r| &mut r.style)) {
            word_features(self.model, style);
        }
        self.script_fonts(&label.text, &style, &mut ranges);
        let value = self.fonts.layout(&label.text, &style, &ranges, &p)?;
        let [line] = value.lines.as_slice() else {
            return Err(PaginationError::Unsupported(content.object));
        };
        match alignment {
            Alignment::Center => Ok(line.advance / 2),
            Alignment::End => Ok(line.advance),
            _ => Err(PaginationError::Unsupported(content.object)),
        }
    }

    /// In Word only the paragraph itself says that it runs from right to left, never its letters.
    pub(super) fn direction(&self, flow: &ParagraphFlow) -> Option<bool> {
        let word = self.model.has_word_settings();
        flow.bidi.or_else(|| word.then_some(false))
    }

    pub(super) fn paragraph(
        &self,
        content: &Content,
        width: i64,
        origin: i64,
        flow: &ParagraphFlow,
        align: Alignment,
        label: Option<&ListLabel>,
    ) -> Result<Paragraph> {
        let settings = self.model.word_settings();
        let word = self.model.has_word_settings();
        let mut p = Paragraph::new(width, self.options.default_style.size_emu);
        p.printer = self.options.printer.clone();
        p.word_metrics = word;
        p.rtl = self.direction(flow);
        // What the document lacks in Word without an East Asian font in its defaults.
        let plain = word && !self.asian_lines;
        p.kinsoku = flow.kinsoku.unwrap_or(true);
        p.letters_break = !plain || settings.mode() == 15;
        // Measured in Word: in mode 15 a mark hangs over the edge of justified and distributed lines only.
        let hangs = !word
            || settings.mode() != 15
            || matches!(align, Alignment::Justify | Alignment::Distribute);
        p.hanging = hangs
            && !plain
            && flow.overflow_punct.unwrap_or(word)
            && !(content.char_pitch.is_some() && settings.enabled("doNotWrapTextWithPunct"));
        p.top_line_punct = flow.top_line_punct.unwrap_or(false);
        p.auto_space_latin = flow.auto_space_de.unwrap_or(word) && !plain;
        p.auto_space_digits = flow.auto_space_dn.unwrap_or(word) && !plain;
        p.word_wrap = flow.word_wrap != Some(true);
        p.compress = settings
            .character_spacing_control
            .map_or(!word, |mode| mode != CharacterSpacingControl::DoNotCompress)
            && !plain;
        p.compress_kana = matches!(
            settings.character_spacing_control,
            Some(CharacterSpacingControl::CompressPunctuationAndJapaneseKana)
        ) && !plain;
        p.letters_fill = !plain;
        p.squeeze = match align {
            _ if !word => Squeeze::Marks,
            _ if settings.mode() != 15 => Squeeze::Half,
            Alignment::Justify | Alignment::Distribute => Squeeze::Balanced,
            _ => Squeeze::Never,
        };
        p.close_pairs = self.asian_lines;
        if let Some(label) = label.filter(|label| word && !label.text.is_empty()) {
            p.label_bytes = label.text.len() + usize::from(label.suffix != ListSuffix::Nothing);
        }
        p.justify = match align {
            Alignment::Distribute => Justification::Distribute,
            Alignment::Justify => Justification::Justify,
            _ => Justification::None,
        };
        // ECMA-376-1 §17.15.3.5 stretches lines before a soft line break unless the document opts out.
        p.justify_hard_breaks = word && !settings.enabled("doNotExpandShiftReturn");
        p.tab_origin = origin;
        p.tab_interval = emu(settings.default_tab_stop.unwrap_or(720));
        if p.tab_interval <= 0 {
            return Err(PaginationError::InvalidGeometry);
        }
        // ECMA-376-4 §14.8.3.31 makes a hanging indent a tab stop of its paragraph.
        let indent_stop = word && !settings.enabled("noTabHangInd");
        let mut number_tab = flow
            .start
            .filter(|_| indent_stop && label.is_none() && flow.first_line.is_some_and(|n| n < 0));
        if let Some(label) = label
            && label.suffix == ListSuffix::Tab
        {
            let explicit = flow
                .numbering
                .as_ref()
                .and_then(|list| list.levels[usize::from(list.level)].tab);
            let hanging = flow.first_line.unwrap_or(label.first_line) < 0
                && !settings.enabled("noTabHangInd")
                && !self
                    .model
                    .word_settings()
                    .enabled("doNotUseIndentAsNumberingTabStop");
            number_tab = explicit.or_else(|| hanging.then(|| flow.start.unwrap_or(label.indent)));
        }
        p.tab_stops = eoc_render::paragraph_tabs(flow, number_tab);
        Ok(p)
    }

    pub(super) fn character_grid(&self, content: &mut Content, section: &Section) -> Result<()> {
        let Some(grid) = &section.grid else {
            return Ok(());
        };
        if !matches!(
            grid.kind,
            Some(GridKind::LinesAndChars | GridKind::SnapToChars)
        ) {
            return Ok(());
        }
        let base = &self.options.default_style;
        let size = normal_size(self.model)?
            .or(self.model.default_format().font_size_hundredths_pt)
            .map_or(base.size_emu, |v| i64::from(v.get()) * (EMU_PER_PT / 100));
        let delta = i64::from(grid.char_space.unwrap_or(0)) * EMU_PER_PT;
        let offset = (delta + delta.signum() * 2048) / 4096;
        let pitch = size
            .checked_add(offset)
            .filter(|n| *n > 0)
            .ok_or(PaginationError::InvalidGeometry)?;
        let snap = matches!(grid.kind, Some(GridKind::SnapToChars));
        let mut runs: Vec<StyledRange> = Vec::new();
        let mut at = 0;
        let mut styles = content.styles.iter().peekable();
        let mut formats = content.formats.iter().peekable();
        while at < content.text.len() {
            while styles.next_if(|r| r.bytes.end <= at).is_some() {}
            while formats.next_if(|r| r.bytes.end <= at).is_some() {}
            let mut end = content.text.len();
            let mut style = base;
            if let Some(run) = styles.peek() {
                if run.bytes.start > at {
                    end = end.min(run.bytes.start);
                } else {
                    end = end.min(run.bytes.end);
                    style = &run.style;
                }
            }
            let mut active = true;
            if let Some(format) = formats.peek() {
                if format.bytes.start > at {
                    end = end.min(format.bytes.start);
                } else {
                    end = end.min(format.bytes.end);
                    active = format.format.snap_to_grid != Some(false);
                }
            }
            let mut value = style.clone();
            if active {
                if snap {
                    value.grid_emu = Some(pitch);
                } else {
                    value.spacing_emu = value
                        .spacing_emu
                        .checked_add(offset)
                        .ok_or(PaginationError::ResourceLimit)?;
                }
            }
            if let Some(last) = runs.last_mut()
                && last.bytes.end == at
                && last.style == value
            {
                last.bytes.end = end;
            } else if &value != base {
                runs.push(StyledRange {
                    bytes: at..end,
                    style: value,
                });
            }
            at = end;
        }
        content.styles = runs;
        content.char_pitch = Some(pitch);
        Ok(())
    }
}
