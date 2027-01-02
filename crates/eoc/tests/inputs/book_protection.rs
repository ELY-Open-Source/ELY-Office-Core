use super::*;
use eoc::SavePlan;
use eoc_model::{Capability, CellAddress, DiagnosticKind, Document, Location};

const MAIN: &str = "entry/body.xml";

fn with_rule(input: &[u8], rule: &str) -> Result<Vec<u8>> {
    let main = part(input, MAIN)?.replace("<x:sheets>", &format!("{rule}<x:sheets>"));
    with_parts(input, &[(MAIN, main.as_bytes())])
}

fn check_lock(snapshot: &Snapshot) {
    let mut locks = snapshot
        .model()
        .diagnostics()
        .filter(|d| d.kind == DiagnosticKind::ProtectedStructure);
    assert_eq!(locks.next().map(|d| &d.location), Some(&Location::Document));
    assert!(locks.next().is_none());
}

fn reject_structure_changes(doc: &Document, start: &Snapshot, replacement: &Object) -> Result<()> {
    let sheet = start.model().order()[0];
    let version = start.version();
    let denied = Some(ModelError::Restricted {
        object: None,
        level: Capability::ReadOnly,
        reason: DiagnosticKind::ProtectedStructure,
    });
    let mixed = doc.edit(version, |tx| {
        tx.replace(sheet, replacement.clone())?;
        tx.move_to(sheet, 1)
    });
    assert_eq!(mixed.err(), denied);
    let moved = doc.edit(version, |tx| tx.move_to(sheet, 1));
    assert_eq!(moved.err(), denied);
    let added = doc.edit(version, |tx| tx.insert(replacement.clone()).map(drop));
    assert_eq!(added.err(), denied);
    let copied = doc.edit(version, |tx| tx.duplicate(sheet).map(drop));
    assert_eq!(copied.err(), denied);
    let removed = doc.edit(version, |tx| tx.remove(sheet).map(drop));
    assert_eq!(removed.err(), denied);
    let current = doc.snapshot()?;
    assert_eq!(current.version(), version);
    assert_eq!(current.model().order(), start.model().order());
    assert_eq!(current.model().object(sheet)?, start.model().object(sheet)?);
    assert_eq!(doc.undo(version).err(), Some(ModelError::NothingToUndo));
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn workbook_lock_survives_loading_cell_edits_and_reopening() -> Result<()> {
    let [strict, transitional, _] = two_sheet_inputs()?;
    for (format, input) in [strict, transitional] {
        for value in ["1", "true"] {
            let rule = format!(r#"<x:workbookProtection lockStructure="{value}"/>"#);
            let bytes = with_rule(&input, &rule)?;
            with_file(&bytes, |file| {
                let modified = file.metadata()?.modified()?;
                let mut session = Session::default();
                let id = session.open_first(
                    Source {
                        file,
                        credential: None,
                    },
                    1,
                )?;
                check_lock(&session.document(id)?.snapshot()?);
                let batch = session.prepare_load(id, 1)?.ok_or(Error::Incomplete)?;
                session.publish_load(id, batch)?;
                let doc = session.document(id)?;
                let start = doc.snapshot()?;
                check_lock(&start);
                let (sheet, replacement) = revision(&start, Table)?;
                reject_structure_changes(doc, &start, &replacement)?;
                assert_eq!(
                    session.prepare_save(&start, SaveTarget::Original)?,
                    SavePlan::Unchanged
                );
                let changed = doc.edit(start.version(), |tx| tx.replace(sheet, replacement))?;
                assert!(matches!(
                    session.plan_conversion(&changed, Ods(OdfVersion::V1_4)),
                    Err(Error::Model(ModelError::Restricted {
                        object: None,
                        reason: DiagnosticKind::ProtectedStructure,
                        ..
                    }))
                ));
                let SavePlan::Write(saved) =
                    session.prepare_save(&changed, SaveTarget::Original)?
                else {
                    return Err(Error::InvalidPackage);
                };
                assert_eq!(part(&saved, MAIN)?, part(&bytes, MAIN)?);
                let reopened = session.open_bytes(&saved)?;
                assert_eq!(session.input(reopened)?, Input::Document(format));
                let copy = session.document(reopened)?;
                let round = copy.snapshot()?;
                check_lock(&round);
                let first = round.model().order()[0];
                assert_eq!(round.model().object(first)?, &object(Table, REVISED)?);
                reject_structure_changes(copy, &round, &object(Table, ORIGINAL)?)?;
                assert_eq!(file.metadata()?.modified()?, modified);
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn inactive_structure_lock_allows_copy_move_and_deletion_without_losing_metadata() -> Result<()> {
    let [strict, transitional, _] = two_sheet_inputs()?;
    for (format, input) in [strict, transitional] {
        for rule in [
            r#"<x:workbookProtection lockStructure="false"/>"#,
            r#"<x:workbookProtection lockStructure="0"/>"#,
            r#"<x:workbookProtection lockWindows="1"/>"#,
        ] {
            let bytes = with_rule(&input, rule)?;
            let (copied, removed) = sheet_order::copy_edit_delete(&bytes, format)?;
            for saved in [copied, removed] {
                assert_eq!(part(&saved, MAIN)?.matches(rule).count(), 1);
            }
        }
    }
    Ok(())
}

#[test]
fn invalid_or_duplicate_workbook_protection_fails_before_first_sheet() -> Result<()> {
    let [strict, transitional, _] = two_sheet_inputs()?;
    for (_, input) in [strict, transitional] {
        for rule in [
            r#"<x:workbookProtection lockStructure=""/>"#,
            r#"<x:workbookProtection lockStructure="yes"/>"#,
            r#"<x:workbookProtection lockStructure="false&#160;"/>"#,
            r#"<x:workbookProtection/><x:workbookProtection lockStructure="1"/>"#,
        ] {
            let bytes = with_rule(&input, rule)?;
            let mut session = Session::default();
            assert_eq!(session.open_first_bytes(&bytes, 1), Err(Error::InvalidXml));
        }
    }
    Ok(())
}

fn protected_sheet(input: &[u8], open: &str, merges: &str) -> Result<Vec<u8>> {
    let bytes = with_rule(input, r#"<x:workbookProtection lockStructure="1"/>"#)?;
    let rule = format!(
        r#"<x:sheetProtection sheet="1"/><x:protectedRanges>
        <x:protectedRange name="open" sqref="{open}"/></x:protectedRanges>{merges}</x:worksheet>"#
    );
    let front = part(&bytes, "grid/z.xml")?.replace("</x:worksheet>", &rule);
    with_parts(&bytes, &[("grid/z.xml", front.as_bytes())])
}

fn check_cells(snapshot: &Snapshot, expected: &[(u32, u32, Capability)]) -> Result<()> {
    check_lock(snapshot);
    let table = snapshot.model().order()[0];
    for &(row, column, access) in expected {
        let cell = CellAddress { table, row, column };
        assert_eq!(snapshot.model().cell_capability(cell)?, access, "{cell:?}");
    }
    Ok(())
}

fn reopen_sheet(session: &mut Session<'_>, bytes: &[u8], changed: &Snapshot) -> Result<Snapshot> {
    let saved = session.encode(changed, SaveTarget::NewFile)?;
    assert_eq!(part(&saved, MAIN)?, part(bytes, MAIN)?);
    let before = part(bytes, "grid/z.xml")?;
    let after = part(&saved, "grid/z.xml")?;
    assert_eq!(
        after.split_once("</x:sheetData>").unwrap().1,
        before.split_once("</x:sheetData>").unwrap().1
    );
    let id = session.open_bytes(&saved)?;
    let reopened = session.document(id)?.snapshot()?;
    assert_eq!(
        reopened.model().object(reopened.model().order()[0])?,
        changed.model().object(changed.model().order()[0])?
    );
    Ok(reopened)
}

#[test]
fn workbook_and_sheet_permissions_apply_independently() -> Result<()> {
    let [strict, transitional, _] = two_sheet_inputs()?;
    for (_, input) in [strict, transitional] {
        let bytes = protected_sheet(&input, "B3", "")?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let expected = [(2, 0, Capability::ReadOnly), (2, 1, Capability::Editable)];
        check_cells(&start, &expected)?;
        let (table, replacement) = revision(&start, Table)?;
        let Object::Table(mut mixed) = replacement.clone() else {
            return Err(Error::InvalidPackage);
        };
        mixed.set(2, 0, mixed.cell(2, 1).unwrap().clone())?;
        let denied = doc.edit(start.version(), |tx| {
            tx.replace(table, Object::Table(mixed))
        });
        assert_eq!(
            denied.err(),
            Some(ModelError::Restricted {
                object: Some(table),
                level: Capability::ReadOnly,
                reason: DiagnosticKind::ProtectedRegion,
            })
        );
        let changed = doc.edit(start.version(), |tx| tx.replace(table, replacement))?;
        let Object::Table(after) = changed.model().object(table)? else {
            return Err(Error::InvalidPackage);
        };
        let Object::Table(before) = start.model().object(table)? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(after.cells().count(), 1);
        assert_eq!(after.cell(2, 1).unwrap().text, REVISED);
        assert_eq!(after.grid(), before.grid());
        let reopened = reopen_sheet(&mut session, &bytes, &changed)?;
        check_cells(&reopened, &expected)?;
    }
    Ok(())
}

#[test]
fn editing_a_merged_anchor_requires_access_to_its_entire_range() -> Result<()> {
    use Capability::{Editable, Preserve, ReadOnly};

    let [strict, transitional, _] = two_sheet_inputs()?;
    for (_, input) in [strict, transitional] {
        let bytes = protected_sheet(
            &input,
            "B3 D3 F3:G3 F4 G4 H3:XFC1048576 XFD3:XFD1048575",
            r#"<x:mergeCells count="3"><x:mergeCell ref="B3:C4"/>
            <x:mergeCell ref="F3:G4"/><x:mergeCell ref="H3:XFD1048576"/></x:mergeCells>"#,
        )?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let expected = [
            (2, 1, ReadOnly),
            (2, 2, ReadOnly),
            (2, 3, Editable),
            (2, 4, ReadOnly),
            (2, 5, Editable),
            (2, 6, Preserve),
            (3, 5, Preserve),
            (2, 7, ReadOnly),
            (1_048_575, 16_383, ReadOnly),
        ];
        check_cells(&start, &expected)?;
        assert!(start.model().diagnostics().count() <= 16);
        let (table, replacement) = revision(&start, Table)?;
        let denied = doc.edit(start.version(), |tx| tx.replace(table, replacement));
        assert_eq!(
            denied.err(),
            Some(ModelError::Restricted {
                object: Some(table),
                level: ReadOnly,
                reason: DiagnosticKind::ProtectedRegion,
            })
        );
        let Object::Table(mut edited) = start.model().object(table)?.clone() else {
            return Err(Error::InvalidPackage);
        };
        for column in [3, 5] {
            edited.set_value(2, column, eoc_model::CellValue::Text(REVISED.into()))?;
        }
        let changed = doc.edit(start.version(), |tx| {
            tx.replace(table, Object::Table(edited))
        })?;
        let reopened = reopen_sheet(&mut session, &bytes, &changed)?;
        check_cells(&reopened, &expected)?;
    }
    Ok(())
}
