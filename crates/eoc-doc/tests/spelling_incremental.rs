use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_doc::{
    Spelling, SpellingCache, SpellingError, SpellingLanguage,
    SpellingLanguage::{EnAu, EnCa, EnGb, EnUs, EnZa},
    SpellingReport, SpellingSpan,
};
use eoc_model::{
    Cell, CellAddress, DiagnosticKind, Document, EditTarget, Equation, Format, Location, Model,
    ModelError, Object, ObjectId, Snapshot, Table,
};

type Result<T> = std::result::Result<T, SpellingError>;
type Overrides = BTreeMap<ObjectId, Vec<SpellingSpan>>;

fn document(texts: &[&str]) -> Result<(Document, Vec<ObjectId>)> {
    let mut model = Model::default();
    let mut ids = Vec::new();
    for &text in texts {
        ids.push(model.insert(Object::Paragraph(text.into()))?);
    }
    Ok((Document::new(model)?, ids))
}

fn span(bytes: Range<usize>, language: SpellingLanguage) -> SpellingSpan {
    SpellingSpan { bytes, language }
}

#[track_caller]
fn check(
    cache: &mut SpellingCache,
    engine: &Spelling,
    snapshot: &Snapshot,
    default: SpellingLanguage,
    spans: &Overrides,
    rechecked: &[ObjectId],
) -> Result<SpellingReport> {
    let mut issues = Vec::new();
    let mut missing = BTreeSet::new();
    for id in snapshot.model().walk() {
        if matches!(snapshot.model().object(id)?, Object::Paragraph(_)) {
            let ranges = spans.get(&id).map_or(&[][..], Vec::as_slice);
            let report = engine.check(snapshot, id, default, ranges)?;
            issues.extend(report.issues);
            missing.extend(report.missing);
        }
    }
    let expected = SpellingReport {
        issues,
        missing: missing.into_iter().collect(),
        available: engine.available(),
    };
    let actual = cache.refresh(engine, snapshot, default, spans)?;
    assert_eq!(actual.version, snapshot.version());
    assert_eq!(actual.rechecked, rechecked);
    assert_eq!(actual.report, expected);
    assert_eq!(cache.current().unwrap().report, expected);
    Ok(expected)
}

#[test]
fn effective_word_starts_control_refresh_including_the_second_part_of_a_compound() -> Result<()> {
    let (doc, ids) = document(&[
        "color",
        "colour",
        "color-colour",
        "color colour",
        "Teh wiht",
        "",
    ])?;
    let snapshot = doc.snapshot()?;
    let mut engine = Spelling::default();
    engine.load(EnUs, "color")?;
    engine.load(EnGb, "colour")?;
    let mut spans = Overrides::from([
        (ids[1], vec![span(0..6, EnGb)]),
        (ids[2], vec![span(6..12, EnGb)]),
        (ids[3], vec![span(0..5, EnUs), span(6..12, EnGb)]),
    ]);
    let mut cache = SpellingCache::default();
    assert!(cache.current().is_none());
    let first = check(&mut cache, &engine, &snapshot, EnUs, &spans, &ids)?;
    assert_eq!(first.issues.len(), 2);
    check(&mut cache, &engine, &snapshot, EnUs, &spans, &[])?;
    check(
        &mut cache,
        &engine,
        &snapshot,
        EnGb,
        &spans,
        &[ids[0], ids[2], ids[4]],
    )?;

    spans.insert(ids[1], vec![span(0..3, EnGb), span(3..6, EnGb)]);
    spans.insert(ids[0], vec![span(1..5, EnCa)]);
    let changed = check(&mut cache, &engine, &snapshot, EnGb, &spans, &[])?;
    assert_eq!(changed.missing, [EnCa]);
    engine.load(EnCa, "metre")?;
    let installed = check(&mut cache, &engine, &snapshot, EnGb, &spans, &[])?;
    assert!(installed.missing.is_empty());

    spans.insert(ids[2], vec![span(0..5, EnUs), span(6..12, EnUs)]);
    let joined = check(&mut cache, &engine, &snapshot, EnGb, &spans, &[ids[2]])?;
    let issue = joined
        .issues
        .iter()
        .find(|issue| issue.paragraph == ids[2])
        .unwrap();
    assert_eq!(issue.bytes, 6..12);
    assert_eq!(issue.language, EnUs);
    spans.insert(ids[2], vec![span(0..5, EnUs), span(6..12, EnGb)]);
    let corrected = check(&mut cache, &engine, &snapshot, EnGb, &spans, &[ids[2]])?;
    assert!(
        corrected
            .issues
            .iter()
            .all(|issue| issue.paragraph != ids[2])
    );
    let missing = check(
        &mut cache,
        &engine,
        &snapshot,
        EnZa,
        &spans,
        &[ids[0], ids[4]],
    )?;
    assert_eq!(missing.missing, [EnZa]);
    assert!(missing.issues.is_empty());
    Ok(())
}

#[test]
fn dictionary_and_user_changes_are_scoped_to_the_languages_in_use() -> Result<()> {
    let (doc, ids) = document(&["Teh wiht", "wiht", "wiht", "tyre"])?;
    let snapshot = doc.snapshot()?;
    let spans = Overrides::from([
        (ids[2], vec![span(0..4, EnGb)]),
        (ids[3], vec![span(0..4, EnAu)]),
    ]);
    let mut cache = SpellingCache::default();
    let mut engine = Spelling::default();
    engine.load(EnUs, "the\nwith")?;
    let first = check(&mut cache, &engine, &snapshot, EnUs, &spans, &ids)?;
    assert_eq!(first.missing, [EnGb, EnAu]);
    engine.load(EnAu, "tyre")?;
    check(&mut cache, &engine, &snapshot, EnUs, &spans, &[ids[3]])?;
    engine.load(EnGb, "with")?;
    check(&mut cache, &engine, &snapshot, EnUs, &spans, &[ids[2]])?;
    engine.load(EnZa, "braai")?;
    check(&mut cache, &engine, &snapshot, EnUs, &spans, &[])?;
    assert!(engine.add_user_word(EnUs, "wiht")?);
    let user = check(&mut cache, &engine, &snapshot, EnUs, &spans, &ids[..2])?;
    assert_eq!(user.issues.len(), 2);
    assert!(!engine.add_user_word(EnUs, "wiht")?);
    assert_eq!(
        engine.load(EnUs, "Teh\nwith/A"),
        Err(SpellingError::InvalidEntry { line: 2 })
    );
    assert_eq!(
        engine.add_user_word(EnUs, "the with"),
        Err(SpellingError::InvalidEntry { line: 1 })
    );
    check(&mut cache, &engine, &snapshot, EnUs, &spans, &[])?;
    engine.load(EnUs, "Teh")?;
    let replacement = check(&mut cache, &engine, &snapshot, EnUs, &spans, &ids[..2])?;
    assert_eq!(replacement.issues.len(), 1);
    assert_eq!(replacement.issues[0].language, EnGb);
    assert!(engine.remove_user_word(EnUs, "wiht"));
    check(&mut cache, &engine, &snapshot, EnUs, &spans, &ids[..2])?;
    assert!(!engine.remove_user_word(EnUs, "wiht"));
    check(&mut cache, &engine, &snapshot, EnUs, &spans, &[])?;

    let mut other = Spelling::default();
    for language in engine.available() {
        other.load(language, "wiht")?;
    }
    assert_eq!(engine.available(), other.available());
    let switched = check(&mut cache, &other, &snapshot, EnUs, &spans, &ids)?;
    assert_eq!(switched.issues.len(), 2);
    Ok(())
}

#[test]
fn once_expires_on_version_change_and_full_ignore_is_document_and_language_local() -> Result<()> {
    let (doc, ids) = document(&["wiht wiht", "wiht", "wiht"])?;
    let initial = doc.snapshot()?;
    let spans = Overrides::from([(ids[2], vec![span(0..4, EnGb)])]);
    let mut cache = SpellingCache::default();
    let mut engine = Spelling::default();
    engine.load(EnUs, "with")?;
    engine.load(EnGb, "with")?;
    let first = check(&mut cache, &engine, &initial, EnUs, &spans, &ids)?;
    assert_eq!(first.issues.len(), 4);
    engine.ignore_once(&first.issues[0]);
    let ignored = check(&mut cache, &engine, &initial, EnUs, &spans, &[ids[0]])?;
    assert_eq!(ignored.issues[0].bytes, 5..9);
    engine.ignore_once(&first.issues[0]);
    check(&mut cache, &engine, &initial, EnUs, &spans, &[])?;
    let edited = doc.edit(initial.version(), |tx| {
        tx.set_text_format(
            ids[1],
            0..1,
            Format {
                bold: Some(true),
                ..Format::default()
            },
        )
    })?;
    let expired = check(&mut cache, &engine, &edited, EnUs, &spans, &[ids[0]])?;
    assert_eq!(expired.issues.len(), 4);
    let undo = doc.undo(edited.version())?;
    check(&mut cache, &engine, &undo, EnUs, &spans, &[])?;
    let redo = doc.redo(undo.version())?;
    check(&mut cache, &engine, &redo, EnUs, &spans, &[])?;
    assert_eq!(
        check(&mut cache, &engine, &initial, EnUs, &spans, &[ids[0]])?,
        ignored
    );
    engine.clear_ignored();
    check(&mut cache, &engine, &initial, EnUs, &spans, &[ids[0]])?;
    engine.ignore_all(&first.issues[0]);
    let all = check(&mut cache, &engine, &redo, EnUs, &spans, &ids[..2])?;
    assert_eq!(all.issues.len(), 1);
    assert_eq!(all.issues[0].paragraph, ids[2]);
    engine.ignore_once(&first.issues[3]);
    check(&mut cache, &engine, &redo, EnUs, &spans, &[])?;

    let other = redo.preview_edit(|tx| tx.move_to(ids[2], 0))?;
    assert_ne!(other.version().document, redo.version().document);
    let peer = check(
        &mut cache,
        &engine,
        &other,
        EnUs,
        &spans,
        &[ids[2], ids[0], ids[1]],
    )?;
    assert_eq!(peer.issues.len(), 4);
    check(&mut cache, &engine, &redo, EnUs, &spans, &ids)?;
    engine.clear_ignored();
    check(&mut cache, &engine, &redo, EnUs, &spans, &ids[..2])?;
    Ok(())
}

#[test]
fn edit_move_delete_and_history_preserve_issue_order_and_current_anchors() -> Result<()> {
    let (doc, ids) = document(&["Teh", "Teh wiht", "wiht"])?;
    let mut engine = Spelling::default();
    engine.load(EnUs, "the\nwith")?;
    let mut cache = SpellingCache::default();
    let spans = Overrides::new();
    let initial = doc.snapshot()?;
    check(&mut cache, &engine, &initial, EnUs, &spans, &ids)?;
    let fixed = doc.edit(initial.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(ids[1]), &[(0..3, "with")])
    })?;
    let text = check(&mut cache, &engine, &fixed, EnUs, &spans, &[ids[1]])?;
    assert_eq!(text.issues[1].bytes, 5..9);
    let moved = doc.edit(fixed.version(), |tx| tx.move_to(ids[2], 0))?;
    let ordered = check(&mut cache, &engine, &moved, EnUs, &spans, &[])?;
    assert_eq!(ordered.issues[0].paragraph, ids[2]);
    let fewer = doc.edit(moved.version(), |tx| tx.remove(ids[0]).map(|_| ()))?;
    let removed = check(&mut cache, &engine, &fewer, EnUs, &spans, &[])?;
    assert!(removed.issues.iter().all(|issue| issue.paragraph != ids[0]));
    let restored = doc.undo(fewer.version())?;
    check(&mut cache, &engine, &restored, EnUs, &spans, &[ids[0]])?;
    let reordered = doc.undo(restored.version())?;
    check(&mut cache, &engine, &reordered, EnUs, &spans, &[])?;
    let original = doc.undo(reordered.version())?;
    check(&mut cache, &engine, &original, EnUs, &spans, &[ids[1]])?;
    let inserted = doc.edit(original.version(), |tx| {
        tx.insert(Object::Paragraph("Teh".into()))?;
        Ok(())
    })?;
    let new_id = inserted.model().order()[ids.len()];
    check(&mut cache, &engine, &inserted, EnUs, &spans, &[new_id])?;
    Ok(())
}

#[test]
fn invalid_overrides_leave_previous_version_and_cached_dependencies_intact() -> Result<()> {
    let mut model = Model::default();
    let first = model.insert(Object::Paragraph("Teh".into()))?;
    let math = model.insert(Object::Equation(Equation::Atom("1".into())))?;
    let last = model.insert(Object::Paragraph("e\u{301} wiht".into()))?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let edited = doc.edit(initial.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(first), &[(0..3, "the")])
    })?;
    let mut cache = SpellingCache::default();
    let mut engine = Spelling::default();
    engine.load(EnUs, "the\ne\u{301}\nwith")?;
    engine.load(EnGb, "wiht")?;
    let wrong = Overrides::from([(math, vec![span(0..1, EnGb)])]);
    assert_eq!(
        cache.refresh(&engine, &initial, EnUs, &wrong),
        Err(ModelError::InvalidLocation.into())
    );
    assert!(cache.current().is_none());
    let valid = Overrides::from([(last, vec![span(4..8, EnGb)])]);
    check(&mut cache, &engine, &initial, EnUs, &valid, &[first, last])?;
    let previous = cache.current().unwrap().clone();
    for bytes in [0..1, 0..2, 1..3, 3..3, 4..9] {
        let invalid = Overrides::from([(last, vec![span(bytes, EnGb)])]);
        assert_eq!(
            cache.refresh(&engine, &edited, EnUs, &invalid),
            Err(SpellingError::InvalidSpan { index: 0 })
        );
        assert_eq!(cache.current(), Some(&previous));
    }
    let overlap = Overrides::from([(last, vec![span(0..4, EnUs), span(3..8, EnGb)])]);
    assert_eq!(
        cache.refresh(&engine, &edited, EnUs, &overlap),
        Err(SpellingError::InvalidSpan { index: 1 })
    );
    assert_eq!(cache.current(), Some(&previous));
    let deleted = doc.edit(edited.version(), |tx| tx.remove(last).map(|_| ()))?;
    assert_eq!(
        cache.refresh(&engine, &deleted, EnUs, &valid),
        Err(ModelError::MissingObject(last).into())
    );
    assert_eq!(cache.current(), Some(&previous));
    check(&mut cache, &engine, &edited, EnUs, &valid, &[first])?;
    let kept = check(&mut cache, &engine, &deleted, EnUs, &Overrides::new(), &[])?;
    assert!(kept.issues.is_empty());
    Ok(())
}

#[test]
fn a_compound_in_the_first_list_cannot_mask_another_language_within_the_word() -> Result<()> {
    let (doc, ids) = document(&["color-colour", "color-colour", "color colour"])?;
    let snapshot = doc.snapshot()?;
    let mut engine = Spelling::default();
    engine.load(EnUs, "color\ncolor-colour")?;
    engine.load(EnGb, "with")?;
    let mut cache = SpellingCache::default();
    let mut spans = Overrides::new();
    let initial = check(&mut cache, &engine, &snapshot, EnUs, &spans, &ids)?;
    assert_eq!(initial.issues.len(), 1);
    assert_eq!(initial.issues[0].paragraph, ids[2]);
    spans.insert(ids[0], vec![span(6..12, EnGb)]);
    let split = check(&mut cache, &engine, &snapshot, EnUs, &spans, &[ids[0]])?;
    assert_eq!(split.issues.len(), 2);
    assert_eq!(split.issues[0].bytes, 6..12);
    assert_eq!(split.issues[0].language, EnGb);
    engine.load(EnGb, "colour")?;
    let restored = check(&mut cache, &engine, &snapshot, EnUs, &spans, &[ids[0]])?;
    assert_eq!(restored, initial);
    Ok(())
}

#[test]
fn bundled_overrides_and_imported_vocabulary_invalidate_only_the_affected_region() -> Result<()> {
    let (doc, ids) = document(&["color", "colour", "metre", "tyre", "braai"])?;
    let snapshot = doc.snapshot()?;
    let spans = Overrides::from([
        (ids[1], vec![span(0..6, EnGb)]),
        (ids[2], vec![span(0..5, EnCa)]),
        (ids[3], vec![span(0..4, EnAu)]),
        (ids[4], vec![span(0..5, EnZa)]),
    ]);
    let mut cache = SpellingCache::default();
    let mut engine = Spelling::bundled()?;
    let initial = check(&mut cache, &engine, &snapshot, EnUs, &spans, &ids)?;
    assert!(initial.missing.is_empty());
    engine.load(EnCa, "the")?;
    let changed = check(&mut cache, &engine, &snapshot, EnUs, &spans, &[ids[2]])?;
    assert!(changed.issues.iter().any(|issue| issue.paragraph == ids[2]));
    engine.load_user_words(EnCa, "metre")?;
    let imported = check(&mut cache, &engine, &snapshot, EnUs, &spans, &[ids[2]])?;
    assert!(
        imported
            .issues
            .iter()
            .all(|issue| issue.paragraph != ids[2])
    );
    assert_eq!(
        engine.load_user_words(EnCa, "Teh\nwith/A"),
        Err(SpellingError::InvalidEntry { line: 2 })
    );
    check(&mut cache, &engine, &snapshot, EnUs, &spans, &[])?;
    engine.load_user_words(EnCa, "")?;
    assert_eq!(
        check(&mut cache, &engine, &snapshot, EnUs, &spans, &[ids[2]])?,
        changed
    );
    assert!(engine.unload(EnCa));
    assert_eq!(
        check(&mut cache, &engine, &snapshot, EnUs, &spans, &[ids[2]])?,
        initial
    );
    assert!(!engine.unload(EnCa));
    check(&mut cache, &engine, &snapshot, EnUs, &spans, &[])?;
    Ok(())
}

#[test]
fn a_partial_input_cannot_replace_a_successful_whole_document_report() -> Result<()> {
    let (doc, ids) = document(&["Teh"])?;
    let snapshot = doc.snapshot()?;
    let mut engine = Spelling::default();
    engine.load(EnUs, "the")?;
    let mut cache = SpellingCache::default();
    let spans = Overrides::new();
    check(&mut cache, &engine, &snapshot, EnUs, &spans, &ids)?;
    let previous = cache.current().unwrap().clone();
    let mut model = Model::default();
    model.insert(Object::Paragraph("the".into()))?;
    model.report(DiagnosticKind::Loading, Location::Document)?;
    let loading = Document::new(model)?.snapshot()?;
    assert!(matches!(
        cache.refresh(&engine, &loading, EnUs, &spans),
        Err(SpellingError::Model(ModelError::Restricted {
            reason: DiagnosticKind::Loading,
            ..
        }))
    ));
    assert_eq!(cache.current(), Some(&previous));
    check(&mut cache, &engine, &snapshot, EnUs, &spans, &[])?;
    Ok(())
}

#[test]
fn cell_paragraphs_are_checked_in_reading_order_and_only_again_after_a_change() -> Result<()> {
    let mut model = Model::default();
    let first = model.insert(Object::Paragraph("Teh".into()))?;
    let mut table = Table::new(1, 2).unwrap();
    for (column, text) in [(0, "wiht"), (1, "color")] {
        let cell = Cell {
            text: text.into(),
            ..Cell::default()
        };
        table.set(0, column, cell).unwrap();
    }
    let table = model.insert(Object::Table(table))?;
    let last = model.insert(Object::Paragraph("colr".into()))?;
    model.adopt_cells(table)?;
    let cell = |column| CellAddress {
        table,
        row: 0,
        column,
    };
    let (a, b) = (model.story(cell(0))?[0], model.story(cell(1))?[0]);
    let doc = Document::new(model)?;
    let mut engine = Spelling::default();
    engine.load(EnUs, "color")?;
    engine.load(EnGb, "colour")?;
    let mut cache = SpellingCache::default();
    let spans = Overrides::new();
    let wrong = |report: &SpellingReport| -> Vec<_> {
        report.issues.iter().map(|issue| issue.paragraph).collect()
    };
    let base = doc.snapshot()?;
    let all = [first, a, b, last];
    let report = check(&mut cache, &engine, &base, EnUs, &spans, &all)?;
    assert_eq!(wrong(&report), [first, a, last]);
    let fixed = doc.edit(base.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(a), &[(0..4, "color")])
    })?;
    let report = check(&mut cache, &engine, &fixed, EnUs, &spans, &[a])?;
    assert_eq!(wrong(&report), [first, last]);
    let undone = doc.undo(fixed.version())?;
    check(&mut cache, &engine, &undone, EnUs, &spans, &[a])?;
    let mut added = None;
    let grown = doc.edit(undone.version(), |tx| {
        added = Some(tx.insert_in_cell(cell(1), 0, Object::Paragraph("teh".into()))?);
        Ok(())
    })?;
    let added = added.unwrap();
    let report = check(&mut cache, &engine, &grown, EnUs, &spans, &[added])?;
    assert_eq!(wrong(&report), [first, a, added, last]);
    let marked = doc.edit(grown.version(), |tx| {
        let language = Format {
            language: Some("en-GB".into()),
            ..Format::default()
        };
        tx.set_text_format(b, 0..5, language)
    })?;
    let refresh = cache.refresh_document(&engine, &marked, EnUs)?;
    assert_eq!(refresh.rechecked, [b]);
    assert_eq!(wrong(&refresh.report), [first, a, added, b, last]);
    assert_eq!(refresh.report.issues[3].language, EnGb);
    let less = doc.edit(marked.version(), |tx| tx.remove(table).map(drop))?;
    let report = check(&mut cache, &engine, &less, EnUs, &spans, &[])?;
    assert_eq!(wrong(&report), [first, last]);
    Ok(())
}
