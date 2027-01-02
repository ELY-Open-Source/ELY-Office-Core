use std::collections::VecDeque;

use eoc_model::{Alignment, GridKind, LineSpacing, Model, ParagraphFlow, Section, StyleId};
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
            metrics.ascent - text.ascent + scale(text.ascent, i64::from(n), 240)?
        }
        Some(LineSpacing::Auto(_)) | None => metrics.ascent,
    };
    Ok((actual, ascent.max(0)))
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
