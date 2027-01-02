//! The parts of new table slicers, with the markup that Excel 16.0.20625 writes.
use eoc_model::{DrawingAnchor, PivotCache, SheetGraphic};

use super::*;
use crate::opc::attach_part;
use crate::sheet::drawings::{edit_as, exchanged, namespace};
use crate::sheet::root;

const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const DRAWING: &str = "application/vnd.openxmlformats-officedocument.drawing+xml";
/// The extension lists of a worksheet and of the workbook that name table slicers.
const SHEET_LIST: &str = "{3A4CF648-6AED-40f4-86FF-DC5316D8AED3}";
const BOOK_LIST: &str = "{46BE6895-7355-4a93-B00E-2C351335B9C9}";
const TABLE_CACHE: &str = "{2F2917AC-EB37-4324-AD4E-5DD8C200BD13}";

fn on(key: &str, value: bool) -> String {
    if value {
        format!(r#" {key}="1""#)
    } else {
        format!(r#" {key}="0""#)
    }
}

fn slicer_part(slicers: &[&Slicer]) -> Result<String> {
    let mut xml = format!(r#"<slicers xmlns="{SLICER}">"#);
    for slicer in slicers {
        xml.push_str(&format!(
            r#"<slicer name="{}" cache="{}" caption="{}""#,
            escape(&slicer.name)?,
            escape(&slicer.cache)?,
            escape(&slicer.caption)?
        ));
        if slicer.first > 0 {
            xml.push_str(&format!(r#" startItem="{}""#, slicer.first));
        }
        if slicer.columns > 1 {
            xml.push_str(&format!(r#" columnCount="{}""#, slicer.columns));
        }
        if !slicer.header {
            xml.push_str(&on("showCaption", false));
        }
        if slicer.style != Slicer::STYLE {
            xml.push_str(&format!(r#" style="{}""#, escape(&slicer.style)?));
        }
        xml.push_str(&format!(r#" rowHeight="{}"/>"#, slicer.row_emu));
    }
    xml.push_str("</slicers>");
    Ok(xml)
}

/// The order of the items as attributes, which slicers of tables and of pivot tables share.
fn order(slicer: &Slicer) -> String {
    let mut settings = String::new();
    if slicer.descending {
        settings.push_str(r#" sortOrder="descending""#);
    }
    if !slicer.calendar {
        settings.push_str(&on("customListSort", false));
    }
    match slicer.marks {
        SlicerMarks::Last => {}
        SlicerMarks::Dimmed => settings.push_str(r#" crossFilter="showItemsWithNoData""#),
        SlicerMarks::None => settings.push_str(r#" crossFilter="none""#),
    }
    settings
}

fn cache_part(book: &Opc<'_>, slicer: &Slicer, column_name: &str) -> Result<String> {
    let SlicerSource::Table { table, column } = slicer.source else {
        return Err(Error::Unrepresentable);
    };
    let settings = format!(r#"tableId="{table}" column="{column}"{}"#, order(slicer));
    Ok(format!(
        r#"<slicerCacheDefinition xmlns="{SLICER}" xmlns:mc="{MC}" mc:Ignorable="x" xmlns:x="{}" name="{}" sourceName="{}"><extLst><x:ext uri="{TABLE_CACHE}" xmlns:x15="{TABLE}"><x15:tableSlicerCache {settings}/></x:ext></extLst></slicerCacheDefinition>"#,
        book.class.sheet(),
        escape(&slicer.cache)?,
        escape(&encode_name(column_name)?)?,
    ))
}

fn timeline_part(timelines: &[&Timeline], system: DateSystem) -> Result<String> {
    let mut xml = format!(r#"<timelines xmlns="{TABLE}">"#);
    for timeline in timelines {
        xml.push_str(&format!(
            r#"<timeline name="{}" cache="{}""#,
            escape(&timeline.name)?,
            escape(&timeline.cache)?
        ));
        let graphic = SheetGraphic::Timeline(Box::new((*timeline).clone()));
        for (key, value) in fields(&graphic, system)? {
            let plain = key == "style" && value.as_deref() == Some(Timeline::STYLE);
            if let Some(value) = value.filter(|_| !plain) {
                xml.push_str(&format!(r#" {key}="{}""#, escape(&value)?));
                if key == "level" {
                    xml.push_str(&format!(r#" selectionLevel="{value}""#));
                }
            }
        }
        xml.push_str("/>");
    }
    xml.push_str("</timelines>");
    Ok(xml)
}

/// What an object needs in the drawing: the namespace that a program has to know, and its own mark.
fn mark(graphic: &SheetGraphic) -> Option<[&'static str; 4]> {
    let pivot = "http://schemas.microsoft.com/office/drawing/2010/main";
    let table = "http://schemas.microsoft.com/office/drawing/2012/slicer";
    Some(match graphic {
        SheetGraphic::Slicer(slicer) => match slicer.source {
            SlicerSource::Table { .. } => ["sle15", table, GRAPHIC, "slicer"],
            SlicerSource::Pivots(_) => ["a14", pivot, GRAPHIC, "slicer"],
        },
        SheetGraphic::Timeline(_) => ["tsle", TIME_GRAPHIC, TIME_GRAPHIC, "timeslicer"],
        _ => return None,
    })
}

/// The frame of a slicer or timeline, and the box that older programs show in its place.
fn anchor(class: crate::Conformance, drawing: &SheetDrawing, id: u32) -> Result<String> {
    let [needs, known, graphic, kind] = mark(&drawing.graphic).ok_or(Error::Unrepresentable)?;
    let DrawingAnchor::Cells(corners) = &drawing.anchor else {
        return Err(Error::Unrepresentable);
    };
    let (x, a) = (namespace(class), class.drawing());
    let mut places = String::new();
    for (side, at) in ["from", "to"].into_iter().zip(corners) {
        places.push_str(&format!(
            "<xdr:{side}><xdr:col>{}</xdr:col><xdr:colOff>{}</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>{}</xdr:rowOff></xdr:{side}>",
            at.column, at.offset[0], at.row, at.offset[1]
        ));
    }
    let (name, _) = drawing.graphic.cached().ok_or(Error::Unrepresentable)?;
    let name = escape(name)?;
    let follow = edit_as(drawing.follow);
    let text = match drawing.alt_text.as_str() {
        "" => String::new(),
        text => format!(r#" descr="{}""#, escape(text)?),
    };
    let printed = if drawing.printed {
        ""
    } else {
        r#" fPrintsWithSheet="0""#
    };
    Ok(format!(
        r#"<xdr:twoCellAnchor xmlns:xdr="{x}" xmlns:a="{a}" editAs="{follow}">{places}<mc:AlternateContent xmlns:mc="{MC}"><mc:Choice xmlns:{needs}="{known}" Requires="{needs}"><xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="{id}" name="{name}"{text}/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic><a:graphicData uri="{graphic}"><own:{kind} xmlns:own="{graphic}" name="{name}"/></a:graphicData></a:graphic></xdr:graphicFrame></mc:Choice><mc:Fallback><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="0" name=""/><xdr:cNvSpPr><a:spLocks noTextEdit="1"/></xdr:cNvSpPr></xdr:nvSpPr><xdr:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="2439441"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:prstClr val="white"/></a:solidFill><a:ln w="1"><a:solidFill><a:prstClr val="green"/></a:solidFill></a:ln></xdr:spPr></xdr:sp></mc:Fallback></mc:AlternateContent><xdr:clientData{printed}/></xdr:twoCellAnchor>"#
    ))
}

/// Puts an entry into an extension list of a worksheet or of the workbook.
pub(super) fn listed(source: &str, ns: &str, uri: &str, list: &str, entry: &str) -> Result<String> {
    let doc = xml::parse(source)?;
    let root = doc.root_element();
    let inner = |parent: Node<'_, '_>, test: &dyn Fn(&Node<'_, '_>) -> bool| {
        let mut all = parent.children().filter(Node::is_element);
        all.find(|node| test(node)).map(|node| node.id())
    };
    let node = |id| doc.get_node(id).ok_or(Error::InvalidXml);
    let whole = format!(
        r#"<ext xmlns="{ns}" uri="{uri}" xmlns:x15="{TABLE}">{}</ext>"#,
        {
            let (open, close) = list.split_once('|').ok_or(Error::InvalidXml)?;
            format!("{open}{entry}{close}")
        }
    );
    let mut edits = Edits::default();
    match inner(root, &|n| n.has_tag_name((ns, "extLst"))) {
        // The schema puts the extensions last.
        None => edits.append(root, format!(r#"<extLst xmlns="{ns}">{whole}</extLst>"#))?,
        Some(extensions) => {
            let extensions = node(extensions)?;
            match inner(extensions, &|n| n.attribute("uri") == Some(uri)) {
                None => edits.append(extensions, whole)?,
                Some(found) => {
                    let list = inner(node(found)?, &|_| true).ok_or(Error::InvalidXml)?;
                    edits.append(node(list)?, entry.to_owned())?;
                }
            }
        }
    }
    edits.apply(source)
}

/// The drawing part of a worksheet, which gets one if it has none. Returns it with the new text.
fn drawing_part(
    book: &Opc<'_>,
    path: &str,
    text: String,
    out: &mut Parts,
) -> Result<(String, String)> {
    let (ns, rel) = (book.class.sheet(), book.class.rel());
    let doc = xml::parse(&text)?;
    let sheet = root(&doc, ns, "worksheet")?;
    if let Some(node) = child(sheet, "drawing")? {
        let id = node.attribute((rel, "id")).ok_or(Error::InvalidXml)?;
        return Ok((book.related(path, id, "drawing")?, text));
    }
    let (x, a) = (namespace(book.class), book.class.drawing());
    let empty = format!(r#"<xdr:wsDr xmlns:xdr="{x}" xmlns:a="{a}"></xdr:wsDr>"#);
    let id = attach_part(
        book,
        out,
        path,
        "drawing",
        "xml",
        DRAWING,
        empty.into_bytes(),
    )?;
    let tag = format!(r#"<drawing xmlns="{ns}" xmlns:r="{rel}" r:id="{id}"/>"#);
    let later = [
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
    let next = sheet.children().find(|n| {
        later.iter().any(|name| n.has_tag_name((ns, *name)))
            || n.has_tag_name((MC, "AlternateContent"))
    });
    let mut edits = Edits::default();
    match next {
        Some(node) => edits.replace(node.range().start..node.range().start, tag),
        None => edits.append(sheet, tag)?,
    }
    let text = edits.apply(&text)?;
    let part = Opc::open(out)?.related(path, &id, "drawing")?;
    Ok((part, text))
}

/// The lists of a worksheet that name its parts with slicers of pivot tables and with timelines.
const PIVOT_LIST: &str = "{A8765BA9-456A-4dab-B4F3-ACF838C121DE}";
const TIME_LIST: &str = "{7E03D99C-DC04-49d9-9315-930204A7B6E9}";
/// The same lists of the workbook for the caches.
const PIVOT_CACHES: &str = "{BBE1A952-AA13-448e-AADC-164F8A28A991}";
const TIME_CACHES: &str = "{D0CA8CA8-9F24-4464-BF8E-62219DCF47F9}";

/// Adds new slicers and timelines to the parts of a worksheet. Returns its new text.
pub(in crate::sheet) fn attach(
    book: &Opc<'_>,
    path: &str,
    text: String,
    [old, new]: [&[SheetDrawing]; 2],
    after: &Model,
    out: &mut Parts,
) -> Result<String> {
    let [_, added] = exchanged(old, new)?;
    if added.is_empty() {
        return Ok(text);
    }
    let (ns, rel) = (book.class.sheet(), book.class.rel());
    let (drawing, mut text) = drawing_part(book, path, text, out)?;
    let source = out.text(&drawing)?.to_owned();
    let doc = xml::parse(&source)?;
    let numbers = doc.descendants().filter(|n| n.tag_name().name() == "cNvPr");
    let mut last = numbers
        .filter_map(|n| n.attribute("id")?.parse::<u32>().ok())
        .max()
        .unwrap_or(1);
    let mut anchors = String::new();
    for drawing in &added {
        last = last.checked_add(1).ok_or(Error::Limit)?;
        anchors.push_str(&anchor(book.class, drawing, last)?);
    }
    let mut edits = Edits::default();
    edits.append(doc.root_element(), anchors)?;
    out.set(&drawing, edits.apply(&source)?)?;

    let (mut tables, mut pivots, mut timelines) = (Vec::new(), Vec::new(), Vec::new());
    for drawing in added {
        match &drawing.graphic {
            SheetGraphic::Slicer(slicer) => match slicer.source {
                SlicerSource::Table { .. } => tables.push(&**slicer),
                SlicerSource::Pivots(_) => pivots.push(&**slicer),
            },
            SheetGraphic::Timeline(timeline) => timelines.push(&**timeline),
            _ => {}
        }
    }
    let [[kind, _, content, _], [time_kind, _, time_content, _]] = KINDS;
    for (slicers, uri) in [(&tables, SHEET_LIST), (&pivots, PIVOT_LIST)] {
        if slicers.is_empty() {
            continue;
        }
        let part = slicer_part(slicers)?.into_bytes();
        let id = attach_part(book, out, path, kind, "xml", content, part)?;
        let list = format!(r#"<x14:slicerList xmlns:x14="{SLICER}">|</x14:slicerList>"#);
        let entry = format!(r#"<x14:slicer xmlns:x14="{SLICER}" xmlns:r="{rel}" r:id="{id}"/>"#);
        text = listed(&text, ns, uri, &list, &entry)?;
    }
    if !timelines.is_empty() {
        let system = after.calculation_settings().date_system;
        let part = timeline_part(&timelines, system)?.into_bytes();
        let id = attach_part(book, out, path, time_kind, "xml", time_content, part)?;
        let list = format!(r#"<x15:timelineRefs xmlns:x15="{TABLE}">|</x15:timelineRefs>"#);
        let entry =
            format!(r#"<x15:timelineRef xmlns:x15="{TABLE}" xmlns:r="{rel}" r:id="{id}"/>"#);
        text = listed(&text, ns, TIME_LIST, &list, &entry)?;
    }
    Ok(text)
}

fn table_cache(book: &Opc<'_>, after: &Model, slicer: &Slicer, out: &mut Parts) -> Result<()> {
    let SlicerSource::Table { table, column } = slicer.source else {
        return Err(Error::Unrepresentable);
    };
    let (ns, rel) = (book.class.sheet(), book.class.rel());
    let [[_, kind, _, content], _] = KINDS;
    let name = column_name(after, table, column).ok_or(Error::Unrepresentable)?;
    let part = cache_part(book, slicer, name)?.into_bytes();
    let id = attach_part(book, out, book.main, kind, "xml", content, part)?;
    let list = format!(
        r#"<x15:slicerCaches xmlns:x15="{TABLE}" xmlns:x14="{SLICER}">|</x15:slicerCaches>"#
    );
    let entry = format!(r#"<x14:slicerCache xmlns:x14="{SLICER}" xmlns:r="{rel}" r:id="{id}"/>"#);
    let workbook = listed(out.text(book.main)?, ns, BOOK_LIST, &list, &entry)?;
    out.set(book.main, workbook)
}

/// The names of the caches of one kind.
fn stored(out: &Parts, kind: &str) -> Result<BTreeSet<String>> {
    let staged = Opc::open(out)?;
    let mut names = BTreeSet::new();
    for part in targets(&staged, staged.main, kind)? {
        let doc = xml::parse(staged.xml(&part)?)?;
        names.extend(doc.root_element().attribute("name").map(str::to_owned));
    }
    Ok(names)
}

/// The number by which slicers and timelines name the cache of a pivot table. A cache without one gets it.
fn cache_number(
    book: &Opc<'_>,
    after: &Model,
    (sheet, name): &(ObjectId, String),
    out: &mut Parts,
) -> Result<(u32, u32)> {
    let title = &after.sheet(*sheet).ok_or(Error::Unrepresentable)?.name;
    let (tab, definition) = {
        let staged = Opc::open(out)?;
        let (doc, paths) = crate::sheet::worksheets(&staged)?;
        let list = child(doc.root_element(), "sheets")?.ok_or(Error::InvalidXml)?;
        let mut tabs = crate::sheet::children(list, "sheet").zip(paths);
        let (tab, path) = tabs
            .find(|(tab, _)| {
                let name = tab.attribute("name").map(decode_name);
                matches!(name, Some(Ok(name)) if name == *title)
            })
            .ok_or(Error::Unrepresentable)?;
        let tab = number(tab.attribute("sheetId").ok_or(Error::InvalidXml)?)?;
        let mut definition = None;
        for part in targets(&staged, &path, "pivotTable")? {
            let doc = xml::parse(staged.xml(&part)?)?;
            let own = doc.root_element().attribute("name").map(decode_name);
            if own.transpose()?.as_deref() == Some(name) {
                definition = targets(&staged, &part, "pivotCacheDefinition")?.pop();
            }
        }
        (tab, definition.ok_or(Error::Unrepresentable)?)
    };
    Ok((tab, definition_number(book, &definition, out)?))
}

/// The number in the definition of a pivot cache. One without gets a free one.
fn definition_number(book: &Opc<'_>, definition: &str, out: &mut Parts) -> Result<u32> {
    let source = out.text(definition)?.to_owned();
    let doc = xml::parse(&source)?;
    let known = doc
        .descendants()
        .find(|n| n.has_tag_name((SLICER, "pivotCacheDefinition")))
        .and_then(|n| n.attribute("pivotCacheId"));
    if let Some(known) = known {
        return number(known);
    }
    let mut used = BTreeSet::new();
    {
        let staged = Opc::open(out)?;
        for part in targets(&staged, staged.main, "pivotCacheDefinition")? {
            let doc = xml::parse(staged.xml(&part)?)?;
            let ids = doc
                .descendants()
                .filter_map(|n| n.attribute("pivotCacheId"));
            used.extend(ids.filter_map(|id| id.parse::<u32>().ok()));
        }
    }
    let free = (1..).find(|id| !used.contains(id)).ok_or(Error::Limit)?;
    let list = "|";
    let entry =
        format!(r#"<x14:pivotCacheDefinition xmlns:x14="{SLICER}" pivotCacheId="{free}"/>"#);
    let uri = "{725AE2AE-9491-48be-B2B4-4EB974FC3084}";
    let updated = listed(&source, book.class.sheet(), uri, list, &entry)?;
    out.set(definition, updated)?;
    Ok(free)
}

/// The pivot tables of a source for the cache of its objects, and the number of their records.
pub(super) fn pivot_list(
    book: &Opc<'_>,
    after: &Model,
    ns: &str,
    fields: &PivotSource,
    out: &mut Parts,
) -> Result<(String, u32)> {
    let mut tables = String::new();
    let mut number = None;
    for pivot in &fields.pivots {
        let (tab, own) = cache_number(book, after, pivot, out)?;
        // One cache controls only pivot tables that share their records.
        if number.is_some_and(|number| number != own) {
            return Err(Error::Unrepresentable);
        }
        number = Some(own);
        let name = escape(&encode_name(&pivot.1)?)?;
        tables.push_str(&format!(
            r#"<pivotTable xmlns="{ns}" tabId="{tab}" name="{name}"/>"#
        ));
    }
    Ok((tables, number.ok_or(Error::Unrepresentable)?))
}

/// The cache part with the records of a report that is gone from the workbook. Another report may still
/// use them. `known` has those that this save has written.
fn records(
    book: &Opc<'_>,
    after: &Model,
    rest: &PivotRest,
    known: &mut Vec<(Arc<PivotCache>, String)>,
    out: &mut Parts,
) -> Result<String> {
    let report = rest.report.as_deref().ok_or(Error::Unrepresentable)?;
    let same = |cache: &Arc<PivotCache>| Arc::ptr_eq(cache, &report.cache);
    if let Some((_, part)) = known.iter().find(|(cache, _)| same(cache)) {
        return Ok(part.clone());
    }
    let mut living = after.order().iter().filter_map(|id| {
        let Ok(Object::Table(sheet)) = after.object(*id) else {
            return None;
        };
        let found = sheet.pivots().iter().find(|pivot| same(&pivot.cache))?;
        Some((&after.sheet(*id)?.name, found.layout.anchor))
    });
    let part = match living.next() {
        Some((title, anchor)) => {
            let staged = Opc::open(out)?;
            let (doc, paths) = crate::sheet::worksheets(&staged)?;
            let list = child(doc.root_element(), "sheets")?.ok_or(Error::InvalidXml)?;
            let mut tabs = crate::sheet::children(list, "sheet").zip(paths);
            let named = |tab: Node<'_, '_>| {
                let name = tab.attribute("name").map(decode_name);
                matches!(name, Some(Ok(name)) if name == *title)
            };
            let (_, path) = tabs
                .find(|(tab, _)| named(*tab))
                .ok_or(Error::Unrepresentable)?;
            let found = crate::sheet::pivot::definition_at(&staged, &path, anchor)?;
            found.ok_or(Error::Unrepresentable)?
        }
        None => crate::sheet::pivot::detached(book, after, report, out)?,
    };
    known.push((Arc::clone(&report.cache), part.clone()));
    Ok(part)
}

/// Adds the caches of new slicers and timelines. The parts of the pivot tables are written by then.
pub(super) fn add_caches(
    book: &Opc<'_>,
    [before, after]: [&Model; 2],
    out: &mut Parts,
) -> Result<()> {
    let alone = spared(book, before, after)?;
    let mut written = Vec::new();
    let (ns, rel) = (book.class.sheet(), book.class.rel());
    let system = after.calculation_settings().date_system;
    let sheets = after
        .order()
        .iter()
        .filter(|id| after.sheet(**id).is_some());
    let drawings = sheets.filter_map(|id| match after.object(*id) {
        Ok(Object::Table(sheet)) => Some(sheet.drawings()),
        _ => None,
    });
    for drawing in drawings.flatten() {
        let (fields, [_, kind, _, content]) = match &drawing.graphic {
            SheetGraphic::Slicer(slicer) => match &slicer.source {
                SlicerSource::Pivots(fields) => (fields, KINDS[0]),
                SlicerSource::Table { .. } => {
                    if !stored(out, KINDS[0][1])?.contains(&slicer.cache) {
                        table_cache(book, after, slicer, out)?;
                    }
                    continue;
                }
            },
            SheetGraphic::Timeline(timeline) => (&timeline.source, KINDS[1]),
            _ => continue,
        };
        let (_, cache) = drawing.graphic.cached().ok_or(Error::Unrepresentable)?;
        if stored(out, kind)?.contains(cache) {
            continue;
        }
        let own = match &drawing.graphic {
            SheetGraphic::Slicer(_) => SLICER,
            _ => TABLE,
        };
        let (tables, number) = if let Some(rest) = &fields.rest {
            let definition = match alone.get(cache) {
                Some(definition) => definition.clone(),
                None => records(book, after, rest, &mut written, out)?,
            };
            (String::new(), definition_number(book, &definition, out)?)
        } else {
            let (list, number) = pivot_list(book, after, own, fields, out)?;
            (format!("<pivotTables>{list}</pivotTables>"), number)
        };
        let (own, field) = (escape(cache)?, escape(&encode_name(&fields.field)?)?);
        let (part, uri, list, entry) = match &drawing.graphic {
            SheetGraphic::Slicer(slicer) => {
                let settings = order(slicer);
                let empty = format!(
                    r#"<slicerCacheDefinition xmlns="{SLICER}" name="{own}" sourceName="{field}">{tables}<data><tabular pivotCacheId="{number}"{settings}><items count="0"></items></tabular></data></slicerCacheDefinition>"#
                );
                let doc = xml::parse(&empty)?;
                let part = items(book, after, (&empty, true), doc.root_element(), fields, out)?;
                (
                    part,
                    PIVOT_CACHES,
                    ["x14:slicerCaches", "x14:slicerCache"],
                    SLICER,
                )
            }
            _ => {
                let days = eoc_table::slicers::pivot_days(after, fields)
                    .map_err(|_| Error::Unrepresentable)?;
                let (selection, filter) = match days {
                    Some([first, last]) => (
                        format!(
                            r#"<selection startDate="{}" endDate="{}"/>"#,
                            moment(first, system)?,
                            moment(last, system)?
                        ),
                        "dateBetween",
                    ),
                    None => (String::new(), "unknown"),
                };
                let [first, last] = eoc_table::timelines::bounds(after, fields)
                    .map_err(|_| Error::Unrepresentable)?;
                let (first, last) = (moment(first, system)?, moment(last, system)?);
                let part = format!(
                    r#"<timelineCacheDefinition xmlns="{TABLE}" name="{own}" sourceName="{field}">{tables}<state minimalRefreshVersion="6" lastRefreshVersion="6" pivotCacheId="{number}" filterType="{filter}">{selection}<bounds startDate="{first}" endDate="{last}"/></state></timelineCacheDefinition>"#
                );
                (
                    part,
                    TIME_CACHES,
                    ["x15:timelineCacheRefs", "x15:timelineCacheRef"],
                    TABLE,
                )
            }
        };
        let id = attach_part(
            book,
            out,
            book.main,
            kind,
            "xml",
            content,
            part.into_bytes(),
        )?;
        let (prefix, _) = list[0].split_once(':').ok_or(Error::InvalidXml)?;
        let all = format!(r#"<{0} xmlns:{prefix}="{entry}">|</{0}>"#, list[0]);
        let one = format!(
            r#"<{} xmlns:{prefix}="{entry}" xmlns:r="{rel}" r:id="{id}"/>"#,
            list[1]
        );
        let workbook = listed(out.text(book.main)?, ns, uri, &all, &one)?;
        out.set(book.main, workbook)?;
    }
    Ok(())
}
