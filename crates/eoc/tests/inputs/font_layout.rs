use std::num::NonZeroU64;

use super::*;
use eoc::render::{EMU_PER_LOGICAL_PX as PX, Point, Viewport};
use eoc::text::{FontId, FontIssueKind, Fonts, LayoutError, Paragraph, TextStyle};
use eoc::{EditTarget, Layout, Typeset, TypesetError};
use eoc_model::DocumentId;

const FAMILY: &str = "EOCMissingFontFixture";
const TEXT: &str = "形式";
const FONT: &str = "Fonts/font.ttf";
const HANS: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/fonts/Hans/font.ttf"
));
const HANT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/fonts/Hant/font.ttf"
));

fn docx(class: Conformance, font: Option<&[u8]>) -> Result<Vec<u8>> {
    let (word, rel) = match class {
        Strict => (
            "http://purl.oclc.org/ooxml/wordprocessingml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        ),
    };
    let tail = format!(
        r#"<d:p><d:r><d:rPr><d:rFonts d:ascii="{FAMILY}" d:eastAsia="{FAMILY}"/></d:rPr><d:t>{TEXT}</d:t></d:r></d:p>"#
    );
    let Some(data) = font else {
        return doc_with_tail(class, &tail, "");
    };
    let types = format!(
        r#"<m:Override PartName="/entry/fontTable.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml"/>
        <m:Override PartName="/{FONT}" ContentType="application/x-font-ttf"/>"#
    );
    let base = doc_with_tail(class, &tail, &types)?;
    let body_links = links(rel, &[("table", "fontTable", "fontTable.xml")]);
    let table = format!(
        r#"<w:fonts xmlns:w="{word}" xmlns:r="{rel}"><w:font w:name="{FAMILY}">
        <w:embedRegular r:id="face"/></w:font></w:fonts>"#
    );
    let font_links = links(rel, &[("face", "font", &format!("../{FONT}"))]);
    with_parts(
        &base,
        &[
            ("entry/_rels/body.xml.rels", body_links.as_bytes()),
            ("entry/fontTable.xml", table.as_bytes()),
            ("entry/_rels/fontTable.xml.rels", font_links.as_bytes()),
            (FONT, data),
        ],
    )
}

fn odt(version: OdfVersion, font: Option<&[u8]>) -> Result<Vec<u8>> {
    let (package, doc) = Package::create(Odt(version))?;
    let base = package.encode(&doc.snapshot()?)?;
    let source = if font.is_some() {
        format!(
            r#"<svg:font-face-src><svg:font-face-uri xlink:type="simple" xlink:href="{FONT}">
            <svg:font-face-format svg:string="truetype"/></svg:font-face-uri></svg:font-face-src>"#
        )
    } else {
        String::new()
    };
    let style = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
    let declarations = format!(
        r#"<office:font-face-decls xmlns:style="{style}" xmlns:xlink="http://www.w3.org/1999/xlink">
        <style:font-face style:name="F1" svg:font-family="'{FAMILY}'">{source}</style:font-face>
        </office:font-face-decls><office:automatic-styles xmlns:style="{style}">
        <style:style style:name="T1" style:family="text"><style:text-properties style:font-name-asian="F1"/>
        </style:style></office:automatic-styles><office:body>"#
    );
    let content = part(&base, "content.xml")?
        .replace("<office:body>", &declarations)
        .replace(
            "<text:p/>",
            &format!(
                r#"<text:p>{ORIGINAL}</text:p><text:p><text:span text:style-name="T1">{TEXT}</text:span></text:p>"#
            ),
        );
    let main = ("content.xml", content.as_bytes());
    let Some(data) = font else {
        return with_parts(&base, &[main]);
    };
    let index = "META-INF/manifest.xml";
    let manifest = part(&base, index)?.replace(
        "</manifest:manifest>",
        &format!(
            r#"<manifest:file-entry manifest:full-path="{FONT}" manifest:media-type="font/ttf"/></manifest:manifest>"#
        ),
    );
    with_parts(&base, &[main, (index, manifest.as_bytes()), (FONT, data)])
}

fn sample(format: FileFormat, data: Option<&[u8]>) -> Result<Vec<u8>> {
    match format {
        Docx(class) => docx(class, data),
        Odt(version) => odt(version, data),
        _ => Err(Error::Unsupported),
    }
}

fn declared(snapshot: &Snapshot) -> Result<EditTarget> {
    let model = snapshot.model();
    let &[_, paragraph] = model.order() else {
        return Err(Error::InvalidPackage);
    };
    let target = EditTarget::Object(paragraph);
    assert_eq!(target.text(model)?, TEXT);
    let formats = model.layout_formats(target)?;
    assert_eq!(formats.len(), 1);
    assert_eq!(formats[0].bytes, 0..TEXT.len());
    assert_eq!(formats[0].format.font_family.as_deref(), Some(FAMILY));
    Ok(target)
}

fn typeset(
    session: &Session<'_>,
    id: DocumentId,
    target: EditTarget,
    fonts: &mut Fonts,
) -> std::result::Result<Typeset, TypesetError> {
    let layout = Layout {
        content_width_emu: NonZeroU64::new(914_400).unwrap(),
        content_height_emu: NonZeroU64::new(685_800).unwrap(),
    };
    let mut view = session.attach_view(id, layout)?;
    let frame = session.frame(&mut view, Viewport::new(96, 72, 1., 1.)?, &[])?;
    session.typeset(
        &frame,
        target,
        fonts,
        &TextStyle::default(),
        &Paragraph::new(96 * PX, 20 * PX),
        Point::default(),
    )
}

fn check_face(session: &Session<'_>, id: DocumentId, data: &[u8]) -> Result<FontId> {
    let doc = session.document(id)?;
    let before = doc.snapshot()?;
    let target = declared(&before)?;
    let mut fonts = session.document_fonts(id).unwrap();
    assert_eq!(fonts.faces().count(), 1);
    let face = fonts.faces().next().unwrap().0;
    assert!(face.embedded);
    assert!(fonts.bytes(face).unwrap() == data);
    assert!(session.part(id, FONT)? == data);
    let page = typeset(session, id, target, &mut fonts).unwrap();
    assert!(page.layout().issues.is_empty());
    assert_eq!(page.layout().lines.len(), 1);
    let clusters = &page.layout().lines[0].clusters;
    assert_eq!(clusters.len(), 2);
    for cluster in clusters {
        assert_eq!(cluster.font, face);
        assert!(cluster.advance > 0);
        assert!(!cluster.glyphs.is_empty());
        assert!(cluster.glyphs.iter().all(|glyph| glyph.id != 0));
    }
    let after = doc.snapshot()?;
    assert_eq!(after.version(), before.version());
    assert_eq!(after.content_id(), before.content_id());
    assert_eq!(declared(&after)?, target);
    assert!(!doc.is_modified()?);
    assert!(!doc.can_undo(after.version())?);
    Ok(face)
}

#[test]
fn editing_another_paragraph_keeps_the_embedded_face_and_its_declared_name() -> Result<()> {
    for format in formats().filter(|format| format.app() == Doc) {
        let mut session = Session::default();
        let id = session.open_bytes(&sample(format, Some(HANS))?)?;
        let face = check_face(&session, id, HANS)?;
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        let first = initial.model().order()[0];
        assert_eq!(EditTarget::Object(first).text(initial.model())?, ORIGINAL);
        let edit = doc.edit(initial.version(), |tx| {
            tx.replace(first, Object::Paragraph("形势".into()))
        })?;
        declared(&edit)?;
        let bytes = session.encode(&edit, SaveTarget::NewFile)?;
        assert!(doc.is_modified()?);
        assert!(doc.can_undo(edit.version())?);

        let mut copy = Session::default();
        let reopened = copy.open_bytes(&bytes)?;
        assert_eq!(copy.input(reopened)?, Input::Document(format));
        assert_eq!(check_face(&copy, reopened, HANS)?, face);
        let saved = copy.document(reopened)?.snapshot()?;
        let front = EditTarget::Object(saved.model().order()[0]);
        assert_eq!(front.text(saved.model())?, "形势");
        let main = if matches!(format, Docx(_)) {
            "entry/body.xml"
        } else {
            "content.xml"
        };
        let xml = part(&bytes, main)?;
        assert!(xml.contains(FAMILY));
        assert!(!xml.contains("EOC-Hans"));
        for info in session.parts(id)?.filter(|info| info.name != main) {
            assert!(session.part(id, info.name)? == copy.part(reopened, info.name)?);
        }
    }
    Ok(())
}

#[test]
fn same_name_and_path_do_not_share_embedded_faces_or_aliases_across_files() -> Result<()> {
    let mut session = Session::default();
    let a = session.open_bytes(&docx(Strict, Some(HANS))?)?;
    let b = session.open_bytes(&odt(OdfVersion::V1_4, Some(HANT))?)?;
    let first = check_face(&session, a, HANS)?;
    let second = check_face(&session, b, HANT)?;
    assert_ne!(first, second);
    for format in [Docx(Transitional), Odt(OdfVersion::V1_3)] {
        let plain = session.open_bytes(&sample(format, None)?)?;
        let target = declared(&session.document(plain)?.snapshot()?)?;
        let mut fonts = session.document_fonts(plain).unwrap();
        assert_eq!(fonts.faces().count(), 0);
        assert_eq!(
            typeset(&session, plain, target, &mut fonts).err(),
            Some(TypesetError::Layout(LayoutError::MissingFont))
        );
        // The same bytes without the document's family binding are only a fallback.
        assert_eq!(fonts.add_embedded(HANS.into()).unwrap(), [first]);
        let page = typeset(&session, plain, target, &mut fonts).unwrap();
        let issues = &page.layout().issues;
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].kind, FontIssueKind::MissingFont);
        assert_eq!(issues[0].requested.as_deref(), Some(FAMILY));
        assert_eq!(issues[0].bytes, 0..TEXT.len());
        assert_eq!(issues[0].used, first);
        assert_eq!(session.document_fonts(plain).unwrap().faces().count(), 0);
    }
    session.close(a)?;
    assert_eq!(
        session.document_fonts(a).err(),
        Some(TypesetError::Model(ModelError::WrongDocument))
    );
    assert_eq!(check_face(&session, b, HANT)?, second);
    Ok(())
}

#[test]
fn truncated_fonts_report_the_failing_layer_and_leave_both_documents_untouched() -> Result<()> {
    let mut session = Session::default();
    let peer = session.open_bytes(&docx(Transitional, Some(HANS))?)?;
    let good = check_face(&session, peer, HANS)?;
    for format in [Docx(Strict), Odt(OdfVersion::V1_4)] {
        // Four bytes omit the SFNT header. Twelve retain the header but omit all its tables.
        for (size, expected) in [
            (4, TypesetError::File(Error::InvalidPackage)),
            (12, TypesetError::Layout(LayoutError::InvalidFont)),
        ] {
            let id = session.open_bytes(&sample(format, Some(&HANS[..size]))?)?;
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            let target = declared(&before)?;
            assert_eq!(session.document_fonts(id).err(), Some(expected));
            let after = doc.snapshot()?;
            assert_eq!(after.version(), before.version());
            assert_eq!(after.content_id(), before.content_id());
            assert_eq!(declared(&after)?, target);
            assert!(!doc.is_modified()?);
            assert!(!doc.can_undo(after.version())?);
            assert_eq!(check_face(&session, peer, HANS)?, good);
        }
    }
    Ok(())
}
