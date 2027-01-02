use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    CalculatedValue, CellAddress, CellKind, CellRange, CellValue, DateSystem, EditTarget, Model,
    Object, ObjectId, Relation, SheetVisibility, SlideId, Table,
    format::{Locale, NumberFormat, Token},
};

use crate::{Error, Result};

// Chart series are row or column vectors. Index their intervals, never the cells they span.
#[derive(Default)]
struct Binding {
    rows: Vec<(u32, u32, u32)>,
    columns: Vec<(u32, u32, u32)>,
}

impl Binding {
    fn add(&mut self, area: CellRange) -> Result<()> {
        let row = area.first_row;
        let column = area.first_column;
        if area.row_count == 1 {
            let end = column
                .checked_add(area.column_count)
                .ok_or(Error::InvalidRange)?;
            self.rows.push((row, column, end));
        } else if area.column_count == 1 {
            let end = row.checked_add(area.row_count).ok_or(Error::InvalidRange)?;
            self.columns.push((column, row, end));
        } else {
            return Err(Error::InvalidRange);
        }
        Ok(())
    }

    fn covers(&mut self, table: &Table) -> bool {
        fn prepare(spans: &mut [(u32, u32, u32)]) {
            spans.sort_unstable();
            let mut prior = None;
            for (axis, _, end) in spans {
                if let Some((last, right)) = prior
                    && last == *axis
                {
                    *end = (*end).max(right);
                }
                prior = Some((*axis, *end));
            }
        }
        fn contains(spans: &[(u32, u32, u32)], axis: u32, at: u32) -> bool {
            let i = spans.partition_point(|&(a, start, _)| (a, start) <= (axis, at));
            i > 0 && spans[i - 1].0 == axis && at < spans[i - 1].2
        }
        prepare(&mut self.rows);
        prepare(&mut self.columns);
        table.cells().all(|((r, c), cell)| {
            cell.text.is_empty()
                && matches!(table.cell_kind(r, c), CellKind::Blank | CellKind::Text)
                || contains(&self.rows, r, c)
                || contains(&self.columns, c, r)
        })
    }
}

fn numeric(format: &NumberFormat, value: f64) -> bool {
    let shows = |tokens: &[Token]| {
        tokens.iter().any(|t| {
            matches!(
                t,
                Token::General
                    | Token::Text
                    | Token::Digit(_)
                    | Token::Date(..)
                    | Token::Elapsed(..)
                    | Token::Period { .. }
            )
        })
    };
    if format.has_conditions() {
        return (0..3).filter_map(|i| format.tokens(i)).all(shows);
    }
    let index = if value == 0. && format.tokens(2).is_some() {
        2
    } else {
        usize::from(value < 0. && format.tokens(1).is_some())
    };
    format.tokens(index).is_some_and(shows)
}

fn masked(model: &Model, table: &Table, row: u32, column: u32, code: &str) -> bool {
    let value = match table.value(row, column) {
        CellValue::Number(n) => CalculatedValue::Number(n),
        CellValue::Text(s) => CalculatedValue::Text(s),
        CellValue::Blank | CellValue::Error(_) | CellValue::Boolean(_) => return false,
        CellValue::Formula(_) => return true,
    };
    veiled(model.calculation_settings().date_system, &value, code)
}

// A code can print other text than the stored value, or nothing at all.
pub(super) fn veiled(system: DateSystem, value: &CalculatedValue, code: &str) -> bool {
    let Ok(format) = NumberFormat::parse(code) else {
        return true;
    };
    match format.render(value, Locale::default(), system) {
        Ok(visible) => match value {
            CalculatedValue::Text(s) => !visible.text.contains(s.as_str()),
            CalculatedValue::Number(n) => visible.text.trim().is_empty() || !numeric(&format, *n),
            _ => true,
        },
        Err(_) => true,
    }
}

fn private(model: &Model, id: ObjectId, table: &Table) -> Result<bool> {
    if model
        .sheet(id)
        .is_some_and(|s| s.visibility != SheetVisibility::Visible)
        || model.cell_comments(id).next().is_some()
        || !table.formula_regions().is_empty()
        || !table.annotations().is_empty()
        || !table.pivots().is_empty()
        || !table.structured_tables().is_empty()
        || table.filters().iter().any(|f| !f.criteria.is_empty())
        || table
            .document_layout()
            .is_some_and(|l| l.cells.values().any(|c| !c.nested.is_empty()))
    {
        return Ok(true);
    }
    for ((row, column), cell) in table.cells() {
        match table.cell_kind(row, column) {
            CellKind::Blank => continue,
            CellKind::Text if cell.text.is_empty() => continue,
            CellKind::Formula => return Ok(true),
            _ => {}
        }
        let target = EditTarget::Cell(CellAddress {
            table: id,
            row,
            column,
        });
        if cell.text.is_empty()
            || table
                .grid()
                .is_some_and(|g| g.rows.is_hidden(row) || g.columns.is_hidden(column))
            || model
                .layout_formats(target)?
                .iter()
                .any(|r| r.format.hidden == Some(true))
            || table
                .number_format(row, column)
                .is_some_and(|code| masked(model, table, row, column, code))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn extra(model: &Model, slide: SlideId, objects: &[ObjectId]) -> Result<Vec<ObjectId>> {
    model.slide_settings(slide)?;
    let mut blocked = BTreeSet::new();
    let mut data = BTreeSet::new();
    for &id in objects {
        if model.slide_of(id)? != Some(slide) {
            blocked.insert(id);
            continue;
        }
        let object = model.object(id)?;
        if !matches!(object, Object::Chart(_)) {
            continue;
        }
        if model.slide_frame(id)?.is_none() {
            blocked.insert(id);
        }
        // Each chart gets a separate workbook in the target package.
        let mut bindings = BTreeMap::<ObjectId, Binding>::new();
        for relation in object.relations() {
            let (Relation::Series { values, .. }
            | Relation::Categories { values, .. }
            | Relation::ErrorAmounts { values, .. }
            | Relation::SeriesName { values, .. }) = relation
            else {
                continue;
            };
            data.insert(values.table);
            bindings.entry(values.table).or_default().add(values)?;
        }
        for (table, mut binding) in bindings {
            let Object::Table(source) = model.object(table)? else {
                return Err(Error::InvalidRange);
            };
            if model.slide_of(table)? != Some(slide) || !binding.covers(source) {
                blocked.insert(table);
            }
        }
    }
    for &id in objects {
        let Object::Table(table) = model.object(id)? else {
            continue;
        };
        if blocked.contains(&id) {
            continue;
        }
        let detached = !data.remove(&id) && model.slide_frame(id)?.is_none();
        if detached || private(model, id, table)? {
            blocked.insert(id);
        }
    }
    blocked.extend(data);
    Ok(blocked.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Conformance, FileFormat, OdfVersion, Package, SlideDependency, SlideDependencyKind,
        sheet::region,
    };
    use eoc_model::{Cell, Chart, ChartKind, Format, Series, SlideRect, Style, TableLayout};

    const FRAME: SlideRect = SlideRect {
        left_emu: 635,
        top_emu: 635,
        width_emu: 2_500_000,
        height_emu: 1_500_000,
    };

    fn source() -> Result<Table> {
        let mut table = Table::new(4, 4)?;
        table.set_value(0, 1, CellValue::Text("EOC".into()))?;
        for (r, v) in [(1, 12.5), (2, 24.5)] {
            table.set_value(r, 0, CellValue::Text(r.to_string()))?;
            table.set_value(r, 1, CellValue::Number(v))?;
        }
        Ok(table)
    }

    fn plot(table: ObjectId) -> Object {
        let mut points = Series::new(String::new(), ChartKind::Column, region(table, 1..3, 1..2));
        points.name_cell = Some(CellAddress {
            table,
            row: 0,
            column: 1,
        });
        points.categories = Some(region(table, 1..3, 0..1));
        Object::Chart(Chart::new("123".into(), vec![points]))
    }

    #[test]
    fn only_bound_names_categories_and_values_can_leave_in_a_native_chart_book() -> Result<()> {
        for format in [
            FileFormat::Pptx(Conformance::Strict),
            FileFormat::Pptx(Conformance::Transitional),
            FileFormat::Odp(OdfVersion::V1_2),
            FileFormat::Odp(OdfVersion::V1_3),
            FileFormat::Odp(OdfVersion::V1_4),
            FileFormat::Odp(OdfVersion::V1_4Extended),
        ] {
            let (package, document) = Package::create(format)?;
            let blank = document.snapshot()?;
            let table = source()?;
            let created = document.edit(blank.version(), |tx| {
                let id = tx.insert(Object::Table(table))?;
                tx.insert_slide_structure(blank.model().slides()[0], FRAME, plot(id))?;
                Ok(())
            })?;
            let (file, doc) = Package::open(&package.encode(&created)?)?;
            let clean = doc.snapshot()?;
            let page = clean.model().slides()[0];
            let &[id, _] = clean.model().order() else {
                return Err(Error::InvalidPackage);
            };
            let plan = file.plan_slide_range(&clean, &[page], format, Default::default())?;
            assert!(
                plan.dependencies().is_empty(),
                "{format:?} {:?}",
                plan.dependencies()
            );
            let exported = Package::open(&plan.encode()?)?.1.snapshot()?;
            let model = exported.model();
            let Object::Table(values) = model.object(model.order()[0])? else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(values.cell(0, 1).unwrap().text, "EOC");
            assert_eq!(values.cell(2, 0).unwrap().text, "2");
            assert_eq!(values.cell(1, 1).unwrap().text, "12.5");
            let Object::Table(mut table) = clean.model().object(id)?.clone() else {
                return Err(Error::InvalidPackage);
            };
            table.set_value(0, 0, CellValue::Text("0007".into()))?;
            let changed = doc.edit(clean.version(), |tx| tx.replace(id, Object::Table(table)))?;
            let blocked = file.plan_slide_range(&changed, &[page], format, Default::default())?;
            assert_eq!(
                blocked.dependencies(),
                &[SlideDependency {
                    slide: page,
                    object: Some(id),
                    kind: SlideDependencyKind::EmbeddedData
                }]
            );
            assert_eq!(blocked.encode(), Err(Error::Unrepresentable));
            let undo = doc.undo(changed.version())?;
            assert!(
                file.plan_slide_range(&undo, &[page], format, Default::default())?
                    .dependencies()
                    .is_empty()
            );
        }
        Ok(())
    }

    #[test]
    fn source_visibility_does_not_follow_empty_projection_or_formula_cache() -> Result<()> {
        for case in 0..11 {
            let mut model = Model::default();
            let page = model.begin_slide()?;
            let mut data = source()?;
            match case {
                0 => data.grid_mut().rows.set_hidden(1..2, true)?,
                1 => data.grid_mut().columns.set_hidden(0..1, true)?,
                2 => data.grid_mut().rows.set_group(0..3, Some(true))?,
                3 => data.set_value(1, 1, CellValue::Formula("=2+2".into()))?,
                4 => data.set_number_format(0, 1, Some(";;;".into()))?,
                5 => data.set_value(3, 3, CellValue::Boolean(false))?,
                6 => data.set_typed(3, 3, Cell::default(), CellValue::Number(0.))?,
                7 => data
                    .grid_mut()
                    .rows
                    .set_filtered(std::iter::once(2..3).collect())?,
                8 => data.set_number_format(1, 1, Some(r#""EOC""#.into()))?,
                9 => data.set_number_format(1, 1, Some(";;;".into()))?,
                _ => {}
            }
            let id = model.insert(Object::Table(data))?;
            if case == 3 {
                model.record_formula_cache(
                    region(id, 1..2, 1..2),
                    Some(CalculatedValue::Number(4.)),
                )?;
            }
            if case == 10 {
                model.set_sheet(
                    id,
                    eoc_model::Worksheet {
                        name: "EOC".into(),
                        visibility: SheetVisibility::VeryHidden,
                        protection: Default::default(),
                    },
                )?;
            }
            model.insert_slide_structure(page, FRAME, plot(id))?;
            model.insert_slide_structure(page, FRAME, plot(id))?;
            assert_eq!(extra(&model, page, model.order())?, vec![id], "{case}");
        }
        Ok(())
    }

    #[test]
    fn visible_table_uses_effective_cell_styles_and_ignores_hidden_blank_tracks() -> Result<()> {
        let mut model = Model::default();
        let page = model.begin_slide()?;
        let hidden = model.insert_style(Style {
            format: Format {
                hidden: Some(true),
                ..Default::default()
            },
            ..Default::default()
        })?;
        let mut table = source()?;
        table.grid_mut().rows.set_hidden(3..4, true)?;
        table.set_number_format(3, 3, Some("0.00".into()))?;
        let id = model.insert_slide_structure(page, FRAME, Object::Table(table.clone()))?;
        assert!(extra(&model, page, model.order())?.is_empty());
        let mut layout = TableLayout::default();
        layout.cells.entry((1, 0)).or_default().format.hidden = Some(true);
        table.set_document_layout(layout)?;
        model.replace(id, Object::Table(table.clone()))?;
        assert_eq!(extra(&model, page, model.order())?, vec![id]);
        table.set_document_layout(TableLayout::default())?;
        let mut cell = table.cell(1, 1).unwrap().clone();
        cell.style = Some(hidden);
        table.set(1, 1, cell)?;
        model.replace(id, Object::Table(table))?;
        assert_eq!(extra(&model, page, model.order())?, vec![id]);
        Ok(())
    }

    #[test]
    fn sparse_vectors_keep_gaps_and_do_not_bind_data_from_another_slide() -> Result<()> {
        let mut model = Model::default();
        let page = model.begin_slide()?;
        let mut table = Table::new(1_048_576, 16_384)?;
        table.set_value(1_048_575, 16_383, CellValue::Number(1.))?;
        table.set_value(0, 16_380, CellValue::Number(2.))?;
        table.set_number_format(42, 42, Some("0.00".into()))?;
        let id = model.insert(Object::Table(table.clone()))?;
        let series = [
            region(id, 0..1, 0..16_381),
            region(id, 0..1, 1..3),
            region(id, 0..1, 16_382..16_384),
            region(id, 1..1_048_576, 16_383..16_384),
        ]
        .map(|area| Series::new(String::new(), ChartKind::Line, area));
        let chart = Object::Chart(Chart::new("123".into(), series.into()));
        model.insert_slide_structure(page, FRAME, chart.clone())?;
        assert!(extra(&model, page, model.order())?.is_empty());
        table.set_value(0, 16_381, CellValue::Text("0007".into()))?;
        model.replace(id, Object::Table(table.clone()))?;
        assert_eq!(extra(&model, page, model.order())?, vec![id]);
        table.remove(0, 16_381);
        model.replace(id, Object::Table(table))?;
        let other = model.begin_slide()?;
        let next = model.insert_slide_structure(other, FRAME, chart)?;
        assert_eq!(extra(&model, other, &[next])?, vec![id]);
        let first = model.page_objects()?.remove(&page).unwrap();
        assert!(extra(&model, page, &first)?.is_empty());
        Ok(())
    }
}
