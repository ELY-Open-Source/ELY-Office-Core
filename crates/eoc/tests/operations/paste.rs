//! Pastes into other kinds of documents, where the content has to change its form.

use eoc::model::{
    Alignment, CellAddress, CellRange, CellValue, Chart, ChartKind, Clip, ClipContent, ClipPart,
    DrawingAnchor, Format, ListLevel, ListSuffix, Marker, ModelError, NumberFormat, Numbering,
    ObjectId, ParagraphFormat, Series, SheetGraphic, SlideId, SlideRect, Snapshot, Table,
    Transaction,
};
use eoc::table::workbook::table;
use eoc::text::Fonts;
use eoc::{
    Conformance, EditTarget, FileError, FileFormat, OdfVersion, Position, SaveTarget, SelectMode,
    Session,
};

use super::*;

const DOCX: FileFormat = FileFormat::Docx(Conformance::Transitional);
const PPTX: FileFormat = FileFormat::Pptx(Conformance::Transitional);
const XLSX: FileFormat = FileFormat::Xlsx(Conformance::Transitional);

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(std::fs::read(latin()).unwrap().into())
        .unwrap();
    fonts
}

fn made<T>(
    format: FileFormat,
    change: impl FnOnce(&mut Transaction<'_>) -> Result<T, ModelError>,
) -> (Snapshot, T) {
    let mut session = Session::default();
    let id = session.create(format).unwrap();
    let document = session.document(id).unwrap();
    let mut out = None;
    let next = document
        .edit(document.snapshot().unwrap().version(), |tx| {
            out = Some(change(tx)?);
            Ok(())
        })
        .unwrap();
    (next, out.unwrap())
}

/// Three right aligned paragraphs of one list.
fn list() -> (Snapshot, Vec<ObjectId>) {
    let numbering = Numbering {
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
    };
    made(DOCX, |tx| {
        ["a", "b", "c"]
            .map(|text| {
                let id = tx.insert(Object::Paragraph(text.into()))?;
                let mut properties = tx.model().paragraph_properties(id)?.clone();
                properties.flow.numbering = Some(numbering.clone());
                tx.set_paragraph_properties(id, properties)?;
                let format = ParagraphFormat {
                    alignment: Some(Alignment::End),
                    ..tx.model().paragraph_format(id)?
                };
                tx.set_paragraph_format(id, format)?;
                Ok(id)
            })
            .into_iter()
            .collect()
    })
}

/// The paragraphs of a text box, with a star for an entry of a list and `>` for right alignment.
fn shown(snapshot: &Snapshot, id: ObjectId) -> String {
    let text = EditTarget::Object(id).text(snapshot.model()).unwrap();
    let design = snapshot.model().box_design(id).unwrap();
    let lines = text.split('\n').enumerate().map(|(index, line)| {
        let paragraph = design.and_then(|design| design.paragraphs.get(&(index as u32)));
        let listed = paragraph.is_some_and(|p| p.flow.numbering.is_some());
        let right = paragraph.is_some_and(|p| p.alignment == Some(Alignment::End));
        let (star, arrow) = (if listed { "*" } else { "" }, if right { ">" } else { "" });
        format!("{star}{arrow}{line}")
    });
    lines.collect::<Vec<_>>().join("|")
}

/// The copied paragraphs with or without their end, the text box, the caret and the result.
type ListPaste = (&'static [(usize, bool)], &'static str, usize, &'static str);

/// What PowerPoint 16.0.20625 showed for the same pastes between two of its text boxes, on
/// 2027-01-01.
const LISTS: [ListPaste; 26] = [
    (&[(0, false), (1, false), (2, false)], "", 0, "*>a|*>b|*>c"),
    (
        &[(0, false), (1, false), (2, false)],
        "xy",
        0,
        "*>a|*>b|*>cxy",
    ),
    (
        &[(0, false), (1, false), (2, false)],
        "xy",
        1,
        "*>xa|*>b|*>cy",
    ),
    (
        &[(0, false), (1, false), (2, false)],
        "xy",
        2,
        "*>xya|*>b|*>c",
    ),
    (
        &[(0, false), (1, false), (2, false)],
        "xy\nz",
        2,
        "*>xya|*>b|*>c|z",
    ),
    (
        &[(0, false), (1, false), (2, false)],
        "xy\n\nz",
        3,
        "xy|*>a|*>b|*>c|z",
    ),
    (&[(0, true), (1, true)], "xy", 0, "*>a|*>b|xy"),
    (&[(0, true), (1, true)], "xy", 1, "*>xa|*>b|y"),
    (&[(0, true), (1, true)], "xy", 2, "*>xya|*>b"),
    (&[(0, true), (1, true)], "xy\nz", 2, "*>xya|*>b||z"),
    (&[(0, true), (1, true)], "xy\n\nz", 3, "xy|*>a|*>b||z"),
    (&[(1, true)], "", 0, "*>b"),
    (&[(1, true)], "xy", 0, "*>b|xy"),
    (&[(1, true)], "xy", 1, "*>xb|y"),
    (&[(1, true)], "xy", 2, "*>xyb"),
    (&[(1, true)], "xy\nz", 2, "*>xyb||z"),
    (&[(1, true)], "xy\n\nz", 3, "xy|*>b||z"),
    (&[(1, false)], "", 0, "b"),
    (&[(1, false)], "xy", 1, "xby"),
    (&[(1, false)], "xy", 2, "xyb"),
    (&[(1, false)], "xy\nz", 2, "xyb|z"),
    (&[(1, false)], "xy\n\nz", 3, "xy|b|z"),
    (&[(0, false), (1, false)], "xy", 0, "*>a|*>bxy"),
    (&[(0, false), (1, false)], "xy", 1, "*>xa|*>by"),
    (&[(0, false), (1, false)], "xy\nz", 2, "*>xya|*>b|z"),
    (&[(0, false), (1, false)], "xy\n\nz", 3, "xy|*>a|*>b|z"),
];

#[test]
fn lists_keep_their_marks_in_a_text_box_as_in_powerpoint() {
    let (source, ids) = list();
    for (parts, text, at, expected) in LISTS {
        let parts = parts.iter().map(|&(index, whole)| ClipPart {
            object: ids[index],
            bytes: (!whole).then_some(0..1),
        });
        let clip = Clip::new(source.clone(), ClipContent::Body(parts.collect())).unwrap();
        let mut session = Session::default();
        let id = session.create(PPTX).unwrap();
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        let slide = start.model().slides()[0];
        let mut target = None;
        let before = document
            .edit(start.version(), |tx| {
                let drawing = Drawing {
                    left_emu: 0,
                    top_emu: 0,
                    width_emu: 400 * PX,
                    height_emu: 100 * PX,
                    shape: Shape::TextBox(text.into()),
                };
                target = Some(tx.insert_on_slide(slide, drawing)?);
                Ok(())
            })
            .unwrap();
        let target = target.unwrap();
        let mut view = session.attach_view(id, layout(600, 400)).unwrap();
        let caret = (EditTarget::Object(target), Position::Utf8(at));
        session
            .select_text(
                &mut view,
                before.version(),
                caret.0,
                caret.1,
                SelectMode::Replace,
            )
            .unwrap();
        let next = session
            .paste_clip(
                &mut view,
                before.version(),
                &clip,
                Some(slide),
                (&mut fonts(), "Bild", &|| false),
            )
            .unwrap()
            .snapshot;
        assert_eq!(shown(&next, target), expected, "{text:?} at {at}");
        let undone = document.undo(next.version()).unwrap();
        assert_eq!(undone.content_id(), before.content_id());
    }
}

struct Diagram {
    source: Snapshot,
    slide: SlideId,
    box_id: ObjectId,
    circle: ObjectId,
    line: ObjectId,
    chart: ObjectId,
}

/// Two joined shapes and a chart whose left edge lies outside the slide.
fn diagram() -> Diagram {
    let (source, (slide, ids)) = made(PPTX, |tx| {
        let slide = tx.model().slides()[0];
        let shape = |left: i64, top: i64, shape| Drawing {
            left_emu: left * PX as i64,
            top_emu: top * PX as i64,
            width_emu: 100 * PX,
            height_emu: 50 * PX,
            shape,
        };
        let text = tx.insert_on_slide(slide, shape(100, 100, Shape::TextBox("start".into())))?;
        let circle = tx.insert_on_slide(slide, shape(300, 100, Shape::Ellipse))?;
        let line = Shape::Connector {
            start: text,
            end: circle,
        };
        let line = tx.insert_on_slide(slide, shape(200, 125, line))?;
        let mut cells = Table::new(2, 1).map_err(|_| ModelError::InternalError)?;
        for row in 0..2 {
            let value = CellValue::Number(f64::from(row + 1));
            cells
                .set_value(row, 0, value)
                .map_err(|_| ModelError::InternalError)?;
        }
        let data = tx.insert(Object::Table(cells))?;
        let values = CellRange {
            table: data,
            first_row: 0,
            first_column: 0,
            row_count: 2,
            column_count: 1,
        };
        let series = Series::new("units".into(), ChartKind::Column, values);
        let chart = Chart::new("sales".into(), vec![series]);
        let place = SlideRect {
            left_emu: -(50 * PX as i64),
            top_emu: 200 * PX as i64,
            width_emu: 300 * PX,
            height_emu: 200 * PX,
        };
        let chart = tx.insert_slide_structure(slide, place, Object::Chart(chart))?;
        Ok((slide, [text, circle, line, chart]))
    });
    let [box_id, circle, line, chart] = ids;
    Diagram {
        source,
        slide,
        box_id,
        circle,
        line,
        chart,
    }
}

/// Pastes slide objects behind the word "x" of a text or into the cell C5 of a sheet.
fn paste(
    format: FileFormat,
    diagram: &Diagram,
    objects: &[ObjectId],
) -> Result<(Snapshot, usize, Vec<u8>), FileError> {
    let content = ClipContent::Objects {
        slide: diagram.slide,
        objects: objects.to_vec(),
    };
    let clip = Clip::new(diagram.source.clone(), content)?;
    let mut session = Session::default();
    let id = session.create(format)?;
    let document = session.document(id)?;
    let mut before = document.snapshot()?;
    let mut view = session.attach_view(id, layout(600, 400)).unwrap();
    if matches!(format, FileFormat::Docx(_) | FileFormat::Odt(_)) {
        let mut text = None;
        before = document.edit(before.version(), |tx| {
            text = Some(tx.insert(Object::Paragraph("x".into()))?);
            Ok(())
        })?;
        let caret = EditTarget::Object(text.unwrap());
        let at = Position::Utf8(1);
        session.select_text(&mut view, before.version(), caret, at, SelectMode::Replace)?;
    } else {
        let cell = EditTarget::Cell(CellAddress {
            table: before.model().order()[0],
            row: 4,
            column: 2,
        });
        session.select_target(&mut view, before.version(), cell, SelectMode::Replace)?;
    }
    let fonts = (&mut fonts(), "图片", &(|| false) as &dyn Fn() -> bool);
    let pasted = session.paste_clip(&mut view, before.version(), &clip, None, fonts)?;
    let file = session.encode(&pasted.snapshot, SaveTarget::NewFile)?;
    let mut again = Session::default();
    let id = again.open_bytes(&file)?;
    let read = again.document(id)?.snapshot()?;
    Ok((read, pasted.left_out, file))
}

/// The color of the middle of a picture, and how much of its edge is clear.
fn look(picture: &eoc::model::Picture) -> ([u8; 4], bool) {
    let image = image::load_from_memory(picture.data.bytes())
        .unwrap()
        .into_rgba8();
    let (width, height) = image.dimensions();
    (
        image.get_pixel(width / 2, height / 2).0,
        image.get_pixel(0, 0).0[3] == 0,
    )
}

#[test]
fn joined_shapes_and_charts_arrive_in_text_as_pictures_of_their_size() {
    let diagram = diagram();
    for format in [DOCX, FileFormat::Odt(OdfVersion::V1_4)] {
        let all = [diagram.box_id, diagram.circle, diagram.line];
        let (read, left_out, _) = paste(format, &diagram, &all).unwrap();
        assert_eq!(left_out, 0);
        let pictures = |read: &Snapshot| -> Vec<Drawing> {
            let model = read.model();
            let found = model
                .order()
                .iter()
                .filter_map(|&id| match model.object(id) {
                    Ok(Object::Drawing(drawing)) => Some(drawing.clone()),
                    _ => None,
                });
            found.collect()
        };
        let [drawing] = &pictures(&read)[..] else {
            panic!("{format:?}")
        };
        let Shape::Picture(picture) = &drawing.shape else {
            panic!("{format:?}")
        };
        assert_eq!(picture.alt_text, "start");
        // Both shapes with the gap between them, and the strokes around.
        let near = |a: u64, b: u64| a.abs_diff(b) < 6 * PX;
        assert!(near(drawing.width_emu, 300 * PX), "{}", drawing.width_emu);
        assert!(near(drawing.height_emu, 50 * PX), "{}", drawing.height_emu);
        assert!(look(picture).1, "the ground around the shapes is clear");

        let (read, _, _) = paste(format, &diagram, &[diagram.chart]).unwrap();
        let [drawing] = &pictures(&read)[..] else {
            panic!("{format:?}")
        };
        let Shape::Picture(picture) = &drawing.shape else {
            panic!("{format:?}")
        };
        // Nothing is cut off where the chart leaves the slide.
        assert!(near(drawing.width_emu, 300 * PX), "{}", drawing.width_emu);
        assert!(near(drawing.height_emu, 200 * PX), "{}", drawing.height_emu);
        assert_eq!(picture.alt_text, "sales");
    }
}

#[test]
fn pictures_and_charts_lie_above_the_cells_of_a_workbook() {
    let diagram = diagram();
    for format in [XLSX, FileFormat::Xlsx(Conformance::Strict)] {
        let (read, left_out, file) =
            paste(format, &diagram, &[diagram.chart, diagram.box_id]).unwrap();
        assert_eq!(left_out, 0);
        let sheet = read.model().order()[0];
        let cells = table(read.model(), sheet).unwrap();
        assert_eq!(cells.value(4, 2), CellValue::Text("start".into()));
        let [drawing] = cells.drawings() else {
            panic!("{:?}", cells.drawings())
        };
        assert_eq!((&*drawing.name, &*drawing.alt_text), ("图片 1", "sales"));
        assert!(!drawing.partial && drawing.printed);
        // The box lies 150 px to the right of the chart and 100 px above it, so the chart is lower.
        let DrawingAnchor::Cell { from, size } = drawing.anchor else {
            panic!("{:?}", drawing.anchor)
        };
        assert_eq!((from.column, from.row), (2, 9));
        assert!(size[0].abs_diff(300 * PX) < 6 * PX);
        let SheetGraphic::Shapes { items, .. } = &drawing.graphic else {
            panic!("a picture")
        };
        assert!(matches!(items[0].0.shape, Shape::Picture(_)));

        // A later save leaves it as it is, and one more picture gets a place of its own.
        let mut session = Session::default();
        let id = session.open_bytes(&file).unwrap();
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        let mut view = session.attach_view(id, layout(600, 400)).unwrap();
        let sheet = start.model().order()[0];
        let cell = EditTarget::Cell(CellAddress {
            table: sheet,
            row: 0,
            column: 0,
        });
        session
            .select_target(&mut view, start.version(), cell, SelectMode::Replace)
            .unwrap();
        let content = ClipContent::Objects {
            slide: diagram.slide,
            objects: vec![diagram.circle],
        };
        let clip = Clip::new(diagram.source.clone(), content).unwrap();
        let next = session
            .paste_clip(
                &mut view,
                start.version(),
                &clip,
                None,
                (&mut fonts(), "Bild", &|| false),
            )
            .unwrap()
            .snapshot;
        let file = session.encode(&next, SaveTarget::NewFile).unwrap();
        let mut again = Session::default();
        let id = again.open_bytes(&file).unwrap();
        let read = again.document(id).unwrap().snapshot().unwrap();
        let expected = table(next.model(), sheet).unwrap().drawings().to_vec();
        let found = table(read.model(), read.model().order()[0]).unwrap();
        assert_eq!(found.drawings(), expected);
        assert_eq!(found.drawings().len(), 2);
        assert_eq!(found.drawings()[1].name, "Bild 2");
    }
}

#[test]
fn a_format_without_room_for_pictures_says_so() {
    let diagram = diagram();
    let ods = FileFormat::Ods(OdfVersion::V1_4);
    assert!(matches!(
        paste(ods, &diagram, &[diagram.chart]),
        Err(FileError::Unrepresentable)
    ));
    let both = [diagram.chart, diagram.box_id];
    let (read, left_out, _) = paste(ods, &diagram, &both).unwrap();
    assert_eq!(left_out, 1);
    let sheet = table(read.model(), read.model().order()[0]).unwrap();
    assert_eq!(sheet.value(4, 2), CellValue::Text("start".into()));
}
