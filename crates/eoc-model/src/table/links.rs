//! Hyperlinks of a worksheet and the cells that they cover.
use std::ops::Range;
use std::sync::Arc;

use super::{Table, TableError};
use crate::ObjectId;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SheetLink {
    pub rows: Range<u32>,
    pub columns: Range<u32>,
    /// An address outside the workbook, as the file states it.
    pub address: Option<Arc<str>>,
    /// A place in the workbook or below the address. Excel leaves it as it is when cells move or sheets get new names.
    pub location: Option<Arc<str>>,
    pub tooltip: Option<Arc<str>>,
    pub display: Option<Arc<str>>,
    /// The worksheet of the source file that holds it and its index there.
    pub origin: Option<(ObjectId, u32)>,
}

impl SheetLink {
    pub(super) fn bytes(&self) -> usize {
        let texts = [&self.address, &self.location, &self.tooltip, &self.display];
        let texts = texts.into_iter().flatten().map(|text| text.len());
        size_of::<Self>() + texts.sum::<usize>()
    }
}

impl Table {
    pub fn links(&self) -> &[SheetLink] {
        self.links.as_deref().unwrap_or_default()
    }

    pub fn set_links(&mut self, links: Vec<SheetLink>) -> Result<(), TableError> {
        if links.iter().any(|link| {
            link.rows.is_empty()
                || link.columns.is_empty()
                || link.rows.end > self.rows
                || link.columns.end > self.columns
        }) {
            return Err(TableError::InvalidLayout);
        }
        self.links = (!links.is_empty()).then(|| Arc::from(links));
        Ok(())
    }

    /// The part of a copied worksheet repeats the links of its source in the same order.
    pub(crate) fn rebind_links(&mut self, old: ObjectId, copy: ObjectId) {
        let Some(links) = &mut self.links else {
            return;
        };
        for link in Arc::make_mut(links) {
            if let Some((sheet, _)) = &mut link.origin
                && *sheet == old
            {
                *sheet = copy;
            }
        }
    }
}
