use super::*;
use eoc::SavePlan;
use eoc_model::{Capability, CellAddress, DiagnosticKind, Location};

fn permissions(snapshot: &Snapshot, app: DocumentApp) -> Result<()> {
    let model = snapshot.model();
    let &[front, locked] = model.order() else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(model.capability(locked)?, Capability::ReadOnly);
    if app == Table {
        for (column, expected) in [(0, Capability::ReadOnly), (1, Capability::Editable)] {
            let at = CellAddress {
                table: front,
                row: 2,
                column,
            };
            assert_eq!(model.cell_capability(at)?, expected);
        }
    } else {
        assert_eq!(model.capability(front)?, Capability::Editable);
    }
    for d in model
        .diagnostics()
        .filter(|d| d.kind == DiagnosticKind::ProtectedRegion)
    {
        assert_eq!(d.level, Capability::ReadOnly);
        assert!(d.location.object().is_some());
        assert!(!d.blocks_save);
    }
    model.check_save()?;
    Ok(())
}

fn roundtrip(format: FileFormat, bytes: &[u8], path: &str) -> Result<()> {
    let app = format.app();
    let source = part(bytes, path)?;
    let expected = source.replacen(&format!(">{ORIGINAL}<"), &format!(">{REVISED}<"), 1);
    assert_ne!(source, expected);
    with_file(bytes, |file| {
        let mut session = Session::default();
        let id = session.open(Source {
            file,
            credential: None,
        })?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        permissions(&start, app)?;
        let front = start.model().order()[0];
        let other = start.model().order()[1];
        let replacement = if app == Table {
            revision(&start, Table)?.1
        } else {
            object(app, REVISED)?
        };
        let denied = |id| ModelError::Restricted {
            object: Some(id),
            level: Capability::ReadOnly,
            reason: DiagnosticKind::ProtectedRegion,
        };
        let mut conflict = replacement.clone();
        if let Object::Table(grid) = &mut conflict {
            grid.set(2, 0, grid.cell(2, 1).unwrap().clone())?;
        }
        let mixed = doc.edit(start.version(), |tx| {
            tx.replace(front, conflict)?;
            if app != Table {
                tx.replace(other, replacement.clone())?;
            }
            Ok(())
        });
        let protected = if app == Table { front } else { other };
        assert_eq!(mixed.err(), Some(denied(protected)));
        let copy = doc.edit(start.version(), |tx| tx.duplicate(other).map(drop));
        assert_eq!(copy.err(), Some(denied(other)));
        assert_eq!(doc.snapshot()?.version(), start.version());
        assert_eq!(
            doc.undo(start.version()).err(),
            Some(ModelError::NothingToUndo)
        );
        assert_eq!(
            session.prepare_save(&start, SaveTarget::Original)?,
            SavePlan::Unchanged
        );

        let edited = doc.edit(start.version(), |tx| tx.replace(front, replacement.clone()))?;
        let target = match format {
            Docx(_) | Xlsx(_) | Pptx(_) => app.odf(OdfVersion::V1_4),
            _ => app.ooxml(Strict),
        };
        if matches!(format, Xlsx(_)) {
            // Excel saves a worksheet that is protected without a password as ODS too, and it stays protected.
            let bytes = session
                .plan_conversion(&edited, target)?
                .encode_confirmed()?;
            let (package, converted) = Package::open(&bytes)?;
            assert_eq!(package.input(), Input::Document(target));
            permissions(&converted.snapshot()?, app)?;
        } else {
            let refused = session.plan_conversion(&edited, target).err();
            let named = if app == Table {
                matches!(
                    refused,
                    Some(Error::Model(ModelError::Restricted {
                        object: Some(_),
                        reason: DiagnosticKind::ProtectedRegion,
                        ..
                    }))
                )
            } else {
                refused == Some(denied(other).into())
            };
            assert!(named, "{format:?} {refused:?}");
        }
        for target in [SaveTarget::Original, SaveTarget::NewFile] {
            let SavePlan::Write(saved) = session.prepare_save(&edited, target)? else {
                return Err(Error::InvalidPackage);
            };
            let (package, reopened) = Package::open(&saved)?;
            assert_eq!(package.input(), Input::Document(format));
            assert_eq!(package.part(path)?, expected.as_bytes());
            assert_eq!(package.parts().len(), session.parts(id)?.len());
            for item in session.parts(id)?.filter(|item| item.name != path) {
                assert_eq!(package.part(item.name)?, session.part(id, item.name)?);
            }
            let round = reopened.snapshot()?;
            permissions(&round, app)?;
            let ids = round.model().order();
            assert_eq!(round.model().object(ids[0])?, &replacement);
            assert_eq!(round.model().object(ids[1])?, start.model().object(other)?);
            let locked = reopened.edit(round.version(), |tx| tx.duplicate(ids[1]).map(drop));
            assert_eq!(locked.err(), Some(denied(ids[1])));
        }
        assert!(doc.is_modified()?);
        doc.mark_saved(&edited)?;
        assert!(!doc.is_modified()?);
        assert_eq!(session.part(id, path)?, source.as_bytes());
        Ok(())
    })
}

#[test]
fn word_exception_and_unprotected_odt_paragraph_preserve_the_locked_sibling() -> Result<()> {
    for class in [Strict, Transitional] {
        let base = word_policy::protected(class, false)?;
        let path = "entry/body.xml";
        let body = part(&base, path)?.replace(
            "<d:sectPr/>",
            r#"<d:p><d:bookmarkStart d:id="2" d:name="fixed"/><d:r><d:t>1</d:t></d:r>
            <d:bookmarkEnd d:id="2"/></d:p><d:sectPr/>"#,
        );
        let input = with_parts(&base, &[(path, body.as_bytes())])?;
        roundtrip(Docx(class), &input, path)?;
    }
    for format in formats().filter(|f| matches!(f, Odt(_))) {
        let (_, base) = blank_and_first(format, ORIGINAL)?;
        let path = "content.xml";
        let body = part(&base, path)?.replace(
            "</office:text>",
            r#"<text:section text:name="fixed" text:protected="true">
            <text:p>1</text:p></text:section></office:text>"#,
        );
        let input = with_parts(&base, &[(path, body.as_bytes())])?;
        roundtrip(format, &input, path)?;
    }
    Ok(())
}

#[test]
fn editable_cell_preserves_a_locked_neighbor_and_a_whole_locked_sheet() -> Result<()> {
    for (format, base) in two_sheet_inputs()? {
        let (input, path) = match format {
            Xlsx(_) => {
                let path = "grid/z.xml";
                let first = part(&base, path)?;
                let (head, _) = first.split_once("<x:sheetData>").ok_or(Error::InvalidXml)?;
                let first = format!(
                    r#"{head}<x:sheetData><x:row r="3">
                    <x:c r="A3" t="s"><x:v>0</x:v></x:c>
                    <x:c r="B3" t="inlineStr"><x:is><x:t>{ORIGINAL}</x:t></x:is></x:c>
                    </x:row></x:sheetData><x:sheetProtection sheet="1"/><x:protectedRanges>
                    <x:protectedRange name="open" sqref="B3"/></x:protectedRanges></x:worksheet>"#
                );
                let second = part(&base, "grid/b.xml")?.replace(
                    "<x:sheetData/>",
                    r#"<x:sheetData/><x:sheetProtection sheet="true"/>"#,
                );
                let input = with_parts(
                    &base,
                    &[(path, first.as_bytes()), ("grid/b.xml", second.as_bytes())],
                )?;
                (input, path)
            }
            Ods(_) => {
                let path = "content.xml";
                let xml = part(&base, path)?
                    .replacen(
                        "<b:table-row><b:table-cell/>",
                        r#"<b:table-row><b:table-cell b:protected="1" o:value-type="string"><t:p>1</t:p></b:table-cell>"#,
                        1,
                    )
                    .replace(
                        &format!(r#"<b:table b:name="{REVISED}">"#),
                        &format!(r#"<b:table b:name="{REVISED}" b:protected="true">"#),
                    );
                (with_parts(&base, &[(path, xml.as_bytes())])?, path)
            }
            _ => return Err(Error::InvalidPackage),
        };
        roundtrip(format, &input, path)?;
    }
    Ok(())
}

#[test]
fn editing_one_textbox_keeps_another_locked_by_shape_or_layer() -> Result<()> {
    for format in formats().filter(|f| f.app() == Show) {
        let (_, base) = blank_and_first(format, ORIGINAL)?;
        let (path, xml) = match format {
            Pptx(_) => {
                let path = "ppt/slides/slide1.xml";
                let source = part(&base, path)?;
                let doc = roxmltree::Document::parse(&source).map_err(|_| Error::InvalidXml)?;
                let shape = doc
                    .descendants()
                    .find(|n| n.has_tag_name("sp"))
                    .ok_or(Error::InvalidXml)?;
                let original = &source[shape.range()];
                let locked = original
                    .replace(r#"id="2""#, r#"id="3""#)
                    .replace("TextBox 1", "TextBox 2")
                    .replace(ORIGINAL, "1")
                    .replace(
                        r#"<p:cNvSpPr txBox="1"/>"#,
                        r#"<p:cNvSpPr txBox="1"><a:spLocks noTextEdit="1"/></p:cNvSpPr>"#,
                    );
                (
                    path,
                    source.replace(original, &format!("{original}{locked}")),
                )
            }
            Odp(_) => {
                let path = "content.xml";
                let body = part(&base, path)?
                    .replace(
                        "<draw:frame ",
                        r#"<draw:layer-set><draw:layer draw:name="fixed" draw:protected="true"/></draw:layer-set><draw:frame "#,
                    )
                    .replace(
                        "</draw:page>",
                        r#"<draw:frame draw:layer="fixed" svg:x="1cm" svg:y="2cm" svg:width="3cm" svg:height="1cm">
                        <draw:text-box><text:p>1</text:p></draw:text-box></draw:frame></draw:page>"#,
                    );
                (path, body)
            }
            _ => return Err(Error::InvalidPackage),
        };
        let input = with_parts(&base, &[(path, xml.as_bytes())])?;
        roundtrip(format, &input, path)?;
    }
    Ok(())
}

#[test]
fn unscoped_protection_still_blocks_all_writes() -> Result<()> {
    for location in [
        Location::Document,
        Location::Source {
            part: "content.xml".into(),
            bytes: 1..10,
            object: None,
        },
    ] {
        let mut model = eoc_model::Model::default();
        let paragraph = model.insert(object(Doc, ORIGINAL)?)?;
        model.report(DiagnosticKind::ProtectedRegion, location)?;
        let doc = eoc_model::Document::new(model)?;
        let start = doc.snapshot()?;
        let error = ModelError::Restricted {
            object: None,
            level: Capability::ReadOnly,
            reason: DiagnosticKind::ProtectedRegion,
        };
        assert_eq!(start.model().check_save(), Err(error));
        assert_eq!(doc.mark_saved(&start), Err(error));
        let change = doc.edit(start.version(), |tx| {
            tx.replace(paragraph, Object::Paragraph(REVISED.into()))
        });
        assert_eq!(change.err(), Some(error));
        assert_eq!(doc.snapshot()?.version(), start.version());
    }
    Ok(())
}
