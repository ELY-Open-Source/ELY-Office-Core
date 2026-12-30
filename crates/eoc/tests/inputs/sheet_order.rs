use super::*;

fn reopen(bytes: &[u8], format: FileFormat, expected: &Snapshot) -> Result<()> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    assert_eq!(session.input(id)?, Input::Document(format));
    let actual = session.document(id)?.snapshot()?;
    let loaded = actual.model();
    let saved = expected.model();
    assert_eq!(loaded.order().len(), saved.order().len());
    for (&new, &old) in loaded.order().iter().zip(saved.order()) {
        assert_eq!(loaded.object(new)?, saved.object(old)?);
        assert_eq!(loaded.sheet(new), saved.sheet(old));
    }
    session.close(id)?;
    Ok(())
}

pub(super) fn copy_edit_delete(bytes: &[u8], format: FileFormat) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    let doc = session.document(id)?;
    let before = doc.snapshot()?;
    let (front, edited) = revision(&before, Table)?;
    let copied = doc.edit(before.version(), |tx| {
        let copy = tx.duplicate(front)?;
        tx.replace(copy, edited)?;
        tx.move_to(copy, 0)
    })?;
    let copy = copied.model().order()[0];
    assert_eq!(copied.model().order()[1], front);
    assert_eq!(copied.model().copy_source(copy), Some(front));
    assert_eq!(
        copied.model().object(front)?,
        &fixture_sheet(format, ORIGINAL)?
    );
    assert_eq!(
        copied.model().object(copy)?,
        &fixture_sheet(format, REVISED)?
    );
    let expanded = session.encode(&copied, SaveTarget::NewFile)?;
    reopen(&expanded, format, &copied)?;
    let deleted = doc.edit(copied.version(), |tx| tx.remove(front).map(drop))?;
    let reduced = session.encode(&deleted, SaveTarget::NewFile)?;
    assert_eq!(deleted.model().order(), &[copy, before.model().order()[1]]);
    reopen(&reduced, format, &deleted)?;
    let restored = doc.undo(deleted.version())?;
    assert_eq!(restored.model().order(), copied.model().order());
    reopen(
        &session.encode(&restored, SaveTarget::NewFile)?,
        format,
        &copied,
    )?;
    let original = doc.undo(restored.version())?;
    assert_eq!(original.model().order(), before.model().order());
    reopen(
        &session.encode(&original, SaveTarget::NewFile)?,
        format,
        &before,
    )?;
    session.close(id)?;
    Ok((expanded, reduced))
}

pub(super) fn keep_hidden(bytes: &[u8], format: FileFormat) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    let doc = session.document(id)?;
    let initial = doc.snapshot()?;
    let (front, replacement) = revision(&initial, Table)?;
    let hidden = initial.model().order()[1];
    let edited = doc.edit(initial.version(), |tx| tx.replace(front, replacement))?;
    reopen(
        &session.encode(&edited, SaveTarget::NewFile)?,
        format,
        &edited,
    )?;
    let appended = doc.edit(edited.version(), |tx| {
        tx.duplicate(front)?;
        Ok(())
    })?;
    let saved = session.encode(&appended, SaveTarget::NewFile)?;
    reopen(&saved, format, &appended)?;
    let removed = doc.edit(appended.version(), |tx| tx.remove(hidden).map(drop))?;
    reopen(
        &session.encode(&removed, SaveTarget::NewFile)?,
        format,
        &removed,
    )?;
    assert!(
        removed
            .model()
            .order()
            .iter()
            .all(|&id| removed.model().sheet(id).unwrap().visibility
                == eoc_model::SheetVisibility::Visible)
    );
    let undone = doc.undo(removed.version())?;
    let copied = doc.edit(undone.version(), |tx| {
        tx.duplicate(hidden)?;
        Ok(())
    })?;
    reopen(
        &session.encode(&copied, SaveTarget::NewFile)?,
        format,
        &copied,
    )?;
    let visibility = initial.model().sheet(hidden).unwrap().visibility;
    assert_ne!(visibility, eoc_model::SheetVisibility::Visible);
    assert_eq!(
        copied
            .model()
            .order()
            .iter()
            .filter(|&&id| copied.model().sheet(id).unwrap().visibility == visibility)
            .count(),
        2
    );
    session.close(id)?;
    Ok(saved)
}

#[test]
fn xlsx_edited_copy_outlives_source_and_drops_only_the_removed_part() -> Result<()> {
    let [strict, transitional, _] = two_sheet_inputs()?;
    for (format, input) in [strict, transitional] {
        let (expanded, reduced) = copy_edit_delete(&input, format)?;
        let shared = part(&expanded, "grid/s.xml")?;
        assert!(!shared.contains("count=") && !shared.contains("uniqueCount="));
        assert!(shared.contains(ORIGINAL));
        assert_eq!(part(&expanded, "grid/z.xml")?, part(&input, "grid/z.xml")?);
        for path in ZipArchive::new(Cursor::new(&reduced))?.file_names() {
            assert_ne!(path?, "grid/z.xml");
        }
        assert!(!part(&reduced, "entry/_rels/body.xml.rels")?.contains("../grid/z.xml"));
        assert_eq!(part(&reduced, "grid/b.xml")?, part(&input, "grid/b.xml")?);
    }
    Ok(())
}

#[test]
fn xlsx_hidden_sheet_stays_in_its_slot_when_a_visible_sheet_is_copied() -> Result<()> {
    let [strict, transitional, _] = two_sheet_inputs()?;
    for ((format, input), state) in [(strict, "hidden"), (transitional, "veryHidden")] {
        let marker = format!(r#"state="{state}" k:id="back""#);
        let main = part(&input, "entry/body.xml")?.replace(r#"k:id="back""#, &marker);
        let input = with_parts(&input, &[("entry/body.xml", main.as_bytes())])?;
        let saved = keep_hidden(&input, format)?;
        assert_eq!(part(&saved, "entry/body.xml")?.matches(&marker).count(), 1);
        assert_eq!(part(&saved, "grid/b.xml")?, part(&input, "grid/b.xml")?);
    }
    Ok(())
}
