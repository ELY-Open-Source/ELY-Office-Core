use std::io::{Cursor, Write};

use eoc::model::{
    CharacterStyle, DiagnosticKind, EditTarget, Format, Location, Object, Script, Snapshot,
    TextFormat,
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
const SHARED: &str = r##"<s:style s:name="T" s:family="text" s:parent-style-name="K"><s:text-properties f:font-weight="normal" f:background-color="#FFFF00" s:text-position="super" s:text-underline-style="solid"/></s:style>"##;
const UNTOUCHED: &str = r#"<t:p t:style-name='P'><t:span t:style-name='T'>&#67;</t:span></t:p>"#;

fn sample(version: OdfVersion) -> Result<Vec<u8>> {
    let styles = r##"<s:style s:name="Q" s:family="paragraph"><s:text-properties f:font-weight="bold"/></s:style>
          <s:style s:name="K" s:family="text"><s:text-properties f:font-style="italic"/></s:style>
          <s:style s:name="L" s:family="text"><s:text-properties f:color="#0A0B0C"/></s:style>"##;
    let automatic = format!(
        r#"<s:style s:name="P" s:family="paragraph" s:parent-style-name="Q">
        <s:paragraph-properties f:margin-left="6pt" f:text-align="center"/></s:style>{SHARED}"#
    );
    let body = format!(
        r#"<t:p t:style-name="P">A<t:span t:style-name="T">&#x4E2D;&amp;B<t:s t:c="2"/>C</t:span><t:span t:style-name="L">D</t:span></t:p>{UNTOUCHED}"#
    );
    fixture(version, "", styles, &automatic, &body)
}

fn fixture(
    version: OdfVersion,
    faces: &str,
    styles: &str,
    automatic: &str,
    body: &str,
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
    let sheet = format!(
        r##"<o:document-styles xmlns:o="{OFFICE}" xmlns:s="{STYLE}" xmlns:f="{FO}" o:version="{v}">
        {faces}<o:styles>{styles}</o:styles>
    </o:document-styles>"##
    );
    let content = format!(
        r#"<o:document-content xmlns:o="{OFFICE}" xmlns:s="{STYLE}" xmlns:t="{TEXT}" xmlns:f="{FO}"{extension} o:version="{v}">
        <o:automatic-styles>{automatic}</o:automatic-styles>
        <o:body><o:text>{body}</o:text></o:body>
    </o:document-content>"#
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in [
        ("mimetype", MIME),
        ("META-INF/manifest.xml", &manifest),
        ("content.xml", &content),
        ("styles.xml", &sheet),
    ] {
        zip.start_file(
            name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )?;
        zip.write_all(data.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

fn family(name: &str) -> Format {
    Format {
        font_family: Some(name.into()),
        ..Format::default()
    }
}

fn layout(snapshot: &Snapshot, index: usize) -> Result<Vec<TextFormat>> {
    let model = snapshot.model();
    Ok(model.layout_formats(EditTarget::Object(model.order()[index]))?)
}

#[test]
fn font_face_aliases_follow_direct_and_named_edits_without_stale_source_diagnostics() -> Result<()>
{
    let faces = r#"<o:font-face-decls xmlns:v="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0">
        <s:font-face s:name="F" v:font-family="'A'"/>
        <s:font-face s:name="G" v:font-family="'B'"/>
    </o:font-face-decls>"#;
    let styles = r#"<s:style s:name="Q" s:family="paragraph"><s:text-properties s:font-name="F"/></s:style>
        <s:style s:name="K" s:family="text"><s:text-properties s:font-name="F"/></s:style>"#;
    let automatic = r#"<s:style s:name="T" s:family="text" s:parent-style-name="K"><s:text-properties s:font-name="F"/></s:style>
        <s:style s:name="M" s:family="text"><s:text-properties s:font-name="F" s:font-name-asian="G" f:font-weight="bold"/></s:style>
        <s:style s:name="E" s:family="text"><s:text-properties s:font-name-asian="F"/></s:style>"#;
    let body = r#"<t:p t:style-name="Q">A<t:span t:style-name="K">B</t:span><t:span t:style-name="T">C</t:span>D</t:p>
        <t:p><t:span t:style-name="M">A中</t:span></t:p>
        <t:p t:style-name="Q">A<t:span t:style-name="E">中</t:span>B</t:p>"#;
    for version in VERSIONS {
        let input = fixture(version, faces, styles, automatic, body)?;
        let (package, doc) = Package::open(&input)?;
        let base = doc.snapshot()?;
        let model = base.model();
        let first = model.order()[0];
        let second = model.order()[1];
        assert_eq!(
            model.text_formats(first)?,
            &[TextFormat {
                bytes: 2..3,
                format: family("A")
            }]
        );
        assert_eq!(
            layout(&base, 0)?,
            [TextFormat {
                bytes: 0..4,
                format: family("A")
            }]
        );
        assert_eq!(
            layout(&base, 2)?,
            [TextFormat {
                bytes: 0..5,
                format: family("A")
            }]
        );
        let q = model.style_by_key("Q").unwrap();
        let k = model.style_by_key("K").unwrap();
        let mut paragraph = model.style(q)?.clone();
        paragraph.format = family("D");
        let mut character = model.style(k)?.clone();
        character.format = family("C");
        let changed = doc.edit(base.version(), |tx| {
            tx.set_text_format(first, 2..3, Format::default())?;
            tx.set_text_format(second, 0..4, Format::default())?;
            tx.update_style(q, paragraph)?;
            tx.update_style(k, character)
        })?;
        assert_eq!(
            layout(&changed, 0)?,
            [
                TextFormat {
                    bytes: 0..1,
                    format: family("D")
                },
                TextFormat {
                    bytes: 1..3,
                    format: family("C")
                },
                TextFormat {
                    bytes: 3..4,
                    format: family("D")
                },
            ]
        );
        assert_eq!(
            layout(&changed, 1)?,
            [
                TextFormat {
                    bytes: 0..1,
                    format: family("A")
                },
                TextFormat {
                    bytes: 1..4,
                    format: family("B")
                },
            ]
        );
        assert_eq!(
            layout(&changed, 2)?,
            [
                TextFormat {
                    bytes: 0..1,
                    format: family("D")
                },
                TextFormat {
                    bytes: 1..4,
                    format: family("A")
                },
                TextFormat {
                    bytes: 4..5,
                    format: family("D")
                },
            ]
        );
        assert!(!changed.diagnostics(&Default::default())?.iter().any(|d| {
            d.kind == DiagnosticKind::MissingFont
                && matches!(&d.location, Location::Text { object, family, .. }
                if *object == first && family.as_ref()=="A")
        }));
        let (_, reopened) = Package::open(&package.encode(&changed)?)?;
        let after = reopened.snapshot()?;
        for index in 0..3 {
            assert_eq!(layout(&after, index)?, layout(&changed, index)?);
            assert!(
                after
                    .model()
                    .text_formats(after.model().order()[index])?
                    .is_empty()
            );
        }
        let undone = doc.undo(changed.version())?;
        for index in 0..3 {
            assert_eq!(layout(&base, index)?, layout(&undone, index)?);
        }
    }
    Ok(())
}

#[test]
fn clearing_a_reopened_uniform_override_restores_the_source_western_and_east_asian_faces()
-> Result<()> {
    let automatic = r#"<s:style s:name="M" s:family="text"><s:text-properties f:font-family="A" s:font-family-asian="B"/></s:style>"#;
    let body = r#"<t:p><t:span t:style-name="M">A&#x4E2D;</t:span></t:p>"#;
    let source = [
        TextFormat {
            bytes: 0..1,
            format: family("A"),
        },
        TextFormat {
            bytes: 1..4,
            format: family("B"),
        },
    ];
    for version in VERSIONS {
        let input = fixture(version, "", "", automatic, body)?;
        let (package, doc) = Package::open(&input)?;
        let base = doc.snapshot()?;
        let p = base.model().order()[0];
        assert_eq!(layout(&base, 0)?, source);
        let changed = doc.edit(base.version(), |tx| {
            tx.set_text_format(p, 0..4, family("C"))
        })?;
        assert_eq!(
            layout(&changed, 0)?,
            [TextFormat {
                bytes: 0..4,
                format: family("C")
            }]
        );
        let (copy, doc) = Package::open(&package.encode(&changed)?)?;
        let reopened = doc.snapshot()?;
        assert_eq!(layout(&reopened, 0)?, layout(&changed, 0)?);
        let p = reopened.model().order()[0];
        let cleared = doc.edit(reopened.version(), |tx| {
            tx.set_text_format(p, 0..4, Format::default())
        })?;
        assert_eq!(layout(&cleared, 0)?, source);
        let (copy, doc) = Package::open(&copy.encode(&cleared)?)?;
        assert_eq!(layout(&doc.snapshot()?, 0)?, source);
        let content = str::from_utf8(copy.part("content.xml")?).unwrap();
        assert!(content.contains(automatic));
        assert!(content.contains("&#x4E2D;"));
    }
    Ok(())
}

fn original() -> Format {
    Format {
        bold: Some(false),
        script: Some(Script::Superscript),
        highlight_rgb: Some([255, 255, 0]),
        ..Format::default()
    }
}

fn check(
    snapshot: &Snapshot,
    direct: &[TextFormat],
    named: &[(std::ops::Range<usize>, &str)],
) -> Result<()> {
    let model = snapshot.model();
    assert_eq!(model.order().len(), 2);
    let first = model.order()[0];
    let second = model.order()[1];
    assert_eq!(model.object(first)?, &Object::Paragraph("A中&B  CD".into()));
    assert_eq!(model.object(second)?, &Object::Paragraph("C".into()));
    assert_eq!(model.text_formats(first)?, direct);
    assert_eq!(
        model.text_formats(second)?,
        &[TextFormat {
            bytes: 0..1,
            format: original()
        }]
    );
    let style = |key| model.style_by_key(key).ok_or(Error::InvalidPackage);
    assert_eq!(model.object_style(first)?, Some(style("Q")?));
    assert_eq!(model.paragraph_properties(first)?.flow.start, Some(120));
    assert_eq!(model.resolve_style(style("K")?)?.italic, Some(true));
    assert_eq!(
        model.resolve_style(style("L")?)?.color_rgb,
        Some([10, 11, 12])
    );
    let spans = &model.paragraph_properties(first)?.characters;
    assert_eq!(spans.len(), named.len());
    for (span, (range, name)) in spans.iter().zip(named) {
        assert_eq!(&span.bytes, range);
        assert_eq!(span.style, style(name)?);
    }
    assert_eq!(
        model.paragraph_properties(second)?.characters,
        [CharacterStyle {
            bytes: 0..1,
            style: style("K")?
        }]
    );
    Ok(())
}

#[test]
fn partial_override_clear_undo_and_reopen_keep_named_parents_entities_and_shared_style()
-> Result<()> {
    let named = [(1..9, "K"), (9..10, "L")];
    let start = [TextFormat {
        bytes: 1..9,
        format: original(),
    }];
    let replacement = Format {
        bold: Some(true),
        script: Some(Script::Subscript),
        highlight_rgb: Some([30, 40, 50]),
        ..Format::default()
    };
    let expected = [
        TextFormat {
            bytes: 1..4,
            format: replacement.clone(),
        },
        TextFormat {
            bytes: 5..9,
            format: original(),
        },
    ];
    for version in VERSIONS {
        let mut session = Session::default();
        let id = session.open_bytes(&sample(version)?)?;
        assert_eq!(
            session.input(id)?,
            Input::Document(FileFormat::Odt(version))
        );
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        check(&base, &start, &named)?;
        let p = base.model().order()[0];
        let edited = doc.edit(base.version(), |tx| {
            tx.set_text_format(p, 1..4, replacement.clone())?;
            tx.set_text_format(p, 4..5, Format::default())
        })?;
        check(&edited, &expected, &named)?;
        let undone = doc.undo(edited.version())?;
        check(&undone, &start, &named)?;
        let (unchanged, _) = Package::open(&session.encode(&undone, SaveTarget::NewFile)?)?;
        assert_eq!(
            unchanged.part("content.xml")?,
            session.part(id, "content.xml")?
        );
        let restored = doc.redo(undone.version())?;
        let (saved, doc) = Package::open(&session.encode(&restored, SaveTarget::NewFile)?)?;
        assert_eq!(saved.part("styles.xml")?, session.part(id, "styles.xml")?);
        let source = str::from_utf8(saved.part("content.xml")?).unwrap();
        for raw in [SHARED, UNTOUCHED, "&#x4E2D;", "&amp;", r#"<t:s t:c="2"/>"#] {
            assert!(source.contains(raw));
        }
        let tree = roxmltree::Document::parse(source).unwrap();
        assert!(
            tree.descendants()
                .any(|n| n.attribute((STYLE, "text-position")) == Some("sub")
                    && n.attribute((FO, "background-color")) == Some("#1E2832"))
        );
        assert_eq!(
            tree.descendants()
                .filter(|n| n.attribute((STYLE, "text-underline-style")) == Some("solid"))
                .count(),
            2
        );
        let current = doc.snapshot()?;
        check(&current, &expected, &named)?;
        let p = current.model().order()[0];
        let cleared = doc.edit(current.version(), |tx| {
            tx.set_text_format(p, 1..9, Format::default())
        })?;
        let (copy, reopened) = Package::open(&saved.encode(&cleared)?)?;
        check(&reopened.snapshot()?, &[], &named)?;
        assert_eq!(copy.part("styles.xml")?, saved.part("styles.xml")?);
        assert!(
            str::from_utf8(copy.part("content.xml")?)
                .unwrap()
                .contains(UNTOUCHED)
        );
    }
    Ok(())
}

#[test]
fn changing_the_named_character_style_and_clearing_its_local_override_together_is_lossless()
-> Result<()> {
    for version in VERSIONS {
        let (package, doc) = Package::open(&sample(version)?)?;
        let base = doc.snapshot()?;
        let first = base.model().order()[0];
        let k = base.model().style_by_key("K").unwrap();
        let l = base.model().style_by_key("L").unwrap();
        let mut props = base.model().paragraph_properties(first)?.clone();
        props.characters = vec![
            CharacterStyle {
                bytes: 1..4,
                style: k,
            },
            CharacterStyle {
                bytes: 4..6,
                style: l,
            },
            CharacterStyle {
                bytes: 6..9,
                style: k,
            },
            CharacterStyle {
                bytes: 9..10,
                style: l,
            },
        ];
        let edited = doc.edit(base.version(), |tx| {
            tx.set_paragraph_properties(first, props)?;
            tx.set_text_format(first, 4..6, Format::default())
        })?;
        let (saved, doc) = Package::open(&package.encode(&edited)?)?;
        assert_eq!(saved.part("styles.xml")?, package.part("styles.xml")?);
        let source = str::from_utf8(saved.part("content.xml")?).unwrap();
        assert!(source.contains(UNTOUCHED));
        assert!(source.contains("&#x4E2D;"));
        check(
            &doc.snapshot()?,
            &[
                TextFormat {
                    bytes: 1..4,
                    format: original(),
                },
                TextFormat {
                    bytes: 6..9,
                    format: original(),
                },
            ],
            &[(1..4, "K"), (4..6, "L"), (6..9, "K"), (9..10, "L")],
        )?;
    }
    Ok(())
}
