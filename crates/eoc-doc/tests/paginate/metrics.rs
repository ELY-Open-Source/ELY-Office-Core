use super::*;

#[test]
fn fallback_runs_report_actual_fonts_and_use_their_metrics_across_color_fragments() -> Result<()> {
    let mut fonts = Fonts::default();
    let latin = fonts.add_embedded(LATN.into())?[0];
    let hans = fonts.add_embedded(HANS.into())?[0];
    let mut model = word(&[])?;
    let id = paragraph(&mut model, "A中日B", section(3, 2000))?;
    model.set_text_format(
        id,
        0..1,
        Format {
            font_family: Some("X".into()),
            ..Format::default()
        },
    )?;
    for (start, color) in [(1, [1, 2, 3]), (4, [3, 2, 1])] {
        model.set_text_format(
            id,
            start..start + 3,
            Format {
                font_size_hundredths_pt: NonZeroU32::new(1800),
                color_rgb: Some(color),
                ..Format::default()
            },
        )?;
    }
    let opts = options();
    let result = paginate(&Document::new(model)?.snapshot()?, &mut fonts, &opts)?;
    let mut metrics = fonts
        .style_metrics_for_printer(&opts.default_style, None, true)?
        .0;
    let style = TextStyle {
        families: vec![fonts.info(hans)?.names[0].clone()],
        size_emu: 18 * eoc_model::EMU_PER_PT,
        ..TextStyle::default()
    };
    metrics.include(fonts.style_metrics_for_printer(&style, None, true)?.0);
    let lines = &result[0].lines;
    assert_eq!(lines.len(), 4);
    for line in lines {
        assert_eq!(line.line.metrics, metrics);
        assert_eq!(
            line.baseline,
            MARGIN + metrics.ascent + metrics.line_gap / 2
        );
        assert_eq!(
            line.line.thickness,
            metrics.ascent + metrics.descent + metrics.line_gap
        );
    }
    for (i, bytes, used, request, kind) in [
        (0, 0..1, latin, "X", eoc_text::FontIssueKind::MissingFont),
        (
            1,
            1..4,
            hans,
            "EOC-Latn",
            eoc_text::FontIssueKind::MissingGlyph,
        ),
        (
            2,
            4..7,
            hans,
            "EOC-Latn",
            eoc_text::FontIssueKind::MissingGlyph,
        ),
    ] {
        let line = &lines[i];
        assert_eq!(line.line.clusters[0].font, used);
        assert_eq!(line.issues.len(), 1);
        assert_eq!(line.issues[0].used, used);
        assert_eq!(line.issues[0].bytes, bytes);
        assert_eq!(line.issues[0].kind, kind);
        assert_eq!(line.issues[0].requested.as_deref(), Some(request));
    }
    assert!(lines[3].issues.is_empty());
    mapping(&result, id, "A中日B");
    Ok(())
}

#[test]
fn visible_notdef_retains_the_page_font_and_distinct_source_and_display_bytes() -> Result<()> {
    let mut model = Model::default();
    paragraph(&mut model, "A", section(1, 2000))?;
    let id = model.insert(Object::Paragraph("\u{10ffff}".into()))?;
    let doc = Document::new(model)?;
    let snapshot = doc.track_text(doc.snapshot()?.version(), id, 0..0, "XY", "A", None)?;
    let mut opts = options();
    opts.review = ReviewView::Original;
    let mut fonts = Fonts::default();
    let actual = fonts.add_embedded(LATN.into())?[0];
    let result = paginate(&snapshot, &mut fonts, &opts)?;
    assert_eq!(result.len(), 2);
    assert!(result[0].lines[0].issues.is_empty());
    let line = &result[1].lines[0];
    assert_eq!(line.object, id);
    assert_eq!(line.source, Some(2..6));
    assert_eq!(&*line.text, "\u{10ffff}");
    assert_eq!(line.issues.len(), 1);
    assert_eq!(line.issues[0].kind, eoc_text::FontIssueKind::MissingGlyph);
    assert_eq!(line.issues[0].used, actual);
    assert_eq!(line.issues[0].bytes, 0..4);
    let glyph = &line.line.clusters[0];
    assert_eq!(glyph.font, actual);
    assert_eq!(glyph.glyphs[0].id, 0);
    assert!(glyph.advance > 0);
    Ok(())
}

#[test]
fn a_large_run_changes_only_its_line_and_the_final_mark_measures_the_empty_paragraph() -> Result<()>
{
    let mut model = word(&[])?;
    let id = paragraph(&mut model, "A\nB\nC", section(9, 2500))?;
    let large = Format {
        font_size_hundredths_pt: NonZeroU32::new(2400),
        ..Format::default()
    };
    model.set_text_format(id, 2..3, large.clone())?;
    let blank = model.insert(Object::Paragraph(String::new()))?;
    model.set_paragraph_properties(
        blank,
        ParagraphProperties {
            mark: large,
            ..ParagraphProperties::default()
        },
    )?;
    let output = pages(model)?;
    let lines = &output[0].lines;
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0].line.thickness, ROW);
    assert_eq!(lines[1].line.thickness, 325_831 + 89_306);
    assert_eq!(lines[2].line.thickness, ROW);
    assert_eq!(lines[3].line.thickness, lines[1].line.thickness);
    assert_eq!(lines[3].source, Some(0..0));
    assert_eq!(
        lines[3].baseline - lines[3].line.ascent,
        MARGIN + 2 * ROW + lines[1].line.thickness
    );
    assert_eq!(
        lines[0].line.ending(&lines[0].text),
        eoc_text::LineEnding::Hard
    );
    assert_eq!(
        lines[2].line.ending(&lines[2].text),
        eoc_text::LineEnding::Paragraph
    );
    Ok(())
}

#[test]
fn auto_minimum_and_exact_spacing_use_distinct_heights_and_only_exact_clips() -> Result<()> {
    let mut model = word(&[])?;
    let first = paragraph(&mut model, "A", section(8, 2000))?;
    let second = model.insert(Object::Paragraph("B".into()))?;
    let third = model.insert(Object::Paragraph("C".into()))?;
    let fourth = model.insert(Object::Paragraph("D".into()))?;
    for (id, spacing) in [
        (first, LineSpacing::Auto(360)),
        (second, LineSpacing::AtLeast(180)),
        (third, LineSpacing::Exact(180)),
        (fourth, LineSpacing::AtLeast(500)),
    ] {
        properties(
            &mut model,
            id,
            ParagraphFlow {
                line: Some(spacing),
                ..ParagraphFlow::default()
            },
        )?;
    }
    let output = pages(model)?;
    let lines = &output[0].lines;
    assert_eq!(lines.len(), 4);
    let mut y = MARGIN;
    for (line, height) in lines.iter().zip([
        (ROW * 3 + 1) / 2,
        ROW,
        180 * EMU_PER_TWIP,
        500 * EMU_PER_TWIP,
    ]) {
        assert_eq!(line.line.thickness, height);
        assert_eq!(line.clip, line.object == third);
        assert_eq!(line.baseline, y + line.line.ascent);
        y += height;
    }
    Ok(())
}

#[test]
fn section_line_pitch_restarts_and_run_and_paragraph_grid_switches_are_independent() -> Result<()> {
    let mut model = word(&[])?;
    let first = paragraph(&mut model, "A\nA", grid(GridKind::LinesAndChars))?;
    model.set_text_format(
        first,
        2..3,
        Format {
            snap_to_grid: Some(false),
            ..Format::default()
        },
    )?;
    let second = model.insert(Object::Paragraph("A".into()))?;
    properties(
        &mut model,
        second,
        ParagraphFlow {
            snap_to_grid: Some(false),
            ..ParagraphFlow::default()
        },
    )?;
    let third = model.insert(Object::Paragraph("A".into()))?;
    properties(
        &mut model,
        third,
        ParagraphFlow {
            line: Some(LineSpacing::Exact(450)),
            ..ParagraphFlow::default()
        },
    )?;
    let next = paragraph(&mut model, "A", section(2, 1600))?;
    let output = pages(model)?;
    assert_eq!(output.len(), 2);
    let lines = &output[0].lines;
    assert_eq!(lines[0].line.thickness, 400 * EMU_PER_TWIP);
    assert_eq!(lines[1].baseline - lines[0].baseline, 400 * EMU_PER_TWIP);
    assert_eq!(lines[2].line.thickness, ROW);
    assert_eq!(lines[3].line.thickness, 450 * EMU_PER_TWIP);
    assert_eq!(
        lines[0].line.advance - lines[1].line.advance,
        2 * eoc_model::EMU_PER_PT
    );
    assert_eq!(lines[2].line.advance, lines[0].line.advance);
    let plain = &output[1].lines[0];
    assert_eq!(plain.object, next);
    assert_eq!(plain.line.advance, lines[1].line.advance);
    assert_eq!(plain.baseline, MARGIN + ASCENT);
    Ok(())
}

#[test]
fn character_grid_centers_western_text_and_accounts_for_each_east_asian_cell() -> Result<()> {
    let mut model = word(&[])?;
    let id = paragraph(&mut model, "中AB中", grid(GridKind::SnapToChars))?;
    properties(
        &mut model,
        id,
        ParagraphFlow {
            auto_space_de: Some(false),
            auto_space_dn: Some(false),
            ..ParagraphFlow::default()
        },
    )?;
    let output = pages(model)?;
    let printed = &output[0].lines[0];
    let pitch = 14 * eoc_model::EMU_PER_PT;
    let clusters = &printed.line.clusters;
    assert_eq!(printed.line.advance, 4 * pitch);
    assert_eq!(clusters[0].advance, pitch);
    assert_eq!(clusters[3].start, 3 * pitch);
    assert_eq!(clusters[3].advance, pitch);
    assert!(clusters[1].glyphs[0].x_offset > 0);
    assert!(printed.issues.iter().any(|issue| issue.bytes == (0..3)));
    assert!(printed.issues.iter().any(|issue| issue.bytes == (5..8)));
    mapping(&output, id, "中AB中");
    Ok(())
}

#[test]
fn the_table_grid_compatibility_option_changes_only_cell_line_pitch() -> Result<()> {
    for enabled in [false, true] {
        let mut model = if enabled {
            word(&["adjustLineHeightInTable"])?
        } else {
            word(&[])?
        };
        let mut table = Table::new(1, 1)?;
        table.set(
            0,
            0,
            Cell {
                text: "A".into(),
                ..Cell::default()
            },
        )?;
        model.insert(Object::Table(table))?;
        paragraph(&mut model, "B", grid(GridKind::Lines))?;
        let output = pages(model)?;
        let lines = &output[0].lines;
        let h = if enabled { 400 * EMU_PER_TWIP } else { ROW };
        assert_eq!(lines[0].line.thickness, h);
        assert_eq!(lines[1].line.thickness, 400 * EMU_PER_TWIP);
        assert_eq!(lines[1].baseline - lines[1].line.ascent, MARGIN + h);
    }
    Ok(())
}

#[test]
fn repeated_page_layout_is_identical_after_zoom_monitor_and_tile_projection_changes() -> Result<()>
{
    let mut model = word(&[])?;
    let id = paragraph(&mut model, &"A B C D E F G H ".repeat(5), section(3, 1200))?;
    model.set_paragraph_format(
        id,
        ParagraphFormat {
            alignment: Some(Alignment::Justify),
            ..ParagraphFormat::default()
        },
    )?;
    let snapshot = Document::new(model)?.snapshot()?;
    let mut fonts = fonts();
    let opts = options();
    let expected = paginate(&snapshot, &mut fonts, &opts)?;
    assert!(expected.len() >= 3);
    assert_eq!(
        expected[0].lines[0].line.ending(&expected[0].lines[0].text),
        eoc_text::LineEnding::Soft
    );
    let point = eoc_render::Point {
        x: MARGIN as f64,
        y: expected[0].lines[0].baseline as f64,
    };
    let mut prior = None;
    for (zoom, system) in [(0.25, 1.0), (1.0, 1.25), (1.5, 1.5), (4.0, 2.0)] {
        let view = eoc_render::Viewport::new(4096, 2048, zoom, system).unwrap();
        let projected = view.project(point).unwrap().unwrap();
        assert_ne!(prior, Some(projected));
        prior = Some(projected);
        assert!(view.tile_area(0, 0).is_some());
        let hit = view.unproject(projected).unwrap();
        assert!((hit.x - point.x).abs() < 0.01);
        assert!((hit.y - point.y).abs() < 0.01);
        let actual = paginate(&snapshot, &mut fonts, &opts)?;
        assert_eq!(actual.len(), expected.len());
        for (p, q) in actual.iter().zip(&expected) {
            assert_eq!(
                (p.physical, p.width, p.height),
                (q.physical, q.width, q.height)
            );
            assert_eq!(p.lines.len(), q.lines.len());
            for (a, b) in p.lines.iter().zip(&q.lines) {
                assert_eq!(a.source, b.source);
                assert_eq!(a.line, b.line);
                assert_eq!((a.x, a.baseline), (b.x, b.baseline));
            }
        }
    }
    Ok(())
}

#[test]
fn printer_metrics_influence_line_breaks_only_when_enabled_in_the_document() -> Result<()> {
    use eoc_text::{LineMetrics, PrinterFace, PrinterMetrics};
    use std::num::NonZeroU64;
    let mut fonts = fonts();
    let mut opts = options();
    let reference = fonts.layout(
        "A",
        &opts.default_style,
        &[],
        &Paragraph::new(200 * EMU_PER_TWIP, ROW),
    )?;
    let cluster = &reference.lines[0].clusters[0];
    let correction = PrinterFace {
        font: cluster.font,
        axes: cluster.axes.to_vec(),
        size_emu: cluster.size_emu,
        x_size_emu: cluster.x_size_emu,
        line_delta: LineMetrics {
            ascent: 4_000,
            ..LineMetrics::default()
        },
        advance_deltas: [(cluster.glyphs[0].id, 30 * EMU_PER_TWIP)].into(),
    };
    let printer = PrinterMetrics::new(NonZeroU64::new(7).unwrap(), vec![correction])?;
    opts.printer = Some(printer.into());
    for enabled in [false, true] {
        let mut model = if enabled {
            word(&["usePrinterMetrics"])?
        } else {
            word(&[])?
        };
        let id = paragraph(&mut model, "AA", section(3, 330))?;
        let snapshot = Document::new(model)?.snapshot()?;
        let output = paginate(&snapshot, &mut fonts, &opts)?;
        let lines = &output[0].lines;
        assert_eq!(lines.len(), if enabled { 2 } else { 1 });
        assert_eq!(
            lines[0].line.metrics.ascent,
            ASCENT + if enabled { 4_000 } else { 0 }
        );
        assert_eq!(
            lines[0].line.clusters[0].advance,
            cluster.advance + if enabled { 30 * EMU_PER_TWIP } else { 0 }
        );
        assert_eq!(printed(&output, id), "AA");
        assert!(!lines[0].line.clusters[0].printer_fallback);
    }
    Ok(())
}

#[test]
fn printer_marker_metrics_can_shrink_lines_and_missing_sizes_follow_the_empty_paragraph_to_its_page()
-> Result<()> {
    use eoc_text::{LineMetrics, PrinterFace, PrinterMetrics};
    use std::num::NonZeroU64;
    let mut fonts = fonts();
    let mut opts = options();
    let reference = fonts.layout(
        "A",
        &opts.default_style,
        &[],
        &Paragraph::new(200 * EMU_PER_TWIP, ROW),
    )?;
    let cluster = &reference.lines[0].clusters[0];
    let face = PrinterFace {
        font: cluster.font,
        axes: cluster.axes.to_vec(),
        size_emu: cluster.size_emu,
        x_size_emu: cluster.x_size_emu,
        line_delta: LineMetrics {
            ascent: -4_000,
            ..LineMetrics::default()
        },
        advance_deltas: [(cluster.glyphs[0].id, 0)].into(),
    };
    opts.printer = Some(PrinterMetrics::new(NonZeroU64::new(9).unwrap(), vec![face])?.into());
    let mut model = word(&["usePrinterMetrics"])?;
    paragraph(&mut model, "A", section(2, 1000))?;
    let blank = model.insert(Object::Paragraph(String::new()))?;
    let large = model.insert(Object::Paragraph(String::new()))?;
    model.set_paragraph_properties(
        large,
        ParagraphProperties {
            mark: Format {
                font_size_hundredths_pt: NonZeroU32::new(2400),
                font_family: Some("X".into()),
                ..Format::default()
            },
            ..ParagraphProperties::default()
        },
    )?;
    let result = paginate(&Document::new(model)?.snapshot()?, &mut fonts, &opts)?;
    assert_eq!(result.len(), 2);
    assert!(result[0].marker_printer_fallbacks.is_empty());
    assert_eq!(result[0].lines.len(), 2);
    assert_eq!(result[0].lines[1].object, blank);
    for line in &result[0].lines {
        assert_eq!(line.line.ascent, ASCENT - 4_000);
        assert_eq!(line.line.thickness, ROW - 4_000);
    }
    assert_eq!(result[1].marker_printer_fallbacks, [(large, cluster.font)]);
    assert_eq!(result[1].lines[0].object, large);
    assert_eq!(result[1].lines[0].line.thickness, 325_831 + 89_306);
    let marker = &result[1].lines[0];
    assert_eq!(marker.source, Some(0..0));
    assert_eq!(marker.issues.len(), 1);
    assert_eq!(marker.issues[0].kind, eoc_text::FontIssueKind::MissingFont);
    assert_eq!(marker.issues[0].requested.as_deref(), Some("X"));
    assert_eq!(marker.issues[0].used, cluster.font);
    assert_eq!(marker.issues[0].bytes, 0..0);
    Ok(())
}
