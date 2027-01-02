//! Form controls and embedded controls above the cells.
use crate::{CellAddress, CellRange, Format};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CheckState {
    #[default]
    Off,
    On,
    Mixed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BarKind {
    Horizontal,
    Vertical,
    /// Two arrows without a track.
    Spinner,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ControlKind {
    Button,
    Label,
    /// Groups the option buttons whose first corner lies inside it.
    GroupBox,
    CheckBox(CheckState),
    OptionButton {
        /// Starts a group. Its linked cell holds the number of the chosen button.
        first: bool,
        on: bool,
    },
    List {
        /// The cells that hold the entries.
        items: Option<CellRange>,
        /// Chosen entries, counted from one in ascending order.
        chosen: Vec<u32>,
        multiple: bool,
        /// Entries scrolled out above the first visible one.
        top: u32,
        /// Entries shown by an open combo box. None is a list box.
        drop: Option<u32>,
    },
    Bar {
        kind: BarKind,
        value: i32,
        min: i32,
        max: i32,
        step: i32,
        page: i32,
    },
    /// ActiveX or another embedded object that EOC keeps and never runs.
    Embedded {
        items: Option<CellRange>,
    },
    /// Kept, but EOC cannot move it. `bound` tells that it names cells.
    Unknown {
        bound: bool,
    },
}

/// A linked cell owns the state. The state kept here only counts without one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Control {
    /// Number of the shape in the source file, unique within its worksheet.
    pub shape: u32,
    pub kind: ControlKind,
    pub caption: String,
    /// Font of the caption.
    pub font: Format,
    pub link: Option<CellAddress>,
    /// The linked cell was deleted. Excel keeps a broken reference in its place.
    pub broken_link: bool,
    /// Never run by EOC. The host decides what to do with the name.
    pub macro_name: Option<String>,
}

impl Control {
    pub fn items(&self) -> Option<CellRange> {
        match &self.kind {
            ControlKind::List { items, .. } | ControlKind::Embedded { items } => *items,
            _ => None,
        }
    }

    pub fn items_mut(&mut self) -> Option<&mut Option<CellRange>> {
        match &mut self.kind {
            ControlKind::List { items, .. } | ControlKind::Embedded { items } => Some(items),
            _ => None,
        }
    }

    pub(super) fn is_valid(&self) -> bool {
        match &self.kind {
            ControlKind::List {
                chosen, multiple, ..
            } => {
                chosen.first() != Some(&0)
                    && chosen.is_sorted_by(|a, b| a < b)
                    && (*multiple || chosen.len() <= 1)
            }
            ControlKind::Bar { min, max, .. } => min <= max,
            _ => true,
        }
    }

    pub(super) fn bytes(&self) -> usize {
        let chosen = match &self.kind {
            ControlKind::List { chosen, .. } => size_of_val(chosen.as_slice()),
            _ => 0,
        };
        size_of::<Self>()
            + self.caption.len()
            + self.font.font_family.as_ref().map_or(0, String::len)
            + self.macro_name.as_ref().map_or(0, String::len)
            + chosen
    }
}
