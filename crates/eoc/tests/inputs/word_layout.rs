use std::num::{NonZeroU32, NonZeroU64};
use std::sync::Arc;

use super::word_settings::fixture;
use super::*;
use eoc::doc::PrintOptions;
use eoc::export::{DocumentOutput, PageSelection, PaginationMetrics};
use eoc::text::{FontIssueKind, Fonts, LineMetrics, PrinterFace, PrinterMetrics, TextStyle};
use eoc_model::{EditTarget, Format, TextFormat};

fn formats(s: &Snapshot, index: usize) -> Result<Vec<TextFormat>> {
    let model = s.model();
    Ok(model.layout_formats(EditTarget::Object(model.order()[index]))?)
}

fn theme_package(class: Conformance, lang: &str) -> Result<Vec<u8>> {
    let (rel, drawing) = match class {
        Strict => (
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
            "http://purl.oclc.org/ooxml/drawingml/main",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
            "http://schemas.openxmlformats.org/drawingml/2006/main",
        ),
    };
    let body = r#"<d:p><d:r><d:t>Aé初</d:t></d:r><d:r><d:rPr><d:rtl/></d:rPr><d:t>B</d:t></d:r></d:p>
    <d:p><d:r><d:rPr><d:rFonts d:hint="eastAsia"/><d:lang d:eastAsia="zh-Hant"/></d:rPr><d:t>é</d:t></d:r>
    <d:r><d:rPr><d:rFonts d:ascii="EOC-Latn"/></d:rPr><d:t>A</d:t></d:r></d:p>"#;
    let styles = r#"<d:docDefaults><d:rPrDefault><d:rPr><d:rFonts d:asciiTheme="majorAscii" d:ascii="A" d:hAnsiTheme="minorHAnsi" d:eastAsiaTheme="minorEastAsia" d:cstheme="majorBidi"/></d:rPr></d:rPrDefault></d:docDefaults>"#;
    let input = fixture(
        class,
        body,
        &format!(r#"<d:defaultTabStop d:val="720"/>{lang}"#),
        styles,
    )?;
    let rels = "entry/_rels/body.xml.rels";
    let relationships=part(&input,rels)?.replace("</k:Relationships>",&format!(r#"<k:Relationship Id="r3" Type="{rel}/theme" Target="../theme.xml"/></k:Relationships>"#));
    let types=part(&input,"[Content_Types].xml")?.replace("</Types>",r#"<Override PartName="/theme.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/></Types>"#);
    let theme=theme(drawing).replacen(r#"<latin typeface=""/>"#,r#"<latin typeface="M"/>"#,1)
       .replace(r#"<latin typeface=""/>"#,r#"<latin typeface="N"/>"#)
       .replace(r#"<ea typeface=""/><cs typeface=""/>"#,r#"<ea typeface="E"/><cs typeface="C"/><font script="Hans" typeface="EOC-Hans"/><font script="Hant" typeface="EOC-Hant"/><font script="Arab" typeface="R"/>"#);
    with_parts(
        &input,
        &[
            (rels, relationships.as_bytes()),
            ("[Content_Types].xml", types.as_bytes()),
            ("theme.xml", theme.as_bytes()),
        ],
    )
}

fn check_slots(snapshot: &Snapshot, major: &str, east: &str, bidi: &str) -> Result<()> {
    for (index, expected) in [
        (
            0,
            vec![(0..1, major), (1..3, "N"), (3..6, east), (6..7, bidi)],
        ),
        (1, vec![(0..2, east), (2..3, "EOC-Latn")]),
    ] {
        let actual = formats(snapshot, index)?;
        assert_eq!(actual.len(), expected.len(), "{actual:?}");
        for (run, (range, font)) in actual.iter().zip(expected) {
            assert_eq!(run.bytes, range);
            assert_eq!(run.format.font_family.as_deref(), Some(font));
        }
    }
    Ok(())
}

#[test]
fn theme_languages_map_script_faces_and_live_latin_edits_keep_bindings() -> Result<()> {
    for class in [Strict, Transitional] {
        for (language, east, bidi) in [
            ("", "E", "C"),
            (
                r#"<d:themeFontLang d:eastAsia="zh-Hant" d:bidi="ar-SA"/>"#,
                "EOC-Hant",
                "R",
            ),
            (
                r#"<d:themeFontLang d:eastAsia="zh-CN" d:bidi="ar"/>"#,
                "EOC-Hans",
                "R",
            ),
        ] {
            let bytes = theme_package(class, language)?;
            let (package, doc) = Package::open(&bytes)?;
            let original = doc.snapshot()?;
            check_slots(&original, "M", east, bidi)?;
            let mut theme = original.model().theme().unwrap().clone();
            theme.major = "T".into();
            let edited = doc.edit(original.version(), |tx| tx.set_theme(theme))?;
            check_slots(&edited, "T", east, bidi)?;
            check_slots(&original, "M", east, bidi)?;
            let output = package.encode(&edited)?;
            for path in ["entry/body.xml", "x/1.xml", "x/2.xml"] {
                assert_eq!(part(&output, path)?, part(&bytes, path)?);
            }
            let (_, doc) = Package::open(&output)?;
            check_slots(&doc.snapshot()?, "T", east, bidi)?;
        }
    }
    Ok(())
}

#[test]
fn word_defaults_toggle_across_levels_and_direct_off_wins() -> Result<()> {
    let styles = r#"<d:docDefaults><d:rPrDefault><d:rPr><d:i/><d:sz d:val="11pt"/><d:kern d:val="10pt"/></d:rPr></d:rPrDefault></d:docDefaults>
        <d:style d:type="paragraph" d:styleId="P"><d:name d:val="P"/><d:rPr><d:b/><d:i d:val="0"/></d:rPr></d:style>
        <d:style d:type="character" d:styleId="C"><d:name d:val="C"/><d:rPr><d:b/><d:i d:val="0"/><d:w d:val="110%"/></d:rPr></d:style>"#;
    let body = r#"<d:p><d:pPr><d:pStyle d:val="P"/></d:pPr><d:r><d:t>A</d:t></d:r>
    <d:r><d:rPr><d:rStyle d:val="C"/></d:rPr><d:t>B</d:t></d:r>
    <d:r><d:rPr><d:rStyle d:val="C"/><d:b/><d:i d:val="false"/><d:spacing d:val="1pt"/><d:position d:val="-1pt"/><d:kern d:val="0"/></d:rPr><d:t>C</d:t></d:r></d:p>"#;
    for class in [Strict, Transitional] {
        let source = fixture(class, body, "", styles)?;
        let (package, doc) = Package::open(&source)?;
        let original = doc.snapshot()?;
        let expected = formats(&original, 0)?;
        assert_eq!(expected.len(), 3);
        for (i, (bold, italic, width, kern)) in [
            (true, false, None, 20),
            (false, true, Some(110), 20),
            (true, false, Some(110), 0),
        ]
        .into_iter()
        .enumerate()
        {
            let f = &expected[i].format;
            assert_eq!(
                (f.bold, f.italic, f.width_percent, f.kern),
                (Some(bold), Some(italic), width, Some(kern))
            );
            assert_eq!(f.font_size_hundredths_pt, NonZeroU32::new(1100));
        }
        assert_eq!(expected[2].format.spacing, Some(20));
        assert_eq!(expected[2].format.position, Some(-2));
        let out = package.encode(&original)?;
        assert_eq!(part(&source, "x/2.xml")?, part(&out, "x/2.xml")?);
        let (_, copy) = Package::open(&out)?;
        assert_eq!(formats(&copy.snapshot()?, 0)?, expected);
    }
    Ok(())
}

#[test]
fn paragraph_mark_format_changes_leave_the_unmanaged_word_children_intact() -> Result<()> {
    for class in [Strict, Transitional] {
        let body = r#"<d:p><d:pPr><d:rPr><d:i/><d:sz d:val="24"/><x:q x:id="1"/></d:rPr><x:meta/></d:pPr></d:p>"#;
        let guarded = fixture(class, body, "", "")?;
        let (package, doc) = Package::open(&guarded)?;
        let original = doc.snapshot()?;
        let id = original.model().order()[0];
        let mut blocked = original.model().paragraph_properties(id)?.clone();
        blocked.mark.bold = Some(true);
        assert!(matches!(
            doc.edit(original.version(), |tx| tx
                .set_paragraph_properties(id, blocked)),
            Err(ModelError::Restricted {
                reason: eoc_model::DiagnosticKind::UnsupportedObject,
                ..
            })
        ));
        assert_eq!(doc.snapshot()?.version(), original.version());
        assert_eq!(
            part(&package.encode(&original)?, "entry/body.xml")?,
            part(&guarded, "entry/body.xml")?
        );

        let editable = body
            .replace(r#"<x:q x:id="1"/>"#, r#"<d:lang d:val="en-US"/>"#)
            .replace("<x:meta/>", "<d:textAlignment d:val=\"auto\"/>");
        let source = fixture(class, &editable, "", "")?;
        let (package, doc) = Package::open(&source)?;
        let original = doc.snapshot()?;
        let id = original.model().order()[0];
        let mut props = original.model().paragraph_properties(id)?.clone();
        assert_eq!(props.mark.italic, Some(true));
        assert_eq!(props.mark.font_size_hundredths_pt, NonZeroU32::new(1200));
        assert_eq!(props.mark.language.as_deref(), Some("en-US"));
        let mark = Format {
            language: props.mark.language.clone(),
            italic: Some(false),
            font_size_hundredths_pt: NonZeroU32::new(1600),
            spacing: Some(-2),
            width_percent: Some(130),
            kern: Some(12),
            position: Some(-2),
            snap_to_grid: Some(false),
            ..Format::default()
        };
        props.mark = mark.clone();
        let edited = doc.edit(original.version(), |tx| {
            tx.set_paragraph_properties(id, props)
        })?;
        let output = package.encode(&edited)?;
        let xml = part(&output, "entry/body.xml")?;
        assert!(
            xml.contains(r#"<d:lang d:val="en-US"/>"#)
                && xml.contains(r#"<d:textAlignment d:val="auto"/>"#),
            "{xml}"
        );
        let (_, copy) = Package::open(&output)?;
        let next = copy.snapshot()?;
        assert_eq!(
            next.model()
                .paragraph_properties(next.model().order()[0])?
                .mark,
            mark
        );
        assert_eq!(
            doc.undo(edited.version())?
                .model()
                .paragraph_properties(id)?
                .mark,
            original.model().paragraph_properties(id)?.mark
        );
    }
    Ok(())
}

#[test]
fn malformed_measurements_never_publish_a_default_run() -> Result<()> {
    for prop in [
        r#"<d:position d:val="N"/>"#,
        r#"<d:sz d:val="0"/>"#,
        r#"<d:sz d:val="A"/>"#,
        r#"<d:sz d:val="12"/><d:sz d:val="14"/>"#,
        r#"<d:kern d:val="-1"/>"#,
        r#"<d:w d:val="601%"/>"#,
        r#"<d:w d:val="0"/>"#,
    ] {
        let body = format!("<d:p><d:r><d:rPr>{prop}</d:rPr><d:t>A</d:t></d:r></d:p>");
        let input = fixture(Strict, &body, "", "")?;
        assert!(
            matches!(Package::open(&input), Err(Error::InvalidPackage)),
            "{prop}"
        );
    }
    Ok(())
}

#[test]
fn printer_information_stays_with_the_pagination_and_marks_only_substituted_pages() -> Result<()> {
    let body = r#"<d:p><d:r><d:t>AAA</d:t></d:r></d:p><d:p><d:pPr><d:pageBreakBefore/></d:pPr>
    <d:r><d:rPr><d:rFonts d:ascii="EOCMissingFontFixture"/></d:rPr><d:t>AB</d:t></d:r></d:p>"#;
    for class in [Strict, Transitional] {
        let read = |switch: &str| -> Result<Snapshot> {
            let settings = format!("<d:compat>{switch}</d:compat>");
            let bytes = fixture(class, body, &settings, "")?;
            Package::open(&bytes)?.1.snapshot().map_err(Into::into)
        };
        let on = read("<d:usePrinterMetrics/>")?;
        let off = read(r#"<d:usePrinterMetrics d:val="false"/>"#)?;
        let mut fonts = Fonts::default();
        let ids = fonts
            .add_embedded(
                include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf")
                    .as_slice()
                    .into(),
            )
            .unwrap();
        let mut opts = PrintOptions {
            default_style: TextStyle {
                families: vec!["EOC-Latn".into()],
                ..TextStyle::default()
            },
            ..PrintOptions::default()
        };
        let original = DocumentOutput::new(&on, &mut fonts, &opts).unwrap();
        assert_eq!(original.metrics(), &PaginationMetrics::MissingPrinter);
        assert_eq!(original.preview().len(), 2);
        let first = original.preview()[0].lines[0].line.clone();
        let baseline = original.preview()[0].lines[0].baseline;
        let a = &first.clusters[0];
        let second = &original.preview()[1].lines[0];
        assert!(
            second
                .issues
                .iter()
                .any(|s| s.kind == FontIssueKind::MissingFont
                    && s.bytes == (0..2)
                    && s.used == ids[0])
        );
        let version = NonZeroU64::new(17).unwrap();
        let face = PrinterFace {
            font: a.font,
            axes: a.axes.to_vec(),
            size_emu: a.size_emu,
            x_size_emu: a.x_size_emu,
            line_delta: LineMetrics {
                ascent: 250,
                descent: 0,
                line_gap: 0,
            },
            advance_deltas: [(a.glyphs[0].id, 1250)].into(),
        };
        opts.printer = Some(Arc::new(PrinterMetrics::new(version, vec![face]).unwrap()));
        let after = DocumentOutput::new(&on, &mut fonts, &opts).unwrap();
        assert_eq!(
            after.metrics(),
            &PaginationMetrics::Printer {
                version,
                substituted: vec![2]
            }
        );
        let pages = after.preview();
        assert_eq!(pages[0].lines[0].line.advance, first.advance + 3750);
        assert_eq!(pages[0].lines[0].baseline, baseline + 250);
        let selected = after.select(&PageSelection::default()).unwrap();
        assert!(std::ptr::eq(selected.pages()[0], &pages[0]));
        assert!(selected.pdf(&mut || false).unwrap().starts_with(b"%PDF-"));
        let disabled = DocumentOutput::new(&off, &mut fonts, &opts).unwrap();
        assert_eq!(disabled.metrics(), &PaginationMetrics::Document);
        assert_eq!(disabled.preview()[0].lines[0].line, first);
        let again = DocumentOutput::new(
            &on,
            &mut fonts,
            &PrintOptions {
                printer: None,
                ..opts
            },
        )
        .unwrap();
        assert_eq!(again.preview()[0].lines[0].line, first);
    }
    Ok(())
}
