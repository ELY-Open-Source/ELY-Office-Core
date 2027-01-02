//! Reports that are only kept: their sources follow edits, and a changed source is named.
use eoc_model::{
    Capability, CellAddress, CellRange, DiagnosticKind, KeptPivot, Model, ModelError, Object,
    ObjectId, RuleSettings, SheetGraphic, Snapshot,
};

use super::charts::shows;
use super::resize::Edit;
use super::source::{Status, compare};
use super::{Error, Result, named_source};
use crate::remap::intersection;

/// Why there is no layout for a report at this cell.
pub(super) fn refusal(model: &Model, anchor: CellAddress) -> Error {
    let first = |area: CellRange| (area.table, area.first_row, area.first_column);
    let here = (anchor.table, anchor.row, anchor.column);
    let mut kept = model.kept_pivots().iter().map(|pivot| pivot.output);
    let Some(output) = kept.find(|output| first(*output) == here) else {
        return Error::Missing(anchor);
    };
    let rules = match model.object(anchor.table) {
        Ok(Object::Table(sheet)) => sheet.annotations().rules.iter().any(|rule| {
            let owned = matches!(
                rule.settings,
                RuleSettings::Preserved { shown: Some(_), .. }
            );
            owned && intersection(rule.range, output).is_some()
        }),
        _ => false,
    };
    Error::Kept { anchor, rules }
}

/// A kept report whose cells may differ from what Excel would show after a refresh.
#[derive(Clone, Debug, PartialEq)]
pub struct Outdated {
    pub output: CellRange,
    /// Why. `CacheUnavailable` means that its records are not known.
    pub status: Result<Status>,
    /// Charts that show its old points, by worksheet and place among the drawings.
    pub charts: Vec<(ObjectId, usize)>,
}

/// The reports that EOC cannot refresh and whose source no longer has the values they show,
/// in the order of the worksheets and from top to bottom.
pub fn outdated(snapshot: &Snapshot) -> Result<Vec<Outdated>> {
    let model = snapshot.model();
    let mut found = Vec::new();
    let place = |pivot: &&KeptPivot| {
        let output = pivot.output;
        let sheet = model.order().iter().position(|id| *id == output.table);
        (sheet, output.first_row, output.first_column)
    };
    let mut pivots: Vec<_> = model.kept_pivots().iter().collect();
    pivots.sort_by_key(place);
    for pivot in pivots {
        let source = match &pivot.source_name {
            Some(name) => named_source(model, name).unwrap_or(pivot.source),
            None => pivot.source,
        };
        let status = match &pivot.cache {
            _ if pivot.lost => Err(Error::MissingSource(CellAddress {
                table: pivot.output.table,
                row: pivot.output.first_row,
                column: pivot.output.first_column,
            })),
            Some(cache) => compare(snapshot, source, cache),
            None => Ok(Status::CacheUnavailable),
        };
        if status == Ok(Status::Current) {
            continue;
        }
        let mut charts = Vec::new();
        for &id in model.order() {
            let Object::Table(sheet) = model.object(id)? else {
                continue;
            };
            let drawings = sheet.drawings().iter().enumerate();
            charts.extend(
                drawings
                    .filter(|(_, drawing)| match &drawing.graphic {
                        SheetGraphic::Chart(chart) => shows(chart, pivot.output),
                        _ => false,
                    })
                    .map(|(index, _)| (id, index)),
            );
        }
        found.push(Outdated {
            output: pivot.output,
            status,
            charts,
        });
    }
    Ok(found)
}

/// Kept reports after rows or columns were inserted or deleted. None when nothing changes.
pub(super) fn resized(
    model: &Model,
    edit: Edit,
) -> std::result::Result<Option<Vec<KeptPivot>>, ModelError> {
    projected(model, |area, source| edit.project(area, source))
}

/// Kept reports after their cells moved. `project` gets each area and whether it is a source. A
/// change that they cannot follow is refused, so that none points at the wrong cells.
pub(crate) fn projected(
    model: &Model,
    project: impl Fn(CellRange, bool) -> std::result::Result<CellRange, ModelError>,
) -> std::result::Result<Option<Vec<KeptPivot>>, ModelError> {
    let old = model.kept_pivots();
    let mut next = old.to_vec();
    for pivot in &mut next {
        let refused = ModelError::Restricted {
            object: Some(pivot.output.table),
            level: Capability::Preserve,
            reason: DiagnosticKind::UnsupportedObject,
        };
        if project(pivot.output, false) != Ok(pivot.output) {
            return Err(refused);
        }
        if pivot.source_name.is_none() && !pivot.lost {
            pivot.source = project(pivot.source, true).map_err(|_| refused)?;
        }
    }
    Ok((next != old).then_some(next))
}

/// Kept reports after a table got a new name, or became a range.
pub(crate) fn renamed(model: &Model, old: &str, new: Option<&str>) -> Option<Vec<KeptPivot>> {
    let mut next = model.kept_pivots().to_vec();
    let area = named_source(model, old);
    let mut found = false;
    for pivot in &mut next {
        let name = pivot.source_name.as_ref().map(|name| name.to_uppercase());
        if name == Some(old.to_uppercase()) {
            pivot.source_name = new.map(str::to_owned);
            pivot.source = area.unwrap_or(pivot.source);
            found = true;
        }
    }
    found.then_some(next)
}
