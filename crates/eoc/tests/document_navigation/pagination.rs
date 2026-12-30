use super::*;
use eoc::doc::{OutputPage, Pagination, PaginationError, PrintOptions, TextPosition, paginate};
use eoc::model::{Page, ParagraphFlow, Section, Snapshot};
use eoc::text::{Fonts, TextStyle};
use eoc::{Affinity, Conformance, FileError, FileFormat, Input, OdfVersion, SaveTarget, View};

const FORMATS: [FileFormat; 6] = [
    FileFormat::Docx(Conformance::Strict),
    FileFormat::Docx(Conformance::Transitional),
    FileFormat::Odt(OdfVersion::V1_2),
    FileFormat::Odt(OdfVersion::V1_3),
    FileFormat::Odt(OdfVersion::V1_4),
    FileFormat::Odt(OdfVersion::V1_4Extended),
];

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    for data in [
        include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
    ] {
        fonts.add_embedded(data.into()).unwrap();
    }
    fonts
}

fn options() -> PrintOptions {
    PrintOptions {
        default_style: TextStyle {
            families: vec!["EOC-Latn".into(), "EOC-Hans".into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    }
}

fn new_page() -> ParagraphProperties {
    ParagraphProperties {
        flow: ParagraphFlow {
            page_break_before: Some(true),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn fixture(format: FileFormat) -> Result<Vec<u8>, FileError> {
    let mut writer = Session::default();
    let id = writer.create(format)?;
    let doc = writer.document(id)?;
    let blank = doc.snapshot()?;
    let first = blank.model().order()[0];
    let snapshot = doc.edit(blank.version(), |tx| {
        tx.replace(first, Object::Paragraph("形式".into()))?;
        tx.set_paragraph_properties(
            first,
            ParagraphProperties {
                references: vec![TextReference {
                    bytes: 0..6,
                    kind: ReferenceKind::Bookmark("B".into()),
                }],
                ..Default::default()
            },
        )?;
        for value in ["1", "2", "3", "4", "012345"] {
            let p = tx.insert(Object::Paragraph(value.into()))?;
            tx.set_paragraph_properties(p, new_page())?;
        }
        Ok(())
    })?;
    writer.encode(&snapshot, SaveTarget::NewFile)
}

fn complete(cache: &mut Pagination, snapshot: &Snapshot, faces: &mut Fonts) -> Vec<OutputPage> {
    let expected = paginate(snapshot, &mut fonts(), &options()).unwrap();
    let actual = cache.finish(snapshot, faces, &options()).unwrap();
    assert_eq!(actual.len(), expected.len());
    for (page, fresh) in actual.iter().zip(&expected) {
        assert_eq!(page, fresh, "{}", fresh.physical);
    }
    expected
}

fn edge(page: &OutputPage, line: usize, index: usize, affinity: Affinity) -> TextPosition {
    let item = &page.lines[line];
    let glyph = &item.line.clusters[index];
    assert!(!glyph.rtl && glyph.advance > 0);
    let (display, x) = match affinity {
        Affinity::Before => (glyph.bytes.end, glyph.start + glyph.advance),
        Affinity::After => (glyph.bytes.start, glyph.start),
    };
    let byte = item.source.as_ref().unwrap().start + (display - item.line.bytes.start);
    TextPosition {
        target: EditTarget::Object(item.object),
        page: page.physical,
        line,
        affinity,
        byte,
        x: item.x + x,
        y: item.baseline - item.line.ascent,
    }
}

fn point(position: TextPosition) -> (i64, i64) {
    (
        position.x - i64::from(position.affinity == Affinity::Before),
        position.y,
    )
}

fn select(
    session: &Session<'_>,
    view: &mut View,
    cache: &Pagination,
    position: TextPosition,
    mode: SelectMode,
) {
    let version = session
        .document(view.document())
        .unwrap()
        .snapshot()
        .unwrap()
        .version();
    assert_eq!(
        session.point_page(view, version, cache, position.page, point(position), mode),
        Ok(Some(position))
    );
}

fn check_selection(
    session: &Session<'_>,
    view: &View,
    cache: &Pagination,
    page: &OutputPage,
    offset: usize,
) {
    let anchor = edge(page, 0, offset + 3, Affinity::Before);
    let focus = edge(page, 0, offset + 1, Affinity::After);
    let version = session
        .document(view.document())
        .unwrap()
        .snapshot()
        .unwrap()
        .version();
    assert_eq!(session.selected_text(view).unwrap(), ["123"]);
    assert_eq!(
        session.selection_positions(view, version, cache).unwrap(),
        [[Some(anchor), Some(focus)]]
    );
    assert_eq!(
        session.text_ranges(view).unwrap()[0].bytes(),
        offset + 1..offset + 4
    );
}

#[test]
fn estimated_pages_cannot_change_selection_and_navigation_rebinds_after_reflow_and_reopen()
-> Result<(), FileError> {
    for format in FORMATS {
        let mut session = Session::default();
        let id = session.open_bytes(&fixture(format)?)?;
        let mut view = session.attach_view(id, PAGE)?;
        let mut editor = session.attach_view(id, PAGE)?;
        let doc = session.document(id)?;
        let original = doc.snapshot()?;
        let version = original.version();
        let cold = paginate(&original, &mut fonts(), &options()).unwrap();
        assert_eq!(cold.len(), 6);
        let first = edge(&cold[0], 0, 0, Affinity::After);
        let start = edge(&cold[5], 0, 3, Affinity::Before);
        let end = edge(&cold[5], 0, 1, Affinity::After);
        let mut cache = Pagination::default();
        let mut faces = fonts();
        let progress = cache.through(&original, &mut faces, &options(), 1).unwrap();
        assert!(progress.confirmed >= 2 && progress.confirmed < 6);
        assert_eq!(progress.total, None);
        assert_eq!(
            session.point_page(
                &mut view,
                version,
                &cache,
                6,
                point(start),
                SelectMode::Replace
            ),
            Err(PaginationError::UnconfirmedPage(6))
        );
        assert!(session.type_text(&mut view, version, "9").is_err());
        assert!(session.text_ranges(&view)?.is_empty());
        assert_eq!(doc.snapshot()?.version(), version);
        let distant = ReferenceTarget {
            paragraph: start.target.object(),
            bytes: 1..4,
        };
        session.jump(&mut view, version, &distant)?;
        assert_eq!(
            session.selection_positions(&view, version, &cache),
            Err(PaginationError::IncompleteLayout)
        );
        assert_eq!(
            session.point_page(&mut view, version, &cache, 1, point(first), SelectMode::Add),
            Err(PaginationError::IncompleteLayout)
        );
        assert_eq!(session.selected_text(&view)?, ["123"]);
        assert!(session.go_back(&mut view, version)?);
        let progress = cache.through(&original, &mut faces, &options(), 6).unwrap();
        assert_eq!(progress.total, Some(6));
        assert_eq!(cache.complete(&original, &faces, &options()).unwrap(), cold);
        select(&session, &mut view, &cache, start, SelectMode::Replace);
        assert_eq!(
            session.selection_positions(&view, version, &cache).unwrap(),
            [[Some(start); 2]]
        );
        select(&session, &mut view, &cache, end, SelectMode::Extend);
        check_selection(&session, &view, &cache, &cold[5], 0);
        assert_eq!(
            session.point_page(&mut view, version, &cache, 1, (-1, -1), SelectMode::Replace),
            Ok(None)
        );
        for (pos, mode) in [(first, SelectMode::Extend), (end, SelectMode::Add)] {
            assert_eq!(
                session.point_page(&mut view, version, &cache, pos.page, point(pos), mode),
                Err(PaginationError::Model(ModelError::InvalidLocation))
            );
        }
        check_selection(&session, &view, &cache, &cold[5], 0);
        let index = reference_index(original.model()).unwrap();
        session.jump(&mut view, version, index.internal_link("#B").unwrap())?;
        assert_eq!(session.selected_text(&view)?, ["形式"]);
        assert_eq!(
            session.selection_positions(&view, version, &cache).unwrap()[0][0]
                .unwrap()
                .page,
            1
        );
        select(
            &session,
            &mut editor,
            &cache,
            edge(&cold[5], 0, 0, Affinity::After),
            SelectMode::Replace,
        );
        let changed = session.type_text(&mut editor, version, "9")?;
        let now = changed.version();
        assert!(matches!(
            session.point_page(
                &mut view,
                version,
                &cache,
                6,
                point(start),
                SelectMode::Replace
            ),
            Err(PaginationError::Model(ModelError::StaleRevision { .. }))
        ));
        assert_eq!(
            session.point_page(&mut view, now, &cache, 6, point(start), SelectMode::Replace),
            Err(PaginationError::StaleLayout)
        );
        assert_eq!(
            session.selection_positions(&view, now, &cache),
            Err(PaginationError::StaleLayout)
        );
        assert_eq!(session.selected_text(&view)?, ["形式"]);
        let revised = complete(&mut cache, &changed, &mut faces);
        assert!(session.go_back(&mut view, now)?);
        check_selection(&session, &view, &cache, &revised[5], 1);
        assert_eq!(session.text_ranges(&editor)?[0].bytes(), 1..1);
        assert!(!session.go_back(&mut view, now)?);
        let inserted = doc.edit(now, |tx| {
            let paragraph = tx.insert(Object::Paragraph("0".into()))?;
            tx.set_paragraph_properties(paragraph, new_page())?;
            tx.move_to(paragraph, 1)
        })?;
        let progress = cache.through(&inserted, &mut faces, &options(), 1).unwrap();
        assert_eq!(progress.previous_total, Some(6));
        assert_eq!(progress.total, None);
        assert_eq!(
            session.point_page(
                &mut view,
                inserted.version(),
                &cache,
                6,
                point(start),
                SelectMode::Replace
            ),
            Err(PaginationError::UnconfirmedPage(6))
        );
        assert_eq!(
            session.selection_positions(&view, inserted.version(), &cache),
            Err(PaginationError::IncompleteLayout)
        );
        let shifted = complete(&mut cache, &inserted, &mut faces);
        assert_eq!(shifted.len(), 7);
        check_selection(&session, &view, &cache, &shifted[6], 1);
        let undo = doc.undo(inserted.version())?;
        assert_eq!(complete(&mut cache, &undo, &mut faces), revised);
        check_selection(&session, &view, &cache, &revised[5], 1);
        let redo = doc.redo(undo.version())?;
        assert_eq!(complete(&mut cache, &redo, &mut faces), shifted);
        check_selection(&session, &view, &cache, &shifted[6], 1);
        let bytes = session.encode(&redo, SaveTarget::NewFile)?;
        let mut copy = Session::default();
        let key = copy.open_bytes(&bytes)?;
        assert_eq!(copy.input(key)?, Input::Document(format));
        let mut restored = copy.attach_view(key, PAGE)?;
        let saved = copy.document(key)?.snapshot()?;
        assert_eq!(
            copy.point_page(
                &mut restored,
                saved.version(),
                &cache,
                7,
                point(start),
                SelectMode::Replace
            ),
            Err(PaginationError::StaleLayout)
        );
        let again = complete(&mut cache, &saved, &mut faces);
        assert_eq!(again.len(), shifted.len());
        for (after, before) in again.iter().zip(&shifted) {
            assert_eq!(after.physical, before.physical);
            assert_eq!(after.displayed, before.displayed);
            assert_eq!(after.lines.len(), 1);
            let (a, b) = (&after.lines[0], &before.lines[0]);
            assert_eq!(a.text, b.text);
            assert_eq!(a.source, b.source);
            assert_eq!((a.x, a.baseline), (b.x, b.baseline));
            assert_eq!(a.line, b.line);
        }
        select(
            &copy,
            &mut restored,
            &cache,
            edge(&again[6], 0, 4, Affinity::Before),
            SelectMode::Replace,
        );
        select(
            &copy,
            &mut restored,
            &cache,
            edge(&again[6], 0, 2, Affinity::After),
            SelectMode::Extend,
        );
        check_selection(&copy, &restored, &cache, &again[6], 1);
    }
    Ok(())
}

#[test]
fn soft_page_breaks_keep_both_sides_of_one_byte_distinct_across_insertion_and_history()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let paragraph = model.insert(Object::Paragraph("形式".repeat(80)))?;
    model.set_paragraph_properties(
        paragraph,
        ParagraphProperties {
            section: Some(Box::new(Section {
                page: Page {
                    width: 4000,
                    height: 4400,
                    ..Page::default()
                },
                ..Default::default()
            })),
            ..Default::default()
        },
    )?;
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let mut left = session.attach_view(id, PAGE)?;
    let mut right = session.attach_view(id, PAGE)?;
    let doc = session.document(id)?;
    let original = doc.snapshot()?;
    let mut cache = Pagination::default();
    let mut faces = fonts();
    let old = complete(&mut cache, &original, &mut faces);
    assert!(old.len() >= 3);
    let line = old[0].lines.len() - 1;
    let last = old[0].lines[line].line.clusters.len() - 1;
    let before = edge(&old[0], line, last, Affinity::Before);
    let after = edge(&old[1], 0, 0, Affinity::After);
    assert_eq!(before.byte, after.byte);
    select(&session, &mut left, &cache, before, SelectMode::Replace);
    select(&session, &mut right, &cache, after, SelectMode::Replace);
    for (view, position) in [(&left, before), (&right, after)] {
        assert_eq!(
            session
                .selection_positions(view, original.version(), &cache)
                .unwrap(),
            [[Some(position); 2]]
        );
    }
    let edited = session.type_text(&mut right, original.version(), "形式")?;
    let updated = complete(&mut cache, &edited, &mut faces);
    assert_eq!(
        session
            .selection_positions(&left, edited.version(), &cache)
            .unwrap(),
        [[Some(before); 2]]
    );
    let next = session
        .selection_positions(&right, edited.version(), &cache)
        .unwrap()[0][0]
        .unwrap();
    assert_eq!(next.byte, after.byte + "形式".len());
    assert_eq!(next.page, 2);
    let undo = doc.undo(edited.version())?;
    assert_eq!(complete(&mut cache, &undo, &mut faces), old);
    assert_eq!(
        session
            .selection_positions(&right, undo.version(), &cache)
            .unwrap(),
        [[Some(after); 2]]
    );
    let redo = doc.redo(undo.version())?;
    assert_eq!(complete(&mut cache, &redo, &mut faces), updated);
    assert_eq!(
        session
            .selection_positions(&right, redo.version(), &cache)
            .unwrap(),
        [[Some(next); 2]]
    );
    let first = edge(&updated[0], 0, 0, Affinity::After);
    let third = edge(&updated[2], 0, 0, Affinity::After);
    select(&session, &mut right, &cache, first, SelectMode::Extend);
    select(&session, &mut right, &cache, third, SelectMode::Add);
    assert_eq!(
        session
            .selection_positions(&right, redo.version(), &cache)
            .unwrap(),
        [[Some(next), Some(first)], [Some(third); 2]]
    );
    assert_eq!(session.text_ranges(&right)?[0].bytes(), 0..next.byte);
    assert_eq!(
        session
            .selection_positions(&left, redo.version(), &cache)
            .unwrap(),
        [[Some(before); 2]]
    );
    Ok(())
}
