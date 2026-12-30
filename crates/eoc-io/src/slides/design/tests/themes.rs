use super::*;
use crate::opc::{TYPES, attach, override_xml, relationship};

const COLOR: &str = "ppt/theme/themeOverride1.xml";
const FACE: &str = "ppt/theme/themeOverride2.xml";

fn scheme(parts: &Parts, class: Conformance, tag: &str) -> Result<String> {
    let xml = parts.text(THEME)?;
    let doc = parse(xml)?;
    let a = class.drawing();
    let node = required(required(doc.root_element(), a, "themeElements")?, a, tag)?;
    Ok(xml[node.range()].to_owned())
}

fn attach_override(
    parts: &mut Parts,
    class: Conformance,
    owner: &str,
    path: &str,
    inner: &str,
) -> Result<()> {
    let rels = relationship::path(owner);
    let xml = attach::relationship_xml(class, "rId81", path, "themeOverride")?;
    let data = attach::append_relationships(parts, &rels, xml)?;
    parts.set(&rels, data)?;
    let doc = parse(parts.text(TYPES)?)?;
    let mut edits = Edits::default();
    edits.append(
        doc.root_element(),
        override_xml(
            path,
            "application/vnd.openxmlformats-officedocument.themeOverride+xml",
        )?,
    )?;
    parts.set(TYPES, edits.apply(doc.input_text())?)?;
    let a = class.drawing();
    parts.add(
        path,
        format!(
            r#"<a:themeOverride xmlns:a="{a}" xmlns:u="urn:1" u:n="2">{inner}</a:themeOverride>"#
        ),
    )
}

#[test]
fn custom_prompt_is_not_presented_and_resets_keep_it_until_text_is_entered() -> Result<()> {
    for (class, flag) in [
        (Conformance::Strict, "true"),
        (Conformance::Transitional, "1"),
    ] {
        let mut parts = sample(class)?;
        let prompt = format!(r#"hasCustomPrompt="{flag}""#);
        let original = parts.text(SLIDE)?.replace(
            r#"type="body" idx="7""#,
            &format!(r#"type="body" idx="7" {prompt} sz="half""#),
        );
        parts.set(SLIDE, original)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let snap = doc.snapshot()?;
        let m = snap.model();
        let id = m.order()[0];
        assert!(m.box_design(id)?.unwrap().edit_prompt);
        assert!(!m.slide_object_visible(id)?);
        assert_eq!(m.presented_box(id)?.text(), "");
        assert_eq!(m.effective_box(id)?.text(), "形式123\nEOC");
        let reset = doc.edit(snap.version(), |tx| tx.reset_box_format(id))?;
        let data = pkg.encode(&reset)?;
        assert!(Parts::read(&data)?.text(SLIDE)?.contains(&prompt));
        let (pkg, doc) = Package::open(&data)?;
        let reset = doc.snapshot()?;
        let id = reset.model().order()[0];
        let len = reset.model().effective_box(id)?.text().len();
        assert!(!reset.model().slide_object_visible(id)?);
        let input = doc.edit(reset.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0..len, "形势")])
        })?;
        let saved = pkg.encode(&input)?;
        let xml = Parts::read(&saved)?;
        assert!(!xml.text(SLIDE)?.contains("hasCustomPrompt"));
        assert!(xml.text(SLIDE)?.contains(r#"sz="half""#));
        assert_eq!(xml.text(LAYOUT)?, parts.text(LAYOUT)?);
        let reopened = Package::open(&saved)?.1.snapshot()?;
        let m = reopened.model();
        let id = m.order()[0];
        assert!(m.slide_object_visible(id)?);
        assert_eq!(m.presented_box(id)?.text(), "形势");
        let undone = doc.undo(input.version())?;
        assert!(
            !undone
                .model()
                .slide_object_visible(undone.model().order()[0])?
        );
    }
    Ok(())
}

#[test]
fn layout_color_scheme_and_slide_font_override_remain_independent_after_a_master_edit() -> Result<()>
{
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut parts = sample(class)?;
        let color = scheme(&parts, class, "clrScheme")?
            .replace("00756B", "010203")
            .replace("D56442", "020304");
        attach_override(&mut parts, class, LAYOUT, COLOR, &color)?;
        let fonts = scheme(&parts, class, "fontScheme")?
            .replacen(
                r#"<a:latin typeface="Arial"/>"#,
                r#"<a:latin typeface="EOC" u:n="6"/>"#,
                1,
            )
            .replace(
                "</a:majorFont>",
                r#"<a:font script="Hans" typeface="1"/></a:majorFont>"#,
            );
        attach_override(&mut parts, class, SLIDE, FACE, &fonts)?;
        let xml = parts
            .text(SLIDE)?
            .replace(
                "<a:rPr><a:solidFill>",
                r#"<a:rPr lang="zh-CN"><a:solidFill>"#,
            )
            .replace(
                "</a:solidFill></a:rPr>",
                r#"</a:solidFill><a:ea typeface="+mj-ea"/></a:rPr>"#,
            );
        parts.set(SLIDE, xml)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let m = start.model();
        let page = m.slides()[0];
        let id = m.order()[0];
        let body = m.effective_box(id)?;
        assert_eq!(
            body.paragraphs[0].format.font_family.as_deref(),
            Some("EOC")
        );
        assert_eq!(
            body.paragraphs[0].formats[0].format.color_rgb,
            Some([1, 2, 3])
        );
        assert_eq!(
            body.paragraphs[0].formats[0].format.language.as_deref(),
            Some("zh-CN")
        );
        assert_eq!(
            body.paragraphs[0].formats[0].format.font_family.as_deref(),
            Some("1")
        );
        assert_eq!(m.slide_background(page)?, Some(Fill::Solid([2, 3, 4, 255])));
        assert_eq!(m.slide_theme(page)?.unwrap().major, "Arial");
        assert_eq!(m.effective_slide_theme(page)?.unwrap().major, "EOC");
        let next = doc.edit(start.version(), |tx| {
            let mut design = tx.model().slide_design().clone();
            let base = design.themes.get_mut(THEME).unwrap();
            base.major = "3".into();
            base.colors.insert(ThemeColor::Accent1, [8; 3]);
            tx.set_slide_design(design)
        })?;
        let bytes = pkg.encode(&next)?;
        let out = Parts::read(&bytes)?;
        for name in [SLIDE, LAYOUT, MASTER, COLOR, FACE] {
            assert_eq!(out.text(name)?, parts.text(name)?);
        }
        let (pkg, doc) = Package::open(&bytes)?;
        let snap = doc.snapshot()?;
        let m = snap.model();
        let page = m.slides()[0];
        assert_eq!(m.slide_theme(page)?.unwrap().major, "3");
        assert_eq!(m.slide_color(page, ThemeColor::Accent1)?, [1, 2, 3]);
        assert_eq!(m.effective_slide_theme(page)?.unwrap().major, "EOC");
        let changed = doc.edit(snap.version(), |tx| {
            let mut design = tx.model().slide_design().clone();
            let layout = &mut design.layouts.get_mut(LAYOUT).unwrap().layer;
            layout
                .theme_override
                .as_mut()
                .unwrap()
                .colors
                .insert(ThemeColor::Accent1, [5, 6, 7]);
            tx.set_slide_design(design)?;
            let mut p = tx.model().page_design(page)?.clone();
            p.layer.theme_override.as_mut().unwrap().major = "2".into();
            p.layer.theme_fonts.major.insert("Hans".into(), "4".into());
            tx.set_page_design(page, p)
        })?;
        let data = pkg.encode(&changed)?;
        let result = Parts::read(&data)?;
        for name in [SLIDE, LAYOUT, MASTER, THEME] {
            assert_eq!(result.text(name)?, out.text(name)?);
        }
        assert!(result.text(COLOR)?.contains(r#"u:n="2""#));
        assert!(result.text(COLOR)?.contains(r#"val="050607""#));
        assert!(result.text(FACE)?.contains(r#"u:n="6""#));
        let check = Package::open(&data)?.1.snapshot()?;
        let m = check.model();
        let page = m.slides()[0];
        let body = m.effective_box(m.order()[0])?;
        assert_eq!(body.paragraphs[0].format.font_family.as_deref(), Some("2"));
        assert_eq!(
            body.paragraphs[0].formats[0].format.font_family.as_deref(),
            Some("4")
        );
        assert_eq!(
            body.paragraphs[0].formats[0].format.color_rgb,
            Some([5, 6, 7])
        );
        assert_eq!(
            m.effective_slide_fonts(page)?
                .unwrap()
                .get(ThemeFont::Major, "Hans"),
            Some("4")
        );
        assert_eq!(m.slide_background(page)?, Some(Fill::Solid([2, 3, 4, 255])));
    }
    Ok(())
}

#[test]
fn master_only_edits_apply_to_their_own_pages_and_reapplying_existing_layouts_switches_the_source()
-> Result<()> {
    const OTHER_MASTER: &str = "ppt/slideMasters/slideMaster2.xml";
    const OTHER_LAYOUT: &str = "ppt/slideLayouts/slideLayout2.xml";
    const OTHER_THEME: &str = "ppt/theme/theme2.xml";
    for class in [Conformance::Strict, Conformance::Transitional] {
        let parts = sample(class)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let two = doc.edit(initial.version(), |tx| {
            let mut registry = tx.model().slide_design().clone();
            let mut theme = registry.themes[THEME].clone();
            theme.major = "EOC".into();
            theme.colors.insert(ThemeColor::Accent1, [3, 4, 5]);
            theme.colors.insert(ThemeColor::Accent2, [7; 3]);
            registry.themes.insert(OTHER_THEME.into(), theme);
            let mut master = registry.masters[MASTER].clone();
            master.theme = Some(OTHER_THEME.into());
            registry.masters.insert(OTHER_MASTER.into(), master);
            let mut layout = registry.layouts[LAYOUT].clone();
            layout.master = OTHER_MASTER.into();
            layout.layer.show_master_shapes = Some(false);
            layout.layer.show_master_placeholder_animations = Some(false);
            registry.layouts.insert(OTHER_LAYOUT.into(), layout);
            tx.set_slide_design(registry)?;
            let copy = tx.duplicate_slide(initial.model().slides()[0])?;
            tx.reapply_layout(copy, OTHER_LAYOUT)
        })?;
        let bytes = pkg.encode(&two)?;
        let original = Parts::read(&bytes)?;
        let (pkg, doc) = Package::open(&bytes)?;
        let start = doc.snapshot()?;
        let m = start.model();
        let (first, second) = (m.slides()[0], m.slides()[1]);
        assert_eq!(
            m.slide_background(first)?,
            Some(Fill::Solid([213, 100, 66, 255]))
        );
        assert_eq!(
            m.slide_background(second)?,
            Some(Fill::Solid([7, 7, 7, 255]))
        );
        assert_eq!(m.slide_theme(second)?.unwrap().major, "EOC");
        assert!(!m.slide_display(second)?.show_master_placeholder_animations);
        let invalid = doc.edit(start.version(), |tx| {
            let mut registry = tx.model().slide_design().clone();
            registry.masters.get_mut(OTHER_MASTER).unwrap().theme = Some("0".into());
            tx.set_slide_design(registry)
        });
        assert!(matches!(invalid, Err(ModelError::InvalidLocation)));
        assert_eq!(doc.snapshot()?.version(), start.version());
        let changed = doc.edit(start.version(), |tx| {
            let mut registry = tx.model().slide_design().clone();
            let layer = &mut registry.masters.get_mut(OTHER_MASTER).unwrap().layer;
            layer.background = Some(SlidePaint::Theme(ThemeColor::Accent1));
            let role = Placeholder {
                kind: PlaceholderKind::Body,
                index: None,
            };
            layer
                .placeholders
                .get_mut(&role)
                .unwrap()
                .levels
                .get_mut(&0)
                .unwrap()
                .format
                .bold = Some(false);
            tx.set_slide_design(registry)
        })?;
        assert_eq!(
            changed.model().effective_box(m.order()[0])?,
            m.effective_box(m.order()[0])?
        );
        let data = pkg.encode(&changed)?;
        let raw = Parts::read(&data)?;
        let book = Opc::open(&raw)?;
        for path in paths(&book)? {
            assert_eq!(raw.text(&path)?, original.text(&path)?);
        }
        for part in [MASTER, THEME, LAYOUT, OTHER_LAYOUT, OTHER_THEME] {
            assert_eq!(raw.text(part)?, original.text(part)?);
        }
        assert_ne!(raw.text(OTHER_MASTER)?, original.text(OTHER_MASTER)?);
        let undo = doc.undo(changed.version())?;
        assert_eq!(undo.model().slide_design(), start.model().slide_design());
        let (pkg, doc) = Package::open(&data)?;
        let snap = doc.snapshot()?;
        let m = snap.model();
        let (first, second) = (m.slides()[0], m.slides()[1]);
        assert_eq!(
            m.slide_background(second)?,
            Some(Fill::Solid([3, 4, 5, 255]))
        );
        assert_eq!(
            m.effective_box(m.order()[1])?.paragraphs[0].format.bold,
            Some(false)
        );
        let swapped = doc.edit(snap.version(), |tx| {
            tx.reapply_layout(first, OTHER_LAYOUT)?;
            tx.reapply_layout(second, LAYOUT)
        })?;
        let output = pkg.encode(&swapped)?;
        let saved = Package::open(&output)?.1.snapshot()?;
        let m = saved.model();
        let (first, second) = (m.slides()[0], m.slides()[1]);
        assert_eq!(
            m.slide_background(first)?,
            Some(Fill::Solid([3, 4, 5, 255]))
        );
        assert_eq!(
            m.slide_background(second)?,
            Some(Fill::Solid([213, 100, 66, 255]))
        );
        assert_eq!(
            m.slide_master(first)?.unwrap().theme.as_deref(),
            Some(OTHER_THEME)
        );
        assert!(!m.slide_display(first)?.show_master_shapes);
        assert!(m.slide_display(second)?.show_master_shapes);
        assert!(m.slide_display(second)?.show_master_placeholder_animations);
        for (index, bold, face) in [(0, false, "EOC"), (1, true, "Arial")] {
            let body = m.effective_box(m.order()[index])?;
            assert_eq!(body.text(), "形式123\nEOC");
            assert_eq!(body.paragraphs[0].format.font_family.as_deref(), Some(face));
            assert_eq!(body.paragraphs[0].format.bold, Some(bold));
            assert_eq!(body.paragraphs[0].formats[1].format.bold, Some(false));
        }
    }
    Ok(())
}

#[test]
fn a_new_page_theme_override_round_trips_and_a_shared_override_is_detached_before_local_changes()
-> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let parts = sample(class)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let page = start.model().slides()[0];
        let next = doc.edit(start.version(), |tx| {
            tx.duplicate_slide(page)?;
            let mut design = tx.model().page_design(page)?.clone();
            let mut local = tx.model().slide_theme(page)?.unwrap().clone();
            local.colors.insert(ThemeColor::Accent1, [1; 3]);
            local.major = "1".into();
            design.layer.theme_override = Some(local);
            design
                .layer
                .theme_fonts
                .major
                .insert("ea".into(), "2".into());
            tx.set_page_design(page, design)
        })?;
        let data = pkg.encode(&next)?;
        let mut out = Parts::read(&data)?;
        let book = Opc::open(&out)?;
        let pages = paths(&book)?;
        let path = book.single_related(&pages[0], "themeOverride")?.unwrap();
        assert!(book.single_related(&pages[1], "themeOverride")?.is_none());
        let first_open = Package::open(&data)?.1.snapshot()?;
        let m = first_open.model();
        let first = m.slides()[0];
        assert_eq!(m.effective_slide_theme(first)?.unwrap().major, "1");
        assert_eq!(
            m.effective_slide_fonts(first)?
                .unwrap()
                .get(ThemeFont::Major, "ea"),
            Some("2")
        );
        assert_eq!(m.slide_color(first, ThemeColor::Accent1)?, [1; 3]);
        assert_eq!(
            m.slide_color(m.slides()[1], ThemeColor::Accent1)?,
            [0, 117, 107]
        );
        let rels = relationship::path(&pages[1]);
        let xml = attach::relationship_xml(class, "rId84", &path, "themeOverride")?;
        out.set(&rels, attach::append_relationships(&out, &rels, xml)?)?;
        let formats = scheme(&out, class, "fmtScheme")?;
        let raw = out.text(&path)?.replace(
            "</a:themeOverride>",
            &format!("{formats}</a:themeOverride>"),
        );
        out.set(&path, raw.clone())?;
        let (pkg, doc) = Package::open(&out.encode()?)?;
        let original = doc.snapshot()?;
        let m = original.model();
        let second = m.slides()[1];
        assert_eq!(m.slide_color(second, ThemeColor::Accent1)?, [1; 3]);
        assert!(m.diagnostics().any(|d|d.kind==DiagnosticKind::UnknownLayoutOption
            && matches!(&d.location,Location::Source{part,..} if part.as_ref()==path.as_str())));
        let edit = doc.edit(original.version(), |tx| {
            let mut design = tx.model().page_design(second)?.clone();
            let local = design.layer.theme_override.as_mut().unwrap();
            local.major = "3".into();
            local.colors.insert(ThemeColor::Accent1, [4; 3]);
            tx.set_page_design(second, design)
        })?;
        let saved = pkg.encode(&edit)?;
        let result = Parts::read(&saved)?;
        let book = Opc::open(&result)?;
        let clone = book.single_related(&pages[1], "themeOverride")?.unwrap();
        assert_ne!(clone, path);
        assert_eq!(result.text(&path)?, raw);
        assert!(result.text(&clone)?.contains(&formats));
        assert_eq!(book.related(&pages[1], "rId84", "themeOverride")?, clone);
        assert_eq!(
            result.text(&relationship::path(&pages[0]))?,
            out.text(&relationship::path(&pages[0]))?
        );
        let (pkg, doc) = Package::open(&saved)?;
        let snap = doc.snapshot()?;
        let m = snap.model();
        let (first, second) = (m.slides()[0], m.slides()[1]);
        assert_eq!(m.slide_color(first, ThemeColor::Accent1)?, [1; 3]);
        assert_eq!(m.slide_color(second, ThemeColor::Accent1)?, [4; 3]);
        assert_eq!(m.effective_slide_theme(first)?.unwrap().major, "1");
        assert_eq!(m.effective_slide_theme(second)?.unwrap().major, "3");
        let again = doc.edit(snap.version(), |tx| {
            let mut design = tx.model().page_design(second)?.clone();
            design.layer.theme_override.as_mut().unwrap().minor = "5".into();
            tx.set_page_design(second, design)
        })?;
        let verified = Package::open(&pkg.encode(&again)?)?.1.snapshot()?;
        let model = verified.model();
        assert_eq!(
            model
                .effective_slide_theme(model.slides()[1])?
                .unwrap()
                .minor,
            "5"
        );
        assert_eq!(
            model
                .effective_slide_theme(model.slides()[0])?
                .unwrap()
                .minor,
            "Arial"
        );
    }
    Ok(())
}

#[test]
fn empty_font_faces_inherit_but_a_missing_theme_part_or_required_color_never_does() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut parts = sample(class)?;
        let fonts = scheme(&parts, class, "fontScheme")?.replace("Arial", "");
        attach_override(&mut parts, class, LAYOUT, FACE, &fonts)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let snap = doc.snapshot()?;
        let m = snap.model();
        assert_eq!(
            m.effective_slide_theme(m.slides()[0])?.unwrap().major,
            "Arial"
        );
        let changed = doc.edit(snap.version(), |tx| {
            let mut registry = tx.model().slide_design().clone();
            registry.themes.get_mut(THEME).unwrap().major = "EOC".into();
            tx.set_slide_design(registry)
        })?;
        let bytes = pkg.encode(&changed)?;
        assert_eq!(Parts::read(&bytes)?.text(FACE)?, parts.text(FACE)?);
        let check = Package::open(&bytes)?.1.snapshot()?;
        let m = check.model();
        assert_eq!(
            m.effective_slide_theme(m.slides()[0])?.unwrap().major,
            "EOC"
        );
        assert_eq!(
            m.effective_box(m.order()[0])?.paragraphs[0]
                .format
                .font_family
                .as_deref(),
            Some("EOC")
        );
        let mut broken = parts.clone();
        let rels = relationship::path(LAYOUT);
        let missing = broken.text(&rels)?.replace(FACE, COLOR);
        broken.set(&rels, missing)?;
        assert!(matches!(
            Package::open(&broken.encode()?),
            Err(Error::InvalidPackage)
        ));
        let colors = scheme(&parts, class, "clrScheme")?
            .replace(r#"<a:accent1><a:srgbClr val="00756B"/></a:accent1>"#, "");
        assert!(!colors.contains("accent1"));
        attach_override(&mut parts, class, SLIDE, COLOR, &colors)?;
        assert!(matches!(
            Package::open(&parts.encode()?),
            Err(Error::InvalidPackage)
        ));
    }
    Ok(())
}
