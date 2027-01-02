use std::io::{Cursor, Read, Write};

use eoc::model::{
    DiagnosticKind, ModelError, NamedStyle, Object, Snapshot, Style, StyleKind, Theme, ThemeColor,
    ThemeColor::*, ThemeFont,
};
use eoc::{
    Conformance::{self, Strict, Transitional},
    FileError, FileFormat, SaveTarget, Session,
};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

type Result<T> = std::result::Result<T, FileError>;
const MAIN: &str = "word/document.xml";
const TYPES: &str = "[Content_Types].xml";
const LINKS: &str = "word/_rels/document.xml.rels";
const SETTINGS: &str = "word/settings.xml";
const THEME: &str = "x/t.xml";
const TYPE: &str = "application/vnd.openxmlformats-officedocument.theme+xml";

fn namespaces(class: Conformance) -> (&'static str, &'static str, &'static str) {
    match class {
        Strict => (
            "http://purl.oclc.org/ooxml/wordprocessingml/main",
            "http://purl.oclc.org/ooxml/drawingml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
            "http://schemas.openxmlformats.org/drawingml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        ),
    }
}

fn sparse() -> Theme {
    Theme {
        major: "F1 & F2".into(),
        minor: "F<3>".into(),
        colors: [
            (Dark1, [17, 34, 51]),
            (Accent1, [68, 85, 102]),
            (FollowedHyperlink, [119, 136, 153]),
        ]
        .into(),
    }
}

fn part(bytes: &[u8], name: &str) -> Result<String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let mut value = String::new();
    archive.by_name(name)?.read_to_string(&mut value)?;
    Ok(value)
}

fn related(bytes: &[u8], class: Conformance, kind: &str) -> Result<String> {
    let links = part(bytes, LINKS)?;
    let document = roxmltree::Document::parse(&links).unwrap();
    let ty = format!("{}/{kind}", namespaces(class).2);
    let mut entries = document
        .descendants()
        .filter(|n| n.attribute("Type") == Some(ty.as_str()));
    let entry = entries.next().unwrap();
    assert!(entries.next().is_none());
    assert_ne!(entry.attribute("TargetMode"), Some("External"));
    Ok(entry
        .attribute("Target")
        .unwrap()
        .trim_start_matches('/')
        .to_owned())
}

fn create(class: Conformance) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let file = session.create(FileFormat::Docx(class))?;
    let doc = session.document(file)?;
    let base = doc.snapshot()?;
    assert!(base.model().theme().is_none());
    let snapshot = doc.edit(base.version(), |tx| {
        tx.set_theme(sparse())?;
        tx.replace(base.model().order()[0], Object::Paragraph("1".into()))?;
        tx.insert(Object::Paragraph("2".into())).map(drop)
    })?;
    session.encode(&snapshot, SaveTarget::NewFile)
}

fn theme(snapshot: &Snapshot) -> &Theme {
    snapshot.model().theme().unwrap()
}

#[test]
fn new_theme_is_a_complete_internal_part_and_late_paragraphs_share_it() -> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = create(class)?;
        let path = related(&bytes, class, "theme")?;
        let types = part(&bytes, TYPES)?;
        let entries = roxmltree::Document::parse(&types).unwrap();
        assert!(
            entries
                .descendants()
                .any(|n| n.attribute("ContentType") == Some(TYPE)
                    && n.attribute("PartName").and_then(|s| s.strip_prefix('/'))
                        == Some(path.as_str()))
        );
        let text = part(&bytes, &path)?;
        let doc = roxmltree::Document::parse(&text).unwrap();
        let a = namespaces(class).1;
        assert!(doc.root_element().has_tag_name((a, "theme")));
        let palette = doc
            .descendants()
            .find(|n| n.has_tag_name((a, "clrScheme")))
            .unwrap();
        let roles = palette
            .children()
            .filter(|n| n.is_element())
            .map(|n| n.tag_name().name())
            .collect::<Vec<_>>();
        assert_eq!(
            roles,
            [
                "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5",
                "accent6", "hlink", "folHlink"
            ]
        );
        assert!(doc.descendants().any(|n| n.has_tag_name((a, "fmtScheme"))));
        let mut session = Session::default();
        let key = session.open_first_bytes(&bytes, 1)?;
        let first = session.document(key)?.snapshot()?;
        assert_eq!(theme(&first).colors.len(), 12);
        assert_eq!(theme(&first).font(ThemeFont::Major), sparse().major);
        assert_eq!(theme(&first).font(ThemeFont::Minor), sparse().minor);
        for (slot, rgb) in sparse().colors {
            assert_eq!(theme(&first).colors[&slot], rgb);
        }
        let batch = session.prepare_load(key, 1)?.unwrap();
        session.publish_load(key, batch)?;
        let doc = session.document(key)?;
        let current = doc.snapshot()?;
        assert_eq!(theme(&first), theme(&current));
        let mut revised = theme(&current).clone();
        revised.minor = "F4".into();
        revised.colors.insert(Hyperlink, [0, 1, 2]);
        let changed = doc.edit(current.version(), |tx| tx.set_theme(revised.clone()))?;
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        assert_eq!(related(&saved, class, "theme")?, path);
        assert_eq!(part(&saved, MAIN)?, part(&bytes, MAIN)?);
        assert_eq!(part(&saved, LINKS)?, part(&bytes, LINKS)?);
        let mut copy = Session::default();
        let id = copy.open_bytes(&saved)?;
        assert_eq!(theme(&copy.document(id)?.snapshot()?), &revised);
        let undone = doc.undo(changed.version())?;
        assert_eq!(
            part(&session.encode(&undone, SaveTarget::NewFile)?, &path)?,
            text
        );
        assert_eq!(theme(&doc.redo(undone.version())?), &revised);
    }
    Ok(())
}

fn fixture(
    class: Conformance,
    mapping: &str,
    update: impl FnOnce(String) -> String,
) -> Result<Vec<u8>> {
    let bytes = create(class)?;
    let path = related(&bytes, class, "theme")?;
    let (w, _, _) = namespaces(class);
    let content = update(part(&bytes, &path)?);
    let mut links = part(&bytes, LINKS)?.replace(&format!("/{path}"), &format!("/{THEME}"));
    let mut types = part(&bytes, TYPES)?.replace(&format!("/{path}"), &format!("/{THEME}"));
    if !mapping.is_empty() {
        // The settings of the new document give way to these.
        for text in [&mut links, &mut types] {
            assert!(text.contains("/word/settings.xml"));
            *text = text.replace("/word/settings.xml", &format!("/{SETTINGS}"));
        }
    }
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let mut add = |name: &str, data: &[u8]| -> Result<()> {
        out.start_file(name, SimpleFileOptions::default())?;
        out.write_all(data)?;
        Ok(())
    };
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let mut value = Vec::new();
        entry.read_to_end(&mut value)?;
        match entry.name()?.as_ref() {
            LINKS => add(LINKS, links.as_bytes())?,
            TYPES => add(TYPES, types.as_bytes())?,
            s if s == path => add(THEME, content.as_bytes())?,
            "word/settings.xml" if !mapping.is_empty() => {}
            name => add(name, &value)?,
        }
    }
    if !mapping.is_empty() {
        add(
            SETTINGS,
            format!(r#"<w:settings xmlns:w="{w}"><w:clrSchemeMapping {mapping}/></w:settings>"#)
                .as_bytes(),
        )?;
    }
    Ok(out.finish()?.into_inner())
}

fn replace_color(mut source: String, slot: &str, child: &str) -> String {
    let range = roxmltree::Document::parse(&source)
        .unwrap()
        .descendants()
        .find(|n| n.tag_name().name() == slot)
        .unwrap()
        .first_element_child()
        .unwrap()
        .range();
    source.replace_range(range, child);
    source
}

#[test]
fn remapped_colors_and_linear_light_transforms_preserve_the_unedited_theme_tree() -> Result<()> {
    for class in [Strict, Transitional] {
        let map = r#"w:t1="light1" w:bg1="dark1" w:accent1="accent2" w:accent2="accent1""#;
        let half = if class == Strict { "50%" } else { "50000" };
        let extra = r#"<a:font script="Hans" typeface="F5"/>"#;
        let system = r#"<a:sysClr val="windowText" lastClr="112233" x:k="1"></a:sysClr>"#;
        let extension = r#"<a:extLst><a:ext uri="urn:x"><x:k x:i="7"/></a:ext></a:extLst>"#;
        let input = fixture(class, map, |mut xml| {
            xml = xml
                .replacen("<a:theme ", r#"<a:theme xmlns:x="urn:x" "#, 1)
                .replace("</a:majorFont>", &format!("{extra}</a:majorFont>"))
                .replace("</a:theme>", &format!("{extension}</a:theme>"));
            for (tag, content) in [
                ("dk1", system),
                (
                    "accent2",
                    &format!(r#"<a:scrgbClr r="{half}" g="{half}" b="{half}"/>"#),
                ),
                (
                    "accent3",
                    r#"<a:hslClr hue="14400000" sat="100%" lum="50%"/>"#,
                ),
                (
                    "accent4",
                    r#"<a:prstClr val="red"><a:shade val="50%"/></a:prstClr>"#,
                ),
                (
                    "accent5",
                    r#"<a:schemeClr val="accent6"><a:inv/></a:schemeClr>"#,
                ),
                (
                    "accent6",
                    r#"<a:srgbClr val="00FF00"><a:tint val="50%"/></a:srgbClr>"#,
                ),
                (
                    "hlink",
                    r#"<a:srgbClr val="FF0000"><a:redMod val="50%"/></a:srgbClr>"#,
                ),
            ] {
                xml = replace_color(xml, tag, content);
            }
            xml
        })?;
        let mut session = Session::default();
        let file = session.open_bytes(&input)?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let source = theme(&before);
        for (role, rgb) in [
            (Light1, [17, 34, 51]),
            (Dark1, [255; 3]),
            (Accent1, [188; 3]),
            (Accent2, [68, 85, 102]),
            (Accent3, [0, 0, 255]),
            (Accent4, [188, 0, 0]),
            (Accent5, [67, 0, 67]),
            (Accent6, [188, 255, 188]),
            (Hyperlink, [128, 0, 0]),
        ] {
            assert_eq!(source.colors[&role], rgb);
        }
        let mut desired = source.clone();
        desired.major = "F4".into();
        desired.colors.insert(Accent2, [170, 187, 204]);
        desired.colors.insert(Light1, [51, 34, 17]);
        let edited = doc.edit(before.version(), |tx| tx.set_theme(desired.clone()))?;
        let saved = session.encode(&edited, SaveTarget::NewFile)?;
        assert_eq!(related(&saved, class, "theme")?, THEME);
        for path in [MAIN, LINKS, TYPES, SETTINGS] {
            assert_eq!(part(&saved, path)?, part(&input, path)?);
        }
        let xml = part(&saved, THEME)?;
        assert!(xml.contains(extension) && xml.contains(extra));
        assert!(xml.contains(r#"<a:accent1><a:srgbClr val="AABBCC"/></a:accent1>"#));
        assert!(xml.contains(r#"val="332211""#));
        assert!(xml.contains(r#"x:k="1""#));
        assert!(!xml.contains("windowText"));
        let mut reader = Session::default();
        let key = reader.open_bytes(&saved)?;
        assert_eq!(theme(&reader.document(key)?.snapshot()?), &desired);
        let undo = doc.undo(edited.version())?;
        assert_eq!(
            part(&session.encode(&undo, SaveTarget::NewFile)?, THEME)?,
            part(&input, THEME)?
        );
    }
    Ok(())
}

#[test]
fn dynamic_slots_without_a_cache_remain_unresolved_and_preserved() -> Result<()> {
    for class in [Strict, Transitional] {
        let input = fixture(class, "", |xml| {
            replace_color(xml, "dk1", r#"<a:sysClr val="windowText"/>"#)
        })?;
        let mut session = Session::default();
        let file = session.open_bytes(&input)?;
        let doc = session.document(file)?;
        let base = doc.snapshot()?;
        let original = theme(&base);
        assert!(!original.colors.contains_key(&Dark1));
        assert!(
            base.model()
                .diagnostics()
                .any(|issue| issue.kind == DiagnosticKind::UnsupportedObject)
        );
        let mut revised = original.clone();
        revised.major = "F5".into();
        assert!(matches!(
            doc.edit(base.version(), |tx| tx.set_theme(revised)),
            Err(ModelError::Restricted {
                reason: DiagnosticKind::UnsupportedObject,
                ..
            })
        ));
        let edited = doc.edit(base.version(), |tx| {
            tx.replace(base.model().order()[1], Object::Paragraph("3".into()))
        })?;
        let saved = session.encode(&edited, SaveTarget::NewFile)?;
        assert_eq!(part(&saved, THEME)?, part(&input, THEME)?);
    }
    Ok(())
}

#[test]
fn conflicting_remaps_refuse_output_until_all_aliases_agree() -> Result<()> {
    for class in [Strict, Transitional] {
        let input = fixture(class, r#"w:accent1="accent2""#, |xml| xml)?;
        let mut session = Session::default();
        let file = session.open_bytes(&input)?;
        let doc = session.document(file)?;
        let base = doc.snapshot()?;
        let original = theme(&base);
        assert_eq!(original.colors[&Accent1], original.colors[&Accent2]);
        let mut different = original.clone();
        different.colors.insert(Accent1, [1, 2, 3]);
        let changed = doc.edit(base.version(), |tx| tx.set_theme(different))?;
        assert_eq!(
            session.encode(&changed, SaveTarget::NewFile),
            Err(FileError::Unrepresentable)
        );
        let undone = doc.undo(changed.version())?;
        let mut desired = original.clone();
        desired.colors.insert(Accent1, [1, 2, 3]);
        desired.colors.insert(Accent2, [1, 2, 3]);
        let changed = doc.edit(undone.version(), |tx| tx.set_theme(desired.clone()))?;
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        let mut next = Session::default();
        let key = next.open_bytes(&saved)?;
        assert_eq!(theme(&next.document(key)?.snapshot()?), &desired);
    }
    Ok(())
}

#[test]
fn ambiguous_definitions_invalid_colors_and_scheme_cycles_are_rejected() -> Result<()> {
    for class in [Strict, Transitional] {
        for xml in [
            fixture(class, "", |xml| {
                replace_color(xml, "accent1", r#"<a:srgbClr val="X00000"/>"#)
            })?,
            fixture(class, "", |xml| {
                replace_color(
                    xml,
                    "lt2",
                    r#"<a:srgbClr val="000000"/><a:srgbClr val="010203"/>"#,
                )
            })?,
            fixture(class, "", |xml| {
                let xml = replace_color(xml, "accent3", r#"<a:schemeClr val="accent4"/>"#);
                replace_color(xml, "accent4", r#"<a:schemeClr val="accent3"/>"#)
            })?,
            fixture(class, r#"w:t1="none""#, |xml| xml)?,
        ] {
            assert!(matches!(
                Session::default().open_bytes(&xml),
                Err(FileError::InvalidPackage)
            ));
        }
    }
    Ok(())
}

fn resolved(snapshot: &Snapshot, slot: ThemeColor, font: ThemeFont) -> Result<()> {
    let model = snapshot.model();
    let id = model.object_style(model.order()[0])?.unwrap();
    let named = model.named_style(id)?.unwrap();
    assert_eq!(named.theme_font, Some(font));
    assert_eq!(named.theme_color, Some(slot));
    let actual = model.resolve_style(id)?;
    assert_eq!(
        actual.font_family.as_deref(),
        Some(theme(snapshot).font(font))
    );
    assert_eq!(actual.color_rgb, Some(theme(snapshot).colors[&slot]));
    Ok(())
}

#[test]
fn applying_another_theme_updates_named_style_references_without_materializing_their_values()
-> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let file = session.create(FileFormat::Docx(class))?;
        let doc = session.document(file)?;
        let base = doc.snapshot()?;
        let first = base.model().order()[0];
        let initial = doc.edit(base.version(), |tx| {
            tx.set_theme(sparse())?;
            let mut name = NamedStyle::new("P1", StyleKind::Paragraph);
            name.theme_color = Some(Accent1);
            name.theme_font = Some(ThemeFont::Major);
            let id = tx.insert_named_style(name, Style::default())?;
            tx.set_style(first, Some(id))?;
            tx.replace(first, Object::Paragraph("1".into()))
        })?;
        resolved(&initial, Accent1, ThemeFont::Major)?;
        let bytes = session.encode(&initial, SaveTarget::NewFile)?;
        let styles = related(&bytes, class, "styles")?;
        let mut next = Session::default();
        let id = next.open_bytes(&bytes)?;
        let doc = next.document(id)?;
        let reopened = doc.snapshot()?;
        resolved(&reopened, Accent1, ThemeFont::Major)?;
        let mut next_theme = theme(&reopened).clone();
        next_theme.colors.insert(Accent1, [8, 9, 10]);
        next_theme.major = "F6".into();
        let changed = doc.edit(reopened.version(), |tx| tx.set_theme(next_theme))?;
        resolved(&changed, Accent1, ThemeFont::Major)?;
        let updated = next.encode(&changed, SaveTarget::NewFile)?;
        let style_xml = part(&updated, &styles)?;
        let parsed = roxmltree::Document::parse(&style_xml).unwrap();
        let w = namespaces(class).0;
        assert!(
            parsed
                .descendants()
                .any(|n| n.attribute((w, "themeColor")) == Some("accent1"))
        );
        assert!(
            parsed
                .descendants()
                .any(|n| n.attribute((w, "asciiTheme")) == Some("majorAscii"))
        );
        let mut check = Session::default();
        let id = check.open_bytes(&updated)?;
        resolved(&check.document(id)?.snapshot()?, Accent1, ThemeFont::Major)?;
    }
    Ok(())
}

/// The writer knows twelve slots. A role stands for one of them, in a style as in a file of Word.
#[test]
fn a_theme_has_slots_only_and_a_style_finds_its_role_in_them() -> Result<()> {
    use eoc::model::ThemeColor::{Background1, Background2, Dark1, Text1, Text2};
    for class in [Strict, Transitional] {
        let bytes = create(class)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        for role in [Text1, Text2, Background1, Background2] {
            let mut wrong = theme(&before).clone();
            wrong.colors.insert(role, [1, 2, 3]);
            let refused = doc.edit(before.version(), |tx| tx.set_theme(wrong));
            assert!(refused.is_err(), "{role:?}");
        }
        let mut dark = theme(&before).clone();
        dark.colors.insert(Dark1, [1, 2, 3]);
        let changed = doc.edit(before.version(), |tx| {
            tx.set_theme(dark)?;
            let mut name = NamedStyle::new("P1", StyleKind::Paragraph);
            name.theme_color = Some(Text1);
            let style = tx.insert_named_style(name, Style::default())?;
            tx.set_style(before.model().order()[0], Some(style))
        })?;
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        let mut copy = Session::default();
        let id = copy.open_bytes(&saved)?;
        let copy = copy.document(id)?.snapshot()?;
        for snapshot in [&changed, &copy] {
            let model = snapshot.model();
            let style = model.style_by_key("P1").unwrap();
            assert_eq!(model.named_style(style)?.unwrap().theme_color, Some(Dark1));
            assert_eq!(model.resolve_style(style)?.color_rgb, Some([1, 2, 3]));
        }
    }
    Ok(())
}
