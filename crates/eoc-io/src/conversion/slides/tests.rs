use std::num::NonZeroU32;

use eoc_model::{
    AnimationBuild, AnimationEffect, Cell, CellLayout, EMU_PER_PT, SlideRect, Snapshot, TableLayout,
};

use super::*;
use crate::{Conformance, Package};

const PPTX: FileFormat = FileFormat::Pptx(Conformance::Transitional);

fn names(differences: &[ConversionDifference]) -> Vec<&'static str> {
    differences
        .iter()
        .filter_map(|found| match found.subject {
            ConversionSubject::Layout { setting, .. } => Some(setting),
            _ => None,
        })
        .collect()
}

fn convert(
    package: &Package,
    state: &Snapshot,
    version: OdfVersion,
) -> Result<(Snapshot, Vec<&'static str>)> {
    let plan = package.plan_conversion(state, FileFormat::Odp(version))?;
    let found = names(plan.differences());
    let (_, saved) = Package::open(&plan.encode_confirmed()?)?;
    Ok((saved.snapshot()?, found))
}

#[test]
fn cells_keep_their_text_format_and_sizes_in_odp() -> Result<()> {
    let point = EMU_PER_PT as u64;
    let bold = Format {
        bold: Some(true),
        font_family: Some("Georgia".into()),
        font_size_hundredths_pt: NonZeroU32::new(2150),
        color_rgb: Some([200, 30, 40]),
        ..Format::default()
    };
    let mut table = Table::new(2, 2)?;
    let mut layout = TableLayout::default();
    for (at, text) in [((0, 0), "A"), ((0, 1), "B\nC"), ((1, 0), "D")] {
        let cell = Cell {
            text: text.into(),
            ..Cell::default()
        };
        table.set(at.0, at.1, cell)?;
    }
    let first = CellLayout {
        format: bold.clone(),
        horizontal: Some(Alignment::Center),
        ..CellLayout::default()
    };
    layout.cells.insert((0, 0), first);
    // A part that is larger than the rest.
    let large = Format {
        font_size_hundredths_pt: NonZeroU32::new(3200),
        ..Format::default()
    };
    let mixed = CellLayout {
        runs: Some(Arc::new(CellText {
            text: "B\nC".into(),
            design: BoxDesign::default(),
            formats: vec![TextFormat {
                bytes: 2..3,
                format: large,
            }],
        })),
        ..CellLayout::default()
    };
    layout.cells.insert((0, 1), mixed);
    table.set_document_layout(layout)?;
    let grid = table.grid_mut();
    grid.columns.set_size(0..1, Some(100 * point))?;
    grid.columns.set_size(1..2, Some(50 * point))?;
    grid.rows.set_size(0..2, Some(40 * point))?;
    let frame = SlideRect {
        left_emu: 0,
        top_emu: 0,
        width_emu: 150 * point,
        height_emu: 80 * point,
    };
    let (package, document) = Package::create(PPTX)?;
    let start = document.snapshot()?;
    let state = document.edit(start.version(), |tx| {
        let page = start.model().slides()[0];
        tx.insert_slide_structure(page, frame, Object::Table(table.clone()))?;
        Ok(())
    })?;
    for version in [OdfVersion::V1_2, OdfVersion::V1_4] {
        let (saved, found) = convert(&package, &state, version)?;
        assert!(!found.contains(&"cell-paragraphs"), "{found:?}");
        let &[id] = saved.model().order() else {
            return Err(Error::InvalidPackage);
        };
        let Object::Table(after) = saved.model().object(id)? else {
            return Err(Error::InvalidPackage);
        };
        let layout = after.document_layout().ok_or(Error::InvalidPackage)?;
        assert_eq!(layout.widths, [2000, 1000]);
        assert_eq!(layout.rows[&0].height, Some(800));
        let cell = &layout.cells[&(0, 0)];
        assert_eq!(cell.horizontal, Some(Alignment::Center));
        let format = Format {
            language: None,
            alt_language: None,
            ..cell.format.clone()
        };
        assert_eq!(format, bold);
        assert_eq!(after.cell(0, 1).map(|cell| &*cell.text), Some("B\nC"));
    }
    Ok(())
}

#[test]
fn effects_that_odp_lacks_become_plain_ones() -> Result<()> {
    let (package, document) = Package::create(PPTX)?;
    let start = document.snapshot()?;
    let page = start.model().slides()[0];
    let state = document.edit(start.version(), |tx| {
        let drawing = Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 100_000,
            height_emu: 100_000,
            shape: Shape::TextBox("A".into()),
        };
        let id = tx.insert_on_slide(page, drawing)?;
        let by_level = SlideAnimation {
            build: AnimationBuild::ListLevel(0),
            ..SlideAnimation::new(id, AnimationEffect::Appear)
        };
        let quick = SlideAnimation {
            accelerate: 0.5,
            decelerate: 0.25,
            ..SlideAnimation::new(id, AnimationEffect::FadeOut)
        };
        tx.set_slide_animations(page, vec![by_level, quick])
    })?;
    let (saved, found) = convert(&package, &state, OdfVersion::V1_4)?;
    assert!(found.contains(&"animation-acceleration"), "{found:?}");
    let page = saved.model().slides()[0];
    let [first, second] = saved.model().slide_animations(page)? else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(
        (&first.effect, &first.build),
        (&AnimationEffect::Appear, &AnimationBuild::Whole)
    );
    assert_eq!(second.effect, AnimationEffect::FadeOut);
    assert_eq!((second.accelerate, second.decelerate), (0., 0.25));
    Ok(())
}
