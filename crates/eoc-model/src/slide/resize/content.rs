use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::sync::Arc;

use super::{Model, ModelError, Object, ObjectId, Result, Scale, Shape};
use crate::{
    BoxDesign, BoxParagraph, BoxProperties, Fill, Format, LineSpacing, PreferredWidth, SlideLayer,
    SlidePaint, StyleId, Table, TableError,
};

fn table_error(error: TableError) -> ModelError {
    match error {
        TableError::ResourceLimit | TableError::NestingLimit => ModelError::ResourceLimit,
        _ => ModelError::InvalidLocation,
    }
}

impl Scale {
    fn opt<T: Copy + Into<i128> + TryFrom<i128>>(&self, value: &mut Option<T>) -> Result<()> {
        if let Some(v) = value {
            *v = self.distance(*v)?;
        }
        Ok(())
    }

    fn font_size(&self, size: u32) -> Result<NonZeroU32> {
        NonZeroU32::new(self.distance(size)?).ok_or(ModelError::InvalidLocation)
    }

    fn format(&self, f: &mut Format) -> Result<()> {
        if let Some(size) = f.font_size_hundredths_pt {
            f.font_size_hundredths_pt = Some(self.font_size(size.get())?);
        }
        self.opt(&mut f.spacing)?;
        self.opt(&mut f.position)?;
        self.opt(&mut f.kern)
    }

    fn paragraph(&self, p: &mut BoxParagraph) -> Result<()> {
        self.format(&mut p.format)?;
        let flow = &mut p.flow;
        self.opt(&mut flow.start)?;
        self.opt(&mut flow.end)?;
        self.opt(&mut flow.first_line)?;
        self.opt(&mut flow.before)?;
        self.opt(&mut flow.after)?;
        if let Some(LineSpacing::AtLeast(n) | LineSpacing::Exact(n)) = &mut flow.line {
            *n = self.distance(*n)?;
        }
        for stop in &mut flow.tabs {
            stop.position = self.distance(stop.position)?;
        }
        if let Some(list) = &mut flow.numbering {
            for level in Arc::make_mut(&mut list.levels) {
                self.opt(&mut level.tab)?;
                level.indent = self.distance(level.indent)?;
                level.first_line = self.distance(level.first_line)?;
                self.format(&mut level.format)?;
            }
        }
        Ok(())
    }

    fn paint(&self, paint: &mut Option<SlidePaint>, page: bool) -> Result<()> {
        match paint {
            Some(SlidePaint::Fill(Fill::Radial {
                center, radius_emu, ..
            })) => {
                for (i, p) in center.iter_mut().enumerate() {
                    *p = if page {
                        self.coordinate(*p, i)?
                    } else {
                        self.distance(*p)?
                    };
                }
                *radius_emu = self.distance(*radius_emu)?;
            }
            Some(SlidePaint::Fill(Fill::Pattern { unit_emu, .. })) => {
                *unit_emu = self.distance(*unit_emu)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn properties(&self, props: &mut BoxProperties) -> Result<()> {
        self.paragraph(&mut props.paragraph)?;
        for paragraph in props.levels.values_mut() {
            self.paragraph(paragraph)?;
        }
        for margin in &mut props.margins {
            self.opt(margin)?;
        }
        self.opt(&mut props.column_gap)?;
        self.paint(&mut props.fill, false)
    }

    fn layer(&self, layer: &mut SlideLayer) -> Result<()> {
        self.paint(&mut layer.background, true)?;
        self.properties(&mut layer.text)?;
        for properties in layer.placeholders.values_mut() {
            self.properties(properties)?;
        }
        for rect in layer.placeholder_frames.values_mut() {
            *rect = self.rect(*rect, false)?;
        }
        Ok(())
    }

    /// A PPTX file cannot change its default insets, so each text box takes its scaled ones along.
    fn defaults(&self, layer: &mut SlideLayer) -> Result<()> {
        let insets = layer.text.margins;
        self.layer(layer)?;
        layer.text.margins = insets;
        Ok(())
    }

    fn text_box(&self, source: &Model, next: &mut Model, id: ObjectId, text: &str) -> Result<()> {
        let mut local = source.box_design(id)?.cloned().unwrap_or_default();
        if !self.unit() {
            self.properties(&mut local.properties)?;
            let insets = source.effective_box(id)?.margins;
            let inherited = source.inherited_insets(id)?;
            for (side, margin) in local.properties.margins.iter_mut().enumerate() {
                if margin.is_none() && inherited[side].is_none() && insets[side] != 0 {
                    *margin = Some(self.distance(insets[side])?);
                }
            }
            for p in local.paragraphs.values_mut() {
                self.paragraph(p)?;
            }
            if !text.is_empty() {
                self.default_size(source, id, &mut local)?;
            }
            let mut formats = Vec::new();
            for run in source.text_formats(id)? {
                let mut format = run.format.clone();
                self.format(&mut format)?;
                crate::formatting::append(&mut formats, run.bytes.clone(), &format);
            }
            if formats != source.text_formats(id)? {
                let entry = next
                    .objects
                    .get_mut(&id)
                    .ok_or(ModelError::MissingObject(id))?;
                entry.formats = (!formats.is_empty()).then(|| formats.into());
            }
        }
        if next.box_design(id)? != (local != BoxDesign::default()).then_some(&local) {
            next.set_box_design(id, local)?;
        }
        Ok(())
    }

    fn default_size(&self, source: &Model, id: ObjectId, local: &mut BoxDesign) -> Result<()> {
        let resolved = source.effective_box(id)?;
        let mut paragraph = 0;
        for (index, p) in resolved.paragraphs.iter().enumerate() {
            let index = u32::try_from(index).map_err(|_| ModelError::ResourceLimit)?;
            if !local.soft_breaks.contains(&index) {
                paragraph = index;
            }
            if p.format.font_size_hundredths_pt.is_some() {
                continue;
            }
            let explicit = p
                .formats
                .iter()
                .filter(|f| f.format.font_size_hundredths_pt.is_some())
                .map(|f| f.bytes.len())
                .sum::<usize>();
            if !p.bytes.is_empty() && explicit == p.bytes.len() {
                continue;
            }
            local
                .paragraphs
                .entry(paragraph)
                .or_default()
                .format
                .font_size_hundredths_pt = Some(self.font_size(crate::SLIDE_TEXT_SIZE)?);
        }
        Ok(())
    }

    fn preferred(&self, preferred: &mut Option<PreferredWidth>) -> Result<()> {
        if let Some(PreferredWidth::Twips(width)) = preferred {
            *width = self.distance(*width)?;
        }
        Ok(())
    }

    fn table(&self, source: &Table) -> Result<Table> {
        let mut table = source.clone();
        if let Some(grid) = source.grid() {
            let next = table.grid_mut();
            for (tracks, scaled) in [
                (&grid.rows, &mut next.rows),
                (&grid.columns, &mut next.columns),
            ] {
                if let Some(size) = tracks.default_size() {
                    scaled
                        .set_default_size(Some(self.distance(size)?))
                        .map_err(table_error)?;
                }
                for (range, size) in tracks.sizes() {
                    scaled
                        .set_size(range, Some(self.distance(size)?))
                        .map_err(table_error)?;
                }
            }
        }
        if let Some(mut layout) = source.document_layout().cloned() {
            if layout.floating.is_some() {
                return Err(ModelError::InvalidLocation);
            }
            self.preferred(&mut layout.preferred_width)?;
            for margin in &mut layout.margins {
                self.opt(margin)?;
            }
            for width in &mut layout.widths {
                let next = self.distance(*width)?;
                if next == 0 && *width != 0 {
                    return Err(ModelError::InvalidLocation);
                }
                *width = next;
            }
            for row in layout.rows.values_mut() {
                self.opt(&mut row.height)?;
            }
            for cell in layout.cells.values_mut() {
                if !cell.nested.is_empty() {
                    return Err(ModelError::InvalidLocation);
                }
                self.preferred(&mut cell.preferred_width)?;
                self.format(&mut cell.format)?;
                for margin in &mut cell.margins {
                    self.opt(margin)?;
                }
                for border in cell.borders.iter_mut().flatten() {
                    border.width_eighth_pt = self.distance(border.width_eighth_pt)?;
                }
            }
            table.set_document_layout(layout).map_err(table_error)?;
        }
        Ok(table)
    }

    fn styles(&self, source: &Model, next: &mut Model, styles: BTreeSet<StyleId>) -> Result<()> {
        let mut seen = BTreeSet::new();
        for style in styles {
            let mut current = Some(style);
            while let Some(id) = current {
                if !seen.insert(id) {
                    break;
                }
                let mut value = source.style(id)?.clone();
                current = value.parent;
                self.format(&mut value.format)?;
                next.update_style(id, value)?;
            }
        }
        Ok(())
    }

    pub(super) fn content(&self, source: &Model, next: &mut Model) -> Result<()> {
        let mut design = source.slide_design().clone();
        self.defaults(&mut design.defaults)?;
        for master in design.masters.values_mut() {
            self.layer(&mut master.layer)?;
        }
        for layout in design.layouts.values_mut() {
            self.layer(&mut layout.layer)?;
        }
        if &design != source.slide_design() {
            next.set_slide_design(design)?;
        }
        for (&id, original) in source.deck.page_designs.iter() {
            let mut page = original.as_ref().clone();
            self.layer(&mut page.layer)?;
            if let Some(defaults) = &mut page.defaults {
                self.defaults(defaults)?;
            }
            if &page != original.as_ref() {
                next.set_page_design(id, page)?;
            }
        }
        let mut styles = BTreeSet::new();
        for &id in source.order() {
            match source.object(id)? {
                Object::Drawing(d) => {
                    if let Shape::TextBox(text) = &d.shape {
                        self.text_box(source, next, id, text)?;
                    }
                }
                Object::Table(table) if !self.unit() && source.slide_frame(id)?.is_some() => {
                    styles.extend(table.cells().filter_map(|(_, c)| c.style));
                    next.replace(id, Object::Table(self.table(table)?))?;
                }
                _ => continue,
            }
            if !self.unit() {
                styles.extend(source.object_style(id)?);
            }
        }
        self.styles(source, next, styles)
    }
}
