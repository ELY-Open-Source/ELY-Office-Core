use std::io::{Cursor, Write};
use std::num::NonZeroU32;
use std::sync::Arc;

use eoc::model::{
    Alignment, Break, Capability, Format, LineSpacing, ListLevel, ListSuffix, Marker, NumberFormat,
    Numbering, Object, ParagraphFlow, ParagraphFormat, ParagraphProperties, Script, Snapshot,
    TabAlignment, TabLeader, TabStop,
};
use eoc::{
    EditTarget, FileError, FileFormat, Input,
    OdfVersion::{self, V1_2, V1_3, V1_4, V1_4Extended},
    Progress, SaveTarget, Session,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

type Result<T> = std::result::Result<T, FileError>;
const PROFILES: [OdfVersion; 4] = [V1_2, V1_3, V1_4, V1_4Extended];
const CONTENT: &str = "content.xml";
const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
const FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";

fn input(profile: OdfVersion, styles: &str, body: &str) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(FileFormat::Odt(profile))?;
    let content = std::str::from_utf8(session.part(id, CONTENT)?).map_err(|_| FileError::InvalidXml)?
        .replace("<office:body>", &format!(
            r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:f="{FO}">{styles}</office:automatic-styles><office:body>"#
        )).replace("<text:p/>", body);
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

fn reopen(bytes: &[u8], profile: OdfVersion, expected: &Snapshot) -> Result<String> {
    let mut copy = Session::default();
    let id = copy.open_bytes(bytes)?;
    assert_eq!(copy.input(id)?, Input::Document(FileFormat::Odt(profile)));
    let base = copy.document(id)?.snapshot()?;
    let left = expected.model();
    let right = base.model();
    assert_eq!(left.order().len(), right.order().len());
    for (&a, &b) in left.order().iter().zip(right.order()) {
        assert_eq!(left.object(a)?, right.object(b)?);
        assert_eq!(left.text_formats(a)?, right.text_formats(b)?);
        assert_eq!(left.paragraph_format(a)?, right.paragraph_format(b)?);
        assert_eq!(
            left.paragraph_properties(a)?,
            right.paragraph_properties(b)?
        );
    }
    String::from_utf8(copy.part(id, CONTENT)?.to_vec()).map_err(|_| FileError::InvalidXml)
}

fn properties(flow: ParagraphFlow) -> ParagraphProperties {
    ParagraphProperties {
        flow,
        ..Default::default()
    }
}

fn numbered(level: u8, restart: Option<u32>) -> Numbering {
    let level_style = |marker, pattern: &str, indent, suffix| ListLevel {
        tab: None,
        alignment: None,
        format: Default::default(),
        marker,
        pattern: pattern.into(),
        start: 1,
        restart_after: None,
        suffix,
        indent: Some(indent),
        first_line: Some(-360),
    };
    Numbering {
        instance: "EOC".into(),
        levels: Arc::from([
            level_style(
                Marker::Number(NumberFormat::UpperRoman),
                "%1.",
                720,
                ListSuffix::Tab,
            ),
            level_style(
                Marker::Number(NumberFormat::Decimal),
                "%1.%2)",
                1440,
                ListSuffix::Space,
            ),
            level_style(Marker::Bullet, "•", 2160, ListSuffix::Nothing),
        ]),
        level,
        restart,
    }
}

fn flow() -> ParagraphFlow {
    let tabs = [
        (TabAlignment::Start, TabLeader::None),
        (TabAlignment::Center, TabLeader::Dots),
        (TabAlignment::End, TabLeader::Dashes),
        (TabAlignment::Decimal, TabLeader::Line),
        (TabAlignment::Start, TabLeader::Heavy),
        (TabAlignment::Center, TabLeader::MiddleDot),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (alignment, leader))| TabStop {
        position: 360 * (i as i32 + 1),
        alignment,
        leader,
    })
    .collect();
    ParagraphFlow {
        start: Some(721),
        end: Some(240),
        first_line: Some(-361),
        before: Some(123),
        after: Some(245),
        line: Some(LineSpacing::Auto(360)),
        tabs,
        page_break_before: Some(true),
        keep_next: Some(true),
        keep_lines: Some(false),
        widow_control: Some(true),
        ..Default::default()
    }
}

#[test]
fn direct_spans_and_paragraph_flow_survive_reopening_and_partial_clear() -> Result<()> {
    for profile in PROFILES {
        let mut session = Session::default();
        let id = session.create(FileFormat::Odt(profile))?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let p = base.model().order()[0];
        let source = "形式EOC";
        let format = Format {
            bold: Some(true),
            italic: Some(false),
            font_family: Some("EOC".into()),
            font_size_hundredths_pt: NonZeroU32::new(1234),
            color_rgb: Some([0x40, 0x20, 0x10]),
            highlight_rgb: Some([0xff, 0xfe, 0x00]),
            script: Some(Script::Superscript),
            ..Format::default()
        };
        let edited = doc.edit(base.version(), |tx| {
            tx.replace(p, Object::Paragraph(source.into()))?;
            tx.set_text_format(p, 0..source.len(), format.clone())?;
            tx.set_paragraph_format(
                p,
                ParagraphFormat {
                    alignment: Some(Alignment::Justify),
                    ..Default::default()
                },
            )?;
            tx.set_paragraph_properties(p, properties(flow()))?;
            let second = tx.insert(Object::Paragraph("EOC".into()))?;
            tx.set_text_format(
                second,
                0..3,
                Format {
                    script: Some(Script::Subscript),
                    ..Default::default()
                },
            )?;
            tx.set_paragraph_properties(
                second,
                properties(ParagraphFlow {
                    column_break_before: Some(true),
                    line: Some(LineSpacing::AtLeast(401)),
                    widow_control: Some(false),
                    ..Default::default()
                }),
            )?;
            let third = tx.insert(Object::Paragraph("1".into()))?;
            tx.set_text_format(
                third,
                0..1,
                Format {
                    script: Some(Script::Baseline),
                    ..Default::default()
                },
            )?;
            tx.set_paragraph_properties(
                third,
                properties(ParagraphFlow {
                    page_break_before: Some(false),
                    line: Some(LineSpacing::Exact(241)),
                    ..Default::default()
                }),
            )
        })?;
        let bytes = session.encode(&edited, SaveTarget::NewFile)?;
        let xml = reopen(&bytes, profile, &edited)?;
        let tree = roxmltree::Document::parse(&xml).map_err(|_| FileError::InvalidXml)?;
        for (ns, attr, value) in [
            (FO, "margin-left", "36.05pt"),
            (FO, "text-indent", "-18.05pt"),
            (FO, "line-height", "150%"),
            (STYLE, "line-height-at-least", "20.05pt"),
            (FO, "line-height", "12.05pt"),
            (FO, "background-color", "#FFFE00"),
            (STYLE, "text-position", "super"),
            (STYLE, "text-position", "sub"),
            (FO, "break-before", "column"),
            (FO, "break-before", "page"),
        ] {
            assert!(
                tree.descendants()
                    .any(|n| n.attribute((ns, attr)) == Some(value))
            );
        }
        let opened = session.open_bytes(&bytes)?;
        let doc = session.document(opened)?;
        let full = doc.snapshot()?;
        let p = full.model().order()[0];
        let mut changed = full.model().paragraph_properties(p)?.clone();
        changed.flow.line = Some(LineSpacing::AtLeast(321));
        changed.flow.first_line = None;
        changed.flow.tabs.truncate(2);
        let cleared = doc.edit(full.version(), |tx| {
            tx.set_text_format(p, "形".len().."形式".len(), Format::default())?;
            tx.set_paragraph_properties(p, changed)
        })?;
        let updated = session.encode(&cleared, SaveTarget::NewFile)?;
        let patched = reopen(&updated, profile, &cleared)?;
        assert_eq!(patched.matches("style:family=\"text\"").count(), 3);
        let original = doc.undo(cleared.version())?;
        assert_eq!(
            reopen(
                &session.encode(&original, SaveTarget::NewFile)?,
                profile,
                &full
            )?,
            xml
        );
        let redo = doc.redo(original.version())?;
        reopen(
            &session.encode(&redo, SaveTarget::NewFile)?,
            profile,
            &cleared,
        )?;
    }
    Ok(())
}

#[test]
fn nested_lists_continue_across_paragraphs_and_restart_in_a_later_batch() -> Result<()> {
    for profile in PROFILES {
        let mut session = Session::default();
        let id = session.create(FileFormat::Odt(profile))?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let first = base.model().order()[0];
        let numbers = [
            Some(numbered(0, None)),
            Some(numbered(1, Some(4))),
            Some(numbered(2, None)),
            Some(numbered(1, None)),
            None,
            Some(numbered(0, None)),
            Some(numbered(0, Some(9))),
        ];
        let edited = doc.edit(base.version(), |tx| {
            for (i, number) in numbers.iter().enumerate() {
                let value = Object::Paragraph(i.to_string());
                let p = if i == 0 {
                    tx.replace(first, value)?;
                    first
                } else {
                    tx.insert(value)?
                };
                tx.set_paragraph_properties(
                    p,
                    properties(ParagraphFlow {
                        numbering: number.clone(),
                        ..Default::default()
                    }),
                )?;
            }
            Ok(())
        })?;
        let bytes = session.encode(&edited, SaveTarget::NewFile)?;
        let xml = reopen(&bytes, profile, &edited)?;
        let tree = roxmltree::Document::parse(&xml).map_err(|_| FileError::InvalidXml)?;
        assert_eq!(
            tree.descendants()
                .filter(|n| n.has_tag_name((TEXT, "list-style")))
                .count(),
            1
        );
        assert_eq!(
            tree.descendants()
                .filter(|n| n.attribute((TEXT, "continue-list")) == Some("EOC"))
                .count(),
            1
        );
        assert!(
            tree.descendants()
                .any(|n| n.attribute((TEXT, "display-levels")) == Some("2"))
        );
        assert!(
            tree.descendants()
                .any(|n| n.attribute((TEXT, "bullet-char")) == Some("•"))
        );
        let opened = session.open_first_bytes(&bytes, 2)?;
        assert_eq!(
            session.load_progress(opened)?.body,
            Progress {
                loaded: 2,
                total: 7
            }
        );
        let partial = session.document(opened)?.snapshot()?;
        let second = partial.model().order()[1];
        assert_eq!(
            partial.model().paragraph_properties(second)?.flow.numbering,
            numbers[1]
        );
        let batch = session
            .prepare_load(opened, 5)?
            .ok_or(FileError::Incomplete)?;
        session.publish_load(opened, batch)?;
        let doc = session.document(opened)?;
        let full = doc.snapshot()?;
        assert_eq!(full.model().order()[1], second);
        for (&key, number) in full.model().order().iter().zip(numbers) {
            assert_eq!(
                full.model().paragraph_properties(key)?.flow.numbering,
                number
            );
        }
        let changed = doc.edit(full.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(second), &[(0..1, "EOC")])?;
            tx.set_paragraph_properties(
                second,
                properties(ParagraphFlow {
                    numbering: Some(numbered(1, Some(6))),
                    keep_next: Some(true),
                    ..Default::default()
                }),
            )
        })?;
        let next = reopen(
            &session.encode(&changed, SaveTarget::NewFile)?,
            profile,
            &changed,
        )?;
        assert!(next.contains(r#"text:start-value="6""#));
        assert!(!next.contains(r#"text:start-value="4""#));
        assert!(next.contains(r#"text:start-value="9""#));
    }
    Ok(())
}

#[test]
fn existing_lists_and_legacy_numbered_paragraphs_retain_their_original_structure() -> Result<()> {
    let list = r#"<text:list-style s:name="EOC"><text:list-level-style-number text:level="1" s:num-format="a" s:num-suffix="." text:start-value="2"/></text:list-style>"#;
    let para = r#"<s:style s:family="paragraph" s:name="1"><s:paragraph-properties f:margin-left="1in" f:margin-right="2.54cm" f:text-indent="-0.5in" f:line-height="125%" f:keep-with-next="always"/></s:style>"#;
    let text = r##"<s:style s:family="text" s:name="2"><s:text-properties f:font-size="11pt" f:font-weight="bold" f:background-color="#0102aB" s:text-position="sub 58%"/></s:style>"##;
    let styles = format!("{list}{para}{text}");
    let first = r#"<text:list xml:id="EOC1" text:style-name="EOC"><text:list-item><text:p text:style-name="1"><text:span text:style-name="2">&#49;</text:span>2</text:p></text:list-item></text:list>"#;
    let other = r#"<text:list text:continue-numbering="true" text:style-name="EOC"><text:list-item><text:p text:style-name="1">3</text:p></text:list-item></text:list>"#;
    let legacy = r#"<text:numbered-paragraph text:style-name="EOC" text:level="1" text:list-id="EOC3" text:start-value="5"><text:p>4</text:p></text:numbered-paragraph>"#;
    let bytes = input(
        V1_2,
        &styles,
        &format!("{first}<text:p>0</text:p>{other}{legacy}"),
    )?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let &[a, _, b, c] = base.model().order() else {
        return Err(FileError::InvalidPackage);
    };
    let flow = &base.model().paragraph_properties(a)?.flow;
    assert_eq!(
        (flow.start, flow.end, flow.first_line),
        (Some(1440), Some(1440), Some(-720))
    );
    assert_eq!(flow.line, Some(LineSpacing::Auto(300)));
    assert_eq!(flow.keep_next, Some(true));
    assert_eq!(flow, &base.model().paragraph_properties(b)?.flow);
    let sequence = flow.numbering.as_ref().unwrap();
    assert_eq!(sequence.instance, "EOC1");
    assert_eq!(sequence.levels[0].start, 2);
    assert_eq!(
        sequence.levels[0].marker,
        Marker::Number(NumberFormat::LowerLetter)
    );
    let legacy_number = base
        .model()
        .paragraph_properties(c)?
        .flow
        .numbering
        .as_ref()
        .unwrap();
    assert_eq!(legacy_number.instance, "EOC3");
    assert_eq!(legacy_number.restart, Some(5));
    let format = &base.model().text_formats(a)?[0];
    assert_eq!(format.bytes, 0..1);
    assert_eq!(format.format.highlight_rgb, Some([1, 2, 0xab]));
    assert_eq!(format.format.bold, Some(true));
    assert_eq!(format.format.script, Some(Script::Subscript));
    let mut updated = base.model().paragraph_properties(a)?.clone();
    updated.flow.before = Some(240);
    let changed = doc.edit(base.version(), |tx| {
        tx.set_paragraph_properties(a, updated)?;
        tx.set_text_format(
            a,
            1..2,
            Format {
                italic: Some(true),
                ..Default::default()
            },
        )
    })?;
    let xml = reopen(
        &session.encode(&changed, SaveTarget::NewFile)?,
        V1_2,
        &changed,
    )?;
    for exact in [
        styles.as_str(),
        other,
        legacy,
        r#"<text:span text:style-name="2">&#49;</text:span>"#,
    ] {
        assert!(xml.contains(exact));
    }
    assert_eq!(xml.matches(r#"f:margin-right="2.54cm""#).count(), 2);
    Ok(())
}

#[test]
fn conflicting_instances_are_renamed_consistently_without_stealing_a_source_id() -> Result<()> {
    let bytes = input(V1_4, "", r#"<text:p xml:id="EOCList1">0</text:p>"#)?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let mut lower = numbered(0, None);
    Arc::make_mut(&mut lower.levels)[0].marker = Marker::Number(NumberFormat::LowerRoman);
    let edited = doc.edit(base.version(), |tx| {
        for (index, number) in [numbered(0, None), lower.clone(), numbered(0, None), lower]
            .into_iter()
            .enumerate()
        {
            let p = tx.insert(Object::Paragraph(index.to_string()))?;
            tx.set_paragraph_properties(
                p,
                properties(ParagraphFlow {
                    numbering: Some(number),
                    ..Default::default()
                }),
            )?;
        }
        Ok(())
    })?;
    let bytes = session.encode(&edited, SaveTarget::NewFile)?;
    let opened = session.open_bytes(&bytes)?;
    let copy = session.document(opened)?.snapshot()?;
    let mut names = Vec::new();
    for (&before, &after) in edited.model().order()[1..]
        .iter()
        .zip(&copy.model().order()[1..])
    {
        let actual = copy
            .model()
            .paragraph_properties(after)?
            .flow
            .numbering
            .as_ref()
            .unwrap();
        let expected = edited
            .model()
            .paragraph_properties(before)?
            .flow
            .numbering
            .as_ref()
            .unwrap();
        assert_eq!(actual.levels, expected.levels);
        names.push(actual.instance.as_str());
    }
    assert_eq!(names[0], "EOC");
    assert_ne!(names[0], names[1]);
    assert_ne!(names[1], "EOCList1");
    assert_eq!(names[0..2], names[2..4]);
    Ok(())
}

#[test]
fn unsupported_source_properties_and_unrepresentable_overrides_are_not_flattened() -> Result<()> {
    let style = r#"<s:style s:name="EOC" s:family="paragraph"><s:paragraph-properties><s:tab-stops><s:tab-stop s:position="10pt" s:leader-type="double"/></s:tab-stops></s:paragraph-properties></s:style>"#;
    let p = r#"<text:p text:style-name="EOC">1</text:p>"#;
    let bytes = input(
        V1_4,
        style,
        &format!("{p}<text:p>形式<text:line-break/>EOC</text:p>"),
    )?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let &[locked, free] = base.model().order() else {
        return Err(FileError::InvalidPackage);
    };
    assert_eq!(base.model().capability(locked)?, Capability::Preserve);
    let changed = doc.edit(base.version(), |tx| {
        tx.set_text_format(
            free,
            0.."形式".len(),
            Format {
                bold: Some(true),
                ..Default::default()
            },
        )
    })?;
    let written = reopen(
        &session.encode(&changed, SaveTarget::NewFile)?,
        V1_4,
        &changed,
    )?;
    assert!(written.contains(style));
    assert!(written.contains(p));
    let mut current = changed;
    for value in [
        ParagraphProperties {
            breaks: vec![("形式".len(), Break::Page)],
            ..Default::default()
        },
        ParagraphProperties {
            breaks: vec![("形式".len(), Break::Column)],
            ..Default::default()
        },
        properties(ParagraphFlow {
            tabs: vec![TabStop {
                position: 720,
                alignment: TabAlignment::Bar,
                leader: TabLeader::None,
            }],
            ..Default::default()
        }),
        properties(ParagraphFlow {
            numbering: Some(numbered(2, Some(2))),
            ..Default::default()
        }),
    ] {
        let failed = doc.edit(current.version(), |tx| {
            tx.set_paragraph_properties(free, value)
        })?;
        assert_eq!(
            session.encode(&failed, SaveTarget::NewFile),
            Err(FileError::Unrepresentable)
        );
        current = doc.undo(failed.version())?;
        assert_eq!(
            reopen(
                &session.encode(&current, SaveTarget::NewFile)?,
                V1_4,
                &current
            )?,
            written
        );
    }
    Ok(())
}
