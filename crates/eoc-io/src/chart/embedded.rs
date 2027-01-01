use std::sync::Arc;

use eoc_model::{DiagnosticKind, Document, Location, Model, Object, ObjectId, Snapshot, Theme};

use super::{Notes, ooxml, write_ooxml};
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

/// A chart part on its way into the package of its workbook.
pub(crate) struct Embedding<'a> {
    pub chart: &'a str,
    pub relation: &'a str,
    pub notes: &'a Notes,
    /// The document around the chart, for a chart that is edited on its own.
    pub host: Option<Host<'a>>,
}

#[derive(Clone, Copy)]
pub(crate) struct Host<'a> {
    /// The name of the chart part.
    pub part: &'a str,
    pub theme: Option<&'a Theme>,
}

/// The chart of an embedded workbook and the part it was read from.
pub(crate) struct EmbeddedChart {
    pub id: ObjectId,
    xml: Box<str>,
}

pub(crate) fn bind(
    book: &Opc<'_>,
    model: &mut Model,
    from: &Embedding<'_>,
) -> Result<EmbeddedChart> {
    let source = names(book)?;
    let item = ooxml::read_bound(
        from.chart,
        &bindings(model.order(), &source)?,
        Some((book.class, from.relation)),
        from.notes,
    )?;
    let id = model.insert(Object::Chart(item))?;
    model.protect_chart_formulas(id)?;
    if let Some(host) = from.host {
        if let Some(theme) = host.theme {
            model.set_theme(theme.clone())?;
        }
        let part: Arc<str> = host.part.into();
        for bytes in from.notes.visible() {
            let place = Location::Source {
                part: part.clone(),
                bytes,
                object: Some(id),
            };
            model.report(DiagnosticKind::UnknownLayoutOption, place)?;
        }
    }
    Ok(EmbeddedChart {
        id,
        xml: from.chart.into(),
    })
}

pub fn read_embedded(
    chart: &str,
    workbook: &[u8],
    relation: &str,
) -> Result<(Package, Document, ObjectId)> {
    open_embedded(
        workbook,
        Embedding {
            chart,
            relation,
            notes: &Notes::default(),
            host: None,
        },
    )
}

/// Like `read_embedded`, and the notes say what the model does not hold.
pub(crate) fn open_embedded(
    workbook: &[u8],
    from: Embedding<'_>,
) -> Result<(Package, Document, ObjectId)> {
    if workbook.len() > MAX_EXPANDED_BYTES || from.chart.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    let parts = encryption::unprotected(workbook.into())?;
    let (package, document) = Package::decode(parts, None, Some(from)).inspect_err(|code| {
        eprintln!(
            "stage=embedded_chart_read bytes={} code={code:?}",
            workbook.len()
        )
    })?;
    let id = package
        .embedded_chart
        .as_ref()
        .ok_or(Error::InvalidPackage)?
        .id;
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
    let original = match &workbook.embedded_chart {
        Some(source) if source.id == id => before
            .order()
            .strip_suffix(&[id])
            .ok_or(Error::InvalidPackage)?,
        Some(_) => return Err(Error::Unrepresentable),
        None => before.order(),
    };
    if original != tables || after.object_style(id)?.is_some() {
        return Err(Error::Unrepresentable);
    }
    let book = Opc::open(&workbook.parts)?;
    let names = names(&book)?;
    let sheets = bindings(tables, &names)?;
    let xml = if let Some(source) = &workbook.embedded_chart {
        let Object::Chart(old) = before.object(id)? else {
            return Err(Error::InvalidPackage);
        };
        let target = ooxml::Target {
            before: &sheets,
            sheets: &sheets,
            class,
            relation: Some(relation),
        };
        let data = snapshot.chart_data(id)?;
        // Unconfirmed formulas leave the old formats unknown, and the new ones are written.
        let known = workbook.base.chart_data(id).ok();
        let known = known.as_ref().map(|data| data.series.as_slice());
        ooxml::patch(&source.xml, (old, known), (chart, &data.series), &target)?
    } else {
        write_ooxml(snapshot, id, &sheets, class, Some(relation))?
    };
    let mut out = workbook.parts.clone();
    sheet::write_sheets(&book, before, after, &mut out, original, tables)?;
    sheet::chart::numbers(&book, &mut out, tables, before, after, chart)?;
    book.sync_alternates(&mut out)?;
    sheet::cache::write(&mut out, before, snapshot, tables)?;
    sheet::drawings::charts(&workbook.parts, &workbook.base, snapshot, &mut out)?;
    workbook.write_links(snapshot, &mut out)?;
    Ok((xml, out.encode()?))
}
