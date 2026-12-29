use std::io::{Cursor, Write};
use std::num::{NonZeroU32, NonZeroU64};

use eoc::SemanticAction::{Focus, ReplaceText, SelectText};
use eoc::SemanticId::{Document, Slide, Target};
use eoc::model::{
    CalculatedValue::{Error, Number, Text},
    Cell, CellAddress, CellRange, Chart, Crop, DiagnosticKind, Drawing, Equation, Location, Model,
    ModelError, Object, ObjectId, ParagraphFormat, Picture, PictureData, Shape, Table,
};
use eoc::render::{
    DevicePoint, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX, Overlay, Point, Rect,
    RenderError::{self, InvalidGeometry, StaleFrame},
    Target as Hit, Viewport,
};
use eoc::{
    Boundary, CellValue, EditTarget, FileError, FileFormat, Layout, OdfVersion, Position, Role,
    SelectMode, SemanticId, Semantics, Session, TextRange, View,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const LAYOUT: Layout = Layout {
    content_width_emu: NonZeroU64::new(914_400).unwrap(),
    content_height_emu: NonZeroU64::new(685_800).unwrap(),
};

fn open(model: Model) -> Result<(Session<'static>, View), ModelError> {
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let view = session.attach_view(id, LAYOUT)?;
    Ok((session, view))
}

fn frame(
    session: &Session<'_>,
    view: &mut View,
    draws: &[Draw],
) -> Result<DisplayList, RenderError> {
    let viewport =
        Viewport::new(32, 24, 1.25, 1.6)?.with_scroll(Point::from_logical_px(2., 1.)?)?;
    session.frame(view, viewport, draws)
}

fn rect(x: i64, y: i64, width: u64, height: u64) -> Rect {
    Rect::from_emu(
        x * EMU_PER_LOGICAL_PX,
        y * EMU_PER_LOGICAL_PX,
        width * EMU_PER_LOGICAL_PX as u64,
        height * EMU_PER_LOGICAL_PX as u64,
    )
    .unwrap()
}

fn area(x: u32, y: u32, width: u32, height: u32) -> DeviceRect {
    DeviceRect {
        x,
        y,
        width,
        height,
    }
}

fn ids(tree: &Semantics) -> Vec<SemanticId> {
    tree.nodes.iter().map(|node| node.id).collect()
}

fn point(utf8: usize, utf16: usize, grapheme: usize) -> Boundary {
    Boundary {
        utf8,
        utf16,
        grapheme,
    }
}

#[test]
fn heading_ranges_preserve_graphemes_and_the_direction_of_each_selection() -> Result<(), RenderError>
{
    let mut model = Model::default();
    let text = "中e\u{301}👩\u{200d}🔬ع\u{64e}z";
    let id = model.insert(Object::Paragraph(text.into()))?;
    let level = NonZeroU32::new(2).unwrap();
    model.set_paragraph_format(
        id,
        ParagraphFormat {
            heading_level: Some(level),
            ..Default::default()
        },
    )?;
    let heading = EditTarget::Object(id);
    let body = EditTarget::Object(model.insert(Object::Paragraph("9".into()))?);
    let (session, mut view) = open(model)?;
    view.set_focused(true);
    let initial = frame(&session, &mut view, &[])?;
    let root = Document(view.document());
    let tree = session.semantics(&view, &initial, &[])?;
    assert_eq!(ids(&tree), [root, Target(heading), Target(body)]);
    assert_eq!(tree.nodes[0].role, Role::Document);
    assert_eq!(tree.nodes[0].parent, None);
    assert_eq!(tree.nodes[0].bounds, [area(0, 0, 32, 24)]);
    assert!(tree.nodes[0].focused);
    assert!(tree.nodes[0].actions.is_empty());
    assert!(tree.selection.is_empty());

    let v = initial.key().version;
    session.select_text(&mut view, v, body, Position::Utf8(0), SelectMode::Replace)?;
    session.select_text(&mut view, v, heading, Position::Utf16(10), SelectMode::Add)?;
    session.select_text(&mut view, v, heading, Position::Utf8(3), SelectMode::Extend)?;
    assert_eq!(
        session.semantics(&view, &initial, &[]).unwrap_err(),
        StaleFrame
    );
    let current = frame(&session, &mut view, &[])?;
    let lines = [
        (heading, rect(0, 2, 6, 3)),
        (heading, rect(4, 9, 22, 7)),
        (heading, rect(30, 12, 5, 2)),
    ];
    let tree = session.semantics(&view, &current, &lines)?;
    assert_eq!(tree.frame, current.key());
    assert_eq!(ids(&tree), [root, Target(heading), Target(body)]);
    let title = &tree.nodes[1];
    assert_eq!(title.parent, Some(root));
    assert_eq!(title.role, Role::Heading(level));
    assert_eq!(title.name, text);
    assert_eq!(title.actions, [Focus, SelectText, ReplaceText]);
    assert_eq!(title.bounds, [area(0, 2, 8, 6), area(4, 16, 28, 8)]);
    assert!(title.selected && title.focused);
    assert!(!tree.nodes[0].focused);
    let paragraph = &tree.nodes[2];
    assert_eq!(paragraph.parent, Some(root));
    assert_eq!(paragraph.role, Role::Paragraph);
    assert!(paragraph.selected && !paragraph.focused);
    assert!(paragraph.bounds.is_empty());
    let start = point(0, 0, 0);
    assert_eq!(
        title.text,
        Some(TextRange {
            target: heading,
            anchor: start,
            focus: point(22, 11, 5)
        })
    );
    assert_eq!(
        tree.selection,
        [
            TextRange {
                target: body,
                anchor: start,
                focus: start
            },
            TextRange {
                target: heading,
                anchor: point(21, 10, 4),
                focus: point(3, 1, 1)
            },
        ]
    );
    view.set_focused(false);
    assert_eq!(
        session.semantics(&view, &current, &[]).unwrap_err(),
        StaleFrame
    );
    let blurred = frame(&session, &mut view, &[])?;
    let after = session.semantics(&view, &blurred, &lines)?;
    assert!(after.nodes.iter().all(|n| !n.focused));
    assert!(after.nodes[1..].iter().all(|n| n.selected));
    assert_eq!(after.selection, tree.selection);
    Ok(())
}

#[test]
fn read_only_documents_allow_focus_and_text_selection_without_replacement() -> Result<(), FileError>
{
    let mut session = Session::default();
    let blank = session.create(FileFormat::Odt(OdfVersion::V1_4))?;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for path in ["mimetype", "META-INF/manifest.xml", "content.xml"] {
        zip.start_file(path, stored)?;
        zip.write_all(session.part(blank, path)?)?;
    }
    zip.start_file("META-INF/documentsignatures.xml", stored)?;
    zip.write_all(br#"<document-signatures xmlns="urn:oasis:names:tc:opendocument:xmlns:digitalsignature:1.0"/>"#)?;
    let id = session.open_bytes(&zip.finish()?.into_inner())?;
    let doc = session.document(id)?;
    assert!(doc.is_read_only());
    let before = doc.snapshot()?;
    let target = EditTarget::Object(before.model().order()[0]);
    let mut view = session.attach_view(id, LAYOUT)?;
    let initial = frame(&session, &mut view, &[]).unwrap();
    session
        .focus_target(&mut view, initial.key(), target)
        .unwrap();
    session.select_text(
        &mut view,
        before.version(),
        target,
        Position::Utf8(0),
        SelectMode::Replace,
    )?;
    let current = frame(&session, &mut view, &[]).unwrap();
    let tree = session.semantics(&view, &current, &[]).unwrap();
    let node = &tree.nodes[1];
    assert_eq!(node.id, Target(target));
    assert_eq!(node.role, Role::Paragraph);
    assert_eq!(node.actions, [Focus, SelectText]);
    assert!(node.selected && node.focused);
    assert_eq!(tree.selection, [node.text.unwrap()]);
    assert_eq!(
        session.type_text(&mut view, before.version(), "9").err(),
        Some(ModelError::ReadOnly)
    );
    assert_eq!(doc.snapshot()?.version(), before.version());
    Ok(())
}

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn single(at: CellAddress) -> CellRange {
    CellRange {
        table: at.table,
        first_row: at.row,
        first_column: at.column,
        row_count: 1,
        column_count: 1,
    }
}

#[test]
fn sparse_table_includes_the_empty_current_cell_and_only_the_merged_anchor()
-> Result<(), RenderError> {
    let mut model = Model::default();
    let mut grid = Table::new(1_048_576, 16_384).unwrap();
    grid.set(
        2,
        1,
        Cell {
            text: "9".into(),
            row_span: 2,
            column_span: 3,
            style: None,
        },
    )
    .unwrap();
    let id = model.insert(Object::Table(grid))?;
    let covered = cell(id, 3, 3);
    model.report(
        DiagnosticKind::ProtectedRegion,
        Location::Cells(single(covered)),
    )?;
    let anchor = EditTarget::Cell(cell(id, 2, 1));
    let visible = EditTarget::Cell(cell(id, 0, 4));
    let current = EditTarget::Cell(cell(id, 1_048_575, 16_383));
    let table = Target(EditTarget::Object(id));
    let (session, mut view) = open(model)?;
    let old = frame(&session, &mut view, &[])?;
    session.focus_target(&mut view, old.key(), current)?;
    assert_eq!(
        session.focus_target(&mut view, old.key(), visible),
        Err(StaleFrame)
    );
    let list = frame(&session, &mut view, &[])?;
    let layout = [(anchor, rect(3, 5, 12, 6)), (visible, rect(15, 1, 3, 4))];
    let tree = session.semantics(&view, &list, &layout)?;
    assert_eq!(
        ids(&tree),
        [
            Document(view.document()),
            table,
            Target(visible),
            Target(anchor),
            Target(current)
        ]
    );
    assert_eq!(
        tree.nodes[1].role,
        Role::Table {
            rows: 1_048_576,
            columns: 16_384
        }
    );
    assert_eq!(tree.nodes[1].actions, [Focus]);
    assert!(tree.nodes[2..].iter().all(|n| n.parent == Some(table)));
    assert_eq!(tree.nodes[2].bounds, [area(26, 0, 6, 8)]);
    let merged = &tree.nodes[3];
    assert_eq!(
        merged.role,
        Role::Cell {
            rows: 2,
            columns: 3
        }
    );
    assert_eq!(merged.name, "9");
    assert_eq!(merged.bounds, [area(2, 8, 24, 12)]);
    assert_eq!(merged.actions, [Focus, SelectText]);
    let empty = &tree.nodes[4];
    assert_eq!(
        empty.role,
        Role::Cell {
            rows: 1,
            columns: 1
        }
    );
    assert!(empty.name.is_empty() && empty.value.is_none() && empty.bounds.is_empty());
    assert_eq!(empty.text.unwrap().bytes(), 0..0);
    assert_eq!(empty.actions, [Focus, SelectText, ReplaceText]);
    assert!(empty.selected && empty.focused);
    assert!(tree.nodes[..4].iter().all(|n| !n.selected && !n.focused));
    assert!(tree.selection.is_empty());
    let invalid = RenderError::Model(ModelError::InvalidCell(covered));
    assert_eq!(
        session.focus_target(&mut view, list.key(), EditTarget::Cell(covered)),
        Err(invalid)
    );
    assert_eq!(
        session
            .semantics(&view, &list, &[(EditTarget::Cell(covered), layout[0].1)])
            .unwrap_err(),
        invalid
    );
    assert_eq!(view.selected_targets(), [current]);
    session.focus_target(&mut view, list.key(), anchor)?;
    let next = frame(&session, &mut view, &[])?;
    let focused = session.semantics(&view, &next, &layout)?;
    assert_eq!(
        ids(&focused),
        [
            Document(view.document()),
            table,
            Target(visible),
            Target(anchor)
        ]
    );
    assert!(focused.nodes[3].focused);
    assert_eq!(next.key().version, old.key().version);
    Ok(())
}

#[test]
fn formula_errors_keep_their_type_and_source_even_when_the_value_is_unchanged()
-> Result<(), RenderError> {
    let mut model = Model::default();
    let mut grid = Table::new(1, 3).unwrap();
    for column in 0..3 {
        grid.set(
            0,
            column,
            Cell {
                text: "#DIV/0!".into(),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let id = model.insert(Object::Table(grid))?;
    let a = cell(id, 0, 0);
    let b = cell(id, 0, 1);
    let error = Error("#DIV/0!".into());
    let text = Text("#DIV/0!".into());
    model.record_formula_cache(single(a), Some(error.clone()))?;
    model.record_formula_cache(single(b), Some(text.clone()))?;
    let (session, mut view) = open(model)?;
    let doc = session.document(view.document())?;
    let initial = frame(&session, &mut view, &[])?;
    let cached = session.semantics(&view, &initial, &[])?;
    assert_eq!(cached.nodes[2].id, Target(EditTarget::Cell(a)));
    assert_eq!(cached.nodes[3].id, Target(EditTarget::Cell(b)));
    assert_eq!(
        cached.nodes[2].value,
        Some(CellValue::Cached(error.clone()))
    );
    assert_eq!(cached.nodes[3].value, Some(CellValue::Cached(text)));
    assert_eq!(cached.nodes[4].value, None);
    assert_eq!(cached.nodes[2].actions, [Focus, SelectText]);
    assert_eq!(cached.nodes[4].actions, [Focus, SelectText, ReplaceText]);

    let ticket = doc.begin_calculation(initial.key().version)?;
    let update = doc.publish_calculation(ticket, [(a, error.clone()), (b, Number(42.))])?;
    assert_eq!(
        session.semantics(&view, &initial, &[]).unwrap_err(),
        StaleFrame
    );
    let current = frame(&session, &mut view, &[])?;
    let fresh = session.semantics(&view, &current, &[])?;
    assert_eq!(fresh.frame.version, update.version());
    assert_eq!(fresh.nodes[2].value, Some(CellValue::Calculated(error)));
    assert_eq!(
        fresh.nodes[3].value,
        Some(CellValue::Calculated(Number(42.)))
    );
    assert_eq!(fresh.nodes[4].value, None);

    let next = doc.begin_calculation(update.version())?;
    let new_error = Error("#N/A".into());
    let revised = doc.publish_calculation(next, [(a, new_error.clone())])?;
    let latest = frame(&session, &mut view, &[])?;
    let result = session.semantics(&view, &latest, &[])?;
    assert_eq!(
        result.nodes[2].value,
        Some(CellValue::Calculated(new_error))
    );
    assert_eq!(result.nodes[3].value, fresh.nodes[3].value);
    doc.invalidate_external(revised.version())?;
    let invalidated = frame(&session, &mut view, &[])?;
    let fallback = session.semantics(&view, &invalidated, &[])?;
    assert_eq!(fallback.nodes[2].value, cached.nodes[2].value);
    assert_eq!(fallback.nodes[3].value, cached.nodes[3].value);
    Ok(())
}

fn drawing(shape: Shape) -> Object {
    Object::Drawing(Drawing {
        left_emu: 4 * EMU_PER_LOGICAL_PX,
        top_emu: 3 * EMU_PER_LOGICAL_PX,
        width_emu: 8 * EMU_PER_LOGICAL_PX as u64,
        height_emu: 4 * EMU_PER_LOGICAL_PX as u64,
        shape,
    })
}

fn object(id: ObjectId) -> SemanticId {
    Target(EditTarget::Object(id))
}

#[test]
fn reading_order_tracks_blank_slides_and_reordered_objects_by_id() -> Result<(), RenderError> {
    const SVG: &[u8] =
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="4096" height="2160"><circle r="1"/></svg>"#;
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let image = model.insert(drawing(Shape::Picture(Picture {
        data: PictureData::new(SVG.into(), 4096, 2160)?,
        crop: Crop::default(),
        alt_text: "27".into(),
    })))?;
    let label = model.insert(drawing(Shape::TextBox("9".into())))?;
    let link = model.insert(drawing(Shape::Connector {
        start: image,
        end: label,
    }))?;
    let blank = model.begin_slide()?;
    let last = model.begin_slide()?;
    let chart = model.insert(Object::Chart(Chart {
        title: "2".into(),
        series: vec![],
    }))?;
    let equation = model.insert(Object::Equation(Equation::Atom("1".into())))?;
    let (session, mut view) = open(model)?;
    let root = Document(view.document());
    let doc = session.document(view.document())?;
    let initial = frame(&session, &mut view, &[])?;
    let picture = EditTarget::Object(image);
    session.focus_target(&mut view, initial.key(), picture)?;
    let list = frame(&session, &mut view, &[])?;
    let layout = [
        (EditTarget::Object(label), rect(6, 5, 4, 2)),
        (picture, rect(4, 3, 8, 4)),
    ];
    let tree = session.semantics(&view, &list, &layout)?;
    assert_eq!(
        ids(&tree),
        [
            root,
            Slide(first),
            object(image),
            object(label),
            object(link),
            Slide(blank),
            Slide(last),
            object(chart),
            object(equation),
        ]
    );
    for i in [1, 5, 6] {
        assert_eq!(tree.nodes[i].parent, Some(root));
        assert_eq!(tree.nodes[i].role, Role::Slide);
    }
    assert!(
        tree.nodes[2..5]
            .iter()
            .all(|n| n.parent == Some(Slide(first)))
    );
    assert!(
        tree.nodes[7..]
            .iter()
            .all(|n| n.parent == Some(Slide(last)))
    );
    let photo = &tree.nodes[2];
    assert_eq!(photo.role, Role::Image);
    assert_eq!(photo.name, "27");
    assert_eq!(photo.text, None);
    assert_eq!(photo.bounds, [area(4, 4, 16, 8)]);
    assert!(photo.selected && photo.focused);
    let caption = &tree.nodes[3];
    assert_eq!(caption.role, Role::TextBox);
    assert_eq!(caption.name, "9");
    assert_eq!(caption.text.unwrap().bytes(), 0..1);
    assert_eq!(caption.actions, [Focus, SelectText, ReplaceText]);
    assert_eq!(tree.nodes[4].role, Role::Connector);
    assert_eq!(tree.nodes[7].role, Role::Chart);
    assert_eq!(tree.nodes[7].name, "2");
    assert_eq!(tree.nodes[8].role, Role::Equation);
    for i in [2, 4, 7, 8] {
        assert_eq!(tree.nodes[i].actions, [Focus]);
        assert!(tree.nodes[i].text.is_none());
    }

    let moved = doc.edit(list.key().version, |tx| {
        tx.move_to(label, 0)?;
        tx.move_slide(first, 2)
    })?;
    assert_eq!(
        session.semantics(&view, &list, &layout).unwrap_err(),
        StaleFrame
    );
    let updated = frame(&session, &mut view, &[])?;
    let after = session.semantics(&view, &updated, &layout)?;
    assert_eq!(
        ids(&after),
        [
            root,
            Slide(blank),
            Slide(last),
            object(chart),
            object(equation),
            Slide(first),
            object(label),
            object(image),
            object(link),
        ]
    );
    assert_eq!(after.nodes[7].parent, Some(Slide(first)));
    assert!(after.nodes[7].focused && after.nodes[7].selected);
    assert_eq!(after.nodes[7].name, photo.name);
    assert_eq!(after.nodes[7].bounds, photo.bounds);
    assert_eq!(
        doc.snapshot()?.model().order(),
        &[chart, equation, label, image, link]
    );
    doc.undo(moved.version())?;
    let restored = frame(&session, &mut view, &[])?;
    assert_eq!(
        ids(&session.semantics(&view, &restored, &layout)?),
        ids(&tree)
    );
    Ok(())
}

#[test]
fn rotated_bounds_follow_the_frame_without_reordering_layers_or_exposing_overlays()
-> Result<(), RenderError> {
    let mut model = Model::default();
    let rectangle = model.insert(drawing(Shape::Rectangle))?;
    let ellipse = model.insert(drawing(Shape::Ellipse))?;
    let (session, mut view) = open(model)?;
    let rgba = [17, 53, 109, 255];
    let draws = [
        Draw::Drawing {
            id: ellipse,
            angle: 0,
            rgba,
        },
        Draw::Drawing {
            id: rectangle,
            angle: 90 * 60_000,
            rgba,
        },
        Draw::Overlay {
            id: rectangle,
            role: Overlay::Selection,
            bounds: rect(2, 1, 1, 1),
            rgba,
        },
    ];
    let hit = DevicePoint { x: 12.5, y: 8.5 };
    let list = frame(&session, &mut view, &draws)?;
    let commands = list.commands().to_vec();
    assert_eq!(
        session.hit_test(&view, &list, hit)?,
        Some(Hit::Drawing(rectangle))
    );
    let tree = session.semantics(&view, &list, &[])?;
    assert_eq!(
        ids(&tree),
        [
            Document(view.document()),
            object(rectangle),
            object(ellipse)
        ]
    );
    assert!(
        tree.nodes[1..]
            .iter()
            .all(|n| n.role == Role::Shape && n.actions == [Focus])
    );
    assert_eq!(tree.nodes[1].bounds, [area(8, 0, 8, 16)]);
    assert_eq!(tree.nodes[2].bounds, [area(4, 4, 16, 8)]);
    let target = EditTarget::Object(ellipse);
    let layout = [(target, rect(6, 3, 6, 4))];
    let explicit = session.semantics(&view, &list, &layout)?;
    assert_eq!(explicit.nodes[2].bounds, [area(8, 4, 12, 8)]);
    let invalid = Rect {
        top: f64::NAN,
        ..layout[0].1
    };
    assert_eq!(
        session
            .semantics(&view, &list, &[(target, invalid)])
            .unwrap_err(),
        InvalidGeometry
    );
    assert_eq!(list.commands(), commands);

    let mut other = session.attach_view(view.document(), LAYOUT)?;
    let peer = frame(&session, &mut other, &draws)?;
    assert_eq!(
        session.focus_target(&mut view, peer.key(), target),
        Err(StaleFrame)
    );
    assert_eq!(
        session.semantics(&view, &peer, &[]).unwrap_err(),
        StaleFrame
    );
    assert!(!view.focused() && view.selected_targets().is_empty());
    session.focus_target(&mut view, list.key(), target)?;
    let focused = frame(&session, &mut view, &draws)?;
    let after = session.semantics(&view, &focused, &[])?;
    assert_eq!(ids(&after), ids(&tree));
    assert!(after.nodes[2].focused);
    assert_eq!(focused.commands(), commands);
    assert_eq!(
        session.hit_test(&view, &focused, hit)?,
        Some(Hit::Drawing(rectangle))
    );
    assert_eq!(focused.key().version, list.key().version);
    assert_eq!(
        session
            .document(view.document())?
            .snapshot()?
            .model()
            .order(),
        &[rectangle, ellipse]
    );
    assert!(
        session
            .semantics(&other, &peer, &[])?
            .nodes
            .iter()
            .all(|n| !n.focused)
    );
    Ok(())
}
