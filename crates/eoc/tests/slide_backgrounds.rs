//! Gradients, patterns and pictures given to slides, layouts and masters, saved and changed again.
//! EOC_KEEP names a folder that gets every saved file, so that PowerPoint can open the same ones.
use std::io::{Cursor, Read, Write};

use eoc::model::{
    CenterForm, ColorStop, Fill, PictureCover, PictureFill, PictureTiles, SlidePaint, Snapshot,
};
use eoc::{
    Conformance::{self, Strict, Transitional},
    FileError,
    FileFormat::Pptx,
    SaveTarget, Session,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Level {
    Slide,
    Layout,
    Master,
}

impl Level {
    fn part(self) -> &'static str {
        match self {
            Self::Slide => "ppt/slides/slide1.xml",
            Self::Layout => "ppt/slideLayouts/slideLayout1.xml",
            Self::Master => "ppt/slideMasters/slideMaster1.xml",
        }
    }
}

/// The ways in which Office states a background, or none.
const STARTS: [(&str, &str); 3] = [
    ("none", ""),
    (
        "stated",
        r#"<p:bg xmlns:a="{a}"><p:bgPr><a:gradFill rotWithShape="1"><a:gsLst><a:gs pos="0"><a:schemeClr val="accent1"/></a:gs><a:gs pos="100000"><a:schemeClr val="accent2"><a:lumMod val="75000"/></a:schemeClr></a:gs></a:gsLst><a:lin ang="5400000" scaled="0"/></a:gradFill><a:effectLst/></p:bgPr></p:bg>"#,
    ),
    (
        "reference",
        r#"<p:bg xmlns:a="{a}"><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg>"#,
    ),
];

fn start(class: Conformance, level: Level, background: &str) -> Result<Vec<u8>, FileError> {
    let mut session = Session::default();
    let id = session.create(Pptx(class))?;
    let blank = session.document(id)?.snapshot()?;
    let bytes = session.encode(&blank, SaveTarget::NewFile)?;
    let a = match class {
        Strict => "http://purl.oclc.org/ooxml/drawingml/main",
        Transitional => "http://schemas.openxmlformats.org/drawingml/2006/main",
    };
    let background = background.replace("{a}", a);
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut data = String::new();
        file.read_to_string(&mut data).unwrap();
        if name == level.part() {
            assert!(data.contains("<p:spTree>"));
            data = data.replacen("<p:spTree>", &format!("{background}<p:spTree>"), 1);
        }
        out.start_file(name, SimpleFileOptions::default()).unwrap();
        out.write_all(data.as_bytes()).unwrap();
    }
    Ok(out.finish().unwrap().into_inner())
}

fn changed(bytes: &[u8], level: Level, fill: &Fill) -> Result<Vec<u8>, FileError> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    let document = session.document(id)?;
    let now = document.snapshot()?;
    let model = now.model();
    let page = model.slides()[0];
    let paint = Some(SlidePaint::Fill(fill.clone()));
    let next = document.edit(now.version(), |tx| {
        let mut own = model.page_design(page)?.clone();
        let mut deck = model.slide_design().clone();
        let layout = deck.layouts.get_mut(own.layout.as_ref().unwrap()).unwrap();
        match level {
            Level::Slide => {
                own.layer.background = paint;
                return tx.set_page_design(page, own);
            }
            Level::Layout => layout.layer.background = paint,
            Level::Master => {
                let master = layout.master.clone();
                deck.masters.get_mut(&master).unwrap().layer.background = paint;
            }
        }
        tx.set_slide_design(deck)
    })?;
    session.encode(&next, SaveTarget::NewFile)
}

fn opened(bytes: &[u8]) -> Result<Snapshot, FileError> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    Ok(session.document(id)?.snapshot()?)
}

/// Two pixels, red and blue.
fn picture(cover: PictureCover) -> Fill {
    let mut bytes =
        b"BM\x3e\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x02\0\0\0\x01\0\0\0\x01\0\x18\0".to_vec();
    bytes.extend([0; 24]);
    bytes.extend([0, 0, 255, 255, 0, 0, 0, 0]);
    let fill = PictureFill {
        data: eoc::render::picture_data(bytes.into()).unwrap(),
        crop: [0; 4],
        alpha: 255,
        upright: false,
        cover,
    };
    Fill::Picture(fill.into())
}

#[test]
fn mixed_backgrounds_of_slides_layouts_and_masters_are_saved_and_changed_in_both_classes()
-> Result<(), FileError> {
    let stop = |offset, [r, g, b]: [u8; 3]| ColorStop {
        offset,
        rgba: [r, g, b, 255],
    };
    let steps = [
        Fill::Linear {
            angle: 2_700_000,
            stops: vec![stop(0, [20, 90, 200]), stop(100_000, [250, 220, 40])],
        },
        picture(PictureCover::Stretched([0; 4])),
        // The preset smGrid.
        Fill::Pattern {
            rows: [0xFF, 0x88, 0x88, 0x88, 0xFF, 0x88, 0x88, 0x88],
            foreground: [200, 30, 30, 255],
            background: [235, 245, 255, 255],
            unit_emu: 9_525,
        },
        Fill::Linear {
            angle: 0,
            stops: vec![
                stop(0, [0, 120, 80]),
                stop(30_000, [255, 255, 255]),
                stop(100_000, [120, 0, 120]),
            ],
        },
        Fill::Center {
            form: CenterForm::Circle,
            focus: [50_000; 4],
            area: [0; 4],
            stops: vec![stop(0, [255, 240, 180]), stop(100_000, [150, 30, 30])],
        },
        // As the interface of PowerPoint writes it for a corner.
        Fill::Center {
            form: CenterForm::Rectangle,
            focus: [100_000, 100_000, 0, 0],
            area: [0, 0, 0, 0],
            stops: vec![
                stop(0, [20, 60, 160]),
                stop(60_000, [240, 240, 240]),
                stop(100_000, [30, 140, 60]),
            ],
        },
        picture(PictureCover::Tiled(PictureTiles {
            size_emu: [19_050 * 20, 9_525 * 30],
            offset_emu: [0; 2],
            anchor: [1, 1],
            mirrored: [false; 2],
        })),
    ];
    let keep = std::env::var("EOC_KEEP").ok();
    for class in [Strict, Transitional] {
        for level in [Level::Slide, Level::Layout, Level::Master] {
            for (name, background) in STARTS {
                let mut bytes = start(class, level, background)?;
                for (number, fill) in steps.iter().enumerate() {
                    let case = format!("{class:?}-{level:?}-{name}-{number}");
                    bytes = changed(&bytes, level, fill)
                        .unwrap_or_else(|error| panic!("{case}: {error:?}"));
                    if let Some(folder) = &keep {
                        let path = std::path::Path::new(folder).join(format!("{case}.pptx"));
                        std::fs::write(path, &bytes).unwrap();
                    }
                    let saved = opened(&bytes)?;
                    let model = saved.model();
                    let shown = model.slide_background(model.slides()[0])?;
                    assert_eq!(shown.as_ref(), Some(fill), "{case}");
                    assert_eq!(model.diagnostics().count(), 0, "{case}");
                }
            }
        }
    }
    Ok(())
}
