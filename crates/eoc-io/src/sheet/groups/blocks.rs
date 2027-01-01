use super::{
    BTreeMap, BTreeSet, CellValue, Error, FormulaKind, FormulaRegion, Node, Position, Result,
    Table, area, attr, formula, replace_formula, safe_cell, scenario,
};

struct Block {
    region: FormulaRegion,
    inputs: Option<scenario::Inputs>,
    safe: bool,
    cached: Vec<Position>,
}

// Worksheet cells arrive in row-major order. Only explicit cells of live rectangles need inspection.
#[derive(Default)]
pub(super) struct Blocks {
    items: Vec<Block>,
    active: BTreeMap<u32, usize>,
    ends: BTreeSet<(u32, u32)>,
}

impl Blocks {
    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(super) fn advance(&mut self, row: u32) {
        while let Some(&(end, col)) = self.ends.first() {
            if end > row {
                break;
            }
            self.ends.pop_first();
            self.active.remove(&col);
        }
    }

    pub(super) fn start(
        &mut self,
        at: Position,
        f: Node<'_, '_>,
        kind: FormulaKind,
        safe: bool,
    ) -> Result<()> {
        let (rows, columns) = area(attr(f, "ref").ok_or(Error::InvalidXml)?)?;
        if at != (rows.start, columns.start)
            || kind != FormulaKind::DataTable && f.text().is_none_or(|s| s.trim().is_empty())
            || self
                .active
                .range(..columns.end)
                .next_back()
                .is_some_and(|(_, &i)| self.items[i].region.columns.end > columns.start)
        {
            return Err(Error::InvalidXml);
        }
        self.active.insert(columns.start, self.items.len());
        self.ends.insert((rows.end, columns.start));
        let inputs = (kind == FormulaKind::DataTable).then(|| scenario::Inputs::read(f));
        self.items.push(Block {
            region: FormulaRegion {
                rows,
                columns,
                kind,
            },
            inputs,
            safe,
            cached: Vec::new(),
        });
        Ok(())
    }

    pub(super) fn observe(
        &mut self,
        at: Position,
        cell: Node<'_, '_>,
        f: Option<Node<'_, '_>>,
        direct: bool,
    ) {
        let Some((_, &index)) = self.active.range(..=at.1).next_back() else {
            return;
        };
        let block = &mut self.items[index];
        if !block.safe || at.1 >= block.region.columns.end {
            return;
        }
        if !direct || f.is_some() || !safe_cell(cell, None, &["vm"]) {
            block.safe = false;
        } else {
            block.cached.push(at);
        }
    }

    pub(super) fn restore(
        self,
        table: &mut Table,
        budget: &mut usize,
        regions: &mut Vec<FormulaRegion>,
    ) -> Result<()> {
        for block in self.items {
            if !block.safe {
                continue;
            }
            let at = block.region.anchor();
            if let Some(inputs) = &block.inputs {
                let Some(source) = scenario::source(table, &block.region, inputs)? else {
                    continue;
                };
                replace_formula(table, at, source, budget)?;
            } else {
                let source = table.formula(at.0, at.1).ok_or(Error::InvalidXml)?;
                if formula::parse(source).is_err() {
                    continue;
                }
            }
            for (r, c) in block.cached {
                table.set_value(r, c, CellValue::Blank)?;
            }
            regions.push(block.region);
        }
        Ok(())
    }
}
