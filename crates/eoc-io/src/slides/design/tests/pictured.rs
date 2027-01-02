use super::*;
use crate::opc::{blank, picture};
use crate::{FileFormat, OdfVersion};
use eoc_model::{
    Drawing, DrawingStyle, EMU_PER_PT, PictureCover, PictureData, PictureFill, PictureTiles,
};

/// Two pixels, red and blue, with 144 of them for each inch.
fn pixels() -> Result<PictureData> {
    let mut bytes =
        b"BM\x3e\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x02\0\0\0\x01\0\0\0\x01\0\x18\0".to_vec();
    bytes.extend([0; 8]);
    bytes.extend(5_669u32.to_le_bytes().repeat(2));
    bytes.extend([0; 8]);
    bytes.extend([0, 0, 255, 255, 0, 0, 0, 0]);
    Ok(eoc_render::stored_picture(bytes.into())?)
}

fn attach(parts: &mut Parts, path: &str) -> Result<String> {
    let current = parts.clone();
    picture::attach(&Opc::open(&current)?, parts, path, &pixels()?)
}

fn insert(parts: &mut Parts, path: &str, before: &str, text: &str) -> Result<()> {
    let old = parts.text(path)?;
    assert_eq!(old.matches(before).count(), 1);
    let new = old.replace(before, &format!("{text}{before}"));
    parts.set(path, new)
}

fn shape(id: u32, fill: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{id}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="635000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>{fill}</p:spPr></p:sp>"#
    )
}

fn stretched(data: PictureData) -> PictureFill {
    PictureFill {
        data,
        crop: [0; 4],
        alpha: 255,
        upright: false,
        cover: PictureCover::Stretched([0; 4]),
    }
}

fn fills(state: &eoc_model::Snapshot) -> Result<Vec<Option<Fill>>> {
    let model = state.model();
    let fills = model.order().iter().map(|&id| {
        let style = model.drawing_style(id)?;
        Ok(style.and_then(|style| style.fill.clone()))
    });
    fills.collect()
}

#[test]
fn picture_fills_are_read_with_crop_tiles_and_turn_and_survive_saving() -> Result<()> {
    for class in [Conformance::Transitional, Conformance::Strict] {
        let mut parts = blank(DocumentApp::Show, class)?;
        let link = attach(&mut parts, SLIDE)?;
        let share = |amount| measure(class, amount);
        let blip = |inner: &str| format!(r#"<a:blip r:embed="{link}">{inner}</a:blip>"#);
        let cut = format!(
            r#"<a:blipFill rotWithShape="0">{}<a:srcRect l="{}" b="-{}"/><a:stretch><a:fillRect t="{}"/></a:stretch></a:blipFill>"#,
            blip(&format!(r#"<a:alphaModFix amt="{}"/>"#, share(40_000))),
            share(25_000),
            share(10_000),
            share(5_000),
        );
        let tiled = format!(
            r#"<a:blipFill>{}<a:tile tx="12700" ty="-6350" sx="{}" flip="y" algn="br"/></a:blipFill>"#,
            blip(r#"<a:extLst><a:ext uri="{28A0092B-C50C-407E-A947-70E740481C1C}"/></a:extLst>"#),
            share(50_000)
        );
        let gray = format!(
            "<a:blipFill>{}<a:stretch/></a:blipFill>",
            blip("<a:grayscl/>")
        );
        let (a, r) = (class.drawing(), class.rel());
        let all = [shape(20, &cut), shape(21, &tiled), shape(22, &gray)].concat();
        let slide = parts.text(SLIDE)?;
        let names = format!(r#"<p:sld xmlns:a="{a}" xmlns:r="{r}" "#);
        let slide = slide.replacen("<p:sld ", &names, 1);
        parts.set(SLIDE, slide)?;
        insert(&mut parts, SLIDE, "</p:spTree>", &all)?;

        let data = pixels()?;
        let first = PictureFill {
            crop: [25_000, 0, 0, -10_000],
            alpha: 102,
            upright: true,
            cover: PictureCover::Stretched([0, 5_000, 0, 0]),
            ..stretched(data.clone())
        };
        let (package, document) = Package::open(&parts.encode()?)?;
        let state = document.snapshot()?;
        let found = fills(&state)?;
        assert_eq!(found[0], Some(Fill::Picture(first.clone().into())));
        let Some(Fill::Picture(second)) = &found[1] else {
            panic!("{found:?}");
        };
        let PictureCover::Tiled(tiles) = second.cover else {
            panic!("{second:?}");
        };
        // One pixel is half a point here, and the tile half as wide.
        for (size, wanted) in tiles.size_emu.into_iter().zip([EMU_PER_PT / 2; 2]) {
            assert!(size.abs_diff(wanted as u64) <= 1, "{tiles:?}");
        }
        assert_eq!(tiles.offset_emu, [12_700, -6_350]);
        assert_eq!((tiles.anchor, tiles.mirrored), ([2, 2], [false, true]));
        // A recolored picture is named and not shown in its own colors.
        assert_eq!(found[2], None);
        assert_eq!(state.model().diagnostics().count(), 1);

        let plain = Fill::Picture(stretched(data).into());
        let ids = state.model().order().to_vec();
        let edited = document.edit(state.version(), |tx| {
            for (id, fill) in [
                (ids[0], Some(Fill::Solid([1, 2, 3, 255]))),
                (ids[1], Some(plain.clone())),
            ] {
                let mut style = tx.model().drawing_style(id)?.cloned().unwrap_or_default();
                style.fill = fill;
                tx.set_drawing_style(id, style)?;
            }
            let drawing = Drawing {
                left_emu: 0,
                top_emu: 0,
                width_emu: 635_000,
                height_emu: 635_000,
                shape: eoc_model::Shape::Rectangle,
            };
            let id = tx.insert_on_slide(tx.model().slides()[0], drawing)?;
            let style = DrawingStyle {
                fill: found[1].clone(),
                ..DrawingStyle::default()
            };
            tx.set_drawing_style(id, style)
        })?;
        let (_, document) = Package::open(&package.encode(&edited)?)?;
        let again = fills(&document.snapshot()?)?;
        let wanted = [
            Some(Fill::Solid([1, 2, 3, 255])),
            Some(plain),
            None,
            found[1].clone(),
        ];
        assert_eq!(again, wanted);
    }
    Ok(())
}

#[test]
fn a_picture_behind_a_slide_comes_from_slide_layout_or_theme_and_can_be_set() -> Result<()> {
    let class = Conformance::Transitional;
    let (a, r) = (class.drawing(), class.rel());
    let wanted = Some(Fill::Picture(stretched(pixels()?).into()));
    for path in [SLIDE, LAYOUT, MASTER, THEME] {
        let mut parts = blank(DocumentApp::Show, class)?;
        let link = attach(&mut parts, path)?;
        let fill = format!(
            r#"<a:blipFill xmlns:a="{a}"><a:blip xmlns:r="{r}" r:embed="{link}"/><a:stretch><a:fillRect/></a:stretch></a:blipFill>"#
        );
        if path == THEME {
            let theme = parts.text(THEME)?;
            let (start, end) = (
                theme.find("<a:bgFillStyleLst>").unwrap(),
                theme.find("</a:bgFillStyleLst>").unwrap(),
            );
            let theme = format!(
                "{}<a:bgFillStyleLst>{}{}",
                &theme[..start],
                fill.repeat(3),
                &theme[end..]
            );
            parts.set(THEME, theme)?;
            let reference = format!(
                r#"<p:bg xmlns:a="{a}"><p:bgRef idx="1002"><a:schemeClr val="bg1"/></p:bgRef></p:bg>"#
            );
            insert(&mut parts, SLIDE, "<p:spTree>", &reference)?;
        } else {
            let own = format!("<p:bg><p:bgPr>{fill}<a:effectLst xmlns:a=\"{a}\"/></p:bgPr></p:bg>");
            insert(&mut parts, path, "<p:spTree>", &own)?;
        }
        let (package, document) = Package::open(&parts.encode()?)?;
        let state = document.snapshot()?;
        let page = state.model().slides()[0];
        assert_eq!(state.model().slide_background(page)?, wanted, "{path}");
        assert_eq!(state.model().diagnostics().count(), 0, "{path}");

        // OpenDocument gets the mean color, and that is named.
        let plan = package.plan_conversion(&state, FileFormat::Odp(OdfVersion::V1_4))?;
        assert!(!plan.differences().is_empty());
        let (_, copy) = Package::open(&plan.encode_confirmed()?)?;
        let copy = copy.snapshot()?;
        let mean = copy.model().slide_background(copy.model().slides()[0])?;
        assert_eq!(mean, Some(Fill::Solid([128, 0, 128, 255])), "{path}");
    }

    let (package, document) = Package::create(FileFormat::Pptx(class))?;
    let state = document.snapshot()?;
    let page = state.model().slides()[0];
    let tiled = Fill::Picture(
        PictureFill {
            cover: PictureCover::Tiled(PictureTiles {
                size_emu: [12_700, 6_350],
                offset_emu: [0; 2],
                anchor: [1, 1],
                mirrored: [true, false],
            }),
            ..stretched(pixels()?)
        }
        .into(),
    );
    let edited = document.edit(state.version(), |tx| {
        let mut design = tx.model().page_design(page)?.clone();
        design.layer.background = Some(SlidePaint::Fill(tiled.clone()));
        tx.set_page_design(page, design)?;
        let mut design = tx.model().slide_design().clone();
        for layout in design.layouts.values_mut() {
            layout.layer.background = wanted.clone().map(SlidePaint::Fill);
        }
        tx.set_slide_design(design)
    })?;
    let (_, document) = Package::open(&package.encode(&edited)?)?;
    let state = document.snapshot()?;
    let model = state.model();
    let Some(Fill::Picture(own)) = model.slide_background(model.slides()[0])? else {
        panic!("no picture");
    };
    let PictureCover::Tiled(tiles) = own.cover else {
        panic!("{own:?}");
    };
    assert_eq!((tiles.anchor, tiles.mirrored), ([1, 1], [true, false]));
    assert!(tiles.size_emu[0].abs_diff(12_700) <= 1 && tiles.size_emu[1].abs_diff(6_350) <= 1);
    let mut layouts = model.slide_design().layouts.values();
    assert!(layouts.all(|layout| layout.layer.background == wanted.clone().map(SlidePaint::Fill)));
    Ok(())
}

/// The drawings of the first slide without the groups themselves.
fn members(model: &Model) -> Result<Vec<ObjectId>> {
    let mut found = Vec::new();
    for layer in model.slide_layers(model.slides()[0])? {
        if let Object::Drawing(drawing) = model.object(layer.id)?
            && !matches!(drawing.shape, eoc_model::Shape::Group(_))
        {
            found.push(layer.id);
        }
    }
    Ok(found)
}

#[test]
fn members_of_a_group_show_their_part_of_its_fill() -> Result<()> {
    let class = Conformance::Transitional;
    let (a, r) = (class.drawing(), class.rel());
    let mut parts = blank(DocumentApp::Show, class)?;
    let link = attach(&mut parts, SLIDE)?;
    let group = |fill: &str, members: &str| {
        format!(
            r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="30" name="G"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="2540000" cy="1270000"/><a:chOff x="0" y="0"/><a:chExt cx="2540000" cy="1270000"/></a:xfrm>{fill}</p:grpSpPr>{members}</p:grpSp>"#
        )
    };
    let member = shape(31, "<a:grpFill/>");
    let picture =
        |cover: &str| format!(r#"<a:blipFill><a:blip r:embed="{link}"/>{cover}</a:blipFill>"#);
    let red = r#"<a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#;
    let all = [
        group(red, &group("<a:grpFill/>", &member)),
        group("", &member),
        group(&picture("<a:stretch><a:fillRect/></a:stretch>"), &member),
        group(&picture(r#"<a:tile algn="ctr"/>"#), &member),
    ]
    .concat();
    let slide = parts.text(SLIDE)?;
    let names = format!(r#"<p:sld xmlns:a="{a}" xmlns:r="{r}" "#);
    let slide = slide.replacen("<p:sld ", &names, 1);
    parts.set(SLIDE, slide)?;
    insert(&mut parts, SLIDE, "</p:spTree>", &all)?;

    let (package, document) = Package::open(&parts.encode()?)?;
    let state = document.snapshot()?;
    let model = state.model();
    let shapes = members(model)?;
    let fill = |id| -> Result<Option<Fill>> {
        let style = model.drawing_style(id)?;
        Ok(style.and_then(|style| style.fill.clone()))
    };
    assert_eq!(fill(shapes[0])?, Some(Fill::Solid([255, 0, 0, 255])));
    assert_eq!(fill(shapes[1])?, None);
    // The member covers the upper left quarter of its group.
    let quarter = PictureFill {
        cover: PictureCover::Stretched([0, 0, -100_000, -100_000]),
        ..stretched(pixels()?)
    };
    assert_eq!(fill(shapes[2])?, Some(Fill::Picture(quarter.into())));
    let Some(Fill::Picture(tiled)) = fill(shapes[3])? else {
        panic!("no picture");
    };
    let PictureCover::Tiled(tiles) = tiled.cover else {
        panic!("{tiled:?}");
    };
    let [wide, high] = tiles.size_emu.map(|side| side as i64);
    let middle = [(2_540_000 - wide) / 2, (1_270_000 - high) / 2];
    assert_eq!((tiles.anchor, tiles.offset_emu), ([0, 0], middle));
    assert_eq!(model.diagnostics().count(), 0);

    let own = Some(Fill::Solid([0, 0, 255, 255]));
    let edited = document.edit(state.version(), |tx| {
        let style = DrawingStyle {
            fill: own.clone(),
            ..DrawingStyle::default()
        };
        tx.set_drawing_style(shapes[0], style)
    })?;
    let (_, document) = Package::open(&package.encode(&edited)?)?;
    let state = document.snapshot()?;
    let style = (state.model()).drawing_style(members(state.model())?[0])?;
    assert_eq!(style.and_then(|style| style.fill.clone()), own);
    Ok(())
}
