use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use eoc::model::{
    Alignment, Break, DiagnosticKind, Equation, LineSpacing, ListLevel, ListSuffix, Marker,
    ModelError, NumberFormat, Numbering, Object, ParagraphFlow, ParagraphFormat,
    ParagraphProperties, Snapshot, TabAlignment, TabLeader, TabStop,
};
use eoc::{
    Conformance::{self, Strict, Transitional},
    FileError, FileFormat, SaveTarget, Session,
};
use roxmltree::Node;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const MAIN: &str = "word/document.xml";
const LINKS: &str = "word/_rels/document.xml.rels";
const TYPES: &str = "[Content_Types].xml";
const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const NUMBERS: &str = "x/n.xml";
const ID: &str = "N<&1";
const TEXT: &str = "中\n1\t2\n3\n4";
type Result<T> = std::result::Result<T, FileError>;

fn namespaces(class: Conformance) -> (&'static str, &'static str) {
    match class {
        Strict => (
            "http://purl.oclc.org/ooxml/wordprocessingml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        ),
    }
}

fn part(bytes: &[u8], name: &str) -> Result<String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let mut text = String::new();
    archive.by_name(name)?.read_to_string(&mut text)?;
    Ok(text)
}

fn levels() -> Arc<[ListLevel]> {
    [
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
        ListLevel {
            tab: None,
            alignment: None,
            format: Default::default(),
            marker: Marker::Bullet,
            pattern: "•".into(),
            start: 1,
            restart_after: Some(0),
            suffix: ListSuffix::Nothing,
            indent: Some(2160),
            first_line: Some(-300),
        },
    ]
    .into()
}

fn properties(level: u8, restart: Option<u32>) -> ParagraphProperties {
    let numbering = Numbering {
        instance: ID.into(),
        levels: levels(),
        level,
        restart,
    };
    ParagraphProperties {
        flow: ParagraphFlow {
            numbering: Some(numbering),
            ..ParagraphFlow::default()
        },
        ..ParagraphProperties::default()
    }
}

fn direct() -> ParagraphProperties {
    let mut props = properties(0, None);
    props.flow = ParagraphFlow {
        start: Some(-120),
        end: Some(1440),
        first_line: Some(-360),
        before: Some(120),
        after: Some(300),
        line: Some(LineSpacing::Auto(360)),
        tabs: [
            (TabAlignment::Start, TabLeader::Dots),
            (TabAlignment::End, TabLeader::Dashes),
            (TabAlignment::Decimal, TabLeader::Line),
            (TabAlignment::Center, TabLeader::Heavy),
            (TabAlignment::Bar, TabLeader::MiddleDot),
            (TabAlignment::Clear, TabLeader::None),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (alignment, leader))| TabStop {
            position: i as i32 * 720 - 360,
            alignment,
            leader,
        })
        .collect(),
        keep_next: Some(true),
        keep_lines: Some(false),
        page_break_before: Some(true),
        widow_control: Some(false),
        ..props.flow
    };
    props.breaks = vec![(3, Break::Page), (7, Break::Column)];
    props
}

fn build(class: Conformance) -> Result<(Vec<u8>, Snapshot)> {
    let mut session = Session::default();
    let id = session.create(FileFormat::Docx(class))?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let first = base.model().order()[0];
    let changed = doc.edit(base.version(), |tx| {
        tx.replace(first, Object::Paragraph(TEXT.into()))?;
        tx.set_paragraph_format(
            first,
            ParagraphFormat {
                alignment: Some(Alignment::Center),
                ..ParagraphFormat::default()
            },
        )?;
        let section = tx.model().paragraph_properties(first)?.section.clone();
        tx.set_paragraph_properties(
            first,
            ParagraphProperties {
                section,
                ..direct()
            },
        )?;
        tx.insert(Object::Equation(Equation::Atom("1".into())))?;
        for (index, (level, restart)) in [(1, None), (2, None), (0, Some(8)), (0, None), (1, None)]
            .into_iter()
            .enumerate()
        {
            let p = tx.insert(Object::Paragraph(index.to_string()))?;
            let mut props = properties(level, restart);
            props.flow.line = match index {
                0 => Some(LineSpacing::Exact(240)),
                1 => Some(LineSpacing::AtLeast(400)),
                _ => None,
            };
            tx.set_paragraph_properties(p, props)?;
        }
        Ok(())
    })?;
    Ok((session.encode(&changed, SaveTarget::NewFile)?, changed))
}

fn properties_at(snapshot: &Snapshot, index: usize) -> Result<&ParagraphProperties> {
    let model = snapshot.model();
    Ok(model.paragraph_properties(model.order()[index])?)
}

fn check(actual: &Snapshot, expected: &Snapshot) -> Result<()> {
    let a = actual.model();
    let b = expected.model();
    assert!(a.order().len() <= b.order().len());
    for (&i, &j) in a.order().iter().zip(b.order()) {
        assert_eq!(a.object(i)?, b.object(j)?);
        if matches!(a.object(i)?, Object::Paragraph(_)) {
            assert_eq!(a.paragraph_properties(i)?, b.paragraph_properties(j)?);
            assert_eq!(a.paragraph_format(i)?, b.paragraph_format(j)?);
        }
    }
    Ok(())
}

fn child<'a, 'i>(parent: Node<'a, 'i>, key: &str) -> Node<'a, 'i> {
    let mut children = parent.children().filter(|n| n.tag_name().name() == key);
    let first = children.next().unwrap();
    assert!(children.next().is_none());
    first
}

fn number_path(bytes: &[u8], class: Conformance) -> Result<String> {
    let links = part(bytes, LINKS)?;
    let tree = roxmltree::Document::parse(&links).unwrap();
    let kind = format!("{}/numbering", namespaces(class).1);
    let mut relationships = tree
        .descendants()
        .filter(|n| n.attribute("Type") == Some(kind.as_str()));
    let node = relationships.next().unwrap();
    assert!(relationships.next().is_none());
    let target = node.attribute("Target").unwrap();
    let name = target
        .strip_prefix('/')
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if target == "../x/n.xml" {
                NUMBERS.into()
            } else {
                format!("word/{target}")
            }
        });
    assert!(part(bytes, TYPES)?.contains(&format!(r#"PartName="/{name}""#)));
    Ok(name)
}

fn ids(bytes: &[u8], class: Conformance) -> Result<Vec<String>> {
    let w = namespaces(class).0;
    let main = part(bytes, MAIN)?;
    let body = roxmltree::Document::parse(&main).unwrap();
    Ok(body
        .descendants()
        .filter(|n| n.has_tag_name((w, "numId")))
        .map(|n| n.attribute((w, "val")).unwrap().to_owned())
        .collect())
}

#[test]
fn level_overrides_and_direct_flow_survive_one_paragraph_batches_in_both_classes() -> Result<()> {
    for class in [Strict, Transitional] {
        let (bytes, expected) = build(class)?;
        let w = namespaces(class).0;
        let main = part(&bytes, MAIN)?;
        let doc = roxmltree::Document::parse(&main).unwrap();
        let first = doc
            .descendants()
            .find(|n| n.has_tag_name((w, "p")))
            .unwrap();
        let names = child(first, "pPr")
            .children()
            .filter(Node::is_element)
            .map(|n| n.tag_name().name())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "keepNext",
                "keepLines",
                "pageBreakBefore",
                "widowControl",
                "numPr",
                "tabs",
                "spacing",
                "ind",
                "jc"
            ]
        );
        let br = first
            .descendants()
            .filter(|n| n.has_tag_name((w, "br")))
            .map(|n| n.attribute((w, "type")))
            .collect::<Vec<_>>();
        assert_eq!(br, [Some("page"), Some("column"), None]);
        let used = ids(&bytes, class)?;
        assert_eq!(used.len(), 6);
        assert!(used[..3].iter().all(|n| n == &used[0]));
        assert!(used[3..].iter().all(|n| n == &used[3]));
        assert_ne!(used[0], used[3]);
        let path = number_path(&bytes, class)?;
        let numbers = part(&bytes, &path)?;
        let document = roxmltree::Document::parse(&numbers).unwrap();
        let root = document.root_element();
        assert!(root.has_tag_name((w, "numbering")));
        let definition = child(root, "abstractNum");
        assert_eq!(child(definition, "name").attribute((w, "val")), Some(ID));
        let instances = root
            .children()
            .filter(|n| n.has_tag_name((w, "num")))
            .collect::<Vec<_>>();
        assert_eq!(instances.len(), 2);
        for instance in &instances {
            assert_eq!(
                child(*instance, "abstractNumId").attribute((w, "val")),
                definition.attribute((w, "abstractNumId"))
            );
        }
        let reset = child(instances[1], "lvlOverride");
        assert_eq!(reset.attribute((w, "ilvl")), Some("0"));
        assert_eq!(
            child(reset, "startOverride").attribute((w, "val")),
            Some("8")
        );
        let mut session = Session::default();
        let key = session.open_first_bytes(&bytes, 1)?;
        check(&session.document(key)?.snapshot()?, &expected)?;
        while let Some(batch) = session.prepare_load(key, 1)? {
            session.publish_load(key, batch)?;
            check(&session.document(key)?.snapshot()?, &expected)?;
        }
        let full = session.document(key)?.snapshot()?;
        assert_eq!(full.model().order().len(), expected.model().order().len());
        let copy = session.encode(&full, SaveTarget::NewFile)?;
        assert_eq!(part(&copy, MAIN)?, main);
        assert_eq!(part(&copy, &path)?, numbers);
    }
    Ok(())
}

#[test]
fn editing_text_rebases_manual_breaks_and_changes_only_the_selected_numbering_segment() -> Result<()>
{
    for class in [Strict, Transitional] {
        let (bytes, _) = build(class)?;
        let path = number_path(&bytes, class)?;
        let original = part(&bytes, &path)?;
        let mut session = Session::default();
        let key = session.open_bytes(&bytes)?;
        let doc = session.document(key)?;
        let base = doc.snapshot()?;
        let order = base.model().order();
        let moved = doc.edit(base.version(), |tx| {
            tx.replace(order[0], Object::Paragraph(format!("😀{TEXT}")))
        })?;
        assert_eq!(
            properties_at(&moved, 0)?.breaks,
            [(7, Break::Page), (11, Break::Column)]
        );
        let mut first = properties_at(&moved, 0)?.clone();
        first.breaks = vec![(7, Break::Column)];
        first.flow.first_line = Some(420);
        first.flow.end = None;
        first.flow.tabs.clear();
        first.flow.keep_next = None;
        first.flow.before = Some(0);
        let changed = doc.edit(moved.version(), |tx| {
            tx.set_paragraph_properties(order[0], first)?;
            tx.set_paragraph_properties(order[4], properties(0, Some(16)))?;
            let copy = tx.duplicate(order[5])?;
            tx.replace(copy, Object::Paragraph("9".into()))
        })?;
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        let used = ids(&saved, class)?;
        assert!(used[..3].iter().all(|n| n == &used[0]));
        assert!(used[3..].iter().all(|n| n == &used[3]));
        assert_ne!(used[0], used[3]);
        let numbers = part(&saved, &path)?;
        assert!(numbers.contains(r#"startOverride w:val="8""#));
        assert!(numbers.contains(r#"startOverride w:val="16""#));
        assert!(numbers.starts_with(original.strip_suffix("</w:numbering>").unwrap()));
        let mut reopened = Session::default();
        let id = reopened.open_bytes(&saved)?;
        let current = reopened.document(id)?.snapshot()?;
        assert_eq!(current.model().order().len(), 8);
        check(&current, &changed)?;
        let undone = doc.undo(changed.version())?;
        let copy = session.encode(&undone, SaveTarget::NewFile)?;
        assert_eq!(part(&copy, &path)?, original);
        let id = reopened.open_bytes(&copy)?;
        check(&reopened.document(id)?.snapshot()?, &moved)?;
        let restored = doc.redo(undone.version())?;
        assert_eq!(
            part(&session.encode(&restored, SaveTarget::NewFile)?, &path)?,
            numbers
        );
    }
    Ok(())
}

fn fixture(class: Conformance, body: &str, numbering: &str) -> Result<Vec<u8>> {
    let (w, rel) = namespaces(class);
    let mut session = Session::default();
    let id = session.create(FileFormat::Docx(class))?;
    let main = format!(
        r#"<document xmlns="{w}" xmlns:q="{w}" xmlns:w="urn:x"><body>{body}</body></document>"#
    );
    let types = std::str::from_utf8(session.part(id, TYPES)?).unwrap().replace("</Types>",
        r#"<Override PartName="/x/n.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/></Types>"#);
    let xml = format!(r#"<q:numbering xmlns:q="{w}" xmlns:x="urn:x">{numbering}</q:numbering>"#);
    let links = format!(
        r#"<Relationships xmlns="{RELS}"><Relationship Id="n" Type="{rel}/numbering" Target="../x/n.xml"/><Relationship Id="s" Type="{rel}/styles" Target="styles.xml"/></Relationships>"#
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let mut write = |name: &str, data: &[u8]| -> Result<()> {
        zip.start_file(name, SimpleFileOptions::default())?;
        zip.write_all(data)?;
        Ok(())
    };
    for entry in session.parts(id)? {
        match entry.name {
            MAIN => write(MAIN, main.as_bytes())?,
            TYPES => write(TYPES, types.as_bytes())?,
            LINKS => {}
            name => write(name, session.part(id, name)?)?,
        }
    }
    write(NUMBERS, xml.as_bytes())?;
    write(LINKS, links.as_bytes())?;
    Ok(zip.finish()?.into_inner())
}

const DEFINITIONS: &str = r#"<q:abstractNum q:abstractNumId="4"><q:lvl q:ilvl="0">
    <q:start q:val="2"/><q:numFmt q:val="lowerRoman"/><q:lvlText q:val="%1)"/></q:lvl>
    <q:lvl q:ilvl="1"><q:numFmt q:val="decimal"/><q:lvlText q:val="%1.%2."/></q:lvl>
    </q:abstractNum><q:num q:numId="9"><q:abstractNumId q:val="4"/>
    <q:lvlOverride q:ilvl="1"><q:startOverride q:val="11"/><q:lvl q:ilvl="1">
    <q:start q:val="5"/><q:numFmt q:val="upperLetter"/><q:lvlText q:val="%1.%2)"/>
    <q:pPr><q:ind q:start="36pt" q:hanging="18pt"/></q:pPr></q:lvl></q:lvlOverride></q:num>
    <q:numIdMacAtCleanup q:val="40"/>"#;
const REFERENCE: &str = r#"<numPr><ilvl q:val="1"/><numId q:val="9"/></numPr>"#;

#[test]
fn nonstandard_part_path_units_aliases_and_level_overrides_preserve_original_definitions()
-> Result<()> {
    for class in [Strict, Transitional] {
        let (start, end) = if class == Strict {
            ("start", "end")
        } else {
            ("left", "right")
        };
        let body = format!(
            r#"<p><pPr><keepNext/>{REFERENCE}
            <tabs><tab q:val="{end}" q:pos="1in"/><tab q:val="decimal" q:pos="18pt"/></tabs>
            <spacing q:before="12pt" q:line="360" q:lineRule="atLeast" w:k="4"/>
            <ind q:{start}="0.5in" q:{end}="-6pt" q:firstLine="2pt" q:hanging="9pt"/>
            </pPr><r><t>1</t><cr/><t>2</t><br q:type="column"/><t>3</t></r></p>
            <p><pPr>{REFERENCE}</pPr><r><t>4</t></r></p>"#
        );
        let bytes = fixture(class, &body, DEFINITIONS)?;
        let mut session = Session::default();
        let key = session.open_first_bytes(&bytes, 1)?;
        let first = session.document(key)?.snapshot()?;
        let props = properties_at(&first, 0)?;
        assert_eq!(props.breaks, [(3, Break::Column)]);
        let flow = &props.flow;
        assert_eq!(flow.keep_next, Some(true));
        assert_eq!(
            (flow.start, flow.end, flow.first_line),
            (Some(720), Some(-120), Some(-180))
        );
        assert_eq!(flow.line, Some(LineSpacing::AtLeast(360)));
        assert_eq!(flow.before, Some(240));
        assert_eq!(flow.tabs[0].position, 360);
        assert_eq!(flow.tabs[1].position, 1440);
        assert_eq!(flow.tabs[1].alignment, TabAlignment::End);
        let numbering = flow.numbering.as_ref().unwrap();
        assert_eq!(numbering.levels.len(), 2);
        assert_eq!(numbering.levels[1].start, 5);
        assert_eq!(
            numbering.levels[1].marker,
            Marker::Number(NumberFormat::UpperLetter)
        );
        assert_eq!(numbering.levels[1].pattern, "%1.%2)");
        assert_eq!(numbering.levels[1].indent, Some(720));
        assert_eq!(numbering.levels[1].first_line, Some(-360));
        assert_eq!(numbering.restart, Some(11));
        let batch = session.prepare_load(key, 1)?.unwrap();
        session.publish_load(key, batch)?;
        let doc = session.document(key)?;
        let full = doc.snapshot()?;
        assert_eq!(
            properties_at(&full, 1)?
                .flow
                .numbering
                .as_ref()
                .unwrap()
                .restart,
            None
        );
        let mut update = props.clone();
        update.flow.start = Some(1200);
        update.flow.before = Some(300);
        update.flow.keep_next = Some(false);
        update.breaks = vec![(1, Break::Page)];
        let first_id = full.model().order()[0];
        let changed = doc.edit(full.version(), |tx| {
            tx.set_paragraph_properties(first_id, update)
        })?;
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        assert!(part(&saved, MAIN)?.contains(r#"w:k="4""#));
        assert_eq!(part(&saved, NUMBERS)?, part(&bytes, NUMBERS)?);
        let mut copy = Session::default();
        let id = copy.open_bytes(&saved)?;
        check(&copy.document(id)?.snapshot()?, &changed)?;
        let inserted = doc.edit(changed.version(), |tx| {
            let new = tx.insert(Object::Paragraph("5".into()))?;
            tx.set_paragraph_properties(new, properties(0, None))
        })?;
        let saved = session.encode(&inserted, SaveTarget::NewFile)?;
        assert_eq!(number_path(&saved, class)?, NUMBERS);
        let updated = part(&saved, NUMBERS)?;
        let tree = roxmltree::Document::parse(&updated).unwrap();
        let names = tree
            .root_element()
            .children()
            .filter(Node::is_element)
            .map(|n| n.tag_name().name())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "abstractNum",
                "abstractNum",
                "num",
                "num",
                "numIdMacAtCleanup"
            ]
        );
        let id = copy.open_bytes(&saved)?;
        check(&copy.document(id)?.snapshot()?, &inserted)?;
    }
    Ok(())
}

#[test]
fn conflicting_pasted_levels_are_separated_without_rewriting_the_original_list() -> Result<()> {
    for class in [Strict, Transitional] {
        let (source, _) = build(class)?;
        let mut session = Session::default();
        let id = session.open_bytes(&source)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let mut other = properties(1, None);
        let levels = Arc::make_mut(&mut other.flow.numbering.as_mut().unwrap().levels);
        levels[1].marker = Marker::Number(NumberFormat::UpperLetter);
        levels[1].pattern = "%1<&%2>".into();
        let updated = doc.edit(before.version(), |tx| {
            for text in ["6", "7"] {
                let added = tx.insert(Object::Paragraph(text.into()))?;
                tx.set_paragraph_properties(added, other.clone())?;
            }
            let added = tx.insert(Object::Paragraph("8".into()))?;
            tx.set_paragraph_properties(added, properties(0, None))
        })?;
        let saved = session.encode(&updated, SaveTarget::NewFile)?;
        let used = ids(&saved, class)?;
        assert_eq!(used.len(), 9);
        assert_eq!(used[6], used[7]);
        assert_ne!(used[0], used[6]);
        assert_eq!(used[5], used[8]);
        let mut copy = Session::default();
        let file = copy.open_bytes(&saved)?;
        let reopened = copy.document(file)?.snapshot()?;
        let original = properties_at(&reopened, 0)?
            .flow
            .numbering
            .as_ref()
            .unwrap();
        let inserted = properties_at(&reopened, 7)?
            .flow
            .numbering
            .as_ref()
            .unwrap();
        assert_ne!(original.instance, inserted.instance);
        assert_eq!(
            original.levels[1].marker,
            Marker::Number(NumberFormat::LowerLetter)
        );
        assert_eq!(inserted.levels[1].pattern, "%1<&%2>");
        assert_eq!(
            inserted.levels[1].marker,
            Marker::Number(NumberFormat::UpperLetter)
        );
        assert_eq!(
            properties_at(&reopened, 8)?.flow.numbering.as_ref(),
            Some(inserted)
        );
        assert_eq!(
            properties_at(&reopened, 9)?.flow.numbering.as_ref(),
            Some(original)
        );
    }
    Ok(())
}

/// Word names two of the four font slots for its own bullets.
#[test]
fn a_bullet_keeps_the_symbol_font_that_word_names_for_it() -> Result<()> {
    let body = format!("<p><pPr>{REFERENCE}</pPr><r><t>1</t></r></p><p/>");
    let fonts = |slots: &str| {
        DEFINITIONS
            .replace("upperLetter", "bullet")
            .replace("%1.%2)", "\u{f0b7}")
            .replace(
                "</q:pPr></q:lvl></q:lvlOverride>",
                &format!("</q:pPr><q:rPr><q:rFonts {slots}/></q:rPr></q:lvl></q:lvlOverride>"),
            )
    };
    for (slots, family) in [
        (
            r#"q:ascii="Symbol" q:hAnsi="Symbol" q:hint="default""#,
            Some("Symbol"),
        ),
        (r#"q:ascii="Symbol" q:hAnsi="Arial""#, None),
    ] {
        let input = fixture(Transitional, &body, &fonts(slots))?;
        let mut session = Session::default();
        let id = session.open_bytes(&input)?;
        let snapshot = session.document(id)?.snapshot()?;
        let list = properties_at(&snapshot, 0)?.flow.numbering.clone().unwrap();
        assert_eq!(list.levels[1].marker, Marker::Bullet);
        assert_eq!(list.levels[1].format.font_family.as_deref(), family);
    }
    Ok(())
}

#[test]
fn malformed_references_and_unknown_marker_formats_never_become_decimal_lists() -> Result<()> {
    let body = format!("<p><pPr>{REFERENCE}</pPr><r><t>1</t></r></p><p/>");
    for class in [Strict, Transitional] {
        for xml in [
            DEFINITIONS.replace(r#"q:abstractNumId="4""#, r#"q:abstractNumId="5""#),
            DEFINITIONS.replace(r#"q:numId="9""#, r#"q:numId="8""#),
            DEFINITIONS.replace(r#"q:ilvl="1""#, r#"q:ilvl="9""#),
            DEFINITIONS.repeat(2),
        ] {
            let input = fixture(class, &body, &xml)?;
            assert!(matches!(
                Session::default().open_bytes(&input),
                Err(FileError::InvalidPackage)
            ));
        }
        let input = fixture(class, &body, &DEFINITIONS.replace("upperLetter", "hebrew1"))?;
        let mut session = Session::default();
        let id = session.open_bytes(&input)?;
        let doc = session.document(id)?;
        let snapshot = doc.snapshot()?;
        assert!(properties_at(&snapshot, 0)?.flow.numbering.is_none());
        let order = snapshot.model().order();
        assert!(
            snapshot
                .model()
                .diagnostics()
                .any(|d| d.kind == DiagnosticKind::UnsupportedObject
                    && d.location.object() == Some(order[0]))
        );
        let changed = doc.edit(snapshot.version(), |tx| {
            tx.replace(order[1], Object::Paragraph("2".into()))
        })?;
        let output = session.encode(&changed, SaveTarget::NewFile)?;
        assert_eq!(part(&output, NUMBERS)?, part(&input, NUMBERS)?);
        assert!(part(&output, MAIN)?.contains(REFERENCE));
    }
    Ok(())
}

#[test]
fn unsafe_changes_refuse_output_and_invalid_offsets_refuse_the_transaction() -> Result<()> {
    for class in [Strict, Transitional] {
        let body = r#"<p><pPr><tabs><tab q:val="center" q:pos="2" w:id="1"/></tabs></pPr><r><t>中</t><br/></r></p>"#;
        let input = fixture(class, body, DEFINITIONS)?;
        let mut session = Session::default();
        let key = session.open_bytes(&input)?;
        let doc = session.document(key)?;
        let initial = doc.snapshot()?;
        let id = initial.model().order()[0];
        let original = properties_at(&initial, 0)?;
        let mut invalid = original.clone();
        invalid.breaks = vec![(1, Break::Page)];
        assert!(matches!(
            doc.edit(initial.version(), |tx| tx
                .set_paragraph_properties(id, invalid)),
            Err(ModelError::InvalidLocation)
        ));
        for incompatible in [false, true] {
            let mut update = original.clone();
            if incompatible {
                update.flow.column_break_before = Some(true);
            } else {
                update.flow.tabs.clear();
            }
            let base = doc.snapshot()?;
            let edited = doc.edit(base.version(), |tx| tx.set_paragraph_properties(id, update))?;
            assert_eq!(
                session.encode(&edited, SaveTarget::NewFile),
                Err(FileError::Unrepresentable)
            );
            let restored = doc.undo(edited.version())?;
            assert_eq!(
                part(&session.encode(&restored, SaveTarget::NewFile)?, MAIN)?,
                part(&input, MAIN)?
            );
        }
    }
    Ok(())
}

/// Word gives counts of characters precedence over twips, so a distance set in twips has to end them.
#[test]
fn indents_in_characters_are_kept_until_their_distance_is_changed() -> Result<()> {
    for class in [Strict, Transitional] {
        let side = if class == Strict { "start" } else { "left" };
        let body = format!(
            r#"<p><pPr><ind q:firstLineChars="200" q:firstLine="480"/></pPr><r><t>1</t></r></p>
            <p><pPr><ind q:{side}Chars="300" q:{side}="720" q:hangingChars="100" q:hanging="240"/></pPr><r><t>2</t></r></p>
            <p><r><t>3</t></r></p>"#
        );
        let bytes = fixture(class, &body, DEFINITIONS)?;
        let mut session = Session::default();
        let key = session.open_bytes(&bytes)?;
        let doc = session.document(key)?;
        let first = doc.snapshot()?;
        let counts = |snapshot: &Snapshot, at: usize| -> Result<_> {
            let flow = &properties_at(snapshot, at)?.flow;
            let counts = flow.character_indents;
            Ok((
                [counts.start, counts.end, counts.first_line],
                [flow.start, flow.first_line],
            ))
        };
        let original = ([None, None, Some(200)], [None, Some(480)]);
        assert_eq!(counts(&first, 0)?, original);
        let hanging = ([Some(300), None, Some(-100)], [Some(720), Some(-240)]);
        assert_eq!(counts(&first, 1)?, hanging);
        let order = first.model().order().to_vec();
        let edited = doc.edit(first.version(), |tx| {
            let mut own = tx.model().paragraph_properties(order[0])?.clone();
            own.flow.keep_next = Some(true);
            tx.set_paragraph_properties(order[0], own.clone())?;
            own.flow.character_indents.start = Some(150);
            tx.set_paragraph_properties(order[2], own)?;
            let mut other = tx.model().paragraph_properties(order[1])?.clone();
            other.flow.start = Some(100);
            tx.set_paragraph_properties(order[1], other)
        })?;
        assert_eq!(counts(&edited, 0)?, original);
        // A hanging count would go on deciding about the left side.
        let twips = ([None; 3], [Some(100), Some(-240)]);
        assert_eq!(counts(&edited, 1)?, twips);
        let saved = session.encode(&edited, SaveTarget::NewFile)?;
        let text = part(&saved, MAIN)?;
        assert!(text.contains(r#"firstLineChars="200""#));
        assert!(!text.contains("hangingChars"));
        let mut copy = Session::default();
        let id = copy.open_bytes(&saved)?;
        let again = copy.document(id)?.snapshot()?;
        assert_eq!(counts(&again, 0)?, original);
        assert_eq!(counts(&again, 1)?, twips);
        let added = ([Some(150), None, Some(200)], [None, Some(480)]);
        assert_eq!(counts(&again, 2)?, added);
    }
    Ok(())
}
