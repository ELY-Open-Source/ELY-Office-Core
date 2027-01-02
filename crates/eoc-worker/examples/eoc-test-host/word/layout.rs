use super::*;
use eoc::doc::{OutputPage, PrintOptions};
use eoc::export::{DocumentOutput, PageSelection, PaginationMetrics};
use eoc::model::{
    EMU_PER_PT, EMU_PER_TWIP, Format, Ligatures, Model, Page, ParagraphProperties, Section,
    WordSettings,
};
use eoc::render::{DeviceRect, Draw, Overlay, Point, Rect, Viewport};
use eoc::text::{
    Feature, Fonts, LayoutError, LineMetrics, Paragraph, PrinterFace, PrinterMetrics, TextStyle,
};
use eoc::{EditTarget, Layout};
use std::num::NonZeroU64;

const FONT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/fonts/Latn/font.ttf"
));
const STAGE: &str = "word_layout";

fn fail(error: impl std::fmt::Debug) -> Failure {
    Failure {
        stage: STAGE,
        code: format!("{error:?}"),
    }
}

fn document(
    paragraphs: [&str; 3],
    [width, height]: [u16; 2],
    mode: u32,
    printer: bool,
) -> Result<(Session<'static>, Snapshot), Failure> {
    let mut model = Model::default();
    model.set_word_settings(WordSettings {
        compatibility_mode: Some(mode),
        // Without enableOpenTypeFeatures only mode 15 forms the ligatures that a text asks for.
        compatibility: [("usePrinterMetrics".into(), printer)].into(),
        ..WordSettings::default()
    })?;
    let page = Page {
        width: 1440 + u32::from(width),
        height: 1440 + u32::from(height),
        top: 720,
        bottom: 720,
        left: 720,
        right: 720,
        header: 240,
        footer: 240,
        ..Page::default()
    };
    for (i, value) in paragraphs.into_iter().enumerate() {
        let id = model.insert(Object::Paragraph(value.into()))?;
        let ligatures = Ligatures {
            standard: true,
            ..Ligatures::default()
        };
        let format = Format {
            ligatures: Some(ligatures),
            ..Format::default()
        };
        model.set_text_format(id, 0..value.len(), format)?;
        if i == 0 {
            model.set_paragraph_properties(
                id,
                ParagraphProperties {
                    section: Some(Box::new(Section {
                        page,
                        ..Section::default()
                    })),
                    ..ParagraphProperties::default()
                },
            )?;
        }
    }
    let mut session = Session::default();
    let owner = session.add_document(model, None)?;
    let snapshot = session.document(owner)?.snapshot()?;
    Ok((session, snapshot))
}

struct Proof {
    metrics: PaginationMetrics,
    pages: Vec<OutputPage>,
    pdf: Vec<u8>,
}

fn pdf_positions(bytes: &[u8], pages: &[OutputPage]) -> bool {
    let bytes = crate::plain::plain(bytes);
    let Some(body) = bytes.splitn(3, |&b| b == b'\n').nth(2) else {
        return false;
    };
    let Ok(source) = std::str::from_utf8(body) else {
        return false;
    };
    let mut glyphs = source.lines().filter(|s| s.ends_with(" Tj"));
    for page in pages {
        for line in &page.lines {
            let down = crate::places::baseline(
                line.baseline,
                line.line.ascent,
                line.line.thickness,
                page.height,
            );
            let clusters = line.line.clusters.iter();
            let starts = crate::places::starts(
                page.width,
                clusters.map(|c| {
                    let look = (c.font, c.x_size_emu, c.size_emu);
                    let drawn = c.glyphs.iter().map(|glyph| glyph.x_advance).sum();
                    let place = [line.x + c.start, c.advance, c.x_size_emu, drawn];
                    (place, &line.text[c.bytes.clone()], look, c.rtl)
                }),
            );
            for start in starts {
                let Some(command) = glyphs.next() else {
                    return false;
                };
                let mut fields = command.split_ascii_whitespace().skip(4);
                for expected in [start, page.height - down] {
                    let Some(value) = fields.next().and_then(|v| v.parse::<f64>().ok()) else {
                        return false;
                    };
                    if !value.is_finite()
                        || (value * EMU_PER_PT as f64 - expected as f64).abs() > 0.01
                    {
                        return false;
                    }
                }
                if fields.next() != Some("Tm") {
                    return false;
                }
            }
        }
    }
    glyphs.next().is_none() && source.matches("/Type /Page ").count() == pages.len()
}

fn print(snapshot: &Snapshot, fonts: &mut Fonts, options: &PrintOptions) -> Result<Proof, Failure> {
    let output = DocumentOutput::new(snapshot, fonts, options).map_err(fail)?;
    let pages = output.preview();
    let job = output.select(&PageSelection::default()).map_err(fail)?;
    check(
        job.snapshot().version() == snapshot.version()
            && output.statistics()?.pages == Some(pages.len() as u32)
            && job.pages().len() == pages.len()
            && job
                .pages()
                .iter()
                .zip(pages)
                .enumerate()
                .all(|(index, (selected, page))| {
                    std::ptr::eq(*selected, page)
                        && page.physical as usize == index + 1
                        && page.lines.len() == 1
                        && !page.lines[0].line.clusters.is_empty()
                        && page.lines[0].issues.is_empty()
                }),
        STAGE,
        "preview",
    )?;
    let pdf = job.pdf(&mut || false).map_err(fail)?;
    check(
        pdf.starts_with(b"%PDF-") && pdf_positions(&pdf, pages),
        STAGE,
        "pdf_positions",
    )?;
    Ok(Proof {
        metrics: output.metrics().clone(),
        pages: pages.to_vec(),
        pdf,
    })
}

fn corrections(original: &Proof, extra: i64) -> Result<(PrinterFace, PrinterFace), Failure> {
    let first = &original.pages.first().ok_or_else(invalid)?.lines[0].line;
    let [a, b] = first.clusters.as_slice() else {
        return Err(invalid());
    };
    let [glyph] = a.glyphs.as_slice() else {
        return Err(invalid());
    };
    check(a.glyphs == b.glyphs, STAGE, "repeat")?;
    let partial = PrinterFace {
        font: a.font,
        axes: a.axes.to_vec(),
        size_emu: a.size_emu,
        x_size_emu: a.x_size_emu,
        line_delta: LineMetrics::default(),
        advance_deltas: [(glyph.id, extra)].into(),
    };
    let mut full = partial.clone();
    for page in &original.pages[1..] {
        for cluster in &page.lines[0].line.clusters {
            for ink in &cluster.glyphs {
                full.advance_deltas.entry(ink.id).or_insert(0);
            }
        }
    }
    Ok((partial, full))
}

fn tiled_selection(
    session: &Session<'_>,
    view: &mut eoc::View,
    fonts: &mut Fonts,
    options: &PrintOptions,
    pages: &[OutputPage],
    width: i64,
    [zoom, system, seam]: [u32; 3],
) -> Result<usize, Failure> {
    let screen = DeviceRect {
        x: 0,
        y: 0,
        width: 192,
        height: 160,
    };
    if zoom == 0 || system == 0 || seam == 0 || seam >= screen.width {
        return Err(invalid());
    }
    let viewport = Viewport::new(
        screen.width,
        screen.height,
        f64::from(zoom) / 100.,
        f64::from(system) / 100.,
    )?;
    let first = &pages[0].lines[0];
    let origin = Point::from_emu(first.x, first.baseline - first.line.ascent)?;
    let bounds = Rect {
        left: origin.x,
        top: origin.y,
        right: origin.x + first.line.advance as f64,
        bottom: origin.y + first.line.thickness as f64,
    };
    let draw = Draw::Overlay {
        id: first.object,
        role: Overlay::Selection,
        bounds,
        rgba: [31, 120, 203, 255],
    };
    let frame = session.frame(view, viewport, &[draw])?;
    let mut paragraph = Paragraph::new(width, first.line.thickness);
    paragraph.printer = options.printer.clone();
    let target = EditTarget::Object(first.object);
    let shaped = session.typeset(
        &frame,
        target,
        fonts,
        &options.default_style,
        &paragraph,
        origin,
    )?;
    check(
        shaped.bounds(session, view, &frame)?.first() == Some(&(target, bounds))
            && shaped.layout().lines.len() == 2
            && shaped.layout().lines.iter().zip(pages).all(|(a, page)| {
                let b = &page.lines[0].line;
                a.bytes == b.bytes && a.clusters == b.clusters && a.advance == b.advance
            }),
        STAGE,
        "viewport",
    )?;
    let budget = screen.width as usize * screen.height as usize * 4;
    let whole = frame.paint(screen, budget)?;
    let mut differences = 0;
    for (x, width) in [(0, seam), (seam, screen.width - seam)] {
        let tile = frame.paint(DeviceRect { x, width, ..screen }, budget)?;
        session.check_frame(view, tile.key())?;
        check(
            tile.pixels().as_chunks::<4>().0.iter().any(|p| p[3] != 0),
            STAGE,
            "seam",
        )?;
        let start = x as usize * 4;
        for (row, part) in whole
            .pixels()
            .chunks_exact(whole.stride())
            .zip(tile.pixels().chunks_exact(tile.stride()))
        {
            differences += row[start..start + part.len()]
                .iter()
                .zip(part)
                .filter(|(x, y)| x != y)
                .count();
        }
    }
    Ok(differences)
}

pub(crate) fn run(case: &Case) -> Outcome {
    if case.failure
        != json!({"input":"duplicate_face","reject":"InvalidMetric","keep":"snapshot_and_history"})
    {
        return Err(invalid());
    }
    let [a, b, ligature] = case.before["paragraphs"]
        .as_array()
        .ok_or_else(invalid)?
        .as_slice()
    else {
        return Err(invalid());
    };
    let paragraphs = [text(a)?, text(b)?, text(ligature)?];
    let family = text(&case.before["font"])?;
    let size: [u16; 2] =
        serde_json::from_value(case.before["body_twips"].clone()).map_err(|_| invalid())?;
    let modes: [u32; 2] =
        serde_json::from_value(case.input["modes"].clone()).map_err(|_| invalid())?;
    let views: [[u32; 3]; 2] =
        serde_json::from_value(case.input["views"].clone()).map_err(|_| invalid())?;
    let versions: [NonZeroU64; 2] =
        serde_json::from_value(case.input["versions"].clone()).map_err(|_| invalid())?;
    let counts: [usize; 2] =
        serde_json::from_value(case.observe["clusters"].clone()).map_err(|_| invalid())?;
    let delta = i64::from(number(&case.input["advance_twips"])?) * EMU_PER_TWIP;
    if size.contains(&0)
        || modes[0] == modes[1]
        || versions[0] == versions[1]
        || views[0][0] == views[1][0]
        || views[0][1] == views[1][1]
        || views[0][2] == views[1][2]
    {
        return Err(invalid());
    }
    let mut fonts = Fonts::default();
    let face = fonts.add_embedded(FONT.into())?[0];
    check(
        fonts.info(face)?.names.iter().any(|s| s == family),
        STAGE,
        "font",
    )?;
    let options = PrintOptions {
        default_style: TextStyle {
            families: vec![family.into()],
            features: vec![Feature {
                tag: *b"kern",
                value: 0,
            }],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    };
    let mut differences = 0;
    for (mode, count) in modes.into_iter().zip(counts) {
        let (session, snapshot) = document(paragraphs, size, mode, true)?;
        let id = snapshot.version().document;
        let doc = session.document(id)?;
        let saved = doc.saved_revision()?;
        let original = print(&snapshot, &mut fonts, &options)?;
        check(
            original.metrics == PaginationMetrics::MissingPrinter
                && case.observe["missing"] == "MissingPrinter",
            STAGE,
            "missing",
        )?;
        check(
            original.pages.len() == paragraphs.len()
                && case.observe["document_pages"] == original.pages.len(),
            STAGE,
            "document_pages",
        )?;
        let last = &original.pages[2].lines[0].line;
        check(
            snapshot.model().word_settings().mode() == mode
                && last.clusters.len() == count
                && last.clusters.iter().all(|c| c.font == face),
            STAGE,
            "clusters",
        )?;
        let (partial, full) = corrections(&original, delta)?;
        let printer = |version, face| -> Result<PrintOptions, Failure> {
            Ok(PrintOptions {
                printer: Some(PrinterMetrics::new(version, vec![face])?.into()),
                ..options.clone()
            })
        };
        let incomplete = print(&snapshot, &mut fonts, &printer(versions[0], partial)?)?;
        let complete = printer(versions[1], full.clone())?;
        let output = print(&snapshot, &mut fonts, &complete)?;
        check(
            output.pages.len() == 4
                && case.observe["printer_pages"] == output.pages.len()
                && incomplete.pages.len() == output.pages.len(),
            STAGE,
            "printer_pages",
        )?;
        check(
            matches!(&incomplete.metrics, PaginationMetrics::Printer { version, substituted }
            if *version == versions[0] && !substituted.is_empty() && json!(substituted) == case.observe["substituted"])
                && output.metrics
                    == PaginationMetrics::Printer {
                        version: versions[1],
                        substituted: Vec::new(),
                    },
            STAGE,
            "substituted",
        )?;
        let natural = &original.pages[0].lines[0].line.clusters[0];
        for (i, page) in output.pages.iter().enumerate() {
            let line = &page.lines[0];
            if i < 2 {
                check(
                    line.object == original.pages[0].lines[0].object
                        && line.source == Some(i..i + 1)
                        && line.line.advance == natural.advance + delta,
                    STAGE,
                    "advance",
                )?;
            }
            check(
                incomplete.pages[i].lines[0]
                    .line
                    .clusters
                    .iter()
                    .all(|c| c.printer_fallback == (i >= 2))
                    && line.line.clusters.iter().all(|c| !c.printer_fallback),
                STAGE,
                "substituted",
            )?;
        }
        let (_, disabled) = document(paragraphs, size, mode, false)?;
        let uncorrected = print(&disabled, &mut fonts, &complete)?;
        check(
            uncorrected.metrics == PaginationMetrics::Document
                && uncorrected.pdf == original.pdf
                && output.pdf != original.pdf
                && output.pdf == incomplete.pdf,
            STAGE,
            "document_metrics",
        )?;
        let page = &output.pages[0];
        let layout = Layout {
            content_width_emu: NonZeroU64::new(page.width as u64).ok_or_else(invalid)?,
            content_height_emu: NonZeroU64::new(page.height as u64).ok_or_else(invalid)?,
        };
        let mut view = session.attach_view(id, layout)?;
        for view_input in views {
            differences += tiled_selection(
                &session,
                &mut view,
                &mut fonts,
                &complete,
                &output.pages,
                i64::from(size[0]) * EMU_PER_TWIP,
                view_input,
            )?;
            let bound = session.bind_view(&view)?;
            let after = print(bound.snapshot(), &mut fonts, &complete)?;
            check(
                after.metrics == output.metrics
                    && after.pages.len() == output.pages.len()
                    && after.pages.iter().zip(&output.pages).all(|(p, q)| {
                        let (a, b) = (&p.lines[0], &q.lines[0]);
                        p.physical == q.physical
                            && p.width == q.width
                            && p.height == q.height
                            && a.object == b.object
                            && a.source == b.source
                            && a.line == b.line
                            && a.x == b.x
                            && a.baseline == b.baseline
                    }),
                STAGE,
                "pagination",
            )?;
            check(
                after.pdf == output.pdf && case.observe["pdf_same"] == true,
                STAGE,
                "pdf_same",
            )?;
        }
        check(
            matches!(
                PrinterMetrics::new(versions[1], vec![full.clone(), full]),
                Err(LayoutError::InvalidMetric)
            ),
            STAGE,
            "duplicate_face",
        )?;
        let current = doc.snapshot()?;
        check(
            current.version() == snapshot.version()
                && current.content_id() == snapshot.content_id()
                && doc.saved_revision()? == saved
                && !doc.is_modified()?
                && !doc.can_undo(current.version())?
                && !doc.can_redo(current.version())?,
            STAGE,
            "snapshot_and_history",
        )?;
    }
    check(
        case.observe["mismatched_bytes"] == differences,
        STAGE,
        "mismatched_bytes",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIVE, catalog};

    #[test]
    fn replay_observes_the_declared_version_modes_geometry_and_tile_boundary() -> Outcome {
        let mut cases = catalog(ACTIVE, &[]).ok_or_else(invalid)?;
        let case = cases
            .iter_mut()
            .find(|c| c.id == "sdk.word_layout")
            .ok_or_else(invalid)?;
        run(case)?;
        let baseline = case.input.clone();
        case.input["versions"] = json!([17, 18]);
        run(case)?;
        case.input["versions"] = json!([17, 17]);
        assert_eq!(run(case).unwrap_err().stage, "manifest");
        case.input = baseline.clone();
        case.input["advance_twips"] = json!(1);
        assert_eq!(run(case).unwrap_err().code, "printer_pages");
        case.input = baseline.clone();
        case.input["modes"] = json!([15, 12]);
        assert_eq!(run(case).unwrap_err().code, "clusters");
        case.observe["clusters"] = json!([1, 3]);
        run(case)?;
        case.input["views"][0][2] = json!(1);
        assert_eq!(run(case).unwrap_err().code, "seam");
        Ok(())
    }
}
