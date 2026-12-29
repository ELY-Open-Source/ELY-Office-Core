use eoc::model::{
    Cell, CellAddress, DiagnosticKind, Drawing, Location, Model, ModelError, Object, Shape, Table,
};
use eoc::{
    Direction, EditTarget, FindError, FindScope, Position, Search, SearchError, SearchOptions,
    Session,
};

#[test]
fn backwards_matches_cross_runs_and_all_targets_commit_once() -> Result<(), FindError> {
    let mut model = Model::default();
    let p = model.insert(Object::Paragraph("abABcab".into()))?;
    model.record_text_runs(p, &[0..1, 1..4, 4..6, 6..7])?;
    let mut table = Table::new(1_048_576, 16_384).unwrap();
    let cell = Cell {
        text: "ab".into(),
        ..Default::default()
    };
    table.set(1_048_575, 16_383, cell).unwrap();
    let t = model.insert(Object::Table(table))?;
    let at = EditTarget::Cell(CellAddress {
        table: t,
        row: 1_048_575,
        column: 16_383,
    });
    let drawing = model.insert(Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 30,
        height_emu: 20,
        shape: Shape::TextBox("ab!".into()),
    }))?;
    let other = model.insert(Object::Paragraph("A".into()))?;
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let doc = session.document(id)?;
    let original = doc.snapshot()?;
    let search = Search::new(
        "(a)(b)",
        SearchOptions {
            regex: true,
            direction: Direction::Backward,
            ..Default::default()
        },
    )?;
    let matches = session.find_text(original.version(), &search, FindScope::Document, || false)?;
    let paragraph = EditTarget::Object(p);
    let shape = EditTarget::Object(drawing);
    assert_eq!(
        matches
            .iter()
            .map(|m| (m.target, m.bytes()))
            .collect::<Vec<_>>(),
        [
            (shape, 0..2),
            (at, 0..2),
            (paragraph, 5..7),
            (paragraph, 2..4),
            (paragraph, 0..2)
        ]
    );
    let (next, count) = session.replace_all(
        original.version(),
        &search,
        FindScope::Document,
        "$2",
        || false,
    )?;
    assert_eq!(count, 5);
    assert_eq!(paragraph.text(next.model())?, "bBcb");
    assert_eq!(
        next.model().text_edits(p),
        Some([(0..1, 0..1), (1..4, 1..2), (4..6, 2..4), (6..7, 4..4)].as_slice())
    );
    assert_eq!(at.text(next.model())?, "b");
    assert_eq!(shape.text(next.model())?, "b!");
    assert_eq!(next.model().object(other)?, original.model().object(other)?);
    assert_eq!(next.model().order(), original.model().order());
    let undone = doc.undo(next.version())?;
    assert_eq!(undone.content_id(), original.content_id());
    assert!(!doc.can_undo(undone.version())?);
    assert_eq!(doc.redo(undone.version())?.content_id(), next.content_id());
    Ok(())
}

#[test]
fn bounded_zero_length_uses_original_coordinates_and_keeps_the_surroundings()
-> Result<(), FindError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("12👩‍🔬e\u{301}34".into()))?;
    let target = EditTarget::Object(id);
    let mut session = Session::default();
    let doc = session.add_document(model, None)?;
    let version = session.document(doc)?.snapshot()?.version();
    let search = Search::new(
        "",
        SearchOptions {
            regex: true,
            ..Default::default()
        },
    )?;
    let scope = FindScope::Range {
        target,
        positions: Position::Utf16(2)..Position::Grapheme(4),
    };
    let (after, hits) = session.replace_all(version, &search, scope, "0", || false)?;
    assert_eq!(hits, 3);
    assert_eq!(target.text(after.model())?, "120👩‍🔬0e\u{301}034");
    assert!(matches!(
        session.find_text(version, &search, FindScope::Target(target), || false),
        Err(FindError::Model(ModelError::StaleRevision { .. }))
    ));
    let bad = FindScope::Range {
        target,
        positions: Position::Utf8(4)..Position::Utf8(5),
    };
    assert!(matches!(
        session.replace_all(after.version(), &search, bad, "1", || false),
        Err(FindError::Search(SearchError::InvalidRange))
    ));
    let absent = Search::new("42", Default::default())?;
    let (same, zero) =
        session.replace_all(after.version(), &absent, FindScope::Document, "1", || false)?;
    assert_eq!(zero, 0);
    assert_eq!(same.version(), after.version());
    Ok(())
}

#[test]
fn cancellation_during_preflight_and_application_never_publishes() -> Result<(), FindError> {
    let mut model = Model::default();
    for _ in 0..8 {
        model.insert(Object::Paragraph("11".into()))?;
    }
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let doc = session.document(id)?;
    let original = doc.snapshot()?;
    let search = Search::new("1", Default::default())?;
    let mut checkpoints = 0;
    let (applied, count) = session.replace_all(
        original.version(),
        &search,
        FindScope::Document,
        "2",
        || {
            checkpoints += 1;
            false
        },
    )?;
    assert_eq!(count, 16);
    assert!(checkpoints > count);
    let before = doc.undo(applied.version())?;
    assert_eq!(before.content_id(), original.content_id());
    for cutoff in 1..=checkpoints {
        let mut remaining = cutoff;
        let res = session.replace_all(before.version(), &search, FindScope::Document, "2", || {
            remaining -= 1;
            remaining == 0
        });
        assert!(matches!(
            res,
            Err(FindError::Search(SearchError::Cancelled))
        ));
        assert_eq!(doc.snapshot()?.version(), before.version());
        assert_eq!(remaining, 0);
        assert!(!doc.can_undo(before.version())?);
        assert!(doc.can_redo(before.version())?);
        assert!(!doc.is_modified()?);
    }
    Ok(())
}

#[test]
fn restricted_match_and_concurrent_change_leave_other_matches_unwritten() -> Result<(), FindError> {
    let mut model = Model::default();
    let a = model.insert(Object::Paragraph("1".into()))?;
    let b = model.insert(Object::Paragraph("1".into()))?;
    model.report(DiagnosticKind::ProtectedRegion, Location::Object(b))?;
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let doc = session.document(id)?;
    let version = doc.snapshot()?.version();
    let search = Search::new("1", SearchOptions::default())?;
    assert_eq!(
        session
            .find_text(version, &search, FindScope::Document, || false)?
            .len(),
        2
    );
    let res = session.replace_all(version, &search, FindScope::Document, "3", || false);
    assert!(
        matches!(res,Err(FindError::Model(ModelError::Restricted{object: Some(id),..})) if id==b)
    );
    assert_eq!(doc.snapshot()?.version(), version);
    let mut changed = false;
    let res = session.replace_all(
        version,
        &search,
        FindScope::Target(EditTarget::Object(a)),
        "3",
        || {
            if !changed {
                doc.edit(version, |tx| tx.replace(a, Object::Paragraph("2".into())))
                    .unwrap();
                changed = true;
            }
            false
        },
    );
    assert!(matches!(
        res,
        Err(FindError::Model(ModelError::StaleRevision { .. }))
    ));
    assert_eq!(EditTarget::Object(a).text(doc.snapshot()?.model())?, "2");
    assert_eq!(EditTarget::Object(b).text(doc.snapshot()?.model())?, "1");
    Ok(())
}
