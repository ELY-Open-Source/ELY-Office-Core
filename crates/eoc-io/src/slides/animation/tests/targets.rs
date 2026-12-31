use super::*;
use crate::{OdfVersion, odf::CONTENT};
use eoc_model::{
    AnimationSplit as Split, CellRange, CellValue, Chart, ChartKind, Document, EditTarget, Object,
    Series, SlideRect, Snapshot, Table,
};

const TEXT: &str = "a👩‍🚀b\n形式 two\nlast";
const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn create(
    format: FileFormat,
    shape: Shape,
    make: impl FnOnce(ObjectId) -> Vec<EffectNode>,
) -> Result<Parts> {
    let (pkg, doc) = Package::create(format)?;
    let start = doc.snapshot()?;
    let page = start.model().slides()[0];
    let state = doc.edit(start.version(), |tx| {
        let id = tx.insert_on_slide(
            page,
            Drawing {
                left_emu: 180_000,
                top_emu: 180_000,
                width_emu: 1_440_000,
                height_emu: 720_000,
                shape,
            },
        )?;
        tx.set_slide_animations(page, make(id))
    })?;
    Parts::read(&pkg.encode(&state)?)
}

fn effect(id: ObjectId, build: Build) -> EffectNode {
    EffectNode {
        build,
        ..EffectNode::new(id, Effect::FadeIn)
    }
}

fn split(id: ObjectId, build: Build, split: Split, backwards: bool) -> EffectNode {
    EffectNode {
        split,
        backwards,
        interval_ms: 40,
        ..effect(id, build)
    }
}

fn open(parts: &Parts) -> Result<(Package, Document, Snapshot)> {
    let (pkg, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    Ok((pkg, doc, state))
}

fn effects(state: &Snapshot) -> Result<&[EffectNode]> {
    let model = state.model();
    Ok(model.slide_animations(model.slides()[0])?)
}

fn builds(state: &Snapshot) -> Result<Vec<Build>> {
    Ok(effects(state)?.iter().map(|e| e.build).collect())
}

fn text_targets(id: ObjectId) -> Vec<EffectNode> {
    vec![
        effect(id, Build::Background),
        effect(id, Build::Paragraph(2)),
        effect(id, Build::Paragraph(1)),
        effect(id, Build::TextRange { start: 1, end: 12 }),
        split(id, Build::Paragraph(1), Split::Words, true),
        split(id, Build::Paragraph(2), Split::Characters, false),
        split(
            id,
            Build::TextRange { start: 13, end: 20 },
            Split::Characters,
            true,
        ),
        split(id, Build::ListLevel(0), Split::Words, false),
        split(id, Build::Characters, Split::None, true),
        effect(id, Build::Whole),
    ]
}

#[test]
fn text_ranges_levels_and_splits_roundtrip_with_one_build_entry_per_group() -> Result<()> {
    for class in CLASSES {
        let shape = || Shape::TextBox(TEXT.into());
        let parts = create(FileFormat::Pptx(class), shape(), text_targets)?;
        let source = parts.text(PATH)?;
        // The emoji is five UTF-16 units and eleven bytes.
        for item in [
            r#"<p:charRg st="1" end="6"/>"#,
            r#"<p:pRg st="1" end="1"/>"#,
            r#"<p:iterate type="wd" backwards="1"><p:tmAbs val="40"/>"#,
            r#"build="p" rev="1" animBg="1""#,
            r#"build="cust""#,
            r#"build="p" bldLvl="1""#,
        ] {
            assert!(source.contains(item), "{item}");
        }
        let (pkg, doc, state) = open(&parts)?;
        let id = state.model().order()[0];
        assert_eq!(effects(&state)?, text_targets(id));
        // Background and the two separate paragraph targets share the first entry.
        let count = source.matches("<p:bldP ").count();
        let page = state.model().slides()[0];
        let one = doc.edit(state.version(), |tx| {
            tx.remove_animation(page, 1).map(|_| ())
        })?;
        let saved = Parts::read(&pkg.encode(&one)?)?;
        let (_, _, again) = open(&saved)?;
        let mut expected = text_targets(again.model().order()[0]);
        expected.remove(1);
        assert_eq!(effects(&again)?, expected);
        assert_eq!(saved.text(PATH)?.matches("<p:bldP ").count(), count);
        let none = doc.edit(one.version(), |tx| tx.set_slide_animations(page, vec![]))?;
        let saved = Parts::read(&pkg.encode(&none)?)?;
        assert!(!saved.text(PATH)?.contains("<p:bld"));
        let undone = doc.undo(doc.undo(none.version())?.version())?;
        assert_eq!(Parts::read(&pkg.encode(&undone)?)?.text(PATH)?, source);
    }
    Ok(())
}

#[test]
fn a_shared_entry_stays_while_another_paragraph_uses_it() -> Result<()> {
    for class in CLASSES {
        let parts = create(FileFormat::Pptx(class), Shape::TextBox(TEXT.into()), |id| {
            vec![
                effect(id, Build::Paragraph(0)),
                effect(id, Build::Paragraph(1)),
            ]
        })?;
        assert_eq!(parts.text(PATH)?.matches("<p:bldP ").count(), 1);
        let (pkg, doc, state) = open(&parts)?;
        let page = state.model().slides()[0];
        let slower = doc.edit(state.version(), |tx| {
            let mut value = tx.model().slide_animations(page)?[1].clone();
            value.duration_ms = 900;
            tx.replace_animation(page, 1, value)
        })?;
        let saved = Parts::read(&pkg.encode(&slower)?)?;
        let xml = parse(saved.text(PATH)?)?;
        let p = class.presentation();
        let listed = xml
            .descendants()
            .filter(|n| n.has_tag_name((p, "bldP")))
            .filter_map(|n| n.attribute("grpId"))
            .collect::<BTreeSet<_>>();
        let used = xml
            .descendants()
            .filter(|n| n.has_tag_name((p, "cTn")))
            .filter_map(|n| n.attribute("grpId"))
            .collect::<BTreeSet<_>>();
        assert_eq!(listed, used);
        assert_eq!(listed.len(), 2);
    }
    Ok(())
}

#[test]
fn text_edits_move_saved_ranges_and_lost_paragraphs_are_not_saved_elsewhere() -> Result<()> {
    for class in CLASSES {
        let parts = create(FileFormat::Pptx(class), Shape::TextBox(TEXT.into()), |id| {
            vec![
                effect(id, Build::TextRange { start: 14, end: 20 }),
                effect(id, Build::Paragraph(2)),
            ]
        })?;
        let (pkg, doc, state) = open(&parts)?;
        let id = state.model().order()[0];
        let target = EditTarget::Object(id);
        // The byte length stays the same while the UTF-16 length grows, so only the file changes.
        let recoded = doc.edit(state.version(), |tx| {
            tx.replace_utf8(target, &[(1..12, "12345678901")])
        })?;
        assert_eq!(builds(&recoded)?, builds(&state)?);
        let saved = Parts::read(&pkg.encode(&recoded)?)?;
        assert!(
            saved
                .text(PATH)?
                .contains(r#"<p:charRg st="14" end="16"/>"#)
        );
        assert_eq!(builds(&open(&saved)?.2)?, builds(&state)?);
        let inserted = doc.edit(recoded.version(), |tx| {
            tx.replace_utf8(target, &[(0..0, "new\n")])
        })?;
        let expected = [Build::TextRange { start: 18, end: 24 }, Build::Paragraph(3)];
        assert_eq!(builds(&inserted)?, expected);
        let saved = Parts::read(&pkg.encode(&inserted)?)?;
        assert_eq!(builds(&open(&saved)?.2)?, expected);
        assert_eq!(saved.text(PATH)?.matches("presetClass=").count(), 2);
        let page = inserted.model().slides()[0];
        let end = "new\na12345678901b\n形式 two".len();
        let cut = doc.edit(inserted.version(), |tx| {
            tx.replace_utf8(target, &[(end..end + 5, "")])?;
            assert_eq!(tx.remove_failed_animations()?.len(), 1);
            Ok(())
        })?;
        assert_eq!(cut.model().slide_animations(page)?.len(), 1);
        let saved = Parts::read(&pkg.encode(&cut)?)?;
        assert_eq!(builds(&open(&saved)?.2)?, expected[..1]);
    }
    Ok(())
}

fn with_chart(class: Conformance, make: impl FnOnce(ObjectId) -> Vec<EffectNode>) -> Result<Parts> {
    let (pkg, doc) = Package::create(FileFormat::Pptx(class))?;
    let start = doc.snapshot()?;
    let page = start.model().slides()[0];
    let mut table = Table::new(2, 3)?;
    for row in 0..2 {
        table.set_value(row, 0, CellValue::Text(row.to_string()))?;
        table.set_value(row, 1, CellValue::Number(f64::from(row) + 1.))?;
        table.set_value(row, 2, CellValue::Number(f64::from(row) + 2.))?;
    }
    let state = doc.edit(start.version(), |tx| {
        let source = tx.insert(Object::Table(table))?;
        let column = |first_column| CellRange {
            table: source,
            first_row: 0,
            first_column,
            row_count: 2,
            column_count: 1,
        };
        let series = [1, 2].map(|at| {
            let mut series = Series::new(at.to_string(), ChartKind::Column, column(at));
            series.categories = Some(column(0));
            series
        });
        let bounds = SlideRect {
            left_emu: 180_000,
            top_emu: 180_000,
            width_emu: 1_440_000,
            height_emu: 720_000,
        };
        let chart = Object::Chart(Chart::new("c".into(), series.into()));
        let id = tx.insert_slide_structure(page, bounds, chart)?;
        tx.set_slide_animations(page, make(id))
    })?;
    Parts::read(&pkg.encode(&state)?)
}

fn chart_targets(id: ObjectId) -> Vec<EffectNode> {
    [
        Build::ChartFrame,
        Build::Series(0),
        Build::Series(1),
        Build::Category(1),
        Build::Whole,
    ]
    .map(|build| effect(id, build))
    .into()
}

fn chart_id(state: &Snapshot) -> ObjectId {
    let model = state.model();
    let chart = |id: &&ObjectId| matches!(model.object(**id), Ok(Object::Chart(_)));
    *model.order().iter().find(chart).unwrap()
}

#[test]
fn chart_steps_roundtrip_as_graphic_builds_and_native_entries_are_read() -> Result<()> {
    for class in CLASSES {
        let parts = with_chart(class, chart_targets)?;
        let source = parts.text(PATH)?;
        for item in [
            r#"<a:chart seriesIdx="-3" categoryIdx="-3" bldStep="gridLegend"/>"#,
            r#"<a:chart seriesIdx="1" categoryIdx="-4" bldStep="series"/>"#,
            r#"<a:chart seriesIdx="-4" categoryIdx="1" bldStep="category"/>"#,
            r#"bld="series" animBg="1"/>"#,
            r#"bld="category" animBg="0"/>"#,
            "<p:bldAsOne/>",
        ] {
            assert!(source.contains(item), "{item}");
        }
        assert_eq!(source.matches("<p:bldGraphic ").count(), 3);
        let (pkg, doc, state) = open(&parts)?;
        assert_eq!(effects(&state)?, chart_targets(chart_id(&state)));
        let page = state.model().slides()[0];
        let next = doc.edit(state.version(), |tx| {
            tx.remove_animation(page, 4).map(|_| ())
        })?;
        let saved = Parts::read(&pkg.encode(&next)?)?;
        assert!(!saved.text(PATH)?.contains("<p:bldAsOne/>"));
        assert_eq!(effects(&open(&saved)?.2)?.len(), 4);
        // An OLE chart names its steps with one level number.
        let mut old = with_chart(class, |id| vec![effect(id, Build::Series(1))])?;
        let text = old.text(PATH)?;
        let start = text.find("<p:bldGraphic ").unwrap();
        let end = text.find("</p:bldGraphic>").unwrap() + "</p:bldGraphic>".len();
        let entry = text[start..end].to_owned();
        let head = &entry["<p:bldGraphic ".len()..entry.find('>').unwrap()];
        let native = text
            .replace(&entry, &format!(r#"<p:bldOleChart {head} bld="series" animBg="0"/>"#))
            .replace(
                r#"<p:graphicEl><a:chart seriesIdx="1" categoryIdx="-4" bldStep="series"/></p:graphicEl>"#,
                r#"<p:oleChartEl type="series" lvl="1"/>"#,
            );
        old.set(PATH, native.clone())?;
        let (pkg, doc, state) = open(&old)?;
        assert_eq!(builds(&state)?, [Build::Series(1)]);
        assert_eq!(Parts::read(&pkg.encode(&state)?)?.text(PATH)?, native);
        let page = state.model().slides()[0];
        let none = doc.edit(state.version(), |tx| tx.set_slide_animations(page, vec![]))?;
        let saved = Parts::read(&pkg.encode(&none)?)?;
        assert!(!saved.text(PATH)?.contains("<p:bld"));
        // A chart point is not a supported target. It is reported and kept.
        old.set(
            PATH,
            native.replace(r#"type="series""#, r#"type="ptInSeries""#),
        )?;
        let (pkg, _, state) = open(&old)?;
        assert!(builds(&state)?.is_empty());
        assert!(
            state
                .model()
                .diagnostics()
                .any(|d| d.kind == eoc_model::DiagnosticKind::UnsupportedObject)
        );
        assert_eq!(
            Parts::read(&pkg.encode(&state)?)?.text(PATH)?,
            old.text(PATH)?
        );
    }
    Ok(())
}

#[test]
fn diagram_builds_and_invalid_ranges_stay_untouched_beside_an_edited_effect() -> Result<()> {
    for class in CLASSES {
        let mut parts = create(FileFormat::Pptx(class), Shape::TextBox(TEXT.into()), |id| {
            vec![
                effect(id, Build::Paragraph(0)),
                effect(id, Build::TextRange { start: 1, end: 12 }),
            ]
        })?;
        let diagram = r#"<p:bldDgm spid="99" grpId="0" bld="lvlOne"/>"#;
        // The changed end lies between the two units of the emoji's first character.
        let source = parts
            .text(PATH)?
            .replace("</p:bldLst>", &format!("{diagram}</p:bldLst>"))
            .replace(
                r#"<p:charRg st="1" end="6"/>"#,
                r#"<p:charRg st="1" end="2"/>"#,
            );
        parts.set(PATH, source.clone())?;
        let (pkg, doc, state) = open(&parts)?;
        assert_eq!(builds(&state)?, [Build::Paragraph(0)]);
        assert!(state.model().diagnostics().count() > 0);
        let page = state.model().slides()[0];
        let next = doc.edit(state.version(), |tx| {
            let mut value = tx.model().slide_animations(page)?[0].clone();
            value.duration_ms = 700;
            tx.replace_animation(page, 0, value)
        })?;
        let saved = Parts::read(&pkg.encode(&next)?)?;
        let xml = saved.text(PATH)?;
        assert!(xml.contains(diagram));
        assert!(xml.contains(r#"<p:charRg st="1" end="2"/>"#) && xml.contains(r#"build="cust""#));
        assert_eq!(effects(&open(&saved)?.2)?[0].duration_ms, 700);
    }
    Ok(())
}

#[test]
fn odp_keeps_text_only_and_paragraph_iteration_and_refuses_other_parts() -> Result<()> {
    let supported = |id| {
        vec![
            effect(id, Build::ParagraphRange { first: 0, last: 2 }),
            split(id, Build::Paragraph(1), Split::Words, false),
            split(id, Build::Paragraph(2), Split::Characters, false),
            effect(id, Build::Background),
            split(id, Build::Paragraphs, Split::None, false),
        ]
    };
    for version in VERSIONS {
        let format = FileFormat::Odp(version);
        let parts = create(format, Shape::TextBox(TEXT.into()), supported)?;
        let xml = parts.text(CONTENT)?;
        assert!(xml.contains(r#"anim:sub-item="text""#));
        assert!(xml.contains(r#"anim:iterate-type="by-word""#));
        let (pkg, doc, state) = open(&parts)?;
        let id = state.model().order()[0];
        assert_eq!(effects(&state)?, supported(id));
        let page = state.model().slides()[0];
        for refused in [
            effect(id, Build::ParagraphRange { first: 0, last: 1 }),
            effect(id, Build::TextRange { start: 0, end: 1 }),
            split(id, Build::Words, Split::None, true),
            split(id, Build::ListLevel(0), Split::Words, false),
        ] {
            let next = doc.edit(doc.snapshot()?.version(), |tx| {
                tx.replace_animation(page, 0, refused.clone())
            })?;
            assert!(matches!(pkg.encode(&next), Err(Error::Unrepresentable)));
            doc.undo(next.version())?;
        }
        assert_eq!(
            Parts::read(&pkg.encode(&doc.snapshot()?)?)?.text(CONTENT)?,
            xml
        );
    }
    Ok(())
}

const RANGE: Build = Build::ParagraphRange { first: 0, last: 1 };

fn native_range(class: Conformance) -> Result<Parts> {
    let mut parts = create(FileFormat::Pptx(class), Shape::TextBox(TEXT.into()), |id| {
        vec![
            effect(id, Build::Paragraph(0)),
            effect(id, Build::Paragraph(2)),
            effect(id, Build::TextRange { start: 1, end: 12 }),
        ]
    })?;
    let one = r#"<p:pRg st="0" end="0"/>"#;
    let source = parts.text(PATH)?;
    assert!(source.contains(one));
    let source = source.replace(one, r#"<p:pRg st="0" end="1"/>"#);
    parts.set(PATH, source)?;
    Ok(parts)
}

#[test]
fn an_unchanged_source_paragraph_range_survives_edits_around_it() -> Result<()> {
    for class in CLASSES {
        let parts = native_range(class)?;
        let (pkg, doc, state) = open(&parts)?;
        let page = state.model().slides()[0];
        let id = state.model().order()[0];
        assert!(state.model().diagnostics().next().is_none());
        let source = effects(&state)?.to_vec();
        assert_eq!(source[0].build, RANGE);
        assert_eq!(
            Parts::read(&pkg.encode(&state)?)?.text(PATH)?,
            parts.text(PATH)?
        );
        for step in 0..3 {
            let edited = doc.edit(doc.snapshot()?.version(), |tx| match step {
                // One group, a new number of groups, and a text edit that renews every node.
                0 => {
                    let mut other = source[1].clone();
                    other.duration_ms = 900;
                    tx.replace_animation(page, 1, other)
                }
                1 => tx.remove_animation(page, 1).map(|_| ()),
                _ => {
                    let end = TEXT.len();
                    tx.replace_utf8(EditTarget::Object(id), &[(end..end, "!")])
                }
            })?;
            let saved = Parts::read(&pkg.encode(&edited)?)?;
            assert!(saved.text(PATH)?.contains(r#"<p:pRg st="0" end="1"/>"#));
            let (_, _, again) = open(&saved)?;
            let mut expected = edited.model().slide_animations(page)?.to_vec();
            for item in &mut expected {
                item.target = again.model().order()[0];
            }
            assert_eq!(effects(&again)?, expected, "step {step}");
            doc.undo(edited.version())?;
        }
    }
    Ok(())
}

#[test]
fn new_and_changed_paragraph_ranges_are_refused_with_their_slide() -> Result<()> {
    for class in CLASSES {
        let parts = native_range(class)?;
        let (pkg, doc, state) = open(&parts)?;
        let page = state.model().slides()[0];
        let id = state.model().order()[0];
        let source = effects(&state)?.to_vec();
        for step in 0..4 {
            let edited = doc.edit(doc.snapshot()?.version(), |tx| match step {
                0 => {
                    let mut slower = source[0].clone();
                    slower.duration_ms = 900;
                    tx.replace_animation(page, 0, slower)
                }
                1 => tx.insert_animation(page, 1, source[0].clone()),
                2 => {
                    let wide = Build::ParagraphRange { first: 1, last: 2 };
                    tx.insert_animation(page, 0, effect(id, wide))
                }
                _ => tx.replace_utf8(EditTarget::Object(id), &[(0..0, "new\n")]),
            })?;
            assert_eq!(
                pkg.encode(&edited).err(),
                Some(Error::UnsupportedAnimation(page)),
                "step {step}"
            );
            assert_eq!(doc.snapshot()?.version(), edited.version());
            doc.undo(edited.version())?;
        }
        let single = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.replace_animation(page, 0, effect(id, Build::Paragraph(0)))?;
            let mut next = effect(id, Build::Paragraph(1));
            next.start = Start::WithPrevious;
            tx.insert_animation(page, 1, next)
        })?;
        let (_, _, again) = open(&Parts::read(&pkg.encode(&single)?)?)?;
        assert_eq!(
            builds(&again)?[..2],
            [Build::Paragraph(0), Build::Paragraph(1)]
        );
    }
    let (pkg, doc) = Package::create(FileFormat::Odp(OdfVersion::V1_4))?;
    let start = doc.snapshot()?;
    let page = start.model().slides()[0];
    let state = doc.edit(start.version(), |tx| {
        let shape = Drawing {
            left_emu: 180_000,
            top_emu: 180_000,
            width_emu: 1_440_000,
            height_emu: 720_000,
            shape: Shape::TextBox(TEXT.into()),
        };
        let id = tx.insert_on_slide(page, shape)?;
        let all = Build::ParagraphRange { first: 0, last: 2 };
        tx.set_slide_animations(page, vec![effect(id, all)])
    })?;
    pkg.encode(&state)?;
    for class in CLASSES {
        let refused = pkg
            .plan_conversion(&state, FileFormat::Pptx(class))
            .and_then(|plan| plan.encode_confirmed());
        assert_eq!(refused.err(), Some(Error::UnsupportedAnimation(page)));
    }
    Ok(())
}
