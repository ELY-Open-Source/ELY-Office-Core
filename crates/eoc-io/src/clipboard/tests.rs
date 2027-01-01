//! What the tests of both formats look at, and fragments that either format has to survive.

use eoc_model::{
    Alignment, BoxDesign, BoxParagraph, CellValue, Clip, ClipContent, Document, Drawing, Location,
    Marker, Model, NumberFormat, Object, ObjectId, Shape,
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
        if lost.is_empty() {
            assert_eq!(labels(&html), labels(&first), "{format:?}");
        } else {
            assert_eq!(lost[0].effect, ConversionEffect::Rewrite);
        }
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
