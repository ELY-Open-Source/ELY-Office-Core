use std::collections::VecDeque;

use eoc_model::{
    Alignment, GridKind, LineSpacing, Model, Object, ObjectId, ParagraphFlow, Place, Section,
    StyleId,
};
use eoc_text::{LineBox, LineMetrics};

use super::{
    Pager, PaginationError, Result, emu,
    runs::{Content, Measured},
};

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Previous {
    pub style: Option<StyleId>,
    pub after: i64,
    pub contextual: bool,
    /// An entry of a list, and whether its spacing after is automatic.
    pub numbered: bool,
    pub automatic: bool,
}

fn scale(value: i64, factor: i64, divisor: i64) -> Result<i64> {
    let result =
        (i128::from(value) * i128::from(factor) + i128::from(divisor / 2)) / i128::from(divisor);
    i64::try_from(result).map_err(|_| PaginationError::ResourceLimit)
}

pub(super) fn line_pitch(section: &Section) -> Option<i64> {
    let grid = section.grid.as_ref()?;
    if matches!(grid.kind, None | Some(GridKind::Default)) {
        return None;
    }
    grid.line_pitch.filter(|&value| value > 0).map(emu)
}

pub(super) fn natural(metrics: LineMetrics) -> Result<i64> {
    metrics
        .ascent
        .checked_add(metrics.descent)
        .and_then(|sum| sum.checked_add(metrics.line_gap))
        .filter(|h| *h > 0)
        .ok_or(PaginationError::InvalidGeometry)
}

pub(super) fn height(
    model: &Model,
    (metrics, text): (LineMetrics, LineMetrics),
    line: Option<LineSpacing>,
    grid: Option<i64>,
    page_top: bool,
) -> Result<(i64, i64)> {
    let single = natural(metrics)?;
    let word = model.has_word_settings();
    let suppress = page_top
        && (model.word_settings().enabled("suppressTopSpacing")
            || matches!(line, Some(LineSpacing::AtLeast(_)))
                && model.word_settings().enabled("suppressSpacingAtTopOfPage"));
    let pitch = if matches!(line, Some(LineSpacing::Exact(_))) {
        None
    } else {
        grid
    };
    let fitted = |height: i64| -> Result<i64> {
        if let Some(pitch) = pitch {
            ((height - 1) / pitch + 1)
                .checked_mul(pitch)
                .ok_or(PaginationError::ResourceLimit)
        } else {
            Ok(height)
        }
    };
    let actual = match line {
        Some(LineSpacing::Exact(n)) => {
            if suppress {
                emu(n).min(single)
            } else {
                emu(n)
            }
        }
        Some(LineSpacing::AtLeast(n)) => {
            let least = if suppress { 0 } else { emu(n) };
            if word {
                // The given height itself is not fitted to the grid.
                fitted(single)?.max(least)
            } else {
                fitted(single.max(least))?
            }
        }
        // Word multiplies the height of the text, but not pictures or raised text. Measured in 78 lines.
        Some(LineSpacing::Auto(n)) if word && pitch.is_none() => {
            let text = text.ascent + text.descent + text.line_gap;
            (single - text + scale(text, i64::from(n), 240)?).max(1)
        }
        // Word does not press a line on a grid below one step of it.
        Some(LineSpacing::Auto(n)) => {
            let least = pitch.filter(|_| word).unwrap_or(1);
            scale(fitted(single)?, i64::from(n), 240)?.max(least)
        }
        None => fitted(single)?,
    };
    if actual <= 0 {
        return Err(PaginationError::InvalidGeometry);
    }
    // Measured in Word for three fonts, every kind of line spacing and modes 12 and 15.
    let extra = actual - single;
    let ascent = match line {
        _ if !word => {
            let leading = extra + metrics.line_gap;
            metrics.ascent + if leading < 0 { leading } else { leading / 2 }
        }
        Some(LineSpacing::Exact(_))
            if extra >= 0 && model.word_settings().enabled("noExtraLineSpacing") =>
        {
            metrics.ascent
        }
        // The same share for every font.
        Some(LineSpacing::Exact(_)) => scale(actual, 4, 5)?,
        _ if pitch.is_some() => metrics.ascent + extra / 2,
        Some(LineSpacing::AtLeast(_)) => metrics.ascent + extra,
        Some(LineSpacing::Auto(n)) if extra < 0 => {
            // What is below the line shrinks by the factor, also lowered text and equations.
            actual - scale(metrics.descent + metrics.line_gap, i64::from(n), 240)?
        }
        Some(LineSpacing::Auto(_)) | None => metrics.ascent,
    };
    Ok((actual, ascent.max(0)))
}

/// What counts below a line at the end of a page.
pub(super) struct Foot {
    /// Border and spacing below the last line.
    last: i64,
    /// How far the room that a multiple adds to a line may stand out at most.
    hang: i64,
}

impl Foot {
    /// To be added to the height of a line with this natural height.
    pub(super) fn below(&self, height: i64, single: i64, last: bool) -> i64 {
        let hang = (height - single).clamp(0, self.hang);
        if last { self.last - hang } else { -hang }
    }
}

/// The East Asian text that the defaults of a document state.
pub(super) fn asian_text(model: &Model) -> eoc_render::AsianText {
    let settings = model.word_settings();
    let stated = settings.default_asian_language.as_deref();
    eoc_render::AsianText::of(stated.or(settings.theme_asian_language.as_deref()))
}

/// Gives a line the room of its signs of emphasis: a quarter of its height, below the letters or above them.
/// From 1.25 lines on they stand in the room that the multiple adds. Measured in Word 16.0.20625 in 81 lines.
/// It counts once, so it has to come before the height of the line.
pub(super) fn reserve_marks(
    model: &Model,
    line: &mut LineBox,
    spacing: Option<LineSpacing>,
    grid: Option<i64>,
) -> Result<()> {
    let marks = std::mem::take(&mut line.marks);
    if marks == eoc_text::Marks::default()
        || !model.has_word_settings()
        || matches!(spacing, Some(LineSpacing::Exact(_)))
    {
        return Ok(());
    }
    let quarter = natural(line.metrics)? / 4;
    let (room, wide) = match spacing {
        Some(LineSpacing::Auto(n)) if n < 240 => (scale(quarter, i64::from(n), 240)?, false),
        Some(LineSpacing::Auto(n)) => (quarter, n >= 300 && grid.is_none()),
        _ => (quarter, false),
    };
    if marks.beside && asian_text(model).marks_above() {
        line.metrics.ascent += room;
        if wide {
            line.metrics.descent -= room;
        }
    } else if !wide {
        line.metrics.descent += room;
    }
    Ok(())
}

/// The metrics of a line and those of its text alone.
pub(super) fn sizes(line: &LineBox) -> (LineMetrics, LineMetrics) {
    (line.metrics, line.text_metrics)
}

pub(super) fn set_height(line: &mut LineBox, dimensions: (i64, i64)) {
    (line.thickness, line.ascent) = dimensions;
}

impl Pager<'_> {
    pub(super) fn space(&self, flow: &ParagraphFlow, before: bool, single: i64) -> Result<i64> {
        let (auto, lines, twips) = if before {
            (flow.before_auto, flow.before_lines, flow.before)
        } else {
            (flow.after_auto, flow.after_lines, flow.after)
        };
        if auto == Some(true) {
            if self
                .model
                .word_settings()
                .enabled("doNotUseHTMLParagraphAutoSpacing")
            {
                return Ok(emu(if before { 100 } else { 200 }));
            }
            // Measured in Word for fonts from 8 to 20 points in every mode.
            return Ok(emu(280));
        }
        if let Some(n) = lines.filter(|n| *n != 0) {
            return scale(single, i64::from(n.max(0)), 100);
        }
        Ok(emu(twips.unwrap_or(0)))
    }

    /// Measured in Word 16.0.20625 on 2,107 pages. At the end of a page the room that a multiple of the line adds
    /// may stand out, and the spacing after a paragraph does not count. Above footnotes both must fit from mode
    /// 15 on. On a grid this is not measured.
    pub(super) fn foot(
        &self,
        (content, line): (&Content, &LineBox),
        flow: &ParagraphFlow,
        (after, border): (i64, i64),
        grid: Option<i64>,
        balancing: bool,
    ) -> Foot {
        let plain = Foot {
            last: border,
            hang: 0,
        };
        if !self.model.has_word_settings() {
            return plain;
        }
        if self.model.word_settings().mode() == 15
            && (self.notes.reserved() > 0 || self.cites_footnote(content, line))
        {
            let after = if self.omits_after(content.object, flow) {
                0
            } else {
                after
            };
            return Foot {
                last: border + after,
                hang: 0,
            };
        }
        match flow.line {
            Some(LineSpacing::Auto(n)) if n > 240 && grid.is_none() && !balancing => {
                let height = self.pages.last().map_or(0, |page| page.height);
                let hang = (height - emu(self.layout.body_y.end)).max(0);
                Foot { last: border, hang }
            }
            _ => plain,
        }
    }

    /// Whether the paragraph behind this one has the same style, for which contextual spacing leaves the room out.
    fn omits_after(&self, id: ObjectId, flow: &ParagraphFlow) -> bool {
        if flow.contextual_spacing != Some(true) {
            return false;
        }
        let Ok(Place::Body(index)) = self.model.place(id) else {
            return false;
        };
        let style = |id| self.model.object_style(id).ok();
        self.model.order().get(index + 1).is_some_and(|&next| {
            matches!(self.model.object(next), Ok(Object::Paragraph(_))) && style(next) == style(id)
        })
    }

    /// The distance of a paragraph from the one before it.
    pub(super) fn gap_before(
        &self,
        mut previous: Option<Previous>,
        style: Option<StyleId>,
        flow: &ParagraphFlow,
        single: i64,
    ) -> Result<i64> {
        let mut before = self.space(flow, true, single)?;
        // Word leaves no automatic spacing between two entries of a list.
        if let Some(entry) = &mut previous
            && entry.numbered
            && flow.numbering.is_some()
        {
            if entry.automatic {
                entry.after = 0;
            }
            if flow.before_auto == Some(true) {
                before = 0;
            }
        }
        let contextual = flow.contextual_spacing == Some(true);
        Ok(self.gap(previous, style, contextual, before))
    }

    /// The larger of the two spacings. Word adds it to the full height of the lines around it,
    /// in every compatibility mode and for every line spacing.
    pub(super) fn gap(
        &self,
        previous: Option<Previous>,
        style: Option<StyleId>,
        contextual: bool,
        before: i64,
    ) -> i64 {
        let Some(previous) = previous else {
            return before;
        };
        if !self.model.has_word_settings() && !contextual && !previous.contextual {
            return previous.after.saturating_add(before);
        }
        // MS-DOC sprmPFContextualSpacing omits the affected margin before comparing the pair.
        if self.model.word_settings().mode() == 11 && previous.style == style {
            let top = if contextual { 0 } else { before };
            let bottom = if previous.contextual {
                0
            } else {
                previous.after
            };
            return top.max(bottom);
        }
        let mut space = previous.after.max(before);
        if previous.style == style {
            if previous.contextual {
                space = space.saturating_sub(previous.after);
            }
            if contextual {
                space = space.saturating_sub(before);
            }
        }
        space.max(0)
    }

    pub(super) fn flush_gap(&mut self) {
        if let Some(previous) = self.previous.take() {
            self.y = self
                .y
                .saturating_add(previous.after)
                .min(self.vertical().end);
        }
    }

    pub(super) fn fixed_lines(
        &mut self,
        content: &Content,
        width: i64,
        align: Alignment,
        pitch: Option<i64>,
        spacing: Option<LineSpacing>,
    ) -> Result<(VecDeque<Measured>, i64)> {
        let mut p = self.paragraph(content, width, 0, &ParagraphFlow::default(), align, None)?;
        p.rtl = content.rtl;
        let mut lines = self.shape(content, 0, 0, &p)?;
        let mut total = 0_i64;
        for measured in &mut lines {
            let line = &mut measured.line;
            reserve_marks(self.model, line, spacing, pitch)?;
            let geometry = height(self.model, sizes(line), spacing, pitch, false)?;
            set_height(line, geometry);
            line.offset = total;
            total = total
                .checked_add(line.thickness)
                .ok_or(PaginationError::ResourceLimit)?;
        }
        Ok((lines, total))
    }
}
