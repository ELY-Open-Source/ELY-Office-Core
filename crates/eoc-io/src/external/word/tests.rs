use super::*;
use crate::Conformance::{Strict, Transitional};
use crate::{DocumentApp, Package, opc};

const MAIN: &str = "word/document.xml";
const RELS: &str = "word/_rels/document.xml.rels";
const BEGIN: &str = r#"<w:fldChar w:fldCharType="begin"/>"#;
const SEP: &str = r#"<w:fldChar w:fldCharType="separate"/>"#;
const END: &str = r#"<w:fldChar w:fldCharType="end"/>"#;

fn package(class: Conformance, body: &str) -> Result<Parts> {
    let mut parts = opc::blank(DocumentApp::Doc, class)?;
    let w = class.word();
    let r = class.rel();
    let a = class.drawing();
    parts.set(
        MAIN,
        format!(
            r#"<w:document xmlns:w="{w}" xmlns:r="{r}" xmlns:a="{a}" xmlns:m="{MC}" xmlns:x="urn:unknown"><w:body>{body}</w:body></w:document>"#
        ),
    )?;
    Ok(parts)
}

fn links(parts: &Parts) -> Result<Vec<Candidate>> {
    let mut found = Vec::new();
    read(parts, &Opc::open(parts)?, &mut found)?;
    Ok(found)
}

#[test]
fn repeated_sources_keep_independent_occurrences_across_size_changes() -> Result<()> {
    for class in [Strict, Transitional] {
        let instruction = r#" iNcLuDeTeXt &quot;data &amp; notes.txt&quot; Mark \* MERGEFORMAT "#;
        let body = format!(
            r#"<w:p><w:r><w:t>A</w:t></w:r><w:fldSimple w:instr="{instruction}">
            <w:r><w:rPr><w:b/></w:rPr><w:t x:source='kept'>old1</w:t></w:r></w:fldSimple>
            <w:r><w:t>middle</w:t></w:r>
            <w:fldSimple w:instr="{instruction}"><w:r><w:t>old2</w:t></w:r></w:fldSimple>
            <w:r><w:t>Z</w:t></w:r></w:p>"#
        );
        let mut parts = package(class, &body)?;
        let original = parts.text(MAIN)?.to_owned();
        let before = links(&parts)?;
        assert_eq!(before.len(), 2);
        assert_eq!(before[0].source, "data & notes.txt");
        assert_eq!(before[0].kind, ExternalKind::Field);
        assert_eq!(before[0].cache.as_deref(), Some("old1".as_bytes()));
        assert!(!before[0].same_link(&before[1]));
        before[0].write(&mut parts, "longer<新&>".as_bytes())?;
        before[1].write(&mut parts, b"new")?;
        assert_eq!(
            parts.text(MAIN)?,
            original
                .replace("old1", "longer&lt;新&amp;&gt;")
                .replace("old2", "new")
        );
        let reopened = links(&Parts::read(&parts.encode()?)?)?;
        assert!(before[0].same_link(&reopened[0]));
        assert!(before[1].same_link(&reopened[1]));
        assert_eq!(reopened[0].cache.as_deref(), Some("longer<新&>".as_bytes()));
        assert_eq!(reopened[1].cache.as_deref(), Some("new".as_bytes()));
    }
    Ok(())
}

#[test]
fn split_instruction_cache_and_rich_runs_survive_authorized_update_and_undo() -> Result<()> {
    for class in [Strict, Transitional] {
        let instruction = format!(
            r#"<w:r>{BEGIN}<w:instrText> LI<!--split-->N</w:instrText></w:r>
            <w:r><w:instrText><![CDATA[K Word.Document.12 "file:///a ]]></w:instrText></w:r>
            <w:r><w:instrText>b.docx" Section \t </w:instrText>{SEP}</w:r>"#
        );
        let result = r#"<w:r><w:rPr><w:i/></w:rPr><w:t>  ONE  </w:t><w:tab/></w:r>
            <w:r><w:t xml:space="preserve"> TWO </w:t><w:br/><w:noBreakHyphen/><w:softHyphen/></w:r>"#;
        let body = format!(
            r#"<w:p><w:r><w:t>A</w:t></w:r>{instruction}{result}<w:r>{END}<w:t>Z</w:t></w:r></w:p>"#
        );
        let parts = package(class, &body)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let before = package.external_links(&initial)?;
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].source, "file:///a b.docx");
        assert_eq!(
            before[0].cache,
            Some("ONE\t TWO \n\u{2011}\u{ad}".as_bytes())
        );
        let grant = package.authorize_external(&doc, before[0].id)?;
        let value = " 新值 \n<&>\tend ";
        let changed = grant.update(initial.version(), value.as_bytes())?;
        assert_eq!(
            package.external_links(&changed)?[0].cache,
            Some(value.as_bytes())
        );
        let saved = package.encode(&changed)?;
        let (copy, reopened) = Package::open(&saved)?;
        let updated = reopened.snapshot()?;
        assert_eq!(
            copy.external_links(&updated)?[0].cache,
            Some(value.as_bytes())
        );
        let text = updated.model().object(updated.model().order()[0])?;
        assert!(matches!(text, eoc_model::Object::Paragraph(s) if *s == format!("A{value}Z")));
        let xml = std::str::from_utf8(copy.part(MAIN)?).unwrap();
        assert!(xml.contains(&instruction));
        assert!(xml.contains("<w:rPr><w:i/></w:rPr>"));
        let undone = doc.undo(changed.version())?;
        assert_eq!(package.external_links(&undone)?[0].cache, before[0].cache);
        assert_eq!(
            Parts::read(&package.encode(&undone)?)?.text(MAIN)?,
            parts.text(MAIN)?
        );
    }
    Ok(())
}

#[test]
fn missing_result_can_be_populated_with_or_without_a_separator() -> Result<()> {
    for class in [Strict, Transitional] {
        let w = class.word();
        let source = "https://example.invalid/file";
        let body = format!(
            r#"<p xmlns="{w}" xmlns:q="{w}"><fldSimple q:instr="INCLUDETEXT {source}"/>
            <r>{BEGIN}<instrText>INCLUDETEXT {source}</instrText>{END}</r>
            <r>{BEGIN}<instrText>INCLUDETEXT {source}</instrText>{SEP}{END}</r>
            <fldSimple q:instr="INCLUDETEXT {source}"><r><t/></r></fldSimple></p>"#
        );
        let mut parts = package(class, &body)?;
        let before = links(&parts)?;
        assert_eq!(before.len(), 4);
        assert!(before[..3].iter().all(|link| link.cache.is_none()));
        assert_eq!(before[3].cache.as_deref(), Some("".as_bytes()));
        let values = ["", " A\tB\n", "新值", " x "];
        for (entry, value) in before.iter().zip(values) {
            entry.write(&mut parts, value.as_bytes())?;
        }
        let after = links(&parts)?;
        assert_eq!(before.len(), after.len());
        for ((old, new), value) in before.iter().zip(&after).zip(values) {
            assert!(old.same_link(new));
            assert_eq!(new.cache.as_deref(), Some(value.as_bytes()));
        }
        assert_eq!(
            parts
                .text(MAIN)?
                .matches("fldCharType=\"separate\"")
                .count(),
            2
        );
    }
    Ok(())
}

#[test]
fn malformed_nested_or_active_commands_are_never_refresh_targets() -> Result<()> {
    let body = format!(
        r#"<w:p><w:fldSimple w:instr='DDE server "doc" item'/><w:fldSimple w:instr="DDEAUTO server doc item"/>
        <w:fldSimple w:instr='MACROBUTTON INCLUDETEXT file'/><w:fldSimple w:instr="LINK Word.Document.12 \a"/>
        <w:fldSimple w:instr="INCLUDETEXT"/><w:fldSimple w:instr='INCLUDETEXT "unterminated'/>
        <w:fldSimple w:instr='INCLUDETEXT "wrong"more'/><w:fldSimple w:instr='INCLUDETEXT {{ REF name }}'/>
        <w:del><w:fldSimple w:instr="INCLUDETEXT deleted"/></w:del>
        <x:fldSimple w:instr="INCLUDETEXT wrong-namespace"/>
        <w:r>{END}<w:instrText>INCLUDETEXT orphan</w:instrText>
          {BEGIN}<w:instrText>INCLUDETEXT "</w:instrText>{BEGIN}<w:instrText>REF X</w:instrText>{SEP}
          <w:t>variable</w:t>{END}<w:instrText>.txt"</w:instrText>{SEP}<w:t>nested</w:t>{END}
          {BEGIN}<w:instrText>INCLUDETEXT duplicate</w:instrText>{SEP}{SEP}{END}
          {BEGIN}<w:instrText>INCLUDETEXT missing-end</w:instrText></w:r></w:p>
        <w:p><w:fldSimple w:instr='INCLUDETEXT valid'><w:r><w:t>ok</w:t></w:r></w:fldSimple></w:p>"#
    );
    let parts = package(Strict, &body)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let snapshot = doc.snapshot()?;
    let entries = package.external_links(&snapshot)?;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].source, "valid");
    assert_eq!(entries[0].cache, Some("ok".as_bytes()));
    assert_eq!(
        Parts::read(&package.encode(&snapshot)?)?.text(MAIN)?,
        parts.text(MAIN)?
    );
    Ok(())
}

#[test]
fn active_branch_only_and_no_write_through_unknown_or_locked_content() -> Result<()> {
    let simple =
        r#"<w:fldSimple w:instr="INCLUDETEXT selected"><w:r><w:t>old</w:t></w:r></w:fldSimple>"#;
    let hidden = r#"<w:fldSimple w:instr="INCLUDETEXT hidden"/>"#;
    let body = format!(
        r#"<w:p><m:AlternateContent><m:Choice Requires="x">{hidden}</m:Choice>
        <m:Fallback>{simple}</m:Fallback></m:AlternateContent></w:p>
        <w:p><w:fldSimple w:instr="INCLUDETEXT field-lock" w:fldLock="1"/></w:p>
        <w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p>{simple}</w:p></w:sdtContent></w:sdt>
        <w:p><w:fldSimple w:instr="INCLUDETEXT mixed"><w:r><w:t>old</w:t><x:unknown/></w:r></w:fldSimple></w:p>
        <w:p>{simple}</w:p>
        <w:p><w:fldSimple w:instr="INCLUDETEXT malformed">raw text</w:fldSimple></w:p>
        <w:p><w:r>{BEGIN}<w:instrText> INCLUDETEXT locked </w:instrText>
        <w:fldChar w:fldCharType="separate" w:fldLock="true"/><w:t>old</w:t>{END}</w:r></w:p>"#
    );
    let mut parts = package(Strict, &body)?;
    let original = parts.text(MAIN)?.to_owned();
    let before = links(&parts)?;
    assert_eq!(before.len(), 7);
    assert_eq!(before[0].source, "selected");
    assert_eq!(before[0].cache.as_deref(), Some("old".as_bytes()));
    assert_eq!(
        before[0].write(&mut parts, b"x"),
        Err(Error::Unrepresentable)
    );
    assert_eq!(before[1].write(&mut parts, b"x"), Err(Error::ReadOnly));
    assert_eq!(before[2].write(&mut parts, b"x"), Err(Error::ReadOnly));
    assert_eq!(
        before[3].write(&mut parts, b"x"),
        Err(Error::Unrepresentable)
    );
    assert_eq!(
        before[4].write(&mut parts, &[0xff]),
        Err(Error::Unrepresentable)
    );
    assert_eq!(
        before[4].write(&mut parts, b"\0"),
        Err(Error::Unrepresentable)
    );
    assert_eq!(
        before[5].write(&mut parts, b"x"),
        Err(Error::Unrepresentable)
    );
    assert_eq!(before[6].write(&mut parts, b"x"), Err(Error::ReadOnly));
    assert_eq!(parts.text(MAIN)?, original);
    before[4].write(&mut parts, b"changed")?;
    assert_eq!(parts.text(MAIN)?.matches("changed").count(), 1);
    assert!(
        parts
            .text(MAIN)?
            .contains(&format!("<m:Fallback>{simple}</m:Fallback>"))
    );
    Ok(())
}

#[test]
fn field_only_image_is_read_once_and_independent_drawing_links_are_not_duplicated() -> Result<()> {
    let class = Transitional;
    let body = r#"<w:p><w:fldSimple w:instr="INCLUDEPICTURE picture.png">
        <w:r><w:drawing><a:blip r:embed="cache"/></w:drawing></w:r></w:fldSimple>
        <w:fldSimple w:instr="INCLUDEPICTURE missing.png"/>
        <w:fldSimple w:instr="INCLUDEPICTURE elsewhere.png"><w:r><w:drawing>
        <a:blip r:link="outside" r:embed="cache"/></w:drawing></w:r></w:fldSimple>
        <w:fldSimple w:instr="INCLUDEPICTURE elsewhere.png"><w:r><w:pict>
        <v:imagedata xmlns:v="urn:schemas-microsoft-com:vml" r:href="outside" r:id="cache"/>
        </w:pict></w:r></w:fldSimple>
        <w:fldSimple w:instr="LINK Word.Document.12 object.docx"><w:r><w:object>
        <o:OLEObject xmlns:o="urn:schemas-microsoft-com:office:office" r:id="ole"/>
        </w:object></w:r></w:fldSimple></w:p>"#;
    let mut parts = package(class, body)?;
    let rel = class.rel();
    parts.add(
        RELS,
        format!(
            r#"<Relationships xmlns="{}">
            <Relationship Id="cache" Type="{rel}/image" Target="/media/p.png"/>
            <Relationship Id="outside" Type="{rel}/image" TargetMode="External" Target="elsewhere.png"/>
            <Relationship Id="ole" Type="{rel}/oleObject" TargetMode="External" Target="object.docx"/>
            </Relationships>"#,
            opc::relationship::NS
        ),
    )?;
    parts.add("media/p.png", "opaque-image-cache".to_owned())?;
    let found = links(&parts)?;
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].kind, ExternalKind::Image);
    assert_eq!(found[0].source, "picture.png");
    assert_eq!(
        found[0].cache.as_deref(),
        Some("opaque-image-cache".as_bytes())
    );
    assert_eq!(found[1].source, "missing.png");
    assert!(found[1].cache.is_none());
    assert_eq!(
        found[0].write(&mut parts, b"foreign"),
        Err(Error::Unrepresentable)
    );
    assert_eq!(parts.text("media/p.png")?, "opaque-image-cache");
    Ok(())
}

const MEDIA: &str = "media/cache.gif";
const BLIP: &str = r#"<w:drawing><a:blip r:embed="cache"/></w:drawing>"#;
const PICT: &str = r#"<w:pict xmlns:v="urn:schemas-microsoft-com:vml"><v:shape><v:imagedata r:id="cache"/></v:shape></w:pict>"#;

fn gif(red: u8) -> Vec<u8> {
    let mut bytes =
        b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;"
            .to_vec();
    bytes[13] = red;
    bytes
}

fn picture_package(class: Conformance, body: &str) -> Result<Parts> {
    let mut parts = package(class, body)?;
    let types = parts.text(opc::TYPES)?.replace(
        "</Types>",
        r#"<Default Extension="gif" ContentType="image/gif"/></Types>"#,
    );
    parts.set(opc::TYPES, types)?;
    parts.add(
        RELS,
        format!(
            r#"<Relationships xmlns="{}"><Relationship Id="cache" Type="{}/image" Target="/{MEDIA}"/></Relationships>"#,
            opc::relationship::NS,
            class.rel()
        ),
    )?;
    parts.add_bytes(MEDIA, gif(0))?;
    Ok(parts)
}

#[test]
fn authorized_picture_updates_only_the_embedded_bytes_and_can_be_undone() -> Result<()> {
    for (class, preview) in [(Strict, BLIP), (Transitional, BLIP), (Transitional, PICT)] {
        let body = format!(
            r#"<w:p><w:fldSimple w:instr=' INCLUDEPICTURE "images/one pixel.gif" \d '>
            <w:r>{preview}</w:r></w:fldSimple></w:p>"#
        );
        let parts = picture_package(class, &body)?;
        let (package, document) = Package::open(&parts.encode()?)?;
        let initial = document.snapshot()?;
        let entries = package.external_links(&initial)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, ExternalKind::Image);
        assert_eq!(entries[0].source, "images/one pixel.gif");
        assert_eq!(entries[0].cache, Some(gif(0).as_slice()));
        let grant = package.authorize_external(&document, entries[0].id)?;
        assert!(matches!(
            grant.update(initial.version(), b"plain text"),
            Err(Error::Unrepresentable)
        ));
        assert_eq!(document.snapshot()?.version(), initial.version());
        let changed = grant.update(initial.version(), &gif(255))?;
        let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
        let snapshot = reopened.snapshot()?;
        let current = copy.external_links(&snapshot)?;
        assert_eq!(current.len(), 1);
        assert_eq!(current[0].source, entries[0].source);
        assert_eq!(current[0].cache, Some(gif(255).as_slice()));
        assert_eq!(copy.part(MEDIA)?, gif(255));
        for path in [MAIN, RELS, opc::TYPES] {
            assert_eq!(copy.part(path)?, parts.bytes(path)?);
        }
        let undone = document.undo(changed.version())?;
        let restored = Parts::read(&package.encode(&undone)?)?;
        for path in parts.names() {
            assert_eq!(restored.bytes(path)?, parts.bytes(path)?);
        }
    }
    Ok(())
}

#[test]
fn repeated_complex_picture_field_detaches_only_the_selected_shared_image() -> Result<()> {
    for class in [Strict, Transitional] {
        let field = format!(
            r#"<w:r>{BEGIN}<w:instrText>INCLUDE</w:instrText></w:r>
            <w:r><w:instrText>PICTURE pixel.gif</w:instrText>{SEP}{BLIP}{END}</w:r>"#
        );
        let body = format!("<w:p>{field}{field}<w:r>{BLIP}</w:r></w:p>");
        let parts = picture_package(class, &body)?;
        let (package, document) = Package::open(&parts.encode()?)?;
        let initial = document.snapshot()?;
        let entries = package.external_links(&initial)?;
        assert_eq!(entries.len(), 2);
        assert_ne!(entries[0].id, entries[1].id);
        let grant = package.authorize_external(&document, entries[1].id)?;
        let changed = grant.update(initial.version(), &gif(128))?;
        let saved = Parts::read(&package.encode(&changed)?)?;
        let current = links(&saved)?;
        assert_eq!(current.len(), 2);
        assert_eq!(current[0].cache.as_deref(), Some(gif(0).as_slice()));
        assert_eq!(current[1].cache.as_deref(), Some(gif(128).as_slice()));
        let parsed = xml::parse(saved.text(MAIN)?)?;
        let ids = parsed
            .descendants()
            .filter_map(|n| n.attribute((class.rel(), "embed")))
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 3);
        assert_eq!([ids[0], ids[2]], ["cache", "cache"]);
        assert_ne!(ids[1], "cache");
        let image = Opc::open(&saved)?.related(MAIN, ids[1], "image")?;
        assert_ne!(image, MEDIA);
        assert_eq!(saved.bytes(MEDIA)?, gif(0));
        assert_eq!(saved.bytes(&image)?, gif(128));
        let updated = field.replace(r#"r:embed="cache""#, &format!(r#"r:embed="{}""#, ids[1]));
        let expected = parts
            .text(MAIN)?
            .replace(&format!("{field}{field}"), &format!("{field}{updated}"));
        assert_eq!(saved.text(MAIN)?, expected);
    }
    Ok(())
}

#[test]
fn locked_missing_ambiguous_and_dynamic_picture_targets_never_change_the_package() -> Result<()> {
    let field = format!(
        r#"<w:fldSimple w:instr="INCLUDEPICTURE pixel.gif"><w:r>{BLIP}</w:r></w:fldSimple>"#
    );
    let body = format!(
        r#"<w:p><w:fldSimple w:instr="INCLUDEPICTURE locked" w:fldLock="on"><w:r>{BLIP}</w:r></w:fldSimple>
        <w:r>{BEGIN}<w:instrText>INCLUDEPICTURE locked</w:instrText>
        <w:fldChar w:fldCharType="separate" w:fldLock="1"/>{BLIP}{END}</w:r>
        <w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent>{field}</w:sdtContent></w:sdt>
        <m:AlternateContent><m:Choice Requires="w">{field}</m:Choice><m:Fallback>{field}</m:Fallback></m:AlternateContent>
        <w:fldSimple w:instr="INCLUDEPICTURE none"/>
        <w:fldSimple w:instr="INCLUDEPICTURE many"><w:r><w:drawing><a:blip r:embed="cache"/><a:blip r:embed="cache"/></w:drawing></w:r></w:fldSimple>
        <w:fldSimple w:instr="INCLUDEPICTURE mixed"><w:r>{BLIP}<w:t>other</w:t></w:r></w:fldSimple>
        <w:fldSimple w:instr="INCLUDEPICTURE linked"><w:r><w:drawing><a:blip r:embed="cache" r:link="missing"/></w:drawing></w:r></w:fldSimple>
        <w:fldSimple w:instr="INCLUDEPICTURE alternate"><w:r><w:drawing><a:blip r:embed="cache">
        <a:extLst><a:ext uri="urn:secondary"><x:svgBlip r:embed="cache"/></a:ext></a:extLst>
        </a:blip></w:drawing></w:r></w:fldSimple>
        <w:r>{BEGIN}<w:instrText>INCLUDEPICTURE </w:instrText>{BEGIN}
        <w:instrText>REF NAME</w:instrText>{SEP}<w:t>pixel.gif</w:t>{END}{SEP}{BLIP}{END}</w:r></w:p>"#
    );
    let mut parts = picture_package(Transitional, &body)?;
    let original = parts.clone();
    let entries = links(&parts)?;
    assert_eq!(entries.len(), 9);
    assert!(entries[4].cache.is_none());
    assert!(entries[5].cache.is_none());
    for (index, entry) in entries.iter().enumerate() {
        let error = if index < 3 {
            Error::ReadOnly
        } else {
            Error::Unrepresentable
        };
        assert_eq!(entry.write(&mut parts, &gif(200)), Err(error));
        assert!(parts.names().eq(original.names()));
        assert!(parts.names().all(|name| parts.unchanged(&original, name)));
    }
    Ok(())
}

#[test]
fn note_and_comment_fields_require_an_active_reference_to_the_story_id() -> Result<()> {
    for (kind, tag) in [
        ("footnotes", "footnote"),
        ("endnotes", "endnote"),
        ("comments", "comment"),
    ] {
        let w = Transitional.word();
        let r = Transitional.rel();
        let body = format!(
            r#"<w:p><w:del><w:r><w:{tag}Reference w:id="1"/></w:r></w:del>
            <w:r><w:{tag}Reference w:id="2"/></w:r></w:p>"#
        );
        let mut parts = package(Transitional, &body)?;
        parts.add(
            RELS,
            format!(
                r#"<Relationships xmlns="{}"><Relationship Id="n" Type="{r}/{kind}" Target="/note.xml"/></Relationships>"#,
                opc::relationship::NS
            ),
        )?;
        let notes = format!(
            r#"<w:{kind} xmlns:w="{w}">
            <w:{tag} w:id="1"><w:p><w:fldSimple w:instr="INCLUDETEXT hidden"/></w:p></w:{tag}>
            <w:{tag} w:id="2"><w:p><w:fldSimple w:instr="INCLUDETEXT active"><w:r><w:t>old</w:t></w:r></w:fldSimple></w:p></w:{tag}>
            <w:{tag} w:id="3"><w:p><w:fldSimple w:instr="INCLUDETEXT orphan"/></w:p></w:{tag}>
            </w:{kind}>"#
        );
        parts.add("note.xml", notes.clone())?;
        let found = links(&parts)?;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].source, "active");
        found[0].write(&mut parts, b"new")?;
        assert_eq!(parts.text("note.xml")?, notes.replace("old", "new"));
    }
    Ok(())
}

#[test]
fn header_follows_the_selected_relationship_and_obeys_document_protection() -> Result<()> {
    let w = Strict.word();
    let rel = Strict.rel();
    let body = r#"<w:p/><w:sectPr>
        <m:AlternateContent><m:Choice Requires="x"><w:headerReference r:id="unused"/></m:Choice>
        <m:Fallback><w:headerReference r:id="used"/></m:Fallback></m:AlternateContent>
        <w:headerReference r:id="used"/></w:sectPr>"#;
    let mut parts = package(Strict, body)?;
    parts.add(
        RELS,
        format!(
            r#"<Relationships xmlns="{}">
            <Relationship Id="used" Type="{rel}/header" Target="/a.xml"/>
            <Relationship Id="unused" Type="{rel}/header" Target="/unused.xml"/>
            <Relationship Id="settings" Type="{rel}/settings" Target="/rules.xml"/>
            </Relationships>"#,
            opc::relationship::NS
        ),
    )?;
    let settings = format!(
        r#"<w:settings xmlns:w="{w}"><w:documentProtection w:enforcement="true" w:edit="readOnly"/></w:settings>"#
    );
    parts.add("rules.xml", settings.clone())?;
    let header = format!(
        r#"<w:hdr xmlns:w="{w}"><w:p><w:fldSimple w:instr='INCLUDETEXT hdr.txt'><w:r><w:t>old</w:t></w:r></w:fldSimple></w:p></w:hdr>"#
    );
    parts.add("a.xml", header.clone())?;
    parts.add("unused.xml", header.clone())?;
    let before = links(&parts)?;
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].part, "a.xml");
    assert_eq!(before[0].write(&mut parts, b"new"), Err(Error::ReadOnly));
    parts.set("rules.xml", settings.replace("true", "false"))?;
    before[0].write(&mut parts, b"new")?;
    assert_eq!(parts.text("a.xml")?, header.replace("old", "new"));
    assert_eq!(parts.text("unused.xml")?, header);
    parts.set("a.xml", header.replace("hdr.txt", "changed.txt"))?;
    assert_eq!(
        before[0].write(&mut parts, b"x"),
        Err(Error::Unrepresentable)
    );
    Ok(())
}
