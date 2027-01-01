//! Long lists in bounded blocks. Each block repeats the part's own opening tags, so prefixes, defaults and parents match the whole part.
use std::borrow::Cow;
use std::ops::Range;

use eoc_model::memory::{self, Category, Charge};
use quick_xml::events::{BytesStart, Event};
use roxmltree::{Document, Node};

use super::Edits;
use crate::{Error, Result};

const BLOCK_BYTES: usize = 256 * 1024;
const LAST_ROW: u32 = 1_048_576;

/// The element whose children are read in blocks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum List {
    /// The sheetData child of a worksheet.
    Rows,
    /// The root element itself.
    Root,
}

/// A part name and the distance from a parsed block to its place in the part.
#[derive(Clone, Copy)]
pub(crate) struct Place<'a> {
    pub part: &'a str,
    shift: usize,
}

impl<'a> From<&'a str> for Place<'a> {
    fn from(part: &'a str) -> Self {
        Self { part, shift: 0 }
    }
}

impl Place<'_> {
    pub fn bytes(self, node: Node<'_, '_>) -> Range<usize> {
        self.range(node.range())
    }

    pub fn range(self, range: Range<usize>) -> Range<usize> {
        range.start + self.shift..range.end + self.shift
    }
}

/// A formula tag that names the cells it fills.
pub(crate) struct Filled {
    pub cells: String,
    pub shared: Option<u32>,
}

/// One block of rows. New rows below `end` belong to it. Zero leaves them to the next block.
#[derive(Clone, Copy)]
pub(crate) struct Rows<'a, 'i> {
    pub sheet: Node<'a, 'i>,
    pub first: u32,
    pub end: u32,
}

#[derive(Clone, Copy)]
struct Cut {
    at: usize,
    row: u32,
}

struct Split {
    items: Range<usize>,
    cuts: Vec<Cut>,
    closing: String,
    /// Every item is a numbered row, so a block can be skipped by its row numbers.
    numbered: bool,
    filled: Vec<Filled>,
}

pub(crate) struct Blocks<'t> {
    source: &'t str,
    list: List,
    depth: usize,
    nodes: usize,
    split: Option<Split>,
}

struct Scan {
    list: List,
    lists: usize,
    inside: bool,
    nodes: usize,
    items: Range<usize>,
    cuts: Vec<Cut>,
    list_end: Range<usize>,
    root_end: Range<usize>,
    numbered: bool,
    filled: Vec<Filled>,
}

fn number(tag: &BytesStart<'_>, key: &str) -> Option<u32> {
    let value = tag.try_get_attribute(key).ok()??.value;
    let digits = !value.is_empty() && value.iter().all(u8::is_ascii_digit);
    digits.then(|| std::str::from_utf8(&value).ok()?.parse().ok())?
}

impl Scan {
    fn open(&mut self, depth: usize, at: &Range<usize>, tag: &BytesStart<'_>, empty: bool) {
        // An element can bring one text node inside and one after it.
        self.nodes += 3;
        let level = usize::from(self.list == List::Rows);
        if depth == level && (level == 0 || tag.local_name().as_ref() == b"sheetData") {
            self.lists += 1;
            if !empty {
                self.inside = true;
                self.items.start = at.end;
            }
        } else if self.inside && depth == level + 1 {
            let mut row = 0;
            if self.list == List::Rows {
                let index = number(tag, "r").filter(|r| (1..=LAST_ROW).contains(r));
                self.numbered &= tag.local_name().as_ref() == b"row" && index.is_some();
                row = index.map_or(0, |r| r - 1);
            }
            if self.cuts.is_empty() {
                self.cuts.push(Cut {
                    at: self.items.start,
                    row,
                });
            } else if self
                .cuts
                .last()
                .is_some_and(|cut| at.start - cut.at >= BLOCK_BYTES)
            {
                self.cuts.push(Cut { at: at.start, row });
            }
        } else if self.inside && self.list == List::Rows {
            match tag.local_name().as_ref() {
                b"AlternateContent" => self.numbered = false,
                b"f" if tag.len() > 5 => self.fill(tag),
                _ => {}
            }
        }
    }

    fn fill(&mut self, tag: &BytesStart<'_>) {
        if let Ok(Some(cells)) = tag.try_get_attribute("ref") {
            let shared = tag
                .try_get_attribute("t")
                .is_ok_and(|t| t.is_some_and(|t| t.value.as_ref() == b"shared"));
            self.filled.push(Filled {
                cells: String::from_utf8_lossy(&cells.value).into_owned(),
                shared: shared.then(|| number(tag, "si")).flatten(),
            });
        }
    }

    fn visit(&mut self, depth: usize, at: Range<usize>, event: &Event<'_>) {
        let level = usize::from(self.list == List::Rows);
        match event {
            Event::Start(tag) => self.open(depth, &at, tag, false),
            Event::Empty(tag) => self.open(depth, &at, tag, true),
            Event::End(_) => {
                if depth == level && self.inside {
                    self.inside = false;
                    self.items.end = at.start;
                    self.list_end = at.clone();
                }
                if depth == 0 {
                    self.root_end = at;
                }
            }
            _ => {}
        }
    }
}

impl<'t> Blocks<'t> {
    pub fn split(source: &'t str, list: List) -> Result<Self> {
        crate::stream::pause()?;
        let mut scan = Scan {
            list,
            lists: 0,
            inside: false,
            nodes: 1,
            items: 0..0,
            cuts: Vec::new(),
            list_end: 0..0,
            root_end: 0..0,
            numbered: list == List::Rows,
            filled: Vec::new(),
        };
        let depth = super::scan(source, |depth, at, event| scan.visit(depth, at, event))?;
        let split = (scan.lists == 1 && scan.cuts.len() > 1)
            .then(|| -> Result<_> {
                let tag = |range: Range<usize>| source.get(range).ok_or(Error::InvalidXml);
                let mut closing = tag(scan.list_end)?.to_owned();
                if list == List::Rows {
                    closing.push_str(tag(scan.root_end)?);
                }
                Ok(Split {
                    closing,
                    items: scan.items,
                    cuts: scan.cuts,
                    numbered: scan.numbered,
                    filled: scan.filled,
                })
            })
            .transpose()?;
        Ok(Self {
            source,
            list,
            depth,
            nodes: scan.nodes,
            split,
        })
    }

    pub fn is_split(&self) -> bool {
        self.split.is_some()
    }

    /// Alternate content inside rows is kept in step by comparing whole trees. False when the part is too large for that, even before an edit adds to it.
    pub fn rewritable(&self) -> bool {
        super::leaves_room(self.source, self.nodes) || !self.items().contains("AlternateContent")
    }

    /// Formula ranges of a split part whose rows are all numbered.
    pub fn filled(&self) -> Option<&[Filled]> {
        let split = self.split.as_ref()?;
        split.numbered.then_some(&split.filled)
    }

    pub fn items(&self) -> &'t str {
        self.split
            .as_ref()
            .map_or("", |split| &self.source[split.items.clone()])
    }

    /// The part without its items when they are read in blocks.
    pub fn frame(&self) -> Cow<'t, str> {
        match &self.split {
            None => Cow::Borrowed(self.source),
            Some(split) => Cow::Owned(
                [
                    &self.source[..split.items.start],
                    &self.source[split.items.end..],
                ]
                .concat(),
            ),
        }
    }

    pub fn parse<'i>(&self, text: &'i str) -> Result<Document<'i>> {
        super::tree(text, self.depth)
    }

    /// Moves edits of the frame to their places in the part.
    pub fn frame_edits(&self, mut edits: Edits) -> Edits {
        for (range, _) in &mut edits.0 {
            *range = self.frame_range(range.clone());
        }
        edits
    }

    /// The place in the part of a range of the frame.
    pub fn frame_range(&self, range: Range<usize>) -> Range<usize> {
        let place = |at: usize| match &self.split {
            Some(split) if at >= split.items.start => at + split.items.len(),
            _ => at,
        };
        place(range.start)..place(range.end)
    }

    /// The element whose children are read in blocks.
    pub fn list<'a, 'i>(&self, root: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
        match self.list {
            List::Root => Ok(root),
            List::Rows => root
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "sheetData")
                .ok_or(Error::InvalidXml),
        }
    }

    fn text(
        &self,
        split: &Split,
        index: usize,
        (text, room): (&mut String, &mut Charge),
    ) -> Result<usize> {
        crate::stream::checkpoint()?;
        let head = &self.source[..split.items.start];
        let start = split.cuts[index].at;
        let end = split
            .cuts
            .get(index + 1)
            .map_or(split.items.end, |cut| cut.at);
        text.clear();
        let size = head.len() + end - start + split.closing.len();
        if size > text.capacity() {
            room.merge(memory::reserve(
                Category::Scratch,
                (size - text.capacity()) as u64,
            )?);
            text.try_reserve_exact(size).map_err(|_| Error::Limit)?;
        }
        text.push_str(head);
        text.push_str(&self.source[start..end]);
        text.push_str(&split.closing);
        Ok(start - head.len())
    }

    /// Calls read with each block's root, its first row and its place. Read returns the next row.
    pub fn visit(
        &self,
        part: &str,
        frame: Node<'_, '_>,
        mut read: impl FnMut(Node<'_, '_>, u32, Place<'_>) -> Result<u32>,
    ) -> Result<()> {
        let Some(split) = &self.split else {
            read(frame, 0, part.into())?;
            return Ok(());
        };
        let mut text = String::new();
        let mut room = Charge::default();
        let mut row = 0;
        for index in 0..split.cuts.len() {
            let shift = self.text(split, index, (&mut text, &mut room))?;
            let doc = self.parse(&text)?;
            row = read(doc.root_element(), row, Place { part, shift })?;
        }
        Ok(())
    }

    /// Edits the blocks whose rows are touched. The other blocks are neither parsed nor changed. Edit returns the next row.
    pub fn edit(
        &self,
        frame: Node<'_, '_>,
        edits: &mut Edits,
        mut touched: impl FnMut(Range<u32>) -> bool,
        mut edit: impl FnMut(Rows<'_, '_>, &mut Edits) -> Result<u32>,
    ) -> Result<()> {
        let Some(split) = &self.split else {
            let rows = Rows {
                sheet: frame,
                first: 0,
                end: LAST_ROW,
            };
            edit(rows, edits)?;
            return Ok(());
        };
        let mut text = String::new();
        let mut room = Charge::default();
        let mut row = 0;
        for (index, cut) in split.cuts.iter().enumerate() {
            let next = split.cuts.get(index + 1);
            let end = match next {
                None => LAST_ROW,
                Some(next) if split.numbered => next.row,
                Some(_) => 0,
            };
            if split.numbered {
                row = if index == 0 { 0 } else { cut.row };
                if !touched(row..end) {
                    continue;
                }
            }
            let shift = self.text(split, index, (&mut text, &mut room))?;
            let doc = self.parse(&text)?;
            let rows = Rows {
                sheet: doc.root_element(),
                first: row,
                end,
            };
            let mut local = Edits::default();
            row = edit(rows, &mut local)?;
            edits.0.extend(local.0.into_iter().map(|(range, value)| {
                let range = range.start + shift..range.end + shift;
                (range, value)
            }));
        }
        Ok(())
    }
}

/// Rewrites everything but the rows of a worksheet. A pass that needs the rows must not use this.
pub(crate) fn in_frame(
    source: String,
    edit: impl FnOnce(String) -> Result<String>,
) -> Result<String> {
    let blocks = Blocks::split(&source, List::Rows)?;
    if blocks.is_split() {
        let frame = edit(blocks.frame().into_owned())?;
        return join(&frame, blocks.items());
    }
    drop(blocks);
    edit(source)
}

/// Puts the items of a split part back into its edited frame.
pub(super) fn join(frame: &str, items: &str) -> Result<String> {
    let mut at = None;
    super::scan(frame, |depth, range, event| {
        if depth == 1
            && matches!(event, Event::Start(tag) if tag.local_name().as_ref() == b"sheetData")
        {
            at = Some(range.end);
        }
    })?;
    let at = at.ok_or(Error::Unrepresentable)?;
    let mut out = String::new();
    out.try_reserve_exact(frame.len() + items.len())
        .map_err(|_| Error::Limit)?;
    out.push_str(&frame[..at]);
    out.push_str(items);
    out.push_str(&frame[at..]);
    Ok(out)
}
