use std::ops::Range;

use eoc_model::{Affinity, EditTarget, Object, Shape, Snapshot};
use eoc_render::{CaretLine, Flow, Point, Rect};
use eoc_text::{Cluster, Position};
use unicode_segmentation::GraphemeCursor;

use super::{Content, OutputPage, PaginationError, PrintedLine, Result};

/// A stored UTF-8 insertion stop on a confirmed page, in page-local EMUs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextPosition {
    /// One-based physical page.
    pub page: u32,
    /// Zero-based fragment in OutputPage::lines.
    pub line: usize,
    pub target: EditTarget,
    pub byte: usize,
    pub affinity: Affinity,
    pub x: i64,
    /// Top of the line box. In a turned line both lie at the top of the letters.
    pub y: i64,
}

fn boundary(text: &str, byte: usize) -> bool {
    text.is_char_boundary(byte)
        && GraphemeCursor::new(byte, text.len(), true).is_boundary(text, 0) == Ok(true)
}

fn editable(snapshot: &Snapshot, line: &PrintedLine) -> Result<Option<EditTarget>> {
    if line.repeated || !line.path.is_empty() {
        return Ok(None);
    }
    if let Some(cell) = line.cell {
        if cell.table == line.object {
            return Ok(Some(EditTarget::Cell(cell)));
        }
        // A paragraph of its own in the cell. Generated text such as a list number has no source.
        return Ok(line
            .source
            .is_some()
            .then_some(EditTarget::Object(line.object)));
    }
    if line.source.is_some()
        || matches!(snapshot.model().object(line.object)?, Object::Drawing(d) if matches!(d.shape, Shape::TextBox(_)))
    {
        return Ok(Some(EditTarget::Object(line.object)));
    }
    Ok(None)
}

// Text boxes and first-level cells have no generated prefix. Reuse the actual hidden-run projection.
fn plain_ranges(
    snapshot: &Snapshot,
    target: EditTarget,
    display: &str,
) -> Result<Vec<(Range<usize>, usize)>> {
    let model = snapshot.model();
    let text = target.text(model)?;
    if text == display {
        return Ok(vec![(0..text.len(), 0)]);
    }
    let mut content = Content::plain(target.object(), text);
    content.formats = model.layout_formats(target)?;
    let visible = content.filter_hidden(false)?;
    if content.text.as_ref() != display {
        return Err(PaginationError::InvalidGeometry);
    }
    Ok(visible.into_iter().map(|v| (v.original, v.start)).collect())
}

fn plain_source(
    ranges: &[(Range<usize>, usize)],
    display: usize,
    affinity: Affinity,
) -> Option<usize> {
    let mut candidates = ranges.iter().filter_map(|(source, start)| {
        let offset = display.checked_sub(*start)?;
        (offset <= source.len()).then(|| source.start + offset)
    });
    match affinity {
        Affinity::Before => candidates.next(),
        Affinity::After => candidates.next_back(),
    }
}

fn source_at(
    snapshot: &Snapshot,
    target: EditTarget,
    line: &PrintedLine,
    display: usize,
    affinity: Affinity,
) -> Result<Option<usize>> {
    let text = target.text(snapshot.model())?;
    let at = if let Some(source) = &line.source {
        if text.get(source.clone()) != line.text.get(line.line.bytes.clone()) {
            return Err(PaginationError::InvalidGeometry);
        }
        source.start + (display - line.line.bytes.start)
    } else {
        let ranges = plain_ranges(snapshot, target, &line.text)?;
        let Some(at) = plain_source(&ranges, display, affinity) else {
            return Ok(None);
        };
        at
    };
    Ok(boundary(text, at).then_some(at))
}

fn top(line: &PrintedLine) -> i64 {
    line.baseline - line.line.ascent
}

// Use the shaped advance once. A ligature has one stop interval per extended grapheme.
fn stop(cluster: &Cluster, index: usize) -> i64 {
    let count = cluster.graphemes.len() as i128;
    let offset = (i128::from(cluster.advance) * index as i128 + count / 2) / count;
    let forward = offset as i64;
    cluster.start
        + if cluster.rtl {
            cluster.advance - forward
        } else {
            forward
        }
}

fn cluster_hit(line: &PrintedLine, cluster: &Cluster, x: i64) -> Result<(usize, Affinity, i64)> {
    let count = cluster.graphemes.len();
    let width = cluster.advance;
    if count == 0 || width < 0 {
        return Err(PaginationError::InvalidGeometry);
    }
    let left = line.x + cluster.start;
    if width == 0 {
        return Ok((cluster.bytes.start, Affinity::After, left));
    }
    let render = |reason| PaginationError::Render {
        object: line.object,
        reason,
    };
    let flow = if cluster.rtl { Flow::Left } else { Flow::Right };
    let bounds = Rect::from_emu(0, 0, width as u64, 1).map_err(render)?;
    let stops: Vec<_> = (0..=count)
        .map(|i| width as f64 * i as f64 / count as f64)
        .collect();
    let caret = CaretLine::new(bounds, flow, &stops).map_err(render)?;
    let index = caret
        .hit(Point::from_emu(x - left, 0).map_err(render)?)
        .ok_or(PaginationError::InvalidGeometry)?;
    let data = line
        .text
        .get(cluster.bytes.clone())
        .ok_or(PaginationError::InvalidGeometry)?;
    let point = eoc_text::boundary(data, Position::Grapheme(index))
        .ok_or(PaginationError::InvalidGeometry)?;
    let edge = line.x + stop(cluster, index);
    let leading_half = if cluster.rtl { x > edge } else { x < edge };
    let before = index == count || index > 0 && leading_half;
    let affinity = if before {
        Affinity::Before
    } else {
        Affinity::After
    };
    Ok((cluster.bytes.start + point.utf8, affinity, edge))
}

pub(super) fn hit(
    snapshot: &Snapshot,
    page: &OutputPage,
    x: i64,
    y: i64,
) -> Result<Option<TextPosition>> {
    let inside =
        |b: crate::WrapRect| (b.left..b.right).contains(&x) && (b.top..b.bottom).contains(&y);
    if !(0..page.width).contains(&x)
        || !(0..page.height).contains(&y)
        || page.balloons.iter().any(|b| inside(b.bounds))
        || page
            .images
            .iter()
            .any(|image| !image.behind && inside(image.bounds))
    {
        return Ok(None);
    }
    for (index, line) in page.lines.iter().enumerate().rev() {
        let (x, y) = line.level(x, y);
        let y0 = top(line);
        if !(y0..y0 + line.line.thickness).contains(&y)
            || !(line.x..=line.x + line.line.advance).contains(&x)
        {
            continue;
        }
        let clusters = &line.line.clusters;
        let cluster = clusters
            .iter()
            .find(|c| {
                let start = line.x + c.start;
                (start..start + c.advance).contains(&x)
            })
            .or_else(|| {
                clusters
                    .iter()
                    .find(|c| c.advance == 0 && x == line.x + c.start)
            });
        let (display, affinity, edge) = if let Some(c) = cluster {
            cluster_hit(line, c, x)?
        } else if clusters.is_empty() && line.line.bytes.is_empty() && line.x == x {
            (line.line.bytes.start, Affinity::After, x)
        } else {
            continue;
        };
        let Some(target) = editable(snapshot, line)? else {
            return Ok(None);
        };
        let Some(byte) = source_at(snapshot, target, line, display, affinity)? else {
            return Ok(None);
        };
        let (x, y) = line.on_page(edge, y0);
        return Ok(Some(TextPosition {
            page: page.physical,
            line: index,
            target,
            byte,
            affinity,
            x,
            y,
        }));
    }
    Ok(None)
}

fn caret_x(line: &PrintedLine, display: usize, affinity: Affinity) -> Result<Option<i64>> {
    let bytes = &line.line.bytes;
    if !(bytes.start..=bytes.end).contains(&display) {
        return Ok(None);
    }
    if bytes.is_empty() {
        return Ok(Some(line.x));
    }
    let clusters = &line.line.clusters;
    let index = clusters.partition_point(|c| {
        c.bytes.end < display || (c.bytes.end == display && affinity == Affinity::After)
    });
    let Some(c) = clusters.get(index) else {
        return Ok(None);
    };
    if display == c.bytes.start && affinity == Affinity::Before {
        return Ok(None);
    }
    let data = line
        .text
        .get(c.bytes.clone())
        .ok_or(PaginationError::InvalidGeometry)?;
    let Some(point) = eoc_text::boundary(data, Position::Utf8(display - c.bytes.start)) else {
        return Ok(None);
    };
    if c.graphemes.is_empty() || point.grapheme > c.graphemes.len() {
        return Err(PaginationError::InvalidGeometry);
    }
    Ok(Some(line.x + stop(c, point.grapheme)))
}

pub(super) fn locate(
    snapshot: &Snapshot,
    pages: &[OutputPage],
    target: EditTarget,
    byte: usize,
    affinity: Affinity,
) -> Result<Option<TextPosition>> {
    let text = target.text(snapshot.model())?;
    if !boundary(text, byte) {
        return Ok(None);
    }
    let mut plain = None;
    let mut last = None;
    for page in pages {
        for (index, line) in page.lines.iter().enumerate() {
            if line.object != target.object() || editable(snapshot, line)? != Some(target) {
                continue;
            }
            let display = if let Some(source) = &line.source {
                if !(source.start..=source.end).contains(&byte) {
                    continue;
                }
                if text.get(source.clone()) != line.text.get(line.line.bytes.clone()) {
                    return Err(PaginationError::InvalidGeometry);
                }
                line.line.bytes.start + (byte - source.start)
            } else if let Some(display) = plain {
                display
            } else {
                let ranges = plain_ranges(snapshot, target, &line.text)?;
                let Some(display) = ranges.iter().find_map(|(original, start)| {
                    (original.start..=original.end)
                        .contains(&byte)
                        .then(|| start + (byte - original.start))
                }) else {
                    return Ok(None);
                };
                if plain_source(&ranges, display, affinity) != Some(byte) {
                    return Ok(None);
                }
                plain = Some(display);
                display
            };
            let side = if byte == 0 { Affinity::After } else { affinity };
            let (x, fallback) = if let Some(x) = caret_x(line, display, side)? {
                (x, false)
            } else if byte == text.len()
                && side == Affinity::After
                && let Some(x) = caret_x(line, display, Affinity::Before)?
            {
                (x, true)
            } else {
                continue;
            };
            let (x, y) = line.on_page(x, top(line));
            let position = TextPosition {
                page: page.physical,
                line: index,
                target,
                byte,
                affinity,
                x,
                y,
            };
            if !fallback {
                return Ok(Some(position));
            }
            last = Some(position);
        }
    }
    Ok(last)
}

/// Rectangles behind a stored byte range of one target on a page, merged along each line.
pub(super) fn selected(
    snapshot: &Snapshot,
    page: &OutputPage,
    target: EditTarget,
    bytes: Range<usize>,
) -> Result<Vec<crate::WrapRect>> {
    let mut found = Vec::new();
    let mut plain: Option<Vec<(Range<usize>, usize)>> = None;
    for line in &page.lines {
        if line.object != target.object() || editable(snapshot, line)? != Some(target) {
            continue;
        }
        let shown = line.line.bytes.clone();
        let sources = match (&line.source, &mut plain) {
            (Some(source), _) => vec![(source.clone(), shown.start)],
            (None, Some(ranges)) => ranges.clone(),
            (None, empty) => empty
                .insert(plain_ranges(snapshot, target, &line.text)?)
                .clone(),
        };
        let mut spans = Vec::new();
        for (source, start) in sources {
            let from = bytes.start.max(source.start);
            let to = bytes.end.min(source.end);
            if from >= to {
                continue;
            }
            let part = start + from - source.start..start + to - source.start;
            for cluster in line.line.clusters.iter().filter(|c| c.advance > 0) {
                let from = cluster.bytes.start.max(part.start);
                let to = cluster.bytes.end.min(part.end);
                if from >= to {
                    continue;
                }
                let data = line
                    .text
                    .get(cluster.bytes.clone())
                    .ok_or(PaginationError::InvalidGeometry)?;
                let edge = |at: usize| {
                    eoc_text::boundary(data, Position::Utf8(at - cluster.bytes.start))
                        .map(|point| line.x + stop(cluster, point.grapheme))
                        .ok_or(PaginationError::InvalidGeometry)
                };
                let (a, b) = (edge(from)?, edge(to)?);
                spans.push((a.min(b), a.max(b)));
            }
        }
        spans.sort_unstable();
        let mut merged: Vec<(i64, i64)> = Vec::new();
        for (left, right) in spans {
            match merged.last_mut() {
                Some(last) if left <= last.1 => last.1 = last.1.max(right),
                _ => merged.push((left, right)),
            }
        }
        let y = top(line);
        found.extend(merged.into_iter().map(|(left, right)| {
            let a = line.on_page(left, y);
            let b = line.on_page(right, y + line.line.thickness);
            crate::WrapRect {
                left: a.0.min(b.0),
                top: a.1.min(b.1),
                right: a.0.max(b.0),
                bottom: a.1.max(b.1),
            }
        }));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PrintOptions, paginate};
    use eoc_model::{
        Break, Cell, CellAddress, CellLayout, Comment, CommentTarget, CommentThread, Document,
        Drawing, Equation, Format, HeaderRun, Model, Page, ParagraphProperties, Section, Table,
        TableLayout,
    };
    use eoc_text::{Fonts, TextStyle};

    fn pages(snapshot: &Snapshot, options: &PrintOptions) -> Result<Vec<OutputPage>> {
        let mut fonts = Fonts::default();
        for data in [
            include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
            include_bytes!("../../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
            include_bytes!("../../../../tests/fixtures/fonts/Hebr/font.ttf").as_slice(),
        ] {
            fonts.add_embedded(data.into()).unwrap();
        }
        let options = PrintOptions {
            default_style: TextStyle {
                families: vec!["EOC-Latn".into()],
                ..TextStyle::default()
            },
            ..options.clone()
        };
        paginate(snapshot, &mut fonts, &options)
    }

    #[test]
    fn shaped_stops_preserve_combining_marks_ligatures_and_bidi_affinity() -> Result<()> {
        let mut model = Model::default();
        let text = "q\u{301}ffi中Aאב12B";
        let id = model.insert(Object::Paragraph(text.into()))?;
        let target = EditTarget::Object(id);
        let snapshot = Document::new(model)?.snapshot()?;
        let output = pages(&snapshot, &PrintOptions::default())?;
        let page = &output[0];
        let line = &page.lines[0];
        let y = top(line);
        assert_eq!(line.source, Some(0..text.len()));
        assert_eq!(line.line.clusters[0].bytes, 0..3);
        for c in &line.line.clusters {
            let left = line.x + c.start;
            let right = left + c.advance;
            for (x, byte, affinity, edge) in [
                (
                    if c.rtl { right - 1 } else { left },
                    c.bytes.start,
                    Affinity::After,
                    if c.rtl { right } else { left },
                ),
                (
                    if c.rtl { left } else { right - 1 },
                    c.bytes.end,
                    Affinity::Before,
                    if c.rtl { left } else { right },
                ),
            ] {
                let pos = hit(&snapshot, page, x, y)?.unwrap();
                assert_eq!(
                    (pos.target, pos.byte, pos.affinity, pos.x, pos.y),
                    (target, byte, affinity, edge, y)
                );
                assert_eq!(
                    locate(&snapshot, &output, target, byte, affinity)?,
                    Some(pos)
                );
                let anchor = snapshot.anchor_utf8(target, byte, affinity)?;
                assert_eq!(snapshot.resolve_utf8(&anchor)?, byte);
            }
        }
        let ligature = line
            .line
            .clusters
            .iter()
            .find(|c| c.bytes == (3..6))
            .unwrap();
        for byte in [4, 5] {
            let pos = locate(&snapshot, &output, target, byte, Affinity::After)?.unwrap();
            assert_eq!(
                pos.x,
                line.x + ligature.start + (ligature.advance * (byte - 3) as i64 + 1) / 3
            );
            assert_eq!(hit(&snapshot, page, pos.x, pos.y)?, Some(pos));
        }
        for byte in [1, 2, 7, 8, 11, text.len() + 1] {
            assert_eq!(
                locate(&snapshot, &output, target, byte, Affinity::After)?,
                None
            );
        }
        let before = locate(&snapshot, &output, target, 10, Affinity::Before)?.unwrap();
        let after = locate(&snapshot, &output, target, 10, Affinity::After)?.unwrap();
        assert!(before.x < after.x);
        assert_eq!(hit(&snapshot, page, line.x - 1, y)?, None);
        assert_eq!(hit(&snapshot, page, line.x + line.line.advance, y)?, None);
        assert_eq!(hit(&snapshot, page, line.x, y + line.line.thickness)?, None);
        Ok(())
    }

    #[test]
    fn page_edge_requires_the_correct_side_and_generated_lines_never_select_body_text() -> Result<()>
    {
        let mut model = Model::default();
        let id = model.insert(Object::Paragraph("A\nB".into()))?;
        let target = EditTarget::Object(id);
        let mut section = Section::default();
        section.header.odd = Some(vec![HeaderRun::Text("A".into())]);
        model.set_paragraph_properties(
            id,
            ParagraphProperties {
                section: Some(Box::new(section)),
                breaks: vec![(1, Break::Page)],
                ..ParagraphProperties::default()
            },
        )?;
        model.record_comment(
            Comment {
                target: CommentTarget::Text {
                    paragraph: id,
                    bytes: 0..1,
                },
                author: "A".into(),
                text: "B".into(),
                created_unix_ms: 0,
            },
            CommentThread::default(),
        )?;
        let edited = model.insert(Object::Paragraph("AXC".into()))?;
        let doc = Document::new(model)?;
        let snapshot = doc.track_text(doc.snapshot()?.version(), edited, 1..2, "B", "A", None)?;
        let output = pages(
            &snapshot,
            &PrintOptions {
                comments: true,
                print_revisions: true,
                ..PrintOptions::default()
            },
        )?;
        assert_eq!(output.len(), 2);
        assert_eq!(output[0].balloons.len(), 1);
        let before = locate(&snapshot, &output, target, 2, Affinity::Before)?.unwrap();
        let after = locate(&snapshot, &output, target, 2, Affinity::After)?.unwrap();
        assert_eq!((before.page, after.page), (1, 2));
        assert_eq!(
            locate(&snapshot, &output[..1], target, 2, Affinity::After)?,
            None
        );
        assert_eq!(hit(&snapshot, &output[1], after.x, after.y)?, Some(after));
        let mut deleted = false;
        let mut inserted = false;
        for page in &output {
            for line in &page.lines {
                let pos = hit(&snapshot, page, line.x, top(line))?;
                if line.source.is_none() {
                    assert_eq!(pos, None);
                    deleted |= line.revision.is_some();
                } else if line.revision.is_some() {
                    assert_eq!(pos.unwrap().target, EditTarget::Object(edited));
                    inserted = true;
                }
            }
        }
        assert!(inserted && deleted);
        Ok(())
    }

    #[test]
    fn empty_paragraph_and_filtered_box_recover_only_real_source_edges() -> Result<()> {
        let mut model = Model::default();
        let empty = model.insert(Object::Paragraph(String::new()))?;
        let id = model.insert(Object::Drawing(Drawing {
            left_emu: 1_000_000,
            top_emu: 2_000_000,
            width_emu: 2_000_000,
            height_emu: 600_000,
            shape: Shape::TextBox("A中XA".into()),
        }))?;
        model.set_text_format(
            id,
            1..5,
            Format {
                hidden: Some(true),
                ..Format::default()
            },
        )?;
        let snapshot = Document::new(model)?.snapshot()?;
        let output = pages(&snapshot, &PrintOptions::default())?;
        let page = &output[0];
        let insertion = locate(
            &snapshot,
            &output,
            EditTarget::Object(empty),
            0,
            Affinity::After,
        )?
        .unwrap();
        assert_eq!(
            hit(&snapshot, page, insertion.x, insertion.y)?,
            Some(insertion)
        );
        let line = page.lines.iter().find(|l| l.object == id).unwrap();
        assert_eq!(line.text.as_ref(), "AA");
        let target = EditTarget::Object(id);
        let x = line.x + line.line.clusters[1].start;
        for (point, byte, affinity) in [(x - 1, 1, Affinity::Before), (x, 5, Affinity::After)] {
            let position = hit(&snapshot, page, point, top(line))?.unwrap();
            assert_eq!(
                (position.target, position.byte, position.affinity),
                (target, byte, affinity)
            );
            assert_eq!(
                locate(&snapshot, &output, target, byte, affinity)?,
                Some(position)
            );
        }
        assert_eq!(
            locate(&snapshot, &output, target, 4, Affinity::After)?,
            None
        );
        assert_eq!(
            locate(&snapshot, &output, target, 1, Affinity::After)?,
            None
        );
        let full = pages(
            &snapshot,
            &PrintOptions {
                show_hidden: true,
                ..PrintOptions::default()
            },
        )?;
        let visible = locate(&snapshot, &full, target, 4, Affinity::After)?.unwrap();
        assert_eq!(
            hit(&snapshot, &full[0], visible.x, visible.y)?,
            Some(visible)
        );
        Ok(())
    }

    #[test]
    fn continued_cell_uses_its_own_bytes_and_skips_nested_cells_and_header_copies() -> Result<()> {
        let mut model = Model::default();
        let mut nested = Table::new(1, 1)?;
        let cell = |text: &str| Cell {
            text: text.into(),
            ..Cell::default()
        };
        nested.set(0, 0, cell("A"))?;
        let mut table = Table::new(2, 1)?;
        table.set(0, 0, cell("H"))?;
        table.set(1, 0, cell("A\nB\nC\nD\nE"))?;
        let mut layout = TableLayout {
            header_rows: 1,
            ..TableLayout::default()
        };
        layout.cells.insert(
            (1, 0),
            CellLayout {
                nested: vec![(1, nested)],
                ..CellLayout::default()
            },
        );
        table.set_document_layout(layout)?;
        let id = model.insert(Object::Table(table))?;
        let p = model.insert(Object::Paragraph("X".into()))?;
        model.set_paragraph_properties(
            p,
            ParagraphProperties {
                section: Some(Box::new(Section {
                    page: Page {
                        width: 3440,
                        height: 2421,
                        left: 720,
                        right: 720,
                        top: 720,
                        bottom: 720,
                        header: 240,
                        footer: 240,
                        ..Page::default()
                    },
                    ..Section::default()
                })),
                ..ParagraphProperties::default()
            },
        )?;
        let snapshot = Document::new(model)?.snapshot()?;
        let output = pages(&snapshot, &PrintOptions::default())?;
        let header = EditTarget::Cell(CellAddress {
            table: id,
            row: 0,
            column: 0,
        });
        assert_eq!(
            locate(&snapshot, &output[1..], header, 0, Affinity::After)?,
            None
        );
        let mut copies = 0;
        let mut inner = 0;
        let mut continued = false;
        for page in &output {
            for line in page.lines.iter().filter(|line| line.object == id) {
                let pos = hit(&snapshot, page, line.x, top(line))?;
                if line.repeated || !line.path.is_empty() {
                    assert_eq!(pos, None);
                    copies += usize::from(line.repeated);
                    inner += usize::from(!line.path.is_empty());
                } else {
                    let target = EditTarget::Cell(line.cell.unwrap());
                    let byte = line.line.bytes.start;
                    let pos = pos.unwrap();
                    assert_eq!((pos.target, pos.byte), (target, byte));
                    assert_eq!(
                        locate(&snapshot, &output, target, byte, Affinity::After)?,
                        Some(pos)
                    );
                    continued |= pos.page > 1 && byte > 0;
                }
            }
        }
        assert!(copies > 0 && continued);
        assert_eq!(inner, 1);
        Ok(())
    }

    #[test]
    fn page_equality_compares_equation_ink_across_independent_fonts() -> Result<()> {
        let equation = |digit: &str| {
            Object::Equation(Equation::Fraction {
                numerator: Box::new(Equation::Atom(digit.into())),
                denominator: Box::new(Equation::Atom("2".into())),
            })
        };
        let mut model = Model::default();
        let id = model.insert(equation("1"))?;
        let options = PrintOptions::default();
        let doc = Document::new(model)?;
        let first = doc.snapshot()?;
        let a = pages(&first, &options)?;
        let b = pages(&first, &options)?;
        assert_eq!(a, b);
        let changed = doc.edit(first.version(), |tx| tx.replace(id, equation("3")))?;
        let c = pages(&changed, &options)?;
        assert_eq!(a[0].equations[0].object, c[0].equations[0].object);
        assert_ne!(a[0].equations[0].layout, c[0].equations[0].layout);
        assert_ne!(a, c);
        Ok(())
    }
}
