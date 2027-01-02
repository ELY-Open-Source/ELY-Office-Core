//! Labels that a report gives to items by hand.
use std::collections::HashSet;

use eoc_model::{PivotCache, PivotLayout};

use super::axis::grouped_items;
use super::{Error, Result, label_text};

/// As in Excel, a new caption must not be the label of another item of its field.
pub(super) fn check(before: &PivotLayout, next: &PivotLayout, cache: &PivotCache) -> Result<()> {
    let Some(texts) = &next.report else {
        return Ok(());
    };
    for field in next.placed().filter(|field| !field.captions.is_empty()) {
        let mut old = before.placed();
        let same =
            |own: &&eoc_model::PivotField| own.field == field.field && own.name() == field.name();
        if old
            .find(same)
            .is_some_and(|own| own.captions == field.captions)
        {
            continue;
        }
        let values: HashSet<_> = cache.column(field.field).cloned().collect();
        let keys: HashSet<_> = grouped_items(field, &Vec::from_iter(values))?
            .into_iter()
            .collect();
        let taken = field.captions.iter().any(|(item, caption)| {
            let caption = caption.to_lowercase();
            let mut others = keys.iter().filter(|key| *key != item);
            others.any(|key| label_text(key, field, texts).to_lowercase() == caption)
        });
        if taken {
            return Err(Error::Conflict(next.anchor));
        }
    }
    Ok(())
}
