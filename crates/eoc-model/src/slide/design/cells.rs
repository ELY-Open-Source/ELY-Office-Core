//! The text of a table cell on a slide, which takes its look from the slide like a text box.
use std::borrow::Cow;
use std::sync::Arc;

use super::{
    BoxDesign, BoxVertical, BoxWriting, Model, ModelError, Object, ResolvedBox, Shape, rebase_box,
};
use crate::formatting::rebase;
use crate::{
    CellAddress, CellDirection, CellLayout, Drawing, EMU_PER_TWIP, TableLayout, TextFormat,
    VerticalAlign, text_change,
};

/// Settings of a text whose parts differ, as a text box holds them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellText {
    /// The text that the ranges belong to.
    pub text: String,
    pub design: BoxDesign,
    pub formats: Vec<TextFormat>,
}

impl CellText {
    /// The settings for a text that was changed in one place, as in a text box.
    pub fn moved<'a>(&'a self, text: &str) -> Cow<'a, Self> {
        if self.text == text {
            return Cow::Borrowed(self);
        }
        let edits = [text_change(&self.text, text)];
        let mut formats = Some(Arc::from(self.formats.as_slice()));
        rebase(&mut formats, &edits, &self.text, &[]);
        let mut design = Some(Arc::new(self.design.clone()));
        rebase_box(&mut design, &edits, &self.text);
        Cow::Owned(Self {
            text: text.to_owned(),
            design: design.map(Arc::unwrap_or_clone).unwrap_or_default(),
            formats: formats.as_deref().unwrap_or_default().to_vec(),
        })
    }
}

impl Model {
    /// `text` is what the cell shows, and `size` the width and height of the cell in EMU.
    pub fn slide_cell(
        &self,
        at: CellAddress,
        text: String,
        size: [u64; 2],
    ) -> Result<ResolvedBox, ModelError> {
        let Object::Table(table) = self.object(at.table)? else {
            return Err(ModelError::InvalidCell(at));
        };
        let page = self
            .slide_of(at.table)?
            .ok_or(ModelError::InvalidLocation)?;
        let plain = TableLayout::default();
        let layout = table.document_layout().unwrap_or(&plain);
        let blank = CellLayout::default();
        let cell = layout.cells.get(&(at.row, at.column)).unwrap_or(&blank);
        let mut design = BoxDesign::default();
        let props = &mut design.properties;
        props.margins = layout
            .slide_cell_margins(at.row, at.column)
            .map(|twips| Some(u64::from(twips) * EMU_PER_TWIP as u64));
        props.vertical = Some(match cell.vertical {
            VerticalAlign::Top => BoxVertical::Top,
            VerticalAlign::Center => BoxVertical::Center,
            VerticalAlign::Bottom => BoxVertical::Bottom,
        });
        let direction = match (cell.direction, table.grid()) {
            (CellDirection::LeftToRight, Some(grid)) => grid.direction(at.row, at.column),
            (direction, _) => direction,
        };
        props.writing = match direction {
            CellDirection::LeftToRight | CellDirection::RightToLeft => None,
            CellDirection::TopToBottom => Some(BoxWriting::Vertical),
            CellDirection::BottomToTop => Some(BoxWriting::Vertical270),
        };
        let paragraph = &mut props.paragraph;
        if let Some(flow) = &cell.flow {
            paragraph.flow = flow.as_ref().clone();
        }
        if direction == CellDirection::RightToLeft {
            paragraph.flow.bidi = Some(true);
        }
        paragraph.flow.line = cell.line.or(paragraph.flow.line);
        paragraph.alignment = cell.horizontal;
        let format = &mut paragraph.format;
        if let Some(style) = self.object_style(at.table)? {
            format.overlay(&self.resolve_style(style)?);
        }
        format.overlay(&cell.format);
        if let Some(style) = table.cell(at.row, at.column).and_then(|cell| cell.style) {
            format.overlay(&self.resolve_style(style)?);
        }
        if table
            .grid()
            .is_some_and(|grid| grid.is_bold(at.row, at.column))
        {
            format.bold = Some(true);
        }
        let runs = cell.runs.as_deref().map(|runs| runs.moved(&text));
        let mut formats: &[TextFormat] = &[];
        if let Some(runs) = &runs {
            design.paragraphs.clone_from(&runs.design.paragraphs);
            design.soft_breaks.clone_from(&runs.design.soft_breaks);
            design.theme_runs.clone_from(&runs.design.theme_runs);
            formats = &runs.formats;
        }
        let [width_emu, height_emu] = size;
        let source = Arc::new(Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu,
            height_emu,
            shape: Shape::TextBox(text),
        }));
        self.resolve_slide_text(page, None, &source, Some(&design), formats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BoxParagraph, Format};

    #[test]
    fn settings_stay_with_their_text_when_a_cell_changes() {
        let run = |bytes, size| TextFormat {
            bytes,
            format: Format {
                font_size_hundredths_pt: std::num::NonZeroU32::new(size),
                ..Default::default()
            },
        };
        let mut design = BoxDesign::default();
        for (index, level) in [(0, 1), (1, 2), (2, 3)] {
            let props = BoxParagraph {
                level: Some(level),
                ..Default::default()
            };
            design.paragraphs.insert(index, props);
        }
        let source = CellText {
            text: "ab\ncd\nef".into(),
            design,
            formats: vec![run(0..2, 100), run(3..5, 200), run(6..8, 300)],
        };
        for (text, runs, levels) in [
            ("ab\ncd\nef", vec![0..2, 3..5, 6..8], vec![1, 2, 3]),
            // At the start, at the end of a run and inside one.
            ("Xab\ncd\nef", vec![0..3, 4..6, 7..9], vec![1, 2, 3]),
            ("abX\ncd\nef", vec![0..3, 4..6, 7..9], vec![1, 2, 3]),
            ("ab\ncXd\nef", vec![0..2, 3..6, 7..9], vec![1, 2, 3]),
            // A new line, and the middle line taken out.
            ("ab\nc\nd\nef", vec![0..2, 3..6, 7..9], vec![1, 2, 2, 3]),
            ("ab\nef", vec![0..2, 3..5], vec![1, 3]),
            ("", vec![], vec![3]),
        ] {
            let moved = source.moved(text);
            let found: Vec<_> = moved.formats.iter().map(|run| run.bytes.clone()).collect();
            assert_eq!(found, runs, "{text:?}");
            let found: Vec<_> = moved
                .design
                .paragraphs
                .values()
                .filter_map(|p| p.level)
                .collect();
            assert_eq!(found, levels, "{text:?}");
        }
    }
}
