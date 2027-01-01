use super::*;
use eoc_model::{DrawingStyle, Stroke};

const STYLE: &str = r#"<p:style><a:lnRef idx="2"><a:schemeClr val="accent1"><a:shade val="15000"/></a:schemeClr></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></p:style>"#;
// Colors of PowerPoint 16.0.20625 for accent 1 of the Office theme and this style.
const FILL: [u8; 4] = [21, 96, 130, 255];
const EDGE: [u8; 4] = [4, 36, 51, 255];

fn shape(id: u32, props: &str, style: &str, run: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{id}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>
<p:spPr><a:xfrm><a:off x="635" y="635"/><a:ext cx="1270000" cy="635000"/></a:xfrm>
<a:prstGeom prst="rect"><a:avLst/></a:prstGeom>{props}</p:spPr>{style}
<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r>{run}<a:t>EOC</a:t></a:r></a:p></p:txBody></p:sp>"#
    )
}

fn deck(shapes: &str) -> Result<Parts> {
    let mut parts = crate::opc::blank(DocumentApp::Show, Conformance::Transitional)?;
    let theme = parts.text(THEME)?.replace("00756B", "156082");
    parts.set(THEME, theme)?;
    let a = Conformance::Transitional.drawing();
    let slide = parts
        .text(SLIDE)?
        .replace("<p:sld ", &format!(r#"<p:sld xmlns:a="{a}" "#))
        .replace("</p:spTree>", &format!("{shapes}</p:spTree>"));
    parts.set(SLIDE, slide)?;
    Ok(parts)
}

fn text_color(model: &Model, id: ObjectId) -> Result<Option<[u8; 3]>> {
    Ok(model.effective_box(id)?.paragraphs[0].formats[0]
        .format
        .color_rgb)
}

#[test]
fn a_shape_takes_fill_line_and_text_color_from_its_style_and_states_its_own_first() -> Result<()> {
    let red = r#"<a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#;
    let cases = [
        // What the file states, then fill, line and text color.
        (
            String::new(),
            STYLE,
            "",
            Some(FILL),
            Some((12_700, EDGE)),
            [255; 3],
        ),
        (
            format!("<a:noFill/><a:ln w=\"6350\">{red}</a:ln>"),
            STYLE,
            r#"<a:rPr><a:solidFill><a:srgbClr val="0000FF"/></a:solidFill></a:rPr>"#,
            None,
            Some((6_350, [255, 0, 0, 255])),
            [0, 0, 255],
        ),
        // A line that states only its width keeps the color of the style.
        (
            r#"<a:ln w="25400"/>"#.into(),
            STYLE,
            "",
            Some(FILL),
            Some((25_400, EDGE)),
            [255; 3],
        ),
        (
            "<a:ln><a:noFill/></a:ln>".into(),
            STYLE,
            "",
            Some(FILL),
            None,
            [255; 3],
        ),
        (String::new(), "", "", None, None, [0x14, 0x2F, 0x43]),
    ];
    let shapes: String = cases
        .iter()
        .zip(2..)
        .map(|((props, style, run, ..), id)| shape(id, props, style, run))
        .collect();
    let parts = deck(&shapes)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let model = start.model();
    assert_eq!(model.diagnostics().count(), 0);
    for (&id, (.., fill, line, text)) in model.order().iter().zip(cases) {
        let style = model.effective_box(id)?.style;
        assert_eq!(style.fill, fill.map(Fill::Solid));
        let line = line.map(|(width_emu, rgba)| Stroke { width_emu, rgba });
        assert_eq!(style.stroke, line);
        assert_eq!(text_color(model, id)?, Some(text));
    }
    let saved = Parts::read(&package.encode(&start)?)?;
    assert_eq!(saved.text(SLIDE)?, parts.text(SLIDE)?);
    Ok(())
}

#[test]
fn removing_or_changing_what_a_style_supplies_is_written_to_the_shape() -> Result<()> {
    let parts = deck(&shape(2, "", STYLE, ""))?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let blue = Stroke {
        width_emu: 19_050,
        rgba: [0, 0, 255, 255],
    };
    for (fill, stroke) in [
        (None, None),
        (Some(Fill::Solid([9, 8, 7, 255])), Some(blue)),
    ] {
        let wanted = DrawingStyle {
            fill: fill.clone(),
            stroke,
            ..Default::default()
        };
        let version = doc.snapshot()?.version();
        let next = doc.edit(version, |tx| tx.set_drawing_style(id, wanted))?;
        let bytes = package.encode(&next)?;
        assert!(Parts::read(&bytes)?.text(SLIDE)?.contains(STYLE));
        let again = Package::open(&bytes)?.1.snapshot()?;
        let model = again.model();
        let id = model.order()[0];
        let style = model.effective_box(id)?.style;
        assert_eq!((style.fill, style.stroke), (fill, stroke));
        assert_eq!(text_color(model, id)?, Some([255; 3]));
    }
    Ok(())
}

#[test]
fn what_a_style_names_but_cannot_be_drawn_is_reported_and_still_opens() -> Result<()> {
    let gradient = STYLE.replace(r#"<a:fillRef idx="1">"#, r#"<a:fillRef idx="9">"#);
    let odd = STYLE.replace(r#"<a:shade val="15000"/>"#, "<a:comp/>");
    let parts = deck(&(shape(2, "", &gradient, "") + &shape(3, "", &odd, "")))?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let model = start.model();
    let kinds: Vec<_> = model
        .diagnostics()
        .map(|d| (d.kind, d.location.object()))
        .collect();
    let unread = DiagnosticKind::UnknownLayoutOption;
    let [first, second] = model.order() else {
        panic!()
    };
    assert_eq!(kinds, [(unread, Some(*first)), (unread, Some(*second))]);
    assert_eq!(model.effective_box(*first)?.style.fill, None);
    assert_eq!(model.effective_box(*second)?.style.stroke, None);
    let saved = Parts::read(&package.encode(&start)?)?;
    assert_eq!(saved.text(SLIDE)?, parts.text(SLIDE)?);
    Ok(())
}

#[test]
fn changed_theme_colors_reach_list_styles_runs_fills_and_backgrounds() -> Result<()> {
    let tint =
        r#"<a:solidFill><a:schemeClr val="tx1"><a:tint val="82000"/></a:schemeClr></a:solidFill>"#;
    let dark = r#"<a:solidFill><a:schemeClr val="accent1"><a:lumMod val="50000"/></a:schemeClr></a:solidFill>"#;
    let half = r#"<a:solidFill><a:schemeClr val="accent1"><a:alpha val="50000"/></a:schemeClr></a:solidFill>"#;
    let run = format!("<a:rPr>{dark}</a:rPr>");
    let listed = shape(2, half, "", "").replace(
        "<a:lstStyle/>",
        &format!("<a:lstStyle><a:lvl1pPr><a:defRPr>{tint}</a:defRPr></a:lvl1pPr></a:lstStyle>"),
    );
    let mut parts = deck(&(listed + &shape(3, "", "", &run)))?;
    let slide = parts.text(SLIDE)?.replace(
        "<p:spTree>",
        &format!("<p:bg><p:bgPr>{dark}</p:bgPr></p:bg><p:spTree>"),
    );
    parts.set(SLIDE, slide)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let model = start.model();
    assert_eq!(model.diagnostics().count(), 0);
    let [first, second] = model.order() else {
        panic!()
    };
    // Half the luminance of 156082 and 82 % of 142F43 in linear light, the rest white.
    let (darker, lighter) = ([11, 48, 65], [119, 124, 131]);
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 1);
    assert!(near(text_color(model, *first)?.unwrap(), lighter));
    assert!(near(text_color(model, *second)?.unwrap(), darker));
    let fill = model.effective_box(*first)?.style.fill;
    assert_eq!(fill, Some(Fill::Solid([21, 96, 130, 128])));
    let page = model.slides()[0];
    let Some(Fill::Solid([r, g, b, 255])) = model.slide_background(page)? else {
        panic!()
    };
    assert!(near([r, g, b], darker));
    let saved = Parts::read(&package.encode(&start)?)?;
    assert_eq!(saved.text(SLIDE)?, parts.text(SLIDE)?);
    Ok(())
}
