mod read;

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::ops::Range;
use std::sync::Arc;

use eoc::doc::{
    LetterCase, PrintOptions, ReferenceTarget, change_case, list_labels, page_text, paginate,
    reference_index,
};
use eoc::model::{
    Affinity, Alignment, BatchEdit, BorderStyle, Cell, CellAddress, CellBorder, Comment, CommentId,
    CommentReply, CommentTarget, CommentThread, ContentId, Document, Drawing, Field, Format,
    HeaderRun, LineSpacing, ListLevel, ListSuffix, Marker, Model, NamedStyle, Note, NumberFormat,
    Numbering, Object, ObjectId, ParagraphFlow, ParagraphFormat, ParagraphProperties, Picture,
    PictureLayout, ReferenceKind, ReviewDecision, Revision, RevisionId, RevisionKind, Script,
    Section, Shape, Snapshot, Strike, Style, StyleKind, TabAlignment, TabLeader, TabStop, Table,
    TableLayout, TextAnchor, TextReference, Transaction, Typing, Underline, Version, WrapMode,
    WrapSide,
};
use eoc::text::{Fonts, TextStyle};
use eoc::{EditTarget, Layout, Position, SelectMode, Session, View};
use serde_json::{Map, Value, json};

use super::{MM100, Stage, Step, Stop, broken, int, list, missing, text};
use crate::Failure;

const HANS: &[u8] = include_bytes!("../../../../../tests/fixtures/fonts/Hans/font.ttf");
const LATN: &[u8] = include_bytes!("../../../../../tests/fixtures/fonts/Latn/font.ttf");
const TIME: i64 = 1_798_675_200_000;
/// 0.5 pt, the width that the host sends for a cell border.
const LINE: CellBorder = CellBorder {
    width_eighth_pt: 4,
    style: BorderStyle::Single,
    color: [0; 3],
};

pub struct Doc {
    session: Session<'static>,
    doc: Arc<Document>,
    view: Option<View>,
    lines: Vec<ObjectId>,
    active: usize,
    selection: Range<usize>,
    breaks: Vec<usize>,
    caret: Option<TextAnchor>,
    typing: Typing,
    opened: ContentId,
    table: Option<ObjectId>,
    pictures: Vec<ObjectId>,
    comments: BTreeMap<String, CommentId>,
    revisions: BTreeMap<i64, RevisionId>,
    author: String,
    styles: Vec<(String, String)>,
}

fn twips(mm100: i64) -> i64 {
    (mm100 as f64 * 1440. / 2540.).round() as i64
}

fn mm100(twips: i64) -> f64 {
    (twips as f64 * 2540. / 1440.).round()
}

/// Byte offset of a character position.
fn byte(text: &str, character: usize) -> usize {
    text.char_indices()
        .nth(character)
        .map_or(text.len(), |(at, _)| at)
}

fn character(text: &str, byte: usize) -> usize {
    text[..byte].chars().count()
}

fn rgb(value: &Value) -> Step<Option<[u8; 3]>> {
    let value: i64 = int(value)?;
    if value == -1 {
        return Ok(None);
    }
    let [zero, r, g, b] = u32::try_from(value)
        .map_err(|_| broken(value))?
        .to_be_bytes();
    if zero != 0 {
        return Err(broken(("colour", value)));
    }
    Ok(Some([r, g, b]))
}

fn code(color: Option<[u8; 3]>) -> i64 {
    color.map_or(-1, |[r, g, b]| i64::from(u32::from_be_bytes([0, r, g, b])))
}

fn format(spec: &Value) -> Step<Format> {
    let mut out = Format::default();
    for (key, value) in spec.as_object().ok_or_else(|| broken("format"))? {
        match key.as_str() {
            "bold" => out.bold = value.as_bool(),
            "italic" => out.italic = value.as_bool(),
            "small_caps" => out.small_caps = value.as_bool(),
            "strikeout" => {
                let on = value.as_bool().ok_or_else(|| broken("strikeout"))?;
                out.strike = Some(if on { Strike::Single } else { Strike::None });
            }
            "underline" => {
                out.underline = Some(match text(value)? {
                    "none" => Underline::None,
                    "single" => Underline::Single,
                    "double" => Underline::Double,
                    other => return Err(broken(other)),
                });
            }
            "family" => out.font_family = value.as_str().map(Into::into),
            "pt" => {
                let size = value.as_f64().ok_or_else(|| broken("pt"))? * 100.;
                out.font_size_hundredths_pt = NonZeroU32::new(size.round() as u32);
            }
            "rgb" => out.color_rgb = rgb(value)?,
            "highlight_rgb" => out.highlight_rgb = rgb(value)?,
            "baseline" => {
                out.script = Some(match text(value)? {
                    "normal" => Script::Baseline,
                    "superscript" => Script::Superscript,
                    "subscript" => Script::Subscript,
                    other => return Err(broken(other)),
                })
            }
            other => return Err(broken(("format", other))),
        }
    }
    Ok(out)
}

fn described(format: &Format, key: &str) -> Step<Value> {
    Ok(match key {
        "bold" => json!(format.bold.unwrap_or(false)),
        "italic" => json!(format.italic.unwrap_or(false)),
        "small_caps" => json!(format.small_caps.unwrap_or(false)),
        "strikeout" => json!(format.strike.unwrap_or_default() == Strike::Single),
        "underline" => match format.underline.unwrap_or_default() {
            Underline::None => json!("none"),
            Underline::Single => json!("single"),
            Underline::Double => json!("double"),
            other => return Err(broken(other)),
        },
        "family" => json!(format.font_family),
        "pt" => json!(
            format
                .font_size_hundredths_pt
                .map(|size| f64::from(size.get()) / 100.)
        ),
        "rgb" => json!(format.color_rgb.map_or(0, |color| code(Some(color)))),
        "highlight_rgb" => json!(code(format.highlight_rgb)),
        "baseline" => json!(match format.script.unwrap_or(Script::Baseline) {
            Script::Baseline => "normal",
            Script::Superscript => "superscript",
            Script::Subscript => "subscript",
        }),
        other => return Err(broken(("format", other))),
    })
}

fn levels(first: u32, nested: bool, marker: Marker) -> Arc<[ListLevel]> {
    (1..=9_u32)
        .map(|n| ListLevel {
            marker,
            pattern: match marker {
                Marker::Bullet => "•".into(),
                Marker::Number(_) if nested => (1..=n).map(|n| format!("%{n}.")).collect(),
                Marker::Number(_) => format!("%{n}."),
            },
            start: if n == 1 { first } else { 1 },
            restart_after: None,
            suffix: ListSuffix::Tab,
            alignment: None,
            tab: None,
            format: Format::default(),
            indent: Some(720 * n as i32),
            first_line: Some(-360),
        })
        .collect()
}

fn numbered(instance: &str, level: u8, levels: Arc<[ListLevel]>) -> Numbering {
    Numbering {
        instance: instance.into(),
        levels,
        level,
        restart: None,
    }
}

fn flow(model: &mut Model, id: ObjectId, apply: impl FnOnce(&mut ParagraphFlow) -> Step) -> Step {
    let mut props = model.paragraph_properties(id)?.clone();
    apply(&mut props.flow)?;
    Ok(model.set_paragraph_properties(id, props)?)
}

fn alignment(name: &str) -> Step<Alignment> {
    Ok(match name {
        "left" => Alignment::Start,
        "center" => Alignment::Center,
        "right" => Alignment::End,
        "justify" => Alignment::Justify,
        other => return Err(broken(other)),
    })
}

fn sheet(model: &Model, id: ObjectId) -> Step<&Table> {
    match model.object(id)? {
        Object::Table(table) => Ok(table),
        other => Err(broken(other)),
    }
}

fn grid(cells: &Value) -> Step<Table> {
    let rows = list(cells)?;
    let columns = rows
        .first()
        .map_or(0, |row| row.as_array().map_or(0, Vec::len));
    let mut table = Table::new(rows.len() as u32, columns as u32)?;
    for (r, row) in rows.iter().enumerate() {
        for (c, value) in list(row)?.iter().enumerate() {
            let cell = Cell {
                text: text(value)?.into(),
                ..Cell::default()
            };
            table.set(r as u32, c as u32, cell)?;
        }
    }
    Ok(table)
}

fn wrap(name: &str) -> Step<(WrapMode, WrapSide)> {
    Ok(match name {
        "none" => (WrapMode::TopBottom, WrapSide::Both),
        "both" => (WrapMode::Square, WrapSide::Both),
        "ideal" => (WrapMode::Square, WrapSide::Largest),
        "left" => (WrapMode::Square, WrapSide::Left),
        "right" => (WrapMode::Square, WrapSide::Right),
        "through" => (WrapMode::InFront, WrapSide::Both),
        other => return Err(broken(other)),
    })
}

fn picture() -> Step<Drawing> {
    let mut deck = Session::default();
    let fail = |_| Stop::Broken(Failure::assertion("setup", "picture"));
    let id = deck
        .open_bytes(include_bytes!("../../../../../tests/fixtures/show.pptx"))
        .map_err(fail)?;
    let bytes: Arc<[u8]> = deck.part(id, "ppt/media/poster.png").map_err(fail)?.into();
    Ok(Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 1600 * MM100 as u64,
        height_emu: 900 * MM100 as u64,
        shape: Shape::Picture(Picture {
            data: eoc::render::picture_data(bytes).map_err(broken)?,
            crop: Default::default(),
            alt_text: String::new(),
        }),
    })
}

/// A comment number that this document never had.
fn stranger() -> Step<CommentId> {
    let mut model = Model::default();
    let paragraph = model.insert(Object::Paragraph("1".into()))?;
    Ok(model.record_comment(
        Comment {
            target: CommentTarget::Text {
                paragraph,
                bytes: 0..1,
            },
            author: "A".into(),
            created_unix_ms: 0,
            text: "1".into(),
        },
        CommentThread::default(),
    )?)
}

impl Doc {
    fn snapshot(&self) -> Step<Snapshot> {
        Ok(self.doc.snapshot()?)
    }

    fn change(&self, expected: Version, apply: impl FnOnce(&mut Transaction<'_>) -> Step) -> Step {
        let mut stopped = None;
        let result = self.doc.edit(expected, |tx| {
            apply(tx).map_err(|stop| {
                stopped = Some(stop);
                eoc::model::ModelError::Cancelled
            })
        });
        match stopped {
            Some(stop) => Err(stop),
            None => Ok(result.map(drop)?),
        }
    }

    fn line(&self) -> Step<ObjectId> {
        self.lines
            .get(self.active)
            .copied()
            .ok_or_else(|| missing("paragraph"))
    }

    fn text_of(&self, model: &Model, id: ObjectId) -> Step<String> {
        Ok(EditTarget::Object(id).text(model)?.to_owned())
    }

    /// Paragraphs in document order, without tables and pictures.
    fn paragraphs(&self, model: &Model) -> Vec<ObjectId> {
        model
            .order()
            .iter()
            .copied()
            .filter(|id| matches!(model.object(*id), Ok(Object::Paragraph(_))))
            .collect()
    }

    fn flow(&self, expected: Version, apply: impl FnOnce(&mut ParagraphFlow) -> Step) -> Step {
        let id = self.line()?;
        self.change(expected, |tx| {
            let mut props = tx.model().paragraph_properties(id)?.clone();
            apply(&mut props.flow)?;
            Ok(tx.set_paragraph_properties(id, props)?)
        })
    }

    fn format(&self, expected: Version, value: Format) -> Step {
        let id = self.line()?;
        let bytes = self.selection.clone();
        self.change(expected, |tx| Ok(tx.set_text_format(id, bytes, value)?))
    }

    fn cell(&self) -> Step<(ObjectId, u32, u32)> {
        // Every recorded table command works from cell A1.
        Ok((self.table.ok_or_else(|| missing("table"))?, 0, 0))
    }

    fn table(&self, expected: Version, apply: impl FnOnce(&mut Table) -> Step) -> Step {
        let (id, ..) = self.cell()?;
        self.change(expected, |tx| {
            let mut next = sheet(tx.model(), id)?.clone();
            apply(&mut next)?;
            Ok(tx.replace(id, Object::Table(next))?)
        })
    }

    fn comment(&self, number: &Value) -> Step<CommentId> {
        match self.comments.get(text(number)?) {
            Some(id) => Ok(*id),
            None => stranger(),
        }
    }

    fn revision(&self, number: &Value) -> Step<RevisionId> {
        match self.revisions.get(&int(number)?) {
            Some(id) => Ok(*id),
            None => Ok(RevisionId::new()?),
        }
    }

    fn footer(&self, expected: Version, fields: &[Field]) -> Step {
        let id = *self.lines.first().ok_or_else(|| missing("paragraph"))?;
        let runs: Vec<_> = fields.iter().cloned().map(HeaderRun::Field).collect();
        self.change(expected, |tx| {
            let mut props = tx.model().paragraph_properties(id)?.clone();
            let mut section = props.section.take().unwrap_or_default();
            section.footer.odd = Some(runs);
            props.section = Some(section);
            Ok(tx.set_paragraph_properties(id, props)?)
        })
    }

    /// The places that a "next" or "previous" command steps through, in document order.
    fn stops(&self, kind: &str) -> Step<Vec<ReferenceTarget>> {
        let snapshot = self.snapshot()?;
        let index = reference_index(snapshot.model()).map_err(broken)?;
        let order = snapshot.model().order();
        let place = |id| order.iter().position(|other| *other == id);
        let mut stops = match kind {
            "note" => index.footnotes,
            "bookmark" => index.bookmarks.into_values().collect(),
            other => return Err(broken(other)),
        };
        stops.sort_by_key(|stop| (place(stop.paragraph), stop.bytes.start));
        Ok(stops)
    }

    fn step(&mut self, kind: &str, forward: bool, expected: Version) -> Step {
        let stops = self.stops(kind)?;
        let snapshot = self.snapshot()?;
        let order = snapshot.model().order();
        let place = |id| order.iter().position(|other| *other == id);
        let view = self.view.as_mut().ok_or_else(|| missing("view"))?;
        let ranges = self.session.text_ranges(view)?;
        let at = ranges.first().ok_or_else(|| missing("caret"))?;
        let here = (place(at.target.object()), at.bytes().start);
        let key = |stop: &&ReferenceTarget| (place(stop.paragraph), stop.bytes.start);
        let next = if forward {
            stops.iter().find(|stop| key(stop) > here)
        } else {
            stops.iter().rev().find(|stop| key(stop) < here)
        };
        match next {
            Some(stop) => {
                let caret = ReferenceTarget {
                    paragraph: stop.paragraph,
                    bytes: stop.bytes.start..stop.bytes.start,
                };
                Ok(self.session.jump(view, expected, &caret)?)
            }
            // "Answered": the kernel has nowhere to go and the caret stays.
            None => Ok(()),
        }
    }

    fn paragraph(&mut self, name: &str, args: &[Value], expected: Version) -> Step {
        let line = |percent: u32| Some(LineSpacing::Auto(percent * 240 / 100));
        match name {
            "op.paragraph.left"
            | "op.paragraph.center"
            | "op.paragraph.right"
            | "op.paragraph.justify" => {
                let id = self.line()?;
                let side = alignment(&name["op.paragraph.".len()..])?;
                self.change(expected, |tx| {
                    let next = ParagraphFormat {
                        alignment: Some(side),
                        ..tx.model().paragraph_format(id)?
                    };
                    Ok(tx.set_paragraph_format(id, next)?)
                })
            }
            "op.paragraph.indent" | "op.paragraph.outdent" => {
                let step = if name.ends_with("outdent") { -720 } else { 720 };
                self.flow(expected, |flow| {
                    flow.start = Some(flow.start.unwrap_or(0) + step);
                    Ok(())
                })
            }
            "op.paragraph.indent_set" => {
                if args[0] != "hanging" {
                    return Err(broken(&args[0]));
                }
                let hang: i32 = int(&args[1])?;
                self.flow(expected, |flow| {
                    flow.start = Some(flow.start.unwrap_or(0) + hang);
                    flow.first_line = Some(-hang);
                    Ok(())
                })
            }
            "op.paragraph.spacing_1" => self.flow(expected, |f| {
                f.line = line(100);
                Ok(())
            }),
            "op.paragraph.spacing_115" => self.flow(expected, |f| {
                f.line = line(115);
                Ok(())
            }),
            "op.paragraph.spacing_15" => self.flow(expected, |f| {
                f.line = line(150);
                Ok(())
            }),
            "op.paragraph.spacing_2" => self.flow(expected, |f| {
                f.line = line(200);
                Ok(())
            }),
            "op.paragraph.line_spacing" => {
                if args[0] != 0 {
                    return Err(broken(&args[0]));
                }
                let percent: u32 = int(&args[1])?;
                self.flow(expected, |f| {
                    f.line = line(percent);
                    Ok(())
                })
            }
            "op.paragraph.tab" => {
                let position: i32 = int(&args[0])?;
                self.flow(expected, |f| {
                    f.tabs.push(tab(position));
                    f.tabs.sort_by_key(|tab| tab.position);
                    Ok(())
                })
            }
            "op.paragraph.untab" => {
                let at = twips(int(&args[1])?) as i32;
                self.flow(expected, |f| {
                    f.tabs.retain(|tab| tab.position != at);
                    Ok(())
                })
            }
            "delta.paragraph.move_up" | "delta.paragraph.move_down" => {
                let id = self.line()?;
                let count = self.lines.len();
                let to = if name.ends_with("up") {
                    self.active.saturating_sub(1)
                } else {
                    (self.active + 1).min(count - 1)
                };
                self.change(expected, |tx| Ok(tx.move_to(id, to)?))
            }
            "op.list.bullets"
            | "delta.list.bullets"
            | "op.list.numbering"
            | "delta.list.numbering" => {
                let marker = if name.ends_with("bullets") {
                    Marker::Bullet
                } else {
                    Marker::Number(NumberFormat::Decimal)
                };
                let ids = self.lines[self.selection.clone()].to_vec();
                self.change(expected, |tx| {
                    for id in ids {
                        let mut props = tx.model().paragraph_properties(id)?.clone();
                        props.flow.numbering = Some(numbered("1", 0, levels(1, false, marker)));
                        tx.set_paragraph_properties(id, props)?;
                    }
                    Ok(())
                })
            }
            "op.list.deeper" | "op.list.higher" | "op.list.number_from" => {
                self.flow(expected, |flow| {
                    let list = flow.numbering.as_mut().ok_or_else(|| missing("list"))?;
                    match name {
                        "op.list.deeper" => list.level += 1,
                        "op.list.higher" => list.level -= 1,
                        _ => list.restart = Some(int(&args[0])?),
                    }
                    Ok(())
                })
            }
            "op.list.join" => {
                let ids = self.lines.clone();
                self.change(expected, |tx| {
                    let instance = |tx: &Transaction<'_>, id| -> Step<Option<String>> {
                        let flow = &tx.model().paragraph_properties(id)?.flow;
                        Ok(flow.numbering.as_ref().map(|list| list.instance.clone()))
                    };
                    let own = instance(tx, ids[2])?;
                    let previous = instance(tx, ids[0])?.ok_or_else(|| missing("list"))?;
                    for id in ids {
                        if instance(tx, id)? == own {
                            let mut props = tx.model().paragraph_properties(id)?.clone();
                            if let Some(list) = &mut props.flow.numbering {
                                list.instance.clone_from(&previous);
                            }
                            tx.set_paragraph_properties(id, props)?;
                        }
                    }
                    Ok(())
                })
            }
            _ => self.content(name, args, expected),
        }
    }

    fn content(&mut self, name: &str, args: &[Value], expected: Version) -> Step {
        match name {
            "op.format.bold" | "op.format.italic" => {
                let mut value = Format::default();
                if name.ends_with("bold") {
                    value.bold = Some(true);
                } else {
                    value.italic = Some(true);
                }
                self.format(expected, value)
            }
            "op.format.case_upper"
            | "op.format.case_lower"
            | "op.format.case_title"
            | "op.format.case_sentence"
            | "delta.format.case_upper"
            | "delta.format.case_lower"
            | "delta.format.case_title"
            | "delta.format.case_sentence"
            | "delta.format.case_toggle" => {
                let case = match name.rsplit('_').next().unwrap_or_default() {
                    "upper" => LetterCase::Upper,
                    "lower" => LetterCase::Lower,
                    "title" => LetterCase::Words,
                    "sentence" => LetterCase::Sentences,
                    _ => LetterCase::Toggled,
                };
                let source = self.doc.checked_snapshot(expected)?;
                let chosen = [(EditTarget::Object(self.line()?), self.selection.clone())];
                change_case(&self.doc, &source, &chosen, case)?;
                Ok(())
            }
            "op.format.underline"
            | "delta.format.double_underline"
            | "op.format.strikeout"
            | "delta.format.small_caps" => {
                let spec = match name {
                    "op.format.underline" => json!({ "underline": "single" }),
                    "delta.format.double_underline" => json!({ "underline": "double" }),
                    "op.format.strikeout" => json!({ "strikeout": true }),
                    _ => json!({ "small_caps": true }),
                };
                self.format(expected, format(&spec)?)
            }
            "op.format.superscript" | "op.format.subscript" => self.format(
                expected,
                Format {
                    script: Some(if name.ends_with("superscript") {
                        Script::Superscript
                    } else {
                        Script::Subscript
                    }),
                    ..Format::default()
                },
            ),
            "op.format.font" => self.format(
                expected,
                Format {
                    font_family: Some(text(&args[0])?.into()),
                    ..Format::default()
                },
            ),
            "op.format.size" => self.format(expected, format(&json!({"pt": args[0]}))?),
            "op.format.grow" | "op.format.shrink" => {
                let snapshot = self.snapshot()?;
                let runs = snapshot.model().text_formats(self.line()?)?;
                let size = runs
                    .first()
                    .and_then(|run| run.format.font_size_hundredths_pt)
                    .ok_or_else(|| missing("size"))?
                    .get();
                let size = if name.ends_with("grow") {
                    size + 200
                } else {
                    size - 200
                };
                self.format(
                    expected,
                    Format {
                        font_size_hundredths_pt: NonZeroU32::new(size),
                        ..Format::default()
                    },
                )
            }
            "op.format.clear" | "delta.format.clear" => self.format(expected, Format::default()),
            "op.format.style" => {
                let snapshot = self.snapshot()?;
                let key = text(&args[0])?;
                let style = snapshot
                    .model()
                    .style_by_key(key)
                    .ok_or_else(|| missing(key))?;
                let target = EditTarget::Object(self.line()?);
                self.doc.edit_batch(
                    expected,
                    &[BatchEdit::Style {
                        target,
                        style: Some(style),
                    }],
                )?;
                Ok(())
            }
            "op.text.format" => {
                let spec: Vec<&str> = text(&args[1])?.split('\t').collect();
                let [bold, "", "", "", "", color, style] = spec.as_slice() else {
                    return Err(broken(spec));
                };
                let color = i64::from_str_radix(color, 16).map_err(broken)?;
                let value = Format {
                    bold: Some(*bold == "on"),
                    color_rgb: rgb(&json!(color))?,
                    ..Format::default()
                };
                let found = self.find(text(&args[0])?)?;
                self.change(expected, |tx| {
                    let style = tx
                        .model()
                        .style_by_key(style)
                        .ok_or_else(|| missing(style))?;
                    tx.set_style(found.0, Some(style))?;
                    Ok(tx.set_text_format(found.0, found.1, value)?)
                })
            }
            "op.text.append" => {
                let (lines, key) = (text(&args[0])?, text(&args[1])?);
                self.change(expected, |tx| {
                    let style = tx.model().style_by_key(key).ok_or_else(|| missing(key))?;
                    for line in lines.split('\n') {
                        let id = tx.insert(Object::Paragraph(line.into()))?;
                        tx.set_style(id, Some(style))?;
                    }
                    Ok(())
                })
            }
            "op.text.table" => {
                let rows: Vec<Vec<&str>> = text(&args[0])?
                    .split('\u{1e}')
                    .map(|row| row.split('\u{1f}').collect())
                    .collect();
                let mut table = grid(&json!(rows))?;
                if args[2] != "true" {
                    return Err(broken(&args[2]));
                }
                table.set_document_layout(TableLayout {
                    widths: vec![2400; rows[0].len()],
                    header_rows: 1,
                    ..TableLayout::default()
                })?;
                let (after, _) = self.find(text(&args[1])?)?;
                let mut made = None;
                self.change(expected, |tx| {
                    let id = tx.insert(Object::Table(table))?;
                    let at = tx.model().order().iter().position(|other| *other == after);
                    tx.move_to(id, at.ok_or_else(|| missing("paragraph"))? + 1)?;
                    made = Some(id);
                    Ok(())
                })?;
                self.table = made;
                Ok(())
            }
            "op.style.new" => {
                if args[1] != 2 {
                    return Err(broken(&args[1]));
                }
                let id = self.line()?;
                let key = text(&args[0])?;
                self.change(expected, |tx| {
                    let format = tx
                        .model()
                        .text_formats(id)?
                        .first()
                        .map(|run| run.format.clone())
                        .unwrap_or_default();
                    tx.insert_named_style(
                        NamedStyle::new(key, StyleKind::Paragraph),
                        Style {
                            parent: None,
                            format,
                        },
                    )?;
                    Ok(())
                })
            }
            "op.page.size" => {
                let id = *self.lines.first().ok_or_else(|| missing("paragraph"))?;
                let size = [twips(int(&args[0])?), twips(int(&args[1])?)];
                self.change(expected, |tx| {
                    let mut props = tx.model().paragraph_properties(id)?.clone();
                    let mut section = props.section.take().unwrap_or_default();
                    section.page.width = size[0] as u32;
                    section.page.height = size[1] as u32;
                    props.section = Some(section);
                    Ok(tx.set_paragraph_properties(id, props)?)
                })
            }
            "op.page.break" => self.flow(expected, |flow| {
                flow.page_break_before = Some(true);
                Ok(())
            }),
            "op.footer.page_of_count" => self.footer(expected, &[Field::Page, Field::NumPages]),
            "op.field.page" => self.footer(expected, &[Field::Page]),
            "op.field.pages" => self.footer(expected, &[Field::NumPages]),
            "op.bookmark.insert" => {
                let (id, bytes) = (self.line()?, self.selection.clone());
                self.change(expected, |tx| {
                    let mut props = tx.model().paragraph_properties(id)?.clone();
                    props.references.push(TextReference {
                        bytes,
                        kind: ReferenceKind::Bookmark(text(&args[0])?.into()),
                    });
                    Ok(tx.set_paragraph_properties(id, props)?)
                })
            }
            "delta.bookmark.delete" => {
                let snapshot = self.snapshot()?;
                let index = reference_index(snapshot.model()).map_err(broken)?;
                let name = text(&args[0])?;
                let place = index.bookmarks.get(name).ok_or_else(|| missing(name))?;
                self.change(expected, |tx| {
                    let mut props = tx.model().paragraph_properties(place.paragraph)?.clone();
                    props
                        .references
                        .retain(|r| r.kind != ReferenceKind::Bookmark(name.into()));
                    Ok(tx.set_paragraph_properties(place.paragraph, props)?)
                })
            }
            _ => self.review(name, args, expected),
        }
    }

    /// The first occurrence of a text, looked up by the kernel's own search.
    fn find(&self, wanted: &str) -> Step<(ObjectId, Range<usize>)> {
        let search = eoc::Search::new(wanted, eoc::SearchOptions::default()).map_err(broken)?;
        let version = self.snapshot()?.version();
        let found = self
            .session
            .find_text(version, &search, eoc::FindScope::Document, || false)
            .map_err(broken)?;
        let range = found.first().ok_or_else(|| missing(wanted))?;
        Ok((range.target.object(), range.bytes()))
    }

    fn review(&mut self, name: &str, args: &[Value], expected: Version) -> Step {
        match name {
            "op.comment.insert" => {
                let comment = Comment {
                    target: CommentTarget::Text {
                        paragraph: self.line()?,
                        bytes: self.selection.clone(),
                    },
                    author: self.author.clone(),
                    created_unix_ms: TIME,
                    text: text(&args[0])?.into(),
                };
                self.change(expected, |tx| Ok(tx.insert_comment(comment).map(drop)?))
            }
            "op.comment.reply" => {
                let id = self.comment(&args[0])?;
                let reply = CommentReply {
                    author: self.author.clone(),
                    created_unix_ms: TIME,
                    text: text(&args[1])?.into(),
                    parent: None,
                };
                self.change(expected, |tx| {
                    Ok(tx.reply_to_comment(id, reply).map(drop)?)
                })
            }
            "op.comment.edit" => {
                let id = self.comment(&args[0])?;
                self.change(expected, |tx| {
                    Ok(tx.edit_comment(id, text(&args[1])?.into())?)
                })
            }
            "op.comment.delete_thread" => {
                let id = self.comment(&args[0])?;
                self.change(expected, |tx| Ok(tx.remove_comment(id).map(drop)?))
            }
            "op.comment.resolve" => {
                let id = self.comment(&args[0])?;
                self.change(expected, |tx| Ok(tx.set_comment_resolved(id, true)?))
            }
            "op.comment.delete_all" => self.change(expected, |tx| {
                let all: Vec<_> = tx.model().comments().map(|(id, _)| id).collect();
                for id in all {
                    tx.remove_comment(id)?;
                }
                Ok(())
            }),
            "op.track.accept"
            | "op.track.reject"
            | "op.track.accept_all"
            | "op.track.reject_all" => {
                let decision = if name.contains("accept") {
                    ReviewDecision::Accept
                } else {
                    ReviewDecision::Reject
                };
                let one = match args.first() {
                    Some(number) => Some(self.revision(number)?),
                    None => None,
                };
                self.doc.review(expected, one, decision)?;
                Ok(())
            }
            "op.track.goto" | "delta.track.goto" => {
                let wanted = self.revision(&args[0])?;
                let id = self.line()?;
                let snapshot = self.snapshot()?;
                let mark = snapshot
                    .model()
                    .revisions(id)?
                    .iter()
                    .find(|mark| mark.id == wanted)
                    .ok_or_else(|| missing("revision"))?;
                let place = ReferenceTarget {
                    paragraph: id,
                    bytes: mark.bytes.clone(),
                };
                let view = self.view.as_mut().ok_or_else(|| missing("view"))?;
                Ok(self.session.jump(view, expected, &place)?)
            }
            "delta.note.next" => self.step("note", true, expected),
            "delta.note.previous" => self.step("note", false, expected),
            "delta.bookmark.next" => self.step("bookmark", true, expected),
            "delta.bookmark.previous" => self.step("bookmark", false, expected),
            _ => self.objects(name, args, expected),
        }
    }

    fn objects(&mut self, name: &str, args: &[Value], expected: Version) -> Step {
        match name {
            "op.table.insert" => {
                let table = Table::new(int(&args[1])?, int(&args[0])?)?;
                let mut made = None;
                self.change(expected, |tx| {
                    made = Some(tx.insert(Object::Table(table))?);
                    Ok(())
                })?;
                self.table = made;
                let cell = CellAddress {
                    table: made.ok_or_else(|| missing("table"))?,
                    row: 0,
                    column: 0,
                };
                let version = self.snapshot()?.version();
                let view = self.view.as_mut().ok_or_else(|| missing("view"))?;
                Ok(self
                    .session
                    .select_targets(view, version, &[EditTarget::Cell(cell)])?)
            }
            "op.table.row_above" => self.table(expected, |t| Ok(t.insert_rows(0, 1)?)),
            "op.table.row_below" => self.table(expected, |t| Ok(t.insert_rows(1, 1)?)),
            "op.table.column_left" => self.table(expected, |t| Ok(t.insert_columns(0, 1)?)),
            "op.table.column_right" => self.table(expected, |t| Ok(t.insert_columns(1, 1)?)),
            "op.table.delete_rows" => self.table(expected, |t| Ok(t.delete_rows(0, 1)?)),
            "op.table.delete_columns" => self.table(expected, |t| Ok(t.delete_columns(0, 1)?)),
            // The recorded selection reaches from A1 to B1.
            "op.table.merge" => {
                let (table, row, column) = self.cell()?;
                let cell = CellAddress { table, row, column };
                self.change(expected, |tx| Ok(tx.merge_cells(cell, 1, 2)?))
            }
            "op.table.delete" => {
                let (id, ..) = self.cell()?;
                self.change(expected, |tx| Ok(tx.remove(id).map(drop)?))
            }
            "op.table.borders_all" | "op.table.borders_none" => {
                let line = name.ends_with("all").then_some(LINE);
                self.table(expected, |table| {
                    let mut layout = table.document_layout().cloned().unwrap_or_default();
                    for row in 0..table.rows() {
                        for column in 0..table.columns() {
                            layout.cells.entry((row, column)).or_default().borders = [line; 4];
                        }
                    }
                    Ok(table.set_document_layout(layout)?)
                })
            }
            _ if name.starts_with("op.image.wrap_") => {
                let id = self.selected_picture()?;
                let kind = match &name["op.image.wrap_".len()..] {
                    "off" => "none",
                    "on" => "both",
                    other => other,
                };
                let (mode, side) = wrap(kind)?;
                self.change(expected, |tx| {
                    let mut layout = tx
                        .model()
                        .picture_layout(id)?
                        .cloned()
                        .ok_or_else(|| missing("layout"))?;
                    layout.wrap = mode;
                    layout.side = side;
                    Ok(tx.set_picture_layout(id, layout)?)
                })
            }
            _ => Err(broken(("command", name))),
        }
    }

    /// The picture that the kernel's view holds as its selection.
    fn selected_picture(&self) -> Step<ObjectId> {
        self.view
            .as_ref()
            .and_then(View::selection)
            .filter(|id| self.pictures.contains(id))
            .ok_or_else(|| missing("selected picture"))
    }
}

fn tab(position: i32) -> TabStop {
    TabStop {
        position,
        alignment: TabAlignment::Start,
        leader: TabLeader::None,
    }
}

/// The text of a case, however it is spelled there.
fn lines(before: &Value) -> Step<Vec<String>> {
    if before["undo"][0].is_array() {
        // The recorded step types the whole text.
        return Ok(vec![String::new()]);
    }
    for key in ["paragraphs", "items", "headings"] {
        if let Some(all) = before[key].as_array() {
            return all.iter().map(|line| Ok(text(line)?.to_owned())).collect();
        }
    }
    if let Some(all) = before["order"].as_array() {
        let names: Vec<_> = all.iter().filter_map(Value::as_str).collect();
        if names.contains(&"T1") {
            let plain = names.iter().filter(|name| **name != "T1");
            return Ok(plain.map(|name| (*name).to_owned()).collect());
        }
        // Each stop of a navigation case stands in a paragraph of its own.
        let mut lines: Vec<_> = names.iter().map(|name| (*name).to_owned()).collect();
        if let Some(own) = before["selection"].as_str() {
            lines.push(own.to_owned());
        }
        return Ok(lines);
    }
    if let Some(labels) = before["labels"].as_array() {
        return Ok(labels.iter().map(|_| "1".to_owned()).collect());
    }
    if before["segments"].is_array() {
        return Ok(vec![String::new()]);
    }
    for key in ["text", "paragraph"] {
        if let Some(line) = before[key].as_str() {
            return Ok(vec![line.to_owned()]);
        }
    }
    if let Some(pages) = before["pages"].as_u64() {
        return Ok((0..pages).map(|_| "1".to_owned()).collect());
    }
    Ok(vec!["形式".to_owned()])
}

impl Doc {
    /// Paragraph and list settings of `before`, one entry for each paragraph.
    fn dress(model: &mut Model, ids: &[ObjectId], before: &Value) -> Step {
        for (n, &id) in ids.iter().enumerate() {
            let own = |key: &str| before[key].get(n).filter(|value| !value.is_null()).cloned();
            if let Some(side) = own("alignment") {
                model.set_paragraph_format(
                    id,
                    ParagraphFormat {
                        alignment: Some(alignment(text(&side)?)?),
                        ..ParagraphFormat::default()
                    },
                )?;
            }
            flow(model, id, |flow| {
                if let Some(at) = own("left_twips") {
                    flow.start = Some(int(&at)?);
                }
                if let Some(pair) = own("left_and_first_twips") {
                    flow.start = Some(int(&pair[0])?);
                    flow.first_line = Some(int(&pair[1])?);
                }
                if let Some(percent) = own("line_percent") {
                    flow.line = Some(LineSpacing::Auto(int::<u32>(&percent)? * 240 / 100));
                }
                if let Some(level) = own("levels") {
                    let levels = levels(1, true, Marker::Number(NumberFormat::Decimal));
                    flow.numbering = Some(numbered("1", int::<u8>(&level)? - 1, levels));
                }
                if let Some(label) = own("labels") {
                    let instance = own("lists").map_or("1".to_owned(), |n| n.to_string());
                    let depth = text(&label)?.matches('.').count() as u8 - 1;
                    let first = before["labels"][0]
                        .as_str()
                        .and_then(|label| label.trim_end_matches('.').parse().ok())
                        .ok_or_else(|| broken("label"))?;
                    let levels = levels(first, true, Marker::Number(NumberFormat::Decimal));
                    flow.numbering = Some(numbered(&instance, depth, levels));
                }
                if n > 0 && before["pages"].is_u64() {
                    flow.page_break_before = Some(true);
                }
                if n == 0 {
                    for key in ["tabs_mm100", "tabs_twips"] {
                        for at in before[key].as_array().into_iter().flatten() {
                            let at: i64 = int(at)?;
                            let at = if key == "tabs_mm100" { twips(at) } else { at };
                            flow.tabs.push(tab(at as i32));
                        }
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    fn value(&self, model: &Model, id: ObjectId, bytes: Range<usize>, key: &str) -> Step<Value> {
        let formats = model.text_formats(id)?;
        let plain = Format::default();
        let mut seen: Option<Value> = None;
        let mut at = bytes.start;
        while at < bytes.end {
            let run = formats.iter().find(|run| run.bytes.contains(&at));
            let next = match run {
                Some(run) => run.bytes.end,
                None => formats
                    .iter()
                    .map(|run| run.bytes.start)
                    .find(|start| *start > at)
                    .unwrap_or(bytes.end),
            };
            let value = described(run.map_or(&plain, |run| &run.format), key)?;
            if seen.as_ref().is_some_and(|seen| *seen != value) {
                return Ok(json!("mixed"));
            }
            seen = Some(value);
            at = next;
        }
        seen.ok_or_else(|| broken("empty run"))
    }

    fn pages(&self, snapshot: &Snapshot) -> Step<Vec<eoc::doc::OutputPage>> {
        let mut fonts = Fonts::default();
        for face in [HANS, LATN] {
            fonts.add_embedded(face.into()).map_err(broken)?;
        }
        let options = PrintOptions {
            default_style: TextStyle {
                families: vec!["EOC-Hans".into(), "EOC-Latn".into()],
                ..TextStyle::default()
            },
            ..PrintOptions::default()
        };
        paginate(snapshot, &mut fonts, &options).map_err(broken)
    }

    fn review_state(&self, model: &Model, key: &str) -> Step<Value> {
        let id = self.line()?;
        let content = self.text_of(model, id)?;
        let number = |id: RevisionId| {
            self.revisions
                .iter()
                .find(|(_, known)| **known == id)
                .map(|(number, _)| *number)
        };
        let (mut segments, mut changes, mut at) = (Vec::new(), Vec::new(), 0);
        for mark in model.revisions(id)? {
            segments.extend(content[at..mark.bytes.start].chars().map(|c| json!(c)));
            let (kind, value) = match &mark.kind {
                RevisionKind::Insertion => ("insert", &content[mark.bytes.clone()]),
                RevisionKind::Deletion { text, .. } => ("delete", text.as_str()),
                other => return Err(broken(other)),
            };
            segments.push(json!(number(mark.id)));
            changes.push(json!({"id": number(mark.id), "kind": kind, "text": value}));
            at = mark.bytes.end;
        }
        segments.extend(content[at..].chars().map(|c| json!(c)));
        Ok(json!(if key == "segments" { segments } else { changes }))
    }

    fn remarks(&self, model: &Model, like: &Value) -> Step<Value> {
        let full = like[0].get("anchor").is_some();
        let mut seen = Vec::new();
        for (id, comment) in model.comments() {
            let number = self
                .comments
                .iter()
                .find(|(_, known)| **known == id)
                .map(|(number, _)| number.clone());
            if full {
                let CommentTarget::Text { paragraph, bytes } = &comment.target else {
                    return Err(broken("comment"));
                };
                let content = self.text_of(model, *paragraph)?;
                seen.push(json!({
                    "author": comment.author,
                    "text": comment.text,
                    "anchor": [character(&content, bytes.start), character(&content, bytes.end)],
                }));
                continue;
            }
            seen.push(json!({"id": number, "text": comment.text, "parent": Value::Null}));
            for reply in &model.comment_thread(id)?.replies {
                seen.push(json!({"id": reply_number(reply), "text": reply.text, "parent": number}));
            }
        }
        Ok(json!(seen))
    }
}

/// Replies have no number in the kernel. The setup keeps the host's number in the time stamp.
fn reply_number(reply: &CommentReply) -> String {
    (reply.created_unix_ms - TIME).to_string()
}

impl Stage for Doc {
    fn given(name: &str, key: &str) -> bool {
        matches!(
            key,
            "app"
                | "locale"
                | "revision"
                | "run_breaks"
                | "fonts"
                | "active"
                | "target_kind"
                | "show_changes"
                | "hide_deletions"
                | "read_only"
                | "author"
                | "lists"
                | "selected_paragraphs"
                | "page"
                | "section"
                | "table"
                | "overlap"
                | "direct_bold"
        ) || match key {
            // The style names a page, or the case works on a whole table or a footer.
            "style" => name == "op.page.size",
            "selection" => name.starts_with("op.table."),
            "caret" => name.starts_with("op.field.") || name.starts_with("op.footer."),
            _ => false,
        }
    }

    fn open(before: &Value, read_only: bool) -> Step<Self> {
        let mut model = Model::default();
        let mut ids = Vec::new();
        let mut table = None;
        let content = lines(before)?;
        for (n, line) in content.iter().enumerate() {
            ids.push(model.insert(Object::Paragraph(line.clone()))?);
            if n == 0 && before["cells"].is_array() {
                let id = model.insert(Object::Table(grid(&before["cells"])?))?;
                // Cells hold paragraphs as in a file, which a merge joins.
                if before["selection"] == "A1:B1" {
                    model.adopt_cells(id)?;
                }
                table = Some(id);
            }
        }
        if let (Some(id), Some(width)) = (table, before["outer_widths"][0].as_i64()) {
            let mut next = sheet(&model, id)?.clone();
            let mut layout = TableLayout {
                widths: vec![2400; next.columns() as usize],
                ..TableLayout::default()
            };
            let line = (width != 0).then_some(LINE);
            for row in 0..next.rows() {
                for column in 0..next.columns() {
                    layout.cells.entry((row, column)).or_default().borders = [line; 4];
                }
            }
            next.set_document_layout(layout)?;
            model.replace(id, Object::Table(next))?;
        }
        let mut styles = Vec::new();
        let named = before["styles"].as_array().cloned().unwrap_or_default();
        let single = before["style"]
            .as_str()
            .filter(|s| *s != "P1")
            .map(|s| json!(s));
        for name in named.iter().chain(&single) {
            let name = text(name)?;
            if model.style_by_key(name).is_none() {
                let mut style = NamedStyle::new(name, StyleKind::Paragraph);
                if name == "Heading 1" {
                    style.paragraph.heading_level = NonZeroU32::new(1);
                }
                model.insert_named_style(style, Style::default())?;
                styles.push((name.to_owned(), name.to_owned()));
            }
        }
        for (n, id) in ids.iter().enumerate() {
            let name = before["applied"][n]
                .as_str()
                .or(before["style"][n].as_str())
                .or(single.as_ref().and_then(Value::as_str))
                .or((!named.is_empty()).then_some("Standard"));
            if let Some(name) = name {
                let style = model.style_by_key(name).ok_or_else(|| missing(name))?;
                model.set_style(*id, Some(style))?;
            }
        }
        Self::dress(&mut model, &ids, before)?;
        let active = before["active"]
            .as_u64()
            .or(before["caret"][0].as_u64())
            .unwrap_or(0) as usize;
        let line = content.get(active).cloned().unwrap_or_default();
        let selection = match before["selection"].as_array() {
            Some(pair) => byte(&line, int(&pair[0])?)..byte(&line, int(&pair[1])?),
            None if before["selected_paragraphs"].is_array() => {
                let picked = list(&before["selected_paragraphs"])?;
                int(&picked[0])?..int::<usize>(&picked[picked.len() - 1])? + 1
            }
            None => 0..line.len(),
        };
        let mut breaks = vec![0];
        for at in before["run_breaks"].as_array().into_iter().flatten() {
            breaks.push(byte(&line, int(at)?));
        }
        breaks.push(line.len());
        if let Some(runs) = before["runs"].as_array() {
            let mut formats = Vec::new();
            for (run, span) in runs.iter().zip(breaks.windows(2)) {
                formats.push(eoc::model::TextFormat {
                    bytes: span[0]..span[1],
                    format: format(run)?,
                });
            }
            model.record_text_formats(ids[active], &formats)?;
        }
        if let Some(direct) = before["direct"].as_object()
            && !direct.is_empty()
        {
            model.set_text_format(ids[0], 0..line.len(), format(&before["direct"])?)?;
        }
        if before["bold"] == true {
            model.set_text_format(ids[0], 0..line.len(), format(&json!({"bold": true}))?)?;
        }
        if let Some([width, height]) = before["size_mm100"].as_array().map(Vec::as_slice) {
            let mut section = Section::default();
            section.page.width = twips(int(width)?) as u32;
            section.page.height = twips(int(height)?) as u32;
            let props = ParagraphProperties {
                section: Some(Box::new(section)),
                ..model.paragraph_properties(ids[0])?.clone()
            };
            model.set_paragraph_properties(ids[0], props)?;
        }

        let mut revisions = BTreeMap::new();
        if let Some(segments) = before["segments"].as_array() {
            let mut content = String::new();
            let mut marks = Vec::new();
            for segment in segments {
                let Some(number) = segment.as_i64() else {
                    content.push_str(text(segment)?);
                    continue;
                };
                let change = list(&before["changes"])?
                    .iter()
                    .find(|change| change["id"] == number)
                    .ok_or_else(|| broken("change"))?;
                let (value, start) = (text(&change["text"])?, content.len());
                let kind = if change["kind"] == "insert" {
                    content.push_str(value);
                    RevisionKind::Insertion
                } else {
                    RevisionKind::Deletion {
                        text: value.into(),
                        formats: Vec::new(),
                    }
                };
                let id = RevisionId::new()?;
                revisions.insert(number, id);
                marks.push(Revision {
                    id,
                    bytes: start..content.len(),
                    end: false,
                    removed: Vec::new(),
                    author: "A".into(),
                    created_unix_ms: Some(TIME),
                    kind,
                });
            }
            model.replace(ids[0], Object::Paragraph(content))?;
            model.record_revisions(ids[0], marks)?;
        }
        let mut references = Vec::new();
        for (name, span) in before["bookmarks"].as_object().into_iter().flatten() {
            let span: [usize; 2] = serde_json::from_value(span.clone()).map_err(broken)?;
            references.push(TextReference {
                bytes: byte(&line, span[0])..byte(&line, span[1]),
                kind: ReferenceKind::Bookmark(name.clone()),
            });
        }
        if !references.is_empty() {
            let props = ParagraphProperties {
                references,
                ..model.paragraph_properties(ids[0])?.clone()
            };
            model.set_paragraph_properties(ids[0], props)?;
        }
        for (n, name) in before["order"].as_array().into_iter().flatten().enumerate() {
            let kind = match before["target_kind"].as_str() {
                Some("note") => ReferenceKind::Footnote(Note {
                    citation: None,
                    body: "1".into(),
                    format: Default::default(),
                }),
                Some("bookmark") => ReferenceKind::Bookmark(text(name)?.into()),
                _ => break,
            };
            let props = ParagraphProperties {
                references: vec![TextReference { bytes: 0..0, kind }],
                ..ParagraphProperties::default()
            };
            model.set_paragraph_properties(ids[n], props)?;
        }
        let mut comments = BTreeMap::new();
        let all = before["comments"].as_array().cloned().unwrap_or_default();
        for root in all.iter().filter(|comment| comment["parent"].is_null()) {
            let mut thread = CommentThread::default();
            for reply in all.iter().filter(|reply| reply["parent"] == root["id"]) {
                let number: i64 = text(&reply["id"])?.parse().map_err(broken)?;
                thread.replies.push(CommentReply {
                    author: "A1".into(),
                    created_unix_ms: TIME + number,
                    text: text(&reply["text"])?.into(),
                    parent: None,
                });
            }
            let comment = Comment {
                target: CommentTarget::Text {
                    paragraph: ids[0],
                    bytes: 0..line.len(),
                },
                author: "A1".into(),
                created_unix_ms: TIME,
                text: text(&root["text"])?.into(),
            };
            let id = model.record_comment(comment, thread)?;
            comments.insert(text(&root["id"])?.to_owned(), id);
        }
        let mut pictures = Vec::new();
        if before["wrap"].is_string() {
            let id = model.insert(Object::Drawing(picture()?))?;
            model.set_picture_anchor(id, ids[0], 0)?;
            let (mode, side) = wrap(text(&before["wrap"])?)?;
            let layout = PictureLayout {
                wrap: mode,
                side,
                ..PictureLayout::default()
            };
            model.set_picture_layout(id, layout)?;
            pictures.push(id);
        }

        let mut session = Session::default();
        // The kernel keeps the review of a protected document readable, so the view stays usable.
        let (doc, mut view) = if read_only {
            (Arc::new(Document::new_read_only(model)?), None)
        } else {
            let id = session.add_document(model, None)?;
            let size = std::num::NonZeroU64::MIN.saturating_add(9_143_999);
            let view = session.attach_view(
                id,
                Layout {
                    content_width_emu: size,
                    content_height_emu: size,
                },
            )?;
            (session.shared_document(id)?, Some(view))
        };
        let snapshot = doc.snapshot()?;
        let version = snapshot.version();
        let caret = match before["caret"].as_u64() {
            Some(at) if !ids.is_empty() => {
                let target = EditTarget::Object(ids[active]);
                let content = target.text(snapshot.model())?;
                Some(snapshot.anchor_utf8(target, byte(content, at as usize), Affinity::After)?)
            }
            _ => None,
        };
        if let Some(view) = &mut view {
            let place = |session: &Session<'_>, view: &mut View, id, bytes: Range<usize>| {
                let place = ReferenceTarget {
                    paragraph: id,
                    bytes,
                };
                session.jump(view, version, &place)
            };
            if !before["target_kind"].is_null() {
                let name = before["caret"].as_str().unwrap_or_default();
                let at = content.iter().position(|line| line == name);
                match at {
                    Some(n) => place(&session, view, ids[n], 0..0)?,
                    None => {
                        let last = ids.len() - 1;
                        place(&session, view, ids[last], 0..content[last].len())?;
                    }
                }
            } else if let Some(anchor) = &caret {
                let at = snapshot.resolve_utf8(anchor)?;
                place(&session, view, ids[active], at..at)?;
            } else if before["selection"].is_array() {
                place(&session, view, ids[active], selection.clone())?;
            } else if !pictures.is_empty() && !before["selected"].is_null() {
                session.select(view, Some(pictures[0]))?;
            }
        }
        let mut stage = Self {
            session,
            doc,
            view,
            lines: ids,
            active,
            selection,
            breaks,
            caret,
            typing: Typing::default(),
            opened: snapshot.content_id(),
            table,
            pictures,
            comments,
            revisions,
            author: before["author"].as_str().unwrap_or("A").to_owned(),
            styles,
        };
        if before["view"] == "closed" {
            let id = version.document;
            stage.session.close(id)?;
        }
        stage.remember(before)?;
        Ok(stage)
    }

    fn document(&self) -> &Document {
        &self.doc
    }

    fn act(&mut self, name: &str, args: &[Value], expected: Version) -> Step {
        let typed = match name {
            "op.edit.undo" => return Ok(self.doc.undo(expected).map(drop)?),
            "op.edit.redo" => return Ok(self.doc.redo(expected).map(drop)?),
            "op.edit.select_all" => {
                let target = EditTarget::Object(self.line()?);
                let end = target.text(self.snapshot()?.model())?.len();
                let view = self.view.as_mut().ok_or_else(|| missing("view"))?;
                for (at, mode) in [(0, SelectMode::Replace), (end, SelectMode::Extend)] {
                    self.session
                        .select_text(view, expected, target, Position::Utf8(at), mode)?;
                }
                return Ok(());
            }
            "op.text.line_break" => "\n",
            "op.text.nbsp" => "\u{a0}",
            "op.text.nbhyphen" => "\u{2011}",
            "op.text.soft_hyphen" => "\u{ad}",
            _ => return self.paragraph(name, args, expected),
        };
        let target = EditTarget::Object(self.line()?);
        let anchor = self.caret.clone().ok_or_else(|| missing("caret"))?;
        let at = self.snapshot()?.resolve_utf8(&anchor)?;
        self.doc
            .type_utf8(expected, target, at, typed, &mut self.typing)?;
        Ok(())
    }

    fn read(&mut self, name: &str, key: &str, like: &Value) -> Step<Option<Value>> {
        self.look(name, key, like)
    }
}

impl Doc {
    /// Undo steps that `before` lists, made by typing them.
    fn remember(&mut self, before: &Value) -> Step {
        for (key, steps) in [("undo", &before["undo"]), ("redo", &before["redo"])] {
            let Some([step]) = steps.as_array().map(Vec::as_slice) else {
                continue;
            };
            let target = EditTarget::Object(self.line()?);
            let value = text(&step[2])?;
            let version = self.snapshot()?.version();
            let typed = self
                .doc
                .type_utf8(version, target, 0, value, &mut self.typing)?;
            if key == "redo" {
                self.doc.undo(typed.version())?;
            }
        }
        Ok(())
    }
}
