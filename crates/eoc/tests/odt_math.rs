use std::io::{Cursor, Read, Write};

use eoc::model::{
    Alignment, Capability, Crop, DiagnosticKind, Drawing, Equation, ModelError, Object,
    ParagraphFormat, Picture, Shape, Snapshot,
};
use eoc::{
    EditTarget, FileError, FileFormat, Input,
    OdfVersion::{self, V1_2, V1_3, V1_4, V1_4Extended},
    Progress, SaveTarget, Session,
    math::read_mathml,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

type Result<T> = std::result::Result<T, FileError>;
const PROFILES: [OdfVersion; 4] = [V1_2, V1_3, V1_4, V1_4Extended];
const CONTENT: &str = "content.xml";
const INDEX: &str = "META-INF/manifest.xml";
const SOURCE: &str = "Object1/content.xml";
const MATH: &str = "http://www.w3.org/1998/Math/MathML";
const DRAW: &str = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
const MANIFEST: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";
const MIME: &str = "application/vnd.oasis.opendocument.formula";
const LINKED: &str =
    r#"<draw:object x:href="./Object1" x:type="simple" x:show="embed" x:actuate="onLoad"/>"#;
const ORIGINAL: &str =
    r#"<math xmlns="http://www.w3.org/1998/Math/MathML" display="block"><mn>&#55;</mn></math>"#;
const INLINE: &str = r#"<draw:object><q:math display="inline"><q:mfrac><q:mn>&#49;</q:mn><q:mn>2</q:mn></q:mfrac></q:math></draw:object>"#;

fn atom(s: &str) -> Equation {
    Equation::Atom(s.into())
}

fn fraction(denominator: Equation) -> Equation {
    Equation::Fraction {
        numerator: atom("1").into(),
        denominator: denominator.into(),
    }
}

fn frame(object: &str) -> String {
    format!(
        r#"<draw:frame text:anchor-type="as-char" svg:width="2cm" svg:height="1cm">{object}</draw:frame>"#
    )
}

fn fixture(profile: OdfVersion, body: &str, part: Option<(&str, &str)>) -> Result<Vec<u8>> {
    let mut blank = Session::default();
    let id = blank.create(FileFormat::Odt(profile))?;
    let text = |name| std::str::from_utf8(blank.part(id, name)?).map_err(|_| FileError::InvalidXml);
    let content = text(CONTENT)?
        .replace(
            "<office:body>",
            &format!(r#"<office:body xmlns:q="{MATH}" xmlns:x="http://www.w3.org/1999/xlink">"#),
        )
        .replace("<text:p/>", body);
    let mut manifest = text(INDEX)?.to_owned();
    if let Some((kind, _)) = part {
        manifest = manifest.replace("</manifest:manifest>", &format!(
            r#"<manifest:file-entry manifest:full-path="Object1/" manifest:media-type="{kind}"/><manifest:file-entry manifest:full-path="{SOURCE}" manifest:media-type="text/xml"/></manifest:manifest>"#
        ));
    }
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let mut add = |name: &str, data: &[u8]| -> Result<()> {
        zip.start_file(
            name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )?;
        zip.write_all(data)?;
        Ok(())
    };
    add("mimetype", blank.part(id, "mimetype")?)?;
    add(CONTENT, content.as_bytes())?;
    add(INDEX, manifest.as_bytes())?;
    if let Some((_, data)) = part {
        add(SOURCE, data.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

fn part(bytes: &[u8], name: &str) -> Result<String> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    let mut text = String::new();
    zip.by_name(name)?.read_to_string(&mut text)?;
    Ok(text)
}

fn reopen(bytes: &[u8], profile: OdfVersion, expected: &Snapshot) -> Result<Snapshot> {
    let mut copy = Session::default();
    let id = copy.open_bytes(bytes)?;
    assert_eq!(copy.input(id)?, Input::Document(FileFormat::Odt(profile)));
    let snapshot = copy.document(id)?.snapshot()?;
    let old = expected.model();
    let new = snapshot.model();
    assert_eq!(new.order().len(), old.order().len());
    for (&a, &b) in old.order().iter().zip(new.order()) {
        assert_eq!(old.object(a)?, new.object(b)?);
        if matches!(old.object(a)?, Object::Paragraph(_)) {
            assert_eq!(old.paragraph_format(a)?, new.paragraph_format(b)?);
        }
    }
    Ok(snapshot)
}

#[test]
fn blank_odt_inserts_edits_and_removes_a_display_formula() -> Result<()> {
    for profile in PROFILES {
        let mut session = Session::default();
        let id = session.create(FileFormat::Odt(profile))?;
        let blank = session.document(id)?.snapshot()?;
        let first = blank.model().order()[0];
        let inserted = session.document(id)?.edit(blank.version(), |tx| {
            tx.set_paragraph_format(
                first,
                ParagraphFormat {
                    alignment: Some(Alignment::Center),
                    ..Default::default()
                },
            )?;
            tx.insert(Object::Equation(fraction(atom("2")))).map(drop)
        })?;
        let bytes = session.encode(&inserted, SaveTarget::NewFile)?;
        let content = part(&bytes, CONTENT)?;
        let tree = roxmltree::Document::parse(&content).map_err(|_| FileError::InvalidXml)?;
        let object = tree
            .descendants()
            .find(|n| n.has_tag_name((DRAW, "object")))
            .unwrap();
        assert!(
            object
                .parent_element()
                .unwrap()
                .has_tag_name((DRAW, "frame"))
        );
        assert!(
            object
                .first_element_child()
                .unwrap()
                .has_tag_name((MATH, "math"))
        );
        assert_eq!(part(&bytes, INDEX)?.as_bytes(), session.part(id, INDEX)?);
        reopen(&bytes, profile, &inserted)?;
        let opened = session.open_bytes(&bytes)?;
        let doc = session.document(opened)?;
        let base = doc.snapshot()?;
        let key = base.model().order()[1];
        let square = Equation::Power {
            base: atom("3").into(),
            exponent: atom("2").into(),
        };
        let edited = doc.edit(base.version(), |tx| {
            tx.replace_equation_part(key, &[1], square.clone())
        })?;
        assert_eq!(
            edited.model().object(key)?,
            &Object::Equation(fraction(square))
        );
        let undo = doc.undo(edited.version())?;
        assert_eq!(
            part(&session.encode(&undo, SaveTarget::NewFile)?, CONTENT)?,
            content
        );
        assert!(!doc.is_modified()?);
        let redo = doc.redo(undo.version())?;
        reopen(
            &session.encode(&redo, SaveTarget::NewFile)?,
            profile,
            &edited,
        )?;
        let removed = doc.edit(redo.version(), |tx| tx.remove(key).map(drop))?;
        let saved = session.encode(&removed, SaveTarget::NewFile)?;
        assert!(!part(&saved, CONTENT)?.contains("draw:object"));
        reopen(&saved, profile, &removed)?;
    }
    Ok(())
}

#[test]
fn progressive_inline_and_shared_objects_keep_the_other_reference_and_source_part() -> Result<()> {
    for profile in PROFILES {
        let block = format!("<text:p>{}</text:p>", frame(LINKED));
        let body = format!("<text:p>形式{}EOC</text:p>{block}{block}", frame(INLINE));
        let bytes = fixture(profile, &body, Some((MIME, ORIGINAL)))?;
        let mut session = Session::default();
        let id = session.open_first_bytes(&bytes, 1)?;
        assert_eq!(
            session.load_progress(id)?.body,
            Progress {
                loaded: 1,
                total: 3
            }
        );
        let first = session.document(id)?.snapshot()?;
        let &[paragraph, inline] = first.model().order() else {
            return Err(FileError::InvalidPackage);
        };
        assert_eq!(
            first.model().object(paragraph)?,
            &Object::Paragraph("形式EOC".into())
        );
        assert_eq!(
            first.model().object(inline)?,
            &Object::Equation(fraction(atom("2")))
        );
        let partial = session.document(id)?.edit(first.version(), |tx| {
            tx.replace_equation_part(inline, &[1], atom("3"))
        })?;
        assert_eq!(
            session.encode(&partial, SaveTarget::NewFile),
            Err(FileError::Incomplete)
        );
        for loaded in [2, 3] {
            let batch = session.prepare_load(id, 1)?.ok_or(FileError::Incomplete)?;
            session.publish_load(id, batch)?;
            assert_eq!(
                session.load_progress(id)?.body,
                Progress { loaded, total: 3 }
            );
        }
        let doc = session.document(id)?;
        let full = doc.snapshot()?;
        let &[owner, kept, display, other] = full.model().order() else {
            return Err(FileError::InvalidPackage);
        };
        assert_eq!((owner, kept), (paragraph, inline));
        assert_eq!(
            full.model().object(kept)?,
            &Object::Equation(fraction(atom("3")))
        );
        for key in [display, other] {
            assert_eq!(full.model().object(key)?, &Object::Equation(atom("7")));
        }
        let saved = session.encode(&full, SaveTarget::NewFile)?;
        let xml = part(&saved, CONTENT)?;
        assert_eq!(xml.matches(&block).count(), 2);
        assert!(xml.contains(r#"display="inline""#));
        assert!(xml.contains("<q:mfrac><q:mn>&#49;</q:mn>"));
        assert_eq!(part(&saved, INDEX)?, part(&bytes, INDEX)?);
        reopen(&saved, profile, &full)?;
        let original = doc.undo(full.version())?;
        assert_eq!(
            part(&session.encode(&original, SaveTarget::NewFile)?, CONTENT)?,
            part(&bytes, CONTENT)?
        );
        let again = doc.redo(original.version())?;
        let changed = doc.edit(again.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(owner), &[(0.."形式".len(), "形势")])?;
            tx.replace_equation_part(display, &[], atom("8"))
        })?;
        let updated = session.encode(&changed, SaveTarget::NewFile)?;
        let xml = part(&updated, CONTENT)?;
        assert_eq!(xml.matches(&block).count(), 1);
        assert!(xml.contains(&block.replace("./Object1", "./Object2")));
        assert!(xml.contains(r#"<text:p>形势<draw:frame text:anchor-type="as-char" svg:width="2cm" svg:height="1cm">"#));
        assert!(xml.contains("</draw:frame>EOC</text:p>"));
        assert_eq!(part(&updated, SOURCE)?, ORIGINAL);
        let new = part(&updated, "Object2/content.xml")?;
        assert!(new.contains(r#"display="block""#));
        assert_eq!(read_mathml(&new)?, atom("8"));
        let manifest = part(&updated, INDEX)?;
        let tree = roxmltree::Document::parse(&manifest).map_err(|_| FileError::InvalidXml)?;
        for (path, kind) in [
            ("Object1/", MIME),
            (SOURCE, "text/xml"),
            ("Object2/", MIME),
            ("Object2/content.xml", "text/xml"),
        ] {
            let mut matching = tree
                .descendants()
                .filter(|n| n.attribute((MANIFEST, "full-path")) == Some(path));
            assert_eq!(
                matching.next().unwrap().attribute((MANIFEST, "media-type")),
                Some(kind)
            );
            assert!(matching.next().is_none());
        }
        reopen(&updated, profile, &changed)?;
        let removed = doc.edit(changed.version(), |tx| {
            tx.remove(inline)?;
            tx.remove(display).map(drop)
        })?;
        let output = session.encode(&removed, SaveTarget::NewFile)?;
        assert_eq!(part(&output, SOURCE)?, ORIGINAL);
        assert_eq!(part(&output, INDEX)?, part(&bytes, INDEX)?);
        assert_eq!(part(&output, CONTENT)?.matches("draw:object").count(), 1);
        reopen(&output, profile, &removed)?;
        let restored = doc.undo(removed.version())?;
        reopen(
            &session.encode(&restored, SaveTarget::NewFile)?,
            profile,
            &changed,
        )?;
        let split = doc.edit(restored.version(), |tx| tx.move_to(inline, 3))?;
        assert_eq!(
            session.encode(&split, SaveTarget::NewFile),
            Err(FileError::Unrepresentable)
        );
    }
    Ok(())
}

#[test]
fn formula_and_picture_share_the_manifest_without_capturing_an_unresolved_target() -> Result<()> {
    let gif: &[u8] =
        b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";
    let body = format!(
        r#"<text:p>{}</text:p><text:p><text:a x:href="./Object2">EOC</text:a></text:p>"#,
        frame(LINKED)
    );
    let input = fixture(V1_3, &body, Some((MIME, ORIGINAL)))?;
    let mut session = Session::default();
    let id = session.open_bytes(&input)?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let picture = Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 250_000,
        height_emu: 700_000,
        shape: Shape::Picture(Picture {
            data: eoc::render::picture_data(gif.into())?,
            crop: Crop::default(),
            alt_text: "EOC".into(),
        }),
    });
    let updated = doc.edit(base.version(), |tx| {
        tx.replace_equation_part(base.model().order()[0], &[], atom("9"))?;
        tx.insert(picture).map(drop)
    })?;
    let bytes = session.encode(&updated, SaveTarget::NewFile)?;
    let manifest = part(&bytes, INDEX)?;
    assert!(manifest.contains("image/gif"));
    assert!(!manifest.contains("Object2"));
    assert!(manifest.contains("Object3/content.xml"));
    assert_eq!(
        read_mathml(&part(&bytes, "Object3/content.xml")?)?,
        atom("9")
    );
    assert_eq!(part(&bytes, SOURCE)?, ORIGINAL);
    reopen(&bytes, V1_3, &updated)?;
    Ok(())
}

#[test]
fn external_untyped_unknown_and_protected_formulas_do_not_become_editable() -> Result<()> {
    let external = frame(r#"<draw:object x:href="https://example.invalid/" x:type="simple"/>"#);
    let opaque = frame(
        "<draw:object><q:math><q:mphantom><q:mn>2</q:mn></q:mphantom></q:math></draw:object>",
    );
    let wrong_type = frame(LINKED);
    let protected = format!(
        r#"<text:section text:name="1" text:protected="true"><text:p>{}</text:p></text:section>"#,
        frame(INLINE)
    );
    let body = format!(
        "<text:p>{external}</text:p><text:p>{opaque}</text:p><text:p>{wrong_type}</text:p>{protected}<text:p>形式</text:p>"
    );
    let bytes = fixture(
        V1_4,
        &body,
        Some(("application/vnd.oasis.opendocument.chart", ORIGINAL)),
    )?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let &[external_id, opaque_id, wrong_id, locked, free] = base.model().order() else {
        return Err(FileError::InvalidPackage);
    };
    for key in [external_id, opaque_id, wrong_id] {
        assert_eq!(base.model().object(key)?, &Object::Paragraph(String::new()));
        assert_eq!(base.model().capability(key)?, Capability::Preserve);
    }
    assert_eq!(
        base.model().object(locked)?,
        &Object::Equation(fraction(atom("2")))
    );
    let failed = doc.edit(base.version(), |tx| {
        tx.replace(free, Object::Paragraph("形势".into()))?;
        tx.replace_equation_part(locked, &[0], atom("8"))
    });
    assert_eq!(
        failed.err(),
        Some(ModelError::Restricted {
            object: Some(locked),
            level: Capability::ReadOnly,
            reason: DiagnosticKind::ProtectedRegion,
        })
    );
    assert_eq!(doc.snapshot()?.version(), base.version());
    let changed = doc.edit(base.version(), |tx| {
        tx.replace(free, Object::Paragraph("形势".into()))
    })?;
    let output = session.encode(&changed, SaveTarget::NewFile)?;
    assert_eq!(
        part(&output, CONTENT)?,
        part(&bytes, CONTENT)?.replace("形式", "形势")
    );
    assert_eq!(part(&output, SOURCE)?, ORIGINAL);
    assert_eq!(part(&output, INDEX)?, part(&bytes, INDEX)?);
    let round = reopen(&output, V1_4, &changed)?;
    assert_eq!(
        round.model().capability(round.model().order()[3])?,
        Capability::ReadOnly
    );
    Ok(())
}
