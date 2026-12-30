use eoc_model::{Document, Model, Object, ObjectId, Snapshot};

use super::{ooxml, write_ooxml};
use crate::{
    Error, FileFormat, Input, MAX_EXPANDED_BYTES, Package, Result, encryption, opc::Opc, sheet,
};

fn names(book: &Opc<'_>) -> Result<Vec<String>> {
    let (workbook, _) = sheet::worksheets(book)?;
    let sheets = sheet::child(workbook.root_element(), "sheets")?.ok_or(Error::InvalidXml)?;
    sheet::children(sheets, "sheet")
        .map(|node| sheet::decode_name(node.attribute("name").ok_or(Error::InvalidXml)?))
        .collect()
}

fn bindings<'a>(tables: &[ObjectId], names: &'a [String]) -> Result<Vec<(ObjectId, &'a str)>> {
    if names.len() != tables.len() {
        return Err(Error::Unrepresentable);
    }
    Ok(tables
        .iter()
        .copied()
        .zip(names.iter().map(String::as_str))
        .collect())
}

pub(crate) fn bind(
    book: &Opc<'_>,
    model: &mut Model,
    chart: &str,
    relation: &str,
) -> Result<ObjectId> {
    let source = names(book)?;
    let item = ooxml::read_bound(
        chart,
        &bindings(model.order(), &source)?,
        Some((book.class, relation)),
    )?;
    let id = model.insert(Object::Chart(item))?;
    model.protect_chart_formulas(id)?;
    Ok(id)
}

pub fn read_embedded(
    chart: &str,
    workbook: &[u8],
    relation: &str,
) -> Result<(Package, Document, ObjectId)> {
    if workbook.len() > MAX_EXPANDED_BYTES || chart.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    let parts = encryption::unprotected(workbook.into())?;
    let (package, document) =
        Package::decode(parts, None, Some((chart, relation))).inspect_err(|code| {
            eprintln!(
                "stage=embedded_chart_read bytes={} code={code:?}",
                workbook.len()
            )
        })?;
    let id = package.embedded_chart.ok_or(Error::InvalidPackage)?;
    Ok((package, document, id))
}

pub fn write_embedded(
    workbook: &Package,
    snapshot: &Snapshot,
    id: ObjectId,
    relation: &str,
) -> Result<(String, Vec<u8>)> {
    encode(workbook, snapshot, id, relation).inspect_err(|code| {
        eprintln!(
            "stage=embedded_chart_write revision={} chart={id:?} code={code:?}",
            snapshot.version().revision
        )
    })
}

fn encode(
    workbook: &Package,
    snapshot: &Snapshot,
    id: ObjectId,
    relation: &str,
) -> Result<(String, Vec<u8>)> {
    workbook.check_snapshot(snapshot)?;
    let Input::Document(FileFormat::Xlsx(class)) = workbook.input else {
        return Err(Error::Unrepresentable);
    };
    if workbook.encryption().is_some() {
        return Err(Error::ProtectionRequired);
    }
    let before = workbook.base.model();
    let after = snapshot.model();
    let Object::Chart(chart) = after.object(id)? else {
        return Err(Error::Unrepresentable);
    };
    let tables = after
        .order()
        .strip_suffix(&[id])
        .ok_or(Error::Unrepresentable)?;
    let original = match workbook.embedded_chart {
        Some(key) if key == id => before
            .order()
            .strip_suffix(&[key])
            .ok_or(Error::InvalidPackage)?,
        Some(_) => return Err(Error::Unrepresentable),
        None => before.order(),
    };
    if original != tables || after.object_style(id)?.is_some() {
        return Err(Error::Unrepresentable);
    }
    let book = Opc::open(&workbook.parts)?;
    let names = names(&book)?;
    let xml = write_ooxml(
        snapshot,
        id,
        &bindings(tables, &names)?,
        class,
        Some(relation),
    )?;
    let mut out = workbook.parts.clone();
    sheet::write_sheets(&book, before, after, &mut out, original, tables)?;
    sheet::chart::numbers(&book, &mut out, tables, before, after, chart)?;
    book.sync_alternates(&mut out)?;
    sheet::cache::write(&mut out, before, snapshot, tables)?;
    workbook.write_links(snapshot, &mut out)?;
    Ok((xml, out.encode()?))
}
