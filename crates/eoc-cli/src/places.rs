use std::collections::HashMap;
use std::ops::Range;

use eoc::doc::{ReferenceIndex, reference_index};
use eoc::model::{
    CellAddress, CellRange, Diagnostic, Drawing, GuardKind, Location, Model, Object, ObjectId,
    Place, Shape, SlideId, Snapshot, StoryId,
};
use eoc::table::pivot::{Cramped, Room};
use serde_json::{Map, Value, json};

use crate::error::{Failure, Site};

/// Names a document's objects by their position in the opened source, which manifests also use.
/// A block in a table cell has the position of the outermost table and a path through the cells.
pub struct Places<'a> {
    pub model: &'a Model,
    objects: HashMap<ObjectId, usize>,
    slides: HashMap<SlideId, usize>,
}

pub fn cell_name(row: u32, column: u32) -> String {
    let mut letters = Vec::new();
    let mut rest = column + 1;
    while rest > 0 {
        letters.push(b'A' + ((rest - 1) % 26) as u8);
        rest = (rest - 1) / 26;
    }
    letters.reverse();
    format!("{}{}", String::from_utf8_lossy(&letters), row + 1)
}

pub fn range_name(range: CellRange) -> String {
    let first = cell_name(range.first_row, range.first_column);
    let last = cell_name(
        range.first_row + range.row_count - 1,
        range.first_column + range.column_count - 1,
    );
    if first == last {
        first
    } else {
        format!("{first}:{last}")
    }
}

pub fn kind(object: &Object) -> &'static str {
    match object {
        Object::Paragraph(_) => "paragraph",
        Object::Table(_) => "table",
        Object::Chart(_) => "chart",
        Object::Equation(_) => "equation",
        Object::Drawing(Drawing { shape, .. }) => match shape {
            Shape::Rectangle => "rectangle",
            Shape::Ellipse => "ellipse",
            Shape::Path(_) => "path",
            Shape::Group(_) => "group",
            Shape::TextBox(_) | Shape::StoryBox(_) => "text_box",
            Shape::Picture(_) => "picture",
            Shape::Connector { .. } => "connector",
        },
    }
}

pub fn bytes(range: &Range<usize>) -> Value {
    json!([range.start, range.end])
}

impl<'a> Places<'a> {
    pub fn new(snapshot: &'a Snapshot) -> Self {
        let model = snapshot.model();
        Self {
            model,
            objects: model
                .order()
                .iter()
                .enumerate()
                .map(|(index, &id)| (id, index))
                .collect(),
            slides: model
                .slides()
                .iter()
                .enumerate()
                .map(|(index, &id)| (id, index + 1))
                .collect(),
        }
    }

    pub fn slide(&self, id: SlideId) -> Option<usize> {
        self.slides.get(&id).copied()
    }

    fn object_map(&self, id: ObjectId) -> Map<String, Value> {
        let mut map = Map::new();
        let (mut outer, mut path) = (id, Vec::new());
        while let Ok(Place::Story {
            story: StoryId::Cell(cell),
            index,
        }) = self.model.place(outer)
        {
            path.push(json!({ "cell": cell_name(cell.row, cell.column), "block": index }));
            outer = cell.table;
        }
        if let Some(&index) = self.objects.get(&outer) {
            map.insert("object".into(), index.into());
        }
        if !path.is_empty() {
            path.reverse();
            map.insert("path".into(), path.into());
        }
        if let Ok(object) = self.model.object(id) {
            map.insert("kind".into(), kind(object).into());
        }
        if let Some(sheet) = self.model.sheet(id) {
            map.insert("sheet".into(), sheet.name.as_str().into());
        }
        if let Ok(Some(slide)) = self.model.slide_of(id) {
            map.insert("slide".into(), self.slide(slide).into());
        }
        map
    }

    pub fn object(&self, id: ObjectId) -> Value {
        self.object_map(id).into()
    }

    pub fn cell(&self, at: CellAddress) -> Value {
        let mut map = self.object_map(at.table);
        map.insert("cell".into(), cell_name(at.row, at.column).into());
        map.into()
    }

    pub fn site(&self, site: Site) -> Value {
        match site {
            Site::Object(id) => self.object(id),
            Site::Cell(at) => self.cell(at),
            Site::Place(location) => self.location(&location),
        }
    }

    pub fn location(&self, location: &Location) -> Value {
        let mut map = location
            .object()
            .map_or_else(Map::new, |id| self.object_map(id));
        match location {
            Location::Document | Location::Object(_) => {}
            Location::Cells(range) => {
                map.insert("range".into(), range_name(*range).into());
            }
            Location::CellText {
                cell,
                bytes: range,
                family,
            } => {
                map.insert("cell".into(), cell_name(cell.row, cell.column).into());
                map.insert("bytes".into(), bytes(range));
                map.insert("family".into(), family.as_ref().into());
            }
            Location::Text {
                bytes: range,
                family,
                ..
            } => {
                map.insert("bytes".into(), bytes(range));
                map.insert("family".into(), family.as_ref().into());
            }
            Location::Source {
                part, bytes: range, ..
            } => {
                map.insert("part".into(), part.as_ref().into());
                map.insert("source_bytes".into(), bytes(range));
            }
        }
        map.into()
    }

    pub fn diagnostic(&self, issue: &Diagnostic) -> Value {
        json!({
            "kind": format!("{:?}", issue.kind),
            "location": self.location(&issue.location),
            "slide": issue.source_slide.and_then(|id| self.slide(id)),
            "effect": issue.effect.as_deref(),
            "setting": issue.setting,
            "impact": format!("{:?}", issue.impact),
            "level": format!("{:?}", issue.level),
            "actions": issue.actions.iter().map(|a| format!("{a:?}")).collect::<Vec<_>>(),
            "blocks_save": issue.blocks_save,
        })
    }

    /// Pivot reports that lack cells. A saved XLSX file has them, unless a cell is in the way.
    pub fn cramped(&self, reports: &[Cramped]) -> Vec<Value> {
        let cells = |area| self.location(&Location::Cells(area));
        let report = |report: &Cramped| {
            let taken = match report.room {
                Room::Taken(at) => cells(CellRange {
                    table: at.table,
                    first_row: at.row,
                    first_column: at.column,
                    row_count: 1,
                    column_count: 1,
                }),
                Room::Free | Room::Unknown => Value::Null,
            };
            json!({
                "name": report.name,
                "location": cells(report.output),
                "spaced": report.room == Room::Free,
                "taken": taken,
                "loses_cells": report.is_dangerous(),
            })
        };
        reports.iter().map(report).collect()
    }

    pub fn diagnostics(&self) -> Vec<Value> {
        self.model
            .diagnostics()
            .map(|d| self.diagnostic(d))
            .collect()
    }

    /// Add the source position of the object a failure names.
    /// Whether the operation `protect_part` lifts the protection at this object.
    fn liftable(&self, id: ObjectId) -> bool {
        let Some(place) = self.model.guard_at(id, false) else {
            return false;
        };
        let mut parts = self.model.guarded_parts();
        parts.any(|(at, part)| at == place && !part.keyed && part.kind != GuardKind::List)
    }

    pub fn locate(&self, failure: Failure) -> Failure {
        match failure.site.clone() {
            Some(site) => {
                let liftable = matches!(site, Site::Object(id) if self.liftable(id));
                let location = self.site(site);
                let failure = failure.with("location", location);
                if liftable && failure.fields.get("restriction") == Some(&"ProtectedRegion".into())
                {
                    failure.with("choices", json!(["protect_part"]))
                } else {
                    failure
                }
            }
            None => failure,
        }
    }
}

/// Bookmarks of a text document, empty for the other applications.
pub fn bookmarks(model: &Model) -> Result<ReferenceIndex, Failure> {
    if model.slides().is_empty() && !model.order().iter().any(|&id| model.sheet(id).is_some()) {
        Ok(reference_index(model)?)
    } else {
        Ok(ReferenceIndex::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eoc::model::{Document, GuardedPart, ModelError, Object};

    #[test]
    fn a_refusal_names_the_operation_only_where_it_helps() {
        for (kind, keyed, known, helps) in [
            (GuardKind::Section, false, true, true),
            (GuardKind::Section, true, true, false),
            (GuardKind::List, false, true, false),
            // A lock that is no protection of a part, as on a content control.
            (GuardKind::Section, false, false, false),
        ] {
            let mut model = Model::default();
            let id = model.insert(Object::Paragraph("text".into())).unwrap();
            if known {
                let part = GuardedPart {
                    kind,
                    protected: true,
                    keyed,
                    key: None,
                    members: vec![id],
                };
                model.record_guard(0, part).unwrap();
            }
            let snapshot = Document::new(model).unwrap().snapshot().unwrap();
            let refused = ModelError::Restricted {
                object: Some(id),
                level: eoc::model::Capability::ReadOnly,
                reason: eoc::model::DiagnosticKind::ProtectedRegion,
            };
            let named = Places::new(&snapshot).locate(refused.into()).json();
            let expected = if helps {
                json!(["protect_part"])
            } else {
                json!([])
            };
            assert_eq!(named["choices"], expected, "{kind:?} {keyed} {known}");
        }
    }

    #[test]
    fn columns_continue_after_z() {
        for (column, name) in [
            (0, "A3"),
            (25, "Z3"),
            (26, "AA3"),
            (701, "ZZ3"),
            (702, "AAA3"),
            (16_383, "XFD3"),
        ] {
            assert_eq!(cell_name(2, column), name);
        }
    }
}
