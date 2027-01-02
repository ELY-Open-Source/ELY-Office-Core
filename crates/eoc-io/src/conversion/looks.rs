//! Cell looks the target format cannot store are replaced by the nearest one and listed.
use std::num::NonZeroU32;
use std::sync::Arc;

use eoc_model::{
    BannerItem, BorderLine, CellAddress, CellDirection, CellFill, CellHorizontal, CellLook,
    CellVertical, FillPattern, LineStyle, Object, ObjectId, PrintScale, SheetAnnotations,
    SheetBanners, SheetPrintSettings, Snapshot, Table, Underline, WorksheetGrid,
};

use super::{ConversionDifference, ConversionEffect, ConversionSubject};
use crate::sheet::{indent, region};
use crate::{Error, FileFormat, OdfVersion, Result};

const PIXEL: u32 = eoc_model::EMU_PER_LOGICAL_PX as u32;

fn mix(ink: [u8; 3], paper: [u8; 3], share: f64) -> [u8; 3] {
    std::array::from_fn(|i| {
        (f64::from(ink[i]) * share + f64::from(paper[i]) * (1. - share)).round() as u8
    })
}

fn coverage(pattern: FillPattern) -> f64 {
    use FillPattern::*;
    match pattern {
        DarkGray | DarkTrellis => 0.75,
        LightGray | LightHorizontal | LightVertical | LightDown | LightUp => 0.25,
        LightGrid => 0.4375,
        LightTrellis => 0.375,
        Gray125 => 0.125,
        Gray0625 => 0.0625,
        _ => 0.5,
    }
}

fn to_ods(look: &mut CellLook) {
    let solid = match &look.fill {
        None | Some(CellFill::Solid(_)) => None,
        Some(CellFill::Pattern {
            pattern,
            ink,
            paper,
        }) => Some(mix(*ink, *paper, coverage(*pattern))),
        Some(CellFill::Linear { stops, .. } | CellFill::Path { stops, .. }) => {
            let (first, last) = (stops[0].rgb, stops[stops.len() - 1].rgb);
            Some(mix(first, last, 0.5))
        }
    };
    if let Some(rgb) = solid {
        look.fill = Some(CellFill::Solid(rgb));
    }
    let b = &mut look.borders;
    for line in [
        &mut b.left,
        &mut b.top,
        &mut b.right,
        &mut b.bottom,
        &mut b.down,
        &mut b.up,
    ]
    .into_iter()
    .flatten()
    {
        line.style = match line.style {
            LineStyle::Hair => LineStyle::Dotted,
            LineStyle::DashDot | LineStyle::DashDotDot | LineStyle::SlantDashDot => {
                LineStyle::Dashed
            }
            style => style,
        };
    }
    let alignment = &mut look.alignment;
    alignment.horizontal = match alignment.horizontal {
        CellHorizontal::CenterAcross | CellHorizontal::Distributed => CellHorizontal::Center,
        value => value,
    };
    alignment.vertical = match alignment.vertical {
        CellVertical::Justify | CellVertical::Distributed => CellVertical::Center,
        value => value,
    };
    alignment.stacked = false;
    look.check_box = false;
    look.font.underline = look.font.underline.map(|line| match line {
        Underline::Accounting => Underline::Single,
        Underline::DoubleAccounting => Underline::Double,
        line => line,
    });
}

fn to_xlsx(look: &mut CellLook) {
    let fit = |line: &mut BorderLine| {
        let pixels = line.width_emu.div_ceil(PIXEL).clamp(1, 3);
        let (style, pixels) = match line.style {
            LineStyle::Double => (LineStyle::Double, 3),
            LineStyle::Dotted => (LineStyle::Dotted, 1),
            LineStyle::Hair => (LineStyle::Hair, 1),
            LineStyle::SlantDashDot => (LineStyle::SlantDashDot, 2),
            style @ (LineStyle::Dashed | LineStyle::DashDot | LineStyle::DashDotDot) => {
                (style, pixels.min(2))
            }
            _ => (LineStyle::Solid, pixels),
        };
        line.style = style;
        line.width_emu = pixels * PIXEL;
    };
    let b = &mut look.borders;
    for line in [
        &mut b.left,
        &mut b.top,
        &mut b.right,
        &mut b.bottom,
        &mut b.down,
        &mut b.up,
    ]
    .into_iter()
    .flatten()
    {
        fit(line);
    }
    // Both diagonals share one line in this format.
    if b.up.is_some() && b.down.is_some() {
        b.up = b.down;
    }
    let alignment = &mut look.alignment;
    let steps = (alignment.indent_emu + indent() / 2) / indent();
    alignment.indent_emu = steps.min(250) * indent();
    if alignment.rotation.abs() > 90 {
        alignment.rotation = 0;
    }
}

fn project(
    id: ObjectId,
    table: &Table,
    open: bool,
    lost: &mut Vec<ConversionDifference>,
) -> Result<Option<WorksheetGrid>> {
    if table
        .grid()
        .is_none_or(|grid| grid.looks().next().is_none())
    {
        return Ok(None);
    }
    let mut note = |rows, columns| {
        lost.push(ConversionDifference {
            subject: ConversionSubject::CellLook(region(id, rows, columns)),
            effect: ConversionEffect::Flatten,
        });
    };
    let (mut grid, uneven) = table.with_anchor_borders(open)?;
    for (r, c) in uneven {
        let cell = table.cell(r, c).ok_or(Error::Unrepresentable)?;
        note(r..r + cell.row_span, c..c + cell.column_span);
    }
    let mut changes = Vec::new();
    for (rows, columns, look) in grid.looks() {
        let mut next = CellLook::clone(look);
        if open {
            to_ods(&mut next);
        } else {
            to_xlsx(&mut next);
        }
        if next != **look {
            changes.push((rows, columns, look.alignment.stacked, Arc::new(next)));
        }
    }
    for (rows, columns, stacked, look) in changes {
        note(rows.clone(), columns.clone());
        if stacked && open {
            grid.set_direction(rows.clone(), columns.clone(), CellDirection::TopToBottom)?;
        }
        grid.set_look(rows, columns, Some(look))?;
    }
    Ok(Some(grid))
}

fn banners(settings: &mut SheetPrintSettings, target: FileFormat) -> bool {
    let original = settings.banners.clone();
    let mut lost = false;
    let banners = &mut settings.banners;
    if let FileFormat::Ods(version) = target {
        lost = banners.scaled && settings.scale != PrintScale::Percent(100);
        banners.scaled = false;
        banners.aligned = true;
        if version == OdfVersion::V1_2 {
            banners.first = None;
        }
        // The header takes its room between the paper margin and the cells.
        for (index, edge) in [(0, 0), (1, 2)] {
            banners.margins[index] = banners.margins[index].min(settings.margins[edge]);
        }
        let pages = [
            Some(&mut banners.odd),
            banners.even.as_mut(),
            banners.first.as_mut(),
        ];
        for page in pages.into_iter().flatten() {
            for banner in [&mut page.header, &mut page.footer] {
                for runs in &mut banner.sections {
                    runs.retain(|run| run.item != BannerItem::Picture);
                }
            }
        }
    } else {
        let pages = [
            Some(&mut banners.odd),
            banners.even.as_mut(),
            banners.first.as_mut(),
        ];
        for run in pages
            .into_iter()
            .flatten()
            .flat_map(|page| [&mut page.header, &mut page.footer])
            .flat_map(|banner| banner.sections.iter_mut().flatten())
        {
            let size = &mut run.style.format.font_size_hundredths_pt;
            *size = size.and_then(|size| NonZeroU32::new((size.get() + 50) / 100 * 100));
        }
    }
    let same = SheetBanners {
        scaled: original.scaled,
        ..settings.banners.clone()
    };
    !original.is_empty() && (lost || same != original)
}

/// The snapshot to convert, with every look in a form the target stores exactly.
pub(super) fn plan(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    target: FileFormat,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    let open = matches!(target, FileFormat::Ods(_));
    let base = materialized.as_ref().unwrap_or(source);
    let mut next = Vec::new();
    for (&id, &origin) in base.model().order().iter().zip(source.model().order()) {
        let Object::Table(table) = base.model().object(id)? else {
            return Err(Error::Unrepresentable);
        };
        let mut output = table.clone();
        if let Some(grid) = project(origin, table, open, differences)? {
            *output.grid_mut() = grid;
        }
        let mut settings = table.print_settings().clone();
        if banners(&mut settings, target) {
            differences.push(ConversionDifference {
                subject: ConversionSubject::SheetBanners(origin),
                effect: ConversionEffect::Flatten,
            });
        }
        let moved = !settings.banners.is_empty()
            && settings.banners.margins != table.print_settings().banners.margins;
        if moved || !settings.equivalent(table.print_settings()) {
            output.set_print_settings(settings)?;
        }
        let lines = &table.annotations().sparklines;
        if open && !lines.is_empty() {
            differences.extend(lines.iter().map(|line| ConversionDifference {
                subject: ConversionSubject::Sparkline(CellAddress {
                    table: origin,
                    ..line.anchor
                }),
                effect: ConversionEffect::Discard,
            }));
            output.set_annotations(SheetAnnotations {
                sparklines: Vec::new(),
                ..table.annotations().clone()
            })?;
        }
        // The new file has a theme of its own or none.
        let mut notes = output.annotations().clone();
        for rule in &mut notes.rules {
            rule.settings.fix_colors(source.model());
        }
        if notes != *output.annotations() {
            output.set_annotations(notes)?;
        }
        if output != *table {
            next.push((id, output));
        }
    }
    if next.is_empty() {
        return Ok(materialized);
    }
    let projected = base.project(|tx| {
        for (id, table) in next {
            tx.replace(id, Object::Table(table))?;
        }
        Ok(())
    })?;
    Ok(Some(projected))
}
