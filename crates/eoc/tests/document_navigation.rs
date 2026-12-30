#[path = "document_navigation/pagination.rs"]
mod pagination;

use std::num::NonZeroU64;

use eoc::doc::{ReferenceTarget, reference_index};
use eoc::model::{Model, ModelError, Object, ParagraphProperties, ReferenceKind, TextReference};
use eoc::{EditTarget, Layout, Position, SelectMode, Session};

const PAGE: Layout = Layout {
    content_width_emu: NonZeroU64::new(5_334_000).unwrap(),
    content_height_emu: NonZeroU64::new(2_857_500).unwrap(),
};

#[test]
fn jump_and_return_follow_edits_and_keep_view_histories_separate() -> Result<(), ModelError> {
    let mut model = Model::default();
    let a = model.insert(Object::Paragraph("012345".into()))?;
    let b = model.insert(Object::Paragraph("x初版往返校验文本".into()))?;
    let c = model.insert(Object::Paragraph("形势".into()))?;
    model.set_paragraph_properties(
        b,
        ParagraphProperties {
            references: vec![TextReference {
                bytes: 1..7,
                kind: ReferenceKind::Bookmark("B".into()),
            }],
            ..Default::default()
        },
    )?;
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let mut left = session.attach_view(id, PAGE)?;
    let mut right = session.attach_view(id, PAGE)?;
    let doc = session.document(id)?;
    let first = doc.snapshot()?;
    let version = first.version();
    let index = reference_index(first.model()).unwrap();
    let target = index.internal_link("#B").unwrap();
    assert!(index.internal_link("https://example.invalid/#B").is_none());
    session.select_text(
        &mut left,
        version,
        EditTarget::Object(a),
        Position::Utf8(4),
        SelectMode::Replace,
    )?;
    session.select_text(
        &mut left,
        version,
        EditTarget::Object(a),
        Position::Utf8(2),
        SelectMode::Extend,
    )?;
    session.select_targets(
        &mut right,
        version,
        &[EditTarget::Object(a), EditTarget::Object(c)],
    )?;
    session.jump(&mut left, version, target)?;
    assert_eq!(session.selected_text(&left)?, ["初版"]);
    assert_eq!(right.selection(), Some(c));
    assert!(!session.go_back(&mut right, version)?);
    session.jump(&mut right, version, target)?;
    session.jump(
        &mut left,
        version,
        &ReferenceTarget {
            paragraph: c,
            bytes: 3..3,
        },
    )?;
    assert_eq!(session.text_ranges(&left)?[0].bytes(), 3..3);
    let revised = doc.edit(version, |tx| {
        tx.replace_utf8(EditTarget::Object(a), &[(0..1, "012")])?;
        tx.replace_utf8(EditTarget::Object(b), &[(0..1, "abc")])
    })?;
    assert!(matches!(
        session.go_back(&mut left, version),
        Err(ModelError::StaleRevision { .. })
    ));
    assert_eq!(left.selection(), Some(c));
    let current = revised.version();
    assert!(session.go_back(&mut left, current)?);
    assert_eq!(session.selected_text(&left)?, ["初版"]);
    assert_eq!(session.text_ranges(&left)?[0].bytes(), 3..9);
    assert!(session.go_back(&mut left, current)?);
    let previous = session.text_ranges(&left)?[0];
    assert_eq!((previous.anchor.utf8, previous.focus.utf8), (6, 4));
    assert_eq!(session.selected_text(&left)?, ["23"]);
    assert!(!session.go_back(&mut left, current)?);
    assert!(session.go_back(&mut right, current)?);
    assert_eq!(
        right.selected_targets(),
        [EditTarget::Object(a), EditTarget::Object(c)]
    );
    assert_eq!(doc.snapshot()?.version(), current);
    Ok(())
}

#[test]
fn invalid_destinations_do_not_consume_the_history_and_undo_restores_missing_origins()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let a = model.insert(Object::Paragraph("A".into()))?;
    let b = model.insert(Object::Paragraph("a\u{301}B".into()))?;
    let mut foreign = Model::default();
    let other = foreign.insert(Object::Paragraph("X".into()))?;
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let other_id = session.add_document(foreign, None)?;
    let mut view = session.attach_view(id, PAGE)?;
    let doc = session.document(id)?;
    let initial = doc.snapshot()?.version();
    let target = ReferenceTarget {
        paragraph: b,
        bytes: 0..3,
    };
    session.select(&mut view, Some(a))?;
    for invalid in [
        ReferenceTarget {
            paragraph: other,
            bytes: 0..0,
        },
        ReferenceTarget {
            paragraph: b,
            bytes: 0..1,
        },
        ReferenceTarget {
            paragraph: b,
            bytes: 3..9,
        },
    ] {
        assert!(session.jump(&mut view, initial, &invalid).is_err());
        assert_eq!(view.selection(), Some(a));
        assert!(!session.go_back(&mut view, initial)?);
    }
    let foreign_version = session.document(other_id)?.snapshot()?.version();
    assert_eq!(
        session.jump(&mut view, foreign_version, &target),
        Err(ModelError::WrongDocument)
    );
    session.jump(&mut view, initial, &target)?;
    let removed = doc.edit(initial, |tx| {
        tx.remove(a)?;
        Ok(())
    })?;
    assert_eq!(
        session.go_back(&mut view, removed.version()),
        Err(ModelError::MissingObject(a))
    );
    assert_eq!(view.selection(), Some(b));
    let restored = doc.undo(removed.version())?;
    assert!(session.go_back(&mut view, restored.version())?);
    assert_eq!(view.selection(), Some(a));
    assert!(!session.go_back(&mut view, restored.version())?);
    Ok(())
}

#[test]
fn jump_to_explicit_page_starts_inside_a_reopened_paragraph_and_follow_an_earlier_break()
-> Result<(), eoc::FileError> {
    use eoc::model::{Break, Snapshot};
    use eoc::{Conformance, FileFormat, SaveTarget};

    const TEXT: &str = "中\n1\t2\n3\n4\n1250.00";
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut writer = Session::default();
        let source = writer.create(FileFormat::Docx(class))?;
        let document = writer.document(source)?;
        let base = document.snapshot()?;
        let first = base.model().order()[0];
        let written = document.edit(base.version(), |tx| {
            tx.replace(first, Object::Paragraph(TEXT.into()))?;
            tx.set_paragraph_properties(
                first,
                ParagraphProperties {
                    breaks: vec![(3, Break::Page), (7, Break::Column), (11, Break::Page)],
                    ..ParagraphProperties::default()
                },
            )
        })?;
        let package = writer.encode(&written, SaveTarget::NewFile)?;
        let mut session = Session::default();
        let id = session.open_bytes(&package)?;
        let mut view = session.attach_view(id, PAGE)?;
        let doc = session.document(id)?;
        let original = doc.snapshot()?;
        let paragraph = original.model().order()[0];
        let target = EditTarget::Object(paragraph);
        assert_eq!(target.text(original.model())?, TEXT);
        // Only explicit page starts are resolved here. A paragraph can span several pages.
        let page_starts = |snapshot: &Snapshot| -> Result<Vec<ReferenceTarget>, ModelError> {
            let props = snapshot.model().paragraph_properties(paragraph)?;
            let mut starts = vec![ReferenceTarget {
                paragraph,
                bytes: 0..0,
            }];
            for &(byte, kind) in &props.breaks {
                if kind == Break::Page {
                    let start = byte + '\n'.len_utf8();
                    starts.push(ReferenceTarget {
                        paragraph,
                        bytes: start..start,
                    });
                }
            }
            Ok(starts)
        };
        let pages = page_starts(&original)?;
        assert_eq!(pages.len(), 3);
        let version = original.version();
        session.select_text(
            &mut view,
            version,
            target,
            Position::Utf8(3),
            SelectMode::Replace,
        )?;
        session.jump(&mut view, version, &pages[1])?;
        assert_eq!(session.text_ranges(&view)?[0].bytes(), 4..4);
        session.jump(&mut view, version, &pages[2])?;
        assert_eq!(session.text_ranges(&view)?[0].bytes(), 12..12);
        assert_eq!(
            &target.text(original.model())?[pages[2].bytes.start..],
            "1250.00"
        );
        assert!(!doc.is_modified()?);
        let inserted = doc.edit(version, |tx| {
            tx.replace_utf8(target, &[(0..0, "0\n")])?;
            let mut props = tx.model().paragraph_properties(paragraph)?.clone();
            props.breaks.insert(0, (1, Break::Page));
            tx.set_paragraph_properties(paragraph, props)
        })?;
        let current = inserted.version();
        let shifted = page_starts(&inserted)?;
        assert_eq!(shifted.len(), 4);
        assert!(matches!(
            session.jump(&mut view, version, &pages[1]),
            Err(ModelError::StaleRevision { .. })
        ));
        assert_eq!(session.text_ranges(&view)?[0].bytes(), 14..14);
        assert!(session.go_back(&mut view, current)?);
        assert_eq!(session.text_ranges(&view)?[0].bytes(), 6..6);
        session.jump(&mut view, current, &shifted[3])?;
        let at = session.text_ranges(&view)?[0].focus.utf8;
        assert_eq!(&target.text(inserted.model())?[at..], "1250.00");
        let restored = doc.undo(current)?;
        let again = page_starts(&restored)?;
        assert_eq!(again, pages);
        let version = restored.version();
        assert!(session.go_back(&mut view, version)?);
        assert_eq!(session.text_ranges(&view)?[0].bytes(), 4..4);
        session.jump(&mut view, version, &again[2])?;
        assert_eq!(session.text_ranges(&view)?[0].bytes(), 12..12);
        assert!(session.go_back(&mut view, version)?);
        assert!(session.go_back(&mut view, version)?);
        assert_eq!(session.text_ranges(&view)?[0].bytes(), 3..3);
        assert!(!session.go_back(&mut view, version)?);
        assert!(!doc.is_modified()?);
        assert_eq!(doc.snapshot()?.version(), version);
    }
    Ok(())
}

#[test]
fn jump_from_outline_to_backward_search_matches_across_runs_and_return_to_the_original_caret()
-> Result<(), eoc::FindError> {
    use eoc::model::ParagraphFormat;
    use eoc::{Direction, FindScope, Search, SearchOptions};
    use std::num::NonZeroU32;

    let mut model = Model::default();
    let heading = model.insert(Object::Paragraph("0形式".into()))?;
    model.set_paragraph_format(
        heading,
        ParagraphFormat {
            heading_level: NonZeroU32::new(1),
            ..ParagraphFormat::default()
        },
    )?;
    let body = model.insert(Object::Paragraph("e\u{301}形式 形式".into()))?;
    model.record_text_runs(body, &[0..1, 1..3, 3..6, 6..9, 9..13, 13..16])?;
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let mut view = session.attach_view(id, PAGE)?;
    let doc = session.document(id)?;
    let original = doc.snapshot()?;
    let version = original.version();
    let index = reference_index(original.model()).unwrap();
    session.select_text(
        &mut view,
        version,
        EditTarget::Object(body),
        Position::Utf8(3),
        SelectMode::Replace,
    )?;
    session.jump(&mut view, version, &index.outline[0].target)?;
    assert_eq!(session.selected_text(&view)?, ["0形式"]);
    let search = Search::new(
        "形式",
        SearchOptions {
            direction: Direction::Backward,
            ..SearchOptions::default()
        },
    )?;
    let matches = session.find_text(version, &search, FindScope::Document, || false)?;
    assert_eq!(matches.len(), 3);
    assert_eq!(session.selected_text(&view)?, ["0形式"]);
    for (hit, (paragraph, bytes)) in
        matches
            .iter()
            .zip([(body, 10..16), (body, 3..9), (heading, 1..7)])
    {
        assert_eq!(hit.target, EditTarget::Object(paragraph));
        assert_eq!(hit.bytes(), bytes);
        let target = ReferenceTarget {
            paragraph: hit.target.object(),
            bytes: hit.bytes(),
        };
        session.jump(&mut view, version, &target)?;
        assert_eq!(session.text_ranges(&view)?, [*hit]);
        assert_eq!(session.selected_text(&view)?, ["形式"]);
    }
    assert!(!doc.is_modified()?);
    let changed = doc.edit(version, |tx| {
        tx.replace_utf8(EditTarget::Object(body), &[(0..0, "中")])
    })?;
    let current = changed.version();
    assert!(matches!(
        session.find_text(version, &search, FindScope::Document, || false),
        Err(eoc::FindError::Model(ModelError::StaleRevision { .. }))
    ));
    for bytes in [6..12, 13..19] {
        assert!(session.go_back(&mut view, current)?);
        assert_eq!(view.selection(), Some(body));
        assert_eq!(session.text_ranges(&view)?[0].bytes(), bytes);
        assert_eq!(session.selected_text(&view)?, ["形式"]);
    }
    assert!(session.go_back(&mut view, current)?);
    assert_eq!(session.selected_text(&view)?, ["0形式"]);
    assert!(session.go_back(&mut view, current)?);
    assert_eq!(session.text_ranges(&view)?[0].bytes(), 6..6);
    assert!(!session.go_back(&mut view, current)?);
    assert_eq!(doc.snapshot()?.version(), current);
    Ok(())
}
