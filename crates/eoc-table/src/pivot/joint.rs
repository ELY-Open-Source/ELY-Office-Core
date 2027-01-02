//! Groups and calculated fields belong to the records that several reports share. A change in one of
//! the reports reaches the others as in Excel 16.0.20625, see bench/office/excel_pivot_joint.ps1.
use std::collections::BTreeSet;
use std::sync::Arc;

use eoc_model::{
    Model, Object, PivotAxis, PivotCache, PivotField, PivotFieldKey, PivotGroup, PivotLayout,
    PivotPaint, PivotRegion, PivotRule, PivotShow, PivotSortKey, PivotTable, PivotTexts,
};

use super::output::Draft;
use super::{Error, Grouping, Result};

fn is_items(field: &PivotField) -> bool {
    matches!(field.group, Some(PivotGroup::Items(_)))
}

fn same_name(a: &PivotField, b: &PivotField) -> bool {
    a.name().map(str::to_lowercase) == b.name().map(str::to_lowercase)
}

/// The groups of a source field that are fields of their own, from the outer to the inner one.
fn named(layout: &PivotLayout, field: u32) -> Vec<&PivotField> {
    let all = layout.placed();
    all.filter(|own| own.field == field && own.name().is_some())
        .collect()
}

/// The source field itself, which can hold a group too.
fn plain(layout: &PivotLayout, field: u32) -> Option<&PivotField> {
    let mut all = layout.placed();
    all.find(|own| own.field == field && own.name().is_none())
}

fn equal(a: &PivotField, b: &PivotField) -> bool {
    same_name(a, b) && a.group == b.group && a.texts == b.texts
}

fn all_equal(a: &[&PivotField], b: &[&PivotField]) -> bool {
    a.len() == b.len() && a.iter().all(|own| b.iter().any(|other| equal(own, other)))
}

fn reset(field: &mut PivotField) {
    field.include = None;
    field.closed.clear();
    field.order.clear();
}

/// A group as a new field that looks like its neighbor.
fn fresh(group: &PivotField, beside: &PivotField) -> PivotField {
    PivotField {
        group: group.group.clone(),
        texts: group.texts.clone(),
        form: beside.form,
        subtotal: true,
        subtotal_top: beside.subtotal_top,
        repeat: beside.repeat,
        ..PivotField::new(group.field)
    }
}

/// Fields that several reports can hold, and what one of them makes of a source field.
struct Groups {
    field: u32,
    /// The group of the source field itself. None when no report says.
    own: Option<PivotField>,
    dates: Vec<PivotField>,
    items: Vec<PivotField>,
}

impl Groups {
    fn of(layout: &PivotLayout, field: u32) -> Self {
        let groups = named(layout, field).into_iter().cloned();
        let (items, dates) = groups.partition(is_items);
        Self {
            field,
            own: plain(layout, field).cloned(),
            dates,
            items,
        }
    }

    /// Gives a report these groups. The one that is changed itself shows them instead of the field.
    fn apply(&self, layout: &mut PivotLayout, changed: bool) {
        let before = Self::of(layout, self.field);
        let old: Vec<_> = before.dates.iter().collect();
        let new: Vec<_> = self.dates.iter().collect();
        // Groups made by hand leave the selection of their source field alone.
        let dated = !old.is_empty() || !new.is_empty();
        if changed && dated || !all_equal(&old, &new) {
            self.apply_dates(layout, changed);
        }
        if let Some(own) = &self.own {
            let axes = axes(layout).into_iter().flatten();
            for field in axes.filter(|own| own.field == self.field && own.name().is_none()) {
                if (&field.group, &field.texts) != (&own.group, &own.texts) {
                    (field.group, field.texts) = (own.group.clone(), own.texts.clone());
                    field.captions.clear();
                    reset(field);
                }
            }
        }
        if changed {
            self.stack_items(layout);
        }
        self.settle_named(layout);
    }

    fn apply_dates(&self, layout: &mut PivotLayout, changed: bool) {
        let family = |own: &PivotField| own.field == self.field && !is_items(own);
        let kept = plain(layout, self.field).cloned();
        for axis in [&mut layout.rows, &mut layout.columns] {
            let Some(at) = axis.iter().position(family) else {
                continue;
            };
            let mut own = kept.clone().unwrap_or_else(|| {
                let mut own = fresh(&PivotField::new(self.field), &axis[at]);
                own.subtotal = axis[at].subtotal;
                own
            });
            reset(&mut own);
            axis.retain(|own| !family(own));
            // The file also lists a field that no axis shows. It comes back from there.
            let shown = !changed || self.dates.is_empty();
            let plain = |own: &PivotField| own.field == self.field && own.name().is_none();
            let paged = layout.pages.iter().any(plain);
            if shown && !paged {
                layout.filters.retain(|own| !plain(own));
            }
            let mut fields: Vec<_> = self.dates.iter().map(|group| fresh(group, &own)).collect();
            if shown && !paged {
                fields.push(own);
            }
            axis.splice(at..at, fields);
            break;
        }
        for field in axes(layout).into_iter().flatten().filter(|own| family(own)) {
            reset(field);
        }
    }

    /// Items grouped by hand stand outside their source field in the report where that was done.
    fn stack_items(&self, layout: &mut PivotLayout) {
        for axis in [&mut layout.rows, &mut layout.columns] {
            let own = |own: &PivotField| own.field == self.field && own.name().is_none();
            let Some(at) = axis.iter().position(own) else {
                continue;
            };
            let beside = axis[at].clone();
            let known = |group: &&PivotField| !axis.iter().any(|own| same_name(own, group));
            let new: Vec<_> = self.items.iter().filter(known).collect();
            let new: Vec<_> = new.into_iter().map(|group| fresh(group, &beside)).collect();
            axis.splice(at..at, new);
        }
    }

    /// Groups that are gone leave the report. Those without a place stay known to it.
    fn settle_named(&self, layout: &mut PivotLayout) {
        let groups: Vec<_> = self.dates.iter().chain(&self.items).collect();
        let found = |own: &PivotField| groups.iter().find(|group| same_name(group, own));
        for axis in axes(layout) {
            axis.retain(|own| {
                own.field != self.field || own.name().is_none() || found(own).is_some()
            });
            for own in axis.iter_mut().filter(|own| own.field == self.field) {
                if let Some(group) = found(own).filter(|group| !equal(group, own)) {
                    (own.group, own.texts) = (group.group.clone(), group.texts.clone());
                    reset(own);
                }
            }
        }
        for group in &groups {
            if !named(layout, self.field)
                .iter()
                .any(|own| same_name(own, group))
            {
                let own = fresh(group, &PivotField::new(self.field));
                layout.filters.push(own);
            }
        }
        let shown: Vec<_> = layout
            .rows
            .iter()
            .chain(&layout.columns)
            .map(|own| (own.field, own.name().map(str::to_owned)))
            .collect();
        let known = |key: &PivotFieldKey| {
            key.field != self.field || shown.contains(&(key.field, key.name.clone()))
        };
        layout.limits.retain(|limit| known(&limit.field));
        layout.painted.retain(|paint| {
            paint.picks.iter().all(|(key, _)| known(key))
                && !matches!(&paint.region, PivotRegion::Button(key) if !known(key))
        });
    }
}

fn axes(layout: &mut PivotLayout) -> [&mut Vec<PivotField>; 4] {
    [
        &mut layout.rows,
        &mut layout.columns,
        &mut layout.pages,
        &mut layout.filters,
    ]
}

/// Another list of calculated fields. Values of a field that is gone leave the report.
fn recalculate(layout: &mut PivotLayout, from: &PivotLayout) -> Result<()> {
    let width = layout.width;
    let mut places = Vec::with_capacity(layout.values.len());
    for value in &layout.values {
        let Some(own) = value.field.checked_sub(width) else {
            places.push(Some(value.field));
            continue;
        };
        let name = layout
            .calculated
            .get(own as usize)
            .map(|f| f.name.to_lowercase());
        let mut all = from.calculated.iter();
        let next = all.position(|field| Some(field.name.to_lowercase()) == name);
        places.push(next.map(|next| width + next as u32));
    }
    layout.calculated.clone_from(&from.calculated);
    for (index, place) in places.into_iter().enumerate().rev() {
        match place {
            Some(place) => layout.values[index].field = place,
            None => remove_value(layout, index)?,
        }
    }
    Ok(())
}

fn remove_value(layout: &mut PivotLayout, index: usize) -> Result<()> {
    layout.move_value(index, layout.values.len() - 1)?;
    layout.values.pop();
    let count = layout.values.len();
    layout.limits.retain(|limit| match limit.rule {
        PivotRule::Values { measure, .. } | PivotRule::Top { measure, .. } => {
            (measure as usize) < count
        }
        _ => true,
    });
    for field in layout.rows.iter_mut().chain(&mut layout.columns) {
        if field
            .by
            .as_ref()
            .is_some_and(|by| by.measure as usize >= count)
        {
            field.by = None;
        }
    }
    layout
        .painted
        .retain(|paint| paint.measures.iter().all(|own| (*own as usize) < count));
    Ok(())
}

/// Every place outside the axes that names a field: limits, sort keys, shares and looks by hand.
pub(super) fn keys(layout: &mut PivotLayout) -> impl Iterator<Item = &mut PivotFieldKey> {
    let axes = layout.rows.iter_mut().chain(&mut layout.columns);
    let sorted = axes.chain(&mut layout.pages).chain(&mut layout.filters);
    let lines = sorted
        .filter_map(|field| field.by.as_mut())
        .flat_map(|by| by.line.iter_mut().map(|(key, _)| key));
    let limits = layout.limits.iter_mut().map(|limit| &mut limit.field);
    let values = layout.values.iter_mut();
    let bases = values.filter_map(|value| value.show.as_mut()?.base_mut());
    let picks = layout.painted.iter_mut().flat_map(|paint| &mut paint.picks);
    lines
        .chain(limits)
        .chain(bases)
        .chain(picks.map(|(key, _)| key))
}

/// Whether a report shows a field of the source, filters by it or calculates with it.
pub(super) fn uses(layout: &PivotLayout, field: u32, name: &str) -> bool {
    let axes = layout.rows.iter().chain(&layout.columns);
    axes.chain(&layout.pages).any(|own| own.field == field)
        || layout
            .filters
            .iter()
            .any(|own| own.field == field && own.include.is_some())
        || layout.values.iter().any(|value| value.field == field)
        || layout.dates.iter().any(|dates| dates.field == field)
        || layout
            .calculated
            .iter()
            .any(|own| super::calculated::without(&own.formula, &[name]) != own.formula)
}

/// Takes fields of the source out of a report, with everything that names them.
pub(super) fn leave(layout: &mut PivotLayout, gone: &BTreeSet<u32>) -> Result<()> {
    if gone.is_empty() {
        return Ok(());
    }
    for index in (0..layout.values.len()).rev() {
        if gone.contains(&layout.values[index].field) {
            remove_value(layout, index)?;
        }
    }
    if let Some(stack) = &mut layout.stack {
        let fields = match stack.axis {
            PivotAxis::Rows => &layout.rows,
            _ => &layout.columns,
        };
        let outside = fields.iter().take(stack.position as usize);
        stack.position -= outside.filter(|field| gone.contains(&field.field)).count() as u32;
    }
    for fields in axes(layout) {
        fields.retain(|field| !gone.contains(&field.field));
        for field in fields {
            let sorted =
                |by: &PivotSortKey| by.line.iter().all(|(key, _)| !gone.contains(&key.field));
            field.by = field.by.take().filter(sorted);
        }
    }
    // Behind all column fields is the usual place, which has no stack.
    let columns = layout.columns.len();
    layout.stack = layout
        .stack
        .filter(|stack| stack.axis != PivotAxis::Columns || (stack.position as usize) < columns);
    layout.dates.retain(|dates| !gone.contains(&dates.field));
    layout
        .limits
        .retain(|limit| !gone.contains(&limit.field.field));
    let picked = |paint: &PivotPaint| {
        paint
            .picks
            .iter()
            .all(|(key, _)| !gone.contains(&key.field))
    };
    layout.painted.retain(picked);
    for value in &mut layout.values {
        let base = value.show.as_ref().and_then(PivotShow::base);
        if base.is_some_and(|key| gone.contains(&key.field)) {
            value.show = None;
        }
    }
    Ok(())
}

fn fields(layout: &PivotLayout) -> BTreeSet<u32> {
    layout.placed().map(|field| field.field).collect()
}

fn reports(model: &Model) -> Result<Vec<&PivotTable>> {
    let mut all = Vec::new();
    for &id in model.order() {
        if let Object::Table(sheet) = model.object(id)? {
            all.extend(sheet.pivots());
        }
    }
    Ok(all)
}

/// Whether two reports can share their records.
fn agrees(a: &PivotLayout, b: &PivotLayout) -> bool {
    a.calculated == b.calculated
        && fields(a).union(&fields(b)).all(|&field| {
            let own = match (plain(a, field), plain(b, field)) {
                (Some(a), Some(b)) => equal(a, b),
                _ => true,
            };
            own && all_equal(&named(a, field), &named(b, field))
        })
}

/// A new report takes the groups that its records already have. Refused when it wants others.
pub(super) fn join(layout: &mut PivotLayout, other: &PivotLayout) -> bool {
    let mut next = layout.clone();
    if next.calculated.is_empty() {
        next.calculated.clone_from(&other.calculated);
    }
    for field in fields(other) {
        if named(&next, field).is_empty() {
            for group in named(other, field) {
                let group = fresh(group, &PivotField::new(field));
                next.filters.push(group);
            }
        }
    }
    let agreed = agrees(&next, other);
    if agreed {
        *layout = next;
    }
    agreed
}

/// Adds the other reports on the same records, as far as groups or calculated fields changed.
/// Groups that a layout merely leaves out stay, because a field off every axis is not ungrouped.
/// Only for a field that is `regrouped` the layout has all groups.
pub(super) fn spread(model: &Model, drafts: &mut Vec<Draft>, regrouped: Option<u32>) -> Result<()> {
    let all = reports(model)?;
    let given: Vec<_> = drafts.iter().filter_map(|draft| draft.old).collect();
    let mut others = Vec::<Draft>::new();
    for draft in drafts.iter_mut() {
        let Some(before) = all.iter().find(|pivot| Some(pivot.output) == draft.old) else {
            continue;
        };
        if !Arc::ptr_eq(&before.cache, &draft.cache) {
            continue;
        }
        let on_cache = |pivot: &&&PivotTable| {
            Arc::ptr_eq(&pivot.cache, &draft.cache) && !given.contains(&pivot.output)
        };
        let old = &before.layout;
        let mut changed = Vec::new();
        for field in fields(old).union(&fields(&draft.layout)).copied() {
            if regrouped != Some(field) {
                for group in named(old, field) {
                    let mut now = named(&draft.layout, field).into_iter();
                    if !now.any(|own| same_name(own, group)) {
                        let group = fresh(group, &PivotField::new(field));
                        draft.layout.filters.push(group);
                    }
                }
                // The labels of a field that is grouped in place stay with it too.
                let held = plain(old, field).filter(|own| own.labelled());
                if let Some(own) = held.filter(|_| plain(&draft.layout, field).is_none()) {
                    let own = fresh(own, &PivotField::new(field));
                    draft.layout.filters.push(own);
                }
            }
            // A field that the report did not have takes the group that it has elsewhere.
            if plain(old, field).is_none()
                && plain(&draft.layout, field).is_some_and(|own| own.group.is_none())
            {
                let mut known = all.iter().filter(on_cache);
                let known = known.find_map(|pivot| plain(&pivot.layout, field));
                if let Some(known) = known.filter(|known| known.group.is_some()) {
                    for own in axes(&mut draft.layout).into_iter().flatten() {
                        if own.field == field && own.name().is_none() {
                            (own.group, own.texts) = (known.group.clone(), known.texts.clone());
                        }
                    }
                }
            }
            let own = match (plain(old, field), plain(&draft.layout, field)) {
                (Some(a), Some(b)) => equal(a, b),
                (None, Some(own)) => own.group.is_none(),
                _ => true,
            };
            if !own || !all_equal(&named(old, field), &named(&draft.layout, field)) {
                changed.push(Groups::of(&draft.layout, field));
            }
        }
        let recalculated = old.calculated != draft.layout.calculated;
        if changed.is_empty() && !recalculated {
            continue;
        }
        for pivot in all.iter().filter(on_cache) {
            let known = others
                .iter()
                .position(|other| other.old == Some(pivot.output));
            let index = known.unwrap_or_else(|| {
                others.push(Draft {
                    layout: pivot.layout.clone(),
                    cache: Arc::clone(&pivot.cache),
                    old: Some(pivot.output),
                });
                others.len() - 1
            });
            let layout = &mut others[index].layout;
            for groups in &changed {
                groups.apply(layout, false);
            }
            if recalculated {
                recalculate(layout, &draft.layout)?;
            }
        }
    }
    drafts.append(&mut others);
    for (index, draft) in drafts.iter().enumerate() {
        draft.layout.validate()?;
        let wrong = drafts[..index].iter().any(|other| {
            Arc::ptr_eq(&other.cache, &draft.cache) && !agrees(&other.layout, &draft.layout)
        });
        if wrong {
            return Err(Error::Conflict(draft.layout.anchor));
        }
    }
    Ok(())
}

/// The layout of a report after its field got these groups instead of those it had.
pub(super) fn regroup(
    layout: &PivotLayout,
    field: u32,
    groups: Vec<PivotField>,
) -> Result<PivotLayout> {
    let wrong = groups
        .iter()
        .any(|group| group.field != field || group.group.is_none());
    if wrong || field >= layout.width {
        return Err(Error::Grouping(field));
    }
    let (named, own): (Vec<_>, Vec<_>) = groups.into_iter().partition(|g| g.name().is_some());
    let (items, dates) = named.into_iter().partition(is_items);
    let own = own.into_iter().next();
    let groups = Groups {
        field,
        own: Some(own.unwrap_or_else(|| PivotField::new(field))),
        dates,
        items,
    };
    let mut next = layout.clone();
    groups.apply(&mut next, true);
    Ok(next)
}

/// Gives groups of a report in the layout of Excel what they have there. Groups made by hand are fields
/// of their own with a name, and their source field stays known. Groups of numbers have labels.
pub(super) fn complete(layout: &mut PivotLayout, cache: &PivotCache) -> Result<()> {
    if layout.report.is_none() {
        return Ok(());
    }
    let names = cache.fields();
    let mut taken: BTreeSet<_> = names.iter().map(|name| name.to_lowercase()).collect();
    let groups = layout.placed().filter_map(PivotField::name);
    taken.extend(groups.map(str::to_lowercase));
    taken.extend(layout.calculated.iter().map(|own| own.name.to_lowercase()));
    let mut named = Vec::new();
    for field in axes(layout).into_iter().flatten() {
        let source = names.get(field.field as usize);
        let source = source.ok_or(Error::Grouping(field.field))?;
        let free = field.include.is_none() && field.closed.is_empty() && field.order.is_empty();
        match &field.group {
            Some(PivotGroup::Items(_)) if field.texts.is_none() => {
                let mut all = (2_u32..).map(|number| format!("{source}{number}"));
                let name = all.find(|name| taken.insert(name.to_lowercase()));
                field.texts = Some(PivotTexts {
                    name: name.clone(),
                    ..PivotTexts::default()
                });
                named.push((field.field, name));
            }
            Some(PivotGroup::Numbers { start, end, .. }) if field.texts.is_none() && free => {
                let mut labelled = field.clone();
                labelled.texts = Some(PivotTexts {
                    first: Some(start.clone()),
                    last: Some(end.clone()),
                    days: 1,
                    ..PivotTexts::default()
                });
                // Values without a label, such as empty cells, keep their numbers.
                if Grouping::new(&labelled, cache.column(field.field)).is_ok() {
                    field.texts = labelled.texts;
                }
            }
            _ => {}
        }
    }
    for (field, name) in &named {
        let rename = |key: &mut PivotFieldKey| {
            if key.field == *field && key.name.is_none() {
                key.name.clone_from(name);
            }
        };
        layout
            .limits
            .iter_mut()
            .for_each(|own| rename(&mut own.field));
        let fields = layout.rows.iter_mut().chain(&mut layout.columns);
        for by in fields.filter_map(|field| field.by.as_mut()) {
            by.line.iter_mut().for_each(|(key, _)| rename(key));
        }
    }
    let groups = layout.placed().filter(|own| is_items(own));
    let bases: Vec<_> = groups.map(|own| (own.field, own.form)).collect();
    for (field, form) in bases {
        if plain(layout, field).is_none() {
            layout.filters.push(PivotField {
                form,
                ..PivotField::new(field)
            });
        }
    }
    Ok(())
}
