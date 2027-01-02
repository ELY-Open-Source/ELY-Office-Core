use super::*;
use crate::{DocumentApp, Package};
use eoc_model::{EditTarget, ModelError};

mod inheritance;
mod pictured;
mod style;
mod themes;

const MASTER: &str = "ppt/slideMasters/slideMaster1.xml";
const LAYOUT: &str = "ppt/slideLayouts/slideLayout1.xml";
const SLIDE: &str = "ppt/slides/slide1.xml";
const THEME: &str = "ppt/theme/theme1.xml";

fn sample(class: Conformance) -> Result<Parts> {
    let mut parts = crate::opc::blank(DocumentApp::Show, class)?;
    let a = class.drawing();
    let color = r#"<a:solidFill><a:schemeClr val="accent2"/></a:solidFill>"#;
    let bg = format!(r#"<p:bg><p:bgPr>{color}</p:bgPr></p:bg>"#);
    let styles = format!(
        r#"<p:txStyles><p:bodyStyle><a:lvl1pPr marL="12700">
        <a:defRPr b="1" sz="1200" u:n="8">{color}<a:latin typeface="+mj-lt"/></a:defRPr>
        </a:lvl1pPr></p:bodyStyle></p:txStyles>"#
    );
    let master = parts
        .text(MASTER)?
        .replace(
            "<p:sldMaster ",
            &format!(r#"<p:sldMaster xmlns:a="{a}" xmlns:u="urn:1" "#),
        )
        .replace("<p:spTree>", &format!("{bg}<p:spTree>"))
        .replace("</p:sldMaster>", &format!("{styles}</p:sldMaster>"));
    parts.set(MASTER, master)?;
    let props = r#"<p:nvSpPr><p:cNvPr id="2" name="2"/><p:cNvSpPr/><p:nvPr><p:ph type="body" idx="7"/></p:nvPr></p:nvSpPr>"#;
    let placement = r#"<p:spPr><a:xfrm><a:off x="635" y="635"/><a:ext cx="1300000" cy="1400000"/></a:xfrm></p:spPr>"#;
    let layout = format!(
        r#"<p:sp xmlns:a="{a}">{props}{placement}
        <p:txBody><a:bodyPr lIns="12700" tIns="1270"/><a:lstStyle><a:lvl1pPr marR="6350">
        <a:defRPr i="1"/></a:lvl1pPr></a:lstStyle><a:p/></p:txBody></p:sp>"#
    );
    parts.set(
        LAYOUT,
        parts
            .text(LAYOUT)?
            .replace("</p:spTree>", &format!("{layout}</p:spTree>")),
    )?;
    let scale = measure(class, 92_000);
    let reduction = measure(class, 20_000);
    let shape = format!(
        r#"<p:sp xmlns:a="{a}">{props}<p:spPr/><p:txBody>
        <a:bodyPr anchor="ctr" rot="5400000" numCol="2" spcCol="25400">
        <a:normAutofit fontScale="{scale}" lnSpcReduction="{reduction}"/></a:bodyPr>
        <a:p><a:pPr algn="ctr"><a:buAutoNum type="arabicPeriod" startAt="3"/></a:pPr>
        <a:r><a:rPr><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></a:rPr><a:t>形式</a:t></a:r>
        <a:r><a:rPr b="0" sz="1400"/><a:t>123</a:t></a:r></a:p>
        <a:p><a:pPr><a:buNone/></a:pPr><a:r><a:t>EOC</a:t></a:r></a:p></p:txBody></p:sp>"#
    );
    parts.set(
        SLIDE,
        parts
            .text(SLIDE)?
            .replace("</p:spTree>", &format!("{shape}</p:spTree>")),
    )?;
    Ok(parts)
}

#[test]
fn pptx_physical_theme_slots_master_style_and_local_overrides_round_trip() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let parts = sample(class)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let page = initial.model().slides()[0];
        let id = initial.model().order()[0];
        let resolved = initial.model().effective_box(id)?;
        assert_eq!(resolved.text(), "形式123\nEOC");
        assert_eq!(resolved.margins, [1270, 91_440, 45_720, 12700]);
        assert_eq!(
            (resolved.columns, resolved.column_gap, resolved.rotation),
            (2, 25400, 5400000)
        );
        assert_eq!(resolved.vertical, BoxVertical::Center);
        assert_eq!(
            resolved.fit,
            BoxFit::Scaled {
                scale: 92_000,
                line_reduction: 20_000
            }
        );
        let first = &resolved.paragraphs[0];
        assert_eq!((first.flow.start, first.flow.end), (Some(20), Some(10)));
        assert_eq!(first.flow.numbering.as_ref().unwrap().restart, Some(3));
        assert_eq!(first.formats[0].bytes, 0..6);
        assert_eq!(first.formats[0].format.color_rgb, Some([0, 117, 107]));
        assert_eq!(first.formats[1].format.bold, Some(false));
        assert_eq!(first.formats[1].format.italic, Some(true));
        assert!(resolved.paragraphs[1].flow.suppress_numbering);
        let next = doc.edit(initial.version(), |tx| {
            let mut d = tx.model().slide_design().clone();
            let theme = d.themes.get_mut(THEME).ok_or(ModelError::InvalidLocation)?;
            theme.major = "EOC".into();
            theme.colors.insert(ThemeColor::Accent1, [8, 9, 10]);
            let layer = &mut d.masters.get_mut(MASTER).unwrap().layer;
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
                .font_size_hundredths_pt = std::num::NonZeroU32::new(1800);
            layer.background = Some(SlidePaint::Theme(ThemeColor::Accent1));
            tx.set_slide_design(d)
        })?;
        let saved = pkg.encode(&next)?;
        let out = Parts::read(&saved)?;
        assert_eq!(out.text(SLIDE)?, parts.text(SLIDE)?);
        assert_eq!(out.text(LAYOUT)?, parts.text(LAYOUT)?);
        assert!(out.text(MASTER)?.contains(r#"sz="1800" u:n="8""#));
        let (_, reopened) = Package::open(&saved)?;
        let snapshot = reopened.snapshot()?;
        let model = snapshot.model();
        assert_eq!(model.slide_design(), next.model().slide_design());
        assert_eq!(
            model.slide_background(model.slides()[0])?,
            Some(Fill::Solid([8, 9, 10, 255]))
        );
        assert_eq!(
            model.slide_background(model.slides()[0])?,
            next.model().slide_background(page)?
        );
        let updated = model.effective_box(model.order()[0])?;
        assert_eq!(
            updated.paragraphs[0].formats[0].format.color_rgb,
            Some([8, 9, 10])
        );
        assert_eq!(
            updated.paragraphs[0].format.font_family.as_deref(),
            Some("EOC")
        );
        assert_eq!(updated.paragraphs[0].formats[1].format.bold, Some(false));
        let undone = doc.undo(next.version())?;
        assert_eq!(
            Parts::read(&pkg.encode(&undone)?)?.text(MASTER)?,
            parts.text(MASTER)?
        );
    }
    Ok(())
}

#[test]
fn pptx_rich_text_and_paragraphs_reopen_after_split_run_edits() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let parts = sample(class)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let old = doc.snapshot()?;
        let id = old.model().order()[0];
        let next = doc.edit(old.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0..6, "形势"), (9..9, "4")])?;
            tx.set_text_format(
                id,
                6..8,
                Format {
                    italic: Some(false),
                    ..Default::default()
                },
            )?;
            tx.set_text_format(
                id,
                3..6,
                Format {
                    color_rgb: Some([4, 5, 6]),
                    ..Default::default()
                },
            )?;
            tx.set_text_format(
                id,
                8..12,
                Format {
                    bold: Some(true),
                    ..Default::default()
                },
            )?;
            let mut props = tx.model().box_design(id)?.unwrap().clone();
            props.properties.columns = Some(1);
            props.properties.fit = Some(BoxFit::ResizeShape);
            props.paragraphs.get_mut(&1).unwrap().alignment = Some(Alignment::End);
            tx.set_box_design(id, props)
        })?;
        let data = pkg.encode(&next)?;
        let out = Parts::read(&data)?;
        assert_eq!(out.text(MASTER)?, parts.text(MASTER)?);
        assert!(out.text(SLIDE)?.contains("<a:spAutoFit/>"));
        assert!(out.text(SLIDE)?.contains(r#"<a:endParaRPr b="1""#));
        assert_eq!(
            next.model().box_design(id)?.unwrap().theme_runs[0].bytes,
            0..3
        );
        let (_, doc) = Package::open(&data)?;
        let snap = doc.snapshot()?;
        let model = snap.model();
        let object = model.order()[0];
        assert_eq!(model.box_design(object)?, next.model().box_design(id)?);
        assert_eq!(model.text_formats(object)?, next.model().text_formats(id)?);
        assert_eq!(model.effective_box(object)?.text(), "形势1234\nEOC");
    }
    Ok(())
}

#[test]
fn new_pptx_layout_and_master_bind_with_local_paragraphs_and_theme_overrides() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let parts = crate::opc::blank(DocumentApp::Show, class)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let original = doc.snapshot()?;
        let page = original.model().slides()[0];
        let mut design = original.model().slide_design().clone();
        let key = Placeholder {
            kind: PlaceholderKind::Body,
            index: Some(9),
        };
        let mut master = design.masters[MASTER].clone();
        let mut palette = design.themes[THEME].clone();
        palette.colors.insert(ThemeColor::Accent2, [9, 8, 7]);
        master.theme = Some("3".into());
        master.layer.background = Some(SlidePaint::Theme(ThemeColor::Accent2));
        let mut layout = design.layouts[LAYOUT].clone();
        layout.master = "2".into();
        let props = layout.layer.placeholders.entry(key).or_default();
        props.paragraph.format.bold = Some(true);
        props.paragraph.theme_color = Some(ThemeColor::Accent2);
        props.columns = Some(2);
        props.margins = [Some(1), Some(2), Some(3), Some(4)];
        design.themes.insert("3".into(), palette);
        design.masters.insert("2".into(), master);
        design.layouts.insert("1".into(), layout);
        let fresh = doc.edit(original.version(), |tx| {
            tx.set_slide_design(design)?;
            tx.set_page_design(
                page,
                PageDesign {
                    layout: Some("1".into()),
                    ..Default::default()
                },
            )?;
            let id = tx.insert_on_slide(
                page,
                eoc_model::Drawing {
                    left_emu: 635,
                    top_emu: 1270,
                    width_emu: 1_270_000,
                    height_emu: 635_000,
                    shape: Shape::TextBox("EOC\n形式".into()),
                },
            )?;
            let mut local = BoxDesign {
                placeholder: Some(key),
                ..Default::default()
            };
            local.properties.margins[0] = Some(8);
            local.properties.fit = Some(BoxFit::Shrink { minimum: 1_000 });
            local.paragraphs.entry(1).or_default().alignment = Some(Alignment::Center);
            tx.set_box_design(id, local)?;
            tx.set_text_format(
                id,
                0..3,
                Format {
                    bold: Some(false),
                    italic: Some(true),
                    ..Default::default()
                },
            )
        })?;
        let data = package.encode(&fresh)?;
        let out = Parts::read(&data)?;
        assert_eq!(out.text(MASTER)?, parts.text(MASTER)?);
        assert_eq!(out.text(LAYOUT)?, parts.text(LAYOUT)?);
        assert_eq!(out.text(THEME)?, parts.text(THEME)?);
        let (pkg, restored) = Package::open(&data)?;
        let open = restored.snapshot()?;
        let m = open.model();
        assert_eq!(m.slide_design().masters.len(), 2);
        assert_eq!(m.slide_design().layouts.len(), 2);
        let restored_page = m.slides()[0];
        let id = m.order()[0];
        let resolved = m.effective_box(id)?;
        assert_eq!(resolved.text(), "EOC\n形式");
        assert_eq!(resolved.paragraphs[0].format.bold, Some(true));
        assert_eq!(resolved.paragraphs[0].formats[0].format.bold, Some(false));
        assert_eq!(resolved.paragraphs[1].alignment, Alignment::Center);
        assert_eq!(resolved.margins, [8, 2, 3, 4]);
        assert_eq!(resolved.columns, 2);
        assert_eq!(resolved.fit, BoxFit::Shrink { minimum: 1_000 });
        assert_eq!(
            m.slide_background(restored_page)?,
            Some(Fill::Solid([9, 8, 7, 255]))
        );
        let direct = restored.edit(open.version(), |tx| {
            tx.set_text_format(id, 0..3, Format::default())?;
            let mut local = tx.model().page_design(restored_page)?.clone();
            local.layer.background = Some(SlidePaint::None);
            tx.set_page_design(restored_page, local)
        })?;
        let snapshot = Package::open(&pkg.encode(&direct)?)?.1.snapshot()?;
        assert_eq!(
            snapshot
                .model()
                .slide_background(snapshot.model().slides()[0])?,
            None
        );
        let resolved = snapshot
            .model()
            .effective_box(snapshot.model().order()[0])?;
        assert_eq!(resolved.paragraphs[0].formats[0].format.bold, Some(true));
    }
    Ok(())
}

#[test]
fn unrepresentable_pptx_autofit_and_unknown_content_are_never_flattened() -> Result<()> {
    let class = Conformance::Strict;
    let mut parts = sample(class)?;
    let src = parts
        .text(SLIDE)?
        .replace("<a:bodyPr ", r#"<a:bodyPr xmlns:u="urn:1" u:n="1" "#);
    parts.set(SLIDE, src.clone())?;
    let (pkg, doc) = Package::open(&parts.encode()?)?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    let result = doc.edit(before.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(0..6, "形势")])
    });
    assert!(matches!(result, Err(ModelError::Restricted { .. })));
    assert_eq!(Parts::read(&pkg.encode(&before)?)?.text(SLIDE)?, src);
    let parts = sample(class)?;
    let (pkg, doc) = Package::open(&parts.encode()?)?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    let invalid = doc.edit(before.version(), |tx| {
        let mut design = tx.model().box_design(id)?.unwrap().clone();
        design.properties.fit = Some(BoxFit::Shrink { minimum: 25_000 });
        tx.set_box_design(id, design)
    })?;
    assert_eq!(pkg.encode(&invalid), Err(Error::Unrepresentable));
    assert_eq!(
        Parts::read(&pkg.encode(&before)?)?.text(SLIDE)?,
        parts.text(SLIDE)?
    );
    Ok(())
}
