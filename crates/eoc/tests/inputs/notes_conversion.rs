use super::*;
use eoc::model::{
    CalculatedValue, CellAddress, CellRange, CellValue, Comment, CommentId, CommentTarget,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit,
    eval::Context,
    workbook,
};
use eoc_io::{ConversionEffect, ConversionSubject, SheetRangeOptions};

fn sheets() -> impl Iterator<Item = FileFormat> {
    formats().filter(|f| f.app() == Table)
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn note(at: CellAddress, author: &str, created_unix_ms: i64, text: &str) -> Comment {
    Comment {
        target: CommentTarget::Cell(at),
        author: author.into(),
        created_unix_ms,
        text: text.into(),
    }
}

fn check(snapshot: &Snapshot, expected: Comment, visible: bool) -> Result<CommentId> {
    let CommentTarget::Cell(address) = expected.target else {
        unreachable!()
    };
    let model = snapshot.model();
    let id = model.cell_comment(address).unwrap();
    assert_eq!(model.comment(id)?, &expected);
    assert_eq!(model.cell_note_visible(id)?, Some(visible));
    Ok(id)
}

fn reopened(bytes: &[u8], target: FileFormat) -> Result<Snapshot> {
    let (package, doc) = Package::open(bytes)?;
    assert_eq!(package.input(), Input::Document(target));
    assert!(!doc.is_read_only());
    Ok(doc.snapshot()?)
}

fn source(format: FileFormat) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let file = session.create(format)?;
    let doc = session.document(file)?;
    let start = doc.snapshot()?;
    let a = start.model().order()[0];
    let state = doc.edit(start.version(), |tx| {
        let b = workbook::add_sheet(tx, "S2")?;
        edit::set_value(tx, at(a, 2, 1), CellValue::Number(17.0))?;
        let first = tx.insert_comment(note(at(a, 2, 1), "EOC", 1_700_000_000_123, ORIGINAL))?;
        tx.set_note_visible(first, true)?;
        tx.insert_comment(note(at(b, 2, 1), "", 0, "B"))?;
        tx.insert_comment(note(at(b, 0, 0), "A", 1, "1"))?;
        Ok(())
    })?;
    session.encode(&state, SaveTarget::NewFile)
}

#[test]
fn every_sheet_profile_keeps_notes_on_reordered_sheets_even_at_identical_addresses() -> Result<()> {
    let mut pairs = 0;
    for format in sheets() {
        let bytes = source(format)?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let start = doc.snapshot()?;
        let a = start.model().order()[0];
        let b = start.model().order()[1];
        let shown = check(
            &start,
            note(at(a, 2, 1), "EOC", 1_700_000_000_123, ORIGINAL),
            true,
        )?;
        let removed = check(&start, note(at(b, 0, 0), "A", 1, "1"), false)?;
        check(&start, note(at(b, 2, 1), "", 0, "B"), false)?;
        let value = format!("  {REVISED}\t1\n2 & 3  ");
        let state = doc.edit(start.version(), |tx| {
            workbook::move_sheet(tx, b, 0)?;
            workbook::rename_sheet(tx, a, "A")?;
            tx.edit_note(shown, value.clone())?;
            tx.remove_comment(removed)?;
            let last = tx.insert_comment(note(at(b, 30, 7), "A&B", 1234, "C"))?;
            tx.set_note_visible(last, true)
        })?;
        for target in sheets().filter(|&other| other != format) {
            let plan = session.plan_conversion(&state, target)?;
            for diff in plan.differences() {
                match &diff.subject {
                    ConversionSubject::Part(path) => assert!(!path.starts_with("xl/comments")),
                    ConversionSubject::Markup { name, .. } => {
                        assert!(!matches!(
                            name.as_str(),
                            "annotation" | "creator" | "date" | "comment" | "author"
                        ));
                    }
                    _ => {}
                }
            }
            if format == Xlsx(Transitional) {
                assert!(plan.differences().iter().any(|diff| {
                    matches!(&diff.subject, ConversionSubject::Part(path) if path.ends_with(".vml"))
                }));
            }
            let output = reopened(&plan.encode_confirmed()?, target)?;
            let model = output.model();
            assert_eq!(model.comments().count(), 3);
            let a = model.sheet_by_name("A").unwrap();
            let b = model.sheet_by_name("S2").unwrap();
            assert_eq!(model.order(), &[b, a]);
            assert_eq!(model.cell_comment(at(b, 0, 0)), None);
            check(&output, note(at(b, 2, 1), "", 0, "B"), false)?;
            check(
                &output,
                note(at(a, 2, 1), "EOC", 1_700_000_000_123, &value),
                true,
            )?;
            check(&output, note(at(b, 30, 7), "A&B", 1234, "C"), true)?;
            assert_eq!(
                workbook::table(model, a)?.value(2, 1),
                CellValue::Number(17.0)
            );
            assert_eq!(workbook::table(model, b)?.value(2, 1), CellValue::Blank);
            assert_eq!(workbook::table(model, b)?.value(30, 7), CellValue::Blank);
            pairs += 1;
        }
        assert_eq!(doc.snapshot()?.version(), state.version());
        let reverted = doc.undo(state.version())?;
        assert_eq!(reverted.model().order(), &[a, b]);
        assert_eq!(
            reverted.model().comment(removed)?,
            start.model().comment(removed)?
        );
        assert_eq!(
            reverted.model().comment(shown)?,
            start.model().comment(shown)?
        );
    }
    assert_eq!(pairs, 30);
    Ok(())
}

#[test]
fn a_strict_copy_names_every_shown_note_that_excel_hides() -> Result<()> {
    for format in sheets() {
        let bytes = source(format)?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let state = session.document(file)?.snapshot()?;
        let a = state.model().order()[0];
        for target in sheets().filter(|&other| other != format) {
            let plan = session.plan_conversion(&state, target)?;
            let named = plan.differences().iter().filter_map(|diff| {
                let ConversionSubject::Note(cell) = diff.subject else {
                    return None;
                };
                assert_eq!(diff.effect, ConversionEffect::Flatten);
                Some(cell)
            });
            let named: Vec<_> = named.collect();
            if target == Xlsx(Strict) {
                assert_eq!(named, [at(a, 2, 1)], "{format:?}");
                assert_eq!(plan.encode().err(), Some(Error::ConfirmationRequired));
            } else {
                assert_eq!(named, [], "{format:?} {target:?}");
            }
        }
    }
    Ok(())
}

#[test]
fn a_part_of_a_workbook_keeps_its_notes_in_both_classes() -> Result<()> {
    for class in [Strict, Transitional] {
        let (package, document) = Package::open(&source(Xlsx(Transitional))?)?;
        let state = document.snapshot()?;
        let [a, b] = [state.model().order()[0], state.model().order()[1]];
        for (table, shown) in [(a, true), (b, false)] {
            let range = CellRange {
                table,
                first_row: 0,
                first_column: 0,
                row_count: 5,
                column_count: 5,
            };
            let options = SheetRangeOptions {
                comments: true,
                ..Default::default()
            };
            let plan = package.plan_sheet_range(&state, &[range], Xlsx(class), options)?;
            let named = plan
                .differences()
                .iter()
                .filter_map(|diff| match diff.subject {
                    ConversionSubject::Note(cell) => Some(cell),
                    _ => None,
                });
            let expected = (shown && class == Strict).then(|| at(a, 2, 1));
            assert!(named.eq(expected), "{class:?}");
            let bytes = plan.encode()?;
            let copy = reopened(&bytes, Xlsx(class))?;
            assert_eq!(copy.model().comments().count(), if shown { 1 } else { 2 });
            let comments = part(&bytes, "xl/comments1.xml")?;
            assert_eq!(comments.contains(r#"shapeId="1025""#), class == Strict);
        }
    }
    Ok(())
}

#[test]
fn recalculated_formula_note_and_visibility_use_the_planned_revision() -> Result<()> {
    for format in sheets() {
        let target = match format {
            Xlsx(_) => Ods(OdfVersion::V1_4),
            _ => Xlsx(Strict),
        };
        let mut session = Session::default();
        let file = session.create(format)?;
        let doc = session.document(file)?;
        let start = doc.snapshot()?;
        let cell = at(start.model().order()[0], 1, 2);
        let state = doc.edit(start.version(), |tx| {
            edit::set_value(tx, cell, CellValue::Formula("=1+2".into()))?;
            let id = tx.insert_comment(note(cell, "EOC", 1123, ORIGINAL))?;
            tx.set_note_visible(id, true)
        })?;
        let result = Calculator::default()
            .calculate(
                doc,
                state.version(),
                Command::Full,
                Context {
                    now: 45_000.,
                    seed: 0,
                    cell_limit: 64,
                },
            )
            .unwrap()
            .snapshot;
        assert_eq!(result.result(cell), Some(&CalculatedValue::Number(3.)));
        let key = check(&result, note(cell, "EOC", 1123, ORIGINAL), true)?;
        let plan = session.plan_conversion(&result, target)?;
        let edited = doc.edit(result.version(), |tx| {
            tx.edit_note(key, REVISED.into())?;
            tx.set_note_visible(key, false)
        })?;
        let output = reopened(&plan.encode_confirmed()?, target)?;
        let dest = at(output.model().order()[0], 1, 2);
        check(&output, note(dest, "EOC", 1123, ORIGINAL), true)?;
        assert_eq!(
            output.model().formula_cache(dest),
            Some(&CalculatedValue::Number(3.))
        );
        assert_eq!(doc.snapshot()?.version(), edited.version());
        check(&edited, note(cell, "EOC", 1123, REVISED), false)?;
    }
    Ok(())
}

#[test]
fn rich_text_and_unmodeled_attributes_require_confirmation_without_losing_visible_note_data()
-> Result<()> {
    for class in [Strict, Transitional] {
        let entries = r#"<comment ref="A1" authorId="0" xmlns:x="urn:test:notes" x:id="7"><text><r><rPr><b/></rPr><t>A</t></r><r><t>B</t></r></text></comment><comment ref="B1" authorId="1"><text><t/></text></comment>"#;
        let input = notes_xlsx::native(
            class,
            "<author>EOC</author><author>  </author>",
            entries,
            None,
        )?;
        let mut source = Session::default();
        let file = source.open_bytes(&input)?;
        let state = source.document(file)?.snapshot()?;
        let sheet = state.model().order()[0];
        check(&state, note(at(sheet, 0, 0), "EOC", 0, "AB"), false)?;
        check(&state, note(at(sheet, 0, 1), "  ", 0, ""), false)?;
        for target in sheets().filter(|f| matches!(f, Ods(_))) {
            let plan = source.plan_conversion(&state, target)?;
            for (tag, effect) in [
                ("rPr", ConversionEffect::Flatten),
                ("id", ConversionEffect::Discard),
            ] {
                assert!(plan.differences().iter().any(|d| {
                    d.effect == effect
                        && matches!(&d.subject, ConversionSubject::Markup {part, name, ..}
                        if part == "xl/comments1.xml" && name == tag)
                }));
            }
            assert!(matches!(plan.encode(), Err(Error::ConfirmationRequired)));
            let copy = reopened(&plan.encode_confirmed()?, target)?;
            let table = copy.model().order()[0];
            check(&copy, note(at(table, 0, 0), "EOC", 0, "AB"), false)?;
            check(&copy, note(at(table, 0, 1), "  ", 0, ""), false)?;
        }
        assert_eq!(
            source.document(file)?.snapshot()?.version(),
            state.version()
        );
        let saved = source.encode(&state, SaveTarget::NewFile)?;
        assert_eq!(
            part(&saved, "xl/comments1.xml")?,
            part(&input, "xl/comments1.xml")?
        );
    }
    Ok(())
}

#[test]
fn odf_annotation_style_is_reported_and_the_date_reopens_as_the_same_instant() -> Result<()> {
    let rows = r#"<table:table-row><table:table-cell><office:annotation office:display="true" xmlns:d="http://purl.org/dc/elements/1.1/"><d:creator>EOC</d:creator><d:date>1970-01-01T02:00:01.123+02:00</d:date><text:p><text:span text:style-name="A1">A</text:span></text:p><text:p>B</text:p></office:annotation></table:table-cell></table:table-row>"#;
    for format in sheets().filter(|f| matches!(f, Ods(_))) {
        let bytes = notes_ods::fixture(format, rows)?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let state = session.document(file)?.snapshot()?;
        for target in [Xlsx(Strict), Xlsx(Transitional)] {
            let plan = session.plan_conversion(&state, target)?;
            assert!(plan.differences().iter().any(|d| {
                d.effect == ConversionEffect::Discard && matches!(&d.subject,
                    ConversionSubject::Markup {part, name, ..} if part == "content.xml" && name == "style-name")
            }));
            assert!(matches!(plan.encode(), Err(Error::ConfirmationRequired)));
            let copy = reopened(&plan.encode_confirmed()?, target)?;
            let cell = at(copy.model().order()[0], 0, 0);
            check(&copy, note(cell, "EOC", 1123, "A\nB"), true)?;
        }
    }
    Ok(())
}

fn rejects_copy(input: &[u8], parts: &[&str], replies: Option<usize>) -> Result<()> {
    let mut source = Session::default();
    let file = source.open_bytes(input)?;
    let Input::Document(format) = source.input(file)? else {
        unreachable!()
    };
    let doc = source.document(file)?;
    let before = doc.snapshot()?;
    let model = before.model();
    let address = at(model.order()[0], 0, 0);
    if let Some(count) = replies {
        let id = model.cell_comment(address).unwrap();
        assert_eq!(model.cell_note_visible(id)?, None);
        assert_eq!(model.comment_thread(id)?.replies.len(), count);
    } else {
        assert_eq!(model.cell_comment(address), None);
    }
    for target in sheets().filter(|&other| other != format) {
        let result = source
            .plan_conversion(&before, target)
            .and_then(|plan| plan.encode_confirmed());
        assert!(matches!(result, Err(Error::Unrepresentable)));
    }
    let after = doc.snapshot()?;
    assert_eq!(after.version(), before.version());
    assert!(!doc.can_undo(after.version())?);
    let native = source.encode(&after, SaveTarget::NewFile)?;
    for &path in parts {
        assert_eq!(part(&native, path)?, part(input, path)?);
    }
    Ok(())
}

#[test]
fn neither_confirmation_nor_profile_changes_flatten_an_existing_thread() -> Result<()> {
    let paths = [
        "xl/threadedComments/threadedComment1.xml",
        "xl/persons/person.xml",
        "xl/comments1.xml",
    ];
    for class in [Strict, Transitional] {
        rejects_copy(&notes_xlsx::threaded(class)?, &paths, Some(2))?;
    }
    let rows = r#"<table:table-row><table:table-cell><office:annotation xmlns:l="urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0" office:name="A" l:resolved="false"><text:p>1</text:p></office:annotation></table:table-cell></table:table-row>"#;
    let input = notes_ods::fixture(Ods(OdfVersion::V1_4Extended), rows)?;
    rejects_copy(&input, &["content.xml"], Some(0))
}

#[test]
fn unparsed_or_repeated_annotations_are_not_lost_by_confirming_a_copy() -> Result<()> {
    for rows in [
        r#"<table:table-row><table:table-cell><office:annotation xmlns:x="urn:test:notes" x:thread="1"><text:p>4</text:p><x:reply>5</x:reply></office:annotation></table:table-cell></table:table-row>"#,
        r#"<table:table-row><table:table-cell table:number-columns-repeated="2"><office:annotation><text:p>4</text:p></office:annotation></table:table-cell></table:table-row>"#,
    ] {
        let input = notes_ods::fixture(Ods(OdfVersion::V1_4), rows)?;
        rejects_copy(&input, &["content.xml"], None)?;
    }
    Ok(())
}

#[test]
fn a_note_box_keeps_its_place_and_size_in_both_classes() -> Result<()> {
    const ANCHOR: &str = "<x:Anchor>2, 128, 0, 5, 5, 64, 6, 13</x:Anchor>";
    let drawing = "xl/vmlDrawing1.vml";
    let plain = source(Xlsx(Transitional))?;
    let shapes = part(&plain, drawing)?;
    let moved = shapes.replace("<x:Anchor>2, 0, 1, 0, 4, 0, 5, 0</x:Anchor>", ANCHOR);
    assert_ne!(moved, shapes);
    let bytes = with_parts(&plain, &[(drawing, moved.as_bytes())])?;
    let corners = |state: &Snapshot| {
        let model = state.model();
        let table = model.sheet_by_name("S2").map(|_| model.order()[0]).unwrap();
        let (cell, id) = model.cell_comments(table).next().unwrap();
        let place = model.cell_note_box(id).unwrap().unwrap();
        place.at((cell.row, cell.column)).map(|corner| {
            let [x, y] = corner.offset.map(|n| n / 9525);
            (corner.row, corner.column, x, y)
        })
    };
    let expected = [(0, 2, 128, 5), (6, 5, 64, 13)];
    let (package, document) = Package::open(&bytes)?;
    let state = document.snapshot()?;
    assert_eq!(corners(&state), expected);

    let strict = package
        .plan_conversion(&state, Xlsx(Strict))?
        .encode_confirmed()?;
    let (package, document) = Package::open(&strict)?;
    let state = document.snapshot()?;
    assert_eq!(corners(&state), expected);
    let back = package
        .plan_conversion(&state, Xlsx(Transitional))?
        .encode_confirmed()?;
    assert!(part(&back, drawing)?.contains(ANCHOR));

    let down = document.edit(state.version(), |tx| {
        let sheet = tx.model().order()[0];
        edit::resize(tx, sheet, edit::Axis::Rows, 0, 3, edit::Resize::Insert)
    })?;
    let expected = [(3, 2, 128, 5), (9, 5, 64, 13)];
    assert_eq!(corners(&down), expected);
    let saved = package.encode(&down)?;
    assert_eq!(corners(&reopened(&saved, Xlsx(Strict))?), expected);
    Ok(())
}
