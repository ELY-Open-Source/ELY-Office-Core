//! Completes sheets that were read before the sheets they refer to.
use std::collections::BTreeSet;

use eoc_model::{
    DiagnosticKind, Location, Model, Object, ObjectId, SettledTable, Settlement, Table,
};

use crate::{DocumentApp, Error, Parts, Result, odf, opc, sheet};

pub(crate) struct Waiting {
    pub tables: Vec<ObjectId>,
    /// Tables without rules or sparklines, which a sparkline to a missing sheet may explain.
    bare: BTreeSet<ObjectId>,
    issues: Vec<(DiagnosticKind, Location)>,
}

fn table(model: &Model, id: ObjectId) -> Result<&Table> {
    match model.object(id)? {
        Object::Table(table) => Ok(table),
        _ => Err(Error::InvalidRange),
    }
}

fn issues(model: &Model) -> impl Iterator<Item = (DiagnosticKind, Location)> + '_ {
    model
        .diagnostics()
        .map(|issue| (issue.kind, issue.location.clone()))
}

impl Waiting {
    pub(crate) fn take(model: &mut Model) -> Result<Self> {
        let tables = model.take_unresolved_tables();
        let mut bare = BTreeSet::new();
        for &id in &tables {
            if table(model, id)?.annotations().is_empty() {
                bare.insert(id);
            }
        }
        Ok(Self {
            issues: issues(model).collect(),
            tables,
            bare,
        })
    }

    pub(crate) fn lacks_annotations(&self, id: ObjectId) -> bool {
        self.bare.contains(&id)
    }

    pub(crate) fn finish(self, model: &Model) -> Result<Settlement> {
        let mut tables = Vec::new();
        for &id in &self.tables {
            let table = table(model, id)?;
            tables.push(SettledTable {
                table: id,
                annotations: self.bare.contains(&id).then(|| table.annotations().clone()),
                pivots: table.pivots().to_vec(),
            });
        }
        Ok(Settlement {
            tables,
            drawings: Vec::new(),
            tabs: Vec::new(),
            kept: model.kept_pivots().to_vec(),
            issues: issues(model)
                .filter(|issue| !self.issues.contains(issue))
                .collect(),
        })
    }
}

pub(crate) fn workbook(
    parts: &Parts,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<Settlement> {
    if parts.contains(odf::MIME) {
        let doc = crate::xml::parse(parts.text(odf::CONTENT)?)?;
        let body = odf::body(doc.root_element(), DocumentApp::Table)?;
        let mut settlement = odf::sheet::settle(body, model, remaining)?;
        settlement.drawings = odf::late_drawings(parts, model, remaining)?;
        return Ok(settlement);
    }
    let book = opc::Opc::open(parts)?;
    let mut settlement = sheet::settle(&book, model, remaining)?;
    settlement.drawings = sheet::late_drawings(&book, model, remaining)?;
    settlement.tabs = sheet::tab_drawings(&book, model, remaining)?;
    Ok(settlement)
}
