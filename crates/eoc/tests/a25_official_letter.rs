//! Acceptance flow A25: a Chinese and English letter in each compatibility mode, edited, with its
//! font removed and restored, then saved.
//!
//! Line and page breaks are compared between EOC runs. The comparison with Word belongs to PRD 13.3.

use std::io::{Cursor, Write};
use std::num::NonZeroU32;

use eoc::doc::{OutputPage, PrintOptions, list_labels, paginate};
use eoc::model::{
    DocumentGrid, EditTarget, Format, GridKind, ListLevel, ListSuffix, Marker, NumberFormat,
    Numbering, ObjectId, Snapshot,
};
use eoc::text::{FontId, Fonts, TextStyle};
use eoc::{FileError, SaveTarget, Session};

type Result<T = ()> = std::result::Result<T, FileError>;

const HANS: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf");
const LATN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const MAIN: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";
const RELS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn letter(mode: u32) -> Result<Vec<u8>> {
    let mut body = String::new();
    for number in 0..24 {
        let text = if number % 3 == 2 {
            "The second version keeps its line breaks, page breaks and fonts.".repeat(3)
        } else {
            "初版往返校验文本修订后形式形势示例演示中文漢字国語注音".repeat(4)
        };
        body.push_str(&format!(
            r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="EOC-Latn" w:hAnsi="EOC-Latn" w:eastAsia="EOC-Hans"/><w:sz w:val="32"/></w:rPr><w:t>{text}</w:t></w:r></w:p>"#
        ));
    }
    let section = r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="2098" w:right="1474" w:bottom="1984" w:left="1587" w:header="720" w:footer="720" w:gutter="0"/><w:docGrid w:type="lines" w:linePitch="579"/></w:sectPr>"#;
    let package = "http://schemas.openxmlformats.org/package/2006";
    let files = [
        (
            "[Content_Types].xml",
            format!(
                r#"<Types xmlns="{package}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="{MAIN}.document.main+xml"/><Override PartName="/word/settings.xml" ContentType="{MAIN}.settings+xml"/></Types>"#
            ),
        ),
        (
            "_rels/.rels",
            format!(
                r#"<Relationships xmlns="{package}/relationships"><Relationship Id="r1" Type="{RELS}/officeDocument" Target="word/document.xml"/></Relationships>"#
            ),
        ),
        (
            "word/_rels/document.xml.rels",
            format!(
                r#"<Relationships xmlns="{package}/relationships"><Relationship Id="r1" Type="{RELS}/settings" Target="settings.xml"/></Relationships>"#
            ),
        ),
        (
            "word/document.xml",
            format!(r#"<w:document xmlns:w="{W}"><w:body>{body}{section}</w:body></w:document>"#),
        ),
        (
            "word/settings.xml",
            format!(
                r#"<w:settings xmlns:w="{W}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="{mode}"/></w:compat></w:settings>"#
            ),
        ),
    ];
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in files {
        zip.start_file(name, zip::write::SimpleFileOptions::default())?;
        zip.write_all(text.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

fn fonts() -> (Fonts, FontId) {
    let mut fonts = Fonts::default();
    fonts.add_embedded(LATN.into()).unwrap();
    let hans = fonts.add_embedded(HANS.into()).unwrap()[0];
    (fonts, hans)
}

fn pages(snapshot: &Snapshot, fonts: &mut Fonts) -> Vec<OutputPage> {
    let options = PrintOptions {
        default_style: TextStyle {
            families: vec!["EOC-Latn".into(), "EOC-Hans".into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    };
    paginate(snapshot, fonts, &options).unwrap()
}

/// Page, vertical position and text of each line, without the identifiers of one session.
fn breaks(pages: &[OutputPage]) -> Vec<(u32, i64, String)> {
    pages
        .iter()
        .flat_map(|page| {
            page.lines.iter().map(|line| {
                let text = &line.text[line.line.bytes.clone()];
                (page.physical, line.baseline, text.to_owned())
            })
        })
        .collect()
}

fn families(snapshot: &Snapshot, ids: &[ObjectId]) -> Result<Vec<Vec<Option<String>>>> {
    ids.iter()
        .map(|&id| {
            let runs = snapshot.model().text_formats(id)?;
            Ok(runs
                .iter()
                .map(|run| run.format.font_family.clone())
                .collect())
        })
        .collect()
}

#[test]
fn a25_every_mode_keeps_its_breaks_when_the_font_comes_back_and_the_file_is_reopened() -> Result {
    for mode in [11, 12, 14, 15] {
        let mut session = Session::default();
        let id = session.open_bytes(&letter(mode)?)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        assert_eq!(start.model().word_settings().mode(), mode);
        let ids = start.model().order().to_vec();
        let (mut faces, hans) = fonts();
        let first = breaks(&pages(&start, &mut faces));
        assert!(first.last().unwrap().0 > 1, "{mode}");

        // Size, grid, numbering and spacing. Each change moves lines and is one step.
        let end = EditTarget::Object(ids[0]).text(start.model())?.len();
        let mut current = start.clone();
        let mut seen = vec![first.clone()];
        for step in 0..4 {
            current = doc.edit(current.version(), |tx| {
                let mut props = tx.model().paragraph_properties(ids[0])?.clone();
                match step {
                    0 => {
                        return tx.set_text_format(
                            ids[0],
                            0..end,
                            Format {
                                font_size_hundredths_pt: NonZeroU32::new(2200),
                                ..Format::default()
                            },
                        );
                    }
                    1 => {
                        let section = props.section.as_mut().unwrap();
                        section.grid = Some(DocumentGrid {
                            kind: Some(GridKind::Lines),
                            line_pitch: Some(640),
                            char_space: None,
                        });
                    }
                    2 => {
                        props.flow.numbering = Some(Numbering {
                            instance: "1".into(),
                            levels: [ListLevel {
                                marker: Marker::Number(NumberFormat::Decimal),
                                pattern: "%1.".into(),
                                start: 1,
                                restart_after: None,
                                suffix: ListSuffix::Tab,
                                alignment: None,
                                tab: None,
                                format: Format::default(),
                                indent: Some(720),
                                first_line: Some(-360),
                            }]
                            .into(),
                            level: 0,
                            restart: None,
                        });
                    }
                    _ => props.flow.after = Some(480),
                }
                tx.set_paragraph_properties(ids[0], props)
            })?;
            let now = breaks(&pages(&current, &mut faces));
            assert_ne!(Some(&now), seen.last(), "{mode} {step}");
            seen.push(now);
        }
        let edited = seen.pop().unwrap();
        assert_eq!(list_labels(current.model())?[0].text, "1.");

        // Without its font the text stays, the gap is reported and the declaration is untouched.
        let declared = families(&current, &ids)?;
        assert!(faces.remove(hans));
        let missing = pages(&current, &mut faces);
        assert!(
            missing
                .iter()
                .any(|page| page.lines.iter().any(|line| !line.issues.is_empty())),
            "{mode}"
        );
        let whole = |lines: &[(u32, i64, String)]| -> String {
            lines.iter().map(|line| line.2.trim_end()).collect()
        };
        assert_eq!(whole(&breaks(&missing)), whole(&edited), "{mode}");
        assert_eq!(families(&current, &ids)?, declared);
        faces.add_embedded(HANS.into()).unwrap();
        assert_eq!(breaks(&pages(&current, &mut faces)), edited, "{mode}");

        let bytes = session.encode(&current, SaveTarget::NewFile)?;
        let mut again = Session::default();
        let copy = again.open_bytes(&bytes)?;
        let saved = again.document(copy)?.snapshot()?;
        assert_eq!(saved.model().word_settings().mode(), mode);
        assert_eq!(families(&saved, saved.model().order())?, declared, "{mode}");
        assert_eq!(breaks(&pages(&saved, &mut fonts().0)), edited, "{mode}");
        while doc.can_undo(current.version())? {
            current = doc.undo(current.version())?;
        }
        assert_eq!(breaks(&pages(&current, &mut faces)), first, "{mode}");
    }
    Ok(())
}
