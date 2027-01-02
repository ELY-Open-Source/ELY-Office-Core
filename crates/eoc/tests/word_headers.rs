//! Headers and footers of Word files as blocks. The places follow Word 16.0.20625, which was asked about the same
//! documents with its own fonts: a line of it is replaced by a line of the test font here.
use std::io::{Cursor, Write};

use eoc::doc::{OutputPage, PrintOptions, paginate};
use eoc::model::{EMU_PER_PT, Object, RunningPages, Snapshot, StoryId};
use eoc::text::Fonts;
use eoc::{FileError, SaveTarget, Session};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

type Result<T> = std::result::Result<T, FileError>;

const FONT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";
/// A line of 12 points in the test font.
const LINE: f64 = 16.344;
/// Distance of the header and footer from the edges of the page.
const EDGE: f64 = 24.;

fn p(text: &str) -> String {
    format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
}

fn lines(mark: &str, count: usize) -> String {
    (1..=count).map(|i| p(&format!("{mark}{i}"))).collect()
}

/// The parts of a document: which header or footer, its type and its blocks.
struct File<'a> {
    body: String,
    parts: Vec<(&'a str, &'a str, String)>,
    margins: (i32, i32),
    section: &'a str,
    settings: &'a str,
}

impl Default for File<'_> {
    fn default() -> Self {
        Self {
            body: lines("b", 3),
            parts: Vec::new(),
            margins: (1440, 1440),
            section: "",
            settings: "",
        }
    }
}

impl File<'_> {
    fn encode(&self) -> Result<Vec<u8>> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let mut write = |name: &str, text: String| -> Result<()> {
            zip.start_file(name, SimpleFileOptions::default())?;
            zip.write_all(text.as_bytes())?;
            Ok(())
        };
        let (mut types, mut links, mut references) = (String::new(), String::new(), String::new());
        for (index, (kind, variant, blocks)) in self.parts.iter().enumerate() {
            let root = if *kind == "header" { "hdr" } else { "ftr" };
            write(
                &format!("word/r{index}.xml"),
                format!(r#"<w:{root} xmlns:w="{W}">{blocks}</w:{root}>"#),
            )?;
            types += &format!(
                r#"<Override PartName="/word/r{index}.xml" ContentType="{MIME}.{kind}+xml"/>"#
            );
            links += &format!(
                r#"<Relationship Id="r{index}" Type="{R}/{kind}" Target="r{index}.xml"/>"#
            );
            references += &format!(r#"<w:{kind}Reference w:type="{variant}" r:id="r{index}"/>"#);
        }
        let (top, bottom) = self.margins;
        write(
            "[Content_Types].xml",
            format!(
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="{MIME}.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="{MIME}.styles+xml"/><Override PartName="/word/settings.xml" ContentType="{MIME}.settings+xml"/>{types}</Types>"#
            ),
        )?;
        let package = "http://schemas.openxmlformats.org/package/2006/relationships";
        write(
            "_rels/.rels",
            format!(
                r#"<Relationships xmlns="{package}"><Relationship Id="d" Type="{R}/officeDocument" Target="word/document.xml"/></Relationships>"#
            ),
        )?;
        write(
            "word/_rels/document.xml.rels",
            format!(
                r#"<Relationships xmlns="{package}"><Relationship Id="s" Type="{R}/styles" Target="styles.xml"/><Relationship Id="t" Type="{R}/settings" Target="settings.xml"/>{links}</Relationships>"#
            ),
        )?;
        write(
            "word/styles.xml",
            format!(
                r#"<w:styles xmlns:w="{W}"><w:docDefaults><w:pPrDefault/><w:rPrDefault><w:rPr><w:rFonts w:ascii="EOC-Latn" w:hAnsi="EOC-Latn" w:eastAsia="EOC-Latn" w:cs="EOC-Latn"/><w:sz w:val="24"/></w:rPr></w:rPrDefault></w:docDefaults></w:styles>"#
            ),
        )?;
        write(
            "word/settings.xml",
            format!(
                r#"<w:settings xmlns:w="{W}">{}<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#,
                self.settings
            ),
        )?;
        write(
            "word/document.xml",
            format!(
                r#"<w:document xmlns:w="{W}" xmlns:r="{R}"><w:body>{}<w:sectPr>{references}<w:pgSz w:w="8000" w:h="8000"/><w:pgMar w:top="{top}" w:right="720" w:bottom="{bottom}" w:left="720" w:header="480" w:footer="480" w:gutter="0"/>{}</w:sectPr></w:body></w:document>"#,
                self.body, self.section
            ),
        )?;
        Ok(zip.finish()?.into_inner())
    }

    fn snapshot(&self) -> Result<Snapshot> {
        let mut session = Session::default();
        let id = session.open_bytes(&self.encode()?)?;
        Ok(session.document(id)?.snapshot()?)
    }

    fn pages(&self) -> Result<Vec<OutputPage>> {
        let mut fonts = Fonts::default();
        fonts.add_embedded_as("EOC-Latn", FONT.into()).unwrap();
        Ok(paginate(&self.snapshot()?, &mut fonts, &PrintOptions::default()).unwrap())
    }
}

/// Text, left edge and top of every line in points.
fn places(page: &OutputPage) -> Vec<(String, f64, f64)> {
    let points = |value: i64| value as f64 / EMU_PER_PT as f64;
    page.lines
        .iter()
        .map(|line| {
            let text = line.text[line.line.bytes.clone()].trim().to_owned();
            // A tab before the text belongs to the same line.
            let shown = |bytes: std::ops::Range<usize>| !line.text[bytes].trim().is_empty();
            let first = line.line.clusters.iter().find(|c| shown(c.bytes.clone()));
            let x = line.x + first.map_or(0, |cluster| cluster.start);
            (text, points(x), points(line.baseline - line.line.ascent))
        })
        .filter(|(text, ..)| !text.is_empty())
        .collect()
}

fn place(page: &OutputPage, text: &str) -> (f64, f64) {
    let found = places(page).into_iter().find(|(own, ..)| own == text);
    let (_, x, y) = found.unwrap_or_else(|| panic!("{text} in {:?}", places(page)));
    (x, y)
}

fn near(left: f64, right: f64) {
    assert!((left - right).abs() < 0.06, "{left} is not {right}");
}

#[test]
fn a_tall_header_or_footer_takes_its_room_from_the_body() -> Result<()> {
    for (count, margins, top) in [
        (1, (1440, 1440), 72.),
        (8, (1440, 1440), EDGE + 8. * LINE),
        // A negative margin keeps the body where it is.
        (8, (-1440, 1440), 72.),
    ] {
        let file = File {
            parts: vec![("header", "default", lines("h", count))],
            margins,
            ..File::default()
        };
        let pages = file.pages()?;
        near(place(&pages[0], "h1").1, EDGE);
        near(place(&pages[0], "b1").1, top);
    }
    let body = || lines("b", 20);
    for (count, margins, last) in [(1, (1440, 1440), 15), (8, (1440, 1440), 10)] {
        let file = File {
            body: body(),
            parts: vec![("footer", "default", lines("f", count))],
            margins,
            ..File::default()
        };
        let pages = file.pages()?;
        near(place(&pages[0], &format!("f{count}")).1, 400. - EDGE - LINE);
        let on = |text: String| places(&pages[0]).iter().any(|(own, ..)| *own == text);
        assert!(
            on(format!("b{last}")) && !on(format!("b{}", last + 1)),
            "{:?}",
            places(&pages[0])
        );
    }
    Ok(())
}

#[test]
fn headers_have_the_alignment_tabs_sizes_and_spacing_of_their_paragraphs() -> Result<()> {
    let blocks = concat!(
        r#"<w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>r</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:spacing w:before="400" w:after="600"/><w:tabs><w:tab w:val="left" w:pos="2000"/></w:tabs></w:pPr>"#,
        r#"<w:r><w:tab/></w:r><w:r><w:rPr><w:sz w:val="48"/></w:rPr><w:t>big</w:t></w:r></w:p>"#,
    );
    let file = File {
        parts: vec![("header", "default", blocks.into())],
        ..File::default()
    };
    let pages = file.pages()?;
    let (x, y) = place(&pages[0], "r");
    assert!(x > 350. && x < 364.);
    near(y, EDGE);
    near(place(&pages[0], "big").0, 36. + 100.);
    // The spacing after the last paragraph of a header belongs to it.
    near(
        place(&pages[0], "b1").1,
        EDGE + LINE + 20. + 2. * LINE + 30.,
    );
    Ok(())
}

#[test]
fn a_page_number_in_a_frame_stands_in_the_middle_beside_the_empty_paragraph() -> Result<()> {
    let number = r#"<w:p><w:pPr><w:framePr w:wrap="around" w:vAnchor="text" w:hAnchor="margin" w:xAlign="center" w:y="1"/></w:pPr><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>0</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p><w:p/>"#;
    let file = File {
        body: lines("b", 20),
        parts: vec![("footer", "default", number.into())],
        ..File::default()
    };
    let pages = file.pages()?;
    assert_eq!(pages.len(), 2);
    for (page, text) in pages.iter().zip(["1", "2"]) {
        let (x, y) = place(page, text);
        assert!(x > 190. && x < 200., "{x}");
        near(y, 400. - EDGE - LINE + 0.05);
    }
    Ok(())
}

/// Fields are looked up over the whole part, also where they stand behind its first paragraph or in a table.
#[test]
fn numbers_behind_the_first_paragraph_and_in_cells_are_those_of_the_page() -> Result<()> {
    let field = |code: &str| {
        format!(
            r#"<w:p><w:r><w:t xml:space="preserve">{code} </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> {code} </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>77</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t xml:space="preserve"> end</w:t></w:r></w:p>"#
        )
    };
    let blocks = format!(
        r#"{}{}<w:tbl><w:tblPr><w:tblW w:w="3000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>{}</w:tc></w:tr></w:tbl><w:p/>"#,
        p("title"),
        field("PAGE"),
        field("NUMPAGES")
    );
    let file = File {
        body: lines("b", 40),
        parts: vec![("header", "default", blocks)],
        ..File::default()
    };
    let pages = file.pages()?;
    let total = pages.len();
    for (index, page) in pages.iter().enumerate() {
        let text: String = places(page).into_iter().map(|(text, ..)| text).collect();
        assert!(text.contains(&format!("PAGE {} end", index + 1)), "{text}");
        assert!(text.contains(&format!("NUMPAGES {total} end")), "{text}");
        assert!(!text.contains("77"), "{text}");
    }
    Ok(())
}

#[test]
fn the_printed_number_decides_about_even_headers_and_a_missing_one_stays_empty() -> Result<()> {
    let own = |kind, variant, text: &str| (kind, variant, p(text));
    let all = || {
        vec![
            own("header", "default", "odd"),
            own("header", "even", "even"),
            own("header", "first", "first"),
        ]
    };
    let even = "<w:evenAndOddHeaders/>";
    for (parts, section, settings, wanted) in [
        (all(), "<w:titlePg/>", even, ["first", "even", "odd"]),
        (all(), "", even, ["odd", "even", "odd"]),
        (all(), "<w:titlePg/>", "", ["first", "odd", "odd"]),
        (
            all(),
            r#"<w:pgNumType w:start="4"/>"#,
            even,
            ["even", "odd", "even"],
        ),
        (all()[..1].to_vec(), "", even, ["odd", "", "odd"]),
        (all()[..1].to_vec(), "<w:titlePg/>", "", ["", "odd", "odd"]),
    ] {
        let file = File {
            body: lines("b", 40),
            parts,
            section,
            settings,
            ..File::default()
        };
        let pages = file.pages()?;
        let found: Vec<_> = pages[..3]
            .iter()
            .map(|page| {
                let above = places(page).into_iter().find(|(_, _, y)| *y < 60.);
                above.map_or(String::new(), |(text, ..)| text)
            })
            .collect();
        assert_eq!(found, wanted, "{section} {settings}");
    }
    Ok(())
}

#[test]
fn each_page_makes_room_for_its_own_header() -> Result<()> {
    let file = File {
        body: lines("b", 40),
        parts: vec![
            ("header", "default", lines("h", 2)),
            ("header", "first", lines("s", 5)),
        ],
        section: "<w:titlePg/>",
        ..File::default()
    };
    let pages = file.pages()?;
    near(place(&pages[0], "b1").1, EDGE + 5. * LINE);
    let second = places(&pages[1]);
    let body = second
        .iter()
        .find(|(text, ..)| text.starts_with('b'))
        .unwrap();
    near(body.2, 72.);
    Ok(())
}

#[test]
fn header_blocks_belong_to_their_section_and_stay_as_they_are_in_the_file() -> Result<()> {
    let table = r#"<w:tbl><w:tblPr><w:tblW w:w="3000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>below</w:t></w:r></w:p>"#;
    let file = File {
        parts: vec![("header", "default", table.into())],
        ..File::default()
    };
    let bytes = file.encode()?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let doc = session.document(id)?;
    let snapshot = doc.snapshot()?;
    let model = snapshot.model();
    let first = model.order()[0];
    let story = StoryId::Header {
        section: first,
        footer: false,
        pages: RunningPages::Odd,
    };
    let blocks = model.story(story)?;
    assert_eq!(blocks.len(), 2);
    assert!(matches!(model.object(blocks[0])?, Object::Table(_)));
    assert!(model.walk().all(|id| !blocks.contains(&id)));
    let pages = file.pages()?;
    near(place(&pages[0], "below").1, EDGE + LINE);
    assert!(places(&pages[0]).iter().any(|(text, ..)| text == "cell"));
    // The section moves to the paragraph behind when its first one goes, and its header with it.
    let changed = doc.edit(snapshot.version(), |tx| tx.remove(first).map(drop))?;
    let model = changed.model();
    let moved = StoryId::Header {
        section: model.order()[0],
        footer: false,
        pages: RunningPages::Odd,
    };
    assert_eq!(model.story(moved)?, blocks);
    let saved = session.encode(&changed, SaveTarget::NewFile)?;
    let mut copy = Session::default();
    let other = copy.open_bytes(&saved)?;
    assert_eq!(
        copy.part(other, "word/r0.xml")?,
        session.part(id, "word/r0.xml")?
    );
    Ok(())
}

/// Two sections have a header with the same text. One of them is bold, and it goes to the section behind with its part.
#[test]
fn a_header_that_changes_its_section_is_told_from_another_with_its_text() -> Result<()> {
    let bold = "<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>same</w:t></w:r></w:p>";
    let end = |text: &str, part: &str| {
        format!(
            r#"<w:p><w:pPr><w:sectPr><w:headerReference w:type="default" r:id="{part}"/><w:pgSz w:w="8000" w:h="8000"/><w:pgMar w:top="1440" w:right="720" w:bottom="1440" w:left="720" w:header="480" w:footer="480" w:gutter="0"/></w:sectPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
        )
    };
    let file = File {
        body: end("one", "r0") + &end("two", "r1") + &p("three"),
        parts: vec![
            ("header", "even", p("same")),
            ("header", "first", bold.into()),
        ],
        ..File::default()
    };
    let mut session = Session::default();
    let id = session.open_bytes(&file.encode()?)?;
    let doc = session.document(id)?;
    let snapshot = doc.snapshot()?;
    let order = snapshot.model().order().to_vec();
    let header = |section| StoryId::Header {
        section,
        footer: false,
        pages: RunningPages::Odd,
    };
    let blocks = snapshot.model().story(header(order[1]))?.to_vec();
    assert_eq!(blocks.len(), 1);
    let changed = doc.edit(snapshot.version(), |tx| tx.remove(order[1]).map(drop))?;
    assert_eq!(changed.model().story(header(order[2]))?, blocks);
    let saved = session.encode(&changed, SaveTarget::NewFile)?;
    let mut copy = Session::default();
    let other = copy.open_bytes(&saved)?;
    let text = String::from_utf8(copy.part(other, "word/document.xml")?.to_vec()).unwrap();
    let parts: Vec<_> = (text.split("<w:headerReference ").skip(1))
        .filter(|reference| reference.starts_with(r#"w:type="default""#))
        .map(|reference| reference.split('"').nth(3).unwrap())
        .collect();
    assert_eq!(parts, ["r0", "r1"]);
    Ok(())
}

#[test]
fn a_block_added_to_a_header_is_refused_and_not_lost_when_saving() -> Result<()> {
    for parts in [Vec::new(), vec![("header", "default", p("head"))]] {
        let file = File {
            parts,
            ..File::default()
        };
        let mut session = Session::default();
        let id = session.open_bytes(&file.encode()?)?;
        let doc = session.document(id)?;
        let snapshot = doc.snapshot()?;
        let story = StoryId::Header {
            section: snapshot.model().order()[0],
            footer: false,
            pages: RunningPages::Odd,
        };
        let changed = doc.edit(snapshot.version(), |tx| {
            tx.insert_in_story(story, 0, Object::Paragraph("new".into()))
                .map(drop)
        })?;
        assert!(session.encode(&changed, SaveTarget::NewFile).is_err());
        let undone = doc.undo(changed.version())?;
        session.encode(&undone, SaveTarget::NewFile)?;
    }
    Ok(())
}
