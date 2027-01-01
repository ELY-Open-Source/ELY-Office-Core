//! ODF 1.4 Part 3 §§9.1.7, 9.1.11, 16.9, 19.697–698 and 20.352–355.
mod pages;
mod tracks;

use super::*;
use crate::odf::{STYLE, text::FO};
use eoc_model::{ObjectId, PrintArea, PrintScale, SheetPrintSettings};

pub(super) use pages::Pages;

fn scale(value: PrintScale) -> PrintScale {
    match value {
        PrintScale::Pages(1) => PrintScale::Fit {
            width: 1,
            height: 1,
        },
        x => x,
    }
}

// ODF §9.2.4 also permits omitting the column or the row in an entire-axis address.
fn area(token: &str, id: ObjectId, name: &str) -> Result<PrintArea> {
    if let Ok(range) = crate::chart::parse_reference(token, &[(id, name)], true) {
        return Ok(PrintArea {
            rows: range.first_row..range.first_row + range.row_count,
            columns: range.first_column..range.first_column + range.column_count,
        });
    }
    let (sheet, body) = crate::chart::split_sheet(token, true)?;
    if sheet != name {
        return Err(Error::InvalidPackage);
    }
    let (first, last) = body.split_once(':').unwrap_or((body, body));
    let last = if let Some(local) = last.strip_prefix('.') {
        local
    } else if last.contains('.') {
        let (other, cell) = crate::chart::split_sheet(last, true)?;
        if other != name {
            return Err(Error::InvalidPackage);
        }
        cell
    } else {
        last
    };
    let first = first.strip_prefix('$').unwrap_or(first);
    let last = last.strip_prefix('$').unwrap_or(last);
    if first.is_empty() || last.is_empty() {
        return Err(Error::InvalidPackage);
    }
    let full = if [first, last]
        .iter()
        .all(|s| s.len() <= 3 && s.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        format!(
            "{}1:{}{ROWS}",
            first.to_ascii_uppercase(),
            last.to_ascii_uppercase()
        )
    } else if [first, last]
        .iter()
        .all(|s| s.len() <= 7 && s.bytes().all(|b| b.is_ascii_digit()))
    {
        format!("A{first}:XFD{last}")
    } else {
        return Err(Error::InvalidPackage);
    };
    let (rows, columns) = crate::sheet::area(&full)?;
    Ok(PrintArea { rows, columns })
}

fn areas(node: Node<'_, '_>, id: ObjectId, remaining: &mut usize) -> Result<Vec<PrintArea>> {
    let Some(raw) = node
        .attribute((TABLE, "print-ranges"))
        .filter(|s| !s.trim().is_empty())
    else {
        return Ok(Vec::new());
    };
    let name = node
        .attribute((TABLE, "name"))
        .ok_or(Error::InvalidPackage)?;
    let mut result = Vec::new();
    let mut quoted = false;
    let mut start = 0;
    for (at, ch) in raw.char_indices().chain(std::iter::once((raw.len(), ' '))) {
        if ch == '\'' {
            quoted = !quoted;
        }
        if quoted || !ch.is_ascii_whitespace() {
            continue;
        }
        if start != at {
            *remaining = remaining
                .checked_sub(size_of::<PrintArea>())
                .ok_or(Error::Limit)?;
            result.push(area(&raw[start..at], id, name).map_err(|_| Error::InvalidPackage)?);
        }
        start = at + 1;
    }
    if quoted {
        return Err(Error::InvalidPackage);
    }
    Ok(result)
}

pub(in crate::odf::sheet) fn addresses(
    id: ObjectId,
    name: &str,
    areas: &[PrintArea],
) -> Result<String> {
    let mut out = String::new();
    for area in areas {
        if !out.is_empty() {
            append(&mut out, " ")?;
        }
        let region = crate::sheet::region(id, area.rows.clone(), area.columns.clone());
        append(
            &mut out,
            &crate::chart::reference(region, &[(id, name)], true)?,
        )?;
    }
    Ok(out)
}

pub(super) fn read(
    reader: &Reader<'_, '_>,
    node: Node<'_, '_>,
    id: ObjectId,
    remaining: &mut usize,
) -> Result<(SheetPrintSettings, bool)> {
    let mut value = SheetPrintSettings {
        print: match node.attribute((TABLE, "print")).map(str::trim) {
            None | Some("1" | "true") => true,
            Some("0" | "false") => false,
            _ => return Err(Error::InvalidXml),
        },
        areas: areas(node, id, remaining)?,
        ..SheetPrintSettings::default()
    };
    let master = reader.pages.resolve(node, &reader.catalog)?;
    let mut unknown = pages::read(master, node.document().root_element(), &mut value)?;
    (value.repeat_rows, value.row_breaks) =
        tracks::read(node, ROW_AXIS, &reader.catalog, remaining, &mut unknown)?;
    (value.repeat_columns, value.column_breaks) =
        tracks::read(node, COLUMN_AXIS, &reader.catalog, remaining, &mut unknown)?;
    Ok((value, unknown))
}

fn table(model: &Model, id: ObjectId) -> Result<&Table> {
    let Object::Table(value) = model.object(id)? else {
        return Err(Error::Unrepresentable);
    };
    Ok(value)
}

fn source<'a>(
    before: Option<&'a Model>,
    new: &Model,
    id: ObjectId,
) -> Result<Option<&'a SheetPrintSettings>> {
    let Some(model) = before else {
        return Ok(None);
    };
    match model.object(new.copy_source(id).unwrap_or(id)) {
        Ok(Object::Table(old)) => Ok(Some(old.print_settings())),
        Err(eoc_model::ModelError::MissingObject(_)) => Ok(None),
        _ => Err(Error::Unrepresentable),
    }
}

pub(super) fn save(
    before: Option<&Model>,
    model: &Model,
    out: &mut Parts,
    changed: &mut BTreeSet<ObjectId>,
) -> Result<()> {
    let empty = SheetPrintSettings::default();
    let mut update = BTreeSet::new();
    for &id in model.order() {
        let old = source(before, model, id)?;
        let target = table(model, id)?.print_settings();
        // A header cannot start below the edge of the cells here. A lower edge moves it along.
        for (footer, edge) in [(false, 0), (true, 2)] {
            let distance = target.banners.margins[usize::from(footer)];
            if target.banners.prints(footer)
                && distance > target.margins[edge]
                && old.is_none_or(|s| s.banners.margins[usize::from(footer)] != distance)
            {
                return Err(Error::Unrepresentable);
            }
        }
        // An unbound new table can inherit a non-default master page from styles.xml.
        if before.is_some() && old.is_none() || !old.unwrap_or(&empty).equivalent(target) {
            update.insert(id);
        }
    }
    if update.is_empty() {
        return Ok(());
    }
    let raw = out.text(CONTENT)?;
    let tree = parse(raw)?;
    let root = tree.root_element();
    let version = root
        .attribute((OFFICE, "version"))
        .ok_or(Error::InvalidPackage)?;
    let styles_xml = out
        .contains(STYLES)
        .then(|| crate::odf::styles(out, version))
        .transpose()?;
    let reader = Reader::new(root, styles_xml.as_ref().map(|doc| doc.root_element()), out)?;
    let mut styles = styles::Writer::new(&reader.catalog);
    let mut pages = pages::Writer::default();
    let mut edits = Edits::default();
    let mut remaining = MAX_EXPANDED_BYTES;
    for (node, &id) in units(body(root, DocumentApp::Table)?, DocumentApp::Table).zip(model.order())
    {
        if !update.contains(&id) {
            continue;
        }
        let (current, unknown) = read(&reader, node, id, &mut remaining)?;
        if unknown {
            return Err(Error::Unrepresentable);
        }
        let target = table(model, id)?.print_settings();
        if current.equivalent(target) {
            continue;
        }
        if super::super::protection(node)? == SheetProtection::Source {
            return Err(Error::Unrepresentable);
        }
        if current.print != target.print {
            styles::attr(
                node,
                TABLE,
                "print",
                Some(if target.print { "true" } else { "false" }),
                &mut edits,
            )?;
        }
        if current.areas != target.areas {
            let name = node
                .attribute((TABLE, "name"))
                .ok_or(Error::Unrepresentable)?;
            let written = addresses(id, name, &target.areas)?;
            styles::attr(
                node,
                TABLE,
                "print-ranges",
                (!written.is_empty()).then_some(written.as_str()),
                &mut edits,
            )?;
        }
        if !pages::same(&current, target) {
            let master = if source(before, model, id)?.is_some() {
                reader.pages.resolve(node, &reader.catalog)?
            } else {
                pages::Source::default()
            };
            let name = pages.add(&reader.pages, master, &current, target, version)?;
            let binding = styles.print_master(node.attribute((TABLE, "style-name")), name)?;
            styles::attr(node, TABLE, "style-name", Some(&binding), &mut edits)?;
        }
        let mut writer = tracks::Writer {
            styles: &mut styles,
            catalog: &reader.catalog,
            edits: &mut edits,
            remaining: &mut remaining,
        };
        writer.patch(node, COLUMN_AXIS, &current, target)?;
        writer.patch(node, ROW_AXIS, &current, target)?;
        changed.insert(id);
    }
    styles.save(root, &mut edits)?;
    let content = crate::odf::preserve_extension(root, edits.apply(raw)?)?;
    let external = pages.finish(styles_xml.as_ref().map(|doc| doc.root_element()), version)?;
    if content != raw {
        out.set(CONTENT, content)?;
    }
    if let Some(xml) = external {
        crate::odf::add_styles(out, xml)?;
    }
    Ok(())
}
