use std::collections::BTreeMap;

use eoc_model::{CalculatedValue, DateSystem, ObjectId, Snapshot};
use roxmltree::Node;

use super::dynamic::Metadata;
use super::group_write::Layout;
use super::{cells, child, children, root, strings, update, worksheets};
use crate::opc::Opc;
use crate::xml::blocks::{Blocks, List};
use crate::xml::{self, Edits};
use crate::{Error, MAX_PACKAGE_BYTES, Parts, Result};

const SPACE: (&str, &str) = ("http://www.w3.org/XML/1998/namespace", "space");

type Updates<'a> = BTreeMap<(u32, u32), &'a CalculatedValue>;

pub(super) mod deferred;

pub(crate) fn error_code(text: &str) -> bool {
    matches!(
        text,
        "#NULL!" | "#DIV/0!" | "#VALUE!" | "#REF!" | "#NAME?" | "#NUM!" | "#N/A"
    )
}

/// Whether a plain cell has a stored form for the result.
fn storable(value: &CalculatedValue) -> bool {
    match value {
        CalculatedValue::Number(n) => n.is_finite(),
        CalculatedValue::Error(code) => error_code(code),
        CalculatedValue::Boolean(_) | CalculatedValue::Text(_) => true,
        CalculatedValue::Blank => false,
    }
}

pub(crate) fn ordinary(cell: Node<'_, '_>) -> Result<bool> {
    let Some(f) = child(cell, "f")? else {
        return Ok(false);
    };
    if child(cell, "is")?.is_some() {
        return Err(Error::InvalidXml);
    }
    Ok(matches!(strings::kind(cell), "n" | "b" | "str" | "e" | "d")
        && !cell.has_attribute("cm")
        && (!cell.has_attribute("vm") || strings::kind(cell) == "e")
        && f.parent() == Some(cell)
        && matches!(f.attribute("t"), None | Some("normal"))
        && f.attributes().all(|a| {
            xml::is_space(&a) || a.namespace().is_none() && matches!(a.name(), "t" | "ca")
        })
        && f.children().all(|n| n.is_text())
        && f.text().is_some_and(|text| !text.trim().is_empty()))
}

pub(super) fn cached(
    cell: Node<'_, '_>,
    metadata: &Metadata,
    system: DateSystem,
) -> Result<Option<CalculatedValue>> {
    if !metadata.plain(cell)? {
        return Ok(None);
    }
    match metadata.error(cell)? {
        Some(code) => Ok(Some(CalculatedValue::Error(code.to_owned()))),
        None => raw_cached(cell, system),
    }
}

fn raw_cached(cell: Node<'_, '_>, system: DateSystem) -> Result<Option<CalculatedValue>> {
    let Some(value) = child(cell, "v")? else {
        return Ok(None);
    };
    let text = strings::value(value)?;
    let result = match strings::kind(cell) {
        "n" | "d" if text.is_empty() => return Ok(None),
        "n" => CalculatedValue::Number(crate::xml::finite_number(&text)?),
        "d" => CalculatedValue::Number(super::iso::date(&text, system)?),
        "b" => CalculatedValue::Boolean(match text.trim() {
            "0" => false,
            "1" => true,
            _ => return Err(Error::InvalidXml),
        }),
        "str" => CalculatedValue::Text(text),
        "e" if error_code(&text) => CalculatedValue::Error(text),
        _ => return Ok(None),
    };
    Ok(Some(result))
}

#[cfg(test)]
fn recalculate_on_load(parts: &Parts) -> Result<bool> {
    Ok(super::settings::read(&Opc::open(parts)?)?.full_calc_on_load)
}

fn apply(out: &mut Parts, path: &str, source: &str, edits: Edits) -> Result<()> {
    let mut updated = edits.apply(source)?;
    if updated == source {
        return Ok(());
    }
    if source.contains("AlternateContent")
        && let Some(merged) = xml::sync(source, &updated)?
    {
        updated = merged;
    }
    out.set(path, updated)
}

fn set_cache(
    edits: &mut Edits,
    cell: Node<'_, '_>,
    result: &CalculatedValue,
    remaining: &mut usize,
    system: DateSystem,
) -> Result<()> {
    let f = child(cell, "f")?;
    let old = child(cell, "v")?;
    if let Some(value) = old
        && (!strings::plain_value(value) || f.is_some_and(|f| value.range().start < f.range().end))
    {
        return Err(Error::Unrepresentable);
    }
    if let Some(rich) = xml::unqualified(cell, "vm") {
        edits.replace(rich.range(), String::new());
    } else if raw_cached(cell, system)?.as_ref() == Some(result) {
        return Ok(());
    }
    let (kind, text, preserve) = match result {
        CalculatedValue::Number(n) if strings::kind(cell) == "d" => {
            ("d", super::iso::write(*n, system)?, false)
        }
        CalculatedValue::Number(n) if n.is_finite() => ("n", crate::xml::number(*n), false),
        CalculatedValue::Boolean(b) => ("b", u8::from(*b).to_string(), false),
        CalculatedValue::Text(s) => ("str", strings::encode(s)?, s.trim() != s),
        CalculatedValue::Error(code) if error_code(code) => ("e", strings::encode(code)?, false),
        CalculatedValue::Error(_) | CalculatedValue::Number(_) | CalculatedValue::Blank => {
            return Err(Error::Unrepresentable);
        }
    };
    *remaining = remaining.checked_sub(text.len()).ok_or(Error::Limit)?;
    if strings::kind(cell) != kind {
        if let Some(attr) = xml::unqualified(cell, "t") {
            edits.replace(attr.range_value(), kind.to_owned());
        } else {
            update::insert_attr(edits, cell, format!(r#" t="{kind}""#))?;
        }
    }
    if let Some(value) = old {
        if preserve && value.ancestors().find_map(|n| n.attribute(SPACE)) != Some("preserve") {
            if let Some(space) = value.attribute_node(SPACE) {
                edits.replace(space.range_value(), "preserve".into());
            } else {
                update::insert_attr(edits, value, r#" xml:space="preserve""#.into())?;
            }
        }
        edits.set_inner(value, text)?;
    } else {
        let ns = cell.tag_name().namespace().ok_or(Error::InvalidXml)?;
        let space = if preserve {
            r#" xml:space="preserve""#
        } else {
            ""
        };
        let value = format!(r#"<v xmlns="{ns}"{space}>{text}</v>"#);
        if let Some(f) = f {
            let at = f.range().end;
            edits.replace(at..at, value);
        } else {
            edits.append(cell, value)?;
        }
    }
    Ok(())
}

fn set_sheet(
    out: &mut Parts,
    path: &str,
    source: &str,
    ns: &str,
    (updates, marks): (&Updates<'_>, &mut deferred::Marks),
    remaining: &mut usize,
    layout: &Layout<'_>,
) -> Result<()> {
    let system = layout.system;
    let body = Blocks::split(source, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    let sheet = root(&doc, ns, "worksheet")?;
    if let Some(merged) = child(sheet, "mergeCells")? {
        for entry in children(merged, "mergeCell") {
            update::check_range(
                updates,
                entry.attribute("ref").ok_or(Error::InvalidXml)?,
                true,
            )?;
        }
    }
    let grouped =
        |r, c| layout.sheet.formula_region(r, c).is_some() || layout.ranges.contains_key(&(r, c));
    super::filled(&body, sheet, ns, |range, _| {
        let (rows, columns) = super::area(range)?;
        if grouped(rows.start, columns.start) {
            return Ok(());
        }
        update::check_range(updates, range, false)
    })?;
    let mut edits = Edits::default();
    let mut matched = 0;
    let marked = !marks.is_empty();
    let mut touched = updates
        .keys()
        .map(|key| key.0)
        .chain(marks.rows())
        .collect::<Vec<_>>();
    touched.sort_unstable();
    touched.dedup();
    body.edit(
        sheet,
        &mut edits,
        super::touches(&touched),
        |block, edits| {
            let data = child(block.sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
            let mut next = block.first;
            for row in super::rows_from(data, block.first) {
                let (r, row) = row?;
                next = r + 1;
                for item in cells(row, r) {
                    let (c, cell) = item?;
                    let f = child(cell, "f")?;
                    let grouped = grouped(r, c);
                    if marked {
                        marks.withdraw((r, c), cell, edits)?;
                        marks.patch((r, c), cell, f, grouped, edits)?;
                    }
                    if let Some(value) = updates.get(&(r, c)) {
                        if layout.followers.contains(&(r, c)) {
                            if f.is_some()
                                || child(cell, "is")?.is_some()
                                || cell.has_attribute("cm")
                                || !grouped
                                    && (cell.has_attribute("vm")
                                        || child(cell, "v")?.is_some_and(|v| {
                                            v.text().is_some_and(|s| !s.is_empty())
                                        }))
                            {
                                return Err(Error::Unrepresentable);
                            }
                        } else if !ordinary(cell)? && !(grouped && f.is_some()) {
                            return Err(Error::Unrepresentable);
                        }
                        set_cache(edits, cell, value, remaining, system)?;
                        matched += 1;
                    }
                }
            }
            Ok(next)
        },
    )?;
    if matched != updates.len() {
        return Err(Error::Unrepresentable);
    }
    if marked {
        let mut flags = Edits::default();
        marks.finish(sheet, &mut flags)?;
        edits.extend(body.frame_edits(flags));
    }
    apply(out, path, source, edits)
}

// Cross-profile XLSX rewrites rebuild the formula elements before their cache flags are restored.
pub(super) fn restore(
    parts: &mut Parts,
    path: &str,
    ns: &str,
    layout: &Layout<'_>,
    marked: &[(u32, u32)],
) -> Result<()> {
    let mut marks = deferred::Marks::default();
    for &at in marked {
        marks.postpone(at);
    }
    let source = parts.text(path)?.to_owned();
    let mut remaining = MAX_PACKAGE_BYTES;
    set_sheet(
        parts,
        path,
        &source,
        ns,
        (&Updates::new(), &mut marks),
        &mut remaining,
        layout,
    )
}

/// Whether everything that a formula reads lies in other workbooks, so that no edit here can change
/// the result that came with it.
fn linked_only(model: &eoc_model::Model, at: eoc_model::CellAddress) -> bool {
    let Ok(eoc_model::Object::Table(table)) = model.object(at.table) else {
        return false;
    };
    let source = table.formula(at.row, at.column);
    source
        .filter(|source| source.contains('['))
        .is_some_and(|source| {
            eoc_table::formula::parse(source).is_ok_and(|formula| {
                let references = formula.references();
                !references.is_empty() && references.iter().all(|r| r.workbook.is_some())
            })
        })
}

pub(crate) fn write(
    parts: &mut Parts,
    before: &eoc_model::Model,
    snapshot: &Snapshot,
    order: &[ObjectId],
) -> Result<()> {
    let mut spills = BTreeMap::<ObjectId, BTreeMap<_, _>>::new();
    for (at, span) in snapshot.spills() {
        if snapshot.confirmed_result(at).is_some() {
            spills
                .entry(at.table)
                .or_default()
                .insert((at.row, at.column), span);
        }
    }
    let mut updates = BTreeMap::<ObjectId, Updates<'_>>::new();
    for (at, _) in snapshot.calculated_cells() {
        let Some(value) = snapshot.confirmed_result(at) else {
            continue;
        };
        updates
            .entry(at.table)
            .or_default()
            .insert((at.row, at.column), value);
    }
    let model = snapshot.model();
    for (at, stored) in model.placed_formula_caches(before) {
        // A confirmed result that equals the stored one is not listed as calculated.
        let confirmed = snapshot.confirmed_result(at);
        let value = confirmed.unwrap_or(stored);
        if storable(value) || confirmed.is_some() && *value != CalculatedValue::Blank {
            updates
                .entry(at.table)
                .or_default()
                .insert((at.row, at.column), value);
        }
    }
    let book = Opc::open(parts)?;
    let (workbook, paths) = worksheets(&book)?;
    if paths.len() != order.len() {
        return Err(Error::Unrepresentable);
    }
    let mut out = parts.clone();
    let mut deferred = deferred::Writer::new(before, snapshot, workbook.root_element(), order)?;
    let mut cm = None;
    let mut remaining = MAX_PACKAGE_BYTES;
    for (path, id) in paths.iter().zip(order) {
        let mut layout =
            Layout::plan(before, snapshot, *id, spills.remove(id).unwrap_or_default())?;
        let mut changes = updates.remove(id).unwrap_or_default();
        // Cells of an array that moved bring their last results along, but have no formula of their own.
        let members = changes.keys().copied().filter(|&(r, c)| {
            layout.sheet.formula(r, c).is_none() && layout.sheet.formula_region(r, c).is_some()
        });
        layout.followers.extend(members);
        let marks = deferred.sheet(*id);
        for pos in &layout.clear {
            changes.remove(pos);
            marks.postpone(*pos);
        }
        let ns = book.class.sheet();
        let original = book.xml(path)?;
        let spilled = !layout.ranges.is_empty() || !layout.clear.is_empty();
        let own;
        let source = if spilled || !changes.is_empty() || !marks.is_empty() {
            own = super::group_write::unmarked(original, ns, &layout.sheet)?;
            own.as_ref()
        } else {
            original
        };
        let marked;
        let source = if !layout.ranges.is_empty()
            || !layout.clear.is_empty()
            || !layout.sheet.formula_regions().is_empty()
        {
            if layout.dynamic && cm.is_none() {
                cm = Some(super::dynamic::ensure(&mut out)?);
            }
            marked = layout.markup(source, ns, snapshot.model(), cm)?;
            marked.as_str()
        } else {
            source
        };
        let extended;
        let source = if layout.followers.is_empty() {
            source
        } else {
            extended = update::blanks(source, ns, &layout.followers)?;
            &extended
        };
        if source != original {
            out.set(path, source.to_owned())?;
        }
        if !changes.is_empty() || !marks.is_empty() {
            set_sheet(
                &mut out,
                path,
                source,
                ns,
                (&changes, marks),
                &mut remaining,
                &layout,
            )?;
        }
    }
    deferred.finish(&mut out, &book, snapshot)?;
    if !updates.is_empty() || !spills.is_empty() {
        return Err(Error::Unrepresentable);
    }
    if !std::ptr::eq(before, snapshot.model()) {
        crate::opc::chain::discard(&book, &mut out)?;
        let stage = out.clone();
        let book = Opc::open(&stage)?;
        crate::opc::chain::discard_volatile(&book, &mut out, before, snapshot.model())?;
    }
    out.entries().try_fold(MAX_PACKAGE_BYTES, |left, part| {
        left.checked_sub(part.size).ok_or(Error::Limit)
    })?;
    *parts = out;
    Ok(())
}

#[cfg(test)]
mod tests;
