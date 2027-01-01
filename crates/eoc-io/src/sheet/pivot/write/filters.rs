use std::collections::HashSet;

use eoc_model::PivotTable;

use super::super::filters::{WHOLE_DAYS, stored_id};
use super::super::limits;
use super::{dictionary::Fields, name, notes::Notes};
use crate::{Error, Result};

pub(super) fn write(
    xml: &mut String,
    pivot: &PivotTable,
    maps: &Fields<'_>,
    notes: Option<&Notes<'_, '_>>,
) -> Result<()> {
    let dates = &pivot.layout.dates;
    let others = &pivot.layout.limits;
    if dates.is_empty() && others.is_empty() {
        return Ok(());
    }
    let names = pivot.cache.fields();
    let mut ids = Vec::new();
    let mut used = HashSet::new();
    for entry in dates {
        let slot = entry.field as usize;
        // A timeline finds its filter by this number.
        let stored = match notes.filter(|n| n.same_fields(names)) {
            Some(notes) => stored_id(notes.table, slot, "dateBetween")?,
            None => None,
        };
        ids.push(stored.filter(|&id| used.insert(id)));
    }
    let count = dates.len() + others.len();
    xml.push_str(&format!(r#"<filters count="{count}">"#));
    for (entry, id) in dates.iter().zip(ids) {
        let slot = entry.field as usize;
        // The members of a group are periods, so a range of days does not apply to them.
        if maps.slots[slot].groups.is_some() {
            return Err(Error::Unrepresentable);
        }
        let id = match id {
            Some(id) => id,
            None => (1..)
                .find(|&id| used.insert(id))
                .ok_or(Error::Unrepresentable)?,
        };
        let title = name(&names[slot])?;
        let (first, last) = (entry.first, entry.last);
        xml.push_str(&format!(
            r#"<filter fld="{slot}" type="dateBetween" evalOrder="-1" id="{id}" name="{title}"><autoFilter ref="A1"><filterColumn colId="0"><customFilters and="1"><customFilter operator="greaterThanOrEqual" val="{first}"/><customFilter operator="lessThanOrEqual" val="{last}"/></customFilters></filterColumn></autoFilter><extLst><ext uri="{WHOLE_DAYS}" xmlns:x15="http://schemas.microsoft.com/office/spreadsheetml/2010/11/main"><x15:pivotFilter useWholeDay="1"/></ext></extLst></filter>"#
        ));
    }
    for limit in others {
        let slot = maps.key(&limit.field)?;
        let [kind, own, filter] = limits::parts(&limit.rule, name)?;
        let stored = match notes.filter(|n| n.same_fields(names)) {
            Some(notes) => stored_id(notes.table, slot, &kind)?,
            None => None,
        };
        let id = match stored.filter(|&id| used.insert(id)) {
            Some(id) => id,
            None => (1..)
                .find(|&id| used.insert(id))
                .ok_or(Error::Unrepresentable)?,
        };
        xml.push_str(&format!(
            r#"<filter fld="{slot}" type="{kind}" evalOrder="-1" id="{id}"{own}><autoFilter ref="A1"><filterColumn colId="0">{filter}</filterColumn></autoFilter></filter>"#
        ));
    }
    xml.push_str("</filters>");
    Ok(())
}
