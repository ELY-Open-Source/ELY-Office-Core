use std::ptr;

use super::*;

fn drawing(shape: Shape) -> Object {
    Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 12700,
        height_emu: 12700,
        shape,
    })
}

fn layers() -> Result<(Model, Vec<ObjectId>), ModelError> {
    let mut model = Model::default();
    let mut ids = Vec::new();
    for _ in 0..1024 {
        ids.push(model.insert(drawing(Shape::Rectangle))?);
    }
    Ok((model, ids))
}

#[test]
fn changing_one_entry_preserves_other_blocks_and_neighbour_payloads() -> Result<(), ModelError> {
    let (mut original, ids) = layers()?;
    let style = original.insert_style(Style::default())?;
    let mut edit = original.fork();
    assert!(original.objects.ptr_eq(&edit.objects));
    assert!(original.order.ptr_eq(&edit.order));
    assert!(original.order_cache.get().is_none());
    assert!(ptr::eq(original.order(), edit.order()));

    edit.replace(ids[0], drawing(Shape::Ellipse))?;
    assert!(!original.objects.ptr_eq(&edit.objects));
    assert!(ptr::eq(original.entry(ids[900])?, edit.entry(ids[900])?));
    assert!(ptr::eq(original.object(ids[1])?, edit.object(ids[1])?));
    assert_eq!(original.object(ids[0])?, &drawing(Shape::Rectangle));
    assert_eq!(edit.object(ids[0])?, &drawing(Shape::Ellipse));

    edit.set_style(ids[1], Some(style))?;
    assert!(ptr::eq(original.object(ids[1])?, edit.object(ids[1])?));
    assert_eq!(original.object_style(ids[1])?, None);
    assert_eq!(edit.object_style(ids[1])?, Some(style));
    assert!(original.styles.ptr_eq(&edit.styles));
    assert!(original.order.ptr_eq(&edit.order));
    assert!(ptr::eq(original.order(), edit.order()));
    Ok(())
}

#[test]
fn shifting_layers_keeps_distant_blocks_and_the_old_slice() -> Result<(), ModelError> {
    let (original, ids) = layers()?;
    let old = original.order();
    let mut edit = original.fork();
    edit.move_to(ids[1], 1)?;
    assert_eq!(
        edit.move_to(ids[1], ids.len()),
        Err(ModelError::InvalidPosition {
            index: ids.len(),
            len: ids.len(),
        })
    );
    assert!(ptr::eq(old, edit.order()));
    assert!(original.order.ptr_eq(&edit.order));

    edit.move_to(ids[1], 130)?;
    assert!(edit.order_cache.get().is_none());
    assert!(original.objects.ptr_eq(&edit.objects));
    assert!(ptr::eq(&original.order[900], &edit.order[900]));
    let mut expected = ids.clone();
    expected[1..=130].rotate_left(1);
    assert_eq!(edit.order(), expected);
    assert!(!ptr::eq(old, edit.order()));

    edit.remove(ids[1])?;
    assert!(edit.order_cache.get().is_none());
    assert!(ptr::eq(&original.order[900], &edit.order[899]));
    expected.remove(130);
    assert_eq!(edit.order(), expected);
    let extra = edit.insert(drawing(Shape::Ellipse))?;
    assert!(edit.order_cache.get().is_none());
    expected.push(extra);
    assert_eq!(edit.order(), expected);
    assert_eq!(old, ids);
    assert_eq!(original.object(ids[1])?, &drawing(Shape::Rectangle));
    assert_eq!(
        original.object(extra),
        Err(ModelError::MissingObject(extra))
    );
    Ok(())
}

#[test]
fn changing_a_cell_preserves_far_cells_and_the_previous_merge() -> Result<(), TableError> {
    let mut original = Table::new(512, 2)?;
    for row in 0..512 {
        original.set(
            row,
            0,
            Cell {
                text: row.to_string(),
                column_span: 2,
                ..Cell::default()
            },
        )?;
    }
    let mut edit = original.clone();
    assert!(original.cells.ptr_eq(&edit.cells));
    edit.set(1, 0, Cell::default())?;
    edit.set(1, 1, Cell::default())?;
    assert!(!original.cells.ptr_eq(&edit.cells));
    assert!(ptr::eq(
        original.cell(511, 0).unwrap(),
        edit.cell(511, 0).unwrap()
    ));
    assert_eq!(original.cell(1, 0).unwrap().column_span, 2);
    assert_eq!(original.cell(1, 1), None);
    assert!(matches!(
        original.set(1, 1, Cell::default()),
        Err(TableError::Overlap { .. })
    ));
    assert_eq!(edit.cell(1, 0), Some(&Cell::default()));
    assert_eq!(edit.cell(1, 1), Some(&Cell::default()));
    Ok(())
}

#[test]
fn inherited_style_changes_do_not_rewrite_descendants() -> Result<(), ModelError> {
    let mut original = Model::default();
    let root = original.insert_style(Style::default())?;
    let mut child = root;
    for _ in 0..256 {
        child = original.insert_style(Style {
            parent: Some(child),
            format: Format::default(),
        })?;
    }
    let mut edit = original.fork();
    assert!(original.styles.ptr_eq(&edit.styles));
    let mut changed = Style::default();
    changed.format.bold = Some(true);
    edit.update_style(root, changed)?;
    assert!(!original.styles.ptr_eq(&edit.styles));
    assert!(ptr::eq(original.style(child)?, edit.style(child)?));
    assert_eq!(original.resolve_style(child)?.bold, None);
    assert_eq!(edit.resolve_style(child)?.bold, Some(true));
    Ok(())
}

#[test]
fn reverse_links_change_only_when_the_target_set_changes() -> Result<(), ModelError> {
    let (mut original, ids) = layers()?;
    let connector = |start, end| drawing(Shape::Connector { start, end });
    let link = original.insert(connector(ids[0], ids[1]))?;
    for &[start, end] in ids[2..].as_chunks::<2>().0 {
        original.insert(connector(start, end))?;
    }
    let mut edit = original.fork();
    edit.replace(link, connector(ids[1], ids[0]))?;
    assert!(original.incoming.ptr_eq(&edit.incoming));
    assert_eq!(original.object(link)?, &connector(ids[0], ids[1]));
    assert_eq!(edit.object(link)?, &connector(ids[1], ids[0]));

    edit.replace(link, connector(ids[1], ids[1]))?;
    assert!(!original.incoming.ptr_eq(&edit.incoming));
    assert!(ptr::eq(
        original.incoming.get_max().unwrap(),
        edit.incoming.get_max().unwrap()
    ));
    assert_eq!(original.dependents(ids[0])?.collect::<Vec<_>>(), [link]);
    assert_eq!(edit.dependents(ids[0])?.next(), None);
    assert_eq!(edit.dependents(ids[1])?.collect::<Vec<_>>(), [link]);
    Ok(())
}
