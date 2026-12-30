use std::collections::BTreeSet;

use roxmltree::Node;

use super::{child, children, direct, flag, insert, number, set_attribute};
use crate::sheet::{COLUMNS, ROWS};
use crate::xml::Edits;
use crate::{Error, Result};

fn axis(rows: bool) -> (&'static str, u32, u32) {
    if rows {
        ("rowBreaks", ROWS, COLUMNS)
    } else {
        ("colBreaks", COLUMNS, ROWS)
    }
}

fn index(node: Node<'_, '_>) -> Result<u32> {
    number(node.attribute("id").ok_or(Error::InvalidXml)?)
}

pub(super) fn read(sheet: Node<'_, '_>, rows: bool, remaining: &mut usize) -> Result<Vec<u32>> {
    let (key, limit, across) = axis(rows);
    let Some(list) = child(sheet, key)? else {
        return Ok(Vec::new());
    };
    let mut seen = BTreeSet::new();
    let mut manual = Vec::new();
    for item in children(list, "brk") {
        *remaining = remaining
            .checked_sub(size_of::<u32>())
            .ok_or(Error::Limit)?;
        let id = index(item)?;
        let start = item.attribute("min").map(number).transpose()?.unwrap_or(0);
        let end = item
            .attribute("max")
            .map(number)
            .transpose()?
            .unwrap_or(across - 1);
        if id == 0 || id >= limit || start > end || end >= across || !seen.insert(id) {
            return Err(Error::InvalidXml);
        }
        // MS-OI29500 §2.1.589 applies a break across the sheet regardless of min and max.
        flag(item, "pt")?;
        if flag(item, "man")?.unwrap_or(false) {
            manual.push(id);
        }
    }
    for (key, count) in [("count", seen.len()), ("manualBreakCount", manual.len())] {
        if list
            .attribute(key)
            .map(number)
            .transpose()?
            .is_some_and(|v| v as usize != count)
        {
            return Err(Error::InvalidXml);
        }
    }
    manual.sort_unstable();
    Ok(manual)
}

fn plain(node: Node<'_, '_>, keys: &[&str]) -> bool {
    node.attributes()
        .all(|a| a.namespace().is_none() && keys.contains(&a.name()))
        && node
            .children()
            .all(|n| n.is_text() && n.text().is_some_and(|s| s.trim().is_empty()))
}

fn encoded(id: u32, across: u32, ns: &str) -> String {
    format!(
        r#"<brk xmlns="{ns}" id="{id}" max="{}" man="1"/>"#,
        across - 1
    )
}

pub(super) fn write(
    sheet: Node<'_, '_>,
    ns: &str,
    rows: bool,
    wanted: &[u32],
    edits: &mut Edits,
) -> Result<()> {
    let (key, _, across) = axis(rows);
    let count = wanted.len();
    // MS-OI29500 §2.1.645 constrains both counts, including generated automatic breaks.
    if count >= 1023 {
        return Err(Error::Unrepresentable);
    }
    let Some(list) = child(sheet, key)? else {
        if count != 0 {
            let mut text =
                format!(r#"<{key} xmlns="{ns}" count="{count}" manualBreakCount="{count}">"#);
            for &id in wanted {
                text.push_str(&encoded(id, across, ns));
            }
            text.push_str(&format!("</{key}>"));
            insert(sheet, key, text, edits)?;
        }
        return Ok(());
    };
    direct(sheet, list)?;
    let mut total = count;
    let mut next = wanted.iter().copied().peekable();
    let mut previous = 0;
    let mut removed = Vec::new();
    for item in list.children().filter(Node::is_element) {
        if !item.has_tag_name((ns, "brk")) {
            return Err(Error::Unrepresentable);
        }
        let id = index(item)?;
        if id <= previous {
            return Err(Error::Unrepresentable);
        }
        previous = id;
        let at = item.range().start;
        while let Some(added) = next.next_if(|&v| v < id) {
            edits.replace(at..at, encoded(added, across, ns));
        }
        let keep = next.next_if_eq(&id).is_some();
        let manual = flag(item, "man")?.unwrap_or(false);
        if manual == keep {
            total += usize::from(!manual);
        } else if flag(item, "pt")?.unwrap_or(false) {
            return Err(Error::Unrepresentable);
        } else if keep {
            set_attribute(item, "man", "1", edits)?;
        } else if plain(item, &["id", "min", "max", "man", "pt"]) {
            removed.push(item.range());
        } else {
            return Err(Error::Unrepresentable);
        }
    }
    if total >= 1023 {
        return Err(Error::Unrepresentable);
    }
    if total == 0 {
        if list
            .attributes()
            .any(|a| a.namespace().is_some() || !matches!(a.name(), "count" | "manualBreakCount"))
            || list.children().any(|n| {
                n.is_comment()
                    || n.is_pi()
                    || n.is_text() && n.text().is_some_and(|s| !s.trim().is_empty())
            })
        {
            return Err(Error::Unrepresentable);
        }
        edits.replace(list.range(), String::new());
        return Ok(());
    }
    for range in removed {
        edits.replace(range, String::new());
    }
    let mut tail = String::new();
    for id in next {
        tail.push_str(&encoded(id, across, ns));
    }
    if !tail.is_empty() {
        edits.append(list, tail)?;
    }
    set_attribute(list, "count", &total.to_string(), edits)?;
    set_attribute(list, "manualBreakCount", &count.to_string(), edits)
}
