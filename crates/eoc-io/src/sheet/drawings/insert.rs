//! Pictures that were added above a worksheet. Every drawing of the source keeps its own markup.
use eoc_model::{Drawing, DrawingStyle};

use super::*;
use crate::opc::attach_part;
use crate::xml::blocks::{Blocks, List};
use crate::xml::{Edits, escape};
use crate::{MAX_EXPANDED_BYTES, Parts};

const TYPE: &str = "application/vnd.openxmlformats-officedocument.drawing+xml";
/// The elements of a worksheet that come before its drawing.
const BEFORE: [&str; 25] = [
    "sheetPr",
    "dimension",
    "sheetViews",
    "sheetFormatPr",
    "cols",
    "sheetData",
    "sheetCalcPr",
    "sheetProtection",
    "protectedRanges",
    "scenarios",
    "autoFilter",
    "sortState",
    "dataConsolidate",
    "customSheetViews",
    "mergeCells",
    "phoneticPr",
    "conditionalFormatting",
    "dataValidations",
    "hyperlinks",
    "printOptions",
    "pageMargins",
    "pageSetup",
    "headerFooter",
    "rowBreaks",
    "colBreaks",
];
/// Later elements that newer versions allow before it.
const BETWEEN: [&str; 4] = [
    "customProperties",
    "cellWatches",
    "ignoredErrors",
    "smartTags",
];

fn picture(drawing: &SheetDrawing) -> Result<(CellPoint, [u64; 2], &Picture)> {
    let (DrawingAnchor::Cell { from, size }, SheetGraphic::Shapes { extent, items }) =
        (&drawing.anchor, &drawing.graphic)
    else {
        return Err(Error::Unrepresentable);
    };
    let [(content, style)] = &items[..] else {
        return Err(Error::Unrepresentable);
    };
    let Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu,
        height_emu,
        shape: Shape::Picture(picture),
    } = content
    else {
        return Err(Error::Unrepresentable);
    };
    let plain = *style == DrawingStyle::default()
        && [*width_emu, *height_emu] == *size
        && extent == size
        && drawing.visible
        && drawing.printed
        && drawing.follow == DrawingFollow::Resize;
    if !plain || size.contains(&0) {
        return Err(Error::Unrepresentable);
    }
    Ok((*from, *size, picture))
}

/// Gives a worksheet its drawing part and returns the name of the part.
pub(super) fn start(
    book: &Opc<'_>,
    path: &str,
    drawing: String,
    out: &mut Parts,
) -> Result<String> {
    let id = attach_part(
        book,
        out,
        path,
        "drawing",
        "xml",
        TYPE,
        drawing.into_bytes(),
    )?;
    let source = out.text(path)?;
    let blocks = Blocks::split(source, List::Rows)?;
    let frame = blocks.frame();
    let doc = xml::parse(&frame)?;
    let ns = book.class.sheet();
    let sheet = root(&doc, ns, "worksheet")?;
    let last = elements(sheet)
        .filter(|node| {
            let name = node.tag_name();
            name.namespace() == Some(ns)
                && (BEFORE.contains(&name.name()) || BETWEEN.contains(&name.name()))
        })
        .last()
        .ok_or(Error::InvalidXml)?;
    let end = last.range().end;
    let rel = book.class.rel();
    let mut edits = Edits::default();
    edits.replace(
        end..end,
        format!(r#"<drawing xmlns="{ns}" xmlns:r="{rel}" r:id="{id}"/>"#),
    );
    let updated = blocks.frame_edits(edits).apply(source)?;
    out.set(path, updated)?;
    Opc::open(out)?.related(path, &id, "drawing")
}

/// Adds pictures on top of the drawings that the worksheet at `path` already has.
pub(in crate::sheet) fn insert(path: &str, added: &[SheetDrawing], out: &mut Parts) -> Result<()> {
    let pictures: Vec<_> = added.iter().map(picture).collect::<Result<_>>()?;
    let find = |out: &Parts| -> Result<Option<String>> {
        let book = Opc::open(out)?;
        let frame = Blocks::split(book.xml(path)?, List::Rows)?.frame();
        let doc = xml::parse(&frame)?;
        part(&book, path, root(&doc, book.class.sheet(), "worksheet")?)
    };
    if find(out)?.is_none() {
        let base = out.clone();
        let book = Opc::open(&base)?;
        let empty = format!(r#"<xdr:wsDr xmlns:xdr="{}"/>"#, namespace(book.class));
        start(&book, path, empty, out)?;
    }
    let target = find(out)?.ok_or(Error::Unrepresentable)?;
    let base = out.clone();
    let book = Opc::open(&base)?;
    let source = book.xml(&target)?;
    let doc = xml::parse(source)?;
    let (x, a, rel) = (
        namespace(book.class),
        book.class.drawing(),
        book.class.rel(),
    );
    let canvas = root(&doc, x, "wsDr")?;
    let used = canvas
        .descendants()
        .filter(|node| node.has_tag_name((x, "cNvPr")))
        .filter_map(|node| node.attribute("id")?.trim().parse::<u32>().ok());
    let mut id = used.max().unwrap_or(1);
    let mut text = String::new();
    for (drawing, (from, size, picture)) in added.iter().zip(pictures) {
        crate::stream::checkpoint()?;
        id = id.checked_add(1).ok_or(Error::Limit)?;
        let link = crate::opc::picture::attach(&book, out, &target, &picture.data)?;
        let (name, alt) = (attribute(&drawing.name)?, attribute(&drawing.alt_text)?);
        let crop = crate::opc::picture::crop_xml(book.class, picture.crop);
        let [width, height] = size;
        let [left, top] = from.offset;
        let (row, column) = (from.row, from.column);
        text.push_str(&format!(
            concat!(
                r#"<xdr:oneCellAnchor xmlns:xdr="{x}" xmlns:a="{a}" xmlns:r="{rel}"><xdr:from>"#,
                "<xdr:col>{column}</xdr:col><xdr:colOff>{left}</xdr:colOff>",
                "<xdr:row>{row}</xdr:row><xdr:rowOff>{top}</xdr:rowOff></xdr:from>",
                r#"<xdr:ext cx="{width}" cy="{height}"/><xdr:pic><xdr:nvPicPr>"#,
                r#"<xdr:cNvPr id="{id}" name="{name}" descr="{alt}"/>"#,
                r#"<xdr:cNvPicPr><a:picLocks noChangeAspect="1"/></xdr:cNvPicPr></xdr:nvPicPr>"#,
                r#"<xdr:blipFill><a:blip r:embed="{link}"/>{crop}"#,
                "<a:stretch><a:fillRect/></a:stretch></xdr:blipFill>",
                r#"<xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{width}" cy="{height}"/>"#,
                r#"</a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr>"#,
                "</xdr:pic><xdr:clientData/></xdr:oneCellAnchor>",
            ),
            x = x,
            a = a,
            rel = rel,
            column = column,
            left = left,
            row = row,
            top = top,
            width = width,
            height = height,
            id = id,
            name = name,
            alt = alt,
            link = link,
            crop = crop,
        ));
    }
    let mut edits = Edits::default();
    edits.append(canvas, text)?;
    let updated = edits.apply(source)?;
    if updated.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    out.set(&target, updated)
}

fn attribute(text: &str) -> Result<String> {
    Ok(escape(text)?.replace('\n', "&#10;").replace('\t', "&#9;"))
}
