use eoc_model::AnimationBuild::{self, *};
use eoc_model::*;

type Result<T = ()> = std::result::Result<T, ModelError>;

fn drawing(shape: Shape) -> Drawing {
    Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 360_000,
        height_emu: 180_000,
        shape,
    }
}

fn page() -> Result<(Model, SlideId)> {
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    model.set_slide_size(SlideSize {
        width_emu: 10_000_000,
        height_emu: 5_000_000,
    })?;
    Ok((model, slide))
}

fn effect(target: ObjectId, build: AnimationBuild) -> SlideAnimation {
    SlideAnimation {
        build,
        ..SlideAnimation::new(target, AnimationEffect::Appear)
    }
}

fn boxed(text: &str, builds: &[AnimationBuild]) -> Result<(Document, SlideId, ObjectId)> {
    let (mut model, slide) = page()?;
    let id = model.insert_on_slide(slide, drawing(Shape::TextBox(text.into())))?;
    let items = builds.iter().map(|&build| effect(id, build)).collect();
    model.set_slide_animations(slide, items)?;
    Ok((Document::new(model)?, slide, id))
}

fn builds(model: &Model, slide: SlideId) -> Result<Vec<AnimationBuild>> {
    Ok(model
        .slide_animations(slide)?
        .iter()
        .map(|item| item.build)
        .collect())
}

fn text(start: u32, end: u32) -> AnimationBuild {
    TextRange { start, end }
}

#[test]
fn paragraph_targets_follow_their_text_through_edits_undo_and_redo() -> Result {
    let targets = [
        Paragraph(1),
        ParagraphRange { first: 1, last: 2 },
        text(3, 5),
    ];
    let (doc, slide, id) = boxed("a\nbb\ncc\nd", &targets)?;
    let start = doc.snapshot()?;
    let target = EditTarget::Object(id);
    let inserted = doc.edit(start.version(), |tx| {
        tx.replace_utf8(target, &[(0..0, "new\n")])
    })?;
    // The range ends after "\n" of the second paragraph, and still does.
    assert_eq!(
        builds(inserted.model(), slide)?,
        [
            Paragraph(2),
            ParagraphRange { first: 2, last: 3 },
            text(7, 9)
        ]
    );
    let split = doc.edit(inserted.version(), |tx| {
        tx.replace_utf8(target, &[(7..7, "\n")])
    })?;
    assert_eq!(builds(split.model(), slide)?[0], Paragraph(2));
    assert_eq!(
        builds(split.model(), slide)?[1],
        ParagraphRange { first: 2, last: 4 }
    );
    let undone = doc.undo(split.version())?;
    let undone = doc.undo(undone.version())?;
    assert_eq!(builds(undone.model(), slide)?, targets);
    let redone = doc.redo(undone.version())?;
    assert_eq!(redone.content_id(), inserted.content_id());
    Ok(())
}

#[test]
fn a_removed_paragraph_is_reported_and_never_becomes_its_neighbour() -> Result {
    let (doc, slide, id) = boxed("a\nbb\ncc\nd", &[Paragraph(1), Paragraph(2), text(2, 4)])?;
    let start = doc.snapshot()?;
    let remove = |tx: &mut Transaction<'_>| tx.replace_utf8(EditTarget::Object(id), &[(2..5, "")]);
    assert_eq!(
        doc.edit(start.version(), remove).err(),
        Some(ModelError::InvalidAnimation)
    );
    assert_eq!(doc.snapshot()?.version(), start.version());
    let mut failures = Vec::new();
    let saved = doc.edit(start.version(), |tx| {
        remove(tx)?;
        failures = tx.remove_failed_animations()?;
        assert!(tx.model().animation_failures()?.is_empty());
        Ok(())
    })?;
    assert_eq!(
        failures
            .iter()
            .map(|f| (f.slide, f.index, f.fault, f.animation.build))
            .collect::<Vec<_>>(),
        [
            (slide, 0, AnimationFault::Part, Missing),
            (slide, 2, AnimationFault::Part, Missing)
        ]
    );
    // "cc" keeps its effect at its new place.
    assert_eq!(builds(saved.model(), slide)?, [Paragraph(1)]);
    let back = doc.undo(saved.version())?;
    assert_eq!(
        builds(back.model(), slide)?,
        [Paragraph(1), Paragraph(2), text(2, 4)]
    );
    Ok(())
}

#[test]
fn soft_breaks_join_and_split_paragraphs_without_moving_effects() -> Result {
    let (doc, slide, id) = boxed("a\nb\nc", &[Paragraph(2)])?;
    let start = doc.snapshot()?;
    let breaks = |lines: &[u32]| BoxDesign {
        soft_breaks: lines.iter().copied().collect(),
        ..BoxDesign::default()
    };
    let joined = doc.edit(start.version(), |tx| tx.set_box_design(id, breaks(&[1])))?;
    assert_eq!(builds(joined.model(), slide)?, [Paragraph(1)]);
    let lost = doc.edit(joined.version(), |tx| tx.set_box_design(id, breaks(&[2])));
    assert_eq!(lost.err(), Some(ModelError::InvalidAnimation));
    let parted = doc.edit(joined.version(), |tx| tx.set_box_design(id, breaks(&[])))?;
    assert_eq!(builds(parted.model(), slide)?, [Paragraph(2)]);
    Ok(())
}

#[test]
fn text_ranges_and_splits_keep_grapheme_clusters_whole() -> Result {
    let (doc, slide, id) = boxed("e\u{301}t x", &[text(0, 3)])?;
    let start = doc.snapshot()?;
    for bad in [text(0, 1), text(1, 4), text(2, 2), text(0, 99)] {
        let result = doc.edit(start.version(), |tx| {
            tx.replace_animation(slide, 0, effect(id, bad))
        });
        assert_eq!(result.err(), Some(ModelError::InvalidAnimation));
    }
    // A mark typed behind the range joins its last cluster.
    let marked = doc.edit(start.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(3..3, "\u{302}")])
    })?;
    assert_eq!(builds(marked.model(), slide)?, [text(0, 5)]);
    let mut item = effect(id, Words);
    item.split = AnimationSplit::Characters;
    assert_eq!(
        item.validate(start.model(), slide),
        Err(ModelError::InvalidAnimation)
    );
    item.build = Paragraph(0);
    item.backwards = true;
    item.interval_ms = 5;
    assert_eq!(item.validate(start.model(), slide), Ok(()));
    item.split = AnimationSplit::None;
    assert_eq!(
        item.validate(start.model(), slide),
        Err(ModelError::InvalidAnimation)
    );
    Ok(())
}

#[test]
fn a_deleted_trigger_reports_its_whole_group() -> Result {
    let (mut model, slide) = page()?;
    let [button, first, second] = [Shape::Rectangle, Shape::Ellipse, Shape::Rectangle]
        .map(|shape| model.insert_on_slide(slide, drawing(shape)).unwrap());
    let mut head = effect(first, Whole);
    head.start = AnimationStart::Object(button);
    let mut follower = effect(second, Whole);
    follower.start = AnimationStart::AfterPrevious;
    let click = effect(second, Whole);
    model.set_slide_animations(
        slide,
        vec![head, follower.clone(), click.clone(), follower.clone()],
    )?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let faults = |failures: &[AnimationFailure]| {
        failures
            .iter()
            .map(|f| (f.index, f.fault))
            .collect::<Vec<_>>()
    };
    let mut failures = Vec::new();
    let next = doc.edit(start.version(), |tx| {
        tx.remove(button)?;
        failures = tx.remove_failed_animations()?;
        Ok(())
    })?;
    assert_eq!(
        faults(&failures),
        [(0, AnimationFault::Trigger), (1, AnimationFault::Trigger)]
    );
    assert_eq!(next.model().slide_animations(slide)?, [click, follower]);
    // When only the first target is gone, the next effect keeps the trigger.
    let next = doc.edit(doc.undo(next.version())?.version(), |tx| {
        tx.remove(first)?;
        failures = tx.remove_failed_animations()?;
        Ok(())
    })?;
    assert_eq!(faults(&failures), [(0, AnimationFault::Target)]);
    assert_eq!(
        next.model().slide_animations(slide)?[0].start,
        AnimationStart::Object(button)
    );
    Ok(())
}

fn chart() -> Result<(Document, SlideId, ObjectId, Chart)> {
    let (mut model, slide) = page()?;
    let source = model.insert(Object::Table(Table::new(4, 3).unwrap()))?;
    let column = |first_column| CellRange {
        table: source,
        first_row: 0,
        first_column,
        row_count: 3,
        column_count: 1,
    };
    let series = ["a", "b"].into_iter().zip(1..).map(|(name, at)| {
        let mut series = eoc_model::Series::new(name.into(), ChartKind::Column, column(at));
        series.categories = Some(column(0));
        series
    });
    let chart = Chart::new("c".into(), series.collect());
    let bounds = SlideRect {
        left_emu: 0,
        top_emu: 0,
        width_emu: 900_000,
        height_emu: 600_000,
    };
    let id = model.insert_slide_structure(slide, bounds, Object::Chart(chart.clone()))?;
    let items = [ChartFrame, Series(1), Category(2)].map(|build| effect(id, build));
    model.set_slide_animations(slide, items.into())?;
    Ok((Document::new(model)?, slide, id, chart))
}

#[test]
fn chart_targets_follow_series_and_categories_or_fail() -> Result {
    let (doc, slide, id, chart) = chart()?;
    let start = doc.snapshot()?;
    let run = |change: &dyn Fn(&mut Chart)| -> Result<(Vec<AnimationBuild>, usize)> {
        let mut next = chart.clone();
        change(&mut next);
        let mut result = Vec::new();
        let mut failed = 0;
        let edited = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.replace(id, Object::Chart(next))?;
            result = builds(tx.model(), slide)?;
            failed = tx.remove_failed_animations()?.len();
            Ok(())
        })?;
        assert_eq!(edited.model().slide_animations(slide)?.len(), 3 - failed);
        let undone = doc.undo(edited.version())?;
        assert_eq!(undone.content_id(), start.content_id());
        Ok((result, failed))
    };
    assert_eq!(
        run(&|c| c.series.reverse())?,
        (vec![ChartFrame, Series(0), Category(2)], 0)
    );
    assert_eq!(
        run(&|c| drop(c.series.remove(0)))?,
        (vec![ChartFrame, Series(0), Category(2)], 0)
    );
    assert_eq!(
        run(&|c| drop(c.series.remove(1)))?,
        (vec![ChartFrame, Missing, Category(2)], 1)
    );
    let shorten = |c: &mut Chart| {
        for series in &mut c.series {
            series.values.as_mut().unwrap().row_count = 2;
            series.categories.as_mut().unwrap().row_count = 2;
        }
    };
    assert_eq!(run(&shorten)?, (vec![ChartFrame, Series(1), Missing], 1));
    let skip = |c: &mut Chart| {
        for series in &mut c.series {
            for range in
                [&mut series.values, &mut series.categories].map(|range| range.as_mut().unwrap())
            {
                range.first_row = 1;
                range.row_count = 2;
            }
        }
    };
    assert_eq!(run(&skip)?, (vec![ChartFrame, Series(1), Category(1)], 0));
    Ok(())
}

fn data(rows: &[&str], heads: [&str; 2]) -> Table {
    let mut table = Table::new(5, 3).unwrap();
    for (at, head) in heads.into_iter().enumerate() {
        table
            .set_value(0, at as u32 + 1, CellValue::Text(head.into()))
            .unwrap();
    }
    for (row, name) in rows.iter().enumerate() {
        table
            .set_value(row as u32 + 1, 0, CellValue::Text((*name).into()))
            .unwrap();
    }
    table
}

#[test]
fn effects_follow_category_and_series_names_when_the_chart_data_is_replaced() -> Result {
    let (mut model, slide) = page()?;
    let source = model.insert(Object::Table(data(&["x", "y", "z"], ["a", "b"])))?;
    let column = |first_column| CellRange {
        table: source,
        first_row: 1,
        first_column,
        row_count: 3,
        column_count: 1,
    };
    let series = [("a", 1), ("b", 2)].map(|(name, at)| {
        let mut series = eoc_model::Series::new(name.into(), ChartKind::Column, column(at));
        series.categories = Some(column(0));
        series.name_cell = Some(CellAddress {
            table: source,
            row: 0,
            column: at,
        });
        series
    });
    let bounds = SlideRect {
        left_emu: 0,
        top_emu: 0,
        width_emu: 900_000,
        height_emu: 600_000,
    };
    let chart = Object::Chart(Chart::new("c".into(), series.into()));
    let id = model.insert_slide_structure(slide, bounds, chart)?;
    let items = [Category(1), Category(2), Series(0)].map(|build| effect(id, build));
    model.set_slide_animations(slide, items.into())?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let after = |rows: &[&str], heads| -> Result<Vec<AnimationBuild>> {
        let mut result = Vec::new();
        let table = data(rows, heads);
        let next = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.replace(source, Object::Table(table))?;
            result = builds(tx.model(), slide)?;
            tx.remove_failed_animations().map(|_| ())
        })?;
        assert_eq!(doc.undo(next.version())?.content_id(), start.content_id());
        Ok(result)
    };
    let heads = ["a", "b"];
    // Sorted, renamed in place, deleted with the rest moved up, and columns swapped.
    assert_eq!(
        after(&["z", "x", "y"], heads)?,
        [Category(2), Category(0), Series(0)]
    );
    assert_eq!(
        after(&["x", "new", "z"], heads)?,
        [Category(1), Category(2), Series(0)]
    );
    assert_eq!(
        after(&["x", "z"], heads)?,
        [Missing, Category(1), Series(0)]
    );
    assert_eq!(
        after(&["x", "y", "z"], ["b", "a"])?,
        [Category(1), Category(2), Series(1)]
    );
    let refused = doc.edit(start.version(), |tx| {
        tx.replace(source, Object::Table(data(&["x", "z"], heads)))
    });
    assert!(refused.is_err());
    Ok(())
}
