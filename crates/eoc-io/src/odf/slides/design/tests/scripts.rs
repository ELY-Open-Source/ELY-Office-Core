use super::*;
use eoc_model::ResolvedBox;

const LATIN: &str = "EOC-Latn";
const HANS: &str = "EOC-Hans";
const HANT: &str = "EOC-Hant";
const HEBREW: &str = "EOC-Hebr";
const ARABIC: &str = "EOC-Arab";
const ALEPH: char = '\u{05d0}';
const ALEF: char = '\u{0627}';

fn native(profile: OdfVersion, references: bool) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Show, profile)?;
    let (faces, paragraph, span) = if references {
        (
            format!(
                r#"<office:font-face-decls xmlns:s="{STYLE}" xmlns:svg="{}">
<s:font-face s:name="F1" svg:font-family="'{HANS}'"/>
<s:font-face s:name="F2" svg:font-family="{HANT}"/>
</office:font-face-decls>"#,
                odf::SVG
            ),
            r#"s:font-name-asian="F1""#.to_owned(),
            r#"s:font-name-asian="F2""#.to_owned(),
        )
    } else {
        (
            String::new(),
            format!(r#"s:font-family-asian="'{HANS}'""#),
            format!(r#"s:font-family-asian="'{HANT}'""#),
        )
    };
    let styles = format!(
        r#"{faces}<office:automatic-styles xmlns:s="{STYLE}" xmlns:fo="{FO}">
<s:style s:name="P" s:family="paragraph">
<s:text-properties fo:font-family="'{LATIN}'" {paragraph} s:font-family-complex="'{HEBREW}'"/>
</s:style>
<s:style s:name="T" s:family="text">
<s:text-properties fo:font-weight="bold" {span} s:font-family-complex="'{ARABIC}'"/>
</s:style>
</office:automatic-styles><office:body>"#
    );
    let page = format!(
        r#"<draw:page draw:master-page-name="Default">
<draw:frame svg:width="8cm" svg:height="3cm"><draw:text-box>
<text:p text:style-name="P">A形{ALEPH}</text:p>
<text:p text:style-name="P">B<text:span text:style-name="T">式{ALEF}C</text:span>形{ALEPH}</text:p>
</draw:text-box></draw:frame></draw:page>"#
    );
    let source = parts
        .text(CONTENT)?
        .replace("<office:body>", &styles)
        .replace(crate::odf::slides::blank(), &page);
    parts.set(CONTENT, source)?;
    Ok(parts)
}

fn named(name: &str) -> Option<BoxFont> {
    Some(BoxFont::Named(name.into()))
}

fn check_fonts(value: &ResolvedBox, first: [&str; 2], span: [&str; 2]) {
    assert_eq!(value.text(), format!("A形{ALEPH}\nB式{ALEF}C形{ALEPH}"));
    assert_eq!(value.paragraphs.len(), 2);
    let ranges = |index: usize| {
        value.paragraphs[index]
            .formats
            .iter()
            .map(|r| {
                (
                    r.bytes.clone(),
                    r.format.font_family.as_deref().unwrap(),
                    r.format.bold,
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(value.paragraphs[0].bytes, 0..6);
    assert_eq!(value.paragraphs[1].bytes, 7..19);
    assert_eq!(
        ranges(0),
        [
            (0..1, LATIN, None),
            (1..4, first[0], None),
            (4..6, first[1], None)
        ]
    );
    assert_eq!(
        ranges(1),
        [
            (0..1, LATIN, None),
            (1..4, span[0], Some(true)),
            (4..6, span[1], Some(true)),
            (6..7, LATIN, Some(true)),
            (7..10, HANS, None),
            (10..12, HEBREW, None),
        ]
    );
}

#[test]
fn paragraph_and_span_face_names_resolve_to_families_on_utf8_boundaries() -> Result<()> {
    for profile in PROFILES {
        let source = native(profile, true)?;
        let (package, doc) = Package::open(&source.encode()?)?;
        let snapshot = doc.snapshot()?;
        let model = snapshot.model();
        let id = model.order()[0];
        let design = model.box_design(id)?.unwrap();
        for index in [0, 1] {
            let p = &design.paragraphs[&index];
            assert_eq!(p.format.font_family.as_deref(), Some(LATIN));
            assert_eq!(p.east_asian, named(HANS));
            assert_eq!(p.complex, named(HEBREW));
        }
        assert_eq!(
            design.theme_runs,
            [BoxThemeRun {
                bytes: 8..14,
                font: None,
                color: None,
                east_asian: named(HANT),
                complex: named(ARABIC),
            }]
        );
        let [bold] = model.text_formats(id)? else {
            panic!()
        };
        assert_eq!(bold.bytes, 8..14);
        assert_eq!(bold.format.bold, Some(true));
        check_fonts(&model.effective_box(id)?, [HANS, HEBREW], [HANT, ARABIC]);
        assert_eq!(
            Parts::read(&package.encode(&snapshot)?)?.text(CONTENT)?,
            source.text(CONTENT)?
        );
    }
    Ok(())
}

fn check_saved_style(node: Node<'_, '_>, family: &str, expected: [&str; 2]) {
    let id = node.attribute((TEXT, "style-name")).unwrap();
    let style = node
        .document()
        .descendants()
        .find(|s| {
            s.has_tag_name((STYLE, "style"))
                && s.attribute((STYLE, "family")) == Some(family)
                && s.attribute((STYLE, "name")) == Some(id)
        })
        .unwrap();
    let props = style
        .children()
        .find(|p| p.has_tag_name((STYLE, "text-properties")))
        .unwrap();
    if family == "paragraph" {
        assert_eq!(
            props.attribute((FO, "font-family")).and_then(text::family),
            Some(LATIN)
        );
    } else {
        assert_eq!(props.attribute((FO, "font-weight")), Some("bold"));
    }
    for (key, name) in ["font-family-asian", "font-family-complex"]
        .into_iter()
        .zip(expected)
    {
        assert_eq!(
            props.attribute((STYLE, key)).and_then(text::family),
            Some(name)
        );
    }
}

#[test]
fn editing_only_the_two_script_slots_updates_the_bound_styles_and_keeps_neighboring_runs()
-> Result<()> {
    for profile in PROFILES {
        let source = native(profile, false)?;
        let (package, doc) = Package::open(&source.encode()?)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let initial = before.model().effective_box(id)?;
        check_fonts(&initial, [HANS, HEBREW], [HANT, ARABIC]);
        let edited = doc.edit(before.version(), |tx| {
            let mut design = tx.model().box_design(id)?.unwrap().clone();
            let p = design.paragraphs.get_mut(&0).unwrap();
            p.east_asian = named(HANT);
            p.complex = named(ARABIC);
            let run = &mut design.theme_runs[0];
            run.east_asian = named(HANS);
            run.complex = named(HEBREW);
            tx.set_box_design(id, design)
        })?;
        let updated = edited.model().effective_box(id)?;
        assert_eq!(before.model().effective_box(id)?, initial);
        assert_eq!(updated.text(), initial.text());
        check_fonts(&updated, [HANT, ARABIC], [HANS, HEBREW]);
        let bytes = package.encode(&edited)?;
        let saved = Parts::read(&bytes)?;
        let xml = parse(saved.text(CONTENT)?)?;
        let box_node = xml
            .descendants()
            .find(|n| n.has_tag_name((DRAW, "text-box")))
            .unwrap();
        let paragraphs = paragraphs(box_node);
        assert_eq!(paragraphs.len(), 2);
        check_saved_style(paragraphs[0], "paragraph", [HANT, ARABIC]);
        check_saved_style(paragraphs[1], "paragraph", [HANS, HEBREW]);
        let span = paragraphs[1]
            .children()
            .find(|n| n.has_tag_name((TEXT, "span")))
            .unwrap();
        assert_eq!(span.text().unwrap(), format!("式{ALEF}C"));
        check_saved_style(span, "text", [HANS, HEBREW]);
        let reopened = Package::open(&bytes)?.1.snapshot()?;
        let model = reopened.model();
        let new_id = model.order()[0];
        assert_eq!(model.effective_box(new_id)?, updated);
        assert_eq!(model.box_design(new_id)?, edited.model().box_design(id)?);
        assert_eq!(
            model.text_formats(new_id)?,
            before.model().text_formats(id)?
        );
        let undone = doc.undo(edited.version())?;
        assert_eq!(undone.model().effective_box(id)?, initial);
        assert_eq!(
            Parts::read(&package.encode(&undone)?)?.text(CONTENT)?,
            source.text(CONTENT)?
        );
    }
    Ok(())
}

#[test]
fn adding_a_script_only_span_needs_no_latin_format_or_dummy_text_run() -> Result<()> {
    for profile in PROFILES {
        let source = native(profile, false)?;
        let (package, doc) = Package::open(&source.encode()?)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let changed = doc.edit(before.version(), |tx| {
            let mut design = tx.model().box_design(id)?.unwrap().clone();
            design.theme_runs.insert(
                0,
                BoxThemeRun {
                    bytes: 1..6,
                    font: None,
                    color: None,
                    east_asian: named(HANT),
                    complex: named(ARABIC),
                },
            );
            tx.set_box_design(id, design)
        })?;
        let expected = changed.model().effective_box(id)?;
        check_fonts(&expected, [HANT, ARABIC], [HANT, ARABIC]);
        let bytes = package.encode(&changed)?;
        let opened = Package::open(&bytes)?.1.snapshot()?;
        let saved = opened.model();
        let target = saved.order()[0];
        assert_eq!(
            saved.text_formats(target)?,
            before.model().text_formats(id)?
        );
        assert_eq!(saved.box_design(target)?, changed.model().box_design(id)?);
        assert_eq!(saved.effective_box(target)?, expected);
        assert_eq!(
            saved.box_design(target)?.unwrap().paragraphs[&0].east_asian,
            named(HANS)
        );
    }
    Ok(())
}
