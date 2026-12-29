use super::*;

const BINARY: &str = "Objects/opaque.bin";
const DATA: &[u8] = b"\x00\xfe\xff\x0a\x0d\x1a\xfc\x00\x80";
const CUSTOM: &str = "docProps/custom.xml";

fn add_private_parts(bytes: &[u8], format: FileFormat) -> Result<Vec<u8>> {
    let class = match format {
        Docx(class) | Xlsx(class) | Pptx(class) => class,
        Odt(_) | Ods(_) | Odp(_) => {
            let manifest = "META-INF/manifest.xml";
            let declarations = part(bytes, manifest)?.replace("</manifest:manifest>", &format!(
                r#"<manifest:file-entry manifest:full-path="{BINARY}" manifest:media-type="application/octet-stream"/>
                <manifest:file-entry manifest:full-path="meta.xml" manifest:media-type="text/xml"/></manifest:manifest>"#
            ));
            let meta = r#"<o:document-meta xmlns:o="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:m="urn:oasis:names:tc:opendocument:xmlns:meta:1.0"><o:meta><m:user-defined m:name="k">42</m:user-defined></o:meta></o:document-meta>"#;
            return with_parts(
                bytes,
                &[
                    (manifest, declarations.as_bytes()),
                    ("meta.xml", meta.as_bytes()),
                    (BINARY, DATA),
                ],
            );
        }
    };
    let (rel, props, values) = match class {
        Transitional => (
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
            "http://schemas.openxmlformats.org/officeDocument/2006/custom-properties",
            "http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes",
        ),
        Strict => (
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
            "http://purl.oclc.org/ooxml/officeDocument/customProperties",
            "http://purl.oclc.org/ooxml/officeDocument/docPropsVTypes",
        ),
    };
    let types = part(bytes, "[Content_Types].xml")?.replace("</Types>", &format!(
        r#"<Override PartName="/{BINARY}" ContentType="application/octet-stream"/>
        <Override PartName="/{CUSTOM}" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/></Types>"#
    ));
    let root = part(bytes, "_rels/.rels")?.replace("</Relationships>", &format!(
        r#"<Relationship Id="custom" Type="{rel}/custom-properties" Target="/{CUSTOM}"/></Relationships>"#
    ));
    let path = match format.app() {
        Doc => "word/_rels/document.xml.rels",
        Table => "xl/worksheets/_rels/sheet1.xml.rels",
        Show => "ppt/slides/_rels/slide1.xml.rels",
    };
    let links = if format.app() == Show {
        part(bytes, path)?
    } else {
        format!(r#"<Relationships xmlns="{RELS}"></Relationships>"#)
    };
    let links = links.replace("</Relationships>", &format!(
        r#"<Relationship Id="obj" Type="{rel}/package" Target="/{BINARY}"/>
        <Relationship Id="external" Type="{rel}/hyperlink" TargetMode="External" Target="https://example.invalid/?a=1&amp;b=2"/></Relationships>"#
    ));
    let custom = format!(
        r#"<Properties xmlns="{props}" xmlns:v="{values}"><property fmtid="{{D5CDD505-2E9C-101B-9397-08002B2CF9AE}}" pid="2" name="k"><v:i4>42</v:i4></property></Properties>"#
    );
    assert!(types.contains(BINARY) && root.contains(CUSTOM) && links.contains(BINARY));
    with_parts(
        bytes,
        &[
            ("[Content_Types].xml", types.as_bytes()),
            ("_rels/.rels", root.as_bytes()),
            (path, links.as_bytes()),
            (CUSTOM, custom.as_bytes()),
            (BINARY, DATA),
        ],
    )
}

#[test]
fn editing_a_native_object_preserves_every_unrelated_part_byte_for_byte() -> Result<()> {
    for format in formats() {
        let (_, base) = blank_and_first(format, ORIGINAL)?;
        let bytes = add_private_parts(&base, format)?;
        let (source, doc) = Package::open(&bytes)?;
        assert_eq!(source.part(BINARY)?, DATA);
        let initial = doc.snapshot()?;
        let id = initial.model().order()[0];
        let changed = object(format.app(), REVISED)?;
        let edit = doc.edit(initial.version(), |tx| tx.replace(id, changed))?;
        let saved = source.encode(&edit)?;
        verify(&saved, format, Some(REVISED))?;
        let (reopened, _) = Package::open(&saved)?;
        let content = match format {
            Docx(_) => "word/document.xml",
            Xlsx(_) => "xl/worksheets/sheet1.xml",
            Pptx(_) => "ppt/slides/slide1.xml",
            _ => "content.xml",
        };
        assert_ne!(source.part(content)?, reopened.part(content)?);
        assert!(
            source
                .parts()
                .map(|p| p.name)
                .eq(reopened.parts().map(|p| p.name))
        );
        for part in source.parts().filter(|p| p.name != content) {
            assert_eq!(
                source.part(part.name)?,
                reopened.part(part.name)?,
                "{format:?} {}",
                part.name
            );
        }
    }
    Ok(())
}

#[test]
fn five_file_round_trips_keep_the_edit_and_every_untouched_part() -> Result<()> {
    use eoc::SavePlan;

    for format in formats() {
        let (_, base) = blank_and_first(format, ORIGINAL)?;
        let mut bytes = add_private_parts(&base, format)?;
        let (source, _) = Package::open(&bytes)?;
        let content = match format {
            Docx(_) => "word/document.xml",
            Xlsx(_) => "xl/worksheets/sheet1.xml",
            Pptx(_) => "ppt/slides/slide1.xml",
            _ => "content.xml",
        };
        for round in 0..=5 {
            let next = with_file(&bytes, |file| {
                let modified = file.metadata()?.modified()?;
                let mut session = Session::default();
                let id = session.open(Source {
                    file,
                    credential: None,
                })?;
                assert_eq!(session.input(id)?, Input::Document(format));
                let doc = session.document(id)?;
                let before = doc.snapshot()?;
                let mut text = format!("{ORIGINAL}{}", REVISED.repeat(round));
                check_contents(&before, format.app(), Some(&text))?;
                assert_eq!(
                    session.prepare_save(&before, SaveTarget::Original)?,
                    SavePlan::Unchanged
                );
                assert_eq!(session.parts(id)?.len(), source.parts().len());
                for part in source.parts().filter(|p| p.name != content) {
                    assert_eq!(
                        session.part(id, part.name)?,
                        source.part(part.name)?,
                        "{format:?} round={round} {}",
                        part.name
                    );
                }
                let next = if round < 5 {
                    text.push_str(REVISED);
                    let first = before.model().order()[0];
                    let replacement = object(format.app(), &text)?;
                    let edit = doc.edit(before.version(), |tx| tx.replace(first, replacement))?;
                    let SavePlan::Write(saved) =
                        session.prepare_save(&edit, SaveTarget::Original)?
                    else {
                        panic!("{format:?} round={round} expected=write")
                    };
                    verify(&saved, format, Some(&text))?;
                    let SavePlan::Write(copy) = session.prepare_save(&edit, SaveTarget::NewFile)?
                    else {
                        panic!("{format:?} round={round} expected=copy")
                    };
                    assert_eq!(part(&copy, content)?, part(&saved, content)?);
                    Some(copy)
                } else {
                    None
                };
                session.close(id)?;
                assert_eq!(file.metadata()?.modified()?, modified);
                Ok(next)
            })?;
            if let Some(copy) = next {
                bytes = copy;
            }
        }
    }
    Ok(())
}
