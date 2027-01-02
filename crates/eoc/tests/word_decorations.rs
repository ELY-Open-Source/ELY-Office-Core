//! Borders, shading and frames of paragraphs in DOCX files.
use std::io::{Cursor, Read, Write};

use eoc::doc::{PrintOptions, paginate};
use eoc::export::screen::{self, Window};
use eoc::model::{
    AnchorAlign, BorderPages, DiagnosticKind, DropCap, FrameHeight, FrameWrap, HorizontalOrigin,
    LineNumbers, LineRestart, PageBorders, ParagraphBorder, ParagraphBorders, ParagraphFlow,
    RuleStyle, Section, ShadePattern, Shading, Snapshot, TextFrame, VerticalOrigin,
};
use eoc::text::Fonts;
use eoc::{FileError, FileFormat, OdfVersion, SaveTarget, Session};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

type Result<T> = std::result::Result<T, FileError>;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const MAIN: &str = "word/document.xml";

/// The prefix differs from the usual one, so that written markup cannot rely on it.
fn docx(body: &str) -> Vec<u8> {
    let types = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let main = format!(r#"<d:document xmlns:d="{W}"><d:body>{body}</d:body></d:document>"#);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in [
        ("[Content_Types].xml", types),
        ("_rels/.rels", rels),
        (MAIN, &main),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn main_part(bytes: &[u8]) -> String {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    let mut part = archive.by_name(MAIN).unwrap();
    part.read_to_string(&mut text).unwrap();
    text
}

fn flow(snapshot: &Snapshot, index: usize) -> &ParagraphFlow {
    let model = snapshot.model();
    let id = model.order()[index];
    &model.paragraph_properties(id).unwrap().flow
}

const TOP: &str =
    r#"<d:top d:val="double" d:sz="12" d:space="4" d:color="FF0000" d:themeColor="accent2"/>"#;
const SHADE: &str = r#"<d:shd d:val="pct12" d:color="112233" d:fill="FFFF00"/>"#;
const FRAME: &str = r#"<d:framePr d:dropCap="drop" d:lines="3" d:w="1in" d:hSpace="180" d:wrap="around" d:vAnchor="text" d:hAnchor="margin" d:xAlign="right" d:y="20"/>"#;

fn sample() -> Vec<u8> {
    let borders = format!(
        r#"<d:pBdr>{TOP}<d:left d:val="nil"/><d:bottom d:val="wave" d:sz="6" d:space="1" d:color="auto"/></d:pBdr>"#
    );
    docx(&format!(
        r#"<d:p><d:pPr>{FRAME}{borders}{SHADE}<d:spacing d:before="20"/></d:pPr><d:r><d:t>A</d:t></d:r></d:p><d:p><d:r><d:t>B</d:t></d:r></d:p>"#
    ))
}

fn edit(bytes: &[u8], index: usize, change: impl FnOnce(&mut ParagraphFlow)) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    let document = session.document(id)?;
    let before = document.snapshot()?;
    let paragraph = before.model().order()[index];
    let mut properties = before.model().paragraph_properties(paragraph)?.clone();
    change(&mut properties.flow);
    let wanted = properties.flow.clone();
    let after = document.edit(before.version(), |tx| {
        tx.set_paragraph_properties(paragraph, properties)
    })?;
    let saved = session.encode(&after, SaveTarget::NewFile)?;
    let mut reader = Session::default();
    let id = reader.open_bytes(&saved)?;
    assert_eq!(*flow(&reader.document(id)?.snapshot()?, index), wanted);
    Ok(saved)
}

#[test]
fn borders_shading_and_frames_are_read() -> Result<()> {
    let mut session = Session::default();
    let id = session.open_bytes(&sample())?;
    let snapshot = session.document(id)?.snapshot()?;
    let flow = flow(&snapshot, 0);
    let borders = flow.borders.as_deref().unwrap();
    assert_eq!(
        borders.top,
        Some(ParagraphBorder {
            style: RuleStyle::Double,
            width_eighth_pt: 12,
            space_pt: 4,
            color: Some([255, 0, 0]),
            shadow: false,
        })
    );
    assert_eq!(borders.left, Some(ParagraphBorder::default()));
    assert_eq!(borders.bottom.unwrap().color, None);
    assert_eq!(
        (borders.right, borders.between, borders.bar),
        (None, None, None)
    );
    assert_eq!(
        flow.shading,
        Some(Shading {
            pattern: ShadePattern::Percent(125),
            color: Some([0x11, 0x22, 0x33]),
            fill: Some([255, 255, 0]),
        })
    );
    assert_eq!(
        flow.frame.as_deref(),
        Some(&TextFrame {
            drop_cap: DropCap::Text,
            lines: 3,
            width: Some(1440),
            height: FrameHeight::Content,
            horizontal_space: 180,
            vertical_space: 0,
            wrap: FrameWrap::Around,
            horizontal: HorizontalOrigin::Margin,
            vertical: VerticalOrigin::Paragraph,
            x: 0,
            y: 20,
            align_x: Some(AnchorAlign::End),
            align_y: None,
            locked: false,
        })
    );
    Ok(())
}

/// Most files of Word state such a ground. It hides the one of the style and paints nothing.
#[test]
fn an_automatic_ground_is_none_and_not_black() -> Result<()> {
    for shade in [
        r#"<d:shd d:val="clear" d:color="auto" d:fill="auto"/>"#,
        r#"<d:shd d:val="clear"/>"#,
        r#"<d:shd d:val="clear" d:themeFill="accent2"/>"#,
    ] {
        let body = format!("<d:p><d:pPr>{shade}</d:pPr><d:r><d:t>A</d:t></d:r></d:p>");
        let mut session = Session::default();
        let id = session.open_bytes(&docx(&body))?;
        let snapshot = session.document(id)?.snapshot()?;
        let read = flow(&snapshot, 0).shading.unwrap();
        assert_eq!(read, Shading::default(), "{shade}");
        assert!(!read.shows());
    }
    Ok(())
}

#[test]
fn one_changed_side_leaves_the_markup_of_the_others() -> Result<()> {
    let bytes = sample();
    let same = edit(&bytes, 0, |flow| flow.before = Some(40))?;
    let source = main_part(&bytes);
    assert_eq!(
        main_part(&same),
        source.replace(r#"d:before="20""#, r#"d:before="40""#)
    );

    let saved = edit(&bytes, 0, |flow| {
        let mut borders = **flow.borders.as_ref().unwrap();
        borders.left = Some(ParagraphBorder {
            style: RuleStyle::Dotted,
            width_eighth_pt: 8,
            space_pt: 2,
            color: Some([1, 2, 3]),
            shadow: true,
        });
        flow.borders = Some(borders.into());
    })?;
    let text = main_part(&saved);
    assert!(
        text.contains(TOP) && text.contains(SHADE) && text.contains(FRAME),
        "{text}"
    );

    let bare = edit(&bytes, 0, |flow| {
        flow.borders = None;
        flow.shading = None;
        flow.frame = None;
    })?;
    let text = main_part(&bare);
    for name in ["pBdr", "shd", "framePr"] {
        assert!(!text.contains(name), "{text}");
    }
    Ok(())
}

#[test]
fn a_plain_paragraph_takes_the_look_of_another_one() -> Result<()> {
    let bytes = sample();
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let look = flow(&session.document(id)?.snapshot()?, 0).clone();
    let saved = edit(&bytes, 1, |flow| {
        flow.borders = look.borders;
        flow.shading = look.shading;
        flow.frame = look.frame;
    })?;
    let text = main_part(&saved);
    let second = &text[text.rfind("framePr").unwrap()..];
    // The order of the schema, or Word calls the file damaged.
    assert!(second.find("pBdr") < second.find("shd"), "{text}");
    Ok(())
}

#[test]
fn a_conversion_to_odt_lists_the_paragraph_that_loses_its_look() -> Result<()> {
    let mut session = Session::default();
    let id = session.open_bytes(&sample())?;
    let snapshot = session.document(id)?.snapshot()?;
    let first = snapshot.model().order()[0];
    let plan = session.plan_conversion(&snapshot, FileFormat::Odt(OdfVersion::V1_4))?;
    let lost = eoc::ConversionSubject::Diagnostic(eoc::model::Location::Object(first));
    assert!(plan.differences().iter().any(|d| d.subject == lost));
    plan.encode_confirmed()?;
    Ok(())
}

/// Three ways to leave a color automatic, for the ground and for a border.
const AUTOMATIC: [(&str, &str); 3] = [
    (
        r#"<d:shd d:val="clear" d:color="auto" d:fill="auto"/>"#,
        r#"<d:top d:val="single" d:sz="8" d:space="1" d:color="auto"/>"#,
    ),
    (
        r#"<d:shd d:val="clear"/>"#,
        r#"<d:top d:val="single" d:sz="8" d:space="1"/>"#,
    ),
    (
        r#"<d:shd d:val="clear" d:themeFill="accent2"/>"#,
        r#"<d:top d:val="single" d:sz="8" d:space="1" d:themeColor="accent2"/>"#,
    ),
];

#[test]
fn automatic_colors_stay_automatic_after_saving() -> Result<()> {
    for (shade, top) in AUTOMATIC {
        let bytes = docx(&format!(
            "<d:p><d:pPr><d:pBdr>{top}</d:pBdr>{shade}</d:pPr><d:r><d:t>A</d:t></d:r></d:p>"
        ));
        let saved = edit(&bytes, 0, |flow| {
            assert_eq!(flow.borders.as_ref().unwrap().top.unwrap().color, None);
            flow.before = Some(40);
        })?;
        let text = main_part(&saved);
        assert!(text.contains(shade) && text.contains(top), "{text}");
        // A new side is written beside the old one, which keeps its markup.
        let saved = edit(&bytes, 0, |flow| {
            let mut borders = **flow.borders.as_ref().unwrap();
            borders.bottom = borders.top;
            flow.borders = Some(borders.into());
        })?;
        let text = main_part(&saved);
        assert!(text.contains(shade) && text.contains(top), "{text}");
        assert!(!text.contains("000000"), "{text}");
    }
    Ok(())
}

#[test]
fn an_automatic_ground_is_not_painted() -> Result<()> {
    let yellow = r#"<d:shd d:val="clear" d:color="auto" d:fill="FFFF00"/>"#;
    let grounds = AUTOMATIC.map(|(shade, _)| (shade, [255; 3]));
    for (shade, expected) in grounds.into_iter().chain([(yellow, [255, 255, 0])]) {
        let body = format!("<d:p><d:pPr>{shade}</d:pPr><d:r><d:t>A</d:t></d:r></d:p>");
        let mut session = Session::default();
        let id = session.open_bytes(&docx(&body))?;
        let snapshot = session.document(id)?.snapshot()?;
        let mut fonts = Fonts::default();
        let font = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
        fonts.add_embedded(font.as_slice().into()).unwrap();
        let mut options = PrintOptions::default();
        options.default_style.families = vec!["EOC-Latn".into()];
        let pages = paginate(&snapshot, &mut fonts, &options).unwrap();
        let scale = 96. / 914_400.;
        let window = Window {
            origin: [0, 0],
            width: 800,
            height: 300,
            scale,
        };
        let page = screen::page(&snapshot, &fonts, &pages[0], &window, [255; 4], &mut || {
            false
        });
        let image = page.unwrap();
        // In the line, to the right of its only letter.
        let line = &pages[0].lines[0];
        let x = ((line.x + line.line.advance) as f64 * scale) as usize + 20;
        let y = (line.baseline as f64 * scale) as usize - 3;
        let at = (y * 800 + x) * 4;
        assert_eq!(image.rgba[at..at + 3], expected, "{shade}");
    }
    Ok(())
}

const PAGE_TOP: &str =
    r#"<d:top d:val="double" d:sz="4" d:space="24" d:color="auto" d:themeColor="accent2"/>"#;

fn section_sample(borders: &str) -> Vec<u8> {
    docx(&format!(
        r#"<d:p><d:pPr><d:suppressLineNumbers/></d:pPr><d:r><d:t>A</d:t></d:r></d:p><d:p><d:r><d:t>B</d:t></d:r></d:p><d:sectPr><d:pgSz d:w="12240" d:h="15840"/>{borders}<d:lnNumType d:countBy="5" d:start="2" d:distance="240" d:restart="continuous"/><d:cols d:space="720"/></d:sectPr>"#
    ))
}

fn paper(snapshot: &Snapshot) -> Section {
    let model = snapshot.model();
    let first = model.paragraph_properties(model.order()[0]).unwrap();
    first.section.as_deref().unwrap().clone()
}

fn edit_section(bytes: &[u8], change: impl FnOnce(&mut Section)) -> Result<String> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    let document = session.document(id)?;
    let before = document.snapshot()?;
    let first = before.model().order()[0];
    let mut properties = before.model().paragraph_properties(first)?.clone();
    change(properties.section.as_mut().unwrap());
    let wanted = properties.section.clone().unwrap();
    let after = document.edit(before.version(), |tx| {
        tx.set_paragraph_properties(first, properties)
    })?;
    let saved = session.encode(&after, SaveTarget::NewFile)?;
    let mut reader = Session::default();
    let id = reader.open_bytes(&saved)?;
    assert_eq!(paper(&reader.document(id)?.snapshot()?), *wanted);
    Ok(main_part(&saved))
}

#[test]
fn page_borders_and_line_numbers_are_read_and_written() -> Result<()> {
    let left = r#"<d:left d:val="single" d:sz="12" d:space="4" d:color="FF0000" d:shadow="1"/>"#;
    let borders = format!(
        r#"<d:pgBorders d:zOrder="back" d:display="notFirstPage" d:offsetFrom="page">{PAGE_TOP}{left}</d:pgBorders>"#
    );
    let bytes = section_sample(&borders);
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let snapshot = session.document(id)?.snapshot()?;
    let section = paper(&snapshot);
    let found = section.borders.unwrap();
    assert_eq!(
        (
            found.from_text,
            found.pages,
            found.behind_text,
            found.mirrored
        ),
        (false, BorderPages::NotFirst, true, false)
    );
    assert_eq!(found.lines.top.unwrap().style, RuleStyle::Double);
    assert_eq!(
        found.lines.left,
        Some(ParagraphBorder {
            style: RuleStyle::Single,
            width_eighth_pt: 12,
            space_pt: 4,
            color: Some([255, 0, 0]),
            shadow: true,
        })
    );
    assert_eq!((found.lines.bottom, found.lines.right), (None, None));
    assert_eq!(
        section.line_numbers,
        Some(LineNumbers {
            every: 5,
            start: 2,
            distance: Some(240),
            restart: LineRestart::Never,
        })
    );
    assert_eq!(flow(&snapshot, 0).suppress_line_numbers, Some(true));
    let unknown = |snapshot: &Snapshot| {
        let all = snapshot.model().diagnostics();
        all.filter(|issue| issue.kind == DiagnosticKind::UnknownLayoutOption)
            .count()
    };
    assert_eq!(unknown(&snapshot), 0);

    // Another setting of the section leaves the markup as it is.
    let text = edit_section(&bytes, |section| section.page.top = 1000)?;
    assert!(text.contains(&borders), "{text}");
    // One changed side leaves the others with their theme colors.
    let text = edit_section(&bytes, |section| {
        let borders = section.borders.as_mut().unwrap();
        borders.lines.right = borders.lines.left;
        borders.pages = BorderPages::First;
    })?;
    assert!(text.contains(PAGE_TOP) && text.contains(left), "{text}");
    let text = edit_section(&bytes, |section| {
        section.line_numbers.as_mut().unwrap().every = 1;
    })?;
    assert!(text.contains(r#"d:countBy="1" d:start="2""#), "{text}");
    let text = edit_section(&bytes, |section| {
        section.borders = None;
        section.line_numbers = None;
    })?;
    assert!(!text.contains("pgBorders") && !text.contains("lnNumType"));
    let text = edit_section(&section_sample(""), |section| {
        section.borders = Some(PageBorders {
            lines: found.lines,
            from_text: true,
            mirrored: true,
            ..PageBorders::default()
        });
    })?;
    // The order of the schema, or Word calls the file damaged.
    assert!(text.find("pgSz") < text.find("pgBorders"), "{text}");
    assert!(text.find("pgBorders") < text.find("lnNumType"), "{text}");
    Ok(())
}

#[test]
fn a_border_of_pictures_is_named_and_the_other_sides_stay() -> Result<()> {
    let bytes = section_sample(&format!(
        r#"<d:pgBorders>{PAGE_TOP}<d:left d:val="apples" d:sz="20" d:space="4"/></d:pgBorders>"#
    ));
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let snapshot = session.document(id)?.snapshot()?;
    let borders = paper(&snapshot).borders.unwrap();
    assert!(borders.lines.top.is_some() && borders.lines.left.is_none());
    // Without a word about it the distance counts from the text.
    assert!(borders.from_text);
    let named = snapshot.model().diagnostics();
    let named = named.filter(|issue| issue.kind == DiagnosticKind::UnknownLayoutOption);
    assert_eq!(named.count(), 1);
    Ok(())
}

/// Word 16.0.20625 reads and saves these values in this way. Larger ones lose their upper bits.
#[test]
fn values_beyond_what_word_keeps_are_read_as_word_reads_them() -> Result<()> {
    for (size, space, kept) in [
        (12, 31, (12, 31)),
        (12, 32, (12, 0)),
        (12, 300, (12, 12)),
        (255, 4, (255, 4)),
        (256, 4, (0, 4)),
        (1_000, 255, (232, 31)),
    ] {
        let line = format!(r#"<d:top d:val="single" d:sz="{size}" d:space="{space}"/>"#);
        let between = line.replace("d:top", "d:between");
        let bytes = docx(&format!(
            r#"<d:p><d:pPr><d:pBdr>{line}</d:pBdr></d:pPr><d:r><d:t>A</d:t></d:r></d:p><d:sectPr><d:pgBorders>{line}{between}</d:pgBorders></d:sectPr>"#
        ));
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let snapshot = session.document(id)?.snapshot()?;
        let page = paper(&snapshot).borders.unwrap().lines;
        assert_eq!((page.between, page.bar), (None, None));
        for top in [flow(&snapshot, 0).borders.as_ref().unwrap().top, page.top] {
            let top = top.unwrap();
            assert_eq!((top.width_eighth_pt, top.space_pt), kept, "{size} {space}");
        }
    }
    for (values, kept) in [
        (r#"d:countBy="1" d:start="40000""#, Some((1, 40_000, None))),
        (r#"d:countBy="1" d:start="70000""#, Some((1, 4_464, None))),
        (r#"d:countBy="1" d:start="-3""#, Some((1, 65_533, None))),
        (r#"d:countBy="70000""#, Some((4_464, 0, None))),
        (r#"d:countBy="65536""#, None),
        (
            r#"d:countBy="1" d:distance="31680""#,
            Some((1, 0, Some(31_680))),
        ),
        (r#"d:countBy="1" d:distance="-200""#, Some((1, 0, None))),
    ] {
        let bytes = docx(&format!(
            "<d:p/><d:sectPr><d:lnNumType {values}/></d:sectPr>"
        ));
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let numbers = paper(&session.document(id)?.snapshot()?).line_numbers;
        let found = numbers.map(|numbers| (numbers.every, numbers.start, numbers.distance));
        assert_eq!(found, kept, "{values}");
    }
    Ok(())
}

#[test]
fn values_that_word_would_change_are_not_written() -> Result<()> {
    let line = ParagraphBorder {
        style: RuleStyle::Single,
        width_eighth_pt: 255,
        space_pt: 31,
        ..ParagraphBorder::default()
    };
    let numbers = LineNumbers {
        every: 1,
        start: 65_533,
        distance: Some(31_680),
        restart: LineRestart::Page,
    };
    let bytes = section_sample("");
    let save = |line: ParagraphBorder, between, numbers| {
        edit_section(&bytes, |section| {
            let lines = ParagraphBorders {
                top: Some(line),
                between,
                ..ParagraphBorders::default()
            };
            section.borders = Some(PageBorders {
                lines,
                ..PageBorders::default()
            });
            section.line_numbers = Some(numbers);
        })
    };
    save(line, None, numbers)?;
    let wide = ParagraphBorder {
        width_eighth_pt: 256,
        ..line
    };
    let far = ParagraphBorder {
        space_pt: 32,
        ..line
    };
    let late = LineNumbers {
        start: 65_534,
        ..numbers
    };
    let distant = LineNumbers {
        distance: Some(31_681),
        ..numbers
    };
    for (line, between, numbers) in [
        (wide, None, numbers),
        (far, None, numbers),
        (line, Some(line), numbers),
        (line, None, late),
        (line, None, distant),
    ] {
        assert!(
            save(line, between, numbers).is_err(),
            "{line:?} {numbers:?}"
        );
    }
    for line in [wide, far] {
        let saved = edit(&sample(), 1, |flow| {
            flow.borders = Some(
                ParagraphBorders {
                    left: Some(line),
                    ..ParagraphBorders::default()
                }
                .into(),
            );
        });
        assert!(saved.is_err(), "{line:?}");
    }
    // What a file already holds stays as it is.
    let over = section_sample(
        r#"<d:pgBorders><d:top d:val="single" d:sz="12" d:space="40"/></d:pgBorders>"#,
    );
    let text = edit_section(&over, |section| section.page.top = 1000)?;
    assert!(text.contains(r#"d:space="40""#), "{text}");
    Ok(())
}

#[test]
fn a_conversion_to_odt_names_page_borders_and_line_numbers() -> Result<()> {
    let mut session = Session::default();
    let borders = format!("<d:pgBorders>{PAGE_TOP}</d:pgBorders>");
    let id = session.open_bytes(&section_sample(&borders))?;
    let snapshot = session.document(id)?.snapshot()?;
    let plan = session.plan_conversion(&snapshot, FileFormat::Odt(OdfVersion::V1_4))?;
    let all = format!("{:?}", plan.differences());
    for name in ["page-borders", "line-numbers"] {
        assert!(all.contains(name), "{name} {all}");
    }
    plan.encode_confirmed()?;
    Ok(())
}
