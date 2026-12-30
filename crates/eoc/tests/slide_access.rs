use std::collections::HashSet;
use std::num::NonZeroU64;

use eoc::model::{
    BoxDesign, Cell, CellAddress, CellRange, CellValue, Chart, ChartKind, Crop, DocumentId,
    Drawing, Model, ModelError, Object, ObjectId, Picture, Placeholder, PlaceholderKind, Series,
    Shape, SlideId, SlideObjectSettings, SlideRect, Table,
};
use eoc::render::{
    DeviceRect, DisplayList, EMU_PER_LOGICAL_PX as PX, Rect, RenderError, Viewport, picture_data,
};
use eoc::{
    Conformance::{Strict, Transitional},
    EditTarget, FileError,
    FileFormat::{self, Odp, Pptx},
    Layout,
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    Position, Role, SaveTarget, SelectMode,
    SemanticAction::{Focus, ReplaceText, SelectText},
    SemanticId::{self, Document, Slide, Target},
    Semantics, Session, View,
};

const FORMATS: [FileFormat; 6] = [
    Pptx(Strict),
    Pptx(Transitional),
    Odp(V1_2),
    Odp(V1_3),
    Odp(V1_4),
    Odp(V1_4Extended),
];
const PAGE: Layout = Layout {
    content_width_emu: NonZeroU64::new(5_334_000).unwrap(),
    content_height_emu: NonZeroU64::new(2_857_500).unwrap(),
};
const GIF: &[u8] =
    b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";

fn drawing(left_emu: i64, shape: Shape) -> Drawing {
    Drawing {
        left_emu,
        top_emu: 180_000,
        width_emu: 360_000,
        height_emu: 180_000,
        shape,
    }
}

fn display(session: &Session<'_>, view: &mut View) -> Result<DisplayList, RenderError> {
    session.frame(view, Viewport::new(320, 240, 1., 1.)?, &[])
}

fn rect(x: i64, y: i64, width: u64, height: u64) -> Rect {
    Rect::from_emu(x * PX, y * PX, width * PX as u64, height * PX as u64).unwrap()
}

fn object(id: ObjectId) -> SemanticId {
    Target(EditTarget::Object(id))
}

fn layers(model: &Model, page: SlideId) -> Result<[ObjectId; 5], ModelError> {
    model
        .slide_layers(page)?
        .into_iter()
        .map(|item| item.id)
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| ModelError::InvalidLocation)
}

fn sample(session: &mut Session<'_>, format: FileFormat) -> Result<DocumentId, FileError> {
    let created = session.create(format)?;
    let doc = session.document(created)?;
    let start = doc.snapshot()?;
    let page = start.model().slides()[0];
    let data = picture_data(GIF.into())?;
    let state = doc.edit(start.version(), |tx| {
        let title = tx.insert_on_slide(page, drawing(0, Shape::TextBox("EOC".into())))?;
        tx.set_box_design(
            title,
            BoxDesign {
                placeholder: Some(Placeholder {
                    kind: PlaceholderKind::Title,
                    index: None,
                }),
                ..Default::default()
            },
        )?;
        let text = tx.insert_on_slide(page, drawing(540_000, Shape::TextBox("形式".into())))?;
        let shape = tx.insert_on_slide(page, drawing(1_080_000, Shape::Rectangle))?;
        let pair = tx.model().select_objects(page, &[text, shape])?;
        let group = tx.group_objects(&pair)?;
        let mut settings = tx.model().slide_object_settings(group)?.clone();
        settings.name = "R1".into();
        settings.lock_position = true;
        tx.set_slide_object_settings(group, settings)?;
        tx.set_slide_object_settings(
            shape,
            SlideObjectSettings {
                name: "R2".into(),
                lock_size: true,
                hidden: true,
                ..Default::default()
            },
        )?;
        let image = tx.insert_on_slide(
            page,
            drawing(
                1_800_000,
                Shape::Picture(Picture {
                    data,
                    crop: Crop::default(),
                    alt_text: "1 & 2".into(),
                }),
            ),
        )?;
        tx.set_slide_object_settings(
            image,
            SlideObjectSettings {
                name: "27".into(),
                ..Default::default()
            },
        )
    })?;
    session.open_bytes(&session.encode(&state, SaveTarget::NewFile)?)
}

fn check_page(
    tree: &Semantics,
    offset: usize,
    page: SlideId,
    ids: [ObjectId; 5],
    text: &str,
    hidden: bool,
) {
    let [title, group, label, shape, image] = ids;
    let nodes = &tree.nodes[offset..offset + 6];
    assert_eq!(
        nodes.iter().map(|n| n.id).collect::<Vec<_>>(),
        [
            Slide(page),
            object(title),
            object(group),
            object(label),
            object(shape),
            object(image)
        ]
    );
    assert_eq!(
        nodes.iter().map(|n| n.role).collect::<Vec<_>>(),
        [
            Role::Slide,
            Role::TextBox,
            Role::Group,
            Role::TextBox,
            Role::Shape,
            Role::Image,
        ]
    );
    assert_eq!(nodes[0].parent, Some(tree.nodes[0].id));
    assert_eq!(nodes[0].name, "EOC");
    assert_eq!(nodes[1].name, "EOC");
    assert_eq!(nodes[2].name, "R1");
    assert_eq!(nodes[3].name, text);
    assert_eq!(nodes[4].name, "R2");
    assert_eq!(nodes[5].name, "1 & 2");
    for index in [1, 2, 5] {
        assert_eq!(nodes[index].parent, Some(Slide(page)));
    }
    for index in [3, 4] {
        assert_eq!(nodes[index].parent, Some(object(group)));
    }
    assert!(nodes[2].lock_position && nodes[2].lock_size);
    assert!(nodes[3].lock_position && !nodes[3].lock_size);
    assert!(nodes[4].lock_position && nodes[4].lock_size);
    assert!(!nodes[5].lock_position && !nodes[5].lock_size);
    assert_eq!(nodes[3].text.unwrap().bytes(), 0..text.len());
    assert_eq!(nodes[3].actions, [Focus, SelectText, ReplaceText]);
    assert_eq!(nodes[5].actions, [Focus]);
    assert!(nodes[4].hidden);
    for index in [0, 1, 2, 3, 5] {
        assert_eq!(nodes[index].hidden, hidden);
    }
}

#[test]
fn native_pages_keep_reading_order_group_locks_alt_text_and_independent_copy_focus()
-> Result<(), FileError> {
    for format in FORMATS {
        let mut session = Session::default();
        let id = sample(&mut session, format)?;
        let doc = session.document(id)?;
        let state = doc.snapshot()?;
        let page = state.model().slides()[0];
        let ids = layers(state.model(), page)?;
        let [_, group, text, shape, image] = ids;
        let label = EditTarget::Object(text);
        let mut view = session.attach_view(id, PAGE)?;
        let initial = display(&session, &mut view).unwrap();
        session
            .focus_target(&mut view, initial.key(), label)
            .unwrap();
        session.select_text(
            &mut view,
            state.version(),
            label,
            Position::Utf8(0),
            SelectMode::Replace,
        )?;
        session.select_text(
            &mut view,
            state.version(),
            label,
            Position::Utf8(3),
            SelectMode::Extend,
        )?;
        let frame = display(&session, &mut view).unwrap();
        let layout = [
            (label, rect(2, 2, 8, 3)),
            (EditTarget::Object(shape), rect(12, 1, 5, 9)),
        ];
        let tree = session.semantics(&view, &frame, &layout).unwrap();
        assert_eq!(tree.nodes[0].id, Document(id));
        assert_eq!(tree.nodes.len(), 7);
        check_page(&tree, 1, page, ids, "形式", false);
        assert_eq!(
            tree.nodes[3].bounds,
            [DeviceRect {
                x: 2,
                y: 1,
                width: 15,
                height: 9
            }]
        );
        assert!(tree.nodes[4].focused && tree.nodes[4].selected);
        assert_eq!(tree.selection[0].bytes(), 0..3);
        let mut explicit = layout.to_vec();
        explicit.push((EditTarget::Object(group), rect(400, 400, 5, 3)));
        assert!(
            session.semantics(&view, &frame, &explicit).unwrap().nodes[3]
                .bounds
                .is_empty()
        );
        let selection = state.model().select_objects(page, &[group])?;
        assert!(matches!(
            doc.edit(state.version(), |tx| tx.move_objects(&selection, [1, 0])),
            Err(ModelError::ReadOnly)
        ));
        let saved = doc.edit(state.version(), |tx| {
            let copy = tx.duplicate_slide(page)?;
            tx.set_slide_hidden(copy, true)?;
            tx.move_slide(copy, 0)?;
            tx.replace_utf8(label, &[(0..6, "形势")])
        })?;
        assert_eq!(
            session.focus_target(&mut view, frame.key(), EditTarget::Object(image)),
            Err(RenderError::StaleFrame)
        );
        assert_eq!(view.selected_targets(), [label]);
        let bytes = session.encode(&saved, SaveTarget::NewFile)?;
        let reopened = session.open_bytes(&bytes)?;
        let final_state = session.document(reopened)?.snapshot()?;
        let model = final_state.model();
        let [copy, original] = model.slides()[..] else {
            panic!()
        };
        let left = layers(model, copy)?;
        let right = layers(model, original)?;
        let mut view = session.attach_view(reopened, PAGE)?;
        let frame = display(&session, &mut view).unwrap();
        session
            .focus_target(&mut view, frame.key(), EditTarget::Object(right[4]))
            .unwrap();
        let frame = display(&session, &mut view).unwrap();
        let tree = session.semantics(&view, &frame, &[]).unwrap();
        assert_eq!(tree.nodes.len(), 13);
        assert_eq!(
            tree.nodes
                .iter()
                .map(|n| n.id)
                .collect::<HashSet<_>>()
                .len(),
            13
        );
        check_page(&tree, 1, copy, left, "形式", true);
        check_page(&tree, 7, original, right, "形势", false);
        assert_eq!(
            tree.nodes
                .iter()
                .filter(|n| n.focused)
                .map(|n| n.id)
                .collect::<Vec<_>>(),
            [object(right[4])]
        );
    }
    Ok(())
}

fn structured(session: &mut Session<'_>, format: FileFormat) -> Result<DocumentId, FileError> {
    let created = session.create(format)?;
    let doc = session.document(created)?;
    let first = doc.snapshot()?;
    let page = first.model().slides()[0];
    let mut data = Table::new(3, 2)?;
    data.set_value(0, 1, CellValue::Text("ABC".into()))?;
    for (r, value) in [(1, 12.5), (2, 24.5)] {
        data.set_value(r, 0, CellValue::Text(r.to_string()))?;
        data.set_value(r, 1, CellValue::Number(value))?;
    }
    let mut visible = Table::new(1, 3)?;
    visible.set(
        0,
        0,
        Cell {
            text: "42".into(),
            column_span: 2,
            ..Cell::default()
        },
    )?;
    let bounds = SlideRect {
        left_emu: 0,
        top_emu: 0,
        width_emu: 1_800_000,
        height_emu: 720_000,
    };
    let saved = doc.edit(first.version(), |tx| {
        let table = tx.insert(Object::Table(data))?;
        let column = |first_column| CellRange {
            table,
            first_row: 1,
            first_column,
            row_count: 2,
            column_count: 1,
        };
        let mut values = Series::new(String::new(), ChartKind::Column, column(1));
        values.name_cell = Some(CellAddress {
            table,
            row: 0,
            column: 1,
        });
        values.categories = Some(column(0));
        let chart = Chart::new("123".into(), vec![values]);
        tx.insert_slide_structure(page, bounds, Object::Chart(chart))?;
        tx.insert_slide_structure(
            page,
            SlideRect {
                left_emu: 2_160_000,
                ..bounds
            },
            Object::Table(visible),
        )?;
        Ok(())
    })?;
    session.open_bytes(&session.encode(&saved, SaveTarget::NewFile)?)
}

#[test]
fn only_framed_tables_and_their_anchors_participate_in_slide_focus_and_reading_order()
-> Result<(), FileError> {
    for format in FORMATS {
        let mut session = Session::default();
        let id = structured(&mut session, format)?;
        let state = session.document(id)?.snapshot()?;
        let model = state.model();
        let &[source, chart, table] = model.order() else {
            panic!()
        };
        assert_eq!(model.slide_frame(source)?, None);
        assert!(model.slide_frame(chart)?.is_some() && model.slide_frame(table)?.is_some());
        assert_eq!(state.chart_data(chart)?.series[0].name, "ABC");
        let cell = |table, column| {
            EditTarget::Cell(CellAddress {
                table,
                row: 0,
                column,
            })
        };
        let visible = cell(table, 0);
        let extra = cell(table, 2);
        let internal = cell(source, 1);
        let mut view = session.attach_view(id, PAGE)?;
        let initial = display(&session, &mut view).unwrap();
        session
            .focus_target(&mut view, initial.key(), visible)
            .unwrap();
        let frame = display(&session, &mut view).unwrap();
        for target in [EditTarget::Object(source), internal] {
            assert_eq!(
                session.focus_target(&mut view, frame.key(), target),
                Err(RenderError::InvalidSelection)
            );
            assert_eq!(view.selected_targets(), [visible]);
        }
        let covered = CellAddress {
            table,
            row: 0,
            column: 1,
        };
        assert_eq!(
            session.focus_target(&mut view, frame.key(), EditTarget::Cell(covered)),
            Err(RenderError::Model(ModelError::InvalidCell(covered)))
        );
        let layout = [(internal, rect(10, 1, 2, 3)), (extra, rect(24, 5, 3, 4))];
        let tree = session.semantics(&view, &frame, &layout).unwrap();
        assert_eq!(
            tree.nodes.iter().map(|node| node.id).collect::<Vec<_>>(),
            [
                Document(id),
                Slide(model.slides()[0]),
                object(chart),
                object(table),
                Target(visible),
                Target(extra)
            ]
        );
        assert_eq!(tree.nodes[2].role, Role::Chart);
        assert_eq!(tree.nodes[2].name, "123");
        assert_eq!(
            tree.nodes[3].role,
            Role::Table {
                rows: 1,
                columns: 3
            }
        );
        assert_eq!(
            tree.nodes[4].role,
            Role::Cell {
                rows: 1,
                columns: 2
            }
        );
        assert_eq!(tree.nodes[4].parent, Some(object(table)));
        assert!(tree.nodes[4].focused && tree.nodes[4].selected);
        assert_eq!(tree.nodes[4].name, "42");
        assert_eq!(
            tree.nodes[5].bounds,
            [DeviceRect {
                x: 24,
                y: 5,
                width: 3,
                height: 4
            }]
        );
        session.focus_target(&mut view, frame.key(), extra).unwrap();
        let frame = display(&session, &mut view).unwrap();
        let tree = session.semantics(&view, &frame, &[]).unwrap();
        assert_eq!(tree.nodes[5].id, Target(extra));
        assert!(tree.nodes[5].focused && tree.nodes[5].selected);
        session.select_text(
            &mut view,
            state.version(),
            internal,
            Position::Utf8(0),
            SelectMode::Replace,
        )?;
        let frame = display(&session, &mut view).unwrap();
        let tree = session.semantics(&view, &frame, &layout).unwrap();
        assert!(tree.selection.is_empty());
        assert!(tree.nodes[0].focused);
        assert!(
            tree.nodes[1..]
                .iter()
                .all(|node| !node.focused && !node.selected)
        );
    }
    Ok(())
}
