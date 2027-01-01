use std::collections::VecDeque;

use eoc_model::{Alignment, GridKind, LineSpacing, Model, ParagraphFlow, Section, StyleId};
use eoc_text::{LineBox, LineMetrics};

use super::{
    Pager, PaginationError, Result, emu,
    runs::{Content, Measured},
};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Previous {
    pub style: Option<StyleId>,
    pub after: i64,
    pub contextual: bool,
    pub leading: i64,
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
    metrics: LineMetrics,
    line: Option<LineSpacing>,
    grid: Option<i64>,
    page_top: bool,
) -> Result<(i64, i64)> {
    let single = natural(metrics)?;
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
            fitted(if suppress { single } else { single.max(emu(n)) })?
        }
        Some(LineSpacing::Auto(n)) => scale(fitted(single)?, i64::from(n), 240)?.max(1),
        None => fitted(single)?,
    };
    if actual <= 0 {
        return Err(PaginationError::InvalidGeometry);
    }
    let leading = actual - metrics.ascent - metrics.descent;
    let below = matches!(line, Some(LineSpacing::Exact(_)))
        && model.word_settings().enabled("noExtraLineSpacing");
    let above = match leading {
        ..0 => leading,
        _ if below => 0,
        _ => leading / 2,
    };
    let ascent = (metrics.ascent + above).max(0);
    Ok((actual, ascent))
}

pub(super) fn set_height(line: &mut LineBox, dimensions: (i64, i64)) {
    (line.thickness, line.ascent) = dimensions;
}

impl Pager<'_> {
    pub(super) fn space(
        &self,
        flow: &ParagraphFlow,
        before: bool,
        single: i64,
        font_size: i64,
    ) -> Result<i64> {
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
            // The default HTML paragraph margin is one em.
            return Ok(font_size);
        }
        if let Some(n) = lines.filter(|n| *n != 0) {
            return scale(single, i64::from(n.max(0)), 100);
        }
        Ok(emu(twips.unwrap_or(0)))
    }

    pub(super) fn gap(
        &self,
        style: Option<StyleId>,
        contextual: bool,
        before: i64,
        leading: i64,
    ) -> i64 {
        let Some(previous) = self.previous else {
            return before;
        };
        if !self.model.has_word_settings() && !contextual && !previous.contextual {
            return previous.after.saturating_add(before);
        }
        let extra = leading.max(previous.leading);
        // MS-DOC sprmPFContextualSpacing omits the affected margin before comparing the pair.
        if self.model.word_settings().mode() == 11 && previous.style == style {
            let top = if contextual { 0 } else { before };
            let bottom = if previous.contextual {
                0
            } else {
                previous.after
            };
            return top.max(bottom).saturating_sub(extra).max(0);
        }
        let mut space = previous.after.max(before).max(extra);
        if previous.style == style {
            if previous.contextual {
                space = space.saturating_sub(previous.after);
            }
            if contextual {
                space = space.saturating_sub(before);
            }
        }
        space.saturating_sub(extra).max(0)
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
            let geometry = height(self.model, line.metrics, spacing, pitch, false)?;
            set_height(line, geometry);
            line.offset = total;
            total = total
                .checked_add(line.thickness)
                .ok_or(PaginationError::ResourceLimit)?;
        }
        Ok((lines, total))
    }
}
