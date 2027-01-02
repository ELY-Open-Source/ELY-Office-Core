//! Values that stand on an axis like the items of a field. The report is made with its values beside
//! each other, and then its lines are put in the order of Excel 16.0.20625.
use eoc_model::{
    CalculatedValue, PivotAxis, PivotField, PivotForm, PivotFunction, PivotItem, PivotLayout,
    PivotMeasure, PivotStack,
};

use super::{AxisItem, ItemKind, Result};

/// The same layout with its values beside each other.
pub(super) fn beside(layout: &PivotLayout) -> PivotLayout {
    PivotLayout {
        stack: None,
        ..layout.clone()
    }
}

/// A layout in which the values are an ordinary field at their place, and the only value has no name.
/// This field has the number after the last one of the source.
pub fn unstacked(layout: &PivotLayout) -> Option<PivotLayout> {
    let stack = layout.stack()?;
    let mut next = beside(layout);
    let field = PivotField {
        form: stack.form,
        ..PivotField::new(layout.source.column_count)
    };
    let axis = match stack.axis {
        PivotAxis::Rows => &mut next.rows,
        _ => &mut next.columns,
    };
    axis.insert(stack.position as usize, field);
    next.values = vec![PivotMeasure::new(0, PivotFunction::Sum, "")];
    Some(next)
}

pub(super) fn captions(layout: &PivotLayout) -> Result<Vec<PivotItem>> {
    let values = layout.values.iter();
    let items = values
        .map(|value| PivotItem::try_from(CalculatedValue::Text(value.caption.clone())))
        .collect::<std::result::Result<_, _>>()?;
    Ok(items)
}

/// A line, and the line and the value of the plain report that it shows. None for an empty heading.
pub(super) type Line = (AxisItem, Option<(usize, usize)>);

struct Lines<'a> {
    out: Vec<Line>,
    captions: &'a [PivotItem],
}

impl Lines<'_> {
    fn push(&mut self, kind: ItemKind, path: Vec<PivotItem>, shown: Option<(usize, usize)>) {
        let item = AxisItem {
            kind,
            path,
            value: None,
            function: None,
        };
        self.out.push((item, shown));
    }

    /// A total has one line for every value.
    fn totals(
        &mut self,
        kind: ItemKind,
        path: &[PivotItem],
        line: usize,
        function: Option<PivotFunction>,
    ) {
        for value in 0..self.captions.len() {
            let item = AxisItem {
                kind,
                path: path.to_vec(),
                value: Some(value as u32),
                function,
            };
            self.out.push((item, Some((line, value))));
        }
    }

    fn named(&self, path: &[PivotItem], value: usize, inner: &[PivotItem]) -> Vec<PivotItem> {
        [path, &self.captions[value..=value], inner].concat()
    }
}

/// The lines of an axis with its values at their place, from those without.
pub(super) fn lines(
    plain: &[AxisItem],
    fields: &[PivotField],
    stack: PivotStack,
    captions: &[PivotItem],
) -> Vec<Line> {
    let place = stack.position as usize;
    let headed = |form: PivotForm| stack.axis == PivotAxis::Rows && form != PivotForm::Tabular;
    let mut lines = Lines {
        out: Vec::new(),
        captions,
    };
    // Fields outside the values show their subtotals below their items, wherever they stood before.
    let mut open = Vec::<(&[PivotItem], usize, Option<PivotFunction>)>::new();
    let mut at = 0;
    while let Some(item) = plain.get(at) {
        while let Some(&(path, line, function)) = open.last() {
            if item.path.starts_with(path) {
                break;
            }
            lines.totals(ItemKind::Subtotal, path, line, function);
            open.pop();
        }
        let outer = item.path.len() <= place;
        let field = item.path.len().checked_sub(1).map(|level| &fields[level]);
        match item.kind {
            // Nothing stands outside the values any more.
            ItemKind::Across => {}
            ItemKind::GrandTotal => lines.totals(ItemKind::GrandTotal, &[], at, None),
            ItemKind::Subtotal if outer => {
                lines.totals(ItemKind::Subtotal, &item.path, at, item.function);
            }
            ItemKind::Heading if outer => {
                lines.push(ItemKind::Heading, item.path.clone(), None);
                let one = |field: &PivotField| field.totals.len() < 2;
                if field.is_some_and(|field| field.subtotal && field.subtotal_top && one(field)) {
                    open.push((&item.path, at, item.function));
                }
            }
            ItemKind::Detail if outer => {
                if field.is_some_and(|field| headed(field.form)) {
                    lines.push(ItemKind::Heading, item.path.clone(), None);
                }
                for value in 0..captions.len() {
                    let path = lines.named(&item.path, value, &[]);
                    lines.push(ItemKind::Detail, path, Some((at, value)));
                }
            }
            _ => {
                let group = &item.path[..place];
                let inside = |item: &&AxisItem| {
                    item.path.len() > place
                        && item.path.starts_with(group)
                        && item.kind != ItemKind::GrandTotal
                };
                let count = plain[at..].iter().take_while(inside).count();
                for value in 0..captions.len() {
                    if headed(stack.form) {
                        let path = lines.named(group, value, &[]);
                        lines.push(ItemKind::Heading, path, None);
                    }
                    for (line, item) in plain.iter().enumerate().skip(at).take(count) {
                        let path = lines.named(group, value, &item.path[place..]);
                        lines.push(item.kind, path, Some((line, value)));
                        if let Some((item, _)) = lines.out.last_mut() {
                            item.function = plain[line].function;
                        }
                    }
                }
                at += count;
                continue;
            }
        }
        at += 1;
    }
    while let Some((path, line, function)) = open.pop() {
        lines.totals(ItemKind::Subtotal, path, line, function);
    }
    lines.out
}
