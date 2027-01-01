use std::io::{Cursor, Write};

use eoc::doc::{OutputPage, PrintOptions, paginate};
use eoc::model::{
    Capability, DocumentId, Drawing, EMU_PER_TWIP, Object, ObjectId, PictureLayout, ReferenceKind,
    Snapshot, VerticalOrigin, WrapMode,
};
use eoc::text::{Fonts, TextStyle};
use eoc::{
    Conformance, EditTarget, FileError, FileFormat,
    OdfVersion::{self, V1_2, V1_3, V1_4, V1_4Extended},
    SaveTarget, Session,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

type Result<T> = std::result::Result<T, FileError>;
const PROFILES: [OdfVersion; 4] = [V1_2, V1_3, V1_4, V1_4Extended];
const CONTENT: &str = "content.xml";
const FRAME: &str = r#"<draw:frame draw:style-name="G" text:anchor-type="paragraph" svg:width="100pt" svg:height="200pt"><draw:image><office:binary-data>R0lGODlhAQABAIAAAAAAAP8AACwAAAAAAQABAAACAkQBADs=</office:binary-data></draw:image></draw:frame>"#;
const STYLES: &str = r#"<office:automatic-styles xmlns:s="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:f="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0">
<s:style s:name="L" s:family="paragraph"><s:paragraph-properties f:line-height="20pt"/></s:style>
<s:style s:name="G" s:family="graphic"><s:graphic-properties s:wrap="none" s:vertical-pos="top" s:vertical-rel="paragraph" s:horizontal-pos="center" s:horizontal-rel="paragraph"/></s:style>
</office:automatic-styles><office:body xmlns:xlink="http://www.w3.org/1999/xlink">"#;

fn line(content: &str) -> String {
    format!(r#"<text:p text:style-name="L">{content}</text:p>"#)
}

fn input(profile: OdfVersion, body: &str) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(FileFormat::Odt(profile))?;
    let content = std::str::from_utf8(session.part(id, CONTENT)?)
        .map_err(|_| FileError::InvalidXml)?
        .replace("<office:body>", STYLES)
        .replace("<text:p/>", body);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for name in ["mimetype", "META-INF/manifest.xml", CONTENT] {
        zip.start_file(
            name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )?;
        zip.write_all(if name == CONTENT {
            content.as_bytes()
        } else {
            session.part(id, name)?
        })?;
    }
    Ok(zip.finish()?.into_inner())
}

fn open(bytes: &[u8]) -> Result<(Session<'static>, DocumentId, Snapshot)> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    let snapshot = session.document(id)?.snapshot()?;
    Ok((session, id, snapshot))
}

fn pages(snapshot: &Snapshot) -> Vec<OutputPage> {
    let mut fonts = Fonts::default();
    for font in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
    ] {
        fonts.add_embedded(font.into()).unwrap();
    }
    let options = PrintOptions {
        default_style: TextStyle {
            families: vec!["EOC-Latn".into(), "EOC-Hans".into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    };
    paginate(snapshot, &mut fonts, &options).unwrap()
}

fn picture(snapshot: &Snapshot) -> Result<ObjectId> {
    for &id in snapshot.model().order() {
        if matches!(snapshot.model().object(id)?, Object::Drawing(_)) {
            return Ok(id);
        }
    }
    Err(FileError::InvalidPackage)
}

#[test]
fn a_picture_inside_odt_text_moves_to_the_next_page_with_its_paragraph() -> Result<()> {
    let filler = line("1").repeat(29);
    let body = format!("{filler}{}{}", line(&format!("形式{FRAME}EOC")), line("2"));
    for profile in PROFILES {
        let (session, file, base) = open(&input(profile, &body)?)?;
        let image = picture(&base)?;
        let owner = base.model().order()[29];
        assert_eq!(base.model().order().len(), 32);
        assert_eq!(base.model().picture_anchor(image)?, Some((owner, 0)));
        let layout = base.model().picture_layout(image)?.unwrap();
        assert_eq!(
            (layout.wrap, layout.vertical),
            (WrapMode::TopBottom, VerticalOrigin::Paragraph)
        );
        let output = pages(&base);
        assert_eq!(output.len(), 2, "{profile:?}");
        assert!(output[0].images.is_empty());
        assert_eq!(output[1].images[0].object, image);
        assert_eq!(output[1].images[0].y, 1440 * EMU_PER_TWIP);
        assert!(output[0].lines.iter().all(|l| l.object != owner));
        let first = &output[1].lines[0];
        assert_eq!(first.object, owner);
        assert!(first.baseline > (1440 + 4000) * EMU_PER_TWIP);

        let doc = session.document(file)?;
        let edited = doc.edit(base.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(owner), &[(0..0, "形势")])
        })?;
        assert_eq!(edited.model().picture_anchor(image)?, Some((owner, 0)));
        let (copy, id, saved) = open(&session.encode(&edited, SaveTarget::NewFile)?)?;
        let anchor = saved.model().picture_anchor(picture(&saved)?)?;
        assert_eq!(anchor, Some((saved.model().order()[29], 0)));
        let xml = std::str::from_utf8(copy.part(id, CONTENT)?).unwrap();
        assert!(xml.contains(&format!("形势形式{FRAME}EOC</text:p>")));
    }
    Ok(())
}

#[test]
fn an_odt_frame_anchored_in_the_text_follows_the_characters_around_it() -> Result<()> {
    for kind in ["char", "as-char"] {
        let frame = FRAME.replace(r#""paragraph""#, &format!(r#""{kind}""#));
        for profile in PROFILES {
            let (session, file, base) = open(&input(
                profile,
                &format!("<text:p>形式{frame}EOC</text:p>"),
            )?)?;
            let &[owner, image] = base.model().order() else {
                return Err(FileError::InvalidPackage);
            };
            assert_eq!(base.model().picture_anchor(image)?, Some((owner, 6)));
            let doc = session.document(file)?;
            let edited = doc.edit(base.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(owner), &[(0..0, "形势")])
            })?;
            let (copy, id, saved) = open(&session.encode(&edited, SaveTarget::NewFile)?)?;
            let anchor = saved.model().picture_anchor(picture(&saved)?)?;
            assert_eq!(anchor, Some((saved.model().order()[0], 12)), "{kind}");
            let xml = std::str::from_utf8(copy.part(id, CONTENT)?).unwrap();
            assert!(xml.contains(&format!("形势形式{frame}EOC</text:p>")));
        }
    }
    Ok(())
}

#[test]
fn an_odt_anchor_that_the_source_frame_cannot_follow_is_refused_and_the_file_is_kept() -> Result<()>
{
    let body = format!("<text:p>1{FRAME}2</text:p><text:p>3</text:p>");
    for profile in PROFILES {
        let source = input(profile, &body)?;
        let (session, file, base) = open(&source)?;
        let image = picture(&base)?;
        let &[owner, _, other] = base.model().order() else {
            return Err(FileError::InvalidPackage);
        };
        let doc = session.document(file)?;
        let mut current = base.version();
        for (paragraph, byte) in [(owner, 1), (other, 0)] {
            let moved = doc.edit(current, |tx| tx.set_picture_anchor(image, paragraph, byte))?;
            assert_eq!(
                session.encode(&moved, SaveTarget::NewFile),
                Err(FileError::Unrepresentable)
            );
            current = doc.undo(moved.version())?.version();
        }
        let Object::Drawing(drawing) = base.model().object(image)? else {
            return Err(FileError::InvalidPackage);
        };
        let drawing: Drawing = drawing.clone();
        let added = doc.edit(current, |tx| {
            let id = tx.insert(Object::Drawing(drawing))?;
            tx.set_picture_layout(id, PictureLayout::default())?;
            tx.set_picture_anchor(id, other, 1)
        })?;
        assert_eq!(
            session.encode(&added, SaveTarget::NewFile),
            Err(FileError::Unrepresentable)
        );
        let restored = doc.undo(added.version())?;
        let (copy, id, _) = open(&session.encode(&restored, SaveTarget::NewFile)?)?;
        assert_eq!(copy.part(id, CONTENT)?, session.part(file, CONTENT)?);
    }
    Ok(())
}

#[test]
fn protected_odt_text_keeps_the_anchor_of_its_picture() -> Result<()> {
    let body = format!(
        r#"<text:section text:name="S" text:protected="true"><text:p>1{FRAME}2</text:p></text:section>"#
    );
    for profile in PROFILES {
        let (_, _, base) = open(&input(profile, &body)?)?;
        let &[owner, image] = base.model().order() else {
            return Err(FileError::InvalidPackage);
        };
        assert_eq!(base.model().picture_anchor(image)?, Some((owner, 0)));
        for id in [owner, image] {
            assert_eq!(base.model().capability(id)?, Capability::ReadOnly);
        }
    }
    Ok(())
}

#[test]
fn an_odt_table_of_contents_contributes_its_entries_but_not_its_templates() -> Result<()> {
    for (flag, expected) in [
        ("true", Capability::ReadOnly),
        ("false", Capability::Editable),
    ] {
        let body = format!(
            r##"<text:table-of-content text:name="T" text:protected="{flag}"><text:table-of-content-source text:outline-level="1"><text:index-title-template>0</text:index-title-template></text:table-of-content-source><text:index-body><text:index-title text:name="H"><text:p>目录</text:p></text:index-title><text:p><text:a xlink:type="simple" xlink:href="#A">1<text:tab/>2</text:a></text:p></text:index-body></text:table-of-content><text:p><text:bookmark text:name="A"/>1</text:p>"##
        );
        for profile in PROFILES {
            let (session, file, base) = open(&input(profile, &body)?)?;
            let model = base.model();
            let texts: Vec<_> = model
                .order()
                .iter()
                .map(|&id| match model.object(id) {
                    Ok(Object::Paragraph(text)) => text.as_str(),
                    _ => "",
                })
                .collect();
            assert_eq!(texts, ["目录", "1\t2", "1"]);
            let entry = model.order()[1];
            assert_eq!(model.capability(entry)?, expected);
            let kinds: Vec<_> = model
                .paragraph_properties(entry)?
                .references
                .iter()
                .map(|r| &r.kind)
                .collect();
            assert!(matches!(
                kinds[..],
                [ReferenceKind::Field(list), ReferenceKind::Hyperlink(_)]
                    if !list.locked
            ));
            let title = model.order()[0];
            let last = model.order()[2];
            let doc = session.document(file)?;
            let edited = doc.edit(base.version(), |tx| {
                if expected == Capability::Editable {
                    tx.replace(title, Object::Paragraph("目次".into()))?;
                }
                tx.replace_utf8(EditTarget::Object(last), &[(1..1, "3")])
            })?;
            let (copy, id, _) = open(&session.encode(&edited, SaveTarget::NewFile)?)?;
            let mut wanted = body.replace("A\"/>1<", "A\"/>13<");
            if expected == Capability::Editable {
                wanted = wanted.replace("目录", "目次");
            }
            let xml = std::str::from_utf8(copy.part(id, CONTENT)?).unwrap();
            assert!(xml.contains(&wanted), "{xml}");
        }
    }
    Ok(())
}

#[test]
fn updates_leave_a_protected_odt_contents_list_with_a_picture_alone() -> Result<()> {
    for (protected, picture, locked) in [
        (true, FRAME, true),
        (false, FRAME, false),
        (true, "", false),
    ] {
        let body = format!(
            r#"<text:table-of-content text:name="T" text:protected="{protected}"><text:table-of-content-source text:outline-level="1"/><text:index-body><text:p>1{picture}<text:tab/>2</text:p></text:index-body></text:table-of-content><text:p>1</text:p>"#
        );
        for profile in PROFILES {
            let (_, _, base) = open(&input(profile, &body)?)?;
            let model = base.model();
            let entry = model.order()[0];
            let references = &model.paragraph_properties(entry)?.references;
            assert!(matches!(
                references.first().map(|r| &r.kind),
                Some(ReferenceKind::Field(list)) if list.locked == locked
            ));
            let expected = if protected {
                Capability::ReadOnly
            } else {
                Capability::Editable
            };
            assert_eq!(model.capability(entry)?, expected);
        }
    }
    Ok(())
}
#[test]
fn converting_odt_to_docx_keeps_the_picture_in_its_paragraph() -> Result<()> {
    let framed = |kind: &str| FRAME.replace(r#""paragraph""#, &format!(r#""{kind}""#));
    let cases = PROFILES
        .into_iter()
        .flat_map(|p| [(p, "paragraph", 0), (p, "char", 6), (p, "as-char", 6)]);
    for (profile, kind, byte) in cases {
        let body = format!("<text:p>1</text:p><text:p>形式{}EOC</text:p>", framed(kind));
        let (session, _, base) = open(&input(profile, &body)?)?;
        for class in [Conformance::Strict, Conformance::Transitional] {
            let plan = session.plan_conversion(&base, FileFormat::Docx(class))?;
            let (_, _, copy) = open(&plan.encode_confirmed()?)?;
            let &[_, owner, image] = copy.model().order() else {
                return Err(FileError::InvalidPackage);
            };
            assert_eq!(copy.model().picture_anchor(image)?, Some((owner, byte)));
            assert_eq!(
                copy.model().picture_layout(image)?,
                base.model().picture_layout(picture(&base)?)?
            );
        }
    }
    Ok(())
}
