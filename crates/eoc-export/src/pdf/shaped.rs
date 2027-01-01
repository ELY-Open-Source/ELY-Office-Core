use super::{Page, PdfError, Result, Subsets, Writer, color, pt, real, unicode};
use crate::show::scene::format_at;
use crate::structure::language;
use eoc_model::{EMU_PER_PT, TextFormat};
use eoc_render::{LineRules, text_rules};
use eoc_text::{FontIssue, LineBox};
use std::fmt::Write;
use std::sync::Arc;

/// One shaped line in a coordinate system whose y axis points down.
pub(super) struct Shaped<'a> {
    pub(super) text: &'a str,
    pub(super) line: &'a LineBox,
    pub(super) x: i64,
    pub(super) baseline: i64,
    pub(super) color: [u8; 3],
    pub(super) formats: &'a [TextFormat],
    pub(super) issues: &'a [FontIssue],
    pub(super) rules: LineRules,
}

pub(super) fn spoken(formats: &[TextFormat], at: usize) -> Option<Arc<str>> {
    format_at(formats, at)
        .and_then(|format| format.language.as_deref())
        .and_then(language)
}

impl Shaped<'_> {
    /// Returns the characters of the line, or None when it has nothing to show.
    pub(super) fn value(&self) -> Result<Option<&str>> {
        let value = self
            .text
            .get(self.line.bytes.clone())
            .ok_or(PdfError::InvalidStructure)?;
        if value.is_empty() {
            return Ok(None);
        }
        if self.line.clusters.is_empty()
            || !self.line.ruby.is_empty()
            || self.line.clusters.iter().any(|c| c.sideways)
        {
            return Err(PdfError::InvalidStructure);
        }
        Ok(Some(value))
    }

    /// The caller has opened the marked content and passes the language already in force there.
    pub(super) fn paint(
        &self,
        out: &mut Writer<'_>,
        subsets: &mut Subsets<'_>,
        page: &mut Page,
        value: &str,
        own: Option<&Arc<str>>,
    ) -> Result<()> {
        writeln!(
            page.content,
            "/Span << /ActualText <{}> >> BDC\nBT",
            unicode(value, true)?
        )?;
        let mut previous = None;
        let mut current: Option<Arc<str>> = None;
        let mut rgb = None;
        let y = pt(self.baseline);
        for (i, c) in self.line.clusters.iter().enumerate() {
            if i.is_multiple_of(128) {
                out.check()?;
            }
            let text = self
                .text
                .get(c.bytes.clone())
                .ok_or(PdfError::InvalidStructure)?;
            let code = subsets.code(out, c, text, self.issues)?;
            let language = spoken(self.formats, c.bytes.start).filter(|tag| Some(tag) != own);
            if current != language {
                if current.is_some() {
                    page.content.push_str("EMC\n");
                }
                if let Some(tag) = &language {
                    writeln!(page.content, "/Span << /Lang ({tag}) >> BDC")?;
                }
                current = language;
            }
            let ink = format_at(self.formats, c.bytes.start)
                .and_then(|f| f.color_rgb)
                .unwrap_or(self.color);
            if rgb != Some(ink) {
                rgb = Some(ink);
                page.content.push_str(&color(ink));
            }
            if previous != Some(code.font) {
                previous = Some(code.font);
                page.fonts.insert(code.font);
                writeln!(page.content, "/F{} 1 Tf", code.font)?;
            }
            writeln!(
                page.content,
                "{} 0 0 {} {} {y} Tm <{:02X}> Tj",
                pt(c.x_size_emu),
                pt(-c.size_emu),
                pt(self.x + c.start),
                code.byte
            )?;
        }
        if current.is_some() {
            page.content.push_str("EMC\n");
        }
        page.content.push_str("ET\n");
        let lines = text_rules(subsets.fonts(), self.line, self.formats, self.rules)
            .map_err(|_| PdfError::InvalidStructure)?;
        for rule in lines {
            page.content
                .push_str(&color(rule.rgb.unwrap_or(self.color)));
            for (index, [x, height]) in rule.corners.iter().enumerate() {
                let [x, y] = [self.x as f64 + x, self.baseline as f64 - height]
                    .map(|v| real(v / EMU_PER_PT as f64));
                let step = if index == 0 { "m" } else { "l" };
                writeln!(page.content, "{x} {y} {step}")?;
            }
            page.content.push_str("h f\n");
        }
        page.content.push_str("EMC\n");
        Ok(())
    }
}
