//! Slicers and timelines above the cells. They own no selection: the filter of their table or of their
//! pivot tables is the only one.
use std::collections::BTreeMap;
use std::sync::Arc;

use super::{PivotItem, PivotTable, SheetGraphic};
use crate::{Model, Object, ObjectId, Transaction};

/// One field of pivot tables that share their source.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PivotSource {
    /// Worksheet and name of every pivot table.
    pub pivots: Vec<(ObjectId, String)>,
    /// The header of the source column.
    pub field: String,
    /// Set when the last pivot table is gone. Until then the pivot tables hold the choice.
    pub rest: Option<Arc<PivotRest>>,
    /// The items as a slicer has shown them last. Excel sorts them anew only after certain actions.
    /// None sorts them now.
    pub order: Option<Arc<Vec<PivotItem>>>,
}

/// What a slicer or timeline goes on with after its pivot tables are deleted with their worksheets.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PivotRest {
    /// Every value of the field, and whether it is chosen.
    pub items: Vec<(PivotItem, bool)>,
    /// The chosen days of a timeline. None is all time.
    pub days: Option<[i32; 2]>,
    /// The first and last day of a date field.
    pub bounds: Option<[i32; 2]>,
    /// The number format of the items.
    pub format: String,
    /// The last pivot table as it was. None when a file has the object without one.
    pub report: Option<Arc<PivotTable>>,
}

/// Where the items of a slicer come from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SlicerSource {
    /// Ids of a structured table and of its column, which may lie on another worksheet.
    Table {
        table: u32,
        column: u32,
    },
    Pivots(PivotSource),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimelineLevel {
    Years,
    Quarters,
    Months,
    Days,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Timeline {
    /// Unique among the slicers and timelines of the workbook.
    pub name: String,
    /// Objects that share a cache show the same choice. A defined name reserves it.
    pub cache: String,
    pub source: PivotSource,
    pub caption: String,
    /// The caption is shown.
    pub header: bool,
    /// The chosen time is shown as text.
    pub label: bool,
    /// The level is shown.
    pub scale: bool,
    pub scrollbar: bool,
    pub level: TimelineLevel,
    /// Day serial at the left edge. None starts with the first year.
    pub first: Option<i32>,
    /// The name of a style for timelines.
    pub style: String,
}

impl Timeline {
    /// The style of new timelines.
    pub const STYLE: &str = "TimeSlicerStyleLight1";
}

/// What a slicer does with items that every row with them loses to the other filters.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SlicerMarks {
    /// Dimmed and behind the other items.
    #[default]
    Last,
    Dimmed,
    /// Shown like all others.
    None,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Slicer {
    /// Unique among the slicers and timelines of the workbook.
    pub name: String,
    /// Objects that share a cache show the same choice. A defined name reserves it.
    pub cache: String,
    pub source: SlicerSource,
    pub caption: String,
    /// The caption is shown.
    pub header: bool,
    pub columns: u32,
    pub row_emu: u64,
    /// Items scrolled out above the first visible one.
    pub first: u32,
    pub descending: bool,
    /// Names of days and months stand in the order of the calendar.
    pub calendar: bool,
    pub marks: SlicerMarks,
    /// The name of a table style for slicers.
    pub style: String,
}

/// How a style paints one part of a slicer. What it leaves out is not painted.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SlicerFace {
    /// At the top and at the bottom.
    pub fill: Option<[[u8; 3]; 2]>,
    /// Around the part, or below the header. The width is in EMUs.
    pub line: Option<([u8; 3], u32)>,
    pub text: Option<[u8; 3]>,
    /// None when the part leaves it to the whole object.
    pub bold: Option<bool>,
    pub italic: Option<bool>,
}

impl SlicerFace {
    /// The same part with the font of the whole object where it has none of its own.
    pub fn within(&self, whole: &Self) -> Self {
        Self {
            text: self.text.or(whole.text),
            bold: self.bold.or(whole.bold),
            italic: self.italic.or(whole.italic),
            ..*self
        }
    }
}

/// A slicer style.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SlicerLook {
    pub whole: SlicerFace,
    pub header: SlicerFace,
    /// Chosen items with data and without, then other items with data and without.
    pub items: [SlicerFace; 4],
    /// The same items under the pointer.
    pub hovered: [SlicerFace; 4],
}

/// A timeline style.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TimelineLook {
    pub whole: SlicerFace,
    pub header: SlicerFace,
    /// The text of the chosen time.
    pub selection: SlicerFace,
    /// The name of the level, such as months.
    pub level: SlicerFace,
    /// The years above the periods.
    pub headings: SlicerFace,
    pub periods: SlicerFace,
    pub chosen: SlicerFace,
    pub other: SlicerFace,
    /// Behind and between the chosen periods.
    pub between: SlicerFace,
}

impl Model {
    /// A timeline style of the workbook itself.
    pub fn timeline_look(&self, name: &str) -> Option<&TimelineLook> {
        self.timeline_looks.as_ref()?.get(name)
    }

    pub fn set_timeline_looks(&mut self, looks: BTreeMap<String, TimelineLook>) {
        self.timeline_looks = (!looks.is_empty()).then(|| Arc::new(looks));
    }

    /// A slicer style of the workbook itself.
    pub fn slicer_look(&self, name: &str) -> Option<&SlicerLook> {
        self.slicer_looks.as_ref()?.get(name)
    }

    pub fn set_slicer_looks(&mut self, looks: BTreeMap<String, SlicerLook>) {
        self.slicer_looks = (!looks.is_empty()).then(|| Arc::new(looks));
    }

    /// The items without data in the slicers of a cache over pivot tables. Excel keeps this state and
    /// looks again only after certain actions. None if nobody has looked yet.
    pub fn slicer_gaps(&self, cache: &str) -> Option<&[PivotItem]> {
        self.slicer_gaps
            .get(&cache.to_uppercase())
            .map(AsRef::as_ref)
    }

    pub fn set_slicer_gaps(&mut self, cache: &str, items: Vec<PivotItem>) {
        self.slicer_gaps.insert(cache.to_uppercase(), items.into());
    }

    /// The worksheets with slicers whose items without data differ.
    pub(crate) fn changed_gaps<'a>(
        &'a self,
        other: &'a Self,
    ) -> impl Iterator<Item = ObjectId> + 'a {
        let same =
            self.slicer_gaps.ptr_eq(&other.slicer_gaps) || self.slicer_gaps == other.slicer_gaps;
        let shows =
            move |id: &&ObjectId| match self.objects.get(id).map(|entry| entry.object.as_ref()) {
                Some(Object::Table(table)) => table.drawings().iter().any(|drawing| {
                    matches!(&drawing.graphic, SheetGraphic::Slicer(slicer)
                    if self.slicer_gaps(&slicer.cache) != other.slicer_gaps(&slicer.cache))
                }),
                _ => false,
            };
        self.order
            .iter()
            .filter(move |_| !same)
            .filter(shows)
            .copied()
    }
}

impl Transaction<'_> {
    pub fn set_slicer_gaps(&mut self, cache: &str, items: Vec<PivotItem>) {
        self.0.set_slicer_gaps(cache, items);
    }
}

impl Slicer {
    /// The style of new slicers.
    pub const STYLE: &str = "SlicerStyleLight1";
    /// The limits of Excel: 20,000 columns, and rows up to 31,680 twips high.
    pub const MAX_COLUMNS: u32 = 20_000;
    pub const MAX_ROW: u64 = 31_680 * 635;
    /// The height of the rows of a new slicer.
    pub const ROW: u64 = 230_716;

    pub(super) fn is_valid(&self) -> bool {
        (1..=Self::MAX_COLUMNS).contains(&self.columns)
            && (1..=Self::MAX_ROW).contains(&self.row_emu)
    }
}
