use super::*;

fn key(kind: PlaceholderKind, index: u32) -> Placeholder {
    Placeholder {
        kind,
        index: Some(index),
    }
}

fn fill(slot: ThemeColor) -> SlideColorMap {
    SlideColorMap::Override(BTreeMap::from([(ThemeColor::Text1, slot)]))
}

fn formatted(class: Conformance) -> Result<Parts> {
    let mut parts = sample(class)?;
    let a = class.drawing();
    let master=parts.text(MASTER)?.replace(
        r#"<p:bgPr><a:solidFill><a:schemeClr val="accent2"/></a:solidFill></p:bgPr>"#,
        r#"<p:bgRef idx="1001"><a:schemeClr val="tx1"/></p:bgRef>"#
    ).replace(r#"tx1="dk1""#,r#"tx1="accent2""#)
    .replace("<p:txStyles>", r#"<p:hf ftr="0" dt="1" sldNum="0" u:n="1"/><p:txStyles>"#)
    .replace("</p:spTree>",r#"<p:sp><p:nvSpPr><p:cNvPr id="3" name="3"/><p:cNvSpPr/><p:nvPr><p:ph type="ftr" idx="4"/></p:nvPr></p:nvSpPr>
        <p:spPr><a:xfrm><a:off x="2" y="8"/><a:ext cx="38100" cy="38100"/></a:xfrm></p:spPr>
        <p:txBody><a:bodyPr/><a:p><a:r><a:rPr u:n="4"/><a:t>形式</a:t></a:r></a:p></p:txBody></p:sp></p:spTree>"#);
    let mapping = master
        .split_once("<p:clrMap ")
        .unwrap()
        .1
        .split_once("/>")
        .unwrap()
        .0
        .replace(r#"tx1="accent2""#, r#"tx1="accent1""#);
    parts.set(MASTER, master)?;
    let layout=parts.text(LAYOUT)?.replace("<p:sldLayout ",
        r#"<p:sldLayout showMasterSp="0" showMasterPhAnim="0" "#)
        .replace("</p:cSld>",&format!(r#"</p:cSld><p:clrMapOvr xmlns:a="{a}"><a:overrideClrMapping {mapping}/></p:clrMapOvr><p:hf ftr="1"/>"#));
    parts.set(LAYOUT, layout)?;
    let slide = parts
        .text(SLIDE)?
        .replace(
            r#"val="accent1"/></a:solidFill>"#,
            r#"val="tx1"/></a:solidFill><a:ea typeface="+mj-ea"/><a:cs typeface="+mn-cs"/>"#,
        )
        .replace(
            r#"sz="1400"/>"#,
            r#"sz="1400"><a:solidFill><a:schemeClr val="dk1"/></a:solidFill></a:rPr>"#,
        )
        .replace(
            r#"anchor="ctr""#,
            r#"anchor="ctr" rtlCol="1" vert="eaVert""#,
        );
    parts.set(SLIDE, slide)?;
    let theme = parts
        .text(THEME)?
        .replacen(r#"<a:ea typeface=""/>"#, r#"<a:ea typeface="EOC"/>"#, 1)
        .replacen(
            "</a:majorFont>",
            r#"<a:font script="Hans" typeface="EOC"/></a:majorFont>"#,
            1,
        );
    parts.set(THEME, theme)?;
    Ok(parts)
}

#[test]
fn logical_colors_are_mapped_per_page_and_flags_fields_and_font_slots_remain_editable() -> Result<()>
{
    for class in [Conformance::Strict, Conformance::Transitional] {
        let parts = formatted(class)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let m = initial.model();
        let slide = m.slides()[0];
        let id = m.order()[0];
        let display = m.slide_display(slide)?;
        assert!(!display.show_master_shapes && !display.show_master_placeholder_animations);
        assert!(!display.show_slide_number && display.show_date && display.show_footer);
        assert_eq!(m.slide_field(slide, PlaceholderKind::Footer)?, Some("形式"));
        assert_eq!(
            m.slide_background(slide)?,
            Some(Fill::Solid([0, 117, 107, 255]))
        );
        assert_eq!(m.slide_color(slide, ThemeColor::Text1)?, [0, 117, 107]);
        assert_eq!(m.slide_color(slide, ThemeColor::Dark1)?, [20, 47, 67]);
        let body = m.effective_box(id)?;
        assert_eq!(body.writing, BoxWriting::EastAsianVertical);
        assert!(body.rtl_columns);
        let run = &body.paragraphs[0].formats[0];
        assert_eq!(run.format.color_rgb, Some([0, 117, 107]));
        assert_eq!(run.format.font_family.as_deref(), Some("EOC"));
        assert_eq!(
            body.paragraphs[0].formats[1].format.color_rgb,
            Some([20, 47, 67])
        );
        let changed = doc.edit(initial.version(), |tx| {
            let mut page = tx.model().page_design(slide)?.clone();
            page.layer.color_map = Some(SlideColorMap::Master);
            page.layer.show_master_shapes = Some(true);
            page.layer.show_master_placeholder_animations = Some(true);
            tx.set_page_design(slide, page)?;
            let mut registry = tx.model().slide_design().clone();
            let layer = &mut registry.masters.get_mut(MASTER).unwrap().layer;
            layer.show_slide_number = Some(true);
            layer
                .placeholder_text
                .insert(key(PlaceholderKind::Footer, 4), "形势".into());
            layer.theme_fonts.major.insert("Hans".into(), "1".into());
            layer.theme_fonts.minor.insert("cs".into(), "2".into());
            tx.set_slide_design(registry)
        })?;
        let bytes = package.encode(&changed)?;
        let raw = Parts::read(&bytes)?;
        assert_eq!(raw.text(LAYOUT)?, parts.text(LAYOUT)?);
        assert!(raw.text(MASTER)?.contains(r#"u:n="4""#));
        assert!(raw.text(MASTER)?.contains(r#"u:n="1""#));
        assert!(raw.text(MASTER)?.contains("<p:bgRef "));
        assert!(raw.text(SLIDE)?.contains("masterClrMapping"));
        let (pkg, opened) = Package::open(&bytes)?;
        let snap = opened.snapshot()?;
        let m = snap.model();
        let slide = m.slides()[0];
        assert_eq!(m.slide_design(), changed.model().slide_design());
        assert_eq!(
            m.slide_background(slide)?,
            Some(Fill::Solid([213, 100, 66, 255]))
        );
        assert!(m.slide_display(slide)?.show_master_shapes);
        assert!(m.slide_display(slide)?.show_slide_number);
        assert!(m.slide_display(slide)?.show_master_placeholder_animations);
        assert_eq!(m.slide_field(slide, PlaceholderKind::Footer)?, Some("形势"));
        let local = opened.edit(snap.version(), |tx| {
            let mut page = tx.model().page_design(slide)?.clone();
            page.layer.color_map = Some(fill(ThemeColor::Accent3));
            page.layer.show_master_shapes = None;
            page.layer.show_master_placeholder_animations = None;
            tx.set_page_design(slide, page)
        })?;
        let restored = Package::open(&pkg.encode(&local)?)?.1.snapshot()?;
        let m = restored.model();
        let slide = m.slides()[0];
        assert_eq!(
            m.slide_background(slide)?,
            Some(Fill::Solid([32, 79, 132, 255]))
        );
        assert!(!m.slide_display(slide)?.show_master_shapes);
        assert!(!m.slide_display(slide)?.show_master_placeholder_animations);
        let body = m.effective_box(m.order()[0])?;
        assert_eq!(
            body.paragraphs[0].formats[0].format.color_rgb,
            Some([32, 79, 132])
        );
        assert_eq!(
            body.paragraphs[0].formats[1].format.color_rgb,
            Some([20, 47, 67])
        );
    }
    Ok(())
}

fn inherited_frame(class: Conformance) -> Result<Parts> {
    let mut parts = sample(class)?;
    let frame = r#"<p:spPr><a:xfrm><a:off x="635" y="635"/><a:ext cx="1300000" cy="1400000"/></a:xfrm></p:spPr>"#;
    let master=parts.text(MASTER)?.replace("</p:spTree>",&format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="3" name="3"/><p:cNvSpPr/><p:nvPr><p:ph type="body" idx="2"/></p:nvPr></p:nvSpPr>{frame}<p:txBody><a:bodyPr/><a:p><a:r><a:t>形势</a:t></a:r></a:p></p:txBody></p:sp></p:spTree>"#));
    parts.set(MASTER, master)?;
    let layout = parts.text(LAYOUT)?.replace(frame, "<p:spPr/>");
    parts.set(LAYOUT, layout)?;
    Ok(parts)
}

#[test]
fn reapply_fetches_a_master_frame_without_copying_the_prompt_or_removing_local_text() -> Result<()>
{
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut parts = inherited_frame(class)?;
        let slide=parts.text(SLIDE)?.replace("<p:spPr/>",r#"<p:spPr><a:xfrm><a:off x="800" y="980"/><a:ext cx="10000" cy="20000"/></a:xfrm></p:spPr>"#);
        parts.set(SLIDE, slide)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let page = initial.model().slides()[0];
        let id = initial.model().order()[0];
        assert!(!initial.model().box_design(id)?.unwrap().inherit_frame);
        let applied = doc.edit(initial.version(), |tx| tx.reapply_layout(page, LAYOUT))?;
        let bytes = pkg.encode(&applied)?;
        let raw = Parts::read(&bytes)?;
        assert!(!raw.text(SLIDE)?.contains("xfrm"));
        assert!(!raw.text(SLIDE)?.contains("形势"));
        assert_eq!(raw.text(MASTER)?, parts.text(MASTER)?);
        let (pkg, doc) = Package::open(&bytes)?;
        let initial = doc.snapshot()?;
        let m = initial.model();
        let id = m.order()[0];
        assert_eq!(m.order().len(), 1);
        assert_eq!(
            crate::textbox(m, id)?,
            ((635, 635, 1300000, 1400000), "形式123\nEOC")
        );
        assert_eq!(
            m.effective_box(id)?.paragraphs[0].formats[1].format.bold,
            Some(false)
        );
        assert!(m.box_design(id)?.unwrap().inherit_frame);
        let reset = doc.edit(initial.version(), |tx| tx.reset_box_format(id))?;
        let bytes = pkg.encode(&reset)?;
        let (pkg, doc) = Package::open(&bytes)?;
        let snap = doc.snapshot()?;
        let m = snap.model();
        let id = m.order()[0];
        assert!(m.text_formats(id)?.is_empty());
        assert_eq!(m.effective_box(id)?.paragraphs[0].format.bold, Some(true));
        let adjusted = doc.edit(snap.version(), |tx| {
            let mut design = tx.model().slide_design().clone();
            let parent = &mut design.masters.get_mut(MASTER).unwrap().layer;
            parent
                .placeholder_frames
                .get_mut(&key(PlaceholderKind::Body, 2))
                .unwrap()
                .left_emu = 4400;
            tx.set_slide_design(design)
        })?;
        let final_bytes = pkg.encode(&adjusted)?;
        assert!(!Parts::read(&final_bytes)?.text(SLIDE)?.contains("xfrm"));
        let restored = Package::open(&final_bytes)?.1.snapshot()?;
        let model = restored.model();
        assert_eq!(
            crate::textbox(model, model.order()[0])?,
            ((4400, 635, 1300000, 1400000), "形式123\nEOC")
        );
    }
    Ok(())
}

fn manual_break(class: Conformance) -> Result<Parts> {
    let mut parts = sample(class)?;
    let input = parts.text(SLIDE)?.replace(
        "</a:r>\n        <a:r><a:rPr b=",
        r#"</a:r><a:br><a:rPr i="0"/></a:br><a:r><a:rPr b="#,
    );
    assert!(input.contains("<a:br>"));
    parts.set(SLIDE, input)?;
    Ok(parts)
}

fn animated_inline_break(class: Conformance) -> Result<Parts> {
    use eoc_model::{AnimationBuild, AnimationEffect, SlideAnimation};

    let mut parts =
        crate::slides::animation::tests::sample(crate::FileFormat::Pptx(class), |target, _| {
            let mut item = SlideAnimation::new(target, AnimationEffect::Appear);
            item.build = AnimationBuild::Paragraph(1);
            vec![item]
        })?;
    let mut slide = parts.text(SLIDE)?.to_owned();
    let p = class.presentation();
    let body = parse(&slide)?
        .descendants()
        .find(|n| n.has_tag_name((p, "txBody")))
        .unwrap()
        .range();
    let a = class.drawing();
    slide.replace_range(
        body,
        &format!(
            r#"<p:txBody xmlns:p="{p}" xmlns:a="{a}"><a:bodyPr/>
        <a:p><a:pPr algn="ctr"/><a:r><a:rPr i="0"/><a:t>EOC&#10;4</a:t></a:r></a:p>
        <a:p><a:pPr algn="r"/><a:r><a:t>形式</a:t></a:r></a:p></p:txBody>"#
        ),
    );
    parts.set(SLIDE, slide)?;
    Ok(parts)
}

#[test]
fn inline_lf_keeps_the_animation_on_the_second_paragraph_after_rewriting() -> Result<()> {
    use eoc_model::AnimationBuild::Paragraph;

    for class in [Conformance::Strict, Conformance::Transitional] {
        let parts = animated_inline_break(class)?;
        for (raw, lines) in [("&#10;", 1_u32), ("\n&#10;", 2)] {
            let mut source = parts.clone();
            source.set(SLIDE, parts.text(SLIDE)?.replace("&#10;", raw))?;
            let (pkg, doc) = Package::open(&source.encode()?)?;
            let start = doc.snapshot()?;
            let id = start.model().order()[0];
            let check = |m: &Model, last: &str| -> Result<()> {
                let id = m.order()[0];
                let page = m.slides()[0];
                let design = m.box_design(id)?.unwrap();
                assert_eq!(design.soft_breaks, (1..=lines).collect::<BTreeSet<_>>());
                assert_eq!(
                    design.paragraphs.keys().copied().collect::<Vec<_>>(),
                    [0, lines + 1]
                );
                let first = format!("EOC{}{last}", "\n".repeat(lines as usize));
                let text = crate::textbox(m, id)?.1;
                assert_eq!(text, format!("{first}\n形式"));
                let [item] = m.slide_animations(page)? else {
                    panic!()
                };
                assert_eq!(item.target, id);
                assert_eq!(item.build, Paragraph(1));
                let paragraphs = m
                    .animation_paragraphs(id)?
                    .map(|(bytes, _)| &text[bytes])
                    .collect::<Vec<_>>();
                assert_eq!(paragraphs, [first.as_str(), "形式"]);
                let mut invalid = item.clone();
                invalid.build = Paragraph(2);
                assert_eq!(invalid.validate(m, page), Err(ModelError::InvalidAnimation));
                Ok(())
            };
            check(start.model(), "4")?;
            let at = 3 + lines as usize;
            let changed = doc.edit(start.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(id), &[(at..at + 1, "12")])
            })?;
            let bytes = pkg.encode(&changed)?;
            let saved = Parts::read(&bytes)?;
            let xml = parse(saved.text(SLIDE)?)?;
            let a = class.drawing();
            let p = class.presentation();
            assert_eq!(
                xml.descendants()
                    .filter(|n| n.has_tag_name((a, "p")))
                    .count(),
                2
            );
            let breaks = xml
                .descendants()
                .filter(|n| n.has_tag_name((a, "br")))
                .collect::<Vec<_>>();
            assert_eq!(breaks.len(), lines as usize);
            for br in breaks {
                assert_eq!(required(br, a, "rPr")?.attribute("i"), Some("0"));
            }
            let ranges = xml
                .descendants()
                .filter(|n| n.has_tag_name((p, "pRg")))
                .map(|n| (n.attribute("st"), n.attribute("end")))
                .collect::<Vec<_>>();
            assert_eq!(ranges, [(Some("1"), Some("1"))]);
            let reopened = Package::open(&bytes)?.1.snapshot()?;
            check(reopened.model(), "12")?;
            assert_eq!(
                reopened.model().text_formats(reopened.model().order()[0])?,
                changed.model().text_formats(id)?
            );
        }
    }
    Ok(())
}

#[test]
fn inline_lf_does_not_allow_rewriting_unknown_properties() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut parts = animated_inline_break(class)?;
        let slide = parts
            .text(SLIDE)?
            .replace("<a:bodyPr/>", r#"<a:bodyPr xmlns:u="urn:1" u:n="1"/>"#);
        parts.set(SLIDE, slide.clone())?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let rejected = doc.edit(before.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(4..5, "12")])
        });
        assert!(matches!(rejected, Err(ModelError::Restricted { .. })));
        assert_eq!(Parts::read(&pkg.encode(&before)?)?.text(SLIDE)?, slide);
    }
    Ok(())
}

#[test]
fn native_manual_breaks_retain_their_style_through_edits_page_copy_and_new_part_output()
-> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let parts = manual_break(class)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let slide = start.model().slides()[0];
        let id = start.model().order()[0];
        let display = start.model().effective_box(id)?;
        assert_eq!(display.text(), "形式\n123\nEOC");
        assert_eq!(display.paragraphs[1].alignment, Alignment::Center);
        assert_eq!(display.paragraphs[1].flow.first_line, Some(0));
        assert!(display.paragraphs[1].flow.suppress_numbering);
        assert_eq!(display.paragraphs[0].flow.after, Some(0));
        let changed = doc.edit(start.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0..6, "形势"), (7..10, "12")])?;
            tx.duplicate_slide(slide)?;
            Ok(())
        })?;
        let output = pkg.encode(&changed)?;
        let parts = Parts::read(&output)?;
        let opc = Opc::open(&parts)?;
        let names = paths(&opc)?;
        assert_eq!(names.len(), 2);
        for path in &names {
            let doc = parse(parts.text(path)?)?;
            let a = class.drawing();
            let root = doc.root_element();
            assert_eq!(
                root.descendants()
                    .filter(|n| n.has_tag_name((a, "p")))
                    .count(),
                2
            );
            let br = root
                .descendants()
                .find(|n| n.has_tag_name((a, "br")))
                .unwrap();
            assert_eq!(required(br, a, "rPr")?.attribute("i"), Some("0"));
        }
        let (pkg, opened) = Package::open(&output)?;
        let snap = opened.snapshot()?;
        for &id in snap.model().order() {
            assert_eq!(crate::textbox(snap.model(), id)?.1, "形势\n12\nEOC");
            let body = super::super::body(class, snap.model(), id)?;
            let xml = parse(&body)?;
            let mut reader = decode::Decoder::new(class);
            let (fresh, _) = reader.body(xml.root_element())?;
            assert_eq!(fresh.soft_breaks, BTreeSet::from([1]));
            assert_eq!(
                fresh.paragraphs,
                snap.model().box_design(id)?.unwrap().paragraphs
            );
        }
        let id = snap.model().order()[0];
        let changed = opened.edit(snap.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0..0, "1\n")])
        })?;
        let edited = Package::open(&pkg.encode(&changed)?)?.1.snapshot()?;
        assert_eq!(
            edited
                .model()
                .box_design(edited.model().order()[0])?
                .unwrap()
                .soft_breaks,
            BTreeSet::from([2])
        );
        assert_eq!(
            edited
                .model()
                .box_design(edited.model().order()[1])?
                .unwrap()
                .soft_breaks,
            BTreeSet::from([1])
        );
    }
    Ok(())
}

#[test]
fn vertical_text_and_rtl_columns_keep_manual_breaks_editable_after_reopening() -> Result<()> {
    let scaled = BoxFit::Scaled {
        scale: 92_000,
        line_reduction: 20_000,
    };
    for class in [Conformance::Strict, Conformance::Transitional] {
        let source = manual_break(class)?.encode()?;
        for (writing, rtl, fit) in [
            (Some(BoxWriting::EastAsianVertical), None, BoxFit::None),
            (None, Some(true), scaled),
            (
                Some(BoxWriting::Vertical270),
                Some(true),
                BoxFit::ResizeShape,
            ),
        ] {
            let (pkg, doc) = Package::open(&source)?;
            let start = doc.snapshot()?;
            let id = start.model().order()[0];
            let mut design = start.model().box_design(id)?.unwrap().clone();
            design.properties.writing = writing;
            design.properties.rtl_columns = rtl;
            design.properties.fit = Some(fit);
            let configured =
                doc.edit(start.version(), |tx| tx.set_box_design(id, design.clone()))?;
            let (mut pkg, mut doc) = Package::open(&pkg.encode(&configured)?)?;
            for (range, insert, expected) in
                [(8..8, "4", "形式\n1423\nEOC"), (8..9, "", "形式\n123\nEOC")]
            {
                let before = doc.snapshot()?;
                let id = before.model().order()[0];
                assert_eq!(
                    before.model().capability(id)?,
                    eoc_model::Capability::Editable
                );
                assert_eq!(before.model().box_design(id)?, Some(&design));
                let changed = doc.edit(before.version(), |tx| {
                    tx.replace_utf8(EditTarget::Object(id), &[(range, insert)])
                })?;
                (pkg, doc) = Package::open(&pkg.encode(&changed)?)?;
                let reopened = doc.snapshot()?;
                let model = reopened.model();
                let target = model.order()[0];
                assert_eq!(model.effective_box(target)?.text(), expected);
                assert_eq!(model.box_design(target)?, Some(&design));
                assert_eq!(
                    model.text_formats(target)?,
                    changed.model().text_formats(id)?
                );
            }
            let restored = doc.snapshot()?;
            let model = restored.model();
            assert_eq!(
                model.effective_box(model.order()[0])?,
                configured.model().effective_box(id)?
            );
        }
    }
    Ok(())
}

#[test]
fn unsupported_vertical_text_properties_still_protect_manual_breaks() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        for extra in [r#"lIns="-1""#, r#"xmlns:u="urn:1" u:n="1""#] {
            let mut parts = manual_break(class)?;
            let slide = parts.text(SLIDE)?.replace(
                "<a:bodyPr ",
                &format!(r#"<a:bodyPr vert="eaVert" rtlCol="1" {extra} "#),
            );
            parts.set(SLIDE, slide.clone())?;
            let (pkg, doc) = Package::open(&parts.encode()?)?;
            let before = doc.snapshot()?;
            let id = before.model().order()[0];
            let result = doc.edit(before.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(id), &[(8..8, "4")])
            });
            assert!(matches!(result, Err(ModelError::Restricted { .. })));
            assert_eq!(Parts::read(&pkg.encode(&before)?)?.text(SLIDE)?, slide);
        }
    }
    Ok(())
}

#[test]
fn plain_text_default_fill_and_explicit_placeholder_no_fill_remain_distinct() -> Result<()> {
    for class in [Conformance::Transitional, Conformance::Strict] {
        let mut parts = sample(class)?;
        let a = class.drawing();
        let layout = parts.text(LAYOUT)?.replace(
            "</a:xfrm></p:spPr>",
            r#"</a:xfrm><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></p:spPr>"#,
        );
        parts.set(LAYOUT, layout)?;
        let slide = parts.text(SLIDE)?.replace(
            "<p:spPr/>",
            &format!(r#"<p:spPr xmlns:a="{a}"><a:noFill/></p:spPr>"#),
        );
        parts.set(SLIDE, slide)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let page = initial.model().slides()[0];
        let id = initial.model().order()[0];
        assert_eq!(
            initial.model().box_design(id)?.unwrap().properties.fill,
            Some(SlidePaint::None)
        );
        assert_eq!(initial.model().effective_box(id)?.style.fill, None);
        let next = doc.edit(initial.version(), |tx| {
            let mut design = tx.model().box_design(id)?.unwrap().clone();
            design.properties.fill = None;
            tx.set_box_design(id, design)?;
            tx.insert_on_slide(
                page,
                eoc_model::Drawing {
                    top_emu: 0,
                    left_emu: 0,
                    width_emu: 2000,
                    height_emu: 2000,
                    shape: Shape::TextBox("EOC".into()),
                },
            )?;
            Ok(())
        })?;
        let result = Package::open(&package.encode(&next)?)?.1.snapshot()?;
        let model = result.model();
        let [bound, plain] = model.order() else {
            panic!()
        };
        assert_eq!(
            model.effective_box(*bound)?.style.fill,
            Some(Fill::Solid([0, 117, 107, 255]))
        );
        assert!(model.box_design(*plain)?.is_none());
        assert_eq!(model.effective_box(*plain)?.style.fill, None);
    }
    Ok(())
}

#[test]
fn header_switches_and_hidden_shapes_are_independent_and_field_style_does_not_follow_an_unrelated_layout_index()
-> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut parts = formatted(class)?;
        let master=parts.text(MASTER)?
            .replace(r#"<p:cNvPr id="3" name="3"/>"#,r#"<p:cNvPr id="3" name="3" hidden="1" u:n="5"/>"#)
            .replace(r#"<a:p><a:r><a:rPr u:n="4"/>"#, r#"<a:p><a:pPr algn="ctr"><a:defRPr b="1"/></a:pPr>
                <a:r><a:rPr u:n="4" b="0" sz="1500"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill></a:rPr>"#);
        parts.set(MASTER, master)?;
        let a = class.drawing();
        let layout=parts.text(LAYOUT)?.replace("</p:spTree>",&format!(r#"<p:sp xmlns:a="{a}">
            <p:nvSpPr><p:cNvPr id="4" name="4"/><p:cNvSpPr/><p:nvPr><p:ph type="title" idx="4" hasCustomPrompt="1"/></p:nvPr></p:nvSpPr>
            <p:spPr><a:xfrm><a:off x="32" y="64"/><a:ext cx="635000" cy="635000"/></a:xfrm></p:spPr>
            <p:txBody><a:bodyPr/><a:lstStyle><a:lvl1pPr><a:defRPr sz="8000"/></a:lvl1pPr></a:lstStyle><a:p><a:r><a:t>形势</a:t></a:r></a:p></p:txBody></p:sp></p:spTree>"#));
        parts.set(LAYOUT, layout)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let model = initial.model();
        let page = model.slides()[0];
        assert_eq!(
            model.slide_layout(page)?.unwrap().layer.show_footer,
            Some(true)
        );
        assert!(!model.slide_display(page)?.show_footer);
        assert!(model.slide_fields(page)?.is_empty());
        let enabled = doc.edit(initial.version(), |tx| {
            let mut design = tx.model().slide_design().clone();
            let field = key(PlaceholderKind::Footer, 4);
            design
                .masters
                .get_mut(MASTER)
                .unwrap()
                .layer
                .placeholder_hidden
                .insert(field, false);
            tx.set_slide_design(design)
        })?;
        let output = package.encode(&enabled)?;
        let raw = Parts::read(&output)?;
        assert!(raw.text(MASTER)?.contains(r#"hidden="0" u:n="5""#));
        assert!(raw.text(MASTER)?.contains(r#"u:n="4" b="0" sz="1500""#));
        assert_eq!(raw.text(LAYOUT)?, parts.text(LAYOUT)?);
        let snap = Package::open(&output)?.1.snapshot()?;
        let page = snap.model().slides()[0];
        // PowerPoint shows a footer only on a slide that has the placeholder itself.
        assert!(snap.model().slide_display(page)?.show_footer);
        assert!(snap.model().slide_fields(page)?.is_empty());
        let snap = snap.preview_edit(|tx| {
            let mut design = tx.model().slide_design().clone();
            design.own_fields = false;
            tx.set_slide_design(design)
        })?;
        let model = snap.model();
        let fields = model.slide_fields(page)?;
        assert_eq!(fields.len(), 1);
        let (frame, visible) = &fields[0];
        assert_eq!(frame.left_emu, 2);
        assert_eq!(visible.text(), "形式");
        let first = &visible.paragraphs[0];
        assert_eq!(first.alignment, Alignment::Center);
        assert_eq!(
            first.format.font_size_hundredths_pt.map(|v| v.get()),
            Some(1500)
        );
        assert_eq!(first.format.bold, Some(false));
        assert_eq!(first.format.color_rgb, Some([0, 117, 107]));
        assert_eq!(model.order().len(), 1);
    }
    Ok(())
}

#[test]
fn an_unstyled_odp_master_reuses_the_blank_layout_without_flattening_manual_breaks() -> Result<()> {
    use crate::{OdfVersion, odf, slides};
    for version in [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ] {
        let mut parts = odf::blank(DocumentApp::Show, version)?;
        let content = parts.text(odf::CONTENT)?.replace(
            "</office:presentation>",
            r#"<draw:page draw:name="2" draw:master-page-name="Default">
<draw:frame svg:x="-1pt" svg:y="1cm" svg:width="2cm" svg:height="3cm">
<draw:text-box><text:p>形式<text:tab/><text:line-break/>EOC</text:p><text:p>形势</text:p></draw:text-box>
</draw:frame></draw:page></office:presentation>"#,
        );
        parts.set(odf::CONTENT, content)?;
        let mut snapshot = Package::open(&parts.encode()?)?.1.snapshot()?;
        let original = snapshot.model();
        let id = original.order()[0];
        let expected = original.box_design(id)?.unwrap().clone();
        assert_eq!(expected.soft_breaks, BTreeSet::from([1]));
        assert!(original.slide_design().themes.is_empty());
        for class in [Conformance::Strict, Conformance::Transitional] {
            let out = slides::convert::build(snapshot.model(), class)?;
            let opc = Opc::open(&out)?;
            let pages = paths(&opc)?;
            assert_eq!(pages.len(), 2);
            for page in &pages {
                assert_eq!(
                    opc.single_related(page, "slideLayout")?.as_deref(),
                    Some(LAYOUT)
                );
            }
            let doc = parse(out.text(&pages[1])?)?;
            let count = |tag: &str| {
                doc.descendants()
                    .filter(|n| n.has_tag_name((class.drawing(), tag)))
                    .count()
            };
            assert_eq!((count("p"), count("br")), (2, 1));
            snapshot = Package::open(&out.encode()?)?.1.snapshot()?;
            let model = snapshot.model();
            assert_eq!(model.slide_design().masters.len(), 1);
            assert_eq!(model.slide_design().layouts.len(), 1);
            let id = model.order()[0];
            assert_eq!(model.box_design(id)?, Some(&expected));
            assert_eq!(model.effective_box(id)?.text(), "形式\t\nEOC\n形势");
        }
    }
    Ok(())
}

#[test]
fn an_unmatched_layout_retains_the_original_index_across_reopen_and_rebind() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        for explicit in [true, false] {
            let mut parts = sample(class)?;
            if !explicit {
                parts.set(
                    SLIDE,
                    parts
                        .text(SLIDE)?
                        .replace(r#"<p:ph type="body" idx="7"/>"#, r#"<p:ph idx="7"/>"#),
                )?;
            }
            let (pkg, doc) = Package::open(&parts.encode()?)?;
            let before = doc.snapshot()?;
            let first = before.model().slides()[0];
            let detached = doc.edit(before.version(), |tx| {
                let mut defs = tx.model().slide_design().clone();
                defs.layouts.insert(
                    "3".into(),
                    eoc_model::SlideLayout {
                        master: MASTER.into(),
                        ..Default::default()
                    },
                );
                tx.set_slide_design(defs)?;
                tx.reapply_layout(first, "3")
            })?;
            let bytes = pkg.encode(&detached)?;
            let edited = Parts::read(&bytes)?;
            assert!(edited.text(SLIDE)?.contains(r#"idx="7""#));
            let (pkg, doc) = Package::open(&bytes)?;
            let snap = doc.snapshot()?;
            let page = snap.model().slides()[0];
            let id = snap.model().order()[0];
            let local = snap.model().box_design(id)?.unwrap();
            assert!(!local.inherit_frame);
            assert_eq!(local.placeholder, Some(key(PlaceholderKind::Body, 7)));
            assert_eq!(
                crate::textbox(snap.model(), id)?,
                ((635, 635, 1300000, 1400000), "形式123\nEOC")
            );
            let again = doc.edit(snap.version(), |tx| tx.reapply_layout(page, LAYOUT))?;
            let data = pkg.encode(&again)?;
            let restored = Package::open(&data)?.1.snapshot()?;
            let m = restored.model();
            let rebound = m.order()[0];
            assert!(m.box_design(rebound)?.unwrap().inherit_frame);
            assert_eq!(
                m.effective_box(rebound)?,
                before.model().effective_box(before.model().order()[0])?
            );
        }
    }
    Ok(())
}
