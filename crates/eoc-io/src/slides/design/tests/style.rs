use super::*;
use eoc_model::{ColorStop, DrawingStyle, Effects, Glow, InnerShadow, Reflection, Shadow, Stroke};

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

fn gradient(stops: &[(u32, &str)], rest: &str) -> String {
    let list: String = stops
        .iter()
        .map(|(at, color)| format!(r#"<a:gs pos="{at}">{color}</a:gs>"#))
        .collect();
    format!("<a:gradFill><a:gsLst>{list}</a:gsLst>{rest}</a:gradFill>")
}

fn mixed(angle: i32, stops: &[(u32, [u8; 4])]) -> Option<Fill> {
    let stops = stops
        .iter()
        .map(|&(offset, rgba)| ColorStop { offset, rgba })
        .collect();
    Some(Fill::Linear { angle, stops })
}

const ACCENT: &str = r#"<a:schemeClr val="accent1"/>"#;
const RED: &str = r#"<a:srgbClr val="FF0000"><a:alpha val="50000"/></a:srgbClr>"#;
const HALF_RED: [u8; 4] = [255, 0, 0, 128];

#[test]
fn linear_gradients_of_shapes_themes_and_backgrounds_are_read_with_their_direction() -> Result<()> {
    let ends = [(0, ACCENT), (100_000, RED)];
    let plain = gradient(&ends, r#"<a:lin ang="2700000" scaled="0"/>"#);
    let scaled = gradient(&ends, r#"<a:lin ang="2700000" scaled="1"/>"#);
    let round = gradient(&ends, r#"<a:path path="circle"/>"#);
    let listed = gradient(
        &[
            (20_000, r#"<a:schemeClr val="phClr"/>"#),
            (70_000, r#"<a:srgbClr val="000000"/>"#),
        ],
        r#"<a:lin ang="5400000" scaled="0"/>"#,
    );
    let mut parts = deck(
        &(shape(2, &plain, "", "")
            + &shape(3, &scaled, "", "")
            + &shape(4, "", STYLE, "")
            + &shape(5, &round, "", "")),
    )?;
    let theme = parts.text(THEME)?;
    let from = theme.find("<a:fillStyleLst>").unwrap() + "<a:fillStyleLst>".len();
    let first = from + theme[from..].find("</a:solidFill>").unwrap() + "</a:solidFill>".len();
    let theme = format!("{}{listed}{}", &theme[..from], &theme[first..]);
    parts.set(THEME, theme)?;
    let slide = parts.text(SLIDE)?.replace(
        "<p:spTree>",
        &format!("<p:bg><p:bgPr>{plain}</p:bgPr></p:bg><p:spTree>"),
    );
    parts.set(SLIDE, slide)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let model = start.model();
    let fills = model
        .order()
        .iter()
        .map(|&id| Ok(model.effective_box(id)?.style.fill))
        .collect::<Result<Vec<_>>>()?;
    let stops = [(0, FILL), (100_000, HALF_RED)];
    // On a shape of two to one, 45 degrees of a square become the arc tangent of two.
    assert_eq!(
        fills,
        [
            mixed(2_700_000, &stops),
            mixed(3_806_097, &stops),
            mixed(5_400_000, &[(20_000, FILL), (70_000, [0, 0, 0, 255])]),
            None,
        ]
    );
    let page = model.slides()[0];
    assert_eq!(model.slide_background(page)?, mixed(2_700_000, &stops));
    let unread: Vec<_> = model.diagnostics().map(|d| d.location.object()).collect();
    assert_eq!(unread, [Some(model.order()[3])]);
    let saved = Parts::read(&package.encode(&start)?)?;
    assert_eq!(saved.text(SLIDE)?, parts.text(SLIDE)?);
    Ok(())
}

#[test]
fn gradients_and_patterns_can_be_set_changed_and_replaced_and_are_read_back_the_same() -> Result<()>
{
    let own = gradient(
        &[(0, ACCENT), (100_000, RED)],
        r#"<a:lin ang="0" scaled="0"/>"#,
    );
    let mut parts = deck(&(shape(2, &own, "", "") + &shape(3, "", STYLE, "")))?;
    let slide = parts.text(SLIDE)?.replace(
        "<p:spTree>",
        &format!("<p:bg><p:bgPr>{own}</p:bgPr></p:bg><p:spTree>"),
    );
    parts.set(SLIDE, slide)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let next = mixed(
        1_234_567,
        &[(0, [1, 2, 3, 255]), (40_000, HALF_RED), (100_000, FILL)],
    );
    let dots = Fill::Pattern {
        rows: [0xFF, 0x88, 0x88, 0x88, 0xFF, 0x88, 0x88, 0x88],
        foreground: HALF_RED,
        background: FILL,
        unit_emu: 9_525,
    };
    for fill in [
        next.clone(),
        Some(dots),
        next,
        Some(Fill::Solid([9, 8, 7, 255])),
    ] {
        let now = doc.snapshot()?;
        let page = now.model().slides()[0];
        let changed = doc.edit(now.version(), |tx| {
            for &id in now.model().order() {
                let style = DrawingStyle {
                    fill: fill.clone(),
                    ..Default::default()
                };
                tx.set_drawing_style(id, style)?;
            }
            let mut design = now.model().page_design(page)?.clone();
            design.layer.background = fill.clone().map(SlidePaint::Fill);
            tx.set_page_design(page, design)
        })?;
        let again = Package::open(&package.encode(&changed)?)?.1.snapshot()?;
        let model = again.model();
        for &id in model.order() {
            assert_eq!(model.effective_box(id)?.style.fill, fill);
        }
        assert_eq!(model.slide_background(model.slides()[0])?, fill);
    }
    Ok(())
}

#[test]
fn preset_patterns_are_read_with_their_colors_and_unknown_ones_are_reported() -> Result<()> {
    let pattern = |name: &str, ink: &str| {
        format!(
            r#"<a:pattFill prst="{name}"><a:fgClr>{ink}</a:fgClr><a:bgClr>{RED}</a:bgClr></a:pattFill>"#
        )
    };
    let grid = pattern("smGrid", ACCENT);
    let listed = pattern("dkDnDiag", r#"<a:schemeClr val="phClr"/>"#);
    let mut parts = deck(
        &(shape(2, &grid, "", "")
            + &shape(3, "", STYLE, "")
            + &shape(4, &pattern("dots", ACCENT), "", "")),
    )?;
    let theme = parts.text(THEME)?;
    let from = theme.find("<a:fillStyleLst>").unwrap() + "<a:fillStyleLst>".len();
    let first = from + theme[from..].find("</a:solidFill>").unwrap() + "</a:solidFill>".len();
    let theme = format!("{}{listed}{}", &theme[..from], &theme[first..]);
    parts.set(THEME, theme)?;
    let slide = parts.text(SLIDE)?.replace(
        "<p:spTree>",
        &format!("<p:bg><p:bgPr>{grid}</p:bgPr></p:bg><p:spTree>"),
    );
    parts.set(SLIDE, slide)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let model = start.model();
    let dots = |rows| {
        Some(Fill::Pattern {
            rows,
            foreground: FILL,
            background: HALF_RED,
            unit_emu: 9_525,
        })
    };
    let grid = dots([0xFF, 0x88, 0x88, 0x88, 0xFF, 0x88, 0x88, 0x88]);
    let lines = dots([0xCC, 0x66, 0x33, 0x99, 0xCC, 0x66, 0x33, 0x99]);
    let [first, second, third] = model.order() else {
        panic!()
    };
    assert_eq!(model.effective_box(*first)?.style.fill, grid);
    assert_eq!(model.effective_box(*second)?.style.fill, lines);
    assert_eq!(model.effective_box(*third)?.style.fill, None);
    assert_eq!(model.slide_background(model.slides()[0])?, grid);
    let unread: Vec<_> = model.diagnostics().map(|d| d.location.object()).collect();
    assert_eq!(unread, [Some(*third)]);
    let saved = Parts::read(&package.encode(&start)?)?;
    assert_eq!(saved.text(SLIDE)?, parts.text(SLIDE)?);
    Ok(())
}

#[test]
fn a_text_box_keeps_the_outline_that_its_file_defines() -> Result<()> {
    let point = |x: &str, y: &str| format!(r#"<a:pt x="{x}" y="{y}"/>"#);
    let custom = |operator: &str| {
        format!(
            r#"<a:custGeom><a:avLst><a:gd name="adj" fmla="val 25000"/></a:avLst><a:gdLst><a:gd name="x1" fmla="{operator} w adj 100000"/></a:gdLst><a:ahLst/><a:cxnLst><a:cxn ang="0"><a:pos x="x1" y="t"/></a:cxn></a:cxnLst><a:rect l="x1" t="t" r="r" b="b"/><a:pathLst><a:path><a:moveTo>{}</a:moveTo><a:lnTo>{}</a:lnTo><a:arcTo wR="wd2" hR="hd2" stAng="0" swAng="cd4"/><a:close/></a:path><a:path w="2" h="2" fill="none" stroke="0"><a:moveTo>{}</a:moveTo><a:lnTo>{}</a:lnTo></a:path></a:pathLst></a:custGeom>"#,
            point("x1", "t"),
            point("r", "vc"),
            point("0", "0"),
            point("2", "1"),
        )
    };
    let plain = r#"<a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#;
    let shapes = shape(2, "", STYLE, "").replace(plain, &custom("*/"))
        + &shape(3, "", STYLE, "").replace(plain, &custom("log"));
    let parts = deck(&shapes)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let model = start.model();
    let [first, second] = model.order() else {
        panic!()
    };
    let form = model.effective_box(*first)?.style.form.unwrap();
    let layout = form.layout([1_270_000, 635_000]).unwrap();
    assert_eq!(layout.text, [317_500, 0, 1_270_000, 635_000]);
    assert_eq!(layout.sites, [[317_500, 0]]);
    let [body, line] = layout.parts.as_slice() else {
        panic!()
    };
    assert!(body.stroked && !line.stroked && line.shade == eoc_model::FormShade::None);
    use eoc_model::Segment::{Close, Cubic, Line, Move};
    let [Move(a), Line(b), Cubic(.., c), Close] = body.path.segments[..] else {
        panic!("{:?}", body.path)
    };
    assert_eq!(
        [a, b, c],
        [[317_500, 0], [1_270_000, 317_500], [635_000, 635_000]]
    );
    assert_eq!(
        line.path.segments,
        [Move([0, 0]), Line([1_270_000, 317_500])]
    );
    // An outline with a formula that is not known is reported, and the box keeps its frame.
    assert_eq!(model.effective_box(*second)?.style.form, None);
    let unread: Vec<_> = model
        .diagnostics()
        .map(|d| (d.kind, d.location.object()))
        .collect();
    assert_eq!(unread, [(DiagnosticKind::UnsupportedObject, Some(*second))]);
    let saved = Parts::read(&package.encode(&start)?)?;
    assert_eq!(saved.text(SLIDE)?, parts.text(SLIDE)?);
    Ok(())
}

#[test]
fn an_outline_can_be_given_taken_and_is_named_when_its_preset_is_not_drawn() -> Result<()> {
    let plain = r#"<a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#;
    let own = r#"<a:custGeom><a:avLst><a:gd name="adj" fmla="val 25000"/></a:avLst><a:gdLst><a:gd name="x1" fmla="*/ w adj 100000"/></a:gdLst><a:ahLst/><a:cxnLst/><a:rect l="x1" t="t" r="r" b="b"/><a:pathLst><a:path w="0" h="9" fill="darkenLess" stroke="0"><a:moveTo><a:pt x="x1" y="0"/></a:moveTo><a:cubicBezTo><a:pt x="1" y="2"/><a:pt x="3" y="4"/><a:pt x="5" y="6"/></a:cubicBezTo><a:quadBezTo><a:pt x="7" y="8"/><a:pt x="r" y="9"/></a:quadBezTo><a:arcTo wR="wd2" hR="4" stAng="cd4" swAng="-5400000"/><a:close/></a:path></a:pathLst></a:custGeom>"#;
    let preset = |name: &str, adjust: &str| {
        plain
            .replace("\"rect\"", &format!("\"{name}\""))
            .replace("<a:avLst/>", &format!("<a:avLst>{adjust}</a:avLst>"))
    };
    let moon = preset("moon", r#"<a:gd name="adj" fmla="val 9"/>"#);
    let round = preset("roundRect", r#"<a:gd name="adj" fmla="val 9"/>"#);
    let parts = deck(
        &(shape(2, "", STYLE, "").replace(plain, own)
            + &shape(3, "", STYLE, "")
            + &shape(4, "", STYLE, "").replace(plain, &moon)
            + &shape(5, "", STYLE, "").replace(plain, &preset("unknownShape", ""))
            + &shape(6, "", STYLE, "").replace(plain, &round)),
    )?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let model = start.model();
    let [first, second, third, arrow, round_box] = model.order()[..] else {
        panic!()
    };
    let issues: Vec<_> = model
        .diagnostics()
        .map(|d| (d.impact, d.location.object()))
        .collect();
    let named = |id| (eoc_model::Impact::PaintIncomplete, Some(id));
    assert_eq!(issues, [named(third), named(arrow)]);
    assert!(model.effective_box(third)?.style.form.is_some());
    assert!(model.effective_box(arrow)?.style.form.is_none());
    assert!(model.effective_box(round_box)?.style.form.is_some());
    let form = model.effective_box(first)?.style.form;
    assert!(form.is_some());
    let next = doc.edit(start.version(), |tx| {
        for (id, form) in [(first, None), (second, form.clone())] {
            let mut style = model.drawing_style(id)?.cloned().unwrap_or_default();
            style.form = form;
            tx.set_drawing_style(id, style)?;
        }
        Ok(())
    })?;
    let saved = package.encode(&next)?;
    assert!(Parts::read(&saved)?.text(SLIDE)?.contains(&round));
    let again = Package::open(&saved)?.1.snapshot()?;
    let model = again.model();
    assert_eq!(model.effective_box(model.order()[0])?.style.form, None);
    assert_eq!(model.effective_box(model.order()[1])?.style.form, form);
    Ok(())
}

#[test]
fn gradients_from_the_inside_keep_their_form_focus_and_area() -> Result<()> {
    use eoc_model::CenterForm::{self, *};
    let ends = [(0, ACCENT), (100_000, RED)];
    let path = |kind: &str, focus: &str, rest: &str| {
        let path = format!(r#"<a:path path="{kind}"><a:fillToRect {focus}/></a:path>{rest}"#);
        gradient(&ends, &path)
    };
    let middle = r#"l="50000" t="50000" r="50000" b="50000""#;
    let corner = r#"r="100000" b="100000""#;
    let double = r#"<a:tileRect l="-100000" t="-100000"/>"#;
    let oval = |text: String| text.replace(r#"prst="rect""#, r#"prst="ellipse""#);
    let tall = |text: String| text.replace(r#"prst="rect""#, r#"prst="triangle""#);
    let wide = r#"l="20000" t="30000" r="50000" b="40000""#;
    let shapes = [
        shape(2, &path("circle", middle, "<a:tileRect/>"), "", ""),
        shape(3, &path("rect", corner, double), "", ""),
        shape(4, &path("shape", middle, ""), "", ""),
        oval(shape(5, &path("shape", middle, ""), "", "")),
        // Not measured: an outline of its own, and circles around a wide first color.
        tall(shape(6, &path("shape", middle, ""), "", "")),
        shape(7, &path("circle", wide, ""), "", ""),
    ];
    let parts = deck(&shapes.concat())?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let model = start.model();
    let stops = [(0, FILL), (100_000, HALF_RED)];
    let center = |form: CenterForm, focus: [u32; 4], area: [i32; 4]| {
        let stops = stops
            .map(|(offset, rgba)| ColorStop { offset, rgba })
            .into();
        Some(Fill::Center {
            form,
            focus,
            area,
            stops,
        })
    };
    let wanted = [
        center(Circle, [50_000; 4], [0; 4]),
        center(
            Rectangle,
            [0, 0, 100_000, 100_000],
            [-100_000, -100_000, 0, 0],
        ),
        center(Rectangle, [50_000; 4], [0; 4]),
        center(Ellipse, [50_000; 4], [0; 4]),
        None,
        None,
    ];
    for (&id, wanted) in model.order().iter().zip(&wanted) {
        assert_eq!(&model.effective_box(id)?.style.fill, wanted);
    }
    let unread: Vec<_> = model.diagnostics().map(|d| d.location.object()).collect();
    assert_eq!(unread, [Some(model.order()[4]), Some(model.order()[5])]);
    let saved = Parts::read(&package.encode(&start)?)?;
    assert_eq!(saved.text(SLIDE)?, parts.text(SLIDE)?);
    // The first shape takes over the fill of the second.
    let (first, second) = (model.order()[0], model.order()[1]);
    let mut style = model.drawing_style(first)?.cloned().unwrap();
    style.fill = wanted[1].clone();
    let next = doc.edit(start.version(), |tx| tx.set_drawing_style(first, style))?;
    let again = Package::open(&package.encode(&next)?)?.1.snapshot()?;
    let model = again.model();
    assert_eq!(model.effective_box(model.order()[0])?.style.fill, wanted[1]);
    assert_eq!(next.model().effective_box(second)?.style.fill, wanted[1]);
    Ok(())
}

#[test]
fn shadows_come_from_the_shape_then_from_the_theme_and_survive_saving() -> Result<()> {
    let cast = r#"<a:outerShdw blurRad="50800" dist="38100" dir="5400000" sx="102000" sy="-50000" kx="-1200000" algn="tl" rotWithShape="0"><a:srgbClr val="FF0000"><a:alpha val="40000"/></a:srgbClr></a:outerShdw>"#;
    let own = format!("<a:effectLst>{cast}</a:effectLst>");
    let strong = STYLE.replace(r#"effectRef idx="0""#, r#"effectRef idx="3""#);
    let blur = r#"<a:effectLst><a:blur rad="63500"/></a:effectLst>"#;
    let mut parts = deck(
        &[
            shape(20, &own, &strong, ""),
            shape(21, "", &strong, ""),
            shape(22, "<a:effectLst/>", &strong, ""),
            shape(23, blur, &strong, ""),
        ]
        .concat(),
    )?;
    let theme = parts.text(THEME)?;
    let (start, end) = (
        theme.find("<a:effectStyleLst>").unwrap(),
        theme.find("</a:effectStyleLst>").unwrap(),
    );
    let none = "<a:effectStyle><a:effectLst/></a:effectStyle>";
    let third = r#"<a:effectStyle><a:effectLst><a:outerShdw blurRad="57150" dist="19050" dir="5400000" algn="ctr" rotWithShape="0"><a:schemeClr val="phClr"><a:alpha val="60000"/></a:schemeClr></a:outerShdw></a:effectLst></a:effectStyle>"#;
    let listed = format!("<a:effectStyleLst>{none}{none}{third}");
    let theme = format!("{}{listed}{}", &theme[..start], &theme[end..]);
    parts.set(THEME, theme)?;

    let stated = Shadow {
        offset_emu: [0, 38_100],
        blur_emu: 50_800,
        rgba: [255, 0, 0, 102],
        scale: [102_000, -50_000],
        skew: [-1_200_000, 0],
        anchor: [0, 0],
        turns: false,
    };
    let themed = Shadow {
        offset_emu: [0, 19_050],
        blur_emu: 57_150,
        rgba: [FILL[0], FILL[1], FILL[2], 153],
        anchor: [1, 1],
        turns: false,
        ..Shadow::default()
    };
    let (package, document) = Package::open(&parts.encode()?)?;
    let state = document.snapshot()?;
    let shadows = |state: &eoc_model::Snapshot| -> Result<Vec<Option<Shadow>>> {
        let model = state.model();
        let styles = model.order().iter().map(|&id| {
            let style = model.drawing_style(id)?;
            Ok(style.and_then(|style| style.shadow))
        });
        styles.collect()
    };
    assert_eq!(shadows(&state)?, [Some(stated), Some(themed), None, None]);
    // Only the blur is not drawn.
    let unread = |state: &eoc_model::Snapshot| state.model().diagnostics().count();
    assert_eq!(unread(&state), 1);

    let ids = state.model().order().to_vec();
    let moved = Shadow {
        offset_emu: [25_400, -25_400],
        ..stated
    };
    let edited = document.edit(state.version(), |tx| {
        for (id, shadow) in [
            (ids[0], Some(moved)),
            (ids[1], None),
            (ids[2], Some(themed)),
        ] {
            let mut style = tx.model().drawing_style(id)?.cloned().unwrap_or_default();
            style.shadow = shadow;
            tx.set_drawing_style(id, style)?;
        }
        Ok(())
    })?;
    let (_, again) = Package::open(&package.encode(&edited)?)?;
    let again = again.snapshot()?;
    assert_eq!(shadows(&again)?, [Some(moved), None, Some(themed), None]);
    Ok(())
}

#[test]
fn glow_soft_edge_inner_shadow_and_reflection_are_read_and_survive_changes() -> Result<()> {
    let list = r#"<a:effectLst><a:glow rad="127000"><a:srgbClr val="0000FF"><a:alpha val="40000"/></a:srgbClr></a:glow><a:innerShdw blurRad="63500" dist="50800" dir="5400000"><a:srgbClr val="000000"/></a:innerShdw><a:reflection blurRad="6350" stA="50000" endA="300" endPos="55500" dist="12700" dir="5400000" sy="-100000" algn="bl" rotWithShape="0"/><a:softEdge rad="31750"/></a:effectLst>"#;
    let tilted =
        r#"<a:effectLst><a:reflection stA="50000" kx="600000" rotWithShape="0"/></a:effectLst>"#;
    let parts = deck(&[shape(20, list, "", ""), shape(21, tilted, "", "")].concat())?;
    let all = Effects {
        soft_edge_emu: 31_750,
        glow: Some(Glow {
            radius_emu: 127_000,
            rgba: [0, 0, 255, 102],
        }),
        inner_shadow: Some(InnerShadow {
            offset_emu: [0, 50_800],
            blur_emu: 63_500,
            rgba: [0, 0, 0, 255],
        }),
        reflection: Some(Reflection {
            distance_emu: 12_700,
            blur_emu: 6_350,
            places: [0, 55_500],
            strengths: [50_000, 300],
        }),
    };
    let (package, document) = Package::open(&parts.encode()?)?;
    let state = document.snapshot()?;
    let ids = state.model().order().to_vec();
    let effects = |state: &eoc_model::Snapshot, id| -> Result<Effects> {
        let style = state.model().drawing_style(id)?;
        Ok(style.map_or(Effects::default(), |style| style.effects))
    };
    assert_eq!(effects(&state, ids[0])?, all);
    // A slanted reflection is named instead of drawn upright.
    assert_eq!(effects(&state, ids[1])?, Effects::default());
    assert_eq!(state.model().diagnostics().count(), 1);

    let less = Effects {
        glow: None,
        soft_edge_emu: 12_700,
        ..all
    };
    let shadow = Shadow {
        offset_emu: [12_700, 0],
        rgba: [1, 2, 3, 255],
        ..Shadow::default()
    };
    let edited = document.edit(state.version(), |tx| {
        let mut style = tx
            .model()
            .drawing_style(ids[0])?
            .cloned()
            .unwrap_or_default();
        (style.effects, style.shadow) = (less, Some(shadow));
        tx.set_drawing_style(ids[0], style)
    })?;
    let (package, document) = Package::open(&package.encode(&edited)?)?;
    let state = document.snapshot()?;
    let ids = state.model().order().to_vec();
    assert_eq!(effects(&state, ids[0])?, less);
    let style = state.model().drawing_style(ids[0])?;
    assert_eq!(style.and_then(|style| style.shadow), Some(shadow));
    assert_eq!(state.model().diagnostics().count(), 1);

    let edited = document.edit(state.version(), |tx| {
        tx.set_drawing_style(ids[0], DrawingStyle::default())
    })?;
    let (_, document) = Package::open(&package.encode(&edited)?)?;
    let state = document.snapshot()?;
    assert_eq!(
        effects(&state, state.model().order()[0])?,
        Effects::default()
    );
    Ok(())
}

#[test]
fn corners_of_a_line_come_from_the_line_its_style_or_are_round_and_are_saved() -> Result<()> {
    use eoc_model::LineJoin::{Bevel, Miter, Round};
    let red = r#"<a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#;
    let line = |join: &str| format!(r#"<a:ln w="25400">{red}{join}</a:ln>"#);
    let bare = STYLE.replace(r#"lnRef idx="2""#, r#"lnRef idx="0""#);
    // As PowerPoint draws them. The lines of this theme are mitred.
    let cases = [
        ("rect", line(""), "", Round),
        ("rect", line(""), STYLE, Miter(800_000)),
        ("rect", line(""), &bare, Round),
        ("rect", r#"<a:ln w="25400"/>"#.into(), STYLE, Miter(800_000)),
        ("rect", line("<a:round/>"), STYLE, Round),
        ("triangle", line("<a:bevel/>"), STYLE, Bevel),
        (
            "triangle",
            line(r#"<a:miter lim="200000"/>"#),
            "",
            Miter(200_000),
        ),
        // A star has points even where its line wants round corners.
        ("star5", line("<a:round/>"), "", Miter(800_000)),
        ("star5", line("<a:bevel/>"), "", Bevel),
    ];
    let shapes: String = (2..)
        .zip(&cases)
        .map(|(id, (preset, line, style, _))| {
            shape(id, line, style, "").replace(r#"prst="rect""#, &format!(r#"prst="{preset}""#))
        })
        .collect();
    let mut parts = deck(&shapes)?;
    let theme = parts.text(THEME)?;
    let theme = mitred(theme);
    parts.set(THEME, theme)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    let joins = |model: &Model| -> Result<Vec<_>> {
        let styles = model.order().iter().map(|&id| model.drawing_style(id));
        let found = styles.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(found
            .into_iter()
            .flatten()
            .map(|style| style.join)
            .collect())
    };
    let expected: Vec<_> = cases.iter().map(|case| case.3).collect();
    assert_eq!(joins(state.model())?, expected);
    // Every line gets the corners of another one. Stars cannot be round.
    let ids = state.model().order().to_vec();
    let mut turned = expected.clone();
    turned[..7].rotate_left(1);
    turned[7..].copy_from_slice(&[Bevel, Miter(300_000)]);
    let changed = doc.edit(state.version(), |tx| {
        for (&id, join) in ids.iter().zip(&turned) {
            let mut style = tx.model().drawing_style(id)?.cloned().unwrap_or_default();
            style.join = *join;
            if id == ids[3] {
                let rgba = [0, 0, 255, 255];
                style.stroke = style.stroke.map(|stroke| Stroke { rgba, ..stroke });
            }
            tx.set_drawing_style(id, style)?;
        }
        Ok(())
    })?;
    let again = Package::open(&package.encode(&changed)?)?.1.snapshot()?;
    assert_eq!(joins(again.model())?, turned);
    let stroke = |model: &Model, at: usize| -> Result<Option<Stroke>> {
        let style = model.drawing_style(model.order()[at])?;
        Ok(style.and_then(|style| style.stroke))
    };
    assert_eq!(stroke(again.model(), 3)?, stroke(changed.model(), 3)?);
    Ok(())
}

/// Gives every line of the theme a mitre, as the themes of PowerPoint have.
fn mitred(theme: &str) -> String {
    let lines = theme.split("</a:ln>").collect::<Vec<_>>();
    let miter = r#"<a:miter lim="800000"/></a:ln>"#;
    lines.join(miter)
}

#[test]
fn corners_reach_opendocument_and_only_a_limit_that_shows_is_listed() -> Result<()> {
    use eoc_model::{Drawing, FormatProperty::MiterLimit, LineJoin, Segment, VectorPath};
    let odp = crate::FileFormat::Odp(crate::OdfVersion::V1_4);
    let (package, doc) = Package::create(crate::FileFormat::Pptx(Conformance::Transitional))?;
    let start = doc.snapshot()?;
    let page = start.model().slides()[0];
    let spike = Shape::Path(VectorPath {
        segments: vec![
            Segment::Move([0, 1_905_000]),
            Segment::Line([317_500, 0]),
            Segment::Line([635_000, 1_905_000]),
            Segment::Close,
        ],
        even_odd: false,
    });
    let mut ids = Vec::new();
    let state = doc.edit(start.version(), |tx| {
        for (shape, join) in [
            (Shape::Rectangle, LineJoin::Miter(800_000)),
            (Shape::Rectangle, LineJoin::Round),
            (Shape::Rectangle, LineJoin::Miter(100_000)),
            (spike, LineJoin::Miter(800_000)),
        ] {
            let drawing = Drawing {
                left_emu: 635_000,
                top_emu: 635_000,
                width_emu: 635_000,
                height_emu: 1_905_000,
                shape,
            };
            let id = tx.insert_on_slide(page, drawing)?;
            let style = DrawingStyle {
                stroke: Some(Stroke {
                    width_emu: 127_000,
                    rgba: [255, 0, 0, 255],
                }),
                join,
                ..Default::default()
            };
            tx.set_drawing_style(id, style)?;
            ids.push(id);
        }
        Ok(())
    })?;
    // A path with a long point is named. The writer of ODP knows free shapes only as lines.
    let plan = package.plan_conversion(&state, odp)?;
    let lost: Vec<_> = plan
        .differences()
        .iter()
        .filter_map(|difference| match difference.subject {
            crate::ConversionSubject::TextProperty {
                object,
                property: MiterLimit,
            } => object,
            _ => None,
        })
        .collect();
    assert_eq!(lost, [ids[3]]);
    let state = doc.edit(state.version(), |tx| tx.remove(ids[3]).map(drop))?;
    let plan = package.plan_conversion(&state, odp)?;
    let saved = Package::open(&plan.encode_confirmed()?)?.1.snapshot()?;
    let joins: Vec<_> = saved
        .model()
        .order()
        .iter()
        .map(|&id| Ok(saved.model().drawing_style(id)?.map(|style| style.join)))
        .collect::<Result<_>>()?;
    let usual = LineJoin::default();
    let expected = [usual, LineJoin::Round, LineJoin::Bevel].map(Some);
    assert_eq!(joins, expected);
    Ok(())
}

#[test]
fn roles_of_pages_for_notes_stay_off_slides() -> Result<()> {
    use eoc_model::{FormatProperty::PaperRole, Placeholder, PlaceholderKind};
    let pptx = crate::FileFormat::Pptx(Conformance::Transitional);
    let with = |format, kind| -> Result<(Package, eoc_model::Snapshot, ObjectId)> {
        let (package, doc) = Package::create(format)?;
        let start = doc.snapshot()?;
        let page = start.model().slides()[0];
        let mut found = None;
        let state = doc.edit(start.version(), |tx| {
            let drawing = eoc_model::Drawing {
                left_emu: 635,
                top_emu: 635,
                width_emu: 1_270_000,
                height_emu: 635_000,
                shape: Shape::TextBox("EOC".into()),
            };
            let id = tx.insert_on_slide(page, drawing)?;
            let design = BoxDesign {
                placeholder: Some(Placeholder { kind, index: None }),
                ..Default::default()
            };
            found = Some(id);
            tx.set_box_design(id, design)
        })?;
        Ok((package, state, found.ok_or(Error::InvalidPackage)?))
    };
    // PowerPoint does not open a presentation with one of these two on a slide.
    for kind in [PlaceholderKind::Header, PlaceholderKind::SlideImage] {
        let (package, state, _) = with(pptx, kind)?;
        assert!(matches!(
            package.encode(&state),
            Err(Error::Unrepresentable)
        ));

        let odp = crate::FileFormat::Odp(crate::OdfVersion::V1_4);
        let (package, state, id) = with(odp, kind)?;
        let plan = package.plan_conversion(&state, pptx)?;
        let listed = plan.differences().iter().any(|difference| {
            difference.subject
                == crate::ConversionSubject::TextProperty {
                    object: Some(id),
                    property: PaperRole,
                }
        });
        assert!(listed, "{kind:?}");
        let bytes = plan.encode_confirmed()?;
        assert!(!Parts::read(&bytes)?.text(SLIDE)?.contains("<p:ph"));
        let saved = Package::open(&bytes)?.1.snapshot()?;
        let copy = saved.model().order()[0];
        assert_eq!(saved.model().effective_box(copy)?.text(), "EOC");
    }
    let (package, state, _) = with(pptx, PlaceholderKind::Footer)?;
    assert!(package.encode(&state).is_ok());
    Ok(())
}
