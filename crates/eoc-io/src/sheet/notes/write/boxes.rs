//! Strict workbooks have no VML. Excel finds a note there only by the number of its box in the drawing of the sheet.
use super::*;
use crate::sheet::drawings;

pub(super) const DRAWING: &str = "application/vnd.openxmlformats-officedocument.drawing+xml";
/// Parts of a worksheet that come after its drawing.
const LATER: [&str; 9] = [
    "legacyDrawing",
    "legacyDrawingHF",
    "drawingHF",
    "picture",
    "oleObjects",
    "controls",
    "webPublishItems",
    "tableParts",
    "extLst",
];

fn shape(class: Conformance, number: u32, corners: [CellPoint; 2], shown: bool) -> String {
    let (x, a) = (drawings::namespace(class), class.drawing());
    let [from, to] = corners.map(|corner| {
        let [across, down] = corner.offset;
        format!(
            "<xdr:col>{}</xdr:col><xdr:colOff>{across}</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>{down}</xdr:rowOff>",
            corner.column, corner.row
        )
    });
    let title = number - 1024;
    let hidden = if shown { "" } else { r#" hidden="1""# };
    format!(
        r#"<mc:AlternateContent xmlns:mc="{MC}"><mc:Choice xmlns:v="{}" Requires="v"/><mc:Fallback><xdr:twoCellAnchor xmlns:xdr="{x}" xmlns:a="{a}" editAs="absolute"><xdr:from>{from}</xdr:from><xdr:to>{to}</xdr:to><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="{number}" name="Comment {title}"{hidden}/><xdr:cNvSpPr txBox="1"/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="FFFFE1"/></a:solidFill></xdr:spPr><xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr/></a:p></xdr:txBody></xdr:sp><xdr:clientData/></xdr:twoCellAnchor></mc:Fallback></mc:AlternateContent>"#,
        vml::V
    )
}

fn link(source: &str, class: Conformance, id: &str) -> Result<String> {
    let doc = xml::parse(source)?;
    let sheet = root(&doc, class.sheet(), "worksheet")?;
    let (ns, rel) = (class.sheet(), class.rel());
    let tag = format!(r#"<drawing xmlns="{ns}" xmlns:r="{rel}" r:id="{id}"/>"#);
    let later = |n: &Node<'_, '_>| LATER.contains(&n.tag_name().name());
    let next = sheet.children().filter(Node::is_element).find(|n| {
        later(n) || n.has_tag_name((MC, "AlternateContent")) && n.descendants().any(|n| later(&n))
    });
    let mut edits = Edits::default();
    if let Some(next) = next {
        let at = next.range().start;
        edits.replace(at..at, tag);
    } else {
        edits.append(sheet, tag)?;
    }
    edits.apply(source)
}

/// Moves, removes and adds the boxes. Gives the numbers of notes that had none, by their new cells.
pub(super) fn write(
    book: &Opc<'_>,
    out: &mut Parts,
    path: &str,
    comments: &Legacy<'_, '_>,
    plan: &Plan<'_>,
) -> Result<BTreeMap<Cell, u32>> {
    let frame = Blocks::split(book.xml(path)?, List::Rows)?.frame();
    let doc = xml::parse(&frame)?;
    let part = drawings::part(book, path, root(&doc, book.class.sheet(), "worksheet")?)?;
    let x = drawings::namespace(book.class);
    let blank = format!(r#"<xdr:wsDr xmlns:xdr="{x}"/>"#);
    let source = match &part {
        Some(part) => book.xml(part)?,
        None => &blank,
    };
    let doc = xml::parse(source)?;
    let named: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name((x, "cNvPr")))
        .collect();
    let mut used: BTreeSet<u32> = named
        .iter()
        .filter_map(|n| n.attribute("id"))
        .chain(
            comments
                .entries
                .values()
                .filter_map(|n| n.attribute("shapeId")),
        )
        .filter_map(|id| id.parse().ok())
        .collect();
    let changed = plan.changes.values().filter_map(|change| change.next);
    let mut shown: BTreeSet<Cell> = changed
        .chain(plan.added.values().copied())
        .filter(|note| note.visible == Some(true))
        .map(|note| note.cell)
        .collect();
    let changed = plan.changes.values().filter_map(|change| change.next);
    let places: BTreeMap<Cell, NoteBox> = changed
        .chain(plan.added.values().copied())
        .filter_map(|note| Some((note.cell, note.place?)))
        .collect();
    let mut edits = Edits::default();
    let mut numbers = BTreeMap::new();
    let mut missing: BTreeSet<Cell> = plan.added.keys().copied().collect();
    for (&at, entry) in &comments.entries {
        let next = match plan.changes.get(&at) {
            Some(change) => change.next.map(|next| next.cell),
            None => {
                if entry.attribute((EXTRA, "visible")) == Some("1") {
                    shown.insert(at);
                }
                Some(at)
            }
        };
        let anchor = entry
            .attribute("shapeId")
            .and_then(|id| named.iter().find(|n| n.attribute("id") == Some(id)))
            .and_then(|n| n.ancestors().find(|n| n.has_tag_name((x, "twoCellAnchor"))));
        match (anchor, next) {
            (None, Some(cell)) => {
                missing.insert(cell);
            }
            (Some(anchor), Some(cell)) if cell != at => {
                legacy::move_anchor(anchor, at, cell, &mut edits)?;
            }
            (Some(anchor), None) => {
                let outer = anchor
                    .ancestors()
                    .skip(1)
                    .take_while(|n| n.tag_name().namespace() == Some(MC))
                    .last()
                    .unwrap_or(anchor);
                edits.replace(outer.range(), String::new());
            }
            _ => {}
        }
    }
    let mut added = String::new();
    for cell in missing {
        let number = (1025..=u32::MAX)
            .find(|number| used.insert(*number))
            .ok_or(Error::Limit)?;
        push(
            &mut added,
            &shape(
                book.class,
                number,
                corners(cell, places.get(&cell).copied()),
                shown.contains(&cell),
            ),
        )?;
        numbers.insert(cell, number);
    }
    if !added.is_empty() {
        edits.append(doc.root_element(), added)?;
    }
    let changed = edits.apply(source)?;
    if let Some(part) = part {
        let empty = xml::parse(&changed)?;
        let empty = !empty.root_element().children().any(|n| n.is_element());
        if empty && changed != source && !book.links.contains_key(&part) {
            detach(book, out, path, &part, DRAWING)?;
            let xml = out.text(path)?.to_owned();
            let xml = super::super::detach_drawing(xml, book.class.sheet(), "drawing")?;
            out.set(path, xml)?;
        } else if changed != source {
            out.set(&part, changed)?;
        }
    } else if !numbers.is_empty() {
        let id = opc::attach_part(
            book,
            out,
            path,
            "drawing",
            "xml",
            DRAWING,
            changed.into_bytes(),
        )?;
        let xml = crate::xml::blocks::in_frame(out.text(path)?.to_owned(), |xml| {
            link(&xml, book.class, &id)
        })?;
        out.set(path, xml)?;
    }
    Ok(numbers)
}
