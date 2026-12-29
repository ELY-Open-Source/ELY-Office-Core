use std::collections::{BTreeMap, BTreeSet};

use eoc_model::Model;
use roxmltree::Node;

use crate::xml::Edits;
use crate::{Error, MAX_EXPANDED_BYTES, Result};

pub(crate) fn sources(before: &Model, after: &Model) -> Result<Vec<usize>> {
    if after.order().is_empty() {
        return Err(Error::Unrepresentable);
    }
    let original: BTreeMap<_, _> = before
        .order()
        .iter()
        .enumerate()
        .map(|(i, &id)| (id, i))
        .collect();
    after
        .order()
        .iter()
        .map(|&id| {
            let source = after.copy_source(id).unwrap_or(id);
            original.get(&source).copied().ok_or(Error::Unrepresentable)
        })
        .collect()
}

pub(crate) fn unchanged_positions(before: &Model, after: &Model) -> Result<BTreeSet<usize>> {
    let copied: BTreeSet<_> = after
        .order()
        .iter()
        .filter_map(|&id| after.copy_source(id))
        .collect();
    let mut same = BTreeSet::new();
    for (index, (&old, &new)) in before.order().iter().zip(after.order()).enumerate() {
        if old == new && !copied.contains(&old) && before.object(old)? == after.object(new)? {
            same.insert(index);
        }
    }
    Ok(same)
}

pub(crate) fn copy_name(name: &str, taken: &mut BTreeSet<String>, limit: usize) -> Result<String> {
    for suffix in 2..=taken.len() + 2 {
        let suffix = suffix.to_string();
        let mut used = suffix.len();
        let mut copy = String::new();
        for ch in name.chars() {
            used += ch.len_utf16();
            if used > limit {
                break;
            }
            copy.push(ch);
        }
        copy.push_str(&suffix);
        if taken.insert(copy.to_uppercase()) {
            return Ok(copy);
        }
    }
    Err(Error::Unrepresentable)
}

pub(crate) fn rewrite(
    entries: &[Node<'_, '_>],
    replacements: impl Iterator<Item = Result<String>>,
    edits: &mut Edits,
) -> Result<()> {
    let last = entries.last().ok_or(Error::InvalidPackage)?;
    let text = last.document().input_text();
    for pair in entries.windows(2) {
        if pair[0].parent() != pair[1].parent()
            || !text[pair[0].range().end..pair[1].range().start]
                .trim()
                .is_empty()
        {
            return Err(Error::Unrepresentable);
        }
    }
    let end = last.range().end;
    let mut slots = entries.iter();
    let mut remaining = MAX_EXPANDED_BYTES;
    for item in replacements {
        let fragment = item?;
        remaining = remaining.checked_sub(fragment.len()).ok_or(Error::Limit)?;
        let span = slots.next().map_or(end..end, Node::range);
        edits.replace(span, fragment);
    }
    for unused in slots {
        edits.replace(unused.range(), String::new());
    }
    Ok(())
}
