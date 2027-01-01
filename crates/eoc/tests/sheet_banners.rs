//! Printed headers, footers and page options through both workbook formats.
use std::io::{Cursor, Read, Write};
use std::num::NonZeroU32;

use eoc::model::{
    Banner, BannerItem, BannerRun, BannerStyle, DiagnosticKind, Format, Location, PageBanners,
    Script, SheetBanners, SheetPrintSettings, Snapshot, Underline,
};
use eoc::table::{print::set_settings, workbook};
use eoc::{SaveTarget, Session};
use eoc_io::{Conformance, ConversionSubject, DocumentApp, Error, FileFormat, OdfVersion, Result};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const SHEET: &str = "xl/worksheets/sheet1.xml";

fn xlsx() -> [FileFormat; 2] {
    [Conformance::Strict, Conformance::Transitional].map(|class| DocumentApp::Table.ooxml(class))
}

fn ods() -> [FileFormat; 4] {
    [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ]
    .map(|version| DocumentApp::Table.odf(version))
}

fn part(bytes: &[u8], path: &str) -> String {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    let mut file = archive.by_name(path).unwrap();
    file.read_to_string(&mut text).unwrap();
    text
}

fn with_part(bytes: &[u8], path: &str, text: &str) -> Vec<u8> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let file = archive.by_index(index).unwrap();
        if file.name().unwrap() != path {
            zip.raw_copy_file(file).unwrap();
        }
    }
    zip.start_file(path, SimpleFileOptions::default()).unwrap();
    zip.write_all(text.as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}

fn print(state: &Snapshot) -> SheetPrintSettings {
    let id = state.model().order()[0];
    let table = workbook::table(state.model(), id).unwrap();
    table.print_settings().clone()
}

fn run(item: BannerItem) -> BannerRun {
    BannerRun {
        style: BannerStyle::default(),
        item,
    }
}

fn text(value: &str) -> BannerRun {
    run(BannerItem::Text(value.into()))
}

fn styled(format: Format, item: BannerItem) -> BannerRun {
    BannerRun {
        style: BannerStyle {
            format,
            ..BannerStyle::default()
        },
        item,
    }
}

fn sample(first: bool) -> SheetPrintSettings {
    let big = Format {
        font_family: Some("Arial".into()),
        font_size_hundredths_pt: NonZeroU32::new(1400),
        bold: Some(true),
        color_rgb: Some([1, 128, 255]),
        ..Format::default()
    };
    let raised = Format {
        script: Some(Script::Superscript),
        italic: Some(true),
        ..Format::default()
    };
    SheetPrintSettings {
        margins: [1_000_800, 720_000, 900_000, 720_000],
        gridlines: true,
        headings: true,
        centered: [true, false],
        first_page: Some(7),
        banners: SheetBanners {
            odd: PageBanners {
                header: Banner {
                    sections: [
                        vec![
                            styled(big.clone(), BannerItem::Text("2026 R&D <plan>".into())),
                            styled(big, BannerItem::Page(-2)),
                        ],
                        vec![run(BannerItem::Sheet), text(" of "), run(BannerItem::File)],
                        vec![styled(raised, BannerItem::Text("two\nlines".into()))],
                    ],
                },
                footer: Banner {
                    sections: [
                        vec![BannerRun {
                            style: BannerStyle {
                                underline: Underline::Double,
                                strike: true,
                                ..BannerStyle::default()
                            },
                            item: BannerItem::Date,
                        }],
                        vec![run(BannerItem::Page(0)), text("/"), run(BannerItem::Pages)],
                        vec![run(BannerItem::Folder), run(BannerItem::Time)],
                    ],
                },
            },
            even: Some(PageBanners {
                header: Banner {
                    sections: [vec![text("even")], vec![], vec![]],
                },
                footer: Banner::default(),
            }),
            first: first.then(PageBanners::default),
            margins: [360_000, 300_600],
            scaled: false,
            aligned: true,
        },
        ..SheetPrintSettings::default()
    }
}

fn save(format: FileFormat, settings: SheetPrintSettings) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let file = session.create(format)?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let state = doc.edit(blank.version(), |tx| set_settings(tx, id, settings))?;
    session.encode(&state, SaveTarget::NewFile)
}

fn open(bytes: &[u8]) -> Result<Snapshot> {
    let mut session = Session::default();
    let file = session.open_bytes(bytes)?;
    Ok(session.document(file)?.snapshot()?)
}

#[test]
fn authored_banners_and_page_options_reopen_and_clear() -> Result<()> {
    for format in xlsx().into_iter().chain(ods()) {
        let settings = sample(format != DocumentApp::Table.odf(OdfVersion::V1_2));
        let bytes = save(format, settings.clone())?;
        assert_eq!(print(&open(&bytes)?), settings, "{format:?}");
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let state = doc.snapshot()?;
        let id = state.model().order()[0];
        // Moving the cells keeps the header where it was.
        let mut moved = settings.clone();
        moved.margins[0] += 360_000;
        let next = doc.edit(state.version(), |tx| set_settings(tx, id, moved.clone()))?;
        let saved = session.encode(&next, SaveTarget::NewFile)?;
        assert_eq!(print(&open(&saved)?), moved, "{format:?}");
        let undone = doc.undo(next.version())?;
        assert_eq!(print(&undone), settings);
        let plain = SheetPrintSettings {
            banners: SheetBanners {
                scaled: true,
                ..SheetBanners::default()
            },
            ..SheetPrintSettings::default()
        };
        let cleared = doc.edit(undone.version(), |tx| set_settings(tx, id, plain.clone()))?;
        let saved = session.encode(&cleared, SaveTarget::NewFile)?;
        assert!(print(&open(&saved)?).equivalent(&plain), "{format:?}");
    }
    let early = save(DocumentApp::Table.odf(OdfVersion::V1_2), sample(true));
    assert!(matches!(early, Err(Error::Unrepresentable)));
    Ok(())
}

#[test]
fn spreadsheet_codes_set_sections_styles_and_fields() -> Result<()> {
    for format in xlsx() {
        let bytes = save(format, SheetPrintSettings::default())?;
        let sheet = part(&bytes, SHEET).replace(
            "</worksheet>",
            concat!(
                r#"<printOptions gridLines="1" gridLinesSet="0" headings="1" verticalCentered="1"/>"#,
                r#"<pageMargins left="0.5" right="0.5" top="1" bottom="1" header="0.25" footer="0.5"/>"#,
                r#"<headerFooter differentFirst="1" scaleWithDoc="0" unknown="x"><oddHeader>plain &amp;&amp; &amp;P+3&amp;L&amp;"Times New Roman,Bold Italic"&amp;18Big&amp;B&amp;U_&amp;U&amp;K04-050c&amp;R&amp;KFF0000&amp;Xa&amp;Yb&amp;Yc&amp;G</oddHeader><evenFooter>kept</evenFooter><firstFooter>&amp;D &amp;T&amp;A&amp;F&amp;Z&amp;N</firstFooter></headerFooter></worksheet>"#
            ),
        );
        let bytes = with_part(&bytes, SHEET, &sheet);
        let state = open(&bytes)?;
        let settings = print(&state);
        assert_eq!((settings.gridlines, settings.headings), (false, true));
        assert_eq!(settings.centered, [false, true]);
        let banners = &settings.banners;
        assert_eq!(banners.margins, [228_600, 457_200]);
        assert!(!banners.scaled && banners.aligned && banners.even.is_none());
        let [left, center, right] = &banners.odd.header.sections;
        assert_eq!(*center, [text("plain & "), run(BannerItem::Page(3))]);
        let times = |bold: Option<bool>, color| Format {
            font_family: Some("Times New Roman".into()),
            font_size_hundredths_pt: NonZeroU32::new(1800),
            bold,
            italic: Some(true),
            color_rgb: color,
            ..Format::default()
        };
        assert_eq!(
            left[0],
            styled(times(Some(true), None), BannerItem::Text("Big".into()))
        );
        assert_eq!(left[1].style.underline, Underline::Single);
        // Accent 1 of the theme that Excel implies, half as light.
        let dark = Some([0x0b, 0x30, 0x40]);
        assert_eq!(
            left[2],
            styled(times(None, dark), BannerItem::Text("c".into()))
        );
        let red = |script| Format {
            color_rgb: Some([255, 0, 0]),
            script,
            ..Format::default()
        };
        assert_eq!(
            *right,
            [
                styled(red(Some(Script::Superscript)), BannerItem::Text("a".into())),
                styled(red(Some(Script::Subscript)), BannerItem::Text("b".into())),
                styled(red(None), BannerItem::Text("c".into())),
                styled(red(None), BannerItem::Picture),
            ]
        );
        let first = &banners.first.as_ref().unwrap().footer.sections[1];
        let items: Vec<_> = first.iter().map(|run| run.item.clone()).collect();
        use BannerItem::*;
        assert_eq!(
            items,
            [Date, Text(" ".into()), Time, Sheet, File, Folder, Pages]
        );
        // A change of one part keeps the text and the attributes of the others.
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let state = doc.snapshot()?;
        let id = state.model().order()[0];
        let mut next = settings.clone();
        next.banners.odd.footer.sections[2].push(text("9"));
        let edited = doc.edit(state.version(), |tx| set_settings(tx, id, next.clone()))?;
        let saved = session.encode(&edited, SaveTarget::NewFile)?;
        let output = part(&saved, SHEET);
        for kept in [
            "&amp;K04-050c&amp;R&amp;KFF0000",
            "<evenFooter>kept</evenFooter>",
            r#"unknown="x""#,
            "&amp;D &amp;T&amp;A",
        ] {
            assert!(output.contains(kept), "{kept}\n{output}");
        }
        assert_eq!(print(&open(&saved)?), next);
    }
    Ok(())
}

#[test]
fn conversion_keeps_shared_banners_and_lists_the_rest() -> Result<()> {
    let all: Vec<_> = xlsx().into_iter().chain(ods()).collect();
    for &source in &all {
        let settings = sample(source != DocumentApp::Table.odf(OdfVersion::V1_2));
        let bytes = save(source, settings.clone())?;
        for &target in all.iter().filter(|&&target| target != source) {
            let mut session = Session::default();
            let file = session.open_bytes(&bytes)?;
            let state = session.document(file)?.snapshot()?;
            let plan = session.plan_conversion(&state, target)?;
            let listed = plan
                .differences()
                .iter()
                .any(|change| matches!(change.subject, ConversionSubject::SheetBanners(_)));
            let mut expected = settings.clone();
            let early = target == DocumentApp::Table.odf(OdfVersion::V1_2);
            if early {
                expected.banners.first = None;
            }
            assert_eq!(
                listed,
                early && settings.banners.first.is_some(),
                "{target:?}"
            );
            let output = open(&plan.encode_confirmed()?)?;
            assert_eq!(print(&output), expected, "{source:?} {target:?}");
        }
    }
    Ok(())
}

#[test]
fn open_document_text_fields_and_heights_are_read_from_the_page_style() -> Result<()> {
    for format in ods() {
        let mut authored = sample(false);
        authored.banners.even = None;
        let bytes = save(format, authored)?;
        let styles = part(&bytes, "styles.xml");
        let start = styles.find("<style:header ").unwrap();
        let end = styles.rfind("</style:footer>").unwrap() + "</style:footer>".len();
        let ns = r#"xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0""#;
        let banners = format!(
            r#"<style:header {ns}><text:p>a <text:page-number text:page-adjust="1">4</text:page-number><text:s text:c="2"/><text:title>Kept</text:title></text:p><text:p>b</text:p></style:header><style:header-left {ns} style:display="false"><text:p>hidden</text:p></style:header-left>"#
        );
        let styles = format!("{}{banners}{}", &styles[..start], &styles[end..]);
        let state = open(&with_part(&bytes, "styles.xml", &styles))?;
        let settings = print(&state);
        assert_eq!(
            settings.banners.odd.header.sections[1],
            [text("a "), run(BannerItem::Page(1)), text("  Kept\nb")],
            "{format:?}"
        );
        assert!(settings.banners.even.is_none());
        assert!(settings.banners.odd.footer.is_empty());
        assert_eq!(settings.margins[0], 1_000_800);
    }
    Ok(())
}

#[test]
fn spreadsheet_codes_that_cannot_be_read_stay_in_the_file() -> Result<()> {
    let codes = "<oddHeader>R&amp;Kay</oddHeader><oddFooter>&amp;99999999999 x</oddFooter>";
    for format in xlsx() {
        let bytes = save(format, SheetPrintSettings::default())?;
        let sheet = part(&bytes, SHEET).replace(
            "</worksheet>",
            &format!("<headerFooter>{codes}</headerFooter></worksheet>"),
        );
        let mut session = Session::default();
        let file = session.open_bytes(&with_part(&bytes, SHEET, &sheet))?;
        let doc = session.document(file)?;
        let state = doc.snapshot()?;
        let id = state.model().order()[0];
        assert!(print(&state).banners.is_empty());
        assert!(state.model().diagnostics().any(|d| {
            d.kind == DiagnosticKind::UnknownLayoutOption && d.location == Location::Object(id)
        }));
        let mut target = print(&state);
        target.margins[0] += 360_000;
        let moved = doc.edit(state.version(), |tx| set_settings(tx, id, target.clone()))?;
        let saved = session.encode(&moved, SaveTarget::NewFile)?;
        assert!(part(&saved, SHEET).contains(codes), "{format:?}");
        assert_eq!(print(&open(&saved)?), target);
        // One new header would leave the unread footer beside it.
        target.banners.odd.header.sections[0].push(text("new"));
        let mixed = doc.edit(moved.version(), |tx| set_settings(tx, id, target))?;
        let refused = session.encode(&mixed, SaveTarget::NewFile);
        assert!(matches!(refused, Err(Error::Unrepresentable)));
    }
    Ok(())
}
