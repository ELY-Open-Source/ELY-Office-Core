use super::*;
use crate::Conformance::{Strict, Transitional};
use crate::{FileFormat, OdfVersion, Package, Parts};
use eoc_model::{Object, Snapshot};

fn stored(instruction: &str, result: &str, locked: bool, dirty: bool, complex: bool) -> HeaderRun {
    HeaderRun::Field(Field::Stored {
        field: BodyField {
            instruction: instruction.into(),
            locked,
            dirty,
        },
        result: result.into(),
        complex,
    })
}

fn package(format: FileFormat, runs: Vec<HeaderRun>) -> Result<Vec<u8>> {
    let (book, document) = Package::create(format)?;
    let snapshot = document.snapshot()?;
    let p = snapshot.model().order()[0];
    let mut props = snapshot.model().paragraph_properties(p)?.clone();
    props.section = Some(Box::new(Section {
        header: HeaderFooter {
            odd: Some(runs),
            ..HeaderFooter::default()
        },
        ..Section::default()
    }));
    let updated = document.edit(snapshot.version(), |tx| {
        tx.replace(p, Object::Paragraph("A".into()))?;
        tx.set_paragraph_properties(p, props)
    })?;
    book.encode(&updated)
}

fn header(snapshot: &Snapshot) -> Result<&[HeaderRun]> {
    let model = snapshot.model();
    model
        .paragraph_properties(model.order()[0])?
        .section
        .as_ref()
        .and_then(|s| s.header.odd.as_deref())
        .ok_or(Error::InvalidPackage)
}

#[test]
fn switched_and_locked_header_results_survive_native_docx_reopen_and_neighbor_edits() -> Result<()>
{
    for class in [Strict, Transitional] {
        let bytes = package(FileFormat::Docx(class), vec![HeaderRun::Field(Field::Page)])?;
        let mut parts = Parts::read(&bytes)?;
        let original = format!(
            r#"<d:hdr xmlns:d="{}"><d:p>
            <d:r><d:t>A</d:t></d:r>
            <d:fldSimple d:instr=" PAGE \* Arabic " d:fldLock="0" d:dirty="1">
                <d:r><d:t>9</d:t></d:r>
            </d:fldSimple>
            <d:r><d:fldChar d:fldCharType="begin" d:fldLock="true" d:dirty="false"/></d:r>
            <d:r><d:instrText xml:space="preserve"> SECT</d:instrText></d:r>
            <d:r><d:instrText xml:space="preserve">IONPAGES \* ROMAN </d:instrText></d:r>
            <d:r><d:fldChar d:fldCharType="separate"/></d:r>
            <d:r><d:t>I</d:t></d:r><d:r><d:t>V</d:t></d:r>
            <d:r><d:fldChar d:fldCharType="end"/></d:r>
            <d:fldSimple d:instr="NUMPAGES" d:fldLock="on" d:dirty="true">
                <d:r><d:t>12</d:t><d:tab/><d:t>&amp;</d:t></d:r>
            </d:fldSimple>
            <d:fldSimple d:instr=" REF &quot;_A&quot; "><d:r><d:t>21</d:t></d:r></d:fldSimple>
            <d:r><d:fldChar d:fldCharType="begin"/></d:r>
            <d:r><d:instrText xml:space="preserve"> Page </d:instrText></d:r>
            <d:r><d:fldChar d:fldCharType="separate"/></d:r><d:r><d:t>17</d:t></d:r>
            <d:r><d:fldChar d:fldCharType="end"/></d:r>
        </d:p></d:hdr>"#,
            class.word()
        );
        parts.set("word/header1.xml", original.clone())?;
        let (book, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let mut expected = vec![
            HeaderRun::Text("A".into()),
            stored(r" PAGE \* Arabic ", "9", false, true, false),
            stored(r" SECTIONPAGES \* ROMAN ", "IV", true, false, true),
            stored("NUMPAGES", "12\t&", true, true, false),
            HeaderRun::Field(Field::Reference("_A".into())),
            HeaderRun::Field(Field::Page),
        ];
        assert_eq!(header(&before)?, expected);
        let p = before.model().order()[0];
        let body = doc.edit(before.version(), |tx| {
            tx.replace(p, Object::Paragraph("B".into()))
        })?;
        let same = Parts::read(&book.encode(&body)?)?;
        assert_eq!(same.text("word/header1.xml")?, original);
        expected[0] = HeaderRun::Text("B".into());
        expected.push(HeaderRun::Field(Field::SectionPages));
        let mut props = body.model().paragraph_properties(p)?.clone();
        props.section.as_mut().unwrap().header.odd = Some(expected.clone());
        let changed = doc.edit(body.version(), |tx| tx.set_paragraph_properties(p, props))?;
        let bytes = book.encode(&changed)?;
        let next = Parts::read(&bytes)?;
        let rewritten = next.text("word/header2.xml")?;
        assert!(rewritten.contains(r#"w:instr=" REF &quot;_A&quot; ""#));
        assert!(rewritten.contains(">21</w:t>"));
        assert!(rewritten.contains("> Page </w:instrText>"));
        assert!(rewritten.contains(">17</w:t>"));
        let (_, reopened) = Package::open(&bytes)?;
        assert_eq!(header(&reopened.snapshot()?)?, expected);
    }
    Ok(())
}

#[test]
fn equal_page_fields_keep_their_own_empty_and_cached_occurrences_after_text_insertion() -> Result<()>
{
    for class in [Strict, Transitional] {
        let w = class.word();
        let source = format!(
            r#"<d:hdr xmlns:d="{w}"><d:p>
                <d:fldSimple d:instr=" PAGE " d:dirty="true"/>
                <d:fldSimple d:instr="Page"><d:r><d:t>17</d:t></d:r></d:fldSimple>
                <d:fldSimple d:instr=" PAGE " d:dirty="true"/>
                <d:fldSimple d:instr="page"><d:r><d:t>19</d:t></d:r></d:fldSimple>
            </d:p></d:hdr>"#
        );
        let doc = xml::parse(&source)?;
        let original = parse(doc.root_element(), w, "hdr", "word/header.xml", 0)?;
        assert_eq!(original.runs, vec![HeaderRun::Field(Field::Page); 4]);
        let mut edited = original.runs.clone();
        edited.insert(1, HeaderRun::Text("A".into()));
        edited.insert(3, HeaderRun::Field(Field::NumPages));
        let written = SLOTS[0].xml(w, &edited, Some(&original), &[])?;
        let doc = xml::parse(&written)?;
        let mut pages = doc
            .descendants()
            .filter(|n| n.has_tag_name((w, "fldSimple")));
        for (instruction, cached, dirty) in [
            (" PAGE ", None, Some("true")),
            ("Page", Some("17"), None),
            (" NUMPAGES ", None, Some("true")),
            (" PAGE ", None, Some("true")),
            ("page", Some("19"), None),
        ] {
            let node = pages.next().unwrap();
            assert_eq!(node.attribute((w, "instr")), Some(instruction));
            assert_eq!(node.attribute((w, "dirty")), dirty);
            let text = node.descendants().find(|n| n.has_tag_name((w, "t")));
            assert_eq!(text.and_then(|n| n.text()), cached);
        }
        assert!(pages.next().is_none());
        assert_eq!(
            parse(doc.root_element(), w, "hdr", "word/header.xml", 0)?.runs,
            edited
        );
    }
    Ok(())
}

#[test]
fn invalid_field_state_is_rejected_and_unknown_formatting_prevents_destructive_rewrites()
-> Result<()> {
    for class in [Strict, Transitional] {
        let w = class.word();
        for item in [
            r#"<w:fldSimple w:instr="PAGE" w:dirty="2"/>"#,
            r#"<w:r><w:fldChar w:fldCharType="begin" w:fldLock="2"/></w:r>"#,
            r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r>"#,
            r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r>"#,
        ] {
            let source = format!(r#"<w:hdr xmlns:w="{w}"><w:p>{item}</w:p></w:hdr>"#);
            let doc = xml::parse(&source)?;
            assert!(matches!(
                parse(doc.root_element(), w, "hdr", "word/header.xml", 0),
                Err(Error::InvalidPackage)
            ));
        }
        let source = format!(
            r#"<w:hdr xmlns:w="{w}"><w:p>
            <w:fldSimple w:instr="PAGE" w:fldLock="true"><w:r><w:rPr><w:b/></w:rPr><w:t>9</w:t></w:r></w:fldSimple>
        </w:p></w:hdr>"#
        );
        let doc = xml::parse(&source)?;
        let parsed = parse(doc.root_element(), w, "hdr", "word/header.xml", 0)?;
        assert!(!parsed.editable);
        assert_eq!(parsed.runs, [stored("PAGE", "9", true, false, false)]);
    }
    Ok(())
}

#[test]
fn odt_native_fixed_and_numbered_fields_round_trip_in_all_supported_versions() -> Result<()> {
    for version in [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ] {
        let runs = vec![
            stored(r"PAGE \* ROMAN", "IV", true, false, false),
            stored(r"NUMPAGES \* alphabetic", "aa", false, false, false),
            stored("DATE", "2026 12 30", true, false, false),
        ];
        let format = FileFormat::Odt(version);
        let bytes = package(format, runs.clone())?;
        let parts = Parts::read(&bytes)?;
        let source = parts.text("styles.xml")?;
        assert!(source.contains(r#"style:num-format="I""#));
        assert!(source.contains(r#"text:fixed="true""#));
        let sync = matches!(version, OdfVersion::V1_4 | OdfVersion::V1_4Extended);
        assert!(source.contains(&format!(r#"style:num-letter-sync="{sync}""#)));
        let (_, doc) = Package::open(&bytes)?;
        assert_eq!(header(&doc.snapshot()?)?, runs);
        for run in [
            HeaderRun::Field(Field::SectionPages),
            stored("PAGE", "2", false, true, false),
            stored("NUMPAGES", "3", true, false, false),
            stored("PAGE", "4", true, false, true),
        ] {
            assert_eq!(package(format, vec![run]), Err(Error::Unrepresentable));
        }
    }
    Ok(())
}
