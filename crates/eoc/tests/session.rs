use std::fs::File;
use std::num::NonZeroU64;
use std::path::Path;
use std::ptr;

use eoc::{Layout, Session, Source};
use eoc_model::{
    CalculatedValue::Number, CellAddress, Equation, Model, ModelError, Object, ObjectId, Table,
};

fn layout(width: u64, height: u64) -> Layout {
    Layout {
        content_width_emu: NonZeroU64::new(width).unwrap(),
        content_height_emu: NonZeroU64::new(height).unwrap(),
    }
}

fn atom(value: u32) -> Object {
    Object::Equation(Equation::Atom(value.to_string()))
}

fn data(value: u32) -> Result<(Model, ObjectId, ObjectId), ModelError> {
    let mut model = Model::default();
    let id = model.insert(atom(value))?;
    let table = model.insert(Object::Table(Table::new(1, 1).unwrap()))?;
    Ok((model, id, table))
}

#[test]
fn file_borrows_credentials_and_clipboard_sources_stay_in_their_session() -> Result<(), ModelError>
{
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = File::open(root.join("Cargo.toml")).unwrap();
    let library = File::open(root.join("src/lib.rs")).unwrap();
    let bytes = [1, 0, 255, 2];
    let mut left = Session::default();
    let mut right = Session::default();
    let (first, a, _) = data(1)?;
    let (second, b, _) = data(2)?;
    let x = left.add_document(
        first,
        Some(Source {
            file: &manifest,
            credential: Some(&bytes),
        }),
    )?;
    let y = right.add_document(
        second,
        Some(Source {
            file: &library,
            credential: None,
        }),
    )?;
    let source = left.source(x)?.unwrap();
    assert!(ptr::eq(source.file, &manifest));
    assert!(ptr::eq(source.credential.unwrap(), bytes.as_slice()));
    let source = right.source(y)?.unwrap();
    assert!(ptr::eq(source.file, &library));
    assert!(source.credential.is_none());
    assert_eq!(left.source(y).err(), Some(ModelError::WrongDocument));
    assert_eq!(right.source(x).err(), Some(ModelError::WrongDocument));
    assert_eq!(right.document(x).err(), Some(ModelError::WrongDocument));
    assert_eq!(right.close(x).err(), Some(ModelError::WrongDocument));

    left.set_clipboard_source(x, a)?;
    assert!(right.clipboard_source().is_none());
    right.set_clipboard_source(y, b)?;
    assert_eq!(
        left.set_clipboard_source(y, b).err(),
        Some(ModelError::WrongDocument)
    );
    let doc = left.document(x)?;
    let original = doc.snapshot()?;
    let edited = doc.edit(original.version(), |draft| draft.replace(a, atom(3)))?;
    assert_eq!(edited.model().object(a)?, &atom(3));
    let (snapshot, copied) = left.clipboard_source().unwrap();
    assert_eq!(snapshot.version(), original.version());
    assert_eq!(copied, a);
    assert_eq!(snapshot.model().object(copied)?, &atom(1));
    left.close(x)?;
    assert!(left.clipboard_source().is_none());
    assert_eq!(left.source(x).err(), Some(ModelError::WrongDocument));
    let (snapshot, copied) = right.clipboard_source().unwrap();
    assert_eq!(snapshot.version().document, y);
    assert_eq!(copied, b);
    assert_eq!(snapshot.model().object(copied)?, &atom(2));
    assert!(ptr::eq(right.source(y)?.unwrap().file, &library));
    assert!(manifest.metadata().unwrap().is_file());
    Ok(())
}

#[test]
fn foreign_and_closed_views_cannot_access_documents_or_replace_a_binding() -> Result<(), ModelError>
{
    let mut session = Session::default();
    let other = Session::default();
    let (first, a, _) = data(1)?;
    let (second, b, _) = data(2)?;
    let x = session.add_document(first, None)?;
    let y = session.add_document(second, None)?;
    assert!(session.source(x)?.is_none());
    let page = layout(100, 200);
    let mut view = session.attach_view(x, page)?;
    let remaining = session.attach_view(y, page)?;
    session.select(&mut view, Some(a))?;
    session.set_clipboard_source(y, b)?;
    let output = session.bind_view(&view)?;
    let kept = session.bind_view(&remaining)?;
    assert!(!session.is_current(&view, &kept)?);
    assert_eq!(
        session.select(&mut view, Some(b)).err(),
        Some(ModelError::MissingObject(b))
    );
    assert_eq!(
        session.set_clipboard_source(y, a).err(),
        Some(ModelError::MissingObject(a))
    );
    let wrong = Some(ModelError::WrongDocument);
    assert_eq!(other.bind_view(&view).err(), wrong);
    assert_eq!(other.select(&mut view, None).err(), wrong);
    assert_eq!(other.is_current(&view, &output).err(), wrong);
    assert_eq!(view.selection(), Some(a));
    session.close(x)?;
    assert_eq!(session.document(x).err(), wrong);
    assert_eq!(session.attach_view(x, page).err(), wrong);
    assert_eq!(session.bind(x, page).err(), wrong);
    assert_eq!(session.bind_view(&view).err(), wrong);
    assert_eq!(session.is_current(&view, &output).err(), wrong);
    assert_eq!(session.select(&mut view, None).err(), wrong);
    assert_eq!(session.set_clipboard_source(x, a).err(), wrong);
    assert_eq!(session.close(x).err(), wrong);
    assert!(session.is_current(&remaining, &kept)?);
    assert_eq!(session.clipboard_source().unwrap().1, b);
    assert_eq!(output.snapshot().model().object(a)?, &atom(1));
    Ok(())
}

#[test]
fn views_share_undo_and_redo_but_keep_their_own_input_state() -> Result<(), ModelError> {
    let mut session = Session::default();
    let (mut model, a, table) = data(1)?;
    let paragraph = model.insert(Object::Paragraph(String::new()))?;
    let id = session.add_document(model, None)?;
    let mut left = session.attach_view(id, layout(100, 200))?;
    let mut right = session.attach_view(id, layout(200, 100))?;
    assert_eq!(left.document(), id);
    assert_eq!(right.document(), id);
    let version = session.document(id)?.snapshot()?.version();
    session.select_text(
        &mut left,
        version,
        eoc::EditTarget::Object(paragraph),
        eoc::Position::Utf8(0),
        eoc::SelectMode::Replace,
    )?;
    left.set_focused(true);
    let first = session.begin_composition(&mut left, version)?;
    session.update_composition(&mut left, first, "x")?;
    assert_eq!(right.selection(), None);
    assert!(!right.focused());
    assert_eq!(right.preedit(), None);
    session.select_text(
        &mut right,
        version,
        eoc::EditTarget::Cell(CellAddress {
            table,
            row: 0,
            column: 0,
        }),
        eoc::Position::Utf8(0),
        eoc::SelectMode::Replace,
    )?;
    right.set_focused(true);
    let second = session.begin_composition(&mut right, version)?;
    session.update_composition(&mut right, second, "y")?;

    let doc = session.document(id)?;
    let original = session.bind_view(&left)?;
    let edited = doc.edit(original.snapshot().version(), |draft| {
        draft.replace(a, atom(2))
    })?;
    let seen = session.bind_view(&right)?;
    assert_eq!(seen.snapshot().version(), edited.version());
    assert_eq!(seen.snapshot().model().object(a)?, &atom(2));
    doc.undo(seen.snapshot().version())?;
    let restored = session.bind_view(&left)?;
    assert_eq!(
        restored.snapshot().content_id(),
        original.snapshot().content_id()
    );
    assert!(!session.is_current(&left, &original)?);
    doc.redo(restored.snapshot().version())?;
    assert_eq!(
        session.bind_view(&right)?.snapshot().content_id(),
        edited.content_id()
    );
    assert_eq!(left.selection(), Some(paragraph));
    assert_eq!(left.preedit(), Some("x"));
    assert!(left.focused());
    session.cancel_composition(&mut left, first)?;
    left.set_focused(false);
    session.select(&mut left, None)?;
    assert_eq!(left.selection(), None);
    assert_eq!(left.preedit(), None);
    assert!(!left.focused());
    assert_eq!(right.selection(), Some(table));
    assert_eq!(right.preedit(), Some("y"));
    assert!(right.focused());
    Ok(())
}

#[test]
fn view_and_output_bindings_expire_independently_on_each_version_change() -> Result<(), ModelError>
{
    let mut session = Session::default();
    let (model, a, table) = data(1)?;
    let id = session.add_document(model, None)?;
    let initial = layout(100, 200);
    let mut view = session.attach_view(id, initial)?;
    let other = session.attach_view(id, initial)?;
    let output = session.bind(id, initial)?;
    assert!(session.is_current(&view, &output)?);
    for page in [layout(101, 200), layout(100, 201)] {
        view.set_layout(page);
        assert_eq!(view.layout(), page);
        assert!(!session.is_current(&view, &output)?);
        assert!(session.is_current(&other, &output)?);
        let resized = session.bind_view(&view)?;
        assert_eq!(resized.layout(), page);
        assert_eq!(resized.snapshot().version(), output.snapshot().version());
        assert_eq!(resized.resources(), output.resources());
        assert!(session.is_current(&view, &resized)?);
    }
    assert_eq!(output.layout(), initial);
    let old = session.bind_view(&view)?;
    let resources = session.resources_changed()?;
    assert!(resources > old.resources());
    assert!(!session.is_current(&view, &old)?);
    assert!(!session.is_current(&other, &output)?);
    let ready = session.bind(id, view.layout())?;
    assert_eq!(ready.resources(), resources);
    assert_eq!(ready.snapshot().version(), old.snapshot().version());
    assert!(session.is_current(&view, &ready)?);

    let doc = session.document(id)?;
    let cell = CellAddress {
        table,
        row: 0,
        column: 0,
    };
    let pending = doc.begin_calculation(ready.snapshot().version())?;
    let calculated = doc.publish_calculation(pending, [(cell, Number(3.0))])?;
    assert!(!session.is_current(&view, &ready)?);
    assert_eq!(ready.snapshot().result(cell), None);
    let frame = session.bind_view(&view)?;
    assert_eq!(frame.snapshot().version(), calculated.version());
    assert_eq!(
        frame.snapshot().version().revision,
        ready.snapshot().version().revision
    );
    assert_eq!(frame.resources(), resources);
    assert!(session.is_current(&view, &frame)?);
    let edited = doc.edit(calculated.version(), |draft| draft.replace(a, atom(4)))?;
    assert!(!session.is_current(&view, &frame)?);
    let current = session.bind(id, view.layout())?;
    assert_eq!(current.snapshot().version(), edited.version());
    assert_eq!(current.snapshot().model().object(a)?, &atom(4));
    assert!(session.is_current(&view, &current)?);
    doc.invalidate_external(edited.version())?;
    assert!(!session.is_current(&view, &current)?);
    assert_eq!(session.bind_view(&view)?.snapshot().result(cell), None);
    assert_eq!(frame.snapshot().model().object(a)?, &atom(1));
    assert_eq!(frame.snapshot().result(cell), Some(&Number(3.0)));
    Ok(())
}

#[test]
fn copying_values_from_a_rejected_transaction_does_not_transfer_ids() -> Result<(), ModelError> {
    use eoc_model::Style;

    let mut session = Session::default();
    let (mut first, id, _) = data(1)?;
    let style = first.insert_style(Style::default())?;
    first.set_style(id, Some(style))?;
    let source = session.add_document(first, None)?;
    let doc = session.document(source)?;
    let before = doc.snapshot()?;
    let mut copied = None;
    let failed = doc.edit(before.version(), |draft| {
        draft.replace(id, atom(2))?;
        let mut changed = draft.model().style(style)?.clone();
        changed.format.bold = Some(true);
        draft.update_style(style, changed)?;
        let model = draft.model();
        let object = model.order()[0];
        let assigned = model.object_style(object)?.unwrap();
        copied = Some((
            object,
            model.object(object)?.clone(),
            assigned,
            model.style(assigned)?.clone(),
        ));
        draft.remove_style(assigned)
    });
    assert_eq!(failed.err(), Some(ModelError::StyleInUse(style)));
    let unchanged = doc.snapshot()?;
    assert_eq!(unchanged.version(), before.version());
    assert_eq!(unchanged.content_id(), before.content_id());
    assert_eq!(unchanged.model().object(id)?, &atom(1));
    assert_eq!(unchanged.model().object_style(id)?, Some(style));
    assert_eq!(unchanged.model().style(style)?, &Style::default());

    let (old_id, value, old_style, format) = copied.unwrap();
    assert_eq!((old_id, old_style), (id, style));
    let mut second = Model::default();
    let new_id = second.insert(value)?;
    let new_style = second.insert_style(format)?;
    second.set_style(new_id, Some(new_style))?;
    assert_ne!(new_id, old_id);
    assert_ne!(new_style, old_style);
    let target = session.add_document(second, None)?;
    let mut view = session.attach_view(target, layout(100, 200))?;
    session.select(&mut view, Some(new_id))?;
    session.set_clipboard_source(target, new_id)?;
    let missing = Some(ModelError::MissingObject(old_id));
    assert_eq!(session.select(&mut view, Some(old_id)).err(), missing);
    assert_eq!(session.set_clipboard_source(target, old_id).err(), missing);
    assert_eq!(view.selection(), Some(new_id));
    let (clip, selected) = session.clipboard_source().unwrap();
    assert_eq!((clip.version().document, selected), (target, new_id));
    let current = session.document(target)?.snapshot()?;
    assert_eq!(current.version(), clip.version());
    let model = current.model();
    assert_eq!(
        model.style(old_style).err(),
        Some(ModelError::MissingStyle(old_style))
    );
    assert_eq!(model.object(new_id)?, &atom(2));
    assert_eq!(model.object_style(new_id)?, Some(new_style));
    assert_eq!(model.style(new_style)?.format.bold, Some(true));
    Ok(())
}

#[test]
fn preflight_selects_the_affected_object_and_rejects_old_or_foreign_views() -> Result<(), ModelError>
{
    use eoc_model::{DiagnosticKind, Drawing, Location, Shape};
    let mut m = Model::default();
    let page = m.begin_slide()?;
    let id = m.insert_on_slide(
        page,
        Drawing {
            top_emu: 0,
            left_emu: 0,
            height_emu: 100,
            width_emu: 100,
            shape: Shape::Rectangle,
        },
    )?;
    m.report(DiagnosticKind::ExternalReference, Location::Object(id))?;
    let second = m.begin_slide()?;
    m.report_slide(
        second,
        DiagnosticKind::BrokenLink,
        Location::Source {
            part: "content.xml".into(),
            bytes: 30..40,
            object: None,
        },
    )?;
    let mut session = Session::default();
    let doc = session.add_document(m, None)?;
    let other = session.add_document(Model::default(), None)?;
    let mut view = session.attach_view(doc, layout(500, 500))?;
    let mut foreign = session.attach_view(other, layout(500, 500))?;
    let snapshot = session.document(doc)?.snapshot()?;
    let issues = eoc::show::preflight::inspect(&snapshot, &Default::default(), &[])?;
    assert_eq!(issues.len(), 2);
    assert_eq!(session.locate_show_issue(&mut view, &issues[0])?, page);
    assert_eq!(view.selection(), Some(id));
    assert_eq!(
        session.locate_show_issue(&mut foreign, &issues[0]),
        Err(ModelError::WrongDocument)
    );
    assert_eq!(session.locate_show_issue(&mut view, &issues[1])?, second);
    assert_eq!(view.selection(), None);
    session
        .document(doc)?
        .edit(snapshot.version(), |tx| tx.remove_slide(page))?;
    assert!(matches!(
        session.locate_show_issue(&mut view, &issues[0]),
        Err(ModelError::StaleRevision { .. })
    ));
    assert_eq!(view.selection(), None);
    Ok(())
}
