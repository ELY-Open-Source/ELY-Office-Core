use std::io::{Cursor, Write};
use std::num::NonZeroU32;

use eoc::model::{
    Alignment, CharacterStyle, Column, EditTarget, Field, Format, HeaderFooter, HeaderRun,
    NumberFormat, Object, Orientation, Page, ParagraphFlow, ParagraphFormat, ParagraphProperties,
    Script, Section, SectionBreak, Snapshot, TextFormat,
};
use eoc::{FileFormat, Input, OdfVersion, SaveTarget, Session};
use eoc_io::{Error, Package, Result};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];
const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
const FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";
const MANIFEST: &str = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";
const MIME: &str = "application/vnd.oasis.opendocument.text";

fn report() -> Section {
    Section {
        footer: HeaderFooter {
            odd: Some(vec![HeaderRun::Field(Field::Page)]),
            ..HeaderFooter::default()
        },
        ..Section::default()
    }
}

fn section(snapshot: &Snapshot, index: usize) -> Result<Option<&Section>> {
    let model = snapshot.model();
    Ok(model
        .paragraph_properties(model.order()[index])?
        .section
        .as_deref())
}

fn properties(value: Section) -> ParagraphProperties {
    ParagraphProperties {
        section: Some(Box::new(value)),
        ..ParagraphProperties::default()
    }
}

fn part<'a>(package: &'a Package, path: &str) -> Result<roxmltree::Document<'a>> {
    let xml = str::from_utf8(package.part(path)?).map_err(|_| Error::InvalidXml)?;
    roxmltree::Document::parse(xml).map_err(|_| Error::InvalidXml)
}

fn referenced<'a, 'i>(
    xml: &'a roxmltree::Document<'i>,
    tag: &str,
    key: Option<&str>,
) -> Result<roxmltree::Node<'a, 'i>> {
    let name = key.ok_or(Error::InvalidPackage)?;
    xml.descendants()
        .find(|n| n.has_tag_name((STYLE, tag)) && n.attribute((STYLE, "name")) == Some(name))
        .ok_or(Error::InvalidPackage)
}

fn sample(version: OdfVersion, a: Section, b: Option<Section>) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(FileFormat::Odt(version))?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let first = base.model().order()[0];
    let edited = doc.edit(base.version(), |tx| {
        tx.replace(first, Object::Paragraph("A".into()))?;
        tx.set_paragraph_format(
            first,
            ParagraphFormat {
                alignment: Some(Alignment::Center),
                ..ParagraphFormat::default()
            },
        )?;
        tx.set_paragraph_properties(
            first,
            ParagraphProperties {
                flow: ParagraphFlow {
                    after: Some(240),
                    keep_next: Some(true),
                    widow_control: Some(true),
                    ..ParagraphFlow::default()
                },
                ..properties(a)
            },
        )?;
        tx.set_text_format(
            first,
            0..1,
            Format {
                bold: Some(true),
                font_size_hundredths_pt: NonZeroU32::new(2200),
                ..Format::default()
            },
        )?;
        tx.insert(Object::Paragraph("B".into()))?;
        let next = tx.insert(Object::Paragraph("C".into()))?;
        if let Some(section) = b {
            tx.set_paragraph_properties(next, properties(section))?;
        }
        Ok(())
    })?;
    session.encode(&edited, SaveTarget::NewFile)
}

#[test]
fn report_page_footer_and_title_style_survive_reopen_and_page_number_edit() -> Result<()> {
    for version in VERSIONS {
        let bytes = sample(version, report(), None)?;
        let (package, doc) = Package::open(&bytes)?;
        assert_eq!(package.input(), Input::Document(FileFormat::Odt(version)));
        let current = doc.snapshot()?;
        assert_eq!(section(&current, 0)?, Some(&report()));
        assert_eq!(section(&current, 1)?, None);
        assert_eq!(section(&current, 2)?, None);
        let first = current.model().order()[0];
        let props = current.model().paragraph_properties(first)?;
        assert_eq!(props.flow.after, Some(240));
        assert_eq!(props.flow.keep_next, Some(true));
        assert_eq!(props.flow.widow_control, Some(true));
        assert_eq!(
            current.model().paragraph_format(first)?.alignment,
            Some(Alignment::Center)
        );
        assert_eq!(
            current.model().text_formats(first)?[0].format.bold,
            Some(true)
        );
        let manifest = part(&package, "META-INF/manifest.xml")?;
        let entries: Vec<_> = manifest
            .descendants()
            .filter(|n| n.attribute((MANIFEST, "full-path")) == Some("styles.xml"))
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].attribute((MANIFEST, "media-type")),
            Some("text/xml")
        );
        let content = part(&package, "content.xml")?;
        let sheet = part(&package, "styles.xml")?;
        let paragraph = content
            .descendants()
            .find(|n| n.has_tag_name((TEXT, "p")))
            .unwrap();
        let selected = referenced(&content, "style", paragraph.attribute((TEXT, "style-name")))?;
        let page = referenced(
            &sheet,
            "master-page",
            selected.attribute((STYLE, "master-page-name")),
        )?;
        assert!(page.descendants().any(|n| {
            n.has_tag_name((TEXT, "page-number"))
                && n.ancestors()
                    .any(|parent| parent.has_tag_name((STYLE, "footer")))
        }));
        let mut revised = props.clone();
        let page = revised.section.as_mut().unwrap();
        page.number_start = Some(12);
        page.number_format = NumberFormat::LowerRoman;
        page.footer.odd.as_mut().unwrap().extend([
            HeaderRun::Text("/".into()),
            HeaderRun::Field(Field::NumPages),
        ]);
        let edited = doc.edit(current.version(), |tx| {
            tx.set_paragraph_properties(first, revised.clone())
        })?;
        let output = package.encode(&edited)?;
        let (saved, reopened) = Package::open(&output)?;
        let next = reopened.snapshot()?;
        let p = next.model().order()[0];
        assert_eq!(next.model().paragraph_properties(p)?, &revised);
        assert_eq!(
            next.model().paragraph_format(p)?,
            current.model().paragraph_format(first)?
        );
        assert_eq!(
            next.model().text_formats(p)?,
            current.model().text_formats(first)?
        );
        assert!(
            part(&saved, "content.xml")?
                .descendants()
                .any(|n| n.attribute((STYLE, "page-number")) == Some("12"))
        );
        assert_eq!(
            part(&saved, "META-INF/manifest.xml")?
                .descendants()
                .filter(|n| n.attribute((MANIFEST, "full-path")) == Some("styles.xml"))
                .count(),
            1
        );
    }
    Ok(())
}

fn custom(version: OdfVersion) -> Section {
    Section {
        page: Page {
            width: 16838,
            height: 11906,
            orientation: Orientation::Landscape,
            top: 1720,
            bottom: 1280,
            left: 944,
            right: 1120,
            header: 380,
            footer: 624,
            mirror: true,
            gutter: if matches!(version, OdfVersion::V1_4 | OdfVersion::V1_4Extended) {
                240
            } else {
                0
            },
        },
        columns: vec![
            Column {
                width: 5930,
                gap_after: 510,
            },
            Column {
                width: 7250,
                gap_after: 0,
            },
        ],
        separator: true,
        number_start: Some(4),
        number_format: NumberFormat::UpperLetter,
        different_first: true,
        different_even: true,
        header: HeaderFooter {
            first: Some(vec![HeaderRun::Field(Field::Date)]),
            even: Some(vec![]),
            odd: Some(vec![
                HeaderRun::Text(" A\tB&<\n".into()),
                HeaderRun::Field(Field::Reference("_A".into())),
            ]),
        },
        footer: HeaderFooter {
            odd: Some(vec![HeaderRun::Field(Field::Page)]),
            first: Some(vec![HeaderRun::Text("1".into())]),
            even: Some(vec![HeaderRun::Field(Field::NumPages)]),
        },
        ..Section::default()
    }
}

#[test]
fn first_even_and_odd_fields_custom_columns_and_progressive_sections() -> Result<()> {
    for version in VERSIONS {
        let first = report();
        let next = custom(version);
        let bytes = sample(version, first.clone(), Some(next.clone()))?;
        let mut session = Session::default();
        let id = session.open_first_bytes(&bytes, 1)?;
        assert_eq!(
            section(&session.document(id)?.snapshot()?, 0)?,
            Some(&first)
        );
        for _ in 0..2 {
            let batch = session.prepare_load(id, 1)?.unwrap();
            session.publish_load(id, batch)?;
        }
        let loaded = session.document(id)?.snapshot()?;
        assert_eq!(section(&loaded, 0)?, Some(&first));
        assert!(section(&loaded, 1)?.is_none());
        assert_eq!(section(&loaded, 2)?, Some(&next));
        let (package, _) = Package::open(&bytes)?;
        let sheet = part(&package, "styles.xml")?;
        assert_eq!(
            sheet
                .descendants()
                .any(|n| n.has_tag_name((STYLE, "header-first"))),
            version != OdfVersion::V1_2
        );
        assert_eq!(
            sheet
                .descendants()
                .any(|n| n.has_attribute((STYLE, "next-style-name"))),
            version == OdfVersion::V1_2
        );
        assert!(
            sheet
                .descendants()
                .any(|n| n.has_tag_name((STYLE, "column-sep")))
        );
        assert_eq!(
            sheet
                .descendants()
                .filter(|n| n.has_tag_name((STYLE, "column")))
                .count(),
            if version == OdfVersion::V1_2 { 4 } else { 2 }
        );
        assert_eq!(
            sheet
                .descendants()
                .any(|n| n.has_attribute((STYLE, "margin-gutter"))),
            next.page.gutter != 0
        );
    }
    Ok(())
}

fn native_package(
    version: OdfVersion,
    automatic: &str,
    body: &str,
    sheet: &str,
) -> Result<Vec<u8>> {
    let v = match version {
        OdfVersion::V1_2 => "1.2",
        OdfVersion::V1_3 => "1.3",
        OdfVersion::V1_4 | OdfVersion::V1_4Extended => "1.4",
    };
    let extension = if version == OdfVersion::V1_4Extended {
        r#" xmlns:loext="urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0""#
    } else {
        ""
    };
    let manifest = format!(
        r#"<m:manifest xmlns:m="{MANIFEST}" m:version="{v}">
        <m:file-entry m:full-path="/" m:media-type="{MIME}" m:version="{v}"/>
        <m:file-entry m:full-path="content.xml" m:media-type="text/xml"/>
        <m:file-entry m:full-path="styles.xml" m:media-type="text/xml"/>
    </m:manifest>"#
    );
    let content = format!(
        r#"<o:document-content xmlns:o="{OFFICE}" xmlns:t="{TEXT}" xmlns:s="{STYLE}" xmlns:f="{FO}"{extension} o:version="{v}">
        <o:automatic-styles>{automatic}</o:automatic-styles>
        <o:body><o:text>{body}</o:text></o:body>
    </o:document-content>"#
    );
    let styles = format!(
        r#"<o:document-styles xmlns:o="{OFFICE}" xmlns:t="{TEXT}" xmlns:s="{STYLE}" xmlns:f="{FO}" o:version="{v}">
        {sheet}
    </o:document-styles>"#
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, value) in [
        ("mimetype", MIME),
        ("META-INF/manifest.xml", &manifest),
        ("content.xml", &content),
        ("styles.xml", &styles),
    ] {
        zip.start_file(
            name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )?;
        zip.write_all(value.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

fn native(page: &str, master: &str) -> Result<Vec<u8>> {
    native_package(
        OdfVersion::V1_3,
        r#"<s:style s:name="P" s:family="paragraph" s:parent-style-name="N">
        <s:paragraph-properties s:page-number="3"/></s:style>"#,
        r#"<t:p t:style-name="P">A</t:p><t:p>B</t:p>"#,
        &format!(
            r#"<o:styles><s:style s:name="N" s:family="paragraph" s:master-page-name="M"/></o:styles>
        <o:automatic-styles><s:page-layout s:name="L">{page}</s:page-layout></o:automatic-styles>
        <o:master-styles>{master}</o:master-styles>"#
        ),
    )
}

#[test]
fn named_style_page_reference_resolves_through_parent_and_preserves_existing_sheet() -> Result<()> {
    let layout = r#"<s:page-layout-properties f:page-width="8.5in" f:page-height="11in" f:margin="1in" s:first-page-number="5"><s:columns f:column-count="2" f:column-gap="0.5in"/></s:page-layout-properties>"#;
    let master = r#"<s:master-page s:name="M" s:page-layout-name="L"><s:footer><t:p><t:page-number>9</t:page-number></t:p></s:footer></s:master-page>"#;
    let bytes = native(layout, master)?;
    let (package, doc) = Package::open(&bytes)?;
    let initial = doc.snapshot()?;
    let item = section(&initial, 0)?.unwrap();
    assert_eq!(item.number_start, Some(3));
    assert_eq!((item.page.width, item.page.height), (12240, 15840));
    assert_eq!(
        item.columns,
        [
            Column {
                width: 4320,
                gap_after: 720
            },
            Column {
                width: 4320,
                gap_after: 0
            }
        ]
    );
    assert_eq!(item.footer, report().footer);
    let id = initial.model().order()[0];
    let mut props = initial.model().paragraph_properties(id)?.clone();
    props.section.as_mut().unwrap().number_start = Some(19);
    let edited = doc.edit(initial.version(), |tx| {
        tx.set_paragraph_properties(id, props.clone())
    })?;
    let (copy, saved) = Package::open(&package.encode(&edited)?)?;
    let root = str::from_utf8(copy.part("styles.xml")?).unwrap();
    assert!(root.contains(layout));
    assert!(root.contains(master));
    assert_eq!(section(&saved.snapshot()?, 0)?, props.section.as_deref());
    assert!(
        Package::open(&native(
            layout,
            &master.replace(r#"s:page-layout-name="L""#, r#"s:page-layout-name="X""#)
        )?)
        .is_err()
    );
    assert!(Package::open(&native(layout, &master.repeat(2))?).is_err());
    Ok(())
}

fn check_mixed(expected: &Snapshot, actual: &Snapshot) -> Result<()> {
    let left = expected.model();
    let right = actual.model();
    assert_eq!(left.order().len(), 3);
    assert_eq!(right.order().len(), 3);
    for (&a, &b) in left.order().iter().zip(right.order()) {
        assert_eq!(left.object(a)?, right.object(b)?);
        assert_eq!(left.paragraph_format(a)?, right.paragraph_format(b)?);
        let mut properties = left.paragraph_properties(a)?.clone();
        for span in &mut properties.characters {
            let style = left.named_style(span.style)?.unwrap();
            let mapped = right.style_by_key(&style.key).unwrap();
            assert_eq!(right.named_style(mapped)?, Some(style));
            assert_eq!(
                left.resolve_style(span.style)?,
                right.resolve_style(mapped)?
            );
            span.style = mapped;
        }
        assert_eq!(&properties, right.paragraph_properties(b)?);
        assert_eq!(left.text_formats(a)?, right.text_formats(b)?);
        assert_eq!(
            left.layout_formats(EditTarget::Object(a))?,
            right.layout_formats(EditTarget::Object(b))?
        );
    }
    let paragraph = right.style_by_key("N").unwrap();
    let character = right.style_by_key("K").unwrap();
    assert_eq!(right.resolve_style(paragraph)?.bold, Some(true));
    assert_eq!(right.resolve_style(character)?.italic, Some(true));
    for (&id, bytes) in right.order().iter().zip([0..1, 1..6]) {
        assert_eq!(right.object_style(id)?, Some(paragraph));
        assert_eq!(
            right.paragraph_properties(id)?.characters,
            [CharacterStyle {
                bytes,
                style: character
            }]
        );
    }
    Ok(())
}

fn check_page_links(
    content: &roxmltree::Document<'_>,
    sheet: &roxmltree::Document<'_>,
) -> Result<()> {
    let paragraphs: Vec<_> = content
        .descendants()
        .filter(|n| n.has_tag_name((TEXT, "p")))
        .collect();
    assert_eq!(paragraphs.len(), 3);
    let style = |index: usize| {
        referenced(
            content,
            "style",
            paragraphs[index].attribute((TEXT, "style-name")),
        )
    };
    assert_eq!(style(0)?.attribute((STYLE, "master-page-name")), Some("U"));
    for (index, kind) in [(1, "page"), (2, "column")] {
        let props = style(index)?
            .children()
            .find(|n| n.has_tag_name((STYLE, "paragraph-properties")))
            .unwrap();
        assert_eq!(props.attribute((FO, "break-before")), Some(kind));
        if index == 1 {
            assert_eq!(props.attribute((STYLE, "page-number")), Some("7"));
            assert_eq!(props.attribute((FO, "text-align")), Some("end"));
        }
    }
    let second = style(1)?;
    assert_eq!(second.attribute((STYLE, "parent-style-name")), Some("N"));
    let page = referenced(
        sheet,
        "master-page",
        second.attribute((STYLE, "master-page-name")),
    )?;
    for (slot, field) in [
        ("header", "date"),
        ("footer", "page-number"),
        ("footer", "page-count"),
    ] {
        let holder = page
            .children()
            .find(|n| n.has_tag_name((STYLE, slot)))
            .unwrap();
        assert!(holder.descendants().any(|n| n.has_tag_name((TEXT, field))));
    }
    let layout = referenced(
        sheet,
        "page-layout",
        page.attribute((STYLE, "page-layout-name")),
    )?;
    let columns = layout
        .descendants()
        .find(|n| n.has_tag_name((STYLE, "columns")))
        .unwrap();
    assert_eq!(columns.attribute((FO, "column-count")), Some("2"));
    assert!(
        columns
            .children()
            .any(|n| n.has_tag_name((STYLE, "column-sep")))
    );
    Ok(())
}

#[test]
fn direct_format_breaks_and_fields_share_one_undo_and_preserve_the_other_page() -> Result<()> {
    let named = r#"<o:styles><s:style s:name="N" s:family="paragraph"><s:text-properties f:font-weight="bold"/></s:style>
        <s:style s:name="K" s:family="text"><s:text-properties f:font-style="italic"/></s:style></o:styles>"#;
    let layout = r#"<s:page-layout s:name="L"><s:page-layout-properties f:page-width="8.5in" f:page-height="11in" f:margin="1in"/></s:page-layout>"#;
    let masters = r#"<s:master-page s:name="U" s:page-layout-name="L"><s:header><t:p>U</t:p></s:header><s:footer><t:p><t:page-number>1</t:page-number></t:p></s:footer></s:master-page>
        <s:master-page s:name="M" s:page-layout-name="L"><s:header><t:p>M</t:p></s:header><s:footer><t:p><t:page-number>3</t:page-number></t:p></s:footer></s:master-page>"#;
    let sheet = format!(
        "{named}<o:automatic-styles>{layout}</o:automatic-styles><o:master-styles>{masters}</o:master-styles>"
    );
    let automatic = r##"<s:style s:name="A" s:family="paragraph" s:parent-style-name="N" s:master-page-name="U"/>
        <s:style s:name="P" s:family="paragraph" s:parent-style-name="N" s:master-page-name="M">
        <s:paragraph-properties s:page-number="3" f:margin-left="12pt" f:text-align="center"/></s:style>
        <s:style s:name="T" s:family="text" s:parent-style-name="K"><s:text-properties f:background-color="#FFFF00" s:text-position="super"/></s:style>"##;
    let first = r#"<t:p t:style-name='A'><t:span t:style-name='T'>&#65;</t:span></t:p>"#;
    let body = format!(
        r#"{first}<t:p t:style-name="P">A<t:span t:style-name="T">&#x4E2D;&amp;B</t:span>C</t:p><t:p>D</t:p>"#
    );
    let original = Format {
        script: Some(Script::Superscript),
        highlight_rgb: Some([255, 255, 0]),
        ..Format::default()
    };
    let replacement = Format {
        bold: Some(false),
        script: Some(Script::Subscript),
        highlight_rgb: Some([30, 40, 50]),
        ..Format::default()
    };
    for version in VERSIONS {
        let mut session = Session::default();
        let id = session.open_bytes(&native_package(version, automatic, &body, &sheet)?)?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let model = base.model();
        let p = model.order()[1];
        let next = model.order()[2];
        assert_eq!(model.object(p)?, &Object::Paragraph("A中&BC".into()));
        assert_eq!(
            model.paragraph_format(p)?.alignment,
            Some(Alignment::Center)
        );
        assert_eq!(
            model.text_formats(p)?,
            [TextFormat {
                bytes: 1..6,
                format: original.clone()
            }]
        );
        let mut props = model.paragraph_properties(p)?.clone();
        assert_eq!(props.flow.start, Some(240));
        props.flow.page_break_before = Some(true);
        let page = props.section.as_mut().unwrap();
        assert_eq!(page.number_start, Some(3));
        assert_eq!(page.header.odd, Some(vec![HeaderRun::Text("M".into())]));
        assert_eq!(page.footer, report().footer);
        page.number_start = Some(7);
        page.columns = vec![
            Column {
                width: 3600,
                gap_after: 720,
            },
            Column {
                width: 5040,
                gap_after: 0,
            },
        ];
        page.separator = true;
        page.header.odd = Some(vec![
            HeaderRun::Text("H".into()),
            HeaderRun::Field(Field::Date),
        ]);
        page.footer.odd = Some(vec![
            HeaderRun::Field(Field::Page),
            HeaderRun::Text("/".into()),
            HeaderRun::Field(Field::NumPages),
        ]);
        let mut following = model.paragraph_properties(next)?.clone();
        following.flow.column_break_before = Some(true);
        let edited = doc.edit(base.version(), |tx| {
            tx.set_text_format(p, 1..4, replacement.clone())?;
            tx.set_text_format(p, 4..5, Format::default())?;
            tx.set_paragraph_format(
                p,
                ParagraphFormat {
                    alignment: Some(Alignment::End),
                    ..ParagraphFormat::default()
                },
            )?;
            tx.set_paragraph_properties(p, props.clone())?;
            tx.set_paragraph_properties(next, following.clone())
        })?;
        assert_eq!(section(&edited, 0)?, section(&base, 0)?);
        assert_eq!(
            edited.model().paragraph_format(p)?.alignment,
            Some(Alignment::End)
        );
        assert_eq!(edited.model().paragraph_properties(p)?, &props);
        assert_eq!(edited.model().paragraph_properties(next)?, &following);
        assert_eq!(
            edited.model().text_formats(p)?,
            [
                TextFormat {
                    bytes: 1..4,
                    format: replacement.clone()
                },
                TextFormat {
                    bytes: 5..6,
                    format: original.clone()
                }
            ]
        );
        let undone = doc.undo(edited.version())?;
        check_mixed(&base, &undone)?;
        let paths = ["content.xml", "styles.xml", "META-INF/manifest.xml"];
        for state in [&base, &undone] {
            let (saved, reopened) = Package::open(&session.encode(state, SaveTarget::NewFile)?)?;
            for path in paths {
                assert_eq!(saved.part(path)?, session.part(id, path)?);
            }
            check_mixed(&base, &reopened.snapshot()?)?;
        }
        let (saved, reopened) = Package::open(&session.encode(&edited, SaveTarget::NewFile)?)?;
        assert_eq!(saved.input(), Input::Document(FileFormat::Odt(version)));
        check_mixed(&edited, &reopened.snapshot()?)?;
        let restored = doc.redo(undone.version())?;
        check_mixed(&edited, &restored)?;
        let (copy, reopened) = Package::open(&session.encode(&restored, SaveTarget::NewFile)?)?;
        check_mixed(&edited, &reopened.snapshot()?)?;
        for path in paths {
            assert_eq!(saved.part(path)?, copy.part(path)?);
        }
        let content = part(&saved, "content.xml")?;
        for raw in [automatic, first, "&#x4E2D;", "&amp;"] {
            assert!(content.input_text().contains(raw));
        }
        let styles = part(&saved, "styles.xml")?;
        for raw in [named, layout, masters] {
            assert!(styles.input_text().contains(raw));
        }
        check_page_links(&content, &styles)?;
        assert_eq!(
            saved.part("META-INF/manifest.xml")?,
            session.part(id, "META-INF/manifest.xml")?
        );
    }
    Ok(())
}

#[test]
fn unrepresentable_breaks_and_version_specific_settings_are_never_silently_removed() {
    for version in VERSIONS {
        for start in [SectionBreak::Continuous, SectionBreak::NextColumn] {
            let section = Section { start, ..report() };
            assert_eq!(sample(version, section, None), Err(Error::Unrepresentable));
        }
    }
    for version in [OdfVersion::V1_2, OdfVersion::V1_3] {
        let mut section = report();
        section.page.gutter = 144;
        assert_eq!(sample(version, section, None), Err(Error::Unrepresentable));
    }
}

#[test]
fn pages_stay_with_their_text_when_the_first_or_last_paragraph_goes() -> Result<()> {
    for version in VERSIONS {
        let a = report();
        let b = Section {
            page: Page {
                width: 9000,
                ..Page::default()
            },
            ..report()
        };
        let bytes = sample(version, a.clone(), Some(b.clone()))?;
        for (gone, expected) in [
            (0, [Some(&a), Some(&b)]),
            (1, [Some(&a), Some(&b)]),
            (2, [Some(&a), None]),
        ] {
            let mut session = Session::default();
            let id = session.open_bytes(&bytes)?;
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            let target = before.model().order()[gone];
            let edited = doc.edit(before.version(), |tx| tx.remove(target).map(drop))?;
            let saved = session.encode(&edited, SaveTarget::NewFile)?;
            let (_, again) = Package::open(&saved)?;
            for snapshot in [&edited, &again.snapshot()?] {
                assert_eq!(section(snapshot, 0)?, expected[0], "{version:?} {gone}");
                assert_eq!(section(snapshot, 1)?, expected[1], "{version:?} {gone}");
            }
        }
    }
    Ok(())
}
