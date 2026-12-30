use super::*;
use crate::odf::{STYLE, embedded::Subdocuments};
use eoc_model::{DiagnosticKind, Location};

const DRAWING: &str = "application/vnd.oasis.opendocument.graphics";
const SOURCE: &str = "Object1/content.xml";
const MASTER: &str = "Object1/styles.xml";
const METADATA: &str = "Object1/meta.xml";
const PREVIEW: &str = "ObjectReplacements/Object1.svg";

fn fixture(version: OdfVersion) -> Result<(Parts, String)> {
    let (office, doc) = Package::create(FileFormat::Odp(version))?;
    let start = doc.snapshot()?;
    let mut table = Table::new(1, 1)?;
    table.set(
        0,
        0,
        Cell {
            text: "1".into(),
            ..Cell::default()
        },
    )?;
    let state = doc.edit(start.version(), |tx| {
        tx.insert_slide_structure(start.model().slides()[0], FRAME, Object::Table(table))?;
        Ok(())
    })?;
    let mut parts = Parts::read(&office.encode(&state)?)?;
    let v = version.as_str();
    parts.add(SOURCE, format!(r#"<office:document-content xmlns:office="{OFFICE}" xmlns:draw="{DRAW}" xmlns:svg="{SVG}" office:version="{v}">
<office:body><office:drawing><draw:page draw:name="1" draw:master-page-name="M1"><draw:g>
<draw:rect xml:id="a1" draw:id="a1" svg:x="0cm" svg:y="0cm" svg:width="1cm" svg:height="1cm"/>
<draw:ellipse xml:id="a2" draw:id="a2" svg:x="2cm" svg:y="0cm" svg:width="1cm" svg:height="1cm"/>
<draw:connector draw:type="line" draw:start-shape="a1" draw:end-shape="a2" svg:x1="1cm" svg:y1="0.5cm" svg:x2="2cm" svg:y2="0.5cm"/>
</draw:g></draw:page></office:drawing></office:body></office:document-content>"#))?;
    parts.add(MASTER, format!(r#"<office:document-styles xmlns:office="{OFFICE}" xmlns:style="{STYLE}" office:version="{v}">
<office:automatic-styles><style:page-layout style:name="L1"/></office:automatic-styles>
<office:master-styles><style:master-page style:name="M1" style:page-layout-name="L1"/></office:master-styles></office:document-styles>"#))?;
    parts.add(METADATA, format!(r#"<office:document-meta xmlns:office="{OFFICE}" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0" office:version="{v}"><office:meta><meta:user-defined meta:name="ABC">0007</meta:user-defined></office:meta></office:document-meta>"#))?;
    parts.add(PREVIEW, r#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="10"><rect width="10" height="10"/><path d="M10 5H20" stroke="black"/><circle cx="25" cy="5" r="5"/></svg>"#.into())?;
    let manifest = parse(parts.text(INDEX)?)?;
    let mut declarations = String::new();
    for (name, mime) in [
        ("Object1/", DRAWING),
        (SOURCE, "text/xml"),
        (MASTER, "text/xml"),
        (METADATA, "text/xml"),
        (PREVIEW, "image/svg+xml"),
    ] {
        declarations.push_str(&format!(r#"<manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="{name}" manifest:media-type="{mime}"/>"#));
    }
    let mut edits = Edits::default();
    edits.append(manifest.root_element(), declarations)?;
    parts.set(INDEX, edits.apply(manifest.input_text())?)?;
    let frame = format!(
        r#"<draw:frame xmlns:draw="{DRAW}" xmlns:svg="{SVG}" xmlns:xlink="{XLINK}" draw:name="17" svg:x="12cm" svg:y="0cm" svg:width="3cm" svg:height="1cm">
<draw:object xlink:href="./Object1" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/>
<draw:image xlink:href="{PREVIEW}" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/>
</draw:frame>"#
    );
    let content = parse(parts.text(CONTENT)?)?;
    let page = content
        .descendants()
        .find(|n| n.has_tag_name((DRAW, "page")))
        .ok_or(Error::InvalidXml)?;
    let mut edits = Edits::default();
    edits.append(page, frame.clone())?;
    parts.set(CONTENT, edits.apply(content.input_text())?)?;
    Ok((parts, frame))
}

#[test]
fn embedded_drawing_and_replacement_survive_two_neighbor_edits() -> Result<()> {
    for version in VERSIONS {
        let (original, frame) = fixture(version)?;
        let mut bytes = original.encode()?;
        for (step, expected) in ["1", "2", "3"].into_iter().enumerate() {
            let (package, doc) = Package::open(&bytes).inspect_err(|code| {
                eprintln!("stage=odp_diagram_read version={version:?} step={step} code={code:?}")
            })?;
            let current = Parts::read(&bytes)?;
            assert!(current.names().eq(original.names()));
            for path in original.names().filter(|&p| p != CONTENT) {
                assert_eq!(current.bytes(path)?, original.bytes(path)?, "{path}");
            }
            let xml = current.text(CONTENT)?;
            let content = parse(xml)?;
            let object = content
                .descendants()
                .find(|n| n.has_tag_name((DRAW, "object")))
                .ok_or(Error::InvalidXml)?;
            let holder = object.parent_element().ok_or(Error::InvalidXml)?;
            assert_eq!(&xml[holder.range()], frame);
            let href = object.attribute((XLINK, "href")).ok_or(Error::InvalidXml)?;
            assert_eq!(
                Subdocuments::new(&current)
                    .linked(href, DRAWING)?
                    .as_deref(),
                Some(SOURCE)
            );
            let image = holder
                .children()
                .find(|n| n.has_tag_name((DRAW, "image")))
                .ok_or(Error::InvalidXml)?;
            let path = image.attribute((XLINK, "href")).ok_or(Error::InvalidXml)?;
            assert_eq!(path, PREVIEW);
            let manifest = parse(current.text(INDEX)?)?;
            assert_eq!(
                manifest_entry(manifest.root_element(), path)?.attribute((MANIFEST, "media-type")),
                Some("image/svg+xml")
            );
            let preview = eoc_render::picture_data(current.bytes(path)?.into())?;
            assert_eq!((preview.width_px(), preview.height_px()), (30, 10));
            let state = doc.snapshot()?;
            let model = state.model();
            assert!(
                model
                    .diagnostics()
                    .any(|d| d.kind == DiagnosticKind::UnsupportedObject
                        && d.location
                            == Location::Source {
                                part: CONTENT.into(),
                                bytes: holder.range(),
                                object: None
                            })
            );
            let &[id] = model.order() else {
                return Err(Error::InvalidPackage);
            };
            let Object::Table(mut table) = model.object(id)?.clone() else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(
                table.cell(0, 0).ok_or(Error::InvalidPackage)?.text,
                expected
            );
            if step == 2 {
                break;
            }
            table.set(
                0,
                0,
                Cell {
                    text: (step + 2).to_string(),
                    ..Cell::default()
                },
            )?;
            let edited = doc.edit(state.version(), |tx| tx.replace(id, Object::Table(table)))?;
            bytes = package.encode(&edited).inspect_err(|code| {
                eprintln!("stage=odp_diagram_save version={version:?} step={step} code={code:?}")
            })?;
        }
    }
    Ok(())
}
