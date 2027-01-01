//! A desk that keeps its picture of a slide shows the same as one that draws it for the first time.

use eoc::desk::{Basis, Clipboard, Command, Desk, Request};
use eoc::model::{
    CellRange, CellValue, Chart, ChartKind, DocumentId, Drawing, DrawingStyle, Fill, Format,
    ModelError, Object, ObjectId, Series, Shape, SlideId, SlideObjectSettings, SlideRect,
    SlideSize, Style, Table, Transaction,
};
use eoc::render::Viewport;
use eoc::{EditTarget, Session};

use super::{PX, latin, layout};

const WINDOW: (u32, u32) = (620, 340);

fn rect(left: u64, top: u64, width: u64, height: u64) -> SlideRect {
    SlideRect {
        left_emu: (left * PX) as i64,
        top_emu: (top * PX) as i64,
        width_emu: width * PX,
        height_emu: height * PX,
    }
}

fn drawing(at: SlideRect, shape: Shape) -> Drawing {
    Drawing {
        left_emu: at.left_emu,
        top_emu: at.top_emu,
        width_emu: at.width_emu,
        height_emu: at.height_emu,
        shape,
    }
}

fn desk(session: &Session<'_>, id: DocumentId) -> Desk {
    let mut desk = Desk::default();
    desk.add_font(std::fs::read(latin()).unwrap().into())
        .unwrap();
    let viewport = Viewport::new(WINDOW.0, WINDOW.1, 1., 1.).unwrap();
    for command in [
        Command::AttachView(layout(600, 320)),
        Command::SetViewport(viewport),
    ] {
        let request = Request {
            basis: Basis::revision(0),
            view: Some(1),
            command,
        };
        desk.apply(session, id, &mut Clipboard::default(), &request, &|| false)
            .unwrap();
    }
    desk
}

fn paint(desk: &mut Desk, session: &Session<'_>, id: DocumentId) -> Vec<u8> {
    let mut pixels = vec![0; (WINDOW.0 * WINDOW.1 * 4) as usize];
    desk.paint(session, id, 1, &mut pixels, &|| false).unwrap();
    pixels
}

struct Parts {
    slide: SlideId,
    words: ObjectId,
    /// Off every slide. Only the chart shows it.
    data: ObjectId,
    chart: ObjectId,
    grid: ObjectId,
    member: ObjectId,
    group: ObjectId,
    cover: ObjectId,
}

type Edit = fn(&mut Transaction<'_>, &Parts) -> Result<(), ModelError>;

fn set(tx: &mut Transaction<'_>, id: ObjectId, value: CellValue) -> Result<(), ModelError> {
    let Object::Table(table) = tx.model().object(id)? else {
        return Err(ModelError::MissingObject(id));
    };
    let mut table = table.clone();
    table.set_value(1, 1, value).unwrap();
    tx.replace(id, Object::Table(table))
}

fn shift(tx: &mut Transaction<'_>, id: ObjectId) -> Result<(), ModelError> {
    let Object::Drawing(drawing) = tx.model().object(id)? else {
        return Err(ModelError::MissingObject(id));
    };
    let mut moved = drawing.clone();
    moved.left_emu += 9 * PX as i64;
    moved.width_emu -= 20 * PX;
    tx.replace(id, Object::Drawing(moved))
}

fn hide(tx: &mut Transaction<'_>, id: ObjectId, hidden: bool) -> Result<(), ModelError> {
    let settings = SlideObjectSettings {
        hidden,
        ..SlideObjectSettings::default()
    };
    tx.set_slide_object_settings(id, settings)
}

fn fill(tx: &mut Transaction<'_>, id: ObjectId, rgba: [u8; 4]) -> Result<(), ModelError> {
    let style = DrawingStyle {
        fill: Some(Fill::Solid(rgba)),
        ..DrawingStyle::default()
    };
    tx.set_drawing_style(id, style)
}

const EDITS: [(&str, Edit); 14] = [
    ("type", |tx, parts| {
        tx.replace_utf8(EditTarget::Object(parts.words), &[(1..1, "W")])
    }),
    ("overflow", |tx, parts| {
        let long = "one two three ".repeat(20);
        tx.replace_utf8(EditTarget::Object(parts.words), &[(1..1, &long)])
    }),
    ("chart data", |tx, parts| {
        set(tx, parts.data, CellValue::Number(9.))
    }),
    ("table cell", |tx, parts| {
        set(tx, parts.grid, CellValue::Text("cell".into()))
    }),
    ("table place", |tx, parts| {
        tx.set_slide_frame(parts.grid, rect(30, 180, 180, 60))
    }),
    ("member", |tx, parts| shift(tx, parts.member)),
    ("member color", |tx, parts| {
        fill(tx, parts.member, [200, 10, 10, 255])
    }),
    ("clear cover", |tx, parts| {
        fill(tx, parts.cover, [10, 10, 200, 90])
    }),
    ("hide", |tx, parts| hide(tx, parts.cover, true)),
    ("show", |tx, parts| hide(tx, parts.cover, false)),
    ("order", |tx, parts| {
        let first = tx.model().slide_layers(parts.slide)?[0].id;
        let order = tx.model().order();
        let at = order.iter().position(|&id| id == first).unwrap();
        tx.move_to(parts.cover, at)
    }),
    ("style", |tx, parts| {
        let format = Format {
            color_rgb: Some([0, 150, 0]),
            ..Format::default()
        };
        let style = tx.insert_style(Style {
            parent: None,
            format,
        })?;
        tx.set_style(parts.words, Some(style))
    }),
    ("remove", |tx, parts| tx.remove(parts.chart).map(drop)),
    ("group opacity", |tx, parts| {
        let style = DrawingStyle {
            angle: 10 * 60_000,
            ..DrawingStyle::default()
        };
        tx.set_drawing_style(parts.group, style)
    }),
];

#[test]
fn a_kept_slide_picture_follows_every_change_that_reaches_it() {
    let mut model = eoc::model::Model::default();
    let slide = model.begin_slide().unwrap();
    model
        .set_slide_size(SlideSize {
            width_emu: 600 * PX,
            height_emu: 320 * PX,
        })
        .unwrap();
    let mut data = Table::new(4, 2).unwrap();
    for row in 1..4 {
        let number = CellValue::Number(f64::from(row) * 2.);
        data.set_value(row, 1, number).unwrap();
    }
    let data = model.insert(Object::Table(data)).unwrap();
    let text = Shape::TextBox("EOC".into());
    let words = model
        .insert_on_slide(slide, drawing(rect(10, 10, 200, 40), text))
        .unwrap();
    let range = CellRange {
        table: data,
        first_row: 1,
        first_column: 1,
        row_count: 3,
        column_count: 1,
    };
    let series = Series::new(String::new(), ChartKind::Column, range);
    let chart = Object::Chart(Chart::new(String::new(), vec![series]));
    let chart = model
        .insert_slide_structure(slide, rect(300, 20, 280, 180), chart)
        .unwrap();
    let grid = Object::Table(Table::new(2, 2).unwrap());
    let grid = model
        .insert_slide_structure(slide, rect(20, 200, 180, 60), grid)
        .unwrap();
    let mut add = |at, shape| model.insert_on_slide(slide, drawing(at, shape)).unwrap();
    let member = add(rect(230, 220, 60, 40), Shape::Rectangle);
    let other = add(rect(320, 240, 60, 40), Shape::Ellipse);
    let group = Shape::Group(vec![member, other]);
    let group = add(rect(230, 220, 150, 60), group);
    let cover = add(rect(100, 30, 280, 200), Shape::Ellipse);
    let parts = Parts {
        slide,
        words,
        data,
        chart,
        grid,
        member,
        group,
        cover,
    };
    let mut session = Session::default();
    let id = session.add_document(model, None).unwrap();
    let mut kept = desk(&session, id);
    let mut last = paint(&mut kept, &session, id);
    let mut compare = |session: &Session<'_>, name: &str| {
        let next = paint(&mut kept, session, id);
        assert!(next != last, "{name} shows nothing");
        let fresh = paint(&mut desk(session, id), session, id);
        let first = next.iter().zip(&fresh).position(|(a, b)| a != b);
        let place = first.map(|at| (at as u32 / 4 % WINDOW.0, at as u32 / 4 / WINDOW.0));
        assert_eq!(place, None, "{name}");
        last = next;
    };
    for (name, edit) in EDITS {
        let document = session.document(id).unwrap();
        let version = document.snapshot().unwrap().version();
        document.edit(version, |tx| edit(tx, &parts)).unwrap();
        compare(&session, name);
    }
    for (name, _) in EDITS.iter().rev() {
        let document = session.document(id).unwrap();
        let version = document.snapshot().unwrap().version();
        document.undo(version).unwrap();
        compare(&session, name);
    }
}
