//! New content that the file format of the open document has no form for. It is refused at the edit,
//! because nobody could save it. What the file already has, and what is pasted with a part of its
//! source, stays as it is.
use crate::{
    CellValue, ChartDetail, ChartLoss, CommentTarget, Drawing, Format, FormatProperty, Model,
    ModelError, Object, ObjectId, ParagraphFormat, SheetVisibility, ShowSetup, SlideId, SlideSetup,
    SlideTransition, StyleId, Transaction,
};

/// An enum without fields that can list its variants.
macro_rules! listed {
    ($(#[$meta:meta])* pub enum $name:ident { $($(#[$note:meta])* $variant:ident),+ $(,)? }) => {
        $(#[$meta])*
        pub enum $name { $($(#[$note])* $variant),+ }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
        }
    };
}
pub(crate) use listed;

macro_rules! losses {
    ($($(#[$note:meta])* $variant:ident),+ $(,)?) => {
        /// What a format cannot hold.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum FormatLoss {
            Text(FormatProperty),
            Chart(ChartDetail),
            $($(#[$note])* $variant),+
        }

        impl FormatLoss {
            /// Every loss. Its place is its number between processes of the same build.
            pub fn all() -> impl Iterator<Item = Self> {
                let text = FormatProperty::ALL.iter().map(|&property| Self::Text(property));
                let charts = ChartDetail::ALL.iter().map(|&detail| Self::Chart(detail));
                text.chain(charts).chain([$(Self::$variant),+])
            }
        }
    };
}

losses! {
    FontName,
    FontSize,
    /// Raised or lowered text by its name. Slides state the amount as `baseline`.
    Script,
    HeadingLevel,
    Alignment,
    /// A style without a name of its own.
    Style,
    /// A shape that is not a picture, in a text document.
    Drawing,
    /// A path that is not one straight line.
    Path,
    Comment,
    Reply,
    Resolved,
    /// The look of an empty paragraph and its end.
    ParagraphMark,
    CellWidth,
    /// An error that is entered and not calculated.
    ErrorValue,
    VeryHidden,
    NumberFormat,
    Transition,
    /// Slides that do not all go on in the same way when somebody clicks.
    AdvanceClick,
    Sections,
    ShowKind,
    ShowPages,
    ShowPause,
    ShowFlags,
    NotesSize,
    FirstNumber,
}

impl FormatLoss {
    /// The one name of this loss, as in `RightToLeft`, `ChartTitle` and `Reply`.
    pub fn name(self) -> String {
        match self {
            Self::Text(property) => format!("{property:?}"),
            Self::Chart(detail) => format!("Chart{detail:?}"),
            other => format!("{other:?}"),
        }
    }
}

/// Where a loss is, as far as the check knows it. A transaction adds the place of its operation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LossPlace {
    /// The chart, or the worksheet on which it is a drawing.
    pub object: Option<ObjectId>,
    /// Its place among the drawings of the worksheet.
    pub drawing: Option<u32>,
    /// The series of the chart.
    pub series: Option<u32>,
}

impl From<FormatLoss> for ModelError {
    fn from(loss: FormatLoss) -> Self {
        let place = LossPlace::default();
        Self::FormatLoss { loss, place }
    }
}

impl ModelError {
    pub fn chart_loss(object: ObjectId, drawing: Option<u32>, loss: ChartLoss) -> Self {
        Self::FormatLoss {
            loss: FormatLoss::Chart(loss.detail),
            place: LossPlace {
                object: Some(object),
                drawing,
                series: loss.series,
            },
        }
    }
}

/// Something that an edit states anew.
#[derive(Clone, Copy, Debug)]
pub enum NewContent<'a> {
    Text(&'a Format),
    Paragraph(&'a ParagraphFormat),
    PlainStyle,
    /// On this slide, or in the text of a document.
    Drawing(&'a Drawing, Option<SlideId>),
    Comment(&'a CommentTarget),
    Reply,
    Resolved,
    /// What a new cell takes over from a paragraph: the format of its mark and that it is a heading.
    Mark(&'a Format),
    CellHeading,
    /// The width that a cell wishes beside that of its columns.
    CellWidth,
    Value(&'a CellValue),
    Visibility(SheetVisibility),
    NumberFormat(&'a str),
    Transition(&'a SlideTransition),
    /// How the slides of the changed document go on, asked at the end of an edit.
    Clicks,
    Sections,
    Show(&'a ShowSetup),
    Slides(&'a SlideSetup),
}

/// Names what the format of a file cannot hold of new content in this document.
pub type FormatRule = fn(&Model, NewContent<'_>) -> Option<FormatLoss>;

impl Model {
    /// States what the file format refuses. A document without a file takes everything.
    pub fn limit_format(&mut self, rule: FormatRule) {
        self.format_rule = Some(rule);
    }

    /// Takes away what an empty paragraph in a new cell cannot hold of another paragraph's look.
    /// Nobody asked for that look, so the cell is made without it and not refused.
    pub fn fit_blank(
        &self,
        style: &mut Option<StyleId>,
        format: &mut ParagraphFormat,
        mark: &mut Format,
    ) -> Result<(), ModelError> {
        if self.admits(NewContent::Mark(mark)).is_err() {
            *mark = Format::default();
        }
        if self.admits(NewContent::CellHeading).is_err() {
            format.heading_level = None;
            let named = style.map(|id| self.named_style(id)).transpose()?.flatten();
            if named.is_some_and(|name| name.paragraph.heading_level.is_some()) {
                *style = None;
            }
        }
        Ok(())
    }

    /// Whether the format of the file can hold this.
    pub fn admits(&self, content: NewContent<'_>) -> Result<(), ModelError> {
        match self.format_rule.and_then(|rule| rule(self, content)) {
            Some(loss) => Err(loss.into()),
            None => Ok(()),
        }
    }
}

impl Transaction<'_> {
    pub(crate) fn admit_object(&self, object: &Object) -> Result<(), ModelError> {
        match object {
            Object::Drawing(drawing) => self.model().admits(NewContent::Drawing(drawing, None)),
            _ => Ok(()),
        }
    }

    /// A drawing of the file may stay what the format cannot write anew, but none becomes that.
    pub(crate) fn admit_replacement(
        &self,
        id: ObjectId,
        object: &Object,
    ) -> Result<(), ModelError> {
        let Object::Drawing(new) = object else {
            return Ok(());
        };
        let model = self.model();
        let slide = model.slide_of(id)?;
        let admitted = model.admits(NewContent::Drawing(new, slide));
        let known = matches!(model.object(id)?, Object::Drawing(old)
            if model.admits(NewContent::Drawing(old, slide)).is_err());
        if known { Ok(()) } else { admitted }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_loss_has_a_name_of_its_own() {
        let names: std::collections::BTreeSet<_> =
            FormatLoss::all().map(FormatLoss::name).collect();
        assert_eq!(names.len(), FormatLoss::all().count());
        assert!(names.contains("ChartStyle") && names.contains("Style"));
    }
}
