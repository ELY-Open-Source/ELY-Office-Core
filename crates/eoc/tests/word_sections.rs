use std::io::{Cursor, Write};

use eoc::doc::{PageContext, list_labels, page_text};
use eoc::model::{
    Break, Column, Field, HeaderFooter, HeaderRun, ListLevel, ListSuffix, Marker, ModelError,
    NumberFormat, Numbering, Object, ObjectId, Orientation, Page, ParagraphProperties, Section,
    SectionBreak, Snapshot, Transaction,
};
use eoc::{Conformance, FileFormat, SaveTarget, Session};
use eoc_io::{Error, Package, Result};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];
const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const TYPES: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";

fn namespaces(class: Conformance) -> (&'static str, &'static str) {
    match class {
        Conformance::Strict => (
            "http://purl.oclc.org/ooxml/wordprocessingml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ),
        Conformance::Transitional => (
            "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        ),
    }
}

fn section(snapshot: &Snapshot, index: usize) -> Result<Option<&Section>> {
    let model = snapshot.model();
    Ok(model
        .paragraph_properties(model.order()[index])?
        .section
        .as_deref())
}

fn properties(value: &Section) -> ParagraphProperties {
    ParagraphProperties {
        section: Some(Box::new(value.clone())),
        ..ParagraphProperties::default()
    }
}

fn part<'a>(package: &'a Package, path: &str) -> Result<&'a str> {
    str::from_utf8(package.part(path)?).map_err(|_| Error::InvalidXml)
}

fn first() -> Section {
    Section {
        page: Page {
            width: 16838,
            height: 11906,
            orientation: Orientation::Landscape,
            left: 1120,
            right: 920,
            top: -820,
            bottom: 1660,
            header: 480,
            footer: 560,
            gutter: 200,
            mirror: true,
        },
        columns: vec![
            Column {
                width: 6200,
                gap_after: 730,
            },
            Column {
                width: 7000,
                gap_after: 0,
            },
        ],
        separator: true,
        different_first: true,
        different_even: true,
        header: HeaderFooter {
            first: Some(vec![HeaderRun::Field(Field::Date)]),
            even: Some(vec![HeaderRun::Text("B".into())]),
            odd: Some(vec![
                HeaderRun::Text(" A&<\t".into()),
                HeaderRun::Field(Field::Page),
                HeaderRun::Text("/".into()),
                HeaderRun::Field(Field::NumPages),
                HeaderRun::Text("\nC ".into()),
            ]),
        },
        footer: HeaderFooter {
            odd: Some(vec![HeaderRun::Field(Field::Reference("_A".into()))]),
            ..HeaderFooter::default()
        },
        number_format: NumberFormat::UpperRoman,
        number_start: Some(7),
        ..Section::default()
    }
}

fn second(start: SectionBreak) -> Section {
    Section {
        start,
        page: Page {
            mirror: true,
            ..Page::default()
        },
        different_even: true,
        header: HeaderFooter {
            even: Some(Vec::new()),
            ..HeaderFooter::default()
        },
        footer: HeaderFooter {
            first: Some(vec![HeaderRun::Field(Field::Page)]),
            even: Some(vec![HeaderRun::Text("D".into())]),
            odd: None,
        },
        number_format: NumberFormat::LowerLetter,
        ..Section::default()
    }
}

fn create(class: Conformance, a: &Section, b: &Section) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(FileFormat::Docx(class))?;
    let doc = session.document(id)?;
    let original = doc.snapshot()?;
    let first = original.model().order()[0];
    assert_eq!(section(&original, 0)?, Some(&Section::default()));
    let changed = doc.edit(original.version(), |tx| {
        tx.replace(first, Object::Paragraph("A".into()))?;
        tx.set_paragraph_properties(first, properties(a))?;
        tx.insert(Object::Paragraph("B".into()))?;
        let third = tx.insert(Object::Paragraph("C".into()))?;
        tx.set_paragraph_properties(third, properties(b))?;
        tx.insert(Object::Paragraph("D".into()))?;
        Ok(())
    })?;
    session.encode(&changed, SaveTarget::NewFile)
}

#[test]
fn sdk_writes_all_header_slots_and_links_on_the_correct_section_boundaries() -> Result<()> {
    let a = first();
    for class in CLASSES {
        let (w, r) = namespaces(class);
        for kind in [
            SectionBreak::Continuous,
            SectionBreak::OddPage,
            SectionBreak::EvenPage,
            SectionBreak::NextColumn,
            SectionBreak::NextPage,
        ] {
            let b = second(kind);
            let bytes = create(class, &a, &b)?;
            let (package, doc) = Package::open(&bytes)?;
            let opened = doc.snapshot()?;
            assert_eq!(opened.model().order().len(), 4);
            assert_eq!(section(&opened, 0)?, Some(&a));
            assert_eq!(section(&opened, 1)?, None);
            assert_eq!(section(&opened, 2)?, Some(&b));
            assert_eq!(section(&opened, 3)?, None);
            let tree = roxmltree::Document::parse(part(&package, "word/document.xml")?).unwrap();
            let body = tree
                .descendants()
                .find(|n| n.has_tag_name((w, "body")))
                .unwrap();
            let paragraphs: Vec<_> = body
                .children()
                .filter(|n| n.has_tag_name((w, "p")))
                .collect();
            let markers: Vec<_> = body
                .descendants()
                .filter(|n| n.has_tag_name((w, "sectPr")))
                .collect();
            assert_eq!(markers.len(), 2);
            assert_eq!(
                markers[0].parent_element().unwrap().parent_element(),
                Some(paragraphs[1])
            );
            assert_eq!(markers[1], body.last_element_child().unwrap());
            let links = roxmltree::Document::parse(part(&package, "word/_rels/document.xml.rels")?)
                .unwrap();
            let mut count = 0;
            for reference in body.descendants().filter(|n| {
                n.has_tag_name((w, "headerReference")) || n.has_tag_name((w, "footerReference"))
            }) {
                let id = reference.attribute((r, "id")).unwrap();
                let relationship = links
                    .descendants()
                    .find(|n| n.attribute("Id") == Some(id))
                    .unwrap();
                let kind = if reference.has_tag_name((w, "headerReference")) {
                    "header"
                } else {
                    "footer"
                };
                assert_eq!(
                    relationship.attribute("Type").unwrap(),
                    format!("{r}/{kind}")
                );
                let target = relationship
                    .attribute("Target")
                    .unwrap()
                    .trim_start_matches('/');
                let root = roxmltree::Document::parse(part(&package, target)?).unwrap();
                assert!(
                    root.root_element()
                        .has_tag_name((w, if kind == "header" { "hdr" } else { "ftr" }))
                );
                count += 1;
            }
            assert_eq!(count, 7);
        }
    }
    Ok(())
}

#[test]
fn batches_keep_one_anchor_per_section_and_subsequent_edits_change_global_settings() -> Result<()> {
    for class in CLASSES {
        let mut a = first();
        let mut b = second(SectionBreak::OddPage);
        let bytes = create(class, &a, &b)?;
        let mut session = Session::default();
        let id = session.open_first_bytes(&bytes, 1)?;
        for index in 0..4 {
            if index != 0 {
                let batch = session.prepare_load(id, 1)?.unwrap();
                session.publish_load(id, batch)?;
            }
            let current = session.document(id)?.snapshot()?;
            assert_eq!(current.model().order().len(), index + 1);
            assert_eq!(
                section(&current, index)?,
                match index {
                    0 => Some(&a),
                    2 => Some(&b),
                    _ => None,
                }
            );
        }
        let doc = session.document(id)?;
        let loaded = doc.snapshot()?;
        for item in [&mut a, &mut b] {
            item.page.mirror = false;
            item.different_even = false;
        }
        a.header.odd = None;
        a.number_start = None;
        b.header.odd = Some(vec![HeaderRun::Text("2".into())]);
        b.header.even = None;
        b.different_first = true;
        b.page.left = 960;
        let changed = doc.edit(loaded.version(), |tx| {
            let ids = loaded.model().order();
            tx.set_paragraph_properties(ids[0], properties(&a))?;
            tx.set_paragraph_properties(ids[2], properties(&b))
        })?;
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        let (package, reopened) = Package::open(&saved)?;
        let restored = reopened.snapshot()?;
        assert_eq!(section(&restored, 0)?, Some(&a));
        assert_eq!(section(&restored, 2)?, Some(&b));
        let (source, _) = Package::open(&bytes)?;
        for part in source
            .parts()
            .filter(|p| p.name.starts_with("word/header") || p.name.starts_with("word/footer"))
        {
            assert_eq!(source.part(part.name)?, package.part(part.name)?);
        }
        let undone = doc.undo(changed.version())?;
        assert_eq!(section(&undone, 0)?, Some(&first()));
        let redone = doc.redo(undone.version())?;
        assert_eq!(section(&redone, 2)?, Some(&b));
    }
    Ok(())
}

fn fixture(class: Conformance, header: &str, reference: &str, settings: &str) -> Result<Vec<u8>> {
    let (w, r) = namespaces(class);
    let types = format!(
        r#"<Types xmlns="{TYPES}">
      <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
      <Override PartName="/doc/body.xml" ContentType="{MIME}.document.main+xml"/>
      <Override PartName="/h.xml" ContentType="{MIME}.header+xml"/>
      <Override PartName="/s.xml" ContentType="{MIME}.settings+xml"/>
    </Types>"#
    );
    let root = format!(
        r#"<Relationships xmlns="{RELS}"><Relationship Id="a" Type="{r}/officeDocument" Target="doc/body.xml"/></Relationships>"#
    );
    let links = format!(
        r#"<Relationships xmlns="{RELS}">
      <Relationship Id="h" Type="{r}/header" Target="../h.xml"/>
      <Relationship Id="s" Type="{r}/settings" Target="/s.xml"/>
    </Relationships>"#
    );
    let body = format!(
        r#"<document xmlns="{w}" xmlns:d="{w}" xmlns:k="{r}"><body>
        <p><pPr><sectPr>{reference}<pgSz d:w="8.5in" d:h="11in" d:code="1"/>
        <pgMar d:top="-36pt" d:right="1440" d:bottom="1440" d:left="1440" d:header="720" d:footer="720" d:gutter="0"/>
        <cols d:num="3" d:space="720" d:sep="1"/><docGrid d:linePitch="360"/></sectPr></pPr><r><t>A</t></r></p>
        <p><r><t>B</t></r></p>
        <sectPr>{reference}<type d:val="continuous"/><titlePg/></sectPr>
    </body></document>"#
    );
    let header = format!(r#"<d:hdr xmlns:d="{w}"><d:p>{header}</d:p></d:hdr>"#);
    let settings = format!(r#"<d:settings xmlns:d="{w}">{settings}</d:settings>"#);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (path, data) in [
        ("[Content_Types].xml", types),
        ("_rels/.rels", root),
        ("doc/body.xml", body),
        ("doc/_rels/body.xml.rels", links),
        ("h.xml", header),
        ("s.xml", settings),
    ] {
        zip.start_file(path, SimpleFileOptions::default())?;
        zip.write_all(data.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

const SHARED: &str = r#"<headerReference d:type="default" k:id="h"/>"#;

#[test]
fn shared_custom_parts_keep_cached_results_and_unrelated_xml_during_replacement() -> Result<()> {
    let header = r#"<d:r><d:t>A</d:t></d:r>
        <d:r><d:fldChar d:fldCharType="begin"/></d:r><d:r><d:instrText> PA</d:instrText></d:r>
        <d:r><d:instrText>GE </d:instrText></d:r><d:r><d:fldChar d:fldCharType="separate"/></d:r>
        <d:r><d:t>17</d:t></d:r><d:r><d:fldChar d:fldCharType="end"/></d:r>
        <d:fldSimple d:instr=" REF _B "><d:r><d:t>21</d:t></d:r></d:fldSimple>"#;
    for class in CLASSES {
        let bytes = fixture(
            class,
            header,
            SHARED,
            r#"<d:zoom d:percent="75"/><d:compat/>"#,
        )?;
        let (package, document) = Package::open(&bytes)?;
        let initial = document.snapshot()?;
        let a = section(&initial, 0)?.unwrap();
        assert_eq!(
            (a.page.width, a.page.height, a.page.top),
            (12240, 15840, -720)
        );
        assert_eq!(
            a.columns,
            [
                Column {
                    width: 2640,
                    gap_after: 720
                },
                Column {
                    width: 2640,
                    gap_after: 720
                },
                Column {
                    width: 2640,
                    gap_after: 0
                },
            ]
        );
        assert_eq!(
            a.header.odd,
            Some(vec![
                HeaderRun::Text("A".into()),
                HeaderRun::Field(Field::Page),
                HeaderRun::Field(Field::Reference("_B".into())),
            ])
        );
        let mut first = a.clone();
        let mut second = section(&initial, 1)?.unwrap().clone();
        assert_eq!(first.header, second.header);
        first.header.odd = Some(vec![HeaderRun::Field(Field::Date)]);
        first.number_format = NumberFormat::UpperLetter;
        first.page.height += 20;
        first.page.mirror = true;
        second.page.mirror = true;
        first.different_even = true;
        second.different_even = true;
        let edited = document.edit(initial.version(), |tx| {
            let ids = initial.model().order();
            tx.set_paragraph_properties(ids[0], properties(&first))?;
            tx.set_paragraph_properties(ids[1], properties(&second))
        })?;
        let output = package.encode(&edited)?;
        let (copy, doc) = Package::open(&output)?;
        let after = doc.snapshot()?;
        assert_eq!(section(&after, 0)?, Some(&first));
        assert_eq!(section(&after, 1)?, Some(&second));
        assert_eq!(copy.part("h.xml")?, package.part("h.xml")?);
        let main = part(&copy, "doc/body.xml")?;
        assert_eq!(main.matches(SHARED).count(), 1);
        assert!(main.contains(r#"<docGrid d:linePitch="360"/>"#));
        assert!(main.contains(r#"d:code="1""#));
        let settings = part(&copy, "s.xml")?;
        assert!(settings.contains(r#"<d:zoom d:percent="75"/>"#));
        assert!(settings.find("mirrorMargins") < settings.find("evenAndOddHeaders"));
        assert!(settings.find("evenAndOddHeaders") < settings.find("<d:compat"));
    }
    Ok(())
}

#[test]
fn global_flags_reach_every_section_and_unsafe_header_rewrites_fail_explicitly() -> Result<()> {
    for class in CLASSES {
        let mut b = second(SectionBreak::EvenPage);
        b.different_even = false;
        // Word has one switch for the document, so the new section takes it over.
        let (_, doc) = Package::open(&create(class, &first(), &b)?)?;
        b.different_even = true;
        assert_eq!(section(&doc.snapshot()?, 2)?, Some(&b));
        let header =
            r#"<d:fldSimple d:instr="INCLUDETEXT X"><d:r><d:t>8</d:t></d:r></d:fldSimple>"#;
        let bytes = fixture(class, header, SHARED, "")?;
        let (package, doc) = Package::open(&bytes)?;
        let old = doc.snapshot()?;
        let mut item = section(&old, 0)?.unwrap().clone();
        assert_eq!(item.header.odd, Some(vec![HeaderRun::Text("8".into())]));
        item.header.odd = Some(vec![HeaderRun::Text("9".into())]);
        let edit = doc.edit(old.version(), |tx| {
            tx.set_paragraph_properties(old.model().order()[0], properties(&item))
        })?;
        assert_eq!(package.encode(&edit), Err(Error::Unrepresentable));
        for reference in [
            r#"<headerReference d:type="default" k:id="x"/>"#.to_owned(),
            SHARED.repeat(2),
        ] {
            assert!(Package::open(&fixture(class, header, &reference, "")?).is_err());
        }
    }
    Ok(())
}

fn numbered(level: u8, restart: Option<u32>) -> Numbering {
    Numbering {
        instance: "N".into(),
        levels: [
            ListLevel {
                tab: None,
                alignment: None,
                format: Default::default(),
                marker: Marker::Number(NumberFormat::UpperRoman),
                pattern: "%1.".into(),
                start: 3,
                restart_after: None,
                suffix: ListSuffix::Tab,
                indent: Some(720),
                first_line: Some(-360),
            },
            ListLevel {
                tab: None,
                alignment: None,
                format: Default::default(),
                marker: Marker::Number(NumberFormat::LowerLetter),
                pattern: "%1.%2)".into(),
                start: 1,
                restart_after: Some(1),
                suffix: ListSuffix::Space,
                indent: Some(1440),
                first_line: Some(-360),
            },
        ]
        .into(),
        level,
        restart,
    }
}

fn page_header(prefix: &str) -> Vec<HeaderRun> {
    vec![
        HeaderRun::Text(prefix.into()),
        HeaderRun::Field(Field::Page),
        HeaderRun::Text("/".into()),
        HeaderRun::Field(Field::NumPages),
    ]
}

const BREAKS: &str = "中\n1\t2\n3\n4";

fn edit_both_sections(class: Conformance, start: SectionBreak) -> Result<(Vec<u8>, Snapshot)> {
    let bytes = create(class, &first(), &second(SectionBreak::NextPage))?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let document = session.document(id)?;
    let original = document.snapshot()?;
    let mut a = first();
    a.different_first = false;
    a.header.odd = Some(page_header("A"));
    a.footer.odd = Some(vec![HeaderRun::Field(Field::Page)]);
    a.number_start = Some(3);
    let mut b = second(start);
    b.page = a.page;
    b.number_start = Some(8);
    let combined = document.edit(original.version(), |tx| {
        let mut ids = original.model().order().to_vec();
        tx.replace(ids[1], Object::Paragraph(BREAKS.into()))?;
        ids.push(tx.insert(Object::Paragraph("1".into()))?);
        ids.push(tx.insert(Object::Paragraph("2".into()))?);
        for (i, level) in [0, 1, 1, 0, 1, 0].into_iter().enumerate() {
            let mut props = match i {
                0 => properties(&a),
                2 => properties(&b),
                _ => ParagraphProperties::default(),
            };
            props.flow.numbering = Some(numbered(level, (i == 3).then_some(8)));
            if i == 1 {
                props.breaks = vec![(3, Break::Page), (7, Break::Column)];
            }
            tx.set_paragraph_properties(ids[i], props)?;
        }
        Ok(())
    })?;
    Ok((session.encode(&combined, SaveTarget::NewFile)?, combined))
}

fn check_combined(actual: &Snapshot, expected: &Snapshot, prefix: &str, roman: &str) -> Result<()> {
    let model = actual.model();
    let ids = model.order();
    assert_eq!(ids.len(), 6);
    let source = expected.model();
    assert_eq!(ids.len(), source.order().len());
    for (&id, &original) in ids.iter().zip(source.order()) {
        assert_eq!(model.object(id)?, source.object(original)?);
        assert_eq!(
            model.paragraph_properties(id)?,
            source.paragraph_properties(original)?
        );
    }
    assert_eq!(model.object(ids[1])?, &Object::Paragraph(BREAKS.into()));
    assert_eq!(
        model.paragraph_properties(ids[1])?.breaks,
        [(3, Break::Page), (7, Break::Column)]
    );
    let labels = list_labels(model)?;
    assert_eq!(
        labels
            .iter()
            .map(|item| item.text.as_str())
            .collect::<Vec<_>>(),
        ["III.", "III.a)", "III.b)", "VIII.", "VIII.a)", "IX."]
    );

    let b = section(actual, 2)?.unwrap();
    assert_eq!(b.number_start, Some(8));
    assert!(b.header.odd.is_none() && b.footer.odd.is_none());
    assert_eq!(b.header.even, Some(Vec::new()));
    // Word 16.0.20625 takes the header for even pages where the printed number is even. The supplied page map
    // separates that number from the place of the page in the file.
    let (at, (even_page, even), (odd_page, odd)) = match b.start {
        SectionBreak::Continuous => (2, (4, "j"), (5, "k")),
        SectionBreak::OddPage => (3, (5, "j"), (4, "i")),
        SectionBreak::EvenPage => (4, (4, "h"), (5, "i")),
        _ => panic!(),
    };
    let context = |physical, paragraph| {
        page_text(
            model,
            paragraph,
            &PageContext {
                physical,
                total: 5,
                starts: &[(ids[2], at)].into(),
                date: "2026",
                references: &Default::default(),
            },
        )
        .unwrap()
    };
    let initial = context(1, ids[0]);
    assert_eq!(initial.displayed, roman);
    assert_eq!(initial.header, format!("{prefix}{roman}/V"));
    assert_eq!(initial.footer, roman);
    let blank = context(even_page, ids[4]);
    assert_eq!(blank.displayed, even);
    assert!(blank.header.is_empty());
    assert_eq!(blank.footer, "D");
    let linked = context(odd_page, ids[5]);
    assert_eq!(linked.displayed, odd);
    assert_eq!(linked.header, format!("{prefix}{odd}/e"));
    assert_eq!(linked.footer, odd);
    Ok(())
}

fn linked_parts(package: &Package, class: Conformance) -> Result<(&str, &[u8])> {
    let (w, r) = namespaces(class);
    let xml = part(package, "word/document.xml")?;
    let tree = roxmltree::Document::parse(xml).unwrap();
    let body = tree
        .descendants()
        .find(|n| n.has_tag_name((w, "body")))
        .unwrap();
    let end = body
        .children()
        .filter(|n| n.has_tag_name((w, "p")))
        .nth(1)
        .unwrap();
    let pr = end.children().find(|n| n.has_tag_name((w, "pPr"))).unwrap();
    let nodes: Vec<_> = pr
        .children()
        .filter(|n| n.is_element())
        .map(|n| n.tag_name().name())
        .collect();
    assert_eq!(nodes, ["numPr", "sectPr"]);
    let breaks: Vec<_> = end
        .descendants()
        .filter(|n| n.has_tag_name((w, "br")))
        .map(|n| n.attribute((w, "type")))
        .collect();
    assert_eq!(breaks, [Some("page"), Some("column"), None]);
    let last = body.last_element_child().unwrap();
    assert!(last.has_tag_name((w, "sectPr")));
    let headers: Vec<_> = last
        .children()
        .filter(|n| n.has_tag_name((w, "headerReference")))
        .map(|n| n.attribute((w, "type")))
        .collect();
    assert_eq!(headers, [Some("even")]);
    let link = pr
        .descendants()
        .find(|n| {
            n.has_tag_name((w, "headerReference")) && n.attribute((w, "type")) == Some("default")
        })
        .unwrap()
        .attribute((r, "id"))
        .unwrap();
    let rels = roxmltree::Document::parse(part(package, "word/_rels/document.xml.rels")?).unwrap();
    let header = rels
        .descendants()
        .find(|n| n.attribute("Id") == Some(link))
        .unwrap();
    let target = header.attribute("Target").unwrap().trim_start_matches('/');
    let data = roxmltree::Document::parse(part(package, target)?).unwrap();
    let fields: Vec<_> = data
        .descendants()
        .filter(|n| n.has_tag_name((w, "fldSimple")))
        .map(|n| n.attribute((w, "instr")).unwrap().trim())
        .collect();
    assert_eq!(fields, ["PAGE", "NUMPAGES"]);
    let kind = format!("{r}/numbering");
    let numbering = rels
        .descendants()
        .find(|n| n.attribute("Type") == Some(kind.as_str()))
        .unwrap();
    let path = numbering
        .attribute("Target")
        .unwrap()
        .trim_start_matches('/');
    Ok((&xml[last.range()], package.part(path)?))
}

#[test]
fn linked_page_fields_and_list_counters_survive_section_edits_and_undo() -> Result<()> {
    for class in CLASSES {
        for start in [
            SectionBreak::Continuous,
            SectionBreak::OddPage,
            SectionBreak::EvenPage,
        ] {
            let (bytes, combined) = edit_both_sections(class, start)?;
            let (source, document) = Package::open(&bytes)?;
            let initial = document.snapshot()?;
            check_combined(&initial, &combined, "A", "III")?;
            let linked = linked_parts(&source, class)?;

            let first = initial.model().order()[0];
            let mut props = initial.model().paragraph_properties(first)?.clone();
            let section = props.section.as_mut().unwrap();
            section.header.odd = Some(page_header("B"));
            section.number_start = Some(9);
            let updated = document.edit(initial.version(), |tx| {
                tx.set_paragraph_properties(first, props)
            })?;
            let (changed, reopened) = Package::open(&source.encode(&updated)?)?;
            check_combined(&reopened.snapshot()?, &updated, "B", "IX")?;
            assert_eq!(linked_parts(&changed, class)?, linked);

            let undone = document.undo(updated.version())?;
            let (copy, restored) = Package::open(&source.encode(&undone)?)?;
            check_combined(&restored.snapshot()?, &combined, "A", "III")?;
            assert_eq!(copy.parts().len(), source.parts().len());
            for entry in source.parts() {
                assert_eq!(
                    copy.part(entry.name)?,
                    source.part(entry.name)?,
                    "{}",
                    entry.name
                );
            }
        }
    }
    Ok(())
}

#[test]
fn the_page_setup_stays_when_the_first_paragraph_goes_moves_or_gets_another_before_it() -> Result<()>
{
    type Edit = fn(&mut Transaction<'_>, &[ObjectId]) -> std::result::Result<(), ModelError>;
    let (a, b) = (first(), second(SectionBreak::OddPage));
    let cases: [(&str, Edit, Vec<Option<&Section>>); 6] = [
        (
            "NABCD",
            |tx, _| {
                let new = tx.insert(Object::Paragraph("N".into()))?;
                tx.move_to(new, 0)
            },
            vec![Some(&a), None, None, Some(&b), None],
        ),
        (
            "BCD",
            |tx, ids| tx.remove(ids[0]).map(drop),
            vec![Some(&a), Some(&b), None],
        ),
        (
            "ABD",
            |tx, ids| tx.remove(ids[2]).map(drop),
            vec![Some(&a), None, Some(&b)],
        ),
        (
            "ABC",
            |tx, ids| tx.remove(ids[3]).map(drop),
            vec![Some(&a), None, Some(&b)],
        ),
        (
            "ABDC",
            |tx, ids| tx.move_to(ids[2], 3),
            vec![Some(&a), None, Some(&b), None],
        ),
        (
            "ABDC",
            |tx, ids| tx.move_to(ids[3], 2),
            vec![Some(&a), None, None, Some(&b)],
        ),
    ];
    for class in CLASSES {
        let bytes = create(class, &a, &b)?;
        for (text, edit, expected) in &cases {
            let mut session = Session::default();
            let id = session.open_bytes(&bytes)?;
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            let ids = before.model().order().to_vec();
            let edited = doc.edit(before.version(), |tx| edit(tx, &ids))?;
            let saved = session.encode(&edited, SaveTarget::NewFile)?;
            let (_, again) = Package::open(&saved)?;
            for snapshot in [&edited, &again.snapshot()?] {
                let model = snapshot.model();
                assert_eq!(model.order().len(), expected.len(), "{text}");
                for (index, wanted) in expected.iter().enumerate() {
                    assert_eq!(section(snapshot, index)?, *wanted, "{text} {index}");
                    assert_eq!(
                        model.object(model.order()[index])?,
                        &Object::Paragraph(text[index..index + 1].to_owned())
                    );
                }
            }
            let restored = doc.undo(edited.version())?;
            assert_eq!(section(&restored, 0)?, Some(&a));
            assert_eq!(section(&restored, 2)?, Some(&b));
        }
    }
    Ok(())
}

/// The settings of the second section, and the headers it took from the first.
fn joined(a: &Section, b: &Section) -> Section {
    let take = |own: &HeaderFooter, before: &HeaderFooter| HeaderFooter {
        odd: own.odd.clone().or_else(|| before.odd.clone()),
        even: own.even.clone().or_else(|| before.even.clone()),
        first: own.first.clone().or_else(|| before.first.clone()),
    };
    Section {
        header: take(&b.header, &a.header),
        footer: take(&b.footer, &a.footer),
        ..b.clone()
    }
}

#[test]
fn a_section_stays_with_its_text_and_joins_the_next_one_when_its_break_goes() -> Result<()> {
    let a = first();
    let b = second(SectionBreak::OddPage);
    let both = joined(&a, &b);
    type Case<'a> = (&'a [usize], &'a str, Vec<Option<&'a Section>>);
    let cases: [Case<'_>; 6] = [
        (&[0], "BCD", vec![Some(&a), Some(&b), None]),
        (&[1], "ACD", vec![Some(&both), None, None]),
        (&[2], "ABD", vec![Some(&a), None, Some(&b)]),
        (&[3], "ABC", vec![Some(&a), None, Some(&b)]),
        (&[2, 3], "AB", vec![Some(&a), None]),
        (&[0, 1], "CD", vec![Some(&both), None]),
    ];
    for class in CLASSES {
        let bytes = create(class, &a, &b)?;
        for (gone, text, expected) in &cases {
            let mut session = Session::default();
            let id = session.open_bytes(&bytes)?;
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            let order = before.model().order().to_vec();
            let edited = doc.edit(before.version(), |tx| {
                gone.iter().try_for_each(|&i| tx.remove(order[i]).map(drop))
            })?;
            let saved = session.encode(&edited, SaveTarget::NewFile)?;
            let (package, again) = Package::open(&saved)?;
            for snapshot in [&edited, &again.snapshot()?] {
                let model = snapshot.model();
                assert_eq!(model.order().len(), expected.len());
                for (index, section_of) in expected.iter().enumerate() {
                    assert_eq!(section(snapshot, index)?, *section_of, "{text} {index}");
                    assert_eq!(
                        model.object(model.order()[index])?,
                        &Object::Paragraph(text[index..index + 1].to_owned())
                    );
                }
            }
            let markers = part(&package, "word/document.xml")?
                .matches("<w:sectPr")
                .count();
            assert_eq!(markers, expected.iter().flatten().count());
            let restored = doc.undo(edited.version())?;
            assert_eq!(section(&restored, 0)?, Some(&a));
            assert_eq!(section(&restored, 2)?, Some(&b));
        }
    }
    Ok(())
}

#[test]
fn a_header_that_changes_its_section_keeps_what_only_its_part_holds() -> Result<()> {
    let (a, b) = (first(), second(SectionBreak::NextPage));
    let class = Conformance::Transitional;
    let bytes = create(class, &a, &b)?;
    let (package, _) = Package::open(&bytes)?;
    let reference = |xml: &str| {
        let tree = roxmltree::Document::parse(xml).unwrap();
        let (w, r) = namespaces(class);
        tree.descendants()
            .filter(|n| n.has_tag_name((w, "headerReference")))
            .filter(|n| n.attribute((w, "type")) == Some("default"))
            .map(|n| n.attribute((r, "id")).unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let main = "word/document.xml";
    let original = reference(part(&package, main)?);
    assert_eq!(original.len(), 1);
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let doc = session.document(id)?;
    let before = doc.snapshot()?;
    let last = before.model().order()[1];
    let edited = doc.edit(before.version(), |tx| tx.remove(last).map(drop))?;
    let saved = session.encode(&edited, SaveTarget::NewFile)?;
    let (package, _) = Package::open(&saved)?;
    assert_eq!(reference(part(&package, main)?), original);
    Ok(())
}

fn switches(snapshot: &Snapshot) -> Vec<(bool, bool)> {
    let model = snapshot.model();
    let sections = model.order().iter().filter_map(|&id| {
        let properties = model.paragraph_properties(id).unwrap();
        properties.section.as_deref()
    });
    sections
        .map(|section| (section.page.mirror, section.different_even))
        .collect()
}

/// Word 16.0.20625: mirrored margins and headers of even pages are switches of the document. Whoever changes one
/// in a section changes it in all, a new section has them as the others do, and one undo takes them back.
#[test]
fn mirrored_margins_and_even_pages_hold_for_all_sections_of_a_word_file() -> Result<()> {
    let word = [Conformance::Strict, Conformance::Transitional].map(FileFormat::Docx);
    let odt = FileFormat::Odt(eoc::OdfVersion::V1_4);
    for format in word.into_iter().chain([odt]) {
        let shared = format != odt;
        let (package, doc) = Package::create(format)?;
        let start = doc.snapshot()?;
        let (mut ids, mut state) = (vec![start.model().order()[0]], start);
        state = doc.edit(state.version(), |tx| {
            tx.replace(ids[0], Object::Paragraph("A".into()))?;
            tx.set_paragraph_properties(ids[0], properties(&Section::default()))?;
            for text in ["B", "C"] {
                ids.push(tx.insert(Object::Paragraph(text.into()))?);
            }
            Ok(())
        })?;
        let expect = |state: &Snapshot, wanted: &[(bool, bool)]| -> Result<()> {
            assert_eq!(switches(state), wanted, "{format:?}");
            let (_, again) = Package::open(&package.encode(state)?)?;
            assert_eq!(switches(&again.snapshot()?), wanted, "{format:?} reopened");
            Ok(())
        };
        // Only the new section asks for mirrored margins.
        let mut second = Section::default();
        second.page.mirror = true;
        let with = doc.edit(state.version(), |tx| {
            tx.set_paragraph_properties(ids[1], properties(&second))
        })?;
        expect(&with, &[(shared, false), (true, false)])?;
        // Another one states nothing about it.
        let third = Section::default();
        let all = doc.edit(with.version(), |tx| {
            tx.set_paragraph_properties(ids[2], properties(&third))
        })?;
        let last = (shared, false);
        expect(&all, &[(shared, false), (true, false), last])?;
        // Even pages on and mirrored margins off, in the middle one.
        second.page.mirror = false;
        second.different_even = true;
        let changed = doc.edit(all.version(), |tx| {
            tx.set_paragraph_properties(ids[1], properties(&second))
        })?;
        let other = (false, shared);
        assert_eq!(switches(&changed), [other, (false, true), other]);
        if shared {
            expect(&changed, &[(false, true); 3])?;
        }
        let back = doc.undo(changed.version())?;
        assert_eq!(switches(&back), switches(&all));
    }
    Ok(())
}
