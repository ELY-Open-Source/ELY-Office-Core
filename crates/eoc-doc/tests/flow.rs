use std::collections::BTreeMap;
use std::sync::Arc;

use eoc_doc::{
    FieldError, PageContext, Template, apply_template, list_labels, page_layout, page_text,
};
use eoc_model::{
    Column, Document, Field, HeaderFooter, HeaderRun, ListLevel, ListSuffix, Marker, Model,
    ModelError, NumberFormat, Numbering, Object, Page, ParagraphFlow, ParagraphProperties, Section,
    SectionBreak,
};

fn levels() -> Arc<[ListLevel]> {
    [
        ListLevel {
            tab: None,
            alignment: None,
            format: Default::default(),
            marker: Marker::Number(NumberFormat::Decimal),
            start: 1,
            pattern: "%1.".into(),
            indent: Some(720),
            first_line: Some(-360),
            restart_after: None,
            suffix: ListSuffix::Tab,
        },
        ListLevel {
            tab: None,
            alignment: None,
            format: Default::default(),
            marker: Marker::Number(NumberFormat::LowerLetter),
            start: 1,
            pattern: "%1.%2".into(),
            indent: Some(1440),
            first_line: Some(-360),
            restart_after: None,
            suffix: ListSuffix::Space,
        },
        ListLevel {
            tab: None,
            alignment: None,
            format: Default::default(),
            marker: Marker::Number(NumberFormat::LowerRoman),
            start: 4,
            pattern: "%1.%2.%3".into(),
            indent: Some(2160),
            first_line: Some(-360),
            restart_after: Some(0),
            suffix: ListSuffix::Nothing,
        },
    ]
    .into()
}

#[test]
fn nested_numbering_continues_and_restarts_across_interleaved_lists() -> Result<(), ModelError> {
    let mut model = Model::default();
    let levels = levels();
    for (instance, level, restart) in [
        ("a", 0, None),
        ("a", 1, None),
        ("a", 2, None),
        ("b", 0, None),
        ("a", 1, None),
        ("a", 0, Some(7)),
        ("a", 1, None),
        ("a", 2, None),
        ("a", 0, None),
        ("b", 0, None),
    ] {
        let id = model.insert(Object::Paragraph("X".into()))?;
        model.set_paragraph_properties(
            id,
            ParagraphProperties {
                flow: ParagraphFlow {
                    numbering: Some(Numbering {
                        instance: instance.into(),
                        level,
                        restart,
                        levels: levels.clone(),
                    }),
                    ..Default::default()
                },
                ..Default::default()
            },
        )?;
        model.insert(Object::Paragraph("Y".into()))?;
    }
    let values = list_labels(&model)?;
    assert_eq!(
        values.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
        [
            "1.", "1.a", "1.a.iv", "1.", "1.b", "7.", "7.a", "7.a.v", "8.", "2."
        ]
    );
    assert_eq!(values[1].suffix, ListSuffix::Space);
    assert_eq!(values[2].first_line, -360);
    let doc = Document::new(model)?;
    let all = doc.snapshot()?;
    let without_restart = doc.edit(all.version(), |tx| {
        tx.remove(values[5].paragraph)?;
        Ok(())
    })?;
    assert_eq!(list_labels(without_restart.model())?[5].text, "1.c");
    assert_eq!(
        list_labels(doc.undo(without_restart.version())?.model())?,
        values
    );
    Ok(())
}

#[test]
fn asymmetric_columns_respect_mirrored_binding_and_reject_overflow() -> Result<(), ModelError> {
    let mut section = Section {
        page: Page {
            width: 12000,
            height: 17000,
            left: 1400,
            right: 1000,
            top: -500,
            bottom: 1000,
            gutter: 400,
            mirror: true,
            ..Default::default()
        },
        columns: vec![
            Column {
                width: 3000,
                gap_after: 200,
            },
            Column {
                width: 6000,
                gap_after: 0,
            },
        ],
        separator: true,
        ..Default::default()
    };
    let odd = page_layout(&section, 1)?;
    assert_eq!(odd.body_y, 500..16000);
    assert_eq!(odd.body_x, 1800..11000);
    assert_eq!(odd.columns, [1800..4800, 5000..11000]);
    assert_eq!(odd.separators, [4900]);
    let even = page_layout(&section, 2)?;
    assert_eq!(even.body_x, 1000..10200);
    assert_eq!(even.columns, [1000..4000, 4200..10200]);
    section.columns[0].width += 1;
    assert_eq!(page_layout(&section, 2), Err(ModelError::InvalidLocation));
    section.page.top = i32::MIN;
    assert_eq!(section.validate(), Err(ModelError::InvalidLocation));
    Ok(())
}

fn text(s: &str) -> HeaderRun {
    HeaderRun::Text(s.into())
}

#[test]
fn footer_and_header_inherit_each_variant_by_section_and_use_explicit_page_data()
-> Result<(), FieldError> {
    let mut model = Model::default();
    let root = model.insert(Object::Paragraph("a".into()))?;
    let next = model.insert(Object::Paragraph("b".into()))?;
    let continuation = model.insert(Object::Paragraph("c".into()))?;
    model.set_paragraph_properties(
        root,
        ParagraphProperties {
            section: Some(Box::new(Section {
                different_first: true,
                different_even: true,
                header: HeaderFooter {
                    first: Some(vec![HeaderRun::Field(Field::Date)]),
                    even: Some(vec![HeaderRun::Field(Field::Reference("r".into()))]),
                    odd: Some(vec![text("A")]),
                },
                footer: HeaderFooter {
                    first: Some(vec![HeaderRun::Field(Field::Page)]),
                    odd: Some(vec![
                        HeaderRun::Field(Field::Page),
                        text("/"),
                        HeaderRun::Field(Field::NumPages),
                    ]),
                    ..Default::default()
                },
                ..Default::default()
            })),
            ..Default::default()
        },
    )?;
    model.set_paragraph_properties(
        next,
        ParagraphProperties {
            section: Some(Box::new(Section {
                start: SectionBreak::OddPage,
                different_first: true,
                different_even: true,
                footer: HeaderFooter {
                    first: Some(Vec::new()),
                    ..Default::default()
                },
                number_start: Some(4),
                number_format: NumberFormat::UpperRoman,
                ..Default::default()
            })),
            ..Default::default()
        },
    )?;
    let mut context = PageContext {
        physical: 3,
        total: 7,
        starts: &BTreeMap::from([(next, 3)]),
        date: "2026-12-29",
        references: &BTreeMap::new(),
    };
    let first = page_text(&model, next, &context)?;
    assert_eq!(first.in_section, 1);
    assert_eq!(first.displayed, "IV");
    assert_eq!(first.header, "2026-12-29");
    assert_eq!(first.footer, "");
    // The printed number decides about even pages in Word: the fourth sheet is page V, the fifth page VI.
    context.physical = 4;
    let odd = page_text(&model, next, &context)?;
    assert_eq!((odd.physical, odd.in_section), (4, 2));
    assert_eq!(odd.header, "A");
    assert_eq!(odd.footer, "V/VII");
    context.physical = 5;
    assert_eq!(
        page_text(&model, next, &context),
        Err(FieldError::MissingReference {
            section: root,
            name: "r".into()
        })
    );
    let refs = BTreeMap::from([("r".into(), "B".into())]);
    context.references = &refs;
    assert_eq!(page_text(&model, continuation, &context)?.header, "B");
    context.physical = 6;
    let odd = page_text(&model, continuation, &context)?;
    assert_eq!((odd.physical, odd.in_section), (6, 4));
    assert_eq!(odd.header, "A");
    assert_eq!(odd.footer, "VII/VII");
    Ok(())
}

#[test]
fn custom_template_is_one_edit_and_cannot_overwrite_existing_content() -> Result<(), ModelError> {
    let doc = Document::new(Model::default())?;
    let snap = doc.edit(doc.snapshot()?.version(), |tx| {
        apply_template(
            tx,
            Template::Report {
                title: "A",
                author: "B",
                chapters: &[("C", "X\nY"), ("D", "Z")],
            },
        )
    })?;
    let ids = snap.model().order();
    assert_eq!(ids.len(), 7);
    assert_eq!(
        snap.model()
            .paragraph_format(ids[2])?
            .heading_level
            .unwrap()
            .get(),
        1
    );
    assert!(
        snap.model()
            .paragraph_properties(ids[2])?
            .flow
            .keep_next
            .unwrap()
    );
    let failed = doc.edit(snap.version(), |tx| {
        apply_template(
            tx,
            Template::Letter {
                date: "2026",
                recipient: "X",
                subject: "Y",
                body: "Z",
                signature: "A",
            },
        )
    });
    assert_eq!(failed.err(), Some(ModelError::InvalidLocation));
    assert!(doc.undo(snap.version())?.model().order().is_empty());
    Ok(())
}
