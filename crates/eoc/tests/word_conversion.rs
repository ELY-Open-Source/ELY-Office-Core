use eoc::model::{
    Break, CellLayout, ContentControl, NamedStyle, Object, ParagraphProperties, PreferredWidth,
    Style, StyleKind, Table, TableLayout, Theme, ThemeColor, ThemeFont,
};
use eoc::{
    Conformance, ConversionEffect, ConversionSubject, FileError, FileFormat, OdfVersion,
    SaveTarget, Session,
};

type Result<T> = std::result::Result<T, FileError>;

#[test]
fn conversion_lists_new_manual_breaks_theme_and_controls_before_flattening() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut session = Session::default();
        let file = session.create(FileFormat::Docx(class))?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let text = "1\n2\n3";
        let control = ContentControl {
            bytes: 0..1,
            tag: "1".into(),
            alias: None,
            lock_content: false,
            lock_control: false,
        };
        let edit = doc.edit(before.version(), |tx| {
            tx.replace(id, Object::Paragraph(text.into()))?;
            tx.set_theme(Theme {
                major: "F1".into(),
                minor: "F2".into(),
                colors: [(ThemeColor::Accent1, [30, 90, 120])].into(),
            })?;
            let mut name = NamedStyle::new("P1", StyleKind::Paragraph);
            name.theme_font = Some(ThemeFont::Major);
            name.theme_color = Some(ThemeColor::Accent1);
            let style = tx.insert_named_style(name, Style::default())?;
            tx.set_style(id, Some(style))?;
            tx.set_paragraph_properties(
                id,
                ParagraphProperties {
                    controls: vec![control.clone()],
                    breaks: vec![(1, Break::Page), (3, Break::Column)],
                    ..Default::default()
                },
            )
        })?;
        for v in [
            OdfVersion::V1_2,
            OdfVersion::V1_3,
            OdfVersion::V1_4,
            OdfVersion::V1_4Extended,
        ] {
            let plan = session.plan_conversion(&edit, FileFormat::Odt(v))?;
            let expected = [
                (
                    ConversionSubject::ContentControl {
                        object: id,
                        bytes: 0..1,
                    },
                    ConversionEffect::LoseEditability,
                ),
                (
                    ConversionSubject::ManualBreak {
                        object: id,
                        byte: 1,
                    },
                    ConversionEffect::Flatten,
                ),
                (
                    ConversionSubject::ManualBreak {
                        object: id,
                        byte: 3,
                    },
                    ConversionEffect::Flatten,
                ),
                (ConversionSubject::Theme, ConversionEffect::Flatten),
            ];
            for (subject, effect) in expected {
                assert!(
                    plan.differences()
                        .iter()
                        .any(|d| d.subject == subject && d.effect == effect)
                );
            }
            assert_eq!(plan.encode(), Err(FileError::ConfirmationRequired));
            let bytes = plan.encode_confirmed()?;
            let mut next = Session::default();
            let target = next.open_bytes(&bytes)?;
            let written = next.document(target)?.snapshot()?;
            let model = written.model();
            let p = model.order()[0];
            assert_eq!(model.object(p)?, &Object::Paragraph(text.into()));
            let props = model.paragraph_properties(p)?;
            assert!(props.breaks.is_empty() && props.controls.is_empty());
            let named = model.object_style(p)?.unwrap();
            let format = model.resolve_style(named)?;
            assert_eq!(format.font_family.as_deref(), Some("F1"));
            assert_eq!(format.color_rgb, Some([30, 90, 120]));
            let doc = next.document(target)?;
            let unsupported = doc.edit(written.version(), |tx| {
                tx.set_paragraph_properties(
                    p,
                    ParagraphProperties {
                        controls: vec![control.clone()],
                        ..Default::default()
                    },
                )
            })?;
            assert_eq!(
                next.encode(&unsupported, SaveTarget::NewFile),
                Err(FileError::Unrepresentable)
            );
        }
        assert_eq!(doc.snapshot()?.version(), edit.version());
        assert_eq!(edit.model().paragraph_properties(id)?.controls, [control]);
        let changed = doc.edit(edit.version(), |tx| {
            let mut props = tx.model().paragraph_properties(id)?.clone();
            props.controls[0].lock_content = true;
            tx.set_paragraph_properties(id, props)
        })?;
        assert!(matches!(
            session.plan_conversion(&changed, FileFormat::Odt(OdfVersion::V1_4)),
            Err(FileError::Model(eoc::model::ModelError::Restricted {
                object: Some(locked),
                reason: eoc::model::DiagnosticKind::ProtectedRegion,
                ..
            })) if locked == id
        ));
    }
    Ok(())
}

#[test]
fn odt_tables_keep_column_widths_and_list_the_preferred_widths_they_lose() -> Result<()> {
    use PreferredWidth::{Auto, Percent, Twips};
    let table = |fixed, whole, cells: [Option<PreferredWidth>; 2], nested| {
        let mut table = Table::new(1, 2).unwrap();
        let mut layout = TableLayout {
            fixed,
            preferred_width: whole,
            widths: vec![1500, 3000],
            ..Default::default()
        };
        for (column, preferred_width) in (0..).zip(cells) {
            let cell = CellLayout {
                preferred_width,
                ..Default::default()
            };
            layout.cells.insert((0, column), cell);
        }
        if let Some(child) = nested {
            layout.cells.entry((0, 1)).or_default().nested = vec![(0, child)];
        }
        table.set_document_layout(layout).unwrap();
        table
    };
    let own = [Some(Twips(1500)), Some(Twips(3000))];
    let plain = table(true, None, [None; 2], None);
    for (input, output) in [
        (table(true, Some(Twips(4500)), own, None), Some(&plain)),
        (table(false, Some(Auto), own, None), Some(&plain)),
        (table(true, None, own, None), Some(&plain)),
        (
            table(true, None, [None; 2], Some(table(true, None, own, None))),
            Some(&table(true, None, [None; 2], Some(plain.clone()))),
        ),
        (table(true, Some(Percent(5000)), [None; 2], None), None),
        (table(true, Some(Twips(9000)), own, None), None),
        (table(true, None, [Some(Twips(3000)), None], None), None),
    ] {
        let mut session = Session::default();
        let file = session.create(FileFormat::Docx(Conformance::Transitional))?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let mut added = None;
        let edit = doc.edit(before.version(), |tx| {
            added = Some(tx.insert(Object::Table(input.clone()))?);
            Ok(())
        })?;
        let plan = session.plan_conversion(&edit, FileFormat::Odt(OdfVersion::V1_4))?;
        let listed = plan.differences().iter().any(|d| {
            d.subject == ConversionSubject::PreferredWidths(added.unwrap())
                && d.effect == ConversionEffect::Flatten
        });
        assert_eq!(listed, output.is_some(), "{input:?}");
        let result = plan.encode_confirmed();
        let Some(output) = output else {
            assert_eq!(result, Err(FileError::Unrepresentable), "{input:?}");
            continue;
        };
        let mut next = Session::default();
        let target = next.open_bytes(&result?)?;
        let written = next.document(target)?.snapshot()?;
        let model = written.model();
        let tables = model
            .order()
            .iter()
            .filter(|&&id| matches!(model.object(id), Ok(Object::Table(_))))
            .map(|&id| model.plain_table(id).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(tables.iter().collect::<Vec<_>>(), [output]);
    }
    Ok(())
}
