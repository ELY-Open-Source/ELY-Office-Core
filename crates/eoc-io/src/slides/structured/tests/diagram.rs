use super::*;
use eoc_model::{DiagnosticKind, Location};

const PREVIEW: &str = "ppt/media/preview.gif";
const GIF: &[u8] =
    b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";
const LINKS: [(&str, &str, &str); 4] = [
    ("dm", "diagramData", "ppt/diagrams/data1.xml"),
    ("lo", "diagramLayout", "ppt/diagrams/layout1.xml"),
    ("qs", "diagramQuickStyle", "ppt/diagrams/quickStyle1.xml"),
    ("cs", "diagramColors", "ppt/diagrams/colors1.xml"),
];

fn fixture(class: Conformance) -> Result<(Parts, String)> {
    let a = class.drawing();
    let r = class.rel();
    let dgm = match class {
        Conformance::Strict => "http://purl.oclc.org/ooxml/drawingml/diagram",
        Conformance::Transitional => "http://schemas.openxmlformats.org/drawingml/2006/diagram",
    };
    let definitions = [
        (
            "dataModel",
            r#"<dgm:ptLst><dgm:pt modelId="0" type="doc"/><dgm:pt modelId="1"><dgm:t><a:bodyPr/><a:p><a:r><a:t>ABC</a:t></a:r></a:p></dgm:t></dgm:pt></dgm:ptLst>
<dgm:cxnLst><dgm:cxn modelId="2" type="parOf" srcId="0" destId="1" srcOrd="0" destOrd="0"/></dgm:cxnLst>
<dgm:extLst><a:ext uri="urn:1"><x:v xmlns:x="urn:1" n="0007"/></a:ext></dgm:extLst>"#,
        ),
        (
            "layoutDef",
            r#"<dgm:title val="1"/><dgm:desc val="1"/><dgm:layoutNode name="1"><dgm:alg type="lin"/></dgm:layoutNode>"#,
        ),
        ("styleDef", r#"<dgm:title val="2"/><dgm:desc val="2"/>"#),
        ("colorsDef", r#"<dgm:title val="3"/><dgm:desc val="3"/>"#),
    ];
    let mut parts = opc::build(crate::DocumentApp::Show, class, |b| {
        crate::slides::blank(b)?;
        for ((id, kind, path), (root, xml)) in LINKS.into_iter().zip(definitions) {
            let mime =
                format!("application/vnd.openxmlformats-officedocument.drawingml.{kind}+xml");
            b.part(
                path,
                &mime,
                format!(r#"<dgm:{root} xmlns:dgm="{dgm}" xmlns:a="{a}">{xml}</dgm:{root}>"#),
            )?;
            b.rel(PATH, id, kind, path)?;
        }
        b.part(PREVIEW, "image/gif", String::new())?;
        b.rel(PATH, "preview", "image", PREVIEW)
    })?;
    parts.set_bytes(PREVIEW, GIF.to_vec())?;
    let wrapper = format!(
        r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:a="{a}" xmlns:dgm="{dgm}" xmlns:r="{r}">
<mc:Choice Requires="dgm"><p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="17" name="17"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>
<p:xfrm><a:off x="1200000" y="0"/><a:ext cx="360000" cy="360000"/></p:xfrm>
<a:graphic><a:graphicData uri="{dgm}"><dgm:relIds r:dm="dm" r:lo="lo" r:qs="qs" r:cs="cs"/></a:graphicData></a:graphic></p:graphicFrame></mc:Choice>
<mc:Fallback><p:pic><p:nvPicPr><p:cNvPr id="17" name="17"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr>
<p:blipFill><a:blip r:embed="preview"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>
<p:spPr><a:xfrm><a:off x="1200000" y="0"/><a:ext cx="360000" cy="360000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr>
</p:pic></mc:Fallback></mc:AlternateContent>"#
    );
    let mut initial = Model::default();
    let page = initial.begin_slide()?;
    let mut table = Table::new(1, 1)?;
    table.set(
        0,
        0,
        Cell {
            text: "1".into(),
            ..Cell::default()
        },
    )?;
    let id = initial.insert_slide_structure(page, BOUNDS, Object::Table(table))?;
    let source = parts.clone();
    let neighbor = create(&Opc::open(&source)?, PATH, &initial, id, 18, &mut parts)?;
    parts.set(
        PATH,
        parts
            .text(PATH)?
            .replace("</p:spTree>", &format!("{wrapper}{neighbor}</p:spTree>")),
    )?;
    Ok((parts, wrapper))
}

#[test]
fn diagram_relationships_and_fallback_survive_two_neighbor_edits() -> Result<()> {
    for class in CLASSES {
        let (original, wrapper) = fixture(class)?;
        let mut bytes = original.encode()?;
        for (step, expected) in ["1", "2", "3"].into_iter().enumerate() {
            let (package, doc) = Package::open(&bytes).inspect_err(|code| {
                eprintln!("stage=pptx_diagram_read class={class:?} step={step} code={code:?}")
            })?;
            let current = Parts::read(&bytes)?;
            let book = Opc::open(&current)?;
            assert!(current.names().eq(original.names()));
            for path in original.names().filter(|&p| p != PATH) {
                assert_eq!(current.bytes(path)?, original.bytes(path)?, "{path}");
            }
            for (id, kind, path) in LINKS {
                assert_eq!(book.related(PATH, id, kind)?, path);
            }
            assert_eq!(book.related(PATH, "preview", "image")?, PREVIEW);
            let preview = eoc_render::picture_data(current.bytes(PREVIEW)?.into())?;
            assert_eq!((preview.width_px(), preview.height_px()), (1, 1));
            let xml = current.text(PATH)?;
            assert!(xml.contains(&wrapper));
            let slide = parse(xml)?;
            let fallback = slide
                .descendants()
                .find(|n| n.has_tag_name((class.presentation(), "pic")))
                .ok_or(Error::InvalidXml)?;
            assert!(crate::xml::selected(fallback));
            let state = doc.snapshot()?;
            let model = state.model();
            assert!(
                model
                    .diagnostics()
                    .any(|d| d.kind == DiagnosticKind::UnsupportedObject
                        && d.location
                            == Location::Source {
                                part: PATH.into(),
                                bytes: fallback.range(),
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
                eprintln!("stage=pptx_diagram_save class={class:?} step={step} code={code:?}")
            })?;
        }
    }
    Ok(())
}
