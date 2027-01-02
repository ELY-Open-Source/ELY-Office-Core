//! How values are shown and formatted: dataField, ECMA-376 Part 1 §18.10.1.22 and MS-XLSX §2.6.
use std::collections::BTreeMap;

use eoc_model::{PivotBase, PivotFieldKey, PivotShow};
use eoc_table::format::DateSystem;
use roxmltree::Node;

use super::{Bound, attr, child, children, index, known, number};
use crate::sheet::{strings, styles};
use crate::{Error, Result, opc::Opc};

/// Later kinds stand in an extension of this kind.
pub(super) const LATER: &str = "{E15A36E0-9728-4e99-A89B-3F7291B0FE68}";
pub(super) const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const PREVIOUS: usize = 1_048_828;
const NEXT: usize = 1_048_829;

/// The number formats of a workbook by their numbers, and how it counts days.
#[derive(Default)]
pub(super) struct Formats {
    codes: BTreeMap<u32, String>,
    pub system: DateSystem,
}

impl Formats {
    pub fn read(book: &Opc<'_>, system: DateSystem) -> Result<Self> {
        let mut codes = BTreeMap::new();
        let styles = book.styles()?;
        if let Some(styles) = &styles
            && let Some(list) = child(styles.root_element(), "numFmts")?
        {
            for item in children(list, "numFmt") {
                let id = number(attr(item, "numFmtId")?)?;
                codes.insert(id, strings::decode_format(attr(item, "formatCode")?)?);
            }
        }
        Ok(Self { codes, system })
    }

    pub fn code(&self, id: u32) -> Result<Option<String>> {
        if id == 0 {
            return Ok(None);
        }
        let own = self.codes.get(&id).map(String::as_str);
        let code = own.or_else(|| styles::builtin(id));
        Ok(Some(code.ok_or(Error::Unsupported)?.to_owned()))
    }

    /// The styles are written before the reports, so a format in use has its number.
    pub fn id(&self, code: &str) -> Result<u32> {
        let own = self.codes.iter().find(|(_, known)| known.as_str() == code);
        let builtin = || {
            (1..=49).find(|id| !self.codes.contains_key(id) && styles::builtin(*id) == Some(code))
        };
        own.map(|(&id, _)| id)
            .or_else(builtin)
            .ok_or(Error::Unrepresentable)
    }
}

pub(super) fn read(
    field: Node<'_, '_>,
    bound: &Bound,
    pivots: &[Node<'_, '_>],
) -> Result<Option<PivotShow>> {
    let mut kind = field.attribute("showDataAs").unwrap_or("normal");
    if let Some(list) = child(field, "extLst")? {
        known(list, &[], &["ext"])?;
        for ext in children(list, "ext") {
            if !attr(ext, "uri")?.eq_ignore_ascii_case(LATER) {
                return Err(Error::Unsupported);
            }
            for node in ext.children().filter(Node::is_element) {
                known(node, &["pivotShowAs"], &[])?;
                kind = node.attribute("pivotShowAs").unwrap_or(kind);
            }
        }
    }
    let base = || {
        let base = index(field, "baseField")?;
        let binding = bound.fields.get(base).ok_or(Error::Unsupported)?;
        let name = binding.texts.as_ref().and_then(|texts| texts.name.clone());
        let key = PivotFieldKey {
            field: binding.source,
            name,
        };
        Ok::<_, Error>((base, key))
    };
    let key = || base().map(|(_, key)| key);
    let line = || {
        let (field_index, key) = base()?;
        let item = index(field, "baseItem")?;
        let base = match item {
            PREVIOUS => PivotBase::Previous,
            NEXT => PivotBase::Next,
            _ => {
                let pivot = pivots.get(field_index).ok_or(Error::Unsupported)?;
                let items = child(*pivot, "items")?.ok_or(Error::Unsupported)?;
                let stored = children(items, "item").nth(item);
                let stored = stored.filter(|item| item.attribute("t").is_none_or(|t| t == "data"));
                let place = index(stored.ok_or(Error::Unsupported)?, "x")?;
                let keys = bound.fields[field_index].items();
                PivotBase::Item(keys.get(place).ok_or(Error::InvalidXml)?.clone())
            }
        };
        Ok::<_, Error>((key, base))
    };
    Ok(Some(match kind {
        "normal" => return Ok(None),
        "percentOfRow" => PivotShow::PercentOfRow,
        "percentOfCol" => PivotShow::PercentOfColumn,
        "percentOfTotal" => PivotShow::PercentOfTotal,
        "index" => PivotShow::Index,
        "percentOfParentRow" => PivotShow::PercentOfParentRow,
        "percentOfParentCol" => PivotShow::PercentOfParentColumn,
        "percentOfParent" => PivotShow::PercentOfParent(key()?),
        "runTotal" => PivotShow::Running(key()?),
        "percentOfRunningTotal" => PivotShow::PercentOfRunning(key()?),
        "rankAscending" => PivotShow::RankAscending(key()?),
        "rankDescending" => PivotShow::RankDescending(key()?),
        "difference" => line().map(|(key, base)| PivotShow::Difference(key, base))?,
        "percent" => line().map(|(key, base)| PivotShow::PercentOf(key, base))?,
        "percentDiff" => line().map(|(key, base)| PivotShow::PercentDifference(key, base))?,
        _ => return Err(Error::Unsupported),
    }))
}

/// The name of a kind, whether it stands in the extension, its base field and its base line.
pub(super) fn parts(
    show: &PivotShow,
) -> (
    &'static str,
    bool,
    Option<&PivotFieldKey>,
    Option<&PivotBase>,
) {
    match show {
        PivotShow::PercentOfRow => ("percentOfRow", false, None, None),
        PivotShow::PercentOfColumn => ("percentOfCol", false, None, None),
        PivotShow::PercentOfTotal => ("percentOfTotal", false, None, None),
        PivotShow::Index => ("index", false, None, None),
        PivotShow::PercentOfParentRow => ("percentOfParentRow", true, None, None),
        PivotShow::PercentOfParentColumn => ("percentOfParentCol", true, None, None),
        PivotShow::PercentOfParent(key) => ("percentOfParent", true, Some(key), None),
        PivotShow::Running(key) => ("runTotal", false, Some(key), None),
        PivotShow::PercentOfRunning(key) => ("percentOfRunningTotal", true, Some(key), None),
        PivotShow::RankAscending(key) => ("rankAscending", true, Some(key), None),
        PivotShow::RankDescending(key) => ("rankDescending", true, Some(key), None),
        PivotShow::Difference(key, base) => ("difference", false, Some(key), Some(base)),
        PivotShow::PercentOf(key, base) => ("percent", false, Some(key), Some(base)),
        PivotShow::PercentDifference(key, base) => ("percentDiff", false, Some(key), Some(base)),
    }
}

/// The number that stands for a base line, given the places of the items of its field.
pub(super) fn line(
    base: Option<&PivotBase>,
    place: impl Fn(&eoc_model::PivotItem) -> Option<usize>,
) -> Result<usize> {
    match base {
        None => Ok(0),
        Some(PivotBase::Previous) => Ok(PREVIOUS),
        Some(PivotBase::Next) => Ok(NEXT),
        Some(PivotBase::Item(item)) => place(item).ok_or(Error::Unrepresentable),
    }
}
