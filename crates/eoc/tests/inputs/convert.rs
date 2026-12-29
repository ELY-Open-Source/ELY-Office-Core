use super::*;
use eoc::model::{Capability, Cell, CellAddress, CellRange, Location};
use eoc::{ConversionDifference, ConversionEffect, ConversionSubject, SavePlan};

const GRID: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const REWRITE: ConversionDifference = ConversionDifference {
    subject: ConversionSubject::Format,
    effect: ConversionEffect::Rewrite,
};

fn reopen(bytes: &[u8], target: FileFormat, level: Capability) -> Result<Snapshot> {
    with_file(bytes, |file| {
        let mut session = Session::default();
        let id = session.open(Source {
            file,
            credential: None,
        })?;
        assert_eq!(session.input(id)?, Input::Document(target));
        let document = session.document(id)?;
        assert!(!document.is_modified()? && !document.is_read_only());
        let snapshot = document.snapshot()?;
        let model = snapshot.model();
        if target.app() == Show {
            assert_eq!(model.slides().len(), 1);
            session.check_show_comment(id)?;
        }
        for &item in model.order() {
            assert_eq!(model.capability(item)?, level);
            if target.app() == Show {
                assert_eq!(model.slide_of(item)?, Some(model.slides()[0]));
            }
        }
        session.close(id)?;
        Ok(snapshot)
    })
}

#[test]
fn blank_and_plain_sheets_and_slides_convert_between_all_native_profiles() -> Result<()> {
    for source in formats().filter(|f| matches!(f.app(), Table | Show)) {
        let app = source.app();
        let (blank, filled) = blank_and_first(source, ORIGINAL)?;
        for (bytes, text) in [(blank, None), (filled, Some(ORIGINAL))] {
            with_file(&bytes, |file| {
                let modified = file.metadata()?.modified()?;
                let mut session = Session::default();
                let id = session.open(Source {
                    file,
                    credential: None,
                })?;
                let document = session.document(id)?;
                let before = document.snapshot()?;
                for target in formats().filter(|f| f.app() == app && *f != source) {
                    let plan = session.plan_conversion(&before, target)?;
                    assert_eq!(plan.target(), target);
                    assert_eq!(plan.snapshot().version(), before.version());
                    assert_eq!(plan.differences(), &[REWRITE], "{source:?} -> {target:?}");
                    assert!(!plan.requires_confirmation());
                    let converted = reopen(&plan.encode()?, target, Capability::Editable)?;
                    check_contents(&converted, app, text)?;
                }
                assert_eq!(session.input(id)?, Input::Document(source));
                assert_eq!(document.snapshot()?.version(), before.version());
                assert_eq!(
                    session.prepare_save(&before, SaveTarget::Original)?,
                    SavePlan::Unchanged
                );
                session.close(id)?;
                assert_eq!(file.metadata()?.modified()?, modified);
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn same_format_cross_application_and_foreign_snapshots_are_rejected() -> Result<()> {
    for source in formats() {
        let mut session = Session::default();
        let id = session.create(source)?;
        let before = session.document(id)?.snapshot()?;
        for target in formats().filter(|f| *f == source || f.app() != source.app()) {
            assert_eq!(
                session.plan_conversion(&before, target).err(),
                Some(Error::Unsupported),
                "{source:?} -> {target:?}"
            );
        }
        let target = source.app().ooxml(if source == source.app().ooxml(Strict) {
            Transitional
        } else {
            Strict
        });
        let mut other = Session::default();
        let second = other.create(source)?;
        let wrong = Some(Error::Model(ModelError::WrongDocument));
        assert_eq!(other.plan_conversion(&before, target).err(), wrong);
        assert_eq!(other.document(second)?.saved_revision()?, 0);
        assert_eq!(
            session.document(id)?.snapshot()?.version(),
            before.version()
        );
        session.close(id)?;
        assert_eq!(session.plan_conversion(&before, target).err(), wrong);
    }
    Ok(())
}

#[test]
fn completing_the_load_does_not_make_an_early_snapshot_convertible() -> Result<()> {
    for (source, bytes) in two_sheet_inputs()? {
        let target = match source {
            Xlsx(_) => Ods(OdfVersion::V1_4),
            Ods(_) => Xlsx(Strict),
            _ => return Err(Error::Unsupported),
        };
        let mut session = Session::default();
        let id = session.open_first_bytes(&bytes, 1)?;
        let partial = session.document(id)?.snapshot()?;
        assert_eq!(
            session.plan_conversion(&partial, target).err(),
            Some(Error::Incomplete)
        );
        let batch = session.prepare_load(id, 1)?.ok_or(Error::Incomplete)?;
        session.publish_load(id, batch)?;
        assert_eq!(
            session.plan_conversion(&partial, target).err(),
            Some(Error::Incomplete)
        );
        let complete = session.document(id)?.snapshot()?;
        let plan = session.plan_conversion(&complete, target)?;
        assert_eq!(plan.snapshot().model().order().len(), 2);
        assert_eq!(plan.snapshot().version(), complete.version());
    }
    Ok(())
}

#[test]
fn reordered_sheet_copies_keep_their_source_names_and_edits_after_source_deletion() -> Result<()> {
    for (source, bytes) in two_sheet_inputs()? {
        let (target, path) = match source {
            Xlsx(_) => (Ods(OdfVersion::V1_4), "content.xml"),
            Ods(_) => (Xlsx(Strict), "xl/workbook.xml"),
            _ => return Err(Error::Unsupported),
        };
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let document = session.document(id)?;
        let before = document.snapshot()?;
        let (front, replacement) = revision(&before, Table)?;
        let back = before.model().order()[1];
        let edited = document.edit(before.version(), |tx| {
            let copy = tx.duplicate(front)?;
            let next = tx.duplicate(copy)?;
            tx.replace(next, replacement)?;
            tx.move_to(next, 2)?;
            tx.remove(front).map(drop)
        })?;
        let &[unchanged, revised, copied] = edited.model().order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(unchanged, back);
        for item in [revised, copied] {
            assert_eq!(edited.model().copy_source(item), Some(front));
        }
        let plan = session.plan_conversion(&edited, target)?;
        let output = if matches!(source, Ods(_)) {
            let styles = ConversionDifference {
                subject: ConversionSubject::Part("styles.xml".into()),
                effect: ConversionEffect::Discard,
            };
            assert_eq!(plan.differences(), &[REWRITE, styles]);
            assert_eq!(plan.encode(), Err(Error::ConfirmationRequired));
            plan.encode_confirmed()?
        } else {
            assert_eq!(plan.differences(), &[REWRITE]);
            plan.encode()?
        };
        let opened = reopen(&output, target, Capability::Editable)?;
        let model = opened.model();
        let &[first, second, third] = model.order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(model.object(first)?, before.model().object(back)?);
        assert_eq!(model.object(second)?, &object(Table, REVISED)?);
        assert_eq!(model.object(third)?, &object(Table, ORIGINAL)?);
        let content = part(&output, path)?;
        let xml = roxmltree::Document::parse(&content).map_err(|_| Error::InvalidXml)?;
        let names: Vec<_> = xml
            .descendants()
            .filter_map(|n| match target {
                Ods(_) if n.has_tag_name((GRID, "table")) => n.attribute((GRID, "name")),
                Xlsx(_) if n.has_tag_name("sheet") => n.attribute("name"),
                _ => None,
            })
            .collect();
        let second = format!("{ORIGINAL}2");
        let third = format!("{ORIGINAL}3");
        assert_eq!(names, [REVISED, second.as_str(), third.as_str()]);
        session.close(id)?;
    }
    Ok(())
}

#[test]
fn new_merged_cells_require_confirmation_and_reopen_as_preserved_ods_ranges() -> Result<()> {
    let mut session = Session::default();
    let id = session.create(Xlsx(Strict))?;
    let document = session.document(id)?;
    let blank = document.snapshot()?;
    let table = blank.model().order()[0];
    let Object::Table(mut sheet) = blank.model().object(table)?.clone() else {
        return Err(Error::InvalidPackage);
    };
    sheet.set(
        2,
        1,
        Cell {
            text: ORIGINAL.into(),
            row_span: 2,
            column_span: 3,
            ..Cell::default()
        },
    )?;
    let edited = document.edit(blank.version(), |tx| {
        tx.replace(table, Object::Table(sheet))
    })?;
    let target = Ods(OdfVersion::V1_4);
    let plan = session.plan_conversion(&edited, target)?;
    let area = CellRange {
        table,
        first_row: 2,
        first_column: 1,
        row_count: 2,
        column_count: 3,
    };
    let loss = ConversionDifference {
        subject: ConversionSubject::Diagnostic(Location::Cells(area)),
        effect: ConversionEffect::LoseEditability,
    };
    assert_eq!(plan.differences(), &[REWRITE, loss]);
    assert!(plan.requires_confirmation());
    assert_eq!(plan.encode(), Err(Error::ConfirmationRequired));
    let bytes = plan.encode_confirmed()?;
    let opened = reopen(&bytes, target, Capability::Preserve)?;
    check_contents(&opened, Table, Some(ORIGINAL))?;
    let model = opened.model();
    let table = model.order()[0];
    let range = Location::Cells(CellRange { table, ..area });
    assert!(model.diagnostics().any(|issue| issue.location == range));
    for (row, column, expected) in [
        (2, 1, Capability::Preserve),
        (3, 3, Capability::Preserve),
        (3, 4, Capability::Editable),
    ] {
        let cell = CellAddress { table, row, column };
        assert_eq!(model.cell_capability(cell)?, expected);
    }
    let content = part(&bytes, "content.xml")?;
    let xml = roxmltree::Document::parse(&content).map_err(|_| Error::InvalidXml)?;
    let mut anchors = xml.descendants().filter(|n| {
        n.has_tag_name((GRID, "table-cell")) && n.has_attribute((GRID, "number-rows-spanned"))
    });
    let anchor = anchors.next().ok_or(Error::InvalidXml)?;
    assert!(anchors.next().is_none());
    assert_eq!(anchor.attribute((GRID, "number-rows-spanned")), Some("2"));
    assert_eq!(
        anchor.attribute((GRID, "number-columns-spanned")),
        Some("3")
    );
    let covered: Vec<_> = xml
        .descendants()
        .filter(|n| n.has_tag_name((GRID, "covered-table-cell")))
        .map(|n| n.attribute((GRID, "number-columns-repeated")))
        .collect();
    assert_eq!(covered, [Some("2"), Some("3")]);
    session.close(id)?;
    Ok(())
}

fn check_hidden_copy(bytes: &[u8], target: FileFormat, text: &str) -> Result<()> {
    let copy = reopen(bytes, target, Capability::Editable)?;
    let model = copy.model();
    let &[front, back] = model.order() else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(model.object(front)?, &object(Table, text)?);
    let Object::Table(empty) = model.object(back)? else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(empty.cells().count(), 0);
    let style = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
    let content = part(bytes, "content.xml")?;
    let xml = roxmltree::Document::parse(&content).map_err(|_| Error::InvalidXml)?;
    let mut sheets = xml
        .descendants()
        .filter(|n| n.has_tag_name((GRID, "table")));
    let first = sheets.next().ok_or(Error::InvalidXml)?;
    let second = sheets.next().ok_or(Error::InvalidXml)?;
    assert_eq!(first.attribute((GRID, "name")), Some(ORIGINAL));
    assert_eq!(second.attribute((GRID, "name")), Some(REVISED));
    let hidden = second
        .attribute((GRID, "style-name"))
        .ok_or(Error::InvalidXml)?;
    assert_ne!(first.attribute((GRID, "style-name")), Some(hidden));
    assert!(xml.descendants().any(|n| {
        n.has_tag_name((style, "style"))
            && n.attribute((style, "name")) == Some(hidden)
            && n.children().any(|p| {
                p.has_tag_name((style, "table-properties"))
                    && p.attribute((GRID, "display")) == Some("false")
            })
    }));
    Ok(())
}

#[test]
fn confirming_a_lossy_copy_uses_only_the_reviewed_snapshot_and_target() -> Result<()> {
    let [strict, transitional, _] = two_sheet_inputs()?;
    for (source, bytes) in [strict, transitional] {
        let path = "entry/body.xml";
        let workbook =
            part(&bytes, path)?.replace(r#"k:id="back""#, r#"state="veryHidden" k:id="back""#);
        let bytes = with_parts(&bytes, &[(path, workbook.as_bytes())])?;
        with_file(&bytes, |file| {
            let modified = file.metadata()?.modified()?;
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            let document = session.document(id)?;
            let before = document.snapshot()?;
            let target = Ods(OdfVersion::V1_4);
            let reviewed = session.plan_conversion(&before, target)?;
            let loss = ConversionDifference {
                subject: ConversionSubject::SheetVisibility(before.model().order()[1]),
                effect: ConversionEffect::Flatten,
            };
            assert_eq!(reviewed.differences(), &[REWRITE, loss]);
            assert!(reviewed.requires_confirmation());
            assert_eq!(reviewed.encode(), Err(Error::ConfirmationRequired));
            let (front, replacement) = revision(&before, Table)?;
            let edited = document.edit(before.version(), |tx| tx.replace(front, replacement))?;
            let current = session.plan_conversion(&edited, target)?;
            assert_eq!(reviewed.snapshot().version(), before.version());
            assert_eq!(current.snapshot().version(), edited.version());
            assert_eq!(current.differences(), reviewed.differences());
            check_hidden_copy(&reviewed.encode_confirmed()?, target, ORIGINAL)?;
            for plan in [
                &reviewed,
                &current,
                &session.plan_conversion(&before, target)?,
                &session.plan_conversion(&before, Ods(OdfVersion::V1_3))?,
            ] {
                assert_eq!(plan.encode(), Err(Error::ConfirmationRequired));
            }
            check_hidden_copy(&current.encode_confirmed()?, target, REVISED)?;
            assert_eq!(session.input(id)?, Input::Document(source));
            assert_eq!(document.snapshot()?.version(), edited.version());
            assert!(document.is_modified()?);
            assert_eq!(document.saved_revision()?, 0);
            session.check_source(id, file)?;
            session.close(id)?;
            assert_eq!(file.metadata()?.modified()?, modified);
            Ok(())
        })?;
    }
    Ok(())
}
