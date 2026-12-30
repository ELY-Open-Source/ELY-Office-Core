//! ECMA-376-1 §§17.4.55, 17.7.6 and ECMA-376-4 §§14.4.10–12.
use super::{Error, Result};
use crate::word::sections::{on, one};
use roxmltree::Node;

const ROW: u16 = 1;
const LAST_ROW: u16 = 2;
const COLUMN: u16 = 4;
const LAST_COLUMN: u16 = 8;
const ODD_COL: u16 = 16;
const EVEN_COL: u16 = 32;
const ODD_ROW: u16 = 64;
const EVEN_ROW: u16 = 128;
const NE: u16 = 256;
const NW: u16 = 512;
const SE: u16 = 1024;
const SW: u16 = 2048;
const ROWS: u16 = ROW | LAST_ROW | ODD_ROW | EVEN_ROW;
const COLUMNS: u16 = COLUMN | LAST_COLUMN | ODD_COL | EVEN_COL;
const CORNERS: u16 = NE | NW | SE | SW;

// MS-OI29500 §2.1.246: row bands precede column bands, then columns, rows and corners.
pub(super) const REGIONS: [(u16, &str); 12] = [
    (ODD_ROW, "band1Horz"),
    (EVEN_ROW, "band2Horz"),
    (ODD_COL, "band1Vert"),
    (EVEN_COL, "band2Vert"),
    (COLUMN, "firstCol"),
    (LAST_COLUMN, "lastCol"),
    (ROW, "firstRow"),
    (LAST_ROW, "lastRow"),
    (NW, "nwCell"),
    (NE, "neCell"),
    (SW, "swCell"),
    (SE, "seCell"),
];

fn flags(node: Node<'_, '_>, w: &str, names: &[&str]) -> Result<Option<u16>> {
    if node.children().any(|child| !crate::word::whitespace(child)) {
        return Err(Error::Unsupported);
    }
    let mut result = None;
    for attr in node.attributes() {
        if attr.namespace() != Some(w) {
            return Err(Error::Unsupported);
        }
        if attr.name() == "val" {
            continue;
        }
        let i = names
            .iter()
            .position(|&n| n == attr.name())
            .ok_or(Error::Unsupported)?;
        let value = on(Some(attr.value()), false)?;
        *result.get_or_insert(0) |= u16::from(value) << i;
    }
    Ok(result)
}

// cnfStyle records which parts of a conditional style apply at a row, cell or paragraph.
pub(super) fn mask(pr: Option<Node<'_, '_>>, w: &str) -> Result<Option<u16>> {
    let Some(pr) = pr else { return Ok(None) };
    let Some(node) = one(pr, w, "cnfStyle")? else {
        return Ok(None);
    };
    let names = [
        "firstRow",
        "lastRow",
        "firstColumn",
        "lastColumn",
        "oddVBand",
        "evenVBand",
        "oddHBand",
        "evenHBand",
        "firstRowLastColumn",
        "firstRowFirstColumn",
        "lastRowLastColumn",
        "lastRowFirstColumn",
    ];
    if let Some(value) = flags(node, w, &names)? {
        return Ok(Some(value));
    }
    let Some(raw) = node.attribute((w, "val")) else {
        return Ok(Some(0));
    };
    if raw.len() != 12 || !raw.bytes().all(|b| matches!(b, b'0' | b'1')) {
        return Err(Error::InvalidPackage);
    }
    let bits = raw
        .bytes()
        .enumerate()
        .fold(0, |n, (i, b)| n | (u16::from(b - b'0') << i));
    Ok(Some(bits))
}

pub(super) struct Look {
    enabled: u16,
    pub row_band: u32,
    pub column_band: u32,
    pub rows: u32,
    pub columns: u32,
}

impl Look {
    pub fn enabled(&self, bit: u16) -> bool {
        bit & self.enabled != 0
    }

    pub fn read(pr: Option<Node<'_, '_>>, w: &str, rows: u32, columns: u32) -> Result<Self> {
        let names = [
            "firstRow",
            "lastRow",
            "firstColumn",
            "lastColumn",
            "noHBand",
            "noVBand",
        ];
        let node = pr.map(|n| one(n, w, "tblLook")).transpose()?.flatten();
        // MS-OI29500 §2.1.160: omitted tblLook is 04A0. Explicit switches replace the legacy mask.
        let bits = if let Some(node) = node {
            if let Some(value) = flags(node, w, &names)? {
                value
            } else {
                let raw = node.attribute((w, "val")).unwrap_or("0000");
                if raw.len() != 4 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(Error::InvalidPackage);
                }
                u16::from_str_radix(raw, 16).map_err(|_| Error::InvalidPackage)? >> 5
            }
        } else {
            0x04a0 >> 5
        };
        let mut enabled = bits & (ROW | LAST_ROW | COLUMN | LAST_COLUMN);
        if bits & 16 == 0 {
            enabled |= ODD_ROW | EVEN_ROW;
        }
        if bits & 32 == 0 {
            enabled |= ODD_COL | EVEN_COL;
        }
        enabled |= corners(enabled);
        Ok(Self {
            enabled,
            row_band: 1,
            column_band: 1,
            rows,
            columns,
        })
    }

    pub fn row(&self, row: u32, provided: Option<u16>) -> u16 {
        let mut result = 0;
        if row == 0 {
            result |= self.enabled & ROW;
        }
        if row + 1 == self.rows {
            result |= self.enabled & LAST_ROW;
        }
        if result == 0 {
            let offset = row.saturating_sub(u32::from(self.enabled & ROW != 0));
            result |= if (offset / self.row_band).is_multiple_of(2) {
                ODD_ROW
            } else {
                EVEN_ROW
            };
        }
        provided.unwrap_or(result) & self.enabled & ROWS
    }

    pub fn cell(&self, row: u16, column: u32, end: u32, provided: Option<u16>) -> u16 {
        let mut result = row;
        if let Some(bits) = provided {
            return (bits | result) & self.enabled;
        }
        if column == 0 {
            result |= self.enabled & COLUMN;
        }
        if end == self.columns {
            result |= self.enabled & LAST_COLUMN;
        }
        if result & COLUMNS == 0 {
            let offset = column.saturating_sub(u32::from(self.enabled & COLUMN != 0));
            result |= if (offset / self.column_band).is_multiple_of(2) {
                ODD_COL
            } else {
                EVEN_COL
            };
        }
        (result | corners(result)) & self.enabled
    }

    pub fn paragraph(&self, cell: u16, provided: Option<u16>) -> u16 {
        provided.unwrap_or(cell) & self.enabled
    }

    pub fn edges(&self, region: u16, row: u32, column: u32, end: u32) -> [usize; 4] {
        let mut outside = [
            row == 0,
            end == self.columns,
            row + 1 == self.rows,
            column == 0,
        ];
        if region & CORNERS != 0 {
            outside.fill(true);
        } else if region & ROWS != 0 {
            let offset = row.saturating_sub(u32::from(self.enabled & ROW != 0));
            let single = region & (ROW | LAST_ROW) != 0;
            outside[0] |= single || offset.is_multiple_of(self.row_band);
            outside[2] |= single
                || (offset + 1).is_multiple_of(self.row_band)
                || (self.enabled & LAST_ROW != 0 && row + 1 == self.rows - 1);
        } else if region & COLUMNS != 0 {
            let start = u32::from(self.enabled & COLUMN != 0);
            let single = region & (COLUMN | LAST_COLUMN) != 0;
            outside[3] |= single
                || column
                    .saturating_sub(start)
                    .is_multiple_of(self.column_band);
            outside[1] |= single
                || end.saturating_sub(start).is_multiple_of(self.column_band)
                || (self.enabled & LAST_COLUMN != 0 && end == self.columns - 1);
        }
        std::array::from_fn(|i| if outside[i] { i } else { 4 + i % 2 })
    }
}

fn corners(bits: u16) -> u16 {
    let mut result = 0;
    for (pair, corner) in [
        (ROW | COLUMN, NW),
        (ROW | LAST_COLUMN, NE),
        (LAST_ROW | COLUMN, SW),
        (LAST_ROW | LAST_COLUMN, SE),
    ] {
        if bits & pair == pair {
            result |= corner;
        }
    }
    result
}
