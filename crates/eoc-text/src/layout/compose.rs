use super::resolve::Run;
use super::{
    Analysis, Cluster, FontIssue, FontIssueKind, Fonts, Glyphs, LayoutError, LineBox, LineMetrics,
    Marks, Paragraph, Range, RubyBox, TextLayout, TextStyle, adjust, leaders::Leaders,
};
use super::{Caps, caps};
use crate::Synthesis;
use crate::breaks::{self, Hints, Unit};
use crate::itemize::KEY;
use crate::shape::{Request, Shaped};
use crate::{Baseline, Feature, face::half_points};
use std::sync::Arc;

fn add(left: i64, right: i64) -> Result<i64, LayoutError> {
    left.checked_add(right).ok_or(LayoutError::InvalidMetric)
}

struct Block {
    range: Range<usize>,
    ruby: Option<Box<RubyBox>>,
    hyphen: Option<Box<Hyphen>>,
}

struct Hyphen {
    mark: Cluster,
    metrics: LineMetrics,
}

#[derive(Default)]
struct Measured {
    clusters: Vec<Cluster>,
    metrics: Vec<LineMetrics>,
    /// The same of the text alone, as if nothing were raised. Zero for inline objects.
    levels: Vec<LineMetrics>,
    marks: Vec<Marks>,
    hints: Vec<Hints>,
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

/// Whether PowerPoint 16.0.20625 kerns over the border of these runs: the font and the full size are the
/// same and neither turns kerning off. Language, spacing and raising make no difference, nor does the
/// script that a space beside the border was given. Text from right to left and capitals were not
/// measured.
fn joins(text: &str, a: &Run<'_>, b: &Run<'_>) -> bool {
    let blank = text[a.bytes.clone()].ends_with(char::is_whitespace)
        || text[b.bytes.clone()].starts_with(char::is_whitespace);
    let plain = |run: &Run<'_>| {
        let off = |feature: &Feature| feature.tag == *b"kern" && feature.value == 0;
        !run.control
            && run.inline_box.is_none()
            && run.level.is_multiple_of(2)
            && run.style.caps == Caps::Plain
            && !run.style.features.iter().any(off)
    };
    plain(a)
        && plain(b)
        && a.bytes.end == b.bytes.start
        && (a.font, a.sideways) == (b.font, b.sideways)
        && (blank || a.script == b.script)
        && a.style.size_emu == b.style.size_emu
        && a.style.width_percent == b.style.width_percent
        && a.style.style == b.style.style
        && a.style.axes == b.style.axes
}

/// What kerning adds between the last letter of one run and the first of the next, or `None` if the two
/// take another shape together.
fn kerning(
    fonts: &mut Fonts,
    text: &str,
    run: &Run<'_>,
    [first, second]: [Range<usize>; 2],
) -> Result<Option<i64>, LayoutError> {
    let style = TextStyle {
        baseline: Baseline::Normal,
        rise_emu: 0,
        ..run.style.clone()
    };
    let mut shape = |bytes: Range<usize>| -> Result<(Vec<u16>, i64), LayoutError> {
        let shaped = fonts.shape(Request {
            text: &text[bytes],
            before: "",
            after: "",
            font: run.font,
            style: &style,
            script: run.script,
            rtl: false,
            upright: false,
        })?;
        let glyphs = shaped.iter().flat_map(|part| &part.glyphs);
        let advance = shaped.iter().map(|part| part.advance).sum();
        Ok((glyphs.map(|glyph| glyph.id).collect(), advance))
    };
    let (mut apart, left) = shape(first.clone())?;
    let (more, right) = shape(second.clone())?;
    let (together, whole) = shape(first.start..second.end)?;
    apart.extend(more);
    Ok((together == apart).then_some(whole - left - right))
}

fn measure(
    fonts: &mut Fonts,
    text: &str,
    analysis: &Analysis<'_>,
    runs: &[Run<'_>],
    p: &Paragraph,
    issues: &mut Vec<FontIssue>,
    hidden: &[usize],
) -> Result<Measured, LayoutError> {
    let mut result = Measured::default();
    let count = analysis.items.len();
    result
        .clusters
        .try_reserve(count)
        .map_err(|_| LayoutError::ResourceLimit)?;
    result
        .metrics
        .try_reserve(count)
        .map_err(|_| LayoutError::ResourceLimit)?;
    result
        .hints
        .try_reserve(count)
        .map_err(|_| LayoutError::ResourceLimit)?;
    let mut control_metrics: Option<(&Run<'_>, crate::shape::Metrics)> = None;
    let word = p.word_metrics && !p.vertical;
    for (index, run) in runs.iter().enumerate() {
        let rtl = run.level % 2 == 1;
        let before = index.checked_sub(1).map(|at| &runs[at]);
        let join = before
            .filter(|before| p.slide && !p.upright && joins(text, before, run))
            .filter(|_| !p.vertical || run.sideways)
            .map(|_| result.clusters.len());
        if let Some(object) = run.inline_box {
            result.clusters.push(Cluster {
                bytes: run.bytes.clone(),
                graphemes: run.items.clone(),
                start: 0,
                advance: object.advance,
                rtl,
                sideways: false,
                font: run.font,
                printer_fallback: false,
                size_emu: add(object.ascent, object.descent)?,
                x_size_emu: object.advance,
                axes: Arc::default(),
                synthesis: Synthesis::default(),
                glyphs: Glyphs::default(),
                rise_emu: 0,
                plain_size_emu: run.style.size_emu,
                small: false,
            });
            result.metrics.push(LineMetrics {
                ascent: object.ascent,
                descent: object.descent,
                line_gap: 0,
            });
            result.levels.push(LineMetrics::default());
            result.marks.push(Marks::default());
            result.hints.push(Hints {
                inline: true,
                ..Hints::default()
            });
            continue;
        }
        let axes: Arc<[_]> = fonts
            .info(run.font)?
            .resolve_axes(run.style.style, &run.style.axes)?
            .into();
        let synthesis = fonts.info(run.font)?.lacks(run.style.style);
        let mut start = run.items.start;
        let data = &text[run.bytes.clone()];
        let shaped = if run.control {
            let metrics = if let Some((previous, metrics)) = control_metrics
                && previous.font == run.font
                && previous.sideways == run.sideways
                && std::ptr::eq(previous.style, run.style)
            {
                metrics
            } else {
                let metrics =
                    fonts.run_metrics(run.font, run.style, p.vertical && !run.sideways, &axes)?;
                control_metrics = Some((run, metrics));
                metrics
            };
            Arc::from([Shaped {
                metrics: metrics.line,
                level: metrics.level,
                bytes: 0..data.len(),
                glyphs: Glyphs::default(),
                advance: 0,
                size_emu: metrics.y_size,
                x_size_emu: metrics.x_size,
                rise_emu: metrics.rise,
            }])
        } else {
            let first = hidden.partition_point(|&at| at <= run.bytes.start);
            let split = hidden.get(first).is_some_and(|&at| at < run.bytes.end);
            let mut style = adjust::style(run.style, &run.script, p, split);
            if run.style.opentype && !fonts.info(run.font)?.kerns {
                let features = &mut style.to_mut().features;
                features.retain(|feature| feature.tag != *b"kern");
                features.push(Feature {
                    tag: *b"kern",
                    value: 0,
                });
            }
            if run.small {
                let size = (run.style.size_emu * 4 / 5).max(1);
                style.to_mut().size_emu = if word { half_points(size) } else { size };
            }
            let lowered = match style.baseline {
                Baseline::Super => Some(false),
                Baseline::Sub => Some(true),
                Baseline::Normal | Baseline::Shifted(_) => None,
            };
            if let Some(lowered) = lowered.filter(|_| word && style.scripts.is_none())
                && let Some(shift) = fonts.info(run.font)?.word_script(style.size_emu, lowered)?
            {
                style.to_mut().baseline = Baseline::Shifted(shift);
            }
            let shown = caps::shown(data, run.style);
            let shaped = fonts.shape(Request {
                text: &shown,
                before: &text[..run.bytes.start],
                after: &text[run.bytes.end..],
                font: run.font,
                style: &style,
                script: run.script,
                rtl,
                upright: p.vertical && !run.sideways,
            })?;
            if run.style.caps == Caps::Plain {
                shaped
            } else {
                caps::restore(data, run.style, shaped, rtl)
            }
        };
        // In Word a line keeps the height of the text before it became smaller.
        let full = if word && (run.small || run.style.baseline != Baseline::Normal) {
            let plain = TextStyle {
                baseline: Baseline::Normal,
                ..run.style.clone()
            };
            let metrics = fonts.run_metrics(run.font, &plain, false, &axes)?;
            Some((metrics.line, metrics.level, metrics.y_size))
        } else {
            None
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
            if (part.glyphs.iter().any(|g| g.id == 0)
                || fonts.has_picture(run.font, &part.glyphs)?)
                && run.issue != Some(FontIssueKind::MissingGlyph)
            {
                report(issues, run, bytes.clone(), FontIssueKind::MissingGlyph);
            }
            let mut cluster = Cluster {
                printer_fallback: false,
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
                synthesis,
                glyphs: part.glyphs.clone(),
                rise_emu: part.rise_emu,
                plain_size_emu: run.style.size_emu,
                small: run.small,
            };
            if text[cluster.bytes.clone()].ends_with(KEY) {
                // PowerPoint 16.0.20625 has colors for all emoji but the keys.
                cluster.synthesis.black = p.slide;
                // Office draws the box for the missing mark over the digit and the letter behind it.
                if fonts.follows_office()
                    && let [digit, mark] = &mut cluster.glyphs[..]
                    && mark.id == 0
                {
                    cluster.advance -= mark.x_advance;
                    mark.x_advance = 0;
                    mark.x_offset -= digit.x_advance / 4;
                }
            }
            let (given, level, size) = full.unwrap_or((part.metrics, part.level, part.size_emu));
            let mut metrics = given;
            adjust::printer(fonts, &mut cluster, &mut metrics, run.style, size, p)?;
            adjust::snap(fonts, &mut cluster, p)?;
            result
                .hints
                .push(adjust::apply(fonts, text, &mut cluster, run.style, p)?);
            // What a printer or Word adds to the line counts for both.
            result.levels.push(LineMetrics {
                ascent: level.ascent + metrics.ascent - given.ascent,
                descent: level.descent + metrics.descent - given.descent,
                line_gap: metrics.line_gap,
            });
            result.metrics.push(metrics);
            // A space gives the line this room too, although no sign stands at it.
            result.marks.push(run.style.marks);
            result.clusters.push(cluster);
            start = end;
        }
        if start != run.items.end {
            return Err(LayoutError::InvalidRange);
        }
        if let Some(at) = join
            && let [.., last, next] = &mut result.clusters[..=at]
            && let Some(by) = kerning(fonts, text, run, [last.bytes.clone(), next.bytes.clone()])?
            && let Some(glyph) = last.glyphs.last_mut()
            && last.advance + by >= 0
        {
            glyph.x_advance += by;
            last.advance += by;
        }
    }
    adjust::close_pairs(text, &mut result.clusters, &mut result.hints, p);
    Ok(result)
}

fn blocks(
    fonts: &mut Fonts,
    text: &str,
    measured: &Measured,
    runs: &[Run<'_>],
    p: &Paragraph,
) -> Result<(Vec<Unit>, Vec<Block>), LayoutError> {
    let clusters = &measured.clusters;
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
            opts.printer = p.printer.clone();
            let mut layout = fonts.layout(&label.text, &label.style, &[], &opts)?;
            if layout.lines.len() != 1 {
                return Err(LayoutError::InvalidRange);
            }
            let line = layout.lines.pop().ok_or(LayoutError::InvalidRange)?;
            advance = advance.max(line.advance);
            ruby = Some(Box::new(RubyBox {
                base: label.bytes.clone(),
                offset: 0,
                thickness: line.thickness,
                clusters: line.clusters.into_vec(),
                issues: layout.issues,
            }));
        } else if measured.hints[at].grid.is_some() {
            let ceiling = annotations.peek().map_or(clusters.len(), |r| {
                clusters.partition_point(|c| c.bytes.start < r.bytes.start)
            });
            (end, advance) = adjust::grid(text, &clusters[..ceiling], &measured.hints, at, p)?;
        }
        let last = &clusters[end - 1];
        let bytes = start..last.bytes.end;
        let hyphen = if &text[bytes.clone()] == "\u{ad}"
            || !measured.hints[at].inline && p.hyphens.binary_search(&bytes.end).is_ok()
        {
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
            let part = shaped.first().ok_or(LayoutError::InvalidFont)?;
            let mut mark = last.clone();
            mark.glyphs.clone_from(&part.glyphs);
            mark.advance = part.advance;
            mark.size_emu = part.size_emu;
            mark.x_size_emu = part.x_size_emu;
            mark.printer_fallback = false;
            let mut metrics = part.metrics;
            let size = mark.size_emu;
            adjust::printer(fonts, &mut mark, &mut metrics, run.style, size, p)?;
            Some(Box::new(Hyphen { mark, metrics }))
        } else {
            None
        };
        units.push(Unit {
            bytes,
            advance,
            ruby: ruby.is_some(),
            hyphen: hyphen.as_ref().map_or(0, |s| s.mark.advance),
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

fn center(
    base: &mut [Cluster],
    order: &[usize],
    measured: i64,
    vertical: bool,
) -> Result<(), LayoutError> {
    let original = base.iter().try_fold(0, |total, c| add(total, c.advance))?;
    let mut extra = measured
        .checked_sub(original)
        .filter(|&v| v >= 0)
        .ok_or(LayoutError::InvalidMetric)?;
    let inset = extra / 2;
    if extra > 0 {
        let first = &mut base[order[0]];
        first.advance = add(first.advance, inset)?;
        adjust::shift(first, inset, vertical)?;
        extra -= inset;
        let last = &mut base[*order.last().ok_or(LayoutError::InvalidRange)?];
        last.advance = add(last.advance, extra)?;
    }
    Ok(())
}

fn append_hyphen(last: &mut Cluster, mut mark: Cluster, vertical: bool) -> Result<(), LayoutError> {
    last.printer_fallback |= mark.printer_fallback;
    let advance = add(last.advance, mark.advance)?;
    if last.rtl && !vertical {
        last.glyphs.prepend(mark.glyphs);
    } else {
        // Tracking and grid padding change the cluster extent but not the pen inside its glyphs.
        let pen = last.glyphs.iter().try_fold(0, |position, glyph| {
            add(
                position,
                if vertical && !last.sideways {
                    glyph.y_advance
                } else {
                    glyph.x_advance
                },
            )
        })?;
        let distance = pen.checked_abs().ok_or(LayoutError::InvalidMetric)?;
        adjust::shift(&mut mark, last.advance - distance, vertical)?;
        last.glyphs.extend(mark.glyphs.iter().cloned());
    }
    last.advance = advance;
    Ok(())
}

pub(super) fn compose(
    fonts: &mut Fonts,
    text: &str,
    analysis: &Analysis<'_>,
    runs: &[Run<'_>],
    p: &Paragraph,
    style: &TextStyle,
    hidden: &[usize],
) -> Result<TextLayout, LayoutError> {
    let mut issues = Vec::new();
    let measured = measure(fonts, text, analysis, runs, p, &mut issues, hidden)?;
    let (units, mut blocks) = blocks(fonts, text, &measured, runs, p)?;
    let Measured {
        mut clusters,
        mut metrics,
        levels,
        marks,
        mut hints,
    } = measured;
    for (i, block) in blocks.iter().enumerate() {
        hints[i] = hints[block.range.start];
    }
    hints.truncate(blocks.len());
    let planned = breaks::plan(text, &units, p, &hints)?;
    let mut leaders = Leaders::new();
    let ranges: Vec<_> = units.iter().map(|u| u.bytes.clone()).collect();
    let mut offset = 0;
    let mut lines = Vec::new();
    for mut line in planned {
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
        // The breaker has left out the gap of an object that ends the line.
        if let Some(last) = line_blocks.last()
            && let cluster = &mut clusters[last.range.start]
            && let Ok(found) = p
                .inline_boxes
                .binary_search_by_key(&cluster.bytes.start, |object| object.byte)
        {
            cluster.advance -= p.inline_boxes[found].gap;
        }
        let order = analysis.visual_order(&ranges[line.units.clone()])?;
        breaks::justify(text, line_units, p, &order, &mut line)?;
        for &(logical, leader) in &line.leaders {
            let index = line_blocks[logical].range.start;
            let tab = &mut clusters[index];
            tab.advance = line.advances[logical];
            let at = runs.partition_point(|run| run.bytes.end <= tab.bytes.start);
            let run = runs.get(at).ok_or(LayoutError::InvalidRange)?;
            let (actual, issue) = leaders.fill(fonts, tab, run.style, leader, p)?;
            metrics[index] = actual;
            if let Some(issue) = issue {
                issues.push(issue);
            }
        }
        let mut natural = LineMetrics::default();
        let mut plain = LineMetrics::default();
        let mut signs = Marks::default();
        let mut has_inline = false;
        if line_blocks.is_empty() && fonts.faces().next().is_some() {
            natural = fonts
                .style_metrics_for_printer(
                    style,
                    p.printer.as_deref(),
                    p.word_metrics && !p.vertical,
                )?
                .0;
        }
        let count = line_blocks.iter().map(|b| b.range.len()).sum();
        let mut visual = Vec::with_capacity(count);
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
            for index in block.range.clone() {
                let mut value = metrics[index];
                if clusters[index].bytes.end <= p.label_bytes {
                    // A label raises its line, but it is no text that a multiple spacing applies to.
                    value.descent = 0;
                } else {
                    plain.include(levels[index]);
                }
                natural.include(value);
                signs.under |= marks[index].under;
                signs.beside |= marks[index].beside;
            }
            let base = &mut clusters[block.range.clone()];
            let start = pen;
            if let Some(hyphen) = &block.hyphen {
                // Also keep the effective em on a hidden soft hyphen.
                let last = base.last_mut().ok_or(LayoutError::InvalidRange)?;
                last.size_emu = hyphen.mark.size_emu;
                last.x_size_emu = hyphen.mark.x_size_emu;
            }
            let hyphen = if line.hyphenated && logical + 1 == line_units.len() {
                let hyphen = block.hyphen.take().ok_or(LayoutError::InvalidRange)?;
                natural.include(hyphen.metrics);
                Some(hyphen.mark)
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
            let hint = hints[line.units.start + logical];
            if let Some(mut ruby) = block.ruby.take() {
                center(base, parts, content, p.vertical)?;
                let smaller = ruby
                    .clusters
                    .iter()
                    .try_fold(0, |total, c| add(total, c.advance))?;
                let inset = (content - smaller).max(0) / 2;
                for c in &mut ruby.clusters {
                    c.start = add(c.start, inset)?;
                }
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
                annotations.push(*ruby);
            } else if hint.grid.is_some() {
                center(base, parts, content, p.vertical)?;
            } else if hint.inline {
                has_inline = true;
            } else {
                base[0].advance = content;
                adjust::shift(&mut base[0], -line.insets[logical], p.vertical)?;
            }
            if let Some(mark) = hyphen {
                let last = base.last_mut().ok_or(LayoutError::InvalidRange)?;
                append_hyphen(last, mark, p.vertical)?;
            }
            for &index in parts {
                let glyphs = std::mem::take(&mut base[index].glyphs);
                let mut c = base[index].clone();
                c.glyphs = glyphs;
                c.start = pen;
                pen = add(pen, c.advance)?;
                visual.push(c);
            }
            if pen - start != width {
                return Err(LayoutError::InvalidMetric);
            }
        }
        let content = add(natural.ascent, natural.descent)?;
        let thickness = if has_inline {
            p.line_height.max(content)
        } else {
            p.line_height
        };
        let space = thickness - content;
        let ascent = natural.ascent + if space < 0 { space } else { space / 2 };
        lines.push(LineBox {
            ascent,
            metrics: natural,
            text_metrics: plain,
            hanging: line.hanging,
            bytes,
            graphemes,
            offset,
            advance: pen,
            thickness,
            clusters: visual.into(),
            ruby: annotations,
            hyphenated: line.hyphenated,
            marks: signs,
        });
        offset = add(offset, thickness)?;
    }
    issues.sort_by_key(|issue| issue.bytes.start);
    Ok(TextLayout {
        vertical: p.vertical,
        lines,
        issues,
    })
}
