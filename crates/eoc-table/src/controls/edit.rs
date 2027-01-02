//! Inserting, changing and removing form controls, as Excel 16.0.20625 does it.
use std::collections::BTreeSet;
use std::num::NonZeroU32;

use eoc_model::{
    BarKind, Capability, CellAddress, CellPoint, CellValue, CheckState, Control, ControlKind,
    DiagnosticKind, DrawingAnchor, DrawingFollow, Format, Model, ModelError, Object, ObjectId,
    SheetDrawing, SheetGraphic, Transaction,
};

use super::press::{control, group};
use crate::edit;
use crate::workbook::table;

type Result<T> = std::result::Result<T, ModelError>;

/// Shape numbers come in blocks of 1024 per worksheet. New controls take high blocks, because the
/// comments of a worksheet use the low ones without a trace in the model.
const BLOCK: u32 = 1_024;
const FIRST_BLOCK: u32 = 1_000;

fn title(kind: &ControlKind) -> &'static str {
    match kind {
        ControlKind::Button => "Button",
        ControlKind::Label => "Label",
        ControlKind::GroupBox => "Group Box",
        ControlKind::CheckBox(_) => "Check Box",
        ControlKind::OptionButton { .. } => "Option Button",
        ControlKind::List { drop: None, .. } => "List Box",
        ControlKind::List { .. } => "Drop Down",
        ControlKind::Bar {
            kind: BarKind::Spinner,
            ..
        } => "Spinner",
        ControlKind::Bar { .. } => "Scroll Bar",
        ControlKind::Embedded { .. } | ControlKind::Unknown { .. } => "",
    }
}

fn restricted(sheet: ObjectId) -> ModelError {
    ModelError::Restricted {
        object: Some(sheet),
        level: Capability::Preserve,
        reason: DiagnosticKind::UnsupportedObject,
    }
}

/// A linked cell and the entries of a list have to exist.
fn check(tx: &Transaction<'_>, sheet: ObjectId, control: &Control) -> Result<()> {
    if matches!(
        control.kind,
        ControlKind::Embedded { .. } | ControlKind::Unknown { .. }
    ) {
        return Err(restricted(sheet));
    }
    if let Some(link) = control.link {
        let target = table(tx.model(), link.table)?;
        let linked = !matches!(
            control.kind,
            ControlKind::Button
                | ControlKind::Label
                | ControlKind::GroupBox
                | ControlKind::List { multiple: true, .. }
        );
        if link.row >= target.rows() || link.column >= target.columns() || !linked {
            return Err(ModelError::InvalidCell(link));
        }
    }
    if let Some(items) = control.items()
        && (!items.fits(table(tx.model(), items.table)?) || items.column_count != 1)
    {
        return Err(ModelError::InvalidRange(items));
    }
    Ok(())
}

/// The first button of every group holds its linked cell, as Excel stores it.
/// The link and the choice of the control `changed` replace those of its group.
fn settle(table: &eoc_model::Table, drawings: &mut [SheetDrawing], changed: Option<usize>) {
    for (index, drawing) in drawings.iter_mut().enumerate() {
        if !matches!(
            control(table, index).map(|control| &control.kind),
            Ok(ControlKind::OptionButton { .. })
        ) {
            continue;
        }
        let members = group(table, index);
        let own = |at: usize| control(table, at).ok().and_then(|control| control.link);
        let link = changed
            .filter(|at| members.contains(at))
            .and_then(own)
            .or_else(|| members.iter().find_map(|&at| own(at)));
        if let SheetGraphic::Control(control) = &mut drawing.graphic
            && let ControlKind::OptionButton { first, on } = &mut control.kind
        {
            *first = members.first() == Some(&index);
            control.link = link.filter(|_| *first);
            *on &= !changed
                .is_some_and(|at| at != index && members.contains(&at) && chosen(table, at));
        }
    }
}

fn chosen(table: &eoc_model::Table, index: usize) -> bool {
    matches!(
        control(table, index).map(|control| &control.kind),
        Ok(ControlKind::OptionButton { on: true, .. })
    )
}

/// What a linked cell holds while the control shows its own state.
fn state(table: &eoc_model::Table, index: usize) -> Result<Option<CellValue>> {
    Ok(Some(match &control(table, index)?.kind {
        ControlKind::CheckBox(CheckState::Mixed) => CellValue::Error("#N/A".to_owned()),
        ControlKind::CheckBox(state) => CellValue::Boolean(*state == CheckState::On),
        ControlKind::OptionButton { .. } => {
            let members = group(table, index);
            let place = members.iter().position(|&at| chosen(table, at));
            CellValue::Number(place.map_or(0, |place| place + 1) as f64)
        }
        ControlKind::List {
            chosen,
            multiple: false,
            ..
        } => CellValue::Number(chosen.first().copied().unwrap_or(0).into()),
        ControlKind::Bar { value, .. } => CellValue::Number((*value).into()),
        _ => return Ok(None),
    }))
}

/// Excel writes the state of a control into a cell as soon as it is linked.
fn link_cell(tx: &mut Transaction<'_>, sheet: ObjectId, index: usize) -> Result<()> {
    let table = table(tx.model(), sheet)?;
    let holder = match control(table, index)?.kind {
        ControlKind::OptionButton { .. } => group(table, index).first().copied(),
        _ => None,
    };
    let link = control(table, holder.unwrap_or(index))?.link;
    if let (Some(link), Some(value)) = (link, state(table, index)?) {
        edit::set_value(tx, link, value)?;
    }
    Ok(())
}

fn replace(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    drawings: Vec<SheetDrawing>,
    changed: Option<usize>,
) -> Result<()> {
    let mut next = table(tx.model(), sheet)?.clone();
    next.set_drawings(drawings).map_err(edit::error)?;
    let mut settled = next.drawings().to_vec();
    settle(&next, &mut settled, changed);
    next.set_drawings(settled).map_err(edit::error)?;
    tx.replace(sheet, Object::Table(next))
}

/// Sorts the option buttons into the groups of their places. A group keeps its link and its choice when
/// buttons join or leave it, and a moved button brings its own only where there is none. The linked
/// cells count the buttons of their new groups. `origin` gives the old place of every drawing.
pub(crate) fn regroup(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    mut drawings: Vec<SheetDrawing>,
    moved: Option<usize>,
    origin: impl Fn(usize) -> usize,
) -> Result<()> {
    let old = table(tx.model(), sheet)?.clone();
    let mut new = old.clone();
    new.set_drawings(drawings.clone()).map_err(edit::error)?;
    let (mut done, mut given, mut cells) = (BTreeSet::new(), BTreeSet::new(), Vec::new());
    for button in 0..drawings.len() {
        let option = control(&new, button)
            .is_ok_and(|control| matches!(control.kind, ControlKind::OptionButton { .. }));
        if !option || done.contains(&button) {
            continue;
        }
        let members = group(&new, button);
        done.extend(members.iter().copied());
        let before = |at: usize| group(&old, origin(at));
        if members.iter().map(|&at| origin(at)).eq(before(button)) {
            continue;
        }
        let stayed = || members.iter().copied().filter(|&at| Some(at) != moved);
        let alone = moved.filter(|&at| members.contains(&at) && before(at).len() == 1);
        let link = stayed().chain(alone).find_map(|at| {
            let group = before(at);
            let own = |&at: &usize| control(&old, at).ok()?.link;
            let link = group.iter().find_map(own)?;
            given.insert(*group.first()?).then_some(link)
        });
        let chosen = stayed()
            .chain(moved.filter(|at| members.contains(at)))
            .find(|&at| chosen(&old, origin(at)));
        for &at in &members {
            if let SheetGraphic::Control(control) = &mut drawings[at].graphic
                && let ControlKind::OptionButton { first, on } = &mut control.kind
            {
                *first = members.first() == Some(&at);
                *on = chosen == Some(at);
                control.link = link.filter(|_| *first);
            }
        }
        let place = members.iter().position(|&at| chosen == Some(at));
        cells.extend(link.map(|link| (link, place.map_or(0, |place| place + 1))));
    }
    new.set_drawings(drawings).map_err(edit::error)?;
    tx.replace(sheet, Object::Table(new))?;
    for (cell, number) in cells {
        edit::set_value(tx, cell, CellValue::Number(number as f64))?;
    }
    Ok(())
}

/// The next free number of the worksheet, in a block that no other worksheet uses.
fn shape(tx: &Transaction<'_>, sheet: ObjectId) -> Result<u32> {
    let model = tx.model();
    let (mut own, mut others) = (None, FIRST_BLOCK);
    for &id in model.order() {
        if model.sheet(id).is_none() {
            continue;
        }
        for drawing in table(model, id)?.drawings() {
            let SheetGraphic::Control(control) = &drawing.graphic else {
                continue;
            };
            if control.shape / BLOCK < FIRST_BLOCK {
                continue;
            }
            if id == sheet {
                own = own.max(Some(control.shape));
            } else {
                others = others.max(control.shape / BLOCK + 1);
            }
        }
    }
    let next = own.map_or(others * BLOCK + 1, |last| last + 1);
    if next.is_multiple_of(BLOCK) {
        return Err(ModelError::ResourceLimit);
    }
    Ok(next)
}

/// Puts a new control above all other drawings and returns its place in them.
pub fn insert(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    corners: [CellPoint; 2],
    kind: ControlKind,
    caption: &str,
    link: Option<CellAddress>,
) -> Result<usize> {
    tx.model().check_drawings(sheet)?;
    let button = kind == ControlKind::Button;
    // Excel stores a font only for controls with a caption.
    let font = match kind {
        ControlKind::List { .. } | ControlKind::Bar { .. } => None,
        ControlKind::Button => Some(("Aptos Narrow", 1_100)),
        _ => Some(("Segoe UI", 800)),
    };
    // As Excel inserts them: only these change their size with the rows and columns.
    let resizes = matches!(
        kind,
        ControlKind::Button
            | ControlKind::Label
            | ControlKind::Bar {
                kind: BarKind::Spinner,
                ..
            }
    );
    let control = Control {
        shape: shape(tx, sheet)?,
        kind,
        caption: caption.to_owned(),
        font: font.map_or_else(Format::default, |(family, size)| Format {
            font_family: Some(family.to_owned()),
            font_size_hundredths_pt: NonZeroU32::new(size),
            ..Format::default()
        }),
        link,
        broken_link: false,
        macro_name: None,
    };
    check(tx, sheet, &control)?;
    let mut drawings = table(tx.model(), sheet)?.drawings().to_vec();
    // Excel counts all objects of a worksheet together.
    let last = drawings
        .iter()
        .filter_map(|drawing| drawing.name.rsplit(' ').next()?.parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    let number = last.max(drawings.len() as u32).saturating_add(1);
    let name = format!("{} {number}", title(&control.kind));
    drawings.push(SheetDrawing {
        name,
        alt_text: String::new(),
        anchor: DrawingAnchor::Cells(corners),
        follow: if resizes {
            DrawingFollow::Resize
        } else {
            DrawingFollow::Move
        },
        graphic: SheetGraphic::Control(Box::new(control)),
        theme: None,
        references: Vec::new(),
        untracked: false,
        partial: false,
        visible: true,
        printed: !button,
    });
    let index = drawings.len() - 1;
    replace(tx, sheet, drawings, Some(index))?;
    link_cell(tx, sheet, index)?;
    Ok(index)
}

/// Changes caption, linked cell, entries or limits. The kind and the macro of a control stay.
pub fn change(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    index: usize,
    edit: impl FnOnce(&mut Control),
) -> Result<()> {
    tx.model().check_drawings(sheet)?;
    let source = table(tx.model(), sheet)?;
    let old = control(source, index)?;
    let mut new = old.clone();
    edit(&mut new);
    // Only a deleted cell leaves a broken link behind.
    new.broken_link = new.link.is_none() && old.link.is_none() && old.broken_link;
    let same = title(&old.kind) == title(&new.kind)
        && (old.shape, &old.font, &old.macro_name) == (new.shape, &new.font, &new.macro_name);
    if !same {
        return Err(ModelError::InvalidLocation);
    }
    let mut drawings = source.drawings().to_vec();
    check(tx, sheet, &new)?;
    let linked = new.link.is_some() && new.link != old.link;
    drawings[index].graphic = SheetGraphic::Control(Box::new(new));
    replace(tx, sheet, drawings, Some(index))?;
    if linked {
        link_cell(tx, sheet, index)?;
    }
    Ok(())
}

/// Removes a control. Its linked cell keeps the value. With the first button of a group goes its link.
pub fn remove(tx: &mut Transaction<'_>, sheet: ObjectId, index: usize) -> Result<()> {
    tx.model().check_drawings(sheet)?;
    let source = table(tx.model(), sheet)?;
    check(tx, sheet, control(source, index)?)?;
    let mut drawings = source.drawings().to_vec();
    let removed = drawings.remove(index);
    if matches!(removed.graphic, SheetGraphic::Control(control) if control.kind == ControlKind::GroupBox)
    {
        return regroup(tx, sheet, drawings, None, |at| {
            at + usize::from(at >= index)
        });
    }
    replace(tx, sheet, drawings, None)
}

/// Whether a control links to cells of this worksheet or takes its entries from there.
pub(crate) fn uses(drawing: &SheetDrawing, sheet: ObjectId) -> bool {
    let SheetGraphic::Control(control) = &drawing.graphic else {
        return false;
    };
    control.link.is_some_and(|link| link.table == sheet)
        || control.items().is_some_and(|items| items.table == sheet)
}

/// The controls of the other worksheets lose the cells of a worksheet that is about to be deleted.
/// Excel shows #REF! for them.
pub(crate) fn forget(tx: &mut Transaction<'_>, gone: ObjectId) -> Result<()> {
    let sheets = tx.model().order().to_vec();
    for id in sheets {
        if id == gone || tx.model().sheet(id).is_none() {
            continue;
        }
        let source = table(tx.model(), id)?;
        if !source.drawings().iter().any(|drawing| uses(drawing, gone)) {
            continue;
        }
        let mut next = source.clone();
        let mut drawings = next.drawings().to_vec();
        for drawing in drawings.iter_mut().filter(|drawing| uses(drawing, gone)) {
            let SheetGraphic::Control(control) = &mut drawing.graphic else {
                continue;
            };
            if control.link.take_if(|link| link.table == gone).is_some() {
                control.broken_link = true;
            }
            if let Some(items) = control.items_mut() {
                items.take_if(|items| items.table == gone);
            }
        }
        next.set_drawings(drawings).map_err(edit::error)?;
        tx.replace(id, Object::Table(next))?;
    }
    Ok(())
}

/// A second slicer or timeline needs a name and a cache of its own, which no copy gets yet.
pub(crate) fn check_copy(model: &Model, sheet: ObjectId) -> Result<()> {
    let mut drawings = table(model, sheet)?.drawings().iter();
    if drawings.any(|drawing| drawing.graphic.cached().is_some()) {
        return Err(restricted(sheet));
    }
    Ok(())
}

/// The controls of a copied worksheet use the cells of the copy, as in Excel.
pub(crate) fn copied(tx: &mut Transaction<'_>, from: ObjectId, to: ObjectId) -> Result<()> {
    let mut next = table(tx.model(), to)?.clone();
    let mut drawings = next.drawings().to_vec();
    let mut changed = false;
    for drawing in &mut drawings {
        let SheetGraphic::Control(control) = &mut drawing.graphic else {
            continue;
        };
        if let Some(link) = control.link.as_mut().filter(|link| link.table == from) {
            link.table = to;
            changed = true;
        }
        if let Some(Some(items)) = control.items_mut()
            && items.table == from
        {
            items.table = to;
            changed = true;
        }
    }
    if !changed {
        return Ok(());
    }
    next.set_drawings(drawings).map_err(edit::error)?;
    tx.replace(to, Object::Table(next))
}
