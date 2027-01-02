use std::sync::Arc;

use super::*;
use eoc::doc::list_labels;
use eoc_model::{
    Alignment, Format, ListLevel, ListSuffix, Marker, NamedStyle, NumberFormat, Numbering,
    ParagraphProperties, Style, StyleKind,
};

const MAIN: &str = "entry/body.xml";
const LISTS: &str = "x/n.xml";
const STYLES: &str = "x/s.xml";
const MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";
const OFF: &str = r#"<d:numPr><d:numId d:val="0"/></d:numPr>"#;
const STYLE: &str = r#"<d:pStyle d:val="P2"/>"#;
const INHERITED: &str = r#"<d:numPr><d:ilvl d:val="0"/><d:numId d:val="9"/></d:numPr>"#;
const DIRECT: &str = r#"<d:numPr><d:ilvl d:val="1"/><d:numId d:val="9"/></d:numPr>"#;
const NUM_TAB: &str = r#"<d:tab d:val="num" d:pos="36pt"/>"#;

fn fixture(class: Conformance) -> Result<Vec<u8>> {
    let (w, rel, end) = match class {
        Strict => (
            "http://purl.oclc.org/ooxml/wordprocessingml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
            "end",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
            "right",
        ),
    };
    let types = format!(
        r#"<Types xmlns="{TYPES}">
        <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
        <Override PartName="/{MAIN}" ContentType="{MIME}.document.main+xml"/>
        <Override PartName="/{LISTS}" ContentType="{MIME}.numbering+xml"/>
        <Override PartName="/{STYLES}" ContentType="{MIME}.styles+xml"/></Types>"#
    );
    let styles = format!(
        r#"<d:styles xmlns:d="{w}">
        <d:style d:type="paragraph" d:styleId="P1"><d:name d:val="P1"/><d:pPr>{INHERITED}<d:spacing d:after="120"/></d:pPr></d:style>
        <d:style d:type="paragraph" d:styleId="P2"><d:name d:val="P2"/><d:basedOn d:val="P1"/></d:style>
        <d:style d:type="paragraph" d:styleId="P3"><d:name d:val="P3"/><d:basedOn d:val="P1"/><d:pPr>{OFF}</d:pPr></d:style>
        </d:styles>"#
    );
    let lists = format!(
        r#"<d:numbering xmlns:d="{w}">
        <d:abstractNum d:abstractNumId="4"><d:multiLevelType d:val="multilevel"/>
        <d:lvl d:ilvl="0"><d:start d:val="1"/><d:numFmt d:val="decimal"/><d:lvlText d:val="%1."/></d:lvl>
        <d:lvl d:ilvl="1"><d:start d:val="3"/><d:numFmt d:val="decimal"/><d:lvlRestart d:val="1"/><d:pStyle d:val="P1"/>
        <d:suff d:val="tab"/><d:lvlText d:val="%2)"/><d:lvlJc d:val="{end}"/>
        <d:pPr><d:tabs>{NUM_TAB}</d:tabs><d:ind d:start="720" d:hanging="360"/></d:pPr>
        <d:rPr><d:rFonts d:ascii="EOC" d:hAnsi="EOC" d:eastAsia="EOC" d:cs="EOC"/><d:b/><d:i d:val="0"/><d:color d:val="010203"/><d:sz d:val="24"/></d:rPr></d:lvl></d:abstractNum>
        <d:num d:numId="9"><d:abstractNumId d:val="4"/><d:lvlOverride d:ilvl="1"><d:startOverride d:val="7"/></d:lvlOverride></d:num>
        </d:numbering>"#
    );
    let main = format!(
        r#"<d:document xmlns:d="{w}"><d:body>
        <d:p><d:pPr>{STYLE}</d:pPr><d:r><d:t>1</d:t></d:r></d:p>
        <d:p><d:pPr>{STYLE}</d:pPr><d:r><d:t>2</d:t></d:r></d:p>
        <d:p><d:pPr>{STYLE}{OFF}</d:pPr><d:r><d:t>3</d:t></d:r></d:p>
        <d:p><d:pPr><d:pStyle d:val="P3"/></d:pPr><d:r><d:t>4</d:t></d:r></d:p>
        <d:p><d:pPr>{DIRECT}</d:pPr><d:r><d:t>5</d:t></d:r></d:p></d:body></d:document>"#
    );
    pack(vec![
        ("[Content_Types].xml", types),
        ("_rels/.rels", links(rel, &[("a", "officeDocument", MAIN)])),
        (
            "entry/_rels/body.xml.rels",
            links(
                rel,
                &[
                    ("s", "styles", "../x/s.xml"),
                    ("n", "numbering", "../x/n.xml"),
                ],
            ),
        ),
        (MAIN, main),
        (STYLES, styles),
        (LISTS, lists),
    ])
}

fn labels(snapshot: &Snapshot) -> Result<Vec<String>> {
    Ok(list_labels(snapshot.model())?
        .into_iter()
        .map(|n| n.text)
        .collect())
}

fn symbol() -> Format {
    Format {
        font_family: Some("EOC".into()),
        font_size_hundredths_pt: std::num::NonZeroU32::new(1200),
        bold: Some(true),
        italic: Some(false),
        color_rgb: Some([1, 2, 3]),
        ..Format::default()
    }
}

#[test]
fn style_links_ignore_style_ilvl_and_apply_the_instance_start_once_across_batches() -> Result<()> {
    for class in [Strict, Transitional] {
        let input = fixture(class)?;
        let mut session = Session::default();
        let key = session.open_first_bytes(&input, 1)?;
        let first = session.document(key)?.snapshot()?;
        let id = first.model().style_by_key("P1").unwrap();
        let meta = first.model().named_style(id)?.unwrap();
        let number = meta.flow.numbering.as_ref().unwrap();
        assert_eq!(number.level, 1);
        assert_eq!(number.restart, None);
        let rule = &number.levels[1];
        assert_eq!(rule.start, 7);
        assert_eq!(rule.restart_after, Some(1));
        assert_eq!(rule.format, symbol());
        assert_eq!(rule.alignment, Some(Alignment::End));
        assert_eq!(rule.tab, Some(720));
        assert_eq!((rule.indent, rule.first_line), (Some(720), Some(-360)));
        while let Some(batch) = session.prepare_load(key, 1)? {
            session.publish_load(key, batch)?;
        }
        let doc = session.document(key)?;
        let before = doc.snapshot()?;
        let model = before.model();
        assert_eq!(model.style_by_key("P1"), Some(id));
        assert_eq!(labels(&before)?, ["7)", "8)", "9)"]);
        let [a, _, c, d, e] = model.order() else {
            return Err(Error::InvalidPackage);
        };
        assert!(model.paragraph_properties(*a)?.flow.numbering.is_none());
        assert_eq!(
            model.resolved_paragraph(*a)?.1.numbering.as_ref(),
            Some(number)
        );
        assert_eq!(
            model.paragraph_properties(*e)?.flow.numbering.as_ref(),
            Some(number)
        );
        for off in [*c, *d] {
            let (_, resolved) = model.resolved_paragraph(off)?;
            assert_eq!(resolved.after, Some(120));
            assert!(resolved.numbering.is_none() && resolved.suppress_numbering);
        }
        let edit = doc.edit(before.version(), |tx| {
            tx.replace(*a, Object::Paragraph("形式".into()))
        })?;
        let output = session.encode(&edit, SaveTarget::NewFile)?;
        assert_eq!(part(&output, LISTS)?, part(&input, LISTS)?);
        assert_eq!(part(&output, STYLES)?, part(&input, STYLES)?);
        assert_eq!(
            part(&output, MAIN)?,
            part(&input, MAIN)?.replace(">1<", ">形式<")
        );
        let (_, copy) = Package::open(&output)?;
        assert_eq!(labels(&copy.snapshot()?)?, labels(&before)?);
    }
    Ok(())
}

fn list(level: u8) -> Numbering {
    let first = ListLevel {
        marker: Marker::Number(NumberFormat::Decimal),
        pattern: "%1.".into(),
        start: 1,
        restart_after: None,
        suffix: ListSuffix::Tab,
        alignment: Some(Alignment::Center),
        tab: Some(720),
        format: symbol(),
        indent: Some(720),
        first_line: Some(-360),
    };
    let mut second = first.clone();
    second.pattern = "%1.%2.".into();
    second.start = 2;
    second.restart_after = Some(1);
    second.tab = Some(1440);
    second.alignment = Some(Alignment::End);
    second.indent = Some(1440);
    second.format.snap_to_grid = Some(false);
    second.format.spacing = Some(-4);
    second.format.width_percent = Some(92);
    Numbering {
        instance: "EOC".into(),
        levels: [first, second].into(),
        level,
        restart: None,
    }
}

fn related(file: &[u8], kind: &str) -> Result<String> {
    let raw = part(file, "word/_rels/document.xml.rels")?;
    let xml = roxmltree::Document::parse(&raw).unwrap();
    let suffix = format!("/{kind}");
    let path = xml
        .root_element()
        .children()
        .find(|n| n.attribute("Type").is_some_and(|v| v.ends_with(&suffix)))
        .and_then(|n| n.attribute("Target"))
        .ok_or(Error::InvalidPackage)?;
    part(file, path.trim_start_matches('/'))
}

#[test]
fn new_linked_levels_share_one_instance_with_direct_paragraphs_and_keep_symbol_properties()
-> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let owner = session.create(Docx(class))?;
        let doc = session.document(owner)?;
        let start = doc.snapshot()?;
        let a = start.model().order()[0];
        let next = doc.edit(start.version(), |tx| {
            let mut top = NamedStyle::new("P1", StyleKind::Paragraph);
            top.flow.numbering = Some(list(0));
            let mut child = NamedStyle::new("P2", StyleKind::Paragraph);
            child.flow.numbering = Some(list(1));
            let first = tx.insert_named_style(top, Style::default())?;
            let second = tx.insert_named_style(child, Style::default())?;
            tx.set_style(a, Some(first))?;
            let b = tx.insert(Object::Paragraph("1".into()))?;
            tx.set_style(b, Some(second))?;
            let c = tx.insert(Object::Paragraph("2".into()))?;
            let mut props = ParagraphProperties::default();
            props.flow.numbering = Some(list(1));
            tx.set_paragraph_properties(c, props)?;
            let d = tx.insert(Object::Paragraph("3".into()))?;
            tx.set_style(d, Some(first))?;
            let e = tx.insert(Object::Paragraph("4".into()))?;
            tx.set_style(e, Some(second))
        })?;
        let bytes = session.encode(&next, SaveTarget::NewFile)?;
        let numbers = related(&bytes, "numbering")?;
        let styles = related(&bytes, "styles")?;
        assert_eq!(numbers.matches("<w:abstractNum ").count(), 1);
        assert_eq!(numbers.matches("<w:num ").count(), 1);
        assert_eq!(numbers.matches("<w:pStyle ").count(), 2);
        assert_eq!(numbers.matches(r#"w:val="num""#).count(), 2);
        assert_eq!(styles.matches("<w:numId ").count(), 2);
        assert!(!styles.contains("ilvl"));
        let (_, copy) = Package::open(&bytes)?;
        let saved = copy.snapshot()?;
        assert_eq!(labels(&saved)?, ["1.", "1.2.", "1.3.", "2.", "2.2."]);
        for (i, &level) in [0, 1, 1, 0, 1].iter().enumerate() {
            let p = saved.model().order()[i];
            assert_eq!(
                saved.model().resolved_paragraph(p)?.1.numbering,
                Some(list(level))
            );
            assert_eq!(
                saved
                    .model()
                    .paragraph_properties(p)?
                    .flow
                    .numbering
                    .is_some(),
                i == 2
            );
        }
    }
    Ok(())
}

#[test]
fn turning_numbering_off_and_back_on_keeps_style_inheritance_and_existing_parts() -> Result<()> {
    for class in [Strict, Transitional] {
        let input = fixture(class)?;
        let (package, doc) = Package::open(&input)?;
        let before = doc.snapshot()?;
        let [a, _, c, _, _] = before.model().order() else {
            return Err(Error::InvalidPackage);
        };
        let mut first = before.model().paragraph_properties(*a)?.clone();
        let mut third = before.model().paragraph_properties(*c)?.clone();
        first.flow.suppress_numbering = true;
        third.flow.suppress_numbering = false;
        let style = before.model().style_by_key("P3").unwrap();
        let mut child = before.model().named_style(style)?.unwrap().clone();
        child.flow.suppress_numbering = false;
        let changed = doc.edit(before.version(), |tx| {
            tx.set_paragraph_properties(*a, first)?;
            tx.set_paragraph_properties(*c, third)?;
            tx.update_named_style(style, child, before.model().style(style)?.clone())
        })?;
        let saved = package.encode(&changed)?;
        assert_eq!(part(&saved, LISTS)?, part(&input, LISTS)?);
        assert_eq!(
            part(&saved, STYLES)?,
            part(&input, STYLES)?.replace(OFF, "")
        );
        let (_, reopened) = Package::open(&saved)?;
        let after = reopened.snapshot()?;
        assert_eq!(labels(&after)?, ["7)", "8)", "9)", "10)"]);
        let head = after.model().order()[0];
        assert!(
            after
                .model()
                .resolved_paragraph(head)?
                .1
                .numbering
                .is_none()
        );
        assert_eq!(after.model().resolved_paragraph(head)?.1.after, Some(120));
        let undo = doc.undo(changed.version())?;
        assert_eq!(part(&package.encode(&undo)?, MAIN)?, part(&input, MAIN)?);
        let redo = doc.redo(undo.version())?;
        assert_eq!(part(&package.encode(&redo)?, MAIN)?, part(&saved, MAIN)?);
    }
    Ok(())
}

#[test]
fn editing_one_style_does_not_replace_the_level_used_by_a_direct_paragraph() -> Result<()> {
    for class in [Strict, Transitional] {
        let input = fixture(class)?;
        let (package, doc) = Package::open(&input)?;
        let before = doc.snapshot()?;
        let p = before.model().style_by_key("P1").unwrap();
        let mut style = before.model().named_style(p)?.unwrap().clone();
        let numbering = style.flow.numbering.as_mut().unwrap();
        numbering.instance = "EOC".into();
        let child = &mut Arc::make_mut(&mut numbering.levels)[1];
        child.start = 3;
        child.alignment = Some(Alignment::Center);
        child.tab = Some(1440);
        child.format.italic = Some(true);
        let edited = doc.edit(before.version(), |tx| {
            tx.update_named_style(p, style.clone(), before.model().style(p)?.clone())
        })?;
        let output = package.encode(&edited)?;
        let xml = part(&output, LISTS)?;
        assert!(xml.contains(NUM_TAB));
        assert!(xml.contains(r#"<d:startOverride d:val="7"/>"#));
        let (_, reopened) = Package::open(&output)?;
        let after = reopened.snapshot()?;
        let p = after.model().style_by_key("P1").unwrap();
        assert_eq!(after.model().named_style(p)?, Some(&style));
        assert_eq!(labels(&after)?, ["3)", "4)", "7)"]);
        let direct = after.model().order()[4];
        let actual = after
            .model()
            .paragraph_properties(direct)?
            .flow
            .numbering
            .as_ref()
            .unwrap();
        assert_eq!(actual.levels[1].format, symbol());
        assert_eq!(actual.levels[1].tab, Some(720));
    }
    Ok(())
}

#[test]
fn malformed_or_ambiguous_levels_are_not_silently_normalized() -> Result<()> {
    use eoc_model::{DiagnosticKind, Location};
    for class in [Strict, Transitional] {
        let input = fixture(class)?;
        let original = part(&input, LISTS)?;
        for invalid in [
            original.replace("36pt", "EOC"),
            original.replace("<d:b/>", r#"<d:b d:val="2"/>"#),
            original.replace("</d:pPr>", "</d:pPr><d:pPr/>"),
        ] {
            let bad = with_parts(&input, &[(LISTS, invalid.as_bytes())])?;
            assert_eq!(Package::open(&bad).err(), Some(Error::InvalidPackage));
        }
        let ambiguous = original.replace(NUM_TAB, &NUM_TAB.repeat(2));
        let bytes = with_parts(&input, &[(LISTS, ambiguous.as_bytes())])?;
        let (package, doc) = Package::open(&bytes)?;
        let snapshot = doc.snapshot()?;
        let model = snapshot.model();
        let id = model.style_by_key("P1").unwrap();
        assert!(model.named_style(id)?.unwrap().flow.numbering.is_none());
        let styles = part(&bytes, STYLES)?;
        assert!(
            model
                .diagnostics()
                .any(|d| d.kind == DiagnosticKind::UnsupportedObject
                    && matches!(&d.location, Location::Source {part, bytes, object:None}
                if part.as_ref() == STYLES && &styles[bytes.clone()] == INHERITED))
        );
        assert!(
            model
                .diagnostics()
                .any(|d| d.kind == DiagnosticKind::UnsupportedObject
                    && d.location.object() == Some(model.order()[4]))
        );
        assert_eq!(part(&package.encode(&snapshot)?, LISTS)?, ambiguous);
    }
    Ok(())
}

fn lists(styles: &str, lists: &str, body: &str) -> Result<Vec<u8>> {
    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let types = format!(
        r#"<Types xmlns="{TYPES}"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/{MAIN}" ContentType="{MIME}.document.main+xml"/><Override PartName="/{LISTS}" ContentType="{MIME}.numbering+xml"/><Override PartName="/{STYLES}" ContentType="{MIME}.styles+xml"/></Types>"#
    );
    pack(vec![
        ("[Content_Types].xml", types),
        ("_rels/.rels", links(rel, &[("a", "officeDocument", MAIN)])),
        (
            "entry/_rels/body.xml.rels",
            links(
                rel,
                &[
                    ("s", "styles", "../x/s.xml"),
                    ("n", "numbering", "../x/n.xml"),
                ],
            ),
        ),
        (
            MAIN,
            format!(r#"<w:document xmlns:w="{w}"><w:body>{body}</w:body></w:document>"#),
        ),
        (
            STYLES,
            format!(
                r#"<w:styles xmlns:w="{w}"><w:docDefaults><w:pPrDefault><w:pPr><w:ind w:left="500" w:firstLine="100"/></w:pPr></w:pPrDefault></w:docDefaults>{styles}</w:styles>"#
            ),
        ),
        (
            LISTS,
            format!(r#"<w:numbering xmlns:w="{w}">{lists}</w:numbering>"#),
        ),
    ])
}

/// The start of the label and of the other lines, in twips, or of a paragraph outside of a list.
fn place(paragraph: &str) -> Result<(i32, i32)> {
    let style = |name: &str, base: &str, number: u32, indent: &str| {
        let base = if base.is_empty() {
            String::new()
        } else {
            format!(r#"<w:basedOn w:val="{base}"/>"#)
        };
        let number = match number {
            9 => String::new(),
            id => format!(r#"<w:numPr><w:numId w:val="{id}"/></w:numPr>"#),
        };
        format!(
            r#"<w:style w:type="paragraph" w:styleId="{name}"><w:name w:val="{name}"/>{base}<w:pPr>{number}{indent}</w:pPr></w:style>"#
        )
    };
    let left = r#"<w:ind w:left="720"/>"#;
    let styles = [
        style("Left", "", 9, left),
        style("Hang", "", 9, r#"<w:ind w:left="720" w:hanging="300"/>"#),
        style("First", "", 9, r#"<w:ind w:firstLine="500"/>"#),
        style("Own", "", 1, left),
        style("OwnPlain", "Own", 9, ""),
        style("Above", "Left", 1, ""),
        style("Below", "Above", 9, r#"<w:ind w:left="300"/>"#),
        style("Off", "Own", 0, ""),
        style("OffOwn", "Own", 0, r#"<w:ind w:left="300"/>"#),
    ]
    .concat();
    let levels = [
        (1, r#"<w:pPr><w:ind w:left="840" w:hanging="480"/></w:pPr>"#),
        (2, ""),
        (3, r#"<w:pPr><w:ind w:left="1000"/></w:pPr>"#),
        (4, r#"<w:pPr><w:ind w:firstLine="600"/></w:pPr>"#),
    ];
    let definitions: String = levels
        .iter()
        .map(|(id, rule)| format!(r#"<w:abstractNum w:abstractNumId="{id}"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/>{rule}</w:lvl></w:abstractNum>"#))
        .chain(levels.iter().map(|(id, _)| format!(r#"<w:num w:numId="{id}"><w:abstractNumId w:val="{id}"/></w:num>"#)))
        .collect();
    let body = format!("<w:p><w:pPr>{paragraph}</w:pPr><w:r><w:t>1</w:t></w:r></w:p>");
    let bytes = lists(&styles, &definitions, &body)?;
    let (_, doc) = Package::open(&bytes)?;
    let snapshot = doc.snapshot()?;
    let model = snapshot.model();
    if let Some(label) = list_labels(model)?.first() {
        return Ok((label.indent + label.first_line, label.indent));
    }
    let (_, flow) = model.resolved_paragraph(model.order()[0])?;
    let start = flow.start.unwrap_or_default();
    Ok((start + flow.first_line.unwrap_or_default(), start))
}

/// Measured in Word 16.0.20625 in compatibility modes 12 and 15.
#[test]
fn the_indents_of_a_level_stand_directly_below_what_names_the_list_as_in_word() -> Result<()> {
    let named = |style: &str, rest: &str| format!(r#"<w:pStyle w:val="{style}"/>{rest}"#);
    let number =
        |id: u32| format!(r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="{id}"/></w:numPr>"#);
    let indent = |rest: &str| format!("{}<w:ind {rest}/>", number(1));
    for (paragraph, expected) in [
        (number(1), (360, 840)),
        (number(0), (0, 0)),
        (number(2), (600, 500)),
        (named("Left", &number(1)), (360, 840)),
        (named("Hang", &number(1)), (360, 840)),
        (named("First", &number(1)), (360, 840)),
        (named("Hang", &number(2)), (420, 720)),
        (named("Hang", &number(3)), (700, 1000)),
        (named("Hang", &number(4)), (1320, 720)),
        (named("Left", &indent(r#"w:left="100""#)), (-380, 100)),
        (named("Left", &indent(r#"w:hanging="200""#)), (640, 840)),
        (named("Left", &indent(r#"w:firstLine="300""#)), (1140, 840)),
        (
            named("Left", &indent(r#"w:left="0" w:firstLine="0""#)),
            (0, 0),
        ),
        (named("Own", ""), (240, 720)),
        (named("OwnPlain", ""), (240, 720)),
        (named("Own", &number(1)), (360, 840)),
        (named("Above", ""), (360, 840)),
        (named("Below", ""), (-180, 300)),
        (named("Own", &number(0)), (0, 0)),
        (named("Left", &number(0)), (0, 0)),
        (named("Off", ""), (0, 0)),
        (named("OffOwn", ""), (300, 300)),
    ] {
        assert_eq!(place(&paragraph)?, expected, "{paragraph}");
    }
    Ok(())
}

/// Measured in Word 16.0.20625, which does not ignore the level of a style as the standard says.
#[test]
fn a_style_stands_on_the_level_it_states_unless_a_level_links_to_it() -> Result<()> {
    let level = |index: u32, link: &str, text: &str| {
        let link = match link {
            "" => String::new(),
            name => format!(r#"<w:pStyle w:val="{name}"/>"#),
        };
        format!(
            r#"<w:lvl w:ilvl="{index}"><w:start w:val="1"/><w:numFmt w:val="decimal"/>{link}<w:lvlText w:val="{text}"/></w:lvl>"#
        )
    };
    let definitions = [
        (1, level(0, "", "%1.") + &level(1, "", "%1.%2.")),
        (2, level(0, "C", "%1)") + &level(1, "", "%1)%2)")),
    ]
    .map(|(id, levels)| {
        format!(r#"<w:abstractNum w:abstractNumId="{id}">{levels}</w:abstractNum>"#)
    })
    .concat()
        + r#"<w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num>"#;
    let styles = [("A", 1, 0), ("B", 1, 1), ("C", 2, 1), ("D", 1, 7)]
        .map(|(name, number, level)| {
            format!(
                r#"<w:style w:type="paragraph" w:styleId="{name}"><w:name w:val="{name}"/><w:pPr><w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="{number}"/></w:numPr></w:pPr></w:style>"#
            )
        })
        .concat();
    let body = ["A", "B", "B", "A", "B", "C", "D"]
        .map(|name| {
            format!(
                r#"<w:p><w:pPr><w:pStyle w:val="{name}"/></w:pPr><w:r><w:t>{name}</w:t></w:r></w:p>"#
            )
        })
        .concat();
    let (_, doc) = Package::open(&lists(&styles, &definitions, &body)?)?;
    assert_eq!(
        labels(&doc.snapshot()?)?,
        ["1.", "1.1.", "1.2.", "2.", "2.1.", "1)"]
    );
    Ok(())
}
