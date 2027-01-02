//! Effects and picture fills given to new shapes, saved and read again.
//! EOC_KEEP names a folder that gets the saved files, so that PowerPoint can open the same ones.
use eoc::model::{
    Drawing, DrawingStyle, EMU_PER_PT, Effects, Fill, Glow, InnerShadow, PictureCover, PictureData,
    PictureFill, PictureTiles, Reflection, Shadow, Shape, Stroke,
};
use eoc::{
    Conformance::{Strict, Transitional},
    FileError,
    FileFormat::Pptx,
    SaveTarget, Session,
};

/// Eight by eight pixels: red grows across, green down.
fn picture() -> PictureData {
    let mut bytes =
        b"BM\xf6\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x08\0\0\0\x08\0\0\0\x01\0\x18\0".to_vec();
    bytes.extend([0; 24]);
    for y in (0..8u8).rev() {
        for x in 0..8u8 {
            bytes.extend([0, y * 36, x * 36]);
        }
    }
    eoc::render::picture_data(bytes.into()).unwrap()
}

fn styles() -> Vec<DrawingStyle> {
    let pt = |points: u64| points * EMU_PER_PT as u64;
    let glow = Some(Glow {
        radius_emu: pt(8),
        rgba: [0, 0, 255, 128],
    });
    let inner_shadow = Some(InnerShadow {
        offset_emu: [EMU_PER_PT * 4, EMU_PER_PT * 3],
        blur_emu: pt(5),
        rgba: [0, 0, 0, 255],
    });
    let reflection = Some(Reflection {
        distance_emu: pt(2),
        blur_emu: pt(1),
        places: [0, 60_000],
        strengths: [50_000, 1_000],
    });
    let none = Effects::default();
    let sets = [
        Effects { glow, ..none },
        Effects {
            soft_edge_emu: pt(6),
            ..none
        },
        Effects {
            inner_shadow,
            ..none
        },
        Effects { reflection, ..none },
        Effects {
            soft_edge_emu: pt(3),
            glow,
            inner_shadow,
            reflection,
        },
    ];
    let mut styles: Vec<_> = sets
        .into_iter()
        .map(|effects| DrawingStyle {
            fill: Some(Fill::Solid([0, 176, 80, 255])),
            effects,
            ..DrawingStyle::default()
        })
        .collect();
    styles[4].shadow = Some(Shadow {
        offset_emu: [EMU_PER_PT * 6, EMU_PER_PT * 6],
        rgba: [0, 0, 0, 102],
        ..Shadow::default()
    });
    styles[4].stroke = Some(Stroke {
        width_emu: pt(2),
        rgba: [255, 0, 0, 255],
    });
    let stretched = PictureFill {
        data: picture(),
        crop: [0; 4],
        alpha: 255,
        upright: false,
        cover: PictureCover::Stretched([0; 4]),
    };
    let tiled = PictureCover::Tiled(PictureTiles {
        size_emu: [pt(6) * 2, pt(6)],
        offset_emu: [EMU_PER_PT * 5, -EMU_PER_PT],
        anchor: [1, 1],
        mirrored: [true, true],
    });
    let fills = [
        stretched.clone(),
        PictureFill {
            crop: [25_000, 0, 0, -10_000],
            alpha: 102,
            upright: true,
            cover: PictureCover::Stretched([10_000, -20_000, 0, 5_000]),
            ..stretched.clone()
        },
        PictureFill {
            cover: tiled,
            ..stretched
        },
    ];
    styles.extend(fills.map(|fill| DrawingStyle {
        fill: Some(Fill::Picture(fill.into())),
        angle: 20 * 60_000,
        ..DrawingStyle::default()
    }));
    styles
}

#[test]
fn effects_and_picture_fills_of_new_shapes_survive_saving() -> Result<(), FileError> {
    let styles = styles();
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.create(Pptx(class))?;
        let document = session.document(id)?;
        let first = document.snapshot()?;
        let state = document.edit(first.version(), |tx| {
            let page = tx.model().slides()[0];
            for (index, style) in styles.iter().enumerate() {
                let (column, row) = (index as i64 % 3, index as i64 / 3);
                let drawing = Drawing {
                    left_emu: EMU_PER_PT * (40 + 220 * column),
                    top_emu: EMU_PER_PT * (30 + 170 * row),
                    width_emu: EMU_PER_PT as u64 * 160,
                    height_emu: EMU_PER_PT as u64 * 90,
                    shape: if index % 2 == 0 {
                        Shape::Rectangle
                    } else {
                        Shape::Ellipse
                    },
                };
                let id = tx.insert_on_slide(page, drawing)?;
                tx.set_drawing_style(id, style.clone())?;
            }
            Ok(())
        })?;
        let bytes = session.encode(&state, SaveTarget::NewFile)?;
        if let Ok(folder) = std::env::var("EOC_KEEP") {
            let path = std::path::Path::new(&folder).join(format!("effects-{class:?}.pptx"));
            std::fs::write(path, &bytes).unwrap();
        }
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let state = session.document(id)?.snapshot()?;
        let model = state.model();
        assert_eq!(model.diagnostics().count(), 0);
        assert_eq!(model.order().len(), styles.len());
        for (&id, wanted) in model.order().iter().zip(&styles) {
            assert_eq!(model.drawing_style(id)?, Some(wanted));
        }
    }
    Ok(())
}
