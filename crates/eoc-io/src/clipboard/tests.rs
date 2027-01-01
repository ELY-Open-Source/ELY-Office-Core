//! What the tests of both formats look at, and fragments that either format has to survive.

use eoc_model::{
    Alignment, BoxDesign, BoxParagraph, CellAddress, CellValue, Clip, ClipContent, Document,
    Drawing, Location, Marker, Model, NumberFormat, Object, ObjectId, Shape,
};

use super::*;
use crate::{ConversionEffect, ConversionSubject};

pub(super) struct Found {
    pub clip: Clip,
    pub order: Vec<ObjectId>,
    pub losses: Vec<ConversionDifference>,
}

impl Found {
    pub fn model(&self) -> &Model {
        self.clip.source().model()
    }
}

impl From<Imported> for Found {
    fn from(read: Imported) -> Self {
        Self {
            order: read.clip.source().model().order().to_vec(),
            clip: read.clip,
            losses: read.differences,
        }
    }
}

/// Paragraphs as text, tables as rows of cells, pictures as their alternative text.
pub(super) fn outline(found: &Found) -> Vec<String> {
    found
        .order
        .iter()
        .map(|&id| match found.model().object(id).unwrap() {
            Object::Paragraph(text) => text.clone(),
            Object::Table(table) => {
                let cells: Vec<_> = table
                    .cells()
                    .map(|((row, column), cell)| {
                        format!(
                            "{row},{column}+{}x{}={}",
                            cell.row_span, cell.column_span, cell.text
                        )
                    })
                    .collect();
                format!("[{}]", cells.join("|"))
            }
            Object::Drawing(drawing) => match &drawing.shape {
                Shape::Picture(picture) => format!("<{}>", picture.alt_text),
                _ => panic!("shape"),
            },
            _ => panic!("object"),
        })
        .collect()
}

pub(super) fn losses(found: &Found) -> Vec<&str> {
    found
        .losses
        .iter()
        .map(|loss| match &loss.subject {
            ConversionSubject::Markup { name, .. } => name.as_str(),
            _ => panic!("subject"),
        })
        .collect()
}

pub(super) fn labels(found: &Found) -> Vec<String> {
    let mut counts = std::collections::HashMap::<String, [Option<u32>; 9]>::new();
    found
        .order
        .iter()
        .filter_map(|&id| {
            let flow = &found.model().paragraph_properties(id).ok()?.flow;
            let numbering = flow.numbering.as_ref()?;
            let counts = counts.entry(numbering.instance.clone()).or_default();
            Some(numbering.next_label(counts, &mut 1000).unwrap())
        })
        .collect()
}

/// Everything that both directions keep: text, formats, paragraph settings, links and numbering.
pub(super) fn content(found: &Found) -> Vec<String> {
    let model = found.model();
    let mut out = outline(found);
    for &id in &found.order {
        match model.object(id).unwrap() {
            Object::Paragraph(_) => {
                let properties = model.paragraph_properties(id).unwrap();
                let flow = &properties.flow;
                out.push(format!(
                    "{:?} {:?} {:?} {:?} {:?} {:?}",
                    model.text_formats(id).unwrap(),
                    model.paragraph_format(id).unwrap(),
                    (flow.before, flow.after, flow.line, flow.bidi),
                    (flow.numbering.is_none()).then_some((flow.start, flow.end, flow.first_line)),
                    properties.references,
                    flow.numbering.as_ref().map(|n| (n.level, n.restart)),
                ));
            }
            Object::Table(table) => out.push(format!("{:?}", table.document_layout())),
            _ => out.push(format!(
                "{:?}",
                model.picture_anchor(id).unwrap().map(|(_, byte)| byte)
            )),
        }
    }
    out.extend(labels(found));
    out
}

pub(super) fn clip(model: Model, parts: &[(ObjectId, Option<Range<usize>>)]) -> Clip {
    let parts = parts.iter().map(|(object, bytes)| eoc_model::ClipPart {
        object: *object,
        bytes: bytes.clone(),
    });
    let content = ClipContent::Body(parts.collect());
    Clip::new(Document::new(model).unwrap().snapshot().unwrap(), content).unwrap()
}

pub(super) fn bytes(found: &Found) -> Vec<Option<Range<usize>>> {
    let ClipContent::Body(parts) = found.clip.content() else {
        panic!()
    };
    parts.iter().map(|part| part.bytes.clone()).collect()
}

/// The value, the format and the look of every stored cell.
pub(super) fn cells(found: &Found) -> Vec<String> {
    let ClipContent::Cells(range) = found.clip.content() else {
        panic!("{:?}", outline(found))
    };
    let Object::Table(table) = found.model().object(range.table).unwrap() else {
        panic!()
    };
    let cells = table.cells().map(|((row, column), cell)| {
        let value = match table.value(row, column) {
            CellValue::Blank => String::new(),
            CellValue::Text(text) => format!("{text:?}"),
            CellValue::Number(number) => number.to_string(),
            other => format!("{other:?}"),
        };
        let format = table.number_format(row, column).unwrap_or_default();
        format!(
            "{row},{column}+{}x{} {value} {format}",
            cell.row_span, cell.column_span
        )
        .trim_end()
        .to_owned()
    });
    cells.collect()
}

fn slide_box(model: &mut Model, slide: eoc_model::SlideId, text: &str) -> ObjectId {
    let drawing = Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 1_000_000,
        height_emu: 1_000_000,
        shape: Shape::TextBox(text.into()),
    };
    model.insert_on_slide(slide, drawing).unwrap()
}

fn both(clip: &Clip) -> [(Found, Vec<ConversionDifference>); 2] {
    let html = write_html(clip).unwrap();
    let rtf = write_rtf(clip).unwrap();
    let back = read_html(&html.text, Some(html.fragment), Culture::default());
    [
        (back.unwrap().unwrap().into(), html.differences),
        (
            read_rtf(&rtf.bytes).unwrap().unwrap().into(),
            rtf.differences,
        ),
    ]
}

#[test]
fn cells_reach_both_formats_as_they_are_shown() {
    let html = "<html xmlns:x=\"urn:schemas-microsoft-com:office:excel\"><table><tr>\
        <td x:num=\"0.256\" style='mso-number-format:\"0%\";background:red'>x</td><td colspan=2 style='font-weight:bold'>a\u{a0}b</td></tr>\
        <tr><td x:bool=\"TRUE\">TRUE</td><td></td><td>c<br>d</td></tr></table>";
    let found: Found = read_html(html, None, Culture::default())
        .unwrap()
        .unwrap()
        .into();
    let [(html, _), (rtf, lost)] = both(&found.clip);
    assert_eq!(cells(&html), cells(&found));
    assert!(lost.is_empty());
    assert_eq!(
        outline(&rtf),
        ["[0,0+1x1=26%|0,1+1x2=a\u{a0}b|1,0+1x1=TRUE|1,1+1x1=|1,2+1x1=c\nd]"]
    );
}

#[test]
fn slides_give_their_text_tables_and_pictures_and_lose_their_places() {
    let mut model = Model::default();
    let slide = model.begin_slide().unwrap();
    let title = slide_box(&mut model, slide, "Title\nsame\nnext");
    let design = BoxDesign {
        paragraphs: [(
            0,
            BoxParagraph {
                alignment: Some(Alignment::Center),
                ..BoxParagraph::default()
            },
        )]
        .into(),
        soft_breaks: [1].into(),
        ..BoxDesign::default()
    };
    model.set_box_design(title, design).unwrap();
    let inner = slide_box(&mut model, slide, "inner");
    let plain = |shape| Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 1_000_000,
        height_emu: 1_000_000,
        shape,
    };
    let circle = model.insert_on_slide(slide, plain(Shape::Ellipse)).unwrap();
    let group = model
        .insert_on_slide(slide, plain(Shape::Group(vec![inner, circle])))
        .unwrap();
    let source = Document::new(model).unwrap().snapshot().unwrap();
    for content in [
        ClipContent::Objects {
            slide,
            objects: vec![title, group],
        },
        ClipContent::Slides(vec![slide]),
    ] {
        let clip = Clip::new(source.clone(), content).unwrap();
        for (found, lost) in both(&clip) {
            assert_eq!(outline(&found), ["Title\nsame", "next", "inner"]);
            let format = found.model().paragraph_format(found.order[0]).unwrap();
            assert_eq!(format.alignment, Some(Alignment::Center));
            let lost: Vec<_> = lost
                .iter()
                .map(|loss| (&loss.subject, loss.effect))
                .collect();
            let place = |id| ConversionSubject::Diagnostic(Location::Object(id));
            assert_eq!(
                lost,
                [
                    (&place(title), ConversionEffect::Rewrite),
                    (&place(inner), ConversionEffect::Rewrite),
                    (&place(circle), ConversionEffect::Discard)
                ]
            );
        }
    }
    let only = Clip::new(
        source,
        ClipContent::Objects {
            slide,
            objects: vec![circle],
        },
    )
    .unwrap();
    let html = write_html(&only).unwrap();
    assert!(
        read_html(&html.text, None, Culture::default())
            .unwrap()
            .is_none()
    );
    assert!(
        read_rtf(&write_rtf(&only).unwrap().bytes)
            .unwrap()
            .is_none()
    );
}

#[test]
fn every_number_format_survives_rtf_and_is_kept_or_named_in_html() {
    let rtf = br"{\rtf1{\*\listtable{\list{\listlevel\levelnfc0\levelnfcn0\levelstartat3{\leveltext\'02\'00.;}{\levelnumbers\'01;}}\listid1}}{\*\listoverridetable{\listoverride\listid1\listoverridecount0\ls1}}\pard\ls1 a\par}";
    let listed: Found = read_rtf(rtf).unwrap().unwrap().into();
    let properties = listed
        .model()
        .paragraph_properties(listed.order[0])
        .unwrap();
    for &format in NumberFormat::ALL {
        let mut properties = properties.clone();
        let numbering = properties.flow.numbering.as_mut().unwrap();
        let mut levels = numbering.levels.to_vec();
        levels[0].marker = Marker::Number(format);
        numbering.levels = levels.into();
        let mut model = Model::default();
        let id = model.insert(Object::Paragraph("a".into())).unwrap();
        model.set_paragraph_properties(id, properties).unwrap();
        let first = Found {
            clip: clip(model, &[(id, None)]),
            order: vec![id],
            losses: Vec::new(),
        };
        let [(html, lost), (rtf, none)] = both(&first.clip);
        let flow = &rtf.model().paragraph_properties(rtf.order[0]).unwrap().flow;
        let marker = flow.numbering.as_ref().unwrap().levels[0].marker;
        assert_eq!((marker, none.len()), (Marker::Number(format), 0));
        assert_eq!(labels(&rtf), labels(&first), "{format:?}");
        // Both names of full-width digits look the same, and HTML has one for them.
        let format = match format {
            NumberFormat::FullWidthOther => NumberFormat::FullWidth,
            format => format,
        };
        let flow = &html
            .model()
            .paragraph_properties(html.order[0])
            .unwrap()
            .flow;
        let marker = flow.numbering.as_ref().unwrap().levels[0].marker;
        assert_eq!(marker, Marker::Number(format));
        assert_eq!(labels(&html), labels(&first), "{format:?}");
        let exact = lists::counter_style(format).1;
        assert_eq!(lost.len(), usize::from(!exact), "{format:?}");
    }
}

/// A mark can hold anything, and the style sheet of the HTML must not end in it.
#[test]
fn marks_of_lists_survive_both_formats_without_becoming_markup() {
    let source = r"{\rtf1{\*\listtable{\list{\listlevel\levelnfc39\levelnfcn39\levelstartat3{\leveltext\'03\u31532 ?\'00\u31456 ?;}{\levelnumbers\'02;}}\listid1}}{\*\listoverridetable{\listoverride\listid1\listoverridecount0\ls1}}\pard\ls1 a\par b\par c\par}";
    let listed: Found = read_rtf(source.as_bytes()).unwrap().unwrap().into();
    for pattern in [
        "\u{7b2c}%1\u{7ae0}",
        "</style><script>%1--></style>",
        "%1\";}\\&amp; }{;",
        "(%1) \u{1f600}",
    ] {
        let mut model = Model::default();
        let mut parts = Vec::new();
        for (index, id) in listed.order.iter().enumerate() {
            let new = model.insert(Object::Paragraph("a".into())).unwrap();
            let old = listed.model().paragraph_properties(*id).unwrap();
            let mut properties = old.clone();
            let numbering = properties.flow.numbering.as_mut().unwrap();
            let mut levels = numbering.levels.to_vec();
            levels[0].pattern = pattern.into();
            numbering.levels = levels.into();
            numbering.restart = (index == 2).then_some(9);
            model.set_paragraph_properties(new, properties).unwrap();
            parts.push((new, None));
        }
        let first = Found {
            order: parts.iter().map(|(id, _)| *id).collect(),
            clip: clip(model, &parts),
            losses: Vec::new(),
        };
        if pattern.starts_with('\u{7b2c}') {
            // As Word writes it. Without the spaces Word drops the whole level.
            let rtf = String::from_utf8(write_rtf(&first.clip).unwrap().bytes).unwrap();
            assert!(
                rtf.contains(r"{\leveltext\'03\u31532 ?\'00\u31456 ?;}"),
                "{rtf}"
            );
        }
        let html = write_html(&first.clip).unwrap().text;
        assert_eq!(html.matches("</style>").count(), 1, "{html}");
        assert!(!html.contains("<script"));
        for (again, _) in both(&first.clip) {
            assert_eq!(outline(&again), ["a"; 3]);
            assert_eq!(labels(&again), labels(&first), "{html}");
        }
    }
}

/// Every paragraph names the format of its list. Those without a rule here count plainly and are reported.
pub(super) fn check_word_lists(found: &Found, lost: &str) {
    let texts = outline(found);
    assert_eq!(texts.len(), 58);
    let mut plain = 0;
    for (id, text) in found.order.iter().zip(&texts) {
        let known = NumberFormat::from_word(text.trim_end_matches(" 1"));
        let expected = match known {
            // Both look the same, and HTML has one name for them.
            Some(NumberFormat::FullWidthOther) if lost != "levelnfc" => NumberFormat::FullWidth,
            Some(format) => format,
            None => {
                plain += 1;
                NumberFormat::Decimal
            }
        };
        let flow = &found.model().paragraph_properties(*id).unwrap().flow;
        let level = &flow.numbering.as_ref().unwrap().levels[0];
        let read = (level.marker, level.pattern.as_str(), level.start);
        assert_eq!(read, (Marker::Number(expected), "%1", 1), "{text}");
    }
    assert_eq!(plain, 14);
    assert_eq!(losses(found), vec![lost; 14]);
}

/// What Word 16 shows in front of the listed paragraphs of bench/office/word_lists.py, in each of its files and ours.
const WORD_MARKS: [&str; 7] = [
    "\u{7b2c}\u{4e09}\u{7ae0}",
    "(\u{4e09}.a)",
    "\u{2013}",
    "\u{7b2c}\u{56db}\u{7ae0}",
    "\u{7b2c}\u{4e5d}\u{7ae0}",
    "1.",
    "2.",
];

pub(super) fn check_word_chapters(found: &Found) {
    assert_eq!(outline(found), ["a", "b", "c", "x", "d", "e", "f", "g"]);
    assert_eq!(labels(found), WORD_MARKS);
    assert_eq!(losses(found), [""; 0]);
}

fn chapters() -> [(&'static str, String); 2] {
    let found = read_rtf(include_bytes!("rtf/word-chapters.rtf"));
    let clip = found.unwrap().unwrap().clip;
    let rtf = String::from_utf8(write_rtf(&clip).unwrap().bytes).unwrap();
    [
        (
            "html/written-chapters.html",
            write_html(&clip).unwrap().text,
        ),
        ("rtf/written-chapters.rtf", rtf),
    ]
}

/// Word has read exactly these files and shown WORD_MARKS. Our own readers accept lists that Word drops.
/// After a change, write them again and let bench/office/word_lists.ps1 show what Word makes of them.
#[test]
fn lists_are_written_as_word_has_read_them() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/clipboard");
    for (name, written) in chapters() {
        let read = std::fs::read_to_string(folder.join(name)).unwrap();
        assert_eq!(
            written.replace("\r\n", "\n"),
            read.replace("\r\n", "\n"),
            "{name}"
        );
        let back = match name.ends_with(".rtf") {
            true => read_rtf(read.as_bytes()),
            false => read_html(&read, None, Culture::default()),
        };
        check_word_chapters(&back.unwrap().unwrap().into());
    }
}

#[test]
#[ignore = "writes the files that Word has to read before the test above may accept them"]
fn write_lists_for_word() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/clipboard");
    for (name, written) in chapters() {
        std::fs::write(folder.join(name), written.replace("\r\n", "\n")).unwrap();
    }
}

/// Long input of one kind must not take time or memory beyond its length.
#[test]
fn repeated_markup_is_read_in_proportion_to_its_length() {
    const COUNT: usize = 40_000;
    let excel = "<html xmlns:x=\"urn:schemas-microsoft-com:office:excel\"><table>";
    let html = [
        "<b>".repeat(COUNT),
        "<p>a".repeat(COUNT),
        "<table><tr><td>a".repeat(COUNT),
        format!("<table><tr>{}", "<td rowspan=0>a".repeat(16_000)),
        format!(
            "{excel}{}",
            "<tr><td style='background:red'>1<td>2".repeat(COUNT)
        ),
        "<ol><li>a".repeat(COUNT),
        "<a href='https://a.example'>a</a> ".repeat(COUNT),
        "<!--".repeat(COUNT),
        "&amp".repeat(COUNT),
        "<i style='a:b;a:b;a:b;color:red'>x</i>".repeat(COUNT),
        format!(
            "<style>{}</style>{}",
            "p{color:red}".repeat(200),
            "<p>a".repeat(2000)
        ),
        "a<br>".repeat(COUNT),
    ];
    let rtf = [
        r"\b a\b0 b".repeat(COUNT),
        r"a\par".repeat(COUNT),
        r"{\f1 a}".repeat(COUNT),
        r"\trowd\cellx900\cellx1800 a\cell b\cell\row".repeat(COUNT),
        r"\trowd\clvmrg\cellx900\clvmgf\cellx1800 a\cell b\cell\row".repeat(COUNT),
        format!(
            r"\trowd{}{}\row",
            r"\cellx9".repeat(COUNT),
            r"a\cell".repeat(COUNT)
        ),
        r"{\field{\*\fldinst HYPERLINK a}{\fldrslt b}}".repeat(COUNT),
        r"{\pntext 1.}a\par\pard b\par".repeat(COUNT / 4),
        format!(r"{{\fonttbl{}}}a", r"{\f7 A;}".repeat(COUNT)),
    ];
    let limit = std::time::Duration::from_secs(20);
    for source in html {
        let started = std::time::Instant::now();
        if let Ok(Some(found)) = read_html(&source, None, Culture::default()) {
            write_html(&found.clip).unwrap();
        }
        assert!(started.elapsed() < limit, "{}", &source[..60]);
    }
    for body in rtf {
        let started = std::time::Instant::now();
        if let Ok(Some(found)) = read_rtf(format!(r"{{\rtf1 {body}}}").as_bytes()) {
            write_rtf(&found.clip).unwrap();
        }
        assert!(started.elapsed() < limit, "{}", &body[..30]);
    }
}

#[test]
fn cells_with_blocks_of_their_own_are_written_with_all_of_them() {
    let source = "<table><tr><td>a<table><tr><td>in</table></td><td>b</td></tr><tr><td colspan=2>c</td></tr></table>";
    let plain = read_html(source, None, Culture::default())
        .unwrap()
        .unwrap();
    let Object::Table(table) = plain.clip.source().model().order().first().map_or_else(
        || panic!(),
        |id| plain.clip.source().model().object(*id).unwrap(),
    ) else {
        panic!()
    };
    let mut model = Model::default();
    let id = model.insert(Object::Table(table.clone())).unwrap();
    model.adopt_cells(id).unwrap();
    let cell = |column| CellAddress {
        table: id,
        row: 0,
        column,
    };
    let first = model.story(cell(1)).unwrap()[0];
    model
        .set_text_format(
            first,
            0..1,
            eoc_model::Format {
                bold: Some(true),
                ..eoc_model::Format::default()
            },
        )
        .unwrap();
    let more = Object::Paragraph("more".into());
    model.insert_in_cell(cell(1), 1, more).unwrap();
    for (found, lost) in both(&clip(model, &[(id, None)])) {
        assert!(lost.is_empty());
        assert_eq!(outline(&found), ["[0,0+1x1=a|0,1+1x1=b\nmore|1,0+1x2=c]"]);
        let Object::Table(table) = found.model().object(found.order[0]).unwrap() else {
            panic!()
        };
        let layout = table.document_layout().unwrap();
        let (_, inner) = &layout.cells[&(0, 0)].nested[0];
        assert_eq!(inner.cell(0, 0).unwrap().text, "in");
        assert_eq!(layout.cells[&(0, 1)].format.bold, Some(true));
    }
}
