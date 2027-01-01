use std::num::NonZeroU64;

use super::*;
use eoc_doc::{Pagination, PrintedLine};
use eoc_model::{Affinity, CharacterStyle, EditTarget, NamedStyle, Snapshot, StyleKind};
use eoc_text::{FontIssueKind, LineMetrics, PrinterFace, PrinterMetrics};

fn compare(
    cache: &mut Pagination,
    snapshot: &Snapshot,
    faces: &mut Fonts,
    opts: &PrintOptions,
    mut fresh: Fonts,
) -> Result<Vec<OutputPage>> {
    let cold = paginate(snapshot, &mut fresh, opts)?;
    let current = cache.finish(snapshot, faces, opts)?;
    assert_eq!(current.len(), cold.len());
    for (page, expected) in current.iter().zip(&cold) {
        assert_eq!(page, expected, "{}", expected.physical);
    }
    assert_eq!(cache.progress().total, Some(cold.len() as u32));
    Ok(cold)
}

fn body(pages: &[OutputPage], id: ObjectId, byte: usize) -> (u32, &PrintedLine) {
    pages
        .iter()
        .find_map(|page| {
            let line = page.lines.iter().find(|line| {
                line.object == id && line.source.as_ref().is_some_and(|r| r.start == byte)
            })?;
            Some((page.physical, line))
        })
        .unwrap()
}

#[test]
fn a_shared_character_ancestor_reaches_the_late_run_before_suffix_reuse() -> Result<()> {
    let mut model = word(&[])?;
    let root =
        model.insert_named_style(NamedStyle::new("A", StyleKind::Character), Style::default())?;
    let child = model.insert_named_style(
        NamedStyle::new("B", StyleKind::Character),
        Style {
            parent: Some(root),
            ..Style::default()
        },
    )?;
    let mut ids = vec![paragraph(&mut model, "ABC", section(3, 2400))?];
    for n in 1..30 {
        let text = if n == 15 { "" } else { "ABC" };
        let id = model.insert(Object::Paragraph(text.into()))?;
        ids.push(id);
        if n == 7 || n == 23 {
            model.set_paragraph_properties(
                id,
                ParagraphProperties {
                    characters: vec![CharacterStyle {
                        style: child,
                        bytes: 1..2,
                    }],
                    ..ParagraphProperties::default()
                },
            )?;
        }
    }
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let mut cache = Pagination::default();
    let mut faces = fonts();
    let opts = options();
    let original = compare(&mut cache, &initial, &mut faces, &opts, fonts())?;
    let anchor = initial.anchor_utf8(EditTarget::Object(ids[23]), 1, Affinity::After)?;
    let color = Style {
        format: Format {
            color_rgb: Some([1, 2, 3]),
            ..Format::default()
        },
        ..Style::default()
    };
    let tinted = doc.edit(initial.version(), |tx| tx.update_style(root, color.clone()))?;
    let output = compare(&mut cache, &tinted, &mut faces, &opts, fonts())?;
    let progress = cache.progress();
    assert!(progress.reused_prefix > 0);
    for n in [7, 23] {
        let (page, run) = body(&output, ids[n], 1);
        assert_eq!(run.source, Some(1..2));
        assert_eq!(run.color, [1, 2, 3]);
        assert!(
            progress.reused_prefix < page && progress.reused_suffix <= output.len() as u32 - page
        );
    }
    assert_eq!(original[4], output[4]);
    let first_stop = cache.locate(&tinted, &anchor)?.unwrap();
    let (_, run) = body(&output, ids[23], 1);
    assert_eq!(first_stop.x, run.x);
    assert_eq!(
        cache.hit(&tinted, first_stop.page, first_stop.x, first_stop.y)?,
        Some(first_stop)
    );

    let larger = doc.edit(tinted.version(), |tx| {
        let mut style = color;
        style.format.font_size_hundredths_pt = NonZeroU32::new(1800);
        tx.update_style(root, style)?;
        let mut props = tx.model().paragraph_properties(ids[15])?.clone();
        props.mark.font_size_hundredths_pt = NonZeroU32::new(2400);
        tx.set_paragraph_properties(ids[15], props)
    })?;
    let resized = compare(&mut cache, &larger, &mut faces, &opts, fonts())?;
    let (_, blank) = body(&resized, ids[15], 0);
    assert!(blank.line.bytes.is_empty() && blank.line.thickness > ROW);
    let (late_page, late) = body(&resized, ids[23], 1);
    assert_eq!(late.line.clusters[0].size_emu, 18 * eoc_model::EMU_PER_PT);
    assert!(late_page > first_stop.page);
    assert_eq!(cache.locate(&larger, &anchor)?.unwrap().page, late_page);
    let undone = doc.undo(larger.version())?;
    assert_eq!(
        compare(&mut cache, &undone, &mut faces, &opts, fonts())?,
        output
    );
    assert_eq!(cache.locate(&undone, &anchor)?, Some(first_stop));
    let redone = doc.redo(undone.version())?;
    assert_eq!(
        compare(&mut cache, &redone, &mut faces, &opts, fonts())?,
        resized
    );
    Ok(())
}

#[test]
fn distant_numbered_paragraphs_depend_on_the_same_instance_until_a_restart() -> Result<()> {
    let mut model = word(&[])?;
    let mut ids = vec![paragraph(&mut model, "A", section(4, 2900))?];
    for n in 1..32 {
        let id = model.insert(Object::Paragraph("A".into()))?;
        ids.push(id);
        if [6, 10, 19, 24, 28].contains(&n) {
            let mut number = numbering();
            if n == 10 {
                number.instance = "2".into();
            } else if n == 24 {
                number.restart = Some(4);
            }
            properties(
                &mut model,
                id,
                ParagraphFlow {
                    numbering: Some(number),
                    ..ParagraphFlow::default()
                },
            )?;
        }
    }
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let mut cache = Pagination::default();
    let mut faces = fonts();
    let opts = options();
    let original = compare(&mut cache, &initial, &mut faces, &opts, fonts())?;
    assert_eq!(printed(&original, ids[6]), "9\tA");
    assert_eq!(printed(&original, ids[19]), "10\tA");
    let edit = doc.edit(initial.version(), |tx| {
        let mut p = tx.model().paragraph_properties(ids[6])?.clone();
        p.flow.numbering.as_mut().unwrap().restart = Some(1);
        tx.set_paragraph_properties(ids[6], p)
    })?;
    let result = compare(&mut cache, &edit, &mut faces, &opts, fonts())?;
    for (index, label) in [
        (6, "1\tA"),
        (10, "9\tA"),
        (19, "2\tA"),
        (24, "4\tA"),
        (28, "5\tA"),
    ] {
        assert_eq!(printed(&result, ids[index]), label);
    }
    let (page, text) = body(&result, ids[19], 0);
    assert!(cache.progress().reused_suffix <= result.len() as u32 - page);
    let number = result[page as usize - 1]
        .lines
        .iter()
        .find(|item| item.object == ids[19] && item.source.is_none())
        .unwrap();
    let y = text.baseline - text.line.ascent;
    assert_eq!(cache.hit(&edit, page, number.x, y)?, None);
    assert_eq!(text.x, MARGIN + 1200 * EMU_PER_TWIP);
    let found = cache.hit(&edit, page, text.x, y)?.unwrap();
    assert_eq!((found.target, found.byte), (EditTarget::Object(ids[19]), 0));
    let joined = doc.edit(edit.version(), |tx| {
        let mut p = tx.model().paragraph_properties(ids[24])?.clone();
        p.flow.numbering.as_mut().unwrap().restart = None;
        tx.set_paragraph_properties(ids[24], p)
    })?;
    let joined_pages = compare(&mut cache, &joined, &mut faces, &opts, fonts())?;
    assert_eq!(printed(&joined_pages, ids[24]), "3\tA");
    assert_eq!(printed(&joined_pages, ids[28]), "4\tA");
    let restored = doc.undo(joined.version())?;
    assert_eq!(
        compare(&mut cache, &restored, &mut faces, &opts, fonts())?,
        result
    );
    Ok(())
}

#[test]
fn inactive_first_page_footers_still_link_across_sections_until_an_explicit_unlink() -> Result<()> {
    let mut model = Model::default();
    let mut ids = Vec::new();
    for n in 0..8 {
        let mut paper = section(3, 2000);
        paper.different_first = n == 2 || n >= 5;
        if n == 2 {
            paper.footer.first = Some(vec![
                HeaderRun::Text("A".into()),
                HeaderRun::Field(Field::Page),
            ]);
            paper.number_start = Some(1);
        } else if n == 6 {
            paper.footer.first = Some(Vec::new());
            paper.number_start = Some(8);
        }
        ids.push(paragraph(&mut model, "X", paper)?);
    }
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let mut cache = Pagination::default();
    let mut faces = fonts();
    let opts = options();
    let original = compare(&mut cache, &initial, &mut faces, &opts, fonts())?;
    assert_eq!(original.len(), ids.len());
    assert_eq!(printed(&original, ids[5]), "XA4");
    let updated = doc.edit(initial.version(), |tx| {
        let mut props = tx.model().paragraph_properties(ids[2])?.clone();
        let s = props.section.as_mut().unwrap();
        s.footer.first = Some(vec![
            HeaderRun::Text("B".into()),
            HeaderRun::Field(Field::Page),
        ]);
        tx.set_paragraph_properties(ids[2], props)
    })?;
    let linked = compare(&mut cache, &updated, &mut faces, &opts, fonts())?;
    assert_eq!(printed(&linked, ids[2]), "XB1");
    assert_eq!(printed(&linked, ids[5]), "XB4");
    assert_eq!(original[3..5], linked[3..5]);
    assert!(cache.progress().reused_suffix <= 2);
    let renumbered = doc.edit(updated.version(), |tx| {
        let mut props = tx.model().paragraph_properties(ids[2])?.clone();
        props.section.as_mut().unwrap().number_start = Some(6);
        tx.set_paragraph_properties(ids[2], props)
    })?;
    let changed = compare(&mut cache, &renumbered, &mut faces, &opts, fonts())?;
    assert_eq!(printed(&changed, ids[5]), "XB9");
    assert_eq!(changed[5].displayed, "9");
    assert_eq!(changed[6].displayed, "8");
    assert_eq!(original[6..], changed[6..]);
    Ok(())
}

#[test]
fn changed_device_widths_and_baselines_are_observed_even_with_the_same_printer_version()
-> Result<()> {
    let mut model = word(&["usePrinterMetrics"])?;
    let first = paragraph(&mut model, "AA", section(5, 330))?;
    for _ in 0..8 {
        model.insert(Object::Paragraph("AA".into()))?;
    }
    let snap = Document::new(model)?.snapshot()?;
    let mut faces = fonts();
    let shaped = faces.layout(
        "A",
        &options().default_style,
        &[],
        &Paragraph::new(200 * EMU_PER_TWIP, ROW),
    )?;
    let cluster = &shaped.lines[0].clusters[0];
    let printer = |width, ascent| -> Result<PrintOptions> {
        let face = PrinterFace {
            font: cluster.font,
            axes: cluster.axes.to_vec(),
            size_emu: cluster.size_emu,
            x_size_emu: cluster.x_size_emu,
            line_delta: LineMetrics {
                ascent,
                ..LineMetrics::default()
            },
            advance_deltas: [(cluster.glyphs[0].id, width)].into(),
        };
        let mut opts = options();
        opts.printer = Some(PrinterMetrics::new(NonZeroU64::new(7).unwrap(), vec![face])?.into());
        Ok(opts)
    };
    let mut cache = Pagination::default();
    let ordinary = printer(0, 0)?;
    let reference = compare(&mut cache, &snap, &mut faces, &ordinary, fonts())?;
    assert_eq!(body(&reference, first, 0).1.source, Some(0..2));
    let corrected = printer(30 * EMU_PER_TWIP, 4000)?;
    assert_eq!(
        cache.complete(&snap, &faces, &corrected),
        Err(PaginationError::StaleLayout)
    );
    let output = compare(&mut cache, &snap, &mut faces, &corrected, fonts())?;
    let (_, run) = body(&output, first, 0);
    assert_eq!(run.source, Some(0..1));
    assert_eq!(run.line.metrics.ascent, ASCENT + 4000);
    assert_eq!(
        run.line.clusters[0].advance,
        cluster.advance + 30 * EMU_PER_TWIP
    );
    assert_eq!(run.baseline, MARGIN + ASCENT + 4000);
    assert!(output.len() > reference.len());
    assert_eq!(cache.progress().reused_prefix, 0);
    assert_eq!(
        compare(&mut cache, &snap, &mut faces, &ordinary, fonts())?,
        reference
    );
    Ok(())
}

#[test]
fn retargeting_a_fallback_alias_changes_the_late_ideograph_and_its_font_issue() -> Result<()> {
    let mut model = Model::default();
    paragraph(&mut model, "A", section(4, 1500))?;
    for _ in 0..11 {
        model.insert(Object::Paragraph("A".into()))?;
    }
    let late = model.insert(Object::Paragraph("漢".into()))?;
    let snapshot = Document::new(model)?.snapshot()?;
    let mut opts = options();
    opts.default_style.families.push("EOC-CJK".into());
    let family = |name: &str| -> Result<Fonts> {
        let mut faces = fonts();
        let hant = include_bytes!("../../../../tests/fixtures/fonts/Hant/font.ttf");
        faces.add_embedded(hant.as_slice().into())?;
        faces.alias("EOC-CJK", name)?;
        Ok(faces)
    };
    let mut cache = Pagination::default();
    let mut faces = family("EOC-Hans")?;
    let mut previous = None;
    for name in ["EOC-Hans", "EOC-Hant", "EOC-Hans"] {
        faces.alias("EOC-CJK", name)?;
        if previous.is_some() {
            assert_eq!(
                cache.complete(&snapshot, &faces, &opts),
                Err(PaginationError::StaleLayout)
            );
        }
        let output = compare(&mut cache, &snapshot, &mut faces, &opts, family(name)?)?;
        let (page, line) = body(&output, late, 0);
        assert!(page > 2);
        let actual = line.line.clusters[0].font;
        assert!(faces.info(actual)?.names.iter().any(|value| value == name));
        assert_ne!(previous, Some(actual));
        previous = Some(actual);
        assert_eq!(line.issues.len(), 1);
        let issue = &line.issues[0];
        assert_eq!(issue.kind, FontIssueKind::MissingGlyph);
        assert_eq!(issue.requested.as_deref(), Some("EOC-Latn"));
        assert_eq!(issue.used, actual);
        assert_eq!(issue.bytes, 0..3);
        assert_eq!(cache.progress().reused_prefix, 0);
        let stop = cache
            .hit(&snapshot, page, line.x, line.baseline - line.line.ascent)?
            .unwrap();
        assert_eq!((stop.target, stop.byte), (EditTarget::Object(late), 0));
    }
    Ok(())
}

#[test]
fn leading_newline_and_soft_hyphen_keep_separate_stops_across_a_partial_page_boundary() -> Result<()>
{
    let mut model = word(&["allowHyphenationAtTrackBottom"])?;
    paragraph(&mut model, "X", section(2, 410))?;
    model.insert(Object::Paragraph("Y".into()))?;
    let text = "\nAB\u{ad}CDEF\nAB\u{ad}CDEF";
    let id = model.insert(Object::Paragraph(text.into()))?;
    properties(
        &mut model,
        id,
        ParagraphFlow {
            widow_control: Some(false),
            ..ParagraphFlow::default()
        },
    )?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let target = EditTarget::Object(id);
    let leading = initial.anchor_utf8(target, 0, Affinity::After)?;
    let before = initial.anchor_utf8(target, 5, Affinity::Before)?;
    let after = initial.anchor_utf8(target, 5, Affinity::After)?;
    let mut cache = Pagination::default();
    let opts = options();
    let mut faces = fonts();
    let step = cache.through(&initial, &mut faces, &opts, 1)?;
    assert_eq!((step.confirmed, step.total), (2, None));
    let start = cache.locate(&initial, &leading)?.unwrap();
    assert_eq!(start.page, 2);
    assert_eq!(
        cache.hit(&initial, start.page, start.x, start.y)?,
        Some(start)
    );
    let end = cache.locate(&initial, &before)?.unwrap();
    assert_eq!(end.page, 2);
    assert_eq!(
        cache.locate(&initial, &after),
        Err(PaginationError::IncompleteLayout)
    );
    let edge = cache.page(&initial, end.page)?.lines[end.line].clone();
    assert!(edge.line.hyphenated);
    assert_eq!(edge.source, Some(1..5));
    let original = compare(&mut cache, &initial, &mut faces, &opts, fonts())?;
    assert_eq!(original[1].lines[end.line], edge);
    assert_eq!(printed(&original, id), text);
    let next = cache.locate(&initial, &after)?.unwrap();
    assert_eq!((next.page, next.byte), (3, end.byte));
    assert_eq!(cache.hit(&initial, next.page, next.x, next.y)?, Some(next));
    let changed = doc.edit(initial.version(), |tx| {
        tx.replace_utf8(target, &[(0..1, "")])
    })?;
    let revised = compare(&mut cache, &changed, &mut faces, &opts, fonts())?;
    assert_eq!(printed(&revised, id), &text[1..]);
    let left = cache.locate(&changed, &before)?.unwrap();
    let right = cache.locate(&changed, &after)?.unwrap();
    assert_eq!((left.byte, right.byte), (4, 4));
    assert_eq!((left.page, right.page), (2, 2));
    assert!(left.y < right.y);
    let reverted = doc.undo(changed.version())?;
    assert_eq!(
        compare(&mut cache, &reverted, &mut faces, &opts, fonts())?,
        original
    );
    assert_eq!(cache.locate(&reverted, &before)?, Some(end));
    assert_eq!(cache.locate(&reverted, &after)?, Some(next));
    Ok(())
}

#[test]
fn the_normal_size_reaches_grid_text_of_unrelated_styles_and_headers() -> Result<()> {
    let sized = |hundredths| Style {
        format: Format {
            font_size_hundredths_pt: NonZeroU32::new(hundredths),
            ..Format::default()
        },
        ..Style::default()
    };
    let mut model = word(&[])?;
    let normal =
        model.insert_named_style(NamedStyle::new("Normal", StyleKind::Paragraph), sized(1000))?;
    let own =
        model.insert_named_style(NamedStyle::new("Own", StyleKind::Paragraph), sized(1000))?;
    let mut paper = grid(GridKind::SnapToChars);
    paper.header.odd = Some(vec![HeaderRun::Text("AA".into())]);
    let mut ids = vec![paragraph(&mut model, "AA", paper)?];
    for _ in 0..40 {
        ids.push(model.insert(Object::Paragraph("AA".into()))?);
    }
    for &id in &ids {
        model.set_style(id, Some(own))?;
    }
    let doc = Document::new(model)?;
    let first = doc.snapshot()?;
    let mut cache = Pagination::default();
    let mut faces = fonts();
    let opts = options();
    let before = compare(&mut cache, &first, &mut faces, &opts, fonts())?;
    let wider = doc.edit(first.version(), |tx| tx.update_style(normal, sized(1100)))?;
    let after = compare(&mut cache, &wider, &mut faces, &opts, fonts())?;
    assert_eq!(before.len(), after.len());
    for (old, new) in before.iter().zip(&after) {
        assert_eq!(old.lines.len(), new.lines.len());
        for (a, b) in old.lines.iter().zip(&new.lines) {
            assert_ne!(a.line.advance, b.line.advance);
        }
    }
    Ok(())
}
