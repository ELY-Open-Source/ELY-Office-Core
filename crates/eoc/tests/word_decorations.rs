//! Borders, shading and frames of paragraphs in DOCX files.
use std::io::{Cursor, Read, Write};

use eoc::doc::{PrintOptions, paginate};
use eoc::export::screen::{self, Window};
use eoc::model::{
    AnchorAlign, DropCap, FrameHeight, FrameWrap, HorizontalOrigin, ParagraphBorder, ParagraphFlow,
    RuleStyle, ShadePattern, Shading, Snapshot, TextFrame, VerticalOrigin,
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
