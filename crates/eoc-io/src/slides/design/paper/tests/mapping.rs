use super::*;

const ACCENT1: [u8; 3] = [0, 0x75, 0x6b];
const ACCENT2: [u8; 3] = [0xd5, 0x64, 0x42];

fn swapped() -> String {
    MAP.replace(
        r#"accent1="accent1" accent2="accent2""#,
        r#"accent1="accent2" accent2="accent1""#,
    )
}

fn mapped_sample(class: Conformance) -> Result<Parts> {
    let mut parts = sample(class)?;
    let mapping = swapped().replace("p:clrMap", "a:overrideClrMapping");
    let local = parts
        .text(LOCAL)?
        .replace("<a:masterClrMapping/>", &mapping);
    parts.set(LOCAL, local)?;
    Ok(parts)
}

#[test]
fn notes_remap_inherited_colors_only_on_the_overriding_page_across_saves() -> Result<()> {
    for class in CLASSES {
        let mut parts = mapped_sample(class)?;
        let master = parts.text(MASTER)?
            .replace(r#"<a:rPr b="1"/>"#, r#"<a:rPr b="1"><a:solidFill><a:schemeClr val="accent2"/></a:solidFill></a:rPr>"#)
            .replace("<a:t>2026</a:t>", r#"<a:rPr><a:solidFill><a:srgbClr val="00756B"/></a:solidFill></a:rPr><a:t>2026</a:t>"#);
        parts.set(MASTER, master)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let added = doc.edit(start.version(), |tx| {
            let second = tx.insert_slide(1)?;
            tx.set_slide_notes(second, "EOC".into())
        })?;
        let mut bytes = package.encode(&added)?;
        for index in [0, 1] {
            let saved = Parts::read(&bytes)?;
            for path in [MASTER, HANDOUT, THEME] {
                assert_eq!(saved.text(path)?, parts.text(path)?);
            }
            let (package, doc) = Package::open(&bytes)?;
            let snapshot = doc.snapshot()?;
            let model = snapshot.model();
            check_masters(model);
            let page = model.slides()[index];
            let other = model.slides()[1 - index];
            let paper = model.notes_layout(page)?;
            assert_eq!(paper.background, Some(ACCENT1));
            assert_eq!(paper.fields[&Body].format.color_rgb, Some(ACCENT2));
            assert_eq!(paper.fields[&Body].format.bold, Some(false));
            assert_eq!(paper.fields[&Body].format.italic, Some(true));
            assert_eq!(paper.fields[&SlideNumber].format.color_rgb, Some(ACCENT1));
            assert_eq!(paper.fields[&Date].format.color_rgb, Some(ACCENT1));
            assert_eq!(
                model.notes_master().fields[&SlideNumber].format.color_rgb,
                Some(ACCENT2)
            );
            assert_eq!(model.notes_layout(other)?, model.notes_master());
            assert_eq!(model.slide_notes(other)?, "EOC");
            if index == 0 {
                let moved = doc.edit(snapshot.version(), |tx| {
                    tx.move_slide(other, 0)?;
                    tx.set_slide_notes(page, "2026".into())
                })?;
                bytes = package.encode(&moved)?;
            } else {
                assert_eq!(model.slide_notes(page)?, "2026");
            }
        }
    }
    Ok(())
}

#[test]
fn an_explicit_identity_mapping_can_replace_a_swapped_notes_master_map() -> Result<()> {
    for class in CLASSES {
        let mut parts = sample(class)?;
        let master = parts.text(MASTER)?.replace(MAP, &swapped());
        parts.set(MASTER, master)?;
        let original = parts.text(LOCAL)?.to_owned();
        let identity = MAP.replace("p:clrMap", "a:overrideClrMapping");
        for (mapping, background, body) in [
            ("<a:masterClrMapping/>", ACCENT1, ACCENT2),
            (identity.as_str(), ACCENT2, ACCENT1),
        ] {
            parts.set(LOCAL, original.replace("<a:masterClrMapping/>", mapping))?;
            let snapshot = Package::open(&parts.encode()?)?.1.snapshot()?;
            let model = snapshot.model();
            let paper = model.notes_layout(model.slides()[0])?;
            assert_eq!(model.notes_master().background, Some(ACCENT1));
            assert_eq!(
                model.notes_master().fields[&Body].format.color_rgb,
                Some(ACCENT2)
            );
            assert_eq!(paper.background, Some(background));
            assert_eq!(paper.fields[&Body].format.color_rgb, Some(body));
        }
    }
    Ok(())
}

#[test]
fn local_paints_replace_master_slots_before_resolution() -> Result<()> {
    for class in CLASSES {
        for (background, run, expected) in [
            (
                r#"<a:solidFill><a:srgbClr val="D56442"/></a:solidFill>"#,
                r#"<a:srgbClr val="00756B"/>"#,
                Some(ACCENT2),
            ),
            (r#"<a:noFill/>"#, r#"<a:schemeClr val="accent2"/>"#, None),
        ] {
            let mut parts = mapped_sample(class)?;
            let local = parts
                .text(LOCAL)?
                .replace(
                    "<p:spTree>",
                    &format!("<p:bg><p:bgPr>{background}</p:bgPr></p:bg><p:spTree>"),
                )
                .replace(
                    r#"<a:rPr b="0" sz="2200"/>"#,
                    &format!(r#"<a:rPr b="0" sz="2200"><a:solidFill>{run}</a:solidFill></a:rPr>"#),
                );
            parts.set(LOCAL, local)?;
            let snapshot = Package::open(&parts.encode()?)?.1.snapshot()?;
            let model = snapshot.model();
            check_masters(model);
            let paper = model.notes_layout(model.slides()[0])?;
            assert_eq!(paper.background, expected);
            assert_eq!(paper.fields[&Body].format.color_rgb, Some(ACCENT1));
        }
    }
    Ok(())
}
