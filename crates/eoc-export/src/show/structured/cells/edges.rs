use super::{Grid, Result, charge};
use eoc_model::{BorderStyle, CellBorder, EMU_PER_PT};
use std::collections::{BTreeMap, btree_map::Entry};

type Segment = (bool, i64, i64, i64);

#[derive(Default)]
pub(super) struct Edges(BTreeMap<Segment, CellBorder>);

impl Edges {
    pub(super) fn insert(
        &mut self,
        x: &[i64],
        y: &[i64],
        sides: [Option<CellBorder>; 4],
        remaining: &mut usize,
    ) -> Result<()> {
        let [top, right, bottom, left] = sides;
        let x0 = x[0].min(x[x.len() - 1]);
        let x1 = x[0].max(x[x.len() - 1]);
        for (vertical, axis, ticks, border) in [
            (false, y[0], x, top),
            (true, x1, y, right),
            (false, y[y.len() - 1], x, bottom),
            (true, x0, y, left),
        ] {
            let Some(border) = border else {
                continue;
            };
            for &[a, b] in ticks.array_windows::<2>() {
                if a == b {
                    continue;
                }
                let edge = (vertical, axis, a.min(b), a.max(b));
                match self.0.entry(edge) {
                    Entry::Vacant(slot) => {
                        charge(remaining, size_of::<(Segment, CellBorder)>() * 2)?;
                        slot.insert(border);
                    }
                    Entry::Occupied(mut slot) => {
                        let first = *slot.get();
                        if let Some(winner) = CellBorder::resolve(Some(first), Some(border)) {
                            slot.insert(winner);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn draw(self, grid: &mut Grid, remaining: &mut usize) -> Result<()> {
        let mut iter = self.0.into_iter().peekable();
        while let Some(((vertical, axis, a, mut b), border)) = iter.next() {
            while let Some(&((v, n, start, end), neighbor)) = iter.peek() {
                if vertical != v || axis != n || start != b || border != neighbor {
                    break;
                }
                b = end;
                iter.next();
            }
            let width = (i64::from(border.width_eighth_pt) * EMU_PER_PT + 4) / 8;
            let low = axis - width / 2;
            let high = low + width;
            let mut band = |begin, end, lo, hi| {
                let rect = if vertical {
                    [lo, begin, hi, end]
                } else {
                    [begin, lo, end, hi]
                };
                let [r, g, b] = border.color;
                grid.band(rect, [r, g, b, 255], remaining)
            };
            match border.style {
                BorderStyle::Single => band(a, b, low, high)?,
                BorderStyle::Double => {
                    let third = (width + 1) / 3;
                    band(a, b, low, low + third)?;
                    band(a, b, high - third, high)?;
                }
                BorderStyle::Dotted | BorderStyle::Dashed => {
                    let run = if border.style == BorderStyle::Dotted {
                        width
                    } else {
                        3 * width
                    };
                    let mut at = a;
                    while at < b {
                        band(at, b.min(at + run), low, high)?;
                        at += run + width;
                    }
                }
            }
        }
        Ok(())
    }
}
