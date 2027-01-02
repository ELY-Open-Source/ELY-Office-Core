use super::{
    Cluster, FontIssue, FontIssueKind, Fonts, LayoutError, LineMetrics, Paragraph, TabLeader,
    TextStyle, adjust,
};
use crate::shape::{Request, scale_metric};

pub(super) struct Leaders {
    remaining: usize,
}

impl Leaders {
    pub fn new() -> Self {
        Self {
            remaining: 1_048_576,
        }
    }

    pub fn fill(
        &mut self,
        fonts: &mut Fonts,
        tab: &mut Cluster,
        style: &TextStyle,
        leader: TabLeader,
        paragraph: &Paragraph,
    ) -> Result<(LineMetrics, Option<FontIssue>), LayoutError> {
        let text = match leader {
            TabLeader::None => return Err(LayoutError::InvalidRange),
            TabLeader::Dots => ".",
            TabLeader::Dashes => "-",
            TabLeader::Line | TabLeader::Heavy => "_",
            TabLeader::MiddleDot => "·",
        };
        let ch = text.chars().next().ok_or(LayoutError::InvalidRange)?;
        let mut selected = None;
        for &(font, name) in fonts
            .ranked(&style.families, style.style, style.drawing)
            .iter()
        {
            if fonts.covers(font, ch)? {
                selected = Some((font, name));
                break;
            }
        }
        let (font, name) = selected.ok_or(LayoutError::MissingFont)?;
        let issue = (!style.families.is_empty() && name != Some(0)).then(|| FontIssue {
            bytes: tab.bytes.clone(),
            kind: if font == tab.font {
                FontIssueKind::MissingFont
            } else {
                FontIssueKind::MissingGlyph
            },
            requested: style.families.first().cloned(),
            used: font,
        });
        let upright = paragraph.vertical && !tab.sideways;
        let shaped = fonts.shape(Request {
            text,
            before: "",
            after: "",
            font,
            style,
            script: *b"Zyyy",
            rtl: false,
            upright,
        })?;
        let [part] = shaped.as_ref() else {
            return Err(LayoutError::InvalidFont);
        };
        let extent = tab.advance;
        tab.font = font;
        tab.axes = fonts
            .info(font)?
            .resolve_axes(style.style, &style.axes)?
            .into();
        tab.synthesis = fonts.info(font)?.lacks(style.style);
        tab.size_emu = part.size_emu;
        tab.x_size_emu = part.x_size_emu;
        tab.glyphs.clone_from(&part.glyphs);
        tab.advance = part.advance;
        let mut metrics = part.metrics;
        let size = tab.size_emu;
        adjust::printer(fonts, tab, &mut metrics, style, size, paragraph)?;
        if tab.advance <= 0 || tab.glyphs.is_empty() || tab.glyphs.iter().any(|g| g.id == 0) {
            return Err(LayoutError::InvalidFont);
        }
        let count =
            usize::try_from(extent / tab.advance).map_err(|_| LayoutError::ResourceLimit)?;
        let copies = if leader == TabLeader::Heavy { 2 } else { 1 };
        let size = count
            .checked_mul(copies)
            .and_then(|n| n.checked_mul(tab.glyphs.len()))
            .ok_or(LayoutError::ResourceLimit)?;
        self.remaining = self
            .remaining
            .checked_sub(size)
            .ok_or(LayoutError::ResourceLimit)?;
        let inset = extent % tab.advance / 2;
        adjust::shift(tab, inset, paragraph.vertical)?;
        // A heavy underline doubles the selected font's actual underline thickness.
        let thickness = if copies == 2 {
            let face = adjust::face(fonts, tab)?;
            let line = face.underline_metrics().ok_or(LayoutError::InvalidMetric)?;
            let em = if upright {
                tab.x_size_emu
            } else {
                tab.size_emu
            };
            let thickness = scale_metric(
                i32::from(line.thickness),
                em,
                i32::from(face.units_per_em()),
            )?;
            if thickness <= 0 {
                return Err(LayoutError::InvalidMetric);
            }
            thickness
        } else {
            0
        };
        let pattern = std::mem::take(&mut tab.glyphs);
        tab.glyphs
            .try_reserve_exact(size)
            .map_err(|_| LayoutError::ResourceLimit)?;
        for _ in 0..count {
            for glyph in &pattern {
                if thickness != 0 {
                    let mut extra = glyph.clone();
                    extra.x_advance = 0;
                    extra.y_advance = 0;
                    let offset = if upright {
                        &mut extra.x_offset
                    } else {
                        &mut extra.y_offset
                    };
                    *offset = offset
                        .checked_add(thickness)
                        .ok_or(LayoutError::InvalidMetric)?;
                    tab.glyphs.push(extra);
                }
                tab.glyphs.push(glyph.clone());
            }
        }
        tab.advance = extent;
        Ok((metrics, issue))
    }
}
