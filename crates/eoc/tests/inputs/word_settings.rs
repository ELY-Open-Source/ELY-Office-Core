use super::*;
use eoc_model::{
    Capability, CharacterSpacingControl, DiagnosticKind, DocumentGrid, GridKind, LineSpacing,
    Location, ParagraphFlow, ParagraphProperties, Section, WordSettings,
};

const MAIN: &str = "entry/body.xml";
const SETTINGS: &str = "x/1.xml";
const STYLES: &str = "x/2.xml";
const P: &str = "<d:p><d:r><d:t>1</d:t></d:r></d:p>";
const MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";

pub(super) fn fixture(
    class: Conformance,
    body: &str,
    settings: &str,
    styles: &str,
) -> Result<Vec<u8>> {
    let (w, rel) = match class {
        Strict => (
            "http://purl.oclc.org/ooxml/wordprocessingml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        ),
    };
    let mut files = vec![("_rels/.rels", links(rel, &[("a", "officeDocument", MAIN)]))];
    let mut types = format!(
        r#"<Types xmlns="{TYPES}"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/{MAIN}" ContentType="{MIME}.document.main+xml"/>"#
    );
    let ns = format!(
        r#"xmlns:d="{w}" xmlns:x="urn:x" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="x""#
    );
    files.push((
        MAIN,
        format!("<d:document {ns}><d:body>{body}</d:body></d:document>"),
    ));
    // These files state that they add no spacing, so that Word and EOC do not take their own.
    let none = "<d:pPrDefault/>";
    let styles = if styles.contains("pPrDefault") {
        styles.to_owned()
    } else if let Some((before, after)) = styles.split_once("</d:docDefaults>") {
        format!("{before}{none}</d:docDefaults>{after}")
    } else {
        format!("<d:docDefaults>{none}</d:docDefaults>{styles}")
    };
    let styles = styles.as_str();
    let mut entries = Vec::new();
    for (id, path, kind, xml) in [
        ("s", SETTINGS, "settings", settings),
        ("t", STYLES, "styles", styles),
    ] {
        if !xml.is_empty() {
            entries.push((id, kind, format!("/{path}")));
            files.push((path, format!("<d:{kind} {ns}>{xml}</d:{kind}>")));
            types.push_str(&format!(
                r#"<Override PartName="/{path}" ContentType="{MIME}.{kind}+xml"/>"#
            ));
        }
    }
    if !entries.is_empty() {
        let bindings: Vec<_> = entries
            .iter()
            .map(|(id, kind, path)| (*id, *kind, path.as_str()))
            .collect();
        files.push(("entry/_rels/body.xml.rels", links(rel, &bindings)));
    }
    types.push_str("</Types>");
    files.push(("[Content_Types].xml", types));
    pack(files)
}

fn mode(value: u32) -> String {
    format!(
        r#"<d:compatSetting d:name="compatibilityMode" d:uri="http://schemas.microsoft.com/office/word" d:val="{value}"/>"#
    )
}

fn settings(snapshot: &Snapshot) -> &WordSettings {
    snapshot.model().word_settings()
}

#[test]
fn microsoft_layout_switches_and_theme_languages_survive_local_changes() -> Result<()> {
    let setting = |name: &str, value: &str| {
        format!(
            r#"<d:compatSetting d:name="{name}" d:val="{value}" d:uri="http://schemas.microsoft.com/office/word"/>"#
        )
    };
    let ot = setting("enableOpenTypeFeatures", "1");
    let hyphen = setting("allowHyphenationAtTrackBottom", "false");
    let legacy = setting("useWord2013TrackBottomHyphenation", "0");
    let foreign = ot
        .replace("http://schemas.microsoft.com/office/word", "urn:x")
        .replace("\"1\"", "\"0\"");
    let xml = format!(
        r#"<d:compat>{ot}{hyphen}{legacy}{foreign}</d:compat><d:themeFontLang d:val="en-US" d:eastAsia="zh-CN" d:bidi="ar-SA"/>"#
    );
    for class in [Strict, Transitional] {
        let bytes = fixture(class, P, &xml, "")?;
        let (package, doc) = Package::open(&bytes)?;
        let snapshot = doc.snapshot()?;
        let initial = settings(&snapshot);
        assert_eq!(initial.theme_language.as_deref(), Some("en-US"));
        assert_eq!(initial.theme_asian_language.as_deref(), Some("zh-CN"));
        assert_eq!(initial.theme_complex_language.as_deref(), Some("ar-SA"));
        assert_eq!(
            initial.compatibility.get("enableOpenTypeFeatures"),
            Some(&true)
        );
        assert_eq!(
            initial.compatibility.get("allowHyphenationAtTrackBottom"),
            Some(&false)
        );
        assert_eq!(
            initial
                .compatibility
                .get("useWord2013TrackBottomHyphenation"),
            Some(&false)
        );
        assert_eq!(
            snapshot
                .model()
                .diagnostics()
                .filter(|d| d.kind == DiagnosticKind::UnknownLayoutOption)
                .count(),
            1
        );
        let id = snapshot.model().order()[0];
        let edited = doc.edit(snapshot.version(), |tx| {
            tx.replace(id, Object::Paragraph("2".into()))
        })?;
        let out = package.encode(&edited)?;
        assert_eq!(part(&out, SETTINGS)?, part(&bytes, SETTINGS)?);
        let (_, copy) = Package::open(&out)?;
        assert_eq!(settings(&copy.snapshot()?), initial);
        let one = fixture(class, P, r#"<d:themeFontLang d:eastAsia="zh-CN"/>"#, "")?;
        let (_, copy) = Package::open(&one)?;
        let one = copy.snapshot()?;
        assert_eq!(
            settings(&one).theme_asian_language.as_deref(),
            Some("zh-CN")
        );
        assert!(
            settings(&one).theme_language.is_none()
                && settings(&one).theme_complex_language.is_none()
        );
        for bad in [
            format!("<d:compat>{ot}{ot}</d:compat>"),
            format!(
                "<d:compat>{}</d:compat>",
                setting("allowHyphenationAtTrackBottom", "2")
            ),
            "<d:themeFontLang/><d:themeFontLang/>".into(),
        ] {
            assert_eq!(
                Package::open(&fixture(class, P, &bad, "")?).err(),
                Some(Error::InvalidPackage)
            );
        }
    }
    Ok(())
}

fn props(snapshot: &Snapshot, index: usize) -> Result<&ParagraphProperties> {
    let m = snapshot.model();
    Ok(m.paragraph_properties(m.order()[index])?)
}

#[test]
fn settings_are_independent_of_sections_and_implicit_modes_stay_implicit() -> Result<()> {
    for class in [Strict, Transitional] {
        let empty = fixture(class, P, "", "")?;
        let (package, doc) = Package::open(&empty)?;
        let original = doc.snapshot()?;
        assert!(original.model().has_word_settings());
        assert_eq!(settings(&original), &WordSettings::default());
        assert_eq!(settings(&original).mode(), 12);
        let p = original.model().order()[0];
        let edited = doc.edit(original.version(), |tx| {
            tx.replace(p, Object::Paragraph("2".into()))
        })?;
        let saved = package.encode(&edited)?;
        assert!(!part(&saved, "[Content_Types].xml")?.contains(".settings+xml"));
        for n in [None, Some(11), Some(12), Some(14), Some(15)] {
            let entry = n.map(mode).unwrap_or_default();
            let xml = format!(
                r#"<d:defaultTabStop d:val="36pt"/><d:autoHyphenation d:val="false"/><d:hyphenationZone d:val="120"/><d:characterSpacingControl d:val="compressPunctuationAndJapaneseKana"/><d:compat><d:doNotExpandShiftReturn/><d:suppressTopSpacing d:val="0"/><d:usePrinterMetrics d:val="on"/>{entry}</d:compat>"#
            );
            let input = fixture(class, P, &xml, "")?;
            let mut session = Session::default();
            let id = session.open_bytes(&input)?;
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            let initial = settings(&before);
            assert_eq!(initial.compatibility_mode, n);
            assert_eq!(initial.mode(), n.unwrap_or(12));
            assert!(initial.enabled("usePrinterMetrics"));
            assert_eq!(initial.default_tab_stop, Some(720));
            assert_eq!(initial.auto_hyphenation, Some(false));
            assert_eq!(initial.hyphenation_zone, Some(120));
            assert_eq!(
                initial.character_spacing_control,
                Some(CharacterSpacingControl::CompressPunctuationAndJapaneseKana)
            );
            assert_eq!(initial.compatibility.get("usePrinterMetrics"), Some(&true));
            assert_eq!(
                initial.compatibility.get("suppressTopSpacing"),
                Some(&false)
            );
            assert_eq!(
                initial.compatibility.get("doNotExpandShiftReturn"),
                Some(&true)
            );
            assert!(!initial.compatibility.contains_key("suppressBottomSpacing"));
            assert!(
                !before
                    .model()
                    .diagnostics()
                    .any(|d| d.kind == DiagnosticKind::UnknownLayoutOption)
            );
            let p = before.model().order()[0];
            let edited = doc.edit(before.version(), |tx| {
                tx.replace(p, Object::Paragraph("形式".into()))
            })?;
            let output = session.encode(&edited, SaveTarget::NewFile)?;
            assert_eq!(part(&output, SETTINGS)?, part(&input, SETTINGS)?);
            let (package, copy) = Package::open(&output)?;
            assert_eq!(package.input(), Input::Document(Docx(class)));
            assert_eq!(settings(&copy.snapshot()?), initial);
        }
    }
    Ok(())
}

#[test]
fn unknown_options_keep_exact_sources_across_batch_loading_and_margin_edits() -> Result<()> {
    let other = r#"<d:compatSetting d:name="compatibilityMode" d:uri="urn:x" d:val="11"/>"#;
    let unknown = r#"<x:usePrinterMetrics d:val="true"/>"#;
    let future = mode(16);
    let xml = format!(
        r#"<d:compat><d:usePrinterMetrics d:val="off"/>{other}{unknown}{future}</d:compat>"#
    );
    let body =
        format!(r#"{P}{P}<d:sectPr><d:docGrid d:type="lines" d:linePitch="360"/></d:sectPr>"#);
    for class in [Strict, Transitional] {
        let input = fixture(class, &body, &xml, "")?;
        let raw = part(&input, SETTINGS)?;
        let mut session = Session::default();
        let id = session.open_first_bytes(&input, 1)?;
        let first = session.document(id)?.snapshot()?;
        let batch = session.prepare_load(id, 1)?.ok_or(Error::Incomplete)?;
        session.publish_load(id, batch)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        for snapshot in [&first, &before] {
            assert_eq!(settings(snapshot).compatibility_mode, Some(16));
            assert_eq!(
                settings(snapshot).compatibility.get("usePrinterMetrics"),
                Some(&false)
            );
            let mut sources = Vec::new();
            for issue in snapshot
                .model()
                .diagnostics()
                .filter(|d| d.kind == DiagnosticKind::UnknownLayoutOption)
            {
                let Location::Source {
                    part,
                    bytes,
                    object: None,
                } = &issue.location
                else {
                    return Err(Error::InvalidPackage);
                };
                assert_eq!(part.as_ref(), SETTINGS);
                assert!(!issue.blocks_save);
                sources.push(&raw[bytes.clone()]);
            }
            assert_eq!(sources, [other, unknown, future.as_str()]);
        }
        let first = before.model().order()[0];
        assert_eq!(before.model().capability(first)?, Capability::Editable);
        let mut next = props(&before, 0)?.clone();
        next.section.as_mut().unwrap().page.mirror = true;
        let changed = doc.edit(before.version(), |tx| {
            tx.set_paragraph_properties(first, next)
        })?;
        let output = session.encode(&changed, SaveTarget::NewFile)?;
        let updated = part(&output, SETTINGS)?;
        assert!(updated.contains(&xml) && updated.contains("mirrorMargins"));
        let (_, copy) = Package::open(&output)?;
        let reopened = copy.snapshot()?;
        assert_eq!(settings(&reopened), settings(&before));
        assert!(props(&reopened, 0)?.section.as_ref().unwrap().page.mirror);
        let undo = doc.undo(changed.version())?;
        assert_eq!(
            part(&session.encode(&undo, SaveTarget::NewFile)?, SETTINGS)?,
            raw
        );
    }
    Ok(())
}

#[test]
fn style_and_direct_spacing_keep_units_false_overrides_and_unmodified_attributes() -> Result<()> {
    let styles = r#"<d:style d:type="paragraph" d:styleId="P1"><d:name d:val="P1"/><d:pPr><d:kinsoku/><d:wordWrap d:val="0"/><d:snapToGrid/><d:spacing d:beforeLines="150" d:afterAutospacing="1" d:line="360" d:lineRule="auto"/><d:contextualSpacing/></d:pPr></d:style><d:style d:type="paragraph" d:styleId="P2"><d:name d:val="P2"/><d:basedOn d:val="P1"/><d:pPr><d:autoSpaceDN/></d:pPr></d:style>"#;
    let spacing = r#"<d:spacing d:before="240" d:beforeAutospacing="off" d:after="15pt" d:afterLines="75" d:afterAutospacing="false" x:k="2"/>"#;
    let body = format!(
        r#"<d:p><d:pPr><d:pStyle d:val="P2"/><d:kinsoku d:val="false"/><d:snapToGrid d:val="0"/>{spacing}<d:contextualSpacing d:val="off"/></d:pPr><d:r><d:t>1</d:t></d:r></d:p><d:p><d:pPr><d:pStyle d:val="P1"/></d:pPr></d:p>"#
    );
    for class in [Strict, Transitional] {
        let input = fixture(class, &body, "", styles)?;
        let (package, doc) = Package::open(&input)?;
        let before = doc.snapshot()?;
        let p = before.model().order()[0];
        let mut direct = props(&before, 0)?.clone();
        assert_eq!(direct.flow.before, Some(240));
        assert_eq!(direct.flow.after, Some(300));
        assert_eq!(direct.flow.before_auto, Some(false));
        assert_eq!(direct.flow.before_lines, None);
        assert_eq!(direct.flow.after_auto, Some(false));
        assert_eq!(direct.flow.after_lines, Some(75));
        let (_, flow) = before.model().resolved_paragraph(p)?;
        assert_eq!(flow.before_lines, Some(150));
        assert_eq!(flow.after_auto, Some(false));
        assert_eq!(flow.snap_to_grid, Some(false));
        assert_eq!(flow.contextual_spacing, Some(false));
        assert_eq!(flow.kinsoku, Some(false));
        assert_eq!(flow.word_wrap, Some(false));
        assert_eq!(flow.auto_space_dn, Some(true));
        assert_eq!(flow.line, Some(LineSpacing::Auto(360)));
        let key = before.model().style_by_key("P1").unwrap();
        let mut definition = before.model().named_style(key)?.unwrap().clone();
        let base = before.model().style(key)?.clone();
        definition.flow.before_lines = Some(125);
        direct.flow.before = Some(400);
        direct.flow.snap_to_grid = None;
        direct.flow.after_auto = Some(true);
        let next = doc.edit(before.version(), |tx| {
            tx.update_named_style(key, definition, base)?;
            tx.set_paragraph_properties(p, direct.clone())
        })?;
        let saved = package.encode(&next)?;
        assert_eq!(
            part(&saved, STYLES)?,
            part(&input, STYLES)?.replace("150", "125")
        );
        let updated = spacing.replace("240", "400").replace("false", "1");
        let main = part(&saved, MAIN)?;
        assert!(main.contains(&updated));
        assert!(!main.contains("snapToGrid"));
        let (_, copy) = Package::open(&saved)?;
        let after = copy.snapshot()?;
        assert_eq!(props(&after, 0)?, &direct);
        let (_, resolved) = after.model().resolved_paragraph(after.model().order()[0])?;
        assert_eq!(resolved.before_lines, Some(125));
        assert_eq!(resolved.snap_to_grid, Some(true));
        assert_eq!(resolved.after_auto, Some(true));
        assert_eq!(resolved.after_lines, Some(75));
        let undo = doc.undo(next.version())?;
        assert_eq!(part(&package.encode(&undo)?, MAIN)?, part(&input, MAIN)?);
        let redo = doc.redo(undo.version())?;
        assert_eq!(part(&package.encode(&redo)?, MAIN)?, main);
    }
    Ok(())
}

#[test]
fn paragraph_break_options_can_be_added_and_cleared_on_an_empty_paragraph() -> Result<()> {
    let flow = ParagraphFlow {
        before: Some(120),
        after: Some(180),
        before_lines: Some(0),
        after_lines: Some(125),
        before_auto: Some(true),
        after_auto: Some(false),
        line: Some(LineSpacing::AtLeast(320)),
        contextual_spacing: Some(true),
        suppress_auto_hyphens: Some(false),
        kinsoku: Some(true),
        word_wrap: Some(false),
        overflow_punct: Some(true),
        top_line_punct: Some(false),
        auto_space_de: Some(true),
        auto_space_dn: Some(false),
        bidi: Some(true),
        adjust_right_indent: Some(false),
        snap_to_grid: Some(true),
        ..Default::default()
    };
    for class in [Strict, Transitional] {
        let input = fixture(class, "<d:p/>", "", "")?;
        let (package, doc) = Package::open(&input)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let mut target = props(&before, 0)?.clone();
        target.flow = flow.clone();
        let next = doc.edit(before.version(), |tx| {
            tx.set_paragraph_properties(id, target)
        })?;
        let output = package.encode(&next)?;
        let main = part(&output, MAIN)?;
        let xml = roxmltree::Document::parse(&main).unwrap();
        let tags: Vec<_> = xml
            .descendants()
            .find(|n| n.tag_name().name() == "pPr")
            .unwrap()
            .children()
            .filter(|n| n.is_element())
            .map(|n| n.tag_name().name())
            .collect();
        assert_eq!(
            tags,
            [
                "suppressAutoHyphens",
                "kinsoku",
                "wordWrap",
                "overflowPunct",
                "topLinePunct",
                "autoSpaceDE",
                "autoSpaceDN",
                "bidi",
                "adjustRightInd",
                "snapToGrid",
                "spacing",
                "contextualSpacing"
            ]
        );
        let (package, copy) = Package::open(&output)?;
        let saved = copy.snapshot()?;
        assert_eq!(props(&saved, 0)?.flow, flow);
        let id = saved.model().order()[0];
        let mut target = props(&saved, 0)?.clone();
        target.flow = ParagraphFlow::default();
        let clear = copy.edit(saved.version(), |tx| {
            tx.set_paragraph_properties(id, target)
        })?;
        let bytes = package.encode(&clear)?;
        let main = part(&bytes, MAIN)?;
        for tag in tags {
            assert!(!main.contains(tag));
        }
        let (_, copy) = Package::open(&bytes)?;
        assert_eq!(props(&copy.snapshot()?, 0)?.flow, ParagraphFlow::default());
    }
    Ok(())
}

#[test]
fn partial_grid_edits_respect_section_starts_and_preserve_extension_attributes() -> Result<()> {
    let first =
        r#"<d:docGrid d:type="snapToChars" d:linePitch="0360" d:charSpace="-2048" x:k="1"/>"#;
    let second = r#"<d:docGrid d:linePitch="400"/>"#;
    let body = format!(
        "<d:p><d:pPr><d:sectPr>{first}</d:sectPr></d:pPr></d:p>{P}<d:sectPr>{second}</d:sectPr>"
    );
    for class in [Strict, Transitional] {
        let input = fixture(class, &body, "", "")?;
        let (package, doc) = Package::open(&input)?;
        let before = doc.snapshot()?;
        let mut a = props(&before, 0)?.clone();
        let mut b = props(&before, 1)?.clone();
        let grid = a.section.as_mut().unwrap().grid.as_mut().unwrap();
        assert_eq!(grid.kind, Some(GridKind::SnapToChars));
        assert_eq!(grid.line_pitch, Some(360));
        assert_eq!(grid.char_space, Some(-2048));
        grid.char_space = Some(4096);
        let grid = b.section.as_mut().unwrap().grid.as_mut().unwrap();
        assert_eq!(grid.kind, None);
        assert_eq!(grid.line_pitch, Some(400));
        assert_eq!(grid.char_space, None);
        grid.kind = Some(GridKind::LinesAndChars);
        grid.line_pitch = None;
        grid.char_space = Some(0);
        let &[head, tail] = before.model().order() else {
            return Err(Error::InvalidPackage);
        };
        let changed = doc.edit(before.version(), |tx| {
            tx.set_paragraph_properties(head, a.clone())?;
            tx.set_paragraph_properties(tail, b.clone())
        })?;
        let output = package.encode(&changed)?;
        let main = part(&output, MAIN)?;
        assert!(main.contains(&first.replace("-2048", "4096")));
        assert!(!main.contains("400"));
        let (_, copy) = Package::open(&output)?;
        let saved = copy.snapshot()?;
        assert_eq!(props(&saved, 0)?, &a);
        assert_eq!(props(&saved, 1)?, &b);
        a.section.as_mut().unwrap().grid = None;
        let remove = doc.edit(changed.version(), |tx| tx.set_paragraph_properties(head, a))?;
        assert_eq!(package.encode(&remove), Err(Error::Unrepresentable));
        assert_eq!(part(&package.encode(&before)?, MAIN)?, part(&input, MAIN)?);
    }
    Ok(())
}

#[test]
fn new_grids_distinguish_explicit_default_from_removal() -> Result<()> {
    for class in [Strict, Transitional] {
        for kind in [
            GridKind::Default,
            GridKind::Lines,
            GridKind::LinesAndChars,
            GridKind::SnapToChars,
        ] {
            let mut session = Session::default();
            let owner = session.create(Docx(class))?;
            let doc = session.document(owner)?;
            let before = doc.snapshot()?;
            let id = before.model().order()[0];
            let grid = DocumentGrid {
                kind: Some(kind),
                line_pitch: Some(420),
                char_space: Some(-1024),
            };
            let mut next = props(&before, 0)?.clone();
            next.section = Some(Box::new(Section {
                grid: Some(grid),
                ..Section::default()
            }));
            let changed = doc.edit(before.version(), |tx| tx.set_paragraph_properties(id, next))?;
            let output = session.encode(&changed, SaveTarget::NewFile)?;
            let (package, copy) = Package::open(&output)?;
            let saved = copy.snapshot()?;
            let mut restored = props(&saved, 0)?.clone();
            let section = restored.section.as_mut().unwrap();
            assert_eq!(section.grid.as_ref(), Some(&grid));
            section.grid = None;
            let p = saved.model().order()[0];
            let no_grid = copy.edit(saved.version(), |tx| {
                tx.set_paragraph_properties(p, restored)
            })?;
            let bytes = package.encode(&no_grid)?;
            assert!(!part(&bytes, "word/document.xml")?.contains("docGrid"));
            let (_, reopened) = Package::open(&bytes)?;
            let snapshot = reopened.snapshot()?;
            assert!(
                props(&snapshot, 0)?
                    .section
                    .as_ref()
                    .unwrap()
                    .grid
                    .is_none()
            );
        }
    }
    Ok(())
}

#[test]
fn malformed_known_settings_or_grid_lengths_do_not_become_unspecified() -> Result<()> {
    for class in [Strict, Transitional] {
        let m = mode(15);
        for xml in [
            format!("<d:compat>{m}{m}</d:compat>"),
            format!("<d:compat>{}</d:compat>", m.replace("15", "-1")),
            "<d:compat><d:usePrinterMetrics/><d:usePrinterMetrics/></d:compat>".to_owned(),
            r#"<d:compat><d:usePrinterMetrics d:val="2"/></d:compat>"#.to_owned(),
            "<d:compat/><d:compat/>".to_owned(),
            r#"<d:hyphenationZone d:val="-1"/>"#.to_owned(),
            "<d:defaultTabStop/>".to_owned(),
        ] {
            let input = fixture(class, P, &xml, "")?;
            assert_eq!(Package::open(&input).err(), Some(Error::InvalidPackage));
        }
        for xml in [
            r#"<d:spacing d:beforeLines="0.5"/>"#,
            r#"<d:spacing d:afterAutospacing="2"/>"#,
            r#"<d:snapToGrid/><d:snapToGrid/>"#,
            r#"<d:sectPr><d:docGrid d:linePitch="18pt"/></d:sectPr>"#,
            r#"<d:sectPr><d:docGrid d:charSpace="2147483648"/></d:sectPr>"#,
            r#"<d:sectPr><d:docGrid/><d:docGrid/></d:sectPr>"#,
        ] {
            let input = fixture(class, &format!("<d:p><d:pPr>{xml}</d:pPr></d:p>"), "", "")?;
            assert_eq!(Package::open(&input).err(), Some(Error::InvalidPackage));
        }
    }
    Ok(())
}

/// Word 16.0.20625 lays out 28 files alike in mode 15 whether these settings are 1 or missing.
#[test]
fn settings_that_mode_15_follows_anyway_are_not_reported() -> Result<()> {
    for name in [
        "overrideTableStyleFontSizeAndJustification",
        "doNotFlipMirrorIndents",
        "differentiateMultirowTableHeaders",
    ] {
        for (number, value, reports) in [(15, "1", 0), (15, "0", 1), (14, "1", 1)] {
            let setting = mode(number).replace("compatibilityMode", name).replace(
                &format!(r#"d:val="{number}""#),
                &format!(r#"d:val="{value}""#),
            );
            let xml = format!("<d:compat>{}{setting}</d:compat>", mode(number));
            let (_, doc) = Package::open(&fixture(Transitional, P, &xml, "")?)?;
            let snapshot = doc.snapshot()?;
            let found = snapshot.model().diagnostics();
            let found = found.filter(|d| d.kind == DiagnosticKind::UnknownLayoutOption);
            assert_eq!(found.count(), reports, "{name} {value} in mode {number}");
        }
    }
    Ok(())
}

/// What Word writes into a new file, so that it shows one of ours in the same fonts and by the same rules.
#[test]
fn a_new_document_names_its_fonts_and_rules_and_nothing_unknown() -> Result<()> {
    for class in [Strict, Transitional] {
        let (package, doc) = Package::create(Docx(class))?;
        let first = doc.snapshot()?;
        let edited = doc.edit(first.version(), |tx| {
            tx.replace(
                first.model().order()[0],
                Object::Paragraph("A\u{4e2d}".into()),
            )
        })?;
        let (_, again) = Package::open(&package.encode(&edited)?)?;
        for snapshot in [edited, again.snapshot()?] {
            let model = snapshot.model();
            assert_eq!(model.diagnostics().count(), 0);
            assert_eq!(settings(&snapshot).mode(), 15);
            assert_eq!(settings(&snapshot).default_flow, ParagraphFlow::default());
            let text = eoc_model::EditTarget::Object(model.order()[0]);
            let fonts: Vec<_> = (model.layout_formats(text)?.into_iter())
                .map(|run| (run.format.font_family, run.format.font_size_hundredths_pt))
                .map(|(family, size)| (family.unwrap(), size.unwrap().get()))
                .collect();
            assert_eq!(
                fonts,
                [("Aptos".to_owned(), 1200), ("等线".to_owned(), 1200)]
            );
        }
    }
    Ok(())
}

#[test]
fn a_converted_word_file_keeps_the_defaults_and_the_mode_of_its_source() -> Result<()> {
    let styles = r#"<d:docDefaults><d:rPrDefault><d:rPr><d:rFonts d:ascii="A" d:hAnsi="A" d:eastAsia="B" d:cs="C"/><d:sz d:val="20"/></d:rPr></d:rPrDefault><d:pPrDefault><d:pPr><d:spacing d:after="100"/><d:jc d:val="center"/></d:pPr></d:pPrDefault></d:docDefaults>"#;
    let body = "<d:p><d:r><d:t>1\u{4e2d}</d:t></d:r></d:p>";
    for number in [12, 14, 15] {
        let xml = format!("<d:compat>{}</d:compat>", mode(number));
        let (package, doc) = Package::open(&fixture(Transitional, body, &xml, styles)?)?;
        let source = doc.snapshot()?;
        let plan = package.plan_conversion(&source, Docx(Strict))?;
        let (_, copy) = Package::open(&plan.encode_confirmed()?)?;
        let copy = copy.snapshot()?;
        let (old, new) = (settings(&source), settings(&copy));
        assert_eq!(new.mode(), number);
        assert_eq!(new.default_format, old.default_format);
        assert_eq!(new.default_flow, old.default_flow);
        assert_eq!(new.default_paragraph, old.default_paragraph);
        let fonts = |snapshot: &Snapshot| -> Result<Vec<_>> {
            let model = snapshot.model();
            let runs = model.layout_formats(eoc_model::EditTarget::Object(model.order()[0]))?;
            Ok(runs.into_iter().map(|run| run.format.font_family).collect())
        };
        assert_eq!(fonts(&copy)?, [Some("A".to_owned()), Some("B".to_owned())]);
        assert_eq!(fonts(&copy)?, fonts(&source)?);
        assert_eq!(copy.model().diagnostics().count(), 0);
    }
    Ok(())
}

#[test]
fn the_place_of_equations_comes_from_the_settings_for_mathematics() -> Result<()> {
    use eoc_model::EquationAlignment::{Group, Left, Right};
    for class in [Strict, Transitional] {
        let math = match class {
            Strict => "http://purl.oclc.org/ooxml/officeDocument/math",
            Transitional => "http://schemas.openxmlformats.org/officeDocument/2006/math",
        };
        for (value, side) in [
            ("left", Some(Left)),
            ("right", Some(Right)),
            ("centerGroup", Some(Group)),
            ("nowhere", None),
        ] {
            let xml = format!(
                r#"<q:mathPr xmlns:q="{math}"><q:mathFont q:val="Cambria Math"/><q:lMargin q:val="500"/><q:rMargin q:val="wide"/><q:defJc q:val="{value}"/><q:wrapIndent q:val="600"/></q:mathPr>"#
            );
            let (_, document) = Package::open(&fixture(class, P, &xml, "")?)?;
            let snapshot = document.snapshot()?;
            let found = settings(&snapshot);
            assert_eq!(found.equation_alignment, side);
            assert_eq!(found.equation_margins, [500, 0]);
            assert_eq!(found.equation_indent, Some(600));
        }
    }
    Ok(())
}
