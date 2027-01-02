//! Finds content markup that the readers leave out of the model.

use std::iter::Peekable;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    EMU_PER_PT, EMU_PER_TWIP, Model, ObjectId, ReferenceKind, RunningPages, StoryId, UnreadContent,
    UnreadKind, UnreadPlace,
};
use roxmltree::Node;

use super::{Inline, equations, references, visible, wrapper};
use crate::{Result, xml};

pub(super) struct Found {
    pub kind: UnreadKind,
    pub bytes: Range<usize>,
    size: [i64; 2],
    flows: bool,
}

impl Found {
    /// Something that the text makes no room for.
    pub(super) fn unplaced(kind: UnreadKind, bytes: Range<usize>) -> Self {
        Self {
            kind,
            bytes,
            size: [0; 2],
            flows: false,
        }
    }
}

fn shape(node: Node<'_, '_>) -> UnreadKind {
    // Shapes often carry an empty text box, which loses nothing.
    let texts = node.descendants().any(|n| match n.tag_name().name() {
        "t" => n.text().is_some_and(|s| !s.trim().is_empty()),
        "sym" => true,
        _ => false,
    });
    node.descendants()
        .filter(Node::is_element)
        .find_map(|n| match n.tag_name().name() {
            "txbx" | "textbox" if texts => Some(UnreadKind::TextBox),
            "OLEObject" => Some(UnreadKind::Embedded),
            "chart" => Some(UnreadKind::Chart),
            _ => None,
        })
        .unwrap_or(UnreadKind::Drawing)
}

fn points(style: &str, key: &str) -> Option<i64> {
    let value = style
        .split(';')
        .filter_map(|item| item.split_once(':'))
        .find(|(name, _)| name.trim() == key)?
        .1
        .trim();
    let (number, unit) = value.split_at(value.find(|c: char| c.is_ascii_alphabetic())?);
    let scale = match unit {
        "pt" => 1.,
        "in" => 72.,
        "cm" => 72. / 2.54,
        "mm" => 72. / 25.4,
        "px" => 0.75,
        _ => return None,
    };
    let value = number.trim().parse::<f64>().ok()? * scale * EMU_PER_PT as f64;
    (0. ..1e9).contains(&value).then_some(value as i64)
}

/// Width, height and whether the text makes room for the object.
fn extent(node: Node<'_, '_>, w: &str) -> ([i64; 2], bool) {
    let side = |node: Node<'_, '_>, name| {
        let value = node.attribute(name)?.trim().parse::<i64>().ok()?;
        (0..1_000_000_000).contains(&value).then_some(value)
    };
    for item in node.descendants().filter(Node::is_element) {
        if matches!(item.tag_name().name(), "inline" | "anchor") && !item.has_tag_name((w, "p")) {
            let size = item
                .children()
                .find(|n| n.tag_name().name() == "extent")
                .map_or([0; 2], |n| {
                    ["cx", "cy"].map(|name| side(n, name).unwrap_or(0))
                });
            let flows = item.tag_name().name() == "inline"
                || item
                    .children()
                    .any(|n| n.tag_name().name() == "wrapTopAndBottom");
            return (size, flows);
        }
        if let Some(style) = item.attribute("style").filter(|s| s.contains("height")) {
            let size = ["width", "height"].map(|key| points(style, key).unwrap_or(0));
            return (size, !style.contains("absolute"));
        }
    }
    (
        ["dxaOrig", "dyaOrig"].map(|name| twips(node, w, name)),
        true,
    )
}

fn named<'a, 'i>(node: Node<'a, 'i>, w: &str, name: &str) -> impl Iterator<Item = Node<'a, 'i>> {
    xml::children(node).filter(move |n| n.has_tag_name((w, name)))
}

fn twips(node: Node<'_, '_>, w: &str, name: &str) -> i64 {
    let value = node
        .attribute((w, name))
        .and_then(|s| s.parse::<i64>().ok());
    value.filter(|v| (0..100_000).contains(v)).unwrap_or(0) * EMU_PER_TWIP
}

fn table(node: Node<'_, '_>, w: &str, line: i64) -> Found {
    let width = named(node, w, "tblGrid")
        .flat_map(|grid| named(grid, w, "gridCol"))
        .map(|column| twips(column, w, "w"))
        .sum();
    let height = named(node, w, "tr")
        .map(|row| {
            let stored = named(row, w, "trPr")
                .flat_map(|pr| named(pr, w, "trHeight"))
                .map(|n| twips(n, w, "val"))
                .max();
            let lines = named(row, w, "tc")
                .map(|cell| {
                    cell.descendants()
                        .filter(|n| n.has_tag_name((w, "p")))
                        .count()
                })
                .max();
            stored
                .unwrap_or(0)
                .max(line * lines.unwrap_or(1).max(1) as i64)
        })
        .sum();
    Found {
        kind: UnreadKind::Table,
        bytes: node.range(),
        size: [width, height],
        flows: true,
    }
}

/// Content of a branch for an extension that no reader knows, when the chosen branch shows nothing instead.
fn missing<'a, 'i>(node: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    if !wrapper(node) || node.tag_name().name() != "AlternateContent" || !xml::selected(node) {
        return None;
    }
    let content = || {
        node.descendants().filter(|n| {
            matches!(
                n.tag_name().name(),
                "drawing"
                    | "pict"
                    | "object"
                    | "control"
                    | "contentPart"
                    | "t"
                    | "sym"
                    | "ruby"
                    | "tbl"
                    | "oMath"
            )
        })
    };
    if content().any(xml::selected) {
        return None;
    }
    content().next()
}

fn alternate(node: Node<'_, '_>, content: Node<'_, '_>, w: &str) -> Found {
    let kind = match content.tag_name().name() {
        "t" | "sym" | "ruby" => UnreadKind::Text,
        "tbl" => UnreadKind::Table,
        "oMath" => UnreadKind::Equation,
        "object" | "control" | "contentPart" => UnreadKind::Embedded,
        _ => shape(content),
    };
    let drawn = !matches!(
        kind,
        UnreadKind::Text | UnreadKind::Table | UnreadKind::Equation
    );
    let (size, flows) = if drawn {
        extent(content, w)
    } else {
        ([0; 2], false)
    };
    Found {
        kind,
        bytes: node.range(),
        size,
        flows,
    }
}

/// Whether a table has content between its paragraphs that its reader would pass over.
pub(super) fn hides(table: Node<'_, '_>, w: &str) -> bool {
    table.descendants().any(|n| {
        missing(n).is_some()
            && !n
                .ancestors()
                .take_while(|a| *a != table)
                .any(|a| a.has_tag_name((w, "p")))
    })
}

/// Outermost content below `root` that `collect` and the object readers pass over.
pub(super) fn scan(
    root: Node<'_, '_>,
    w: &str,
    line: i64,
    known: impl Fn(Node<'_, '_>) -> bool,
) -> Result<Vec<Found>> {
    let mut found = Vec::new();
    let mut skip = 0;
    for node in root.descendants().skip(1) {
        if !node.is_element() || node.range().start < skip {
            continue;
        }
        if wrapper(node) {
            if let Some(content) = missing(node) {
                skip = node.range().end;
                found.push(alternate(node, content, w));
            }
            continue;
        }
        if known(node) {
            skip = node.range().end;
            continue;
        }
        let kind = if equations::is_math(node) {
            UnreadKind::Equation
        } else if node.tag_name().namespace() != Some(w) {
            continue;
        } else {
            match node.tag_name().name() {
                "pPr" | "rPr" | "sdtPr" | "sdtEndPr" | "del" | "moveFrom" => {
                    skip = node.range().end;
                    continue;
                }
                "tbl" => UnreadKind::Table,
                "drawing" | "pict" => shape(node),
                "object" | "control" | "contentPart" => UnreadKind::Embedded,
                "altChunk" | "subDoc" => UnreadKind::Block,
                "ruby" | "sym" | "pgNum" | "dayShort" | "dayLong" | "monthShort" | "monthLong"
                | "yearShort" | "yearLong" => UnreadKind::Text,
                "t" if !references::citation(node, w)?
                    && !node
                        .ancestors()
                        .skip(1)
                        .take_while(|n| *n != root)
                        .all(|n| {
                            visible(n, w) || n.has_tag_name((w, "r")) || n.has_tag_name((w, "p"))
                        }) =>
                {
                    UnreadKind::Text
                }
                _ => continue,
            }
        };
        // This looks at every ancestor, so only what would be reported is checked.
        if !xml::selected(node) {
            continue;
        }
        skip = node.range().end;
        if kind == UnreadKind::Table {
            found.push(table(node, w, line));
            continue;
        }
        let text = matches!(kind, UnreadKind::Text | UnreadKind::Equation);
        let (size, flows) = if text {
            ([0; 2], false)
        } else {
            extent(node, w)
        };
        found.push(Found {
            kind,
            bytes: node.range(),
            size,
            flows,
        });
    }
    Ok(found)
}

/// Estimates the height of a text line from the default font size.
pub(super) fn line_height(model: &Model) -> i64 {
    let size = model.default_format().font_size_hundredths_pt;
    size.map_or(1000, |v| i64::from(v.get())) * EMU_PER_PT / 100 * 6 / 5
}

pub(super) struct Recorder<'a, 'i> {
    part: Arc<str>,
    /// Where blocks of a header or footer are named. Those of the body are named behind the block before them.
    at: Option<UnreadPlace>,
    /// Branches without a known one between the blocks of the body.
    gaps: Peekable<std::vec::IntoIter<(Node<'a, 'i>, Node<'a, 'i>)>>,
}

impl<'a, 'i> Recorder<'a, 'i> {
    pub(super) fn new(part: &str) -> Self {
        Self {
            part: part.into(),
            at: None,
            gaps: Vec::new().into_iter().peekable(),
        }
    }

    pub(super) fn story(part: &str, story: StoryId) -> Self {
        let at = match story {
            StoryId::Header {
                section,
                footer,
                pages,
            } => Some(UnreadPlace::Running {
                section,
                footer,
                pages,
            }),
            StoryId::Cell(_) | StoryId::Box(_) => None,
        };
        Self {
            at,
            ..Self::new(part)
        }
    }

    fn place(&self, model: &Model) -> UnreadPlace {
        let after = || UnreadPlace::After(model.block_before(model.order().len()));
        self.at.unwrap_or_else(after)
    }

    pub(super) fn body(part: &str, body: Node<'a, 'i>, w: &str) -> Self {
        let mut gaps = Vec::new();
        if body.document().input_text().contains("AlternateContent") {
            gaps.extend(
                body.descendants()
                    .filter_map(|n| Some((n, missing(n)?)))
                    .filter(|(n, _)| {
                        !n.ancestors()
                            .any(|a| a.has_tag_name((w, "p")) || a.has_tag_name((w, "tbl")))
                    }),
            );
        }
        Self {
            gaps: gaps.into_iter().peekable(),
            ..Self::new(part)
        }
    }

    /// Records what stands between the blocks before `end`. A batch that does not hold the place only passes it.
    pub(super) fn gap(
        &mut self,
        model: &mut Model,
        end: usize,
        w: &str,
        record: bool,
    ) -> Result<()> {
        while let Some((node, content)) = self.gaps.next_if(|(n, _)| n.range().start < end) {
            if !record {
                continue;
            }
            let item = alternate(node, content, w);
            let drawn = item.size[1] > 0;
            let item = Found {
                kind: if item.kind == UnreadKind::Text {
                    UnreadKind::Block
                } else {
                    item.kind
                },
                size: if drawn {
                    item.size
                } else {
                    [item.size[0], line_height(model)]
                },
                flows: item.flows || !drawn,
                ..item
            };
            let place = self.place(model);
            self.add(model, place, item)?;
        }
        Ok(())
    }

    pub(super) fn add(&self, model: &mut Model, place: UnreadPlace, item: Found) -> Result<()> {
        Ok(model.record_unread(UnreadContent {
            kind: item.kind,
            // All that a header lacks is named at the header, whichever block it stands in.
            place: self.at.unwrap_or(place),
            part: Arc::clone(&self.part),
            bytes: item.bytes,
            size: item.size,
            flows: item.flows,
        })?)
    }

    pub(super) fn table(&self, model: &mut Model, node: Node<'_, '_>, w: &str) -> Result<()> {
        let place = self.place(model);
        let item = table(node, w, line_height(model));
        self.add(model, place, item)
    }

    /// A body child that is neither a paragraph, a table nor a content control.
    pub(super) fn block(&self, model: &mut Model, node: Node<'_, '_>, w: &str) -> Result<()> {
        let content = matches!(node.tag_name().name(), "altChunk" | "subDoc")
            || node.descendants().skip(1).any(|n| {
                n.tag_name().namespace() == Some(w)
                    && matches!(n.tag_name().name(), "p" | "tbl" | "t" | "drawing" | "pict")
                    && xml::selected(n)
            });
        if node.has_tag_name((w, "sdt")) || node.has_tag_name((w, "sectPr")) || !content {
            return Ok(());
        }
        let lines = node
            .descendants()
            .filter(|n| n.has_tag_name((w, "p")) && xml::selected(*n))
            .count();
        let place = self.place(model);
        let height = line_height(model) * lines.max(1) as i64;
        let item = Found {
            kind: UnreadKind::Block,
            bytes: node.range(),
            size: [0, height],
            flows: true,
        };
        self.add(model, place, item)
    }

    pub(super) fn paragraph(
        &self,
        model: &mut Model,
        p: Node<'_, '_>,
        w: &str,
        id: ObjectId,
        objects: &[Inline<'_, '_>],
    ) -> Result<()> {
        let known = |node: Node<'_, '_>| {
            if equations::is_math(node) {
                return equations::is_read(node, objects);
            }
            objects
                .binary_search_by_key(&node.range().start, |item| item.node().range().start)
                .is_ok()
        };
        for item in scan(p, w, line_height(model), known)? {
            self.add(model, UnreadPlace::Inside(id), item)?;
        }
        let read = model.paragraph_properties(id)?.references.iter().any(|r| {
            matches!(
                r.kind,
                ReferenceKind::Footnote(_) | ReferenceKind::Endnote(_)
            )
        });
        if read {
            return Ok(());
        }
        for mark in p.descendants().filter(|n| {
            references::is_note(*n, w)
                && xml::selected(*n)
                && !n
                    .ancestors()
                    .any(|a| a.has_tag_name((w, "del")) || a.has_tag_name((w, "moveFrom")))
        }) {
            let item = Found {
                kind: UnreadKind::Note,
                bytes: mark.range(),
                size: [0; 2],
                flows: false,
            };
            self.add(model, UnreadPlace::Inside(id), item)?;
        }
        Ok(())
    }

    pub(super) fn running(
        &self,
        model: &mut Model,
        section: ObjectId,
        footer: bool,
        pages: RunningPages,
        items: &[Found],
    ) -> Result<()> {
        for item in items {
            let place = UnreadPlace::Running {
                section,
                footer,
                pages,
            };
            let item = Found {
                bytes: item.bytes.clone(),
                ..*item
            };
            self.add(model, place, item)?;
        }
        Ok(())
    }
}
