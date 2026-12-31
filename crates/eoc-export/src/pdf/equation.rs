use super::{Page, PdfError, Result, Subsets, Tags, Writer, color};
use crate::structure::{Key, Node};
use eoc_doc::{OutputPage, PrintedEquation};
use eoc_model::{Model, ObjectId};
use std::collections::BTreeMap;

// Merge the two paint lists in logical document order, including across columns.
pub(super) fn order(
    out: &mut Writer<'_>,
    model: &Model,
    pages: &[&OutputPage],
) -> Result<BTreeMap<ObjectId, usize>> {
    let mut positions = BTreeMap::new();
    for page in pages
        .iter()
        .filter(|p| !p.equations.is_empty() && !p.lines.is_empty())
    {
        let objects = page
            .equations
            .iter()
            .map(|e| e.object)
            .chain(page.lines.iter().map(|l| l.object));
        for (index, id) in objects.enumerate() {
            if index.is_multiple_of(1024) {
                out.check()?;
            }
            positions.insert(id, 0);
        }
    }
    if !positions.is_empty() {
        for (index, object) in model.order().iter().enumerate() {
            if index.is_multiple_of(1024) {
                out.check()?;
            }
            if let Some(position) = positions.get_mut(object) {
                *position = index;
            }
        }
    }
    Ok(positions)
}

impl Page {
    pub(super) fn equation(
        &mut self,
        out: &mut Writer<'_>,
        tags: &mut Tags,
        subsets: &mut Subsets<'_>,
        source: &OutputPage,
        item: &PrintedEquation,
        (node, key): (Node, Key),
    ) -> Result<()> {
        let layout = &item.layout;
        if item.x < 0
            || item.y < 0
            || layout.width_emu() > source.width - item.x
            || layout.height_emu() > source.height - item.y
            || item.baseline != item.y + layout.baseline_emu()
        {
            return Err(PdfError::InvalidPage(source.physical));
        }
        tags.bounds(
            node,
            self.height,
            [item.x, item.y, layout.width_emu(), layout.height_emu()],
        );
        self.begin(out, tags, node, key)?;
        self.content.push_str(&color(item.color));
        let origin = [item.x, self.height - item.y];
        layout.try_for_each_path(|ink| {
            out.check()?;
            subsets.formula_path(&ink, origin, &mut self.content)
        })?;
        self.content.push_str("EMC\n");
        Ok(())
    }
}
