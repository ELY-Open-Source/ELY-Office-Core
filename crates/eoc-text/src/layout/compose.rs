use super::resolve::Run;
use super::{
    Analysis, Cluster, FontIssue, FontIssueKind, Fonts, LayoutError, LineBox, Paragraph, Range,
    RubyBox, TextLayout,
};
use crate::breaks::{self, Unit};
use crate::shape::{Request, Shaped};
use std::sync::Arc;

fn add(left: i64, right: i64) -> Result<i64, LayoutError> {
    left.checked_add(right).ok_or(LayoutError::InvalidMetric)
}

struct Block {
    range: Range<usize>,
    ruby: Option<RubyBox>,
    hyphen: Option<Shaped>,
}

fn report(issues: &mut Vec<FontIssue>, run: &Run<'_>, range: Range<usize>, kind: FontIssueKind) {
    if let Some(last) = issues.last_mut()
        && last.bytes.end == range.start
        && last.used == run.font
        && last.kind == kind
        && last.requested.as_ref() == run.style.families.first()
    {
        last.bytes.end = range.end;
    } else {
        issues.push(FontIssue {
            bytes: range,
            kind,
            requested: run.style.families.first().cloned(),
            used: run.font,
        });
    }
}

fn measure(
    fonts: &mut Fonts,
    text: &str,
    analysis: &Analysis<'_>,
    runs: &[Run<'_>],
    vertical: bool,
    issues: &mut Vec<FontIssue>,
) -> Result<Vec<Cluster>, LayoutError> {
    let mut clusters = Vec::new();
    clusters
        .try_reserve(analysis.items.len())
        .map_err(|_| LayoutError::ResourceLimit)?;
    for run in runs {
        let rtl = run.level % 2 == 1;
        let axes: Arc<[_]> = fonts
            .info(run.font)?
            .resolve_axes(run.style.style, &run.style.axes)?
            .into();
        let mut start = run.items.start;
        let data = &text[run.bytes.clone()];
        let shaped = if run.control {
            Arc::from([Shaped {
                bytes: 0..data.len(),
                glyphs: Vec::new(),
                advance: 0,
                size_emu: run.style.size_emu,
                x_size_emu: run.style.size_emu,
            }])
        } else {
            fonts.shape(Request {
                text: data,
                before: &text[..run.bytes.start],
                after: &text[run.bytes.end..],
                font: run.font,
                style: run.style,
                script: run.script,
                rtl,
                upright: vertical && !run.sideways,
            })?
        };
        for part in shaped.iter() {
            let bytes = run.bytes.start + part.bytes.start..run.bytes.start + part.bytes.end;
            let mut end = start;
            while end < run.items.end && analysis.items[end].bytes.start < bytes.end {
                end += 1
            }
            if end == start
                || analysis.items[start].bytes.start != bytes.start
                || analysis.items[end - 1].bytes.end != bytes.end
            {
                return Err(LayoutError::InvalidRange);
            }
            if let Some(issue) = run.issue {
                report(issues, run, bytes.clone(), issue)
            }
            if part.glyphs.iter().any(|g| g.id == 0)
                && run.issue != Some(FontIssueKind::MissingGlyph)
            {
                report(issues, run, bytes.clone(), FontIssueKind::MissingGlyph);
            }
            clusters.push(Cluster {
                bytes,
                graphemes: start..end,
                start: 0,
                advance: part.advance,
                rtl,
                sideways: run.sideways,
                font: run.font,
                size_emu: part.size_emu,
                x_size_emu: part.x_size_emu,
                axes: axes.clone(),
                glyphs: part.glyphs.clone(),
            });
            start = end;
        }
        if start != run.items.end {
            return Err(LayoutError::InvalidRange);
        }
    }
    Ok(clusters)
}

fn blocks(
    fonts: &mut Fonts,
    text: &str,
    clusters: &[Cluster],
    runs: &[Run<'_>],
    p: &Paragraph,
) -> Result<(Vec<Unit>, Vec<Block>), LayoutError> {
    let mut units = Vec::new();
    let mut blocks = Vec::new();
    let mut annotations = p.ruby.iter().peekable();
    let mut at = 0;
    while at < clusters.len() {
        let first = &clusters[at];
        let start = first.bytes.start;
        let mut end = at + 1;
        let mut advance = first.advance;
        let mut ruby = None;
        if let Some(label) = annotations.next_if(|r| r.bytes.start == start) {
            while end < clusters.len() && clusters[end].bytes.start < label.bytes.end {
                advance = add(advance, clusters[end].advance)?;
                end += 1;
            }
            if clusters[end - 1].bytes.end != label.bytes.end {
                return Err(LayoutError::InvalidRange);
            }
            let mut opts = Paragraph::new(i64::MAX, label.style.size_emu);
            opts.vertical = p.vertical;
            opts.rtl = p.rtl;
            opts.compress = false;
            let mut layout = fonts.layout(&label.text, &label.style, &[], &opts)?;
            if layout.lines.len() != 1 {
                return Err(LayoutError::InvalidRange);
            }
            let line = layout.lines.pop().ok_or(LayoutError::InvalidRange)?;
            advance = advance.max(line.advance);
            ruby = Some(RubyBox {
                base: label.bytes.clone(),
                offset: 0,
                thickness: line.thickness,
                clusters: line.clusters,
                issues: layout.issues,
            });
        }
        let last = &clusters[end - 1];
        let bytes = start..last.bytes.end;
        let hyphen =
            if &text[bytes.clone()] == "\u{ad}" || p.hyphens.binary_search(&bytes.end).is_ok() {
                let i = runs.partition_point(|r| r.bytes.end <= last.bytes.start);
                let run = runs.get(i).ok_or(LayoutError::InvalidRange)?;
                let mark = if fonts.covers(last.font, '\u{2010}')? {
                    "\u{2010}"
                } else {
                    "-"
                };
                let shaped = fonts.shape(Request {
                    text: mark,
                    before: &text[..last.bytes.start],
                    after: "",
                    font: last.font,
                    style: run.style,
                    script: run.script,
                    rtl: last.rtl,
                    upright: p.vertical && !last.sideways,
                })?;
                Some(shaped.first().cloned().ok_or(LayoutError::InvalidFont)?)
            } else {
                None
            };
        units.push(Unit {
            bytes,
            advance,
            ruby: ruby.is_some(),
            hyphen: hyphen.as_ref().map_or(0, |s| s.advance),
        });
        blocks.push(Block {
            range: at..end,
            ruby,
            hyphen,
        });
        at = end;
    }
    if annotations.next().is_some() {
        return Err(LayoutError::InvalidRange);
    }
    Ok((units, blocks))
}

fn position_ruby(
    ruby: &mut RubyBox,
    base: &mut [Cluster],
    order: &[usize],
    measured: i64,
    vertical: bool,
) -> Result<(), LayoutError> {
    let smaller = ruby
        .clusters
        .iter()
        .try_fold(0, |total, c| add(total, c.advance))?;
    let original = base.iter().try_fold(0, |total, c| add(total, c.advance))?;
    let mut extra = (measured - original).max(0);
    let inset = extra / 2;
    let mut start = (measured - smaller).max(0) / 2;
    for c in &mut ruby.clusters {
        c.start = start;
        start = add(start, c.advance)?;
    }
    if extra > 0 {
        let first = &mut base[order[0]];
        first.advance = add(first.advance, inset)?;
        for glyph in &mut first.glyphs {
            if vertical && !first.sideways {
                glyph.y_offset = add(glyph.y_offset, -inset)?
            } else {
                glyph.x_offset = add(glyph.x_offset, inset)?
            }
        }
        extra -= inset;
        let last = &mut base[*order.last().ok_or(LayoutError::InvalidRange)?];
        last.advance = add(last.advance, extra)?;
    }
    Ok(())
}

pub(super) fn compose(
    fonts: &mut Fonts,
    text: &str,
    analysis: &Analysis<'_>,
    runs: &[Run<'_>],
    p: &Paragraph,
) -> Result<TextLayout, LayoutError> {
    let mut issues = Vec::new();
    let mut clusters = measure(fonts, text, analysis, runs, p.vertical, &mut issues)?;
    let (units, mut blocks) = blocks(fonts, text, &clusters, runs, p)?;
    let planned = breaks::lines(
        text,
        &units,
        p.limit,
        &p.tabs,
        p.tab_interval,
        &p.hyphens,
        p.compress,
    )?;
    let ranges: Vec<_> = units.iter().map(|u| u.bytes.clone()).collect();
    let mut offset = 0;
    let mut lines = Vec::new();
    for line in planned {
        let line_units = &units[line.units.clone()];
        let bytes = line_units
            .first()
            .zip(line_units.last())
            .map_or(text.len()..text.len(), |(first, last)| {
                first.bytes.start..last.bytes.end
            });
        let line_blocks = &mut blocks[line.units.clone()];
        let graphemes = line_blocks.first().zip(line_blocks.last()).map_or(
            analysis.items.len()..analysis.items.len(),
            |(first, last)| {
                clusters[first.range.start].graphemes.start
                    ..clusters[last.range.end - 1].graphemes.end
            },
        );
        let order = analysis.visual_order(&ranges[line.units.clone()])?;
        let mut visual = Vec::new();
        let mut annotations = Vec::new();
        let height = line_blocks
            .iter()
            .filter_map(|b| b.ruby.as_ref().map(|r| r.thickness))
            .max()
            .unwrap_or(0);
        offset = add(offset, height)?;
        let mut pen = 0;
        for logical in order {
            let block = &mut line_blocks[logical];
            let width = line.advances[logical];
            let base = &mut clusters[block.range.clone()];
            let start = pen;
            if let Some(mark) = &block.hyphen {
                // Also keep the effective em on a hidden soft hyphen.
                let last = base.last_mut().ok_or(LayoutError::InvalidRange)?;
                last.size_emu = mark.size_emu;
                last.x_size_emu = mark.x_size_emu;
            }
            let hyphen = if line.hyphenated && logical + 1 == line_units.len() {
                Some(block.hyphen.take().ok_or(LayoutError::InvalidRange)?)
            } else {
                None
            };
            let content = width - hyphen.as_ref().map_or(0, |h| h.advance);
            let spans: Vec<_> = if base.len() > 1 {
                base.iter().map(|c| c.bytes.clone()).collect()
            } else {
                Vec::new()
            };
            let visual_order;
            let parts = if base.len() > 1 {
                visual_order = analysis.visual_order(&spans)?;
                visual_order.as_slice()
            } else {
                &[0]
            };
            if let Some(mut ruby) = block.ruby.take() {
                position_ruby(&mut ruby, base, parts, content, p.vertical)?;
                ruby.offset = offset - ruby.thickness;
                for c in &mut ruby.clusters {
                    c.start = add(c.start, pen)?;
                    if base[0].rtl
                        && !p.vertical
                        && let Some(mark) = &hyphen
                    {
                        c.start = add(c.start, mark.advance)?;
                    }
                }
                annotations.push(ruby);
            } else {
                base[0].advance = content;
            }
            if let Some(mark) = hyphen {
                let last = base.last_mut().ok_or(LayoutError::InvalidRange)?;
                last.advance = add(last.advance, mark.advance)?;
                if last.rtl && !p.vertical {
                    last.glyphs.splice(..0, mark.glyphs);
                } else {
                    last.glyphs.extend(mark.glyphs);
                }
            }
            for &index in parts {
                let mut c = base[index].clone();
                c.start = pen;
                pen = add(pen, c.advance)?;
                visual.push(c);
            }
            if pen - start != width {
                return Err(LayoutError::InvalidMetric);
            }
        }
        lines.push(LineBox {
            bytes,
            graphemes,
            offset,
            advance: pen,
            thickness: p.line_height,
            clusters: visual,
            ruby: annotations,
            hyphenated: line.hyphenated,
        });
        offset = add(offset, p.line_height)?;
    }
    Ok(TextLayout {
        vertical: p.vertical,
        lines,
        issues,
    })
}
