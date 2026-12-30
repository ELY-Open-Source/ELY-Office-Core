use super::*;
use eoc::{Layout, SavePlan};
use eoc_model::{CalculatedValue, CellAddress};
use std::num::NonZeroU64;

fn stored(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut src = ZipArchive::new(Cursor::new(bytes))?;
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let plain = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    out.set_raw_comment(src.comment().into())?;
    for i in 0..src.len() {
        let mut entry = src.by_index(i)?;
        out.start_file(entry.name()?, plain)?;
        std::io::copy(&mut entry, &mut out)?;
    }
    Ok(out.finish()?.into_inner())
}

fn writing(plan: SavePlan) -> Vec<u8> {
    let SavePlan::Write(bytes) = plan else {
        panic!("expected=write")
    };
    bytes
}

#[test]
fn browsing_and_undo_preserve_the_original_and_forced_copies_reencode_every_profile() -> Result<()>
{
    for format in formats() {
        let bytes = stored(&blank_and_first(format, ORIGINAL)?.1)?;
        with_file(&bytes, |file| {
            let modified = file.metadata()?.modified()?;
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            let mut view = session.attach_view(
                id,
                Layout {
                    content_width_emu: NonZeroU64::new(6000000).unwrap(),
                    content_height_emu: NonZeroU64::new(4000000).unwrap(),
                },
            )?;
            let first = before.model().order()[0];
            session.select(&mut view, Some(first))?;
            check_contents(&before, format.app(), Some(ORIGINAL))?;
            assert_eq!(
                session.prepare_save(&before, SaveTarget::Original)?,
                SavePlan::Unchanged
            );
            let copy = writing(session.prepare_save(&before, SaveTarget::NewFile)?);
            assert_ne!(copy, bytes);
            let mut archive = ZipArchive::new(Cursor::new(&copy))?;
            assert!(
                (0..archive.len())
                    .any(|i| archive.by_index(i).unwrap().compression()
                        == CompressionMethod::Deflated)
            );
            with_file(&copy, |new_file| {
                let mut other = Session::default();
                let opened = other.open(Source {
                    file: new_file,
                    credential: None,
                })?;
                assert_eq!(other.input(opened)?, Input::Document(format));
                check_contents(
                    &other.document(opened)?.snapshot()?,
                    format.app(),
                    Some(ORIGINAL),
                )?;
                other.close(opened)?;
                Ok(())
            })?;
            let replacement = object(format.app(), REVISED)?;
            let changed = doc.edit(before.version(), |tx| tx.replace(first, replacement))?;
            let output = writing(session.prepare_save(&changed, SaveTarget::Original)?);
            verify(&output, format, Some(REVISED))?;
            assert!(doc.is_modified()?);
            let undone = doc.undo(changed.version())?;
            assert!(undone.version().revision > before.version().revision);
            assert_eq!(
                session.prepare_save(&undone, SaveTarget::Original)?,
                SavePlan::Unchanged
            );
            session.close(id)?;
            assert_eq!(file.metadata()?.modified()?, modified);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn unchanged_still_requires_a_current_source_and_a_complete_document() -> Result<()> {
    let (_, bytes) = blank_and_first(Docx(Strict), ORIGINAL)?;
    let mut session = Session::default();
    let memory = session.open_bytes(&bytes)?;
    let snapshot = session.document(memory)?.snapshot()?;
    assert_eq!(
        session.prepare_save(&snapshot, SaveTarget::Original),
        Err(Error::NeedsNewFile)
    );
    with_path(&bytes, |file, path| {
        let mut session = Session::default();
        let id = session.open(Source {
            file,
            credential: None,
        })?;
        let before = session.document(id)?.snapshot()?;
        let mut writer = std::fs::OpenOptions::new().write(true).open(path)?;
        writer.write_all(&[bytes[0] ^ 1])?;
        drop(writer);
        assert_eq!(
            session.prepare_save(&before, SaveTarget::Original),
            Err(Error::SourceChanged)
        );
        verify(
            &writing(session.prepare_save(&before, SaveTarget::NewFile)?),
            Docx(Strict),
            Some(ORIGINAL),
        )?;
        Ok(())
    })?;
    for (_, bytes) in two_sheet_inputs()? {
        with_file(&bytes, |file| {
            let mut session = Session::default();
            let id = session.open_first(
                Source {
                    file,
                    credential: None,
                },
                1,
            )?;
            let partial = session.document(id)?.snapshot()?;
            assert_eq!(
                session.prepare_save(&partial, SaveTarget::Original),
                Err(Error::Incomplete)
            );
            let batch = session.prepare_load(id, 1)?.unwrap();
            session.publish_load(id, batch)?;
            let complete = session.document(id)?.snapshot()?;
            assert_eq!(
                session.prepare_save(&complete, SaveTarget::Original)?,
                SavePlan::Unchanged
            );
            assert!(
                session
                    .prepare_save(&partial, SaveTarget::Original)
                    .is_err()
            );
            Ok(())
        })?;
    }
    Ok(())
}

fn cache_input(format: FileFormat) -> Result<(Vec<u8>, &'static str)> {
    let (pkg, doc) = Package::create(format)?;
    let bytes = pkg.encode(&doc.snapshot()?)?;
    let (path, old, updated) = match format {
        Xlsx(_) => (
            "xl/worksheets/sheet1.xml",
            "<sheetData/>",
            r#"<sheetData><row r="1"><c r="A1"><f>1+2</f><v>2</v></c></row></sheetData>"#,
        ),
        Ods(_) => (
            "content.xml",
            "<table:table-cell/>",
            r#"<table:table-cell xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2" table:formula="of:=1+2" office:value-type="float" office:value="2"><text:p>2</text:p></table:table-cell>"#,
        ),
        _ => return Err(Error::Unsupported),
    };
    let source = part(&bytes, path)?;
    assert!(source.contains(old));
    let xml = source.replace(old, updated);
    Ok((with_parts(&bytes, &[(path, xml.as_bytes())])?, path))
}

#[test]
fn only_a_new_cache_or_a_changed_recalculation_flag_requires_a_write() -> Result<()> {
    for format in formats().filter(|f| f.app() == Table) {
        let (bytes, path) = cache_input(format)?;
        with_file(&bytes, |file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            let doc = session.document(id)?;
            let initial = doc.snapshot()?;
            let cell = CellAddress {
                table: initial.model().order()[0],
                row: 0,
                column: 0,
            };
            let same = doc.publish_calculation(
                doc.begin_calculation(initial.version())?,
                [(cell, CalculatedValue::Number(2.0))],
            )?;
            assert_eq!(
                session.prepare_save(&same, SaveTarget::Original)?,
                SavePlan::Unchanged
            );
            let current = doc.publish_calculation(
                doc.begin_calculation(same.version())?,
                [(cell, CalculatedValue::Number(3.0))],
            )?;
            assert_eq!(current.version().revision, initial.version().revision);
            assert!(!doc.is_modified()?);
            let changed = writing(session.prepare_save(&current, SaveTarget::Original)?);
            let sheet = part(&changed, path)?;
            assert!(sheet.contains("1+2"));
            assert!(
                if matches!(format, Xlsx(_)) {
                    sheet.contains("<v>3</v>")
                } else {
                    sheet.contains("value=\"3\"") && sheet.contains(">3</")
                },
                "{sheet}"
            );
            let (loaded, reopened) = Package::open(&changed)?;
            assert_eq!(loaded.input(), Input::Document(format));
            let opened = reopened.snapshot()?;
            let cell = CellAddress {
                table: opened.model().order()[0],
                row: 0,
                column: 0,
            };
            let same = reopened.publish_calculation(
                reopened.begin_calculation(opened.version())?,
                [(cell, CalculatedValue::Number(3.0))],
            )?;
            assert!(!reopened.needs_write(&same)?);
            doc.mark_saved(&current)?;
            assert_eq!(
                session.prepare_save(&current, SaveTarget::Original)?,
                SavePlan::Unchanged
            );
            let mut round = doc.begin_calculation(current.version())?;
            round.set_recalculate_on_load(true);
            let recalc = doc.publish_calculation(round, [])?;
            assert!(doc.needs_write(&recalc)?);
            let plan = session.prepare_save(&recalc, SaveTarget::Original);
            if matches!(format, Xlsx(_)) {
                let out = writing(plan?);
                assert_eq!(part(&out, path)?, sheet);
                assert!(part(&out, "xl/workbook.xml")?.contains("fullCalcOnLoad="));
                let (_, saved) = Package::open(&out)?;
                let mut round = saved.begin_calculation(saved.snapshot()?.version())?;
                round.set_recalculate_on_load(true);
                let same = saved.publish_calculation(round, [])?;
                assert!(!saved.needs_write(&same)?);
            } else {
                assert_eq!(plan, Err(Error::Unrepresentable));
            }
            assert!(!doc.is_modified()?);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn confirmed_conversion_uses_the_calculated_snapshot_not_the_original_formula_cache() -> Result<()>
{
    for format in formats().filter(|f| f.app() == Table) {
        let (bytes, _) = cache_input(format)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        let table = initial.model().order()[0];
        let cell = CellAddress {
            table,
            row: 0,
            column: 0,
        };
        let mut round = doc.begin_calculation(initial.version())?;
        if matches!(format, Xlsx(_)) {
            round.set_recalculate_on_load(true);
        }
        let current = doc.publish_calculation(round, [(cell, CalculatedValue::Number(3.0))])?;
        let target = match format {
            Xlsx(_) => Ods(OdfVersion::V1_4),
            Ods(_) => Xlsx(Strict),
            _ => unreachable!(),
        };
        let plan = session.plan_conversion(&current, target)?;
        let mut expected = vec![eoc::ConversionDifference {
            subject: eoc::ConversionSubject::Format,
            effect: eoc::ConversionEffect::Rewrite,
        }];
        if matches!(format, Xlsx(_)) {
            expected.push(eoc::ConversionDifference {
                subject: eoc::ConversionSubject::Recalculation,
                effect: eoc::ConversionEffect::Discard,
            });
            assert_eq!(plan.encode(), Err(Error::ConfirmationRequired));
        }
        assert_eq!(plan.differences(), expected);
        assert_eq!(plan.requires_confirmation(), matches!(format, Xlsx(_)));
        let later = doc.publish_calculation(
            doc.begin_calculation(current.version())?,
            [(cell, CalculatedValue::Number(7.0))],
        )?;
        assert_eq!(plan.snapshot().version(), current.version());
        let output = if plan.requires_confirmation() {
            plan.encode_confirmed()?
        } else {
            plan.encode()?
        };
        let (package, reopened) = Package::open(&output)?;
        assert_eq!(package.input(), Input::Document(target));
        let result = reopened.snapshot()?;
        let Object::Table(table) = result.model().object(result.model().order()[0])? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(table.formula(0, 0), Some("=1+2"));
        assert_eq!(table.cell(0, 0).unwrap().text, "3");
        let at = CellAddress {
            table: result.model().order()[0],
            ..cell
        };
        assert_eq!(
            result.model().formula_cache(at),
            Some(&CalculatedValue::Number(3.0))
        );
        assert_eq!(
            initial.model().formula_cache(cell),
            Some(&CalculatedValue::Number(2.0))
        );
        assert_eq!(later.result(cell), Some(&CalculatedValue::Number(7.0)));
        assert_eq!(doc.snapshot()?.version(), later.version());
        assert!(doc.needs_write(&later)?);
    }
    Ok(())
}
