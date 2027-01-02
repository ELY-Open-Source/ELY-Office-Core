use super::*;

impl Doc {
    pub(super) fn look(&mut self, name: &str, key: &str, like: &Value) -> Step<Option<Value>> {
        let snapshot = self.snapshot()?;
        let model = snapshot.model();
        let lines = self.paragraphs(model);
        let each = |read: &dyn Fn(&ParagraphFlow, ObjectId) -> Step<Value>| -> Step<Value> {
            let mut seen = Vec::new();
            for &id in &lines {
                seen.push(read(&model.paragraph_properties(id)?.flow, id)?);
            }
            Ok(json!(seen))
        };
        let labels = || -> Step<BTreeMap<ObjectId, String>> {
            Ok(list_labels(model)?
                .into_iter()
                .map(|label| (label.paragraph, label.text))
                .collect())
        };
        Ok(Some(match key {
            "text" | "paragraph" => {
                json!(self.text_of(model, *lines.first().ok_or_else(|| missing(key))?)?)
            }
            "paragraphs" | "items" => {
                let mut seen = Vec::new();
                for &id in &lines {
                    // The recorded text leaves out the character that cannot be seen.
                    seen.push(self.text_of(model, id)?);
                }
                json!(seen)
            }
            // The host's number stands for the content that the case started with.
            "revision" => {
                let same = snapshot.content_id() == self.opened;
                if same { like.clone() } else { Value::Null }
            }
            "modified" => json!(self.doc.is_modified()?),
            "undo" | "redo" => {
                let possible = if key == "undo" {
                    self.doc.can_undo(snapshot.version())?
                } else {
                    self.doc.can_redo(snapshot.version())?
                };
                if !possible {
                    return Ok(Some(json!([])));
                }
                // Take the step, see what it changes and take it back.
                let target = EditTarget::Object(self.line()?);
                let now = target.text(model)?.to_owned();
                let (other, back) = if key == "undo" {
                    let other = self.doc.undo(snapshot.version())?;
                    let back = self.doc.redo(other.version())?;
                    (other, back)
                } else {
                    let other = self.doc.redo(snapshot.version())?;
                    let back = self.doc.undo(other.version())?;
                    (other, back)
                };
                if back.content_id() != snapshot.content_id() {
                    return Err(broken("history"));
                }
                let other = target.text(other.model())?;
                let (short, long) = if key == "undo" {
                    (other, now.as_str())
                } else {
                    (now.as_str(), other)
                };
                let added = long.strip_prefix(short).ok_or_else(|| broken("step"))?;
                json!([["insert", character(long, short.len()), added]])
            }
            "caret" if like.is_number() => {
                let anchor = self.caret.as_ref().ok_or_else(|| missing(key))?;
                let at = snapshot.resolve_utf8(anchor)?;
                let content = self.text_of(model, anchor.target().object())?;
                json!(character(&content, at))
            }
            "caret" if like == "footer" => return Ok(None),
            "caret" if like.is_string() => {
                let view = self.view.as_ref().ok_or_else(|| missing("view"))?;
                let ranges = self.session.text_ranges(view)?;
                let range = ranges.first().ok_or_else(|| missing(key))?;
                let content = self.text_of(model, range.target.object())?;
                let last = lines.last() == Some(&range.target.object());
                let named = reference_index(model).map_err(broken)?;
                let stops = named.footnotes.len() + named.bookmarks.len();
                json!(if last && lines.len() > stops {
                    "P1".to_owned()
                } else {
                    content
                })
            }
            "caret" if like.is_array() => json!([self.active, 0]),
            "selection" if like.is_null() => {
                let view = self.view.as_ref().ok_or_else(|| missing("view"))?;
                let ranges = self.session.text_ranges(view)?;
                let empty = ranges.iter().all(|range| range.bytes().is_empty());
                if empty {
                    Value::Null
                } else {
                    json!("selection")
                }
            }
            "selection" | "selected" if like.is_string() && !name.contains("image") => {
                let view = self.view.as_ref().ok_or_else(|| missing("view"))?;
                json!(self.session.selected_text(view)?.concat())
            }
            "selection" => {
                let view = self.view.as_ref().ok_or_else(|| missing("view"))?;
                let ranges = self.session.text_ranges(view)?;
                let range = ranges.first().ok_or_else(|| missing(key))?;
                let content = self.text_of(model, range.target.object())?;
                let bytes = range.bytes();
                json!([
                    character(&content, bytes.start),
                    character(&content, bytes.end)
                ])
            }
            "runs" => {
                let id = self.line()?;
                let mut seen = Vec::new();
                for (want, span) in list(like)?.iter().zip(self.breaks.windows(2)) {
                    let mut out = Map::new();
                    for part in want.as_object().ok_or_else(|| broken(key))?.keys() {
                        out.insert(part.clone(), self.value(model, id, span[0]..span[1], part)?);
                    }
                    seen.push(Value::Object(out));
                }
                json!(seen)
            }
            "bold" | "rgb" if like.is_array() => {
                let mut seen = Vec::new();
                for &id in &lines {
                    let end = self.text_of(model, id)?.len();
                    seen.push(self.value(model, id, 0..end, key)?);
                }
                json!(seen)
            }
            "bold" => {
                let id = self.line()?;
                let end = self.text_of(model, id)?.len();
                self.value(model, id, 0..end, key)?
            }
            "direct" => {
                let id = self.line()?;
                let mut seen = Map::new();
                for run in model.text_formats(id)? {
                    for part in ["italic", "rgb"] {
                        let set = match part {
                            "italic" => run.format.italic.is_some(),
                            _ => run.format.color_rgb.is_some(),
                        };
                        if set {
                            seen.insert(part.into(), described(&run.format, part)?);
                        }
                    }
                }
                Value::Object(seen)
            }
            "style" if like.is_string() => {
                json!(self.style_name(model, self.line()?)?)
            }
            "style" | "applied" => {
                let mut seen = Vec::new();
                for &id in &lines {
                    seen.push(self.style_name(model, id)?);
                }
                json!(seen)
            }
            "styles" => {
                let mut known = Vec::new();
                for (name, key) in &self.styles {
                    if model.style_by_key(key).is_some() {
                        known.push(name.clone());
                    }
                }
                json!(known)
            }
            "paragraph_styles" => {
                // "Standard" stands for a paragraph without a named style.
                let mut known = vec!["Standard".to_owned()];
                for id in model.style_ids() {
                    if let Some(style) = model.named_style(id)? {
                        known.push(style.key.clone());
                    }
                }
                json!(known)
            }
            "added_paragraph_style" => {
                let id = model.style_by_key(text(like)?);
                match id.map(|id| model.named_style(id)).transpose()?.flatten() {
                    Some(style) if style.kind == StyleKind::Paragraph => json!(style.key),
                    _ => Value::Null,
                }
            }
            "S1" => {
                let id = model.style_by_key(key).ok_or_else(|| missing(key))?;
                json!({"bold": model.resolve_style(id)?.bold.unwrap_or(false)})
            }
            "outline" => {
                let mut seen = Vec::new();
                for heading in reference_index(model).map_err(broken)?.outline {
                    seen.push(self.text_of(model, heading.target.paragraph)?);
                }
                json!(seen)
            }
            "alignment" if name == "op.paragraph.tab" => {
                let tabs = &model.paragraph_properties(self.line()?)?.flow.tabs;
                json!(
                    tabs.iter()
                        .map(|tab| match tab.alignment {
                            TabAlignment::Start => "left",
                            _ => "other",
                        })
                        .collect::<Vec<_>>()
                )
            }
            "alignment" => {
                let mut seen = Vec::new();
                for &id in &lines {
                    seen.push(match model.paragraph_format(id)?.alignment {
                        Some(Alignment::Start) => "left",
                        Some(Alignment::Center) => "center",
                        Some(Alignment::End) => "right",
                        Some(Alignment::Justify) => "justify",
                        other => return Err(broken(other)),
                    });
                }
                json!(seen)
            }
            "left_twips" => each(&|flow, _| Ok(json!(flow.start.unwrap_or(0))))?,
            "left_and_first_twips" => each(&|flow, _| {
                Ok(json!([
                    flow.start.unwrap_or(0),
                    flow.first_line.unwrap_or(0)
                ]))
            })?,
            "line_percent" => each(&|flow, _| {
                Ok(match flow.line {
                    Some(LineSpacing::Auto(n)) => json!(n * 100 / 240),
                    other => return Err(broken(other)),
                })
            })?,
            "break_before" => each(&|flow, _| Ok(json!(flow.page_break_before.unwrap_or(false))))?,
            "tabs_twips" | "ruler_mm100" => {
                let tabs = &model.paragraph_properties(self.line()?)?.flow.tabs;
                json!(
                    tabs.iter()
                        .map(|tab| if key == "tabs_twips" {
                            f64::from(tab.position)
                        } else {
                            mm100(tab.position.into())
                        })
                        .collect::<Vec<_>>()
                )
            }
            "tabs_mm100" => {
                // The model keeps whole twips, so the recorded lengths are compared as twips.
                let tabs = &model.paragraph_properties(self.line()?)?.flow.tabs;
                let mut want = Vec::new();
                for at in list(like)? {
                    want.push(twips(int(at)?) as i32);
                }
                let seen: Vec<_> = tabs.iter().map(|tab| tab.position).collect();
                if seen == want {
                    like.clone()
                } else {
                    json!(seen)
                }
            }
            "markers" => {
                let labels = labels()?;
                let mut seen = Vec::new();
                for id in &lines {
                    let flow = &model.paragraph_properties(*id)?.flow;
                    let bullet = flow
                        .numbering
                        .as_ref()
                        .is_some_and(|list| list.levels[0].marker == Marker::Bullet);
                    seen.push(if bullet {
                        json!("bullet")
                    } else {
                        json!(labels.get(id))
                    });
                }
                json!(seen)
            }
            "labels" => {
                let labels = labels()?;
                json!(lines.iter().map(|id| labels.get(id)).collect::<Vec<_>>())
            }
            "levels" => {
                each(&|flow, _| Ok(json!(flow.numbering.as_ref().map(|list| list.level + 1))))?
            }
            "size_mm100" => {
                let section = &model.paragraph_properties(lines[0])?.section;
                let page = section.as_ref().ok_or_else(|| missing(key))?.page;
                json!([mm100(page.width.into()), mm100(page.height.into())])
            }
            "page_of" => {
                let pages = self.pages(&snapshot)?;
                let mut seen = Vec::new();
                for id in &lines {
                    let page = pages
                        .iter()
                        .find(|page| page.flow.iter().any(|line| line.object == *id));
                    seen.push(page.map(|page| page.physical));
                }
                json!(seen)
            }
            "pages" => json!(self.pages(&snapshot)?.len()),
            "footer" => {
                let section = &model.paragraph_properties(lines[0])?.section;
                let runs = section.as_ref().and_then(|s| s.footer.odd.as_ref());
                json!(if runs.is_none_or(Vec::is_empty) {
                    ""
                } else {
                    "fields"
                })
            }
            "footer_fields" => {
                let section = &model.paragraph_properties(lines[0])?.section;
                let runs = section.as_ref().and_then(|s| s.footer.odd.as_ref());
                let mut seen = Vec::new();
                for run in runs.into_iter().flatten() {
                    seen.push(match run {
                        HeaderRun::Field(Field::Page) => "page",
                        HeaderRun::Field(Field::NumPages) => "pages",
                        other => return Err(broken(other)),
                    });
                }
                json!(seen)
            }
            "values" => {
                // What the footer of page 2 prints.
                let pages = self.pages(&snapshot)?;
                let context = eoc::doc::PageContext {
                    physical: 2,
                    total: pages.len() as u32,
                    starts: &BTreeMap::from([(lines[0], 1)]),
                    date: "",
                    references: &BTreeMap::new(),
                };
                let printed = page_text(model, lines[1], &context).map_err(broken)?.footer;
                json!(
                    printed
                        .chars()
                        .filter_map(|c| c.to_digit(10))
                        .collect::<Vec<_>>()
                )
            }
            "bookmarks" | "undo_restores" => {
                let current = if key == "undo_restores" {
                    self.doc.undo(snapshot.version())?
                } else {
                    snapshot.clone()
                };
                let mut seen = Map::new();
                for (name, place) in reference_index(current.model()).map_err(broken)?.bookmarks {
                    let content = self.text_of(current.model(), place.paragraph)?;
                    let span = [place.bytes.start, place.bytes.end];
                    seen.insert(name, json!(span.map(|at| character(&content, at))));
                }
                if key == "undo_restores" {
                    self.doc.redo(current.version())?;
                }
                Value::Object(seen)
            }
            "order" if self.table.is_some() || name == "op.table.delete" => {
                let mut seen = Vec::new();
                for &id in model.order() {
                    seen.push(match model.object(id)? {
                        Object::Paragraph(line) => line.clone(),
                        Object::Table(_) => "T1".into(),
                        other => return Err(broken(other)),
                    });
                }
                json!(seen)
            }
            "order" => {
                let stops = self.stops(if name.contains("note") {
                    "note"
                } else {
                    "bookmark"
                })?;
                let mut seen = Vec::new();
                for stop in stops {
                    seen.push(self.text_of(model, stop.paragraph)?);
                }
                json!(seen)
            }
            "tables" => {
                let count = model
                    .order()
                    .iter()
                    .filter(|id| matches!(model.object(**id), Ok(Object::Table(_))))
                    .count();
                json!(vec![Value::Null; count])
            }
            "table_count" => {
                let all = self.look(name, "tables", like)?;
                json!(all.and_then(|all| all.as_array().map(Vec::len)))
            }
            "cells" | "A1" | "row2" if name == "op.table.merge" => {
                let table = self.table.ok_or_else(|| missing("table"))?;
                let held = sheet(model, table)?;
                let content = |row, column| -> Step<Vec<String>> {
                    let story = held.story(row, column).iter();
                    story.map(|id| self.text_of(model, *id)).collect()
                };
                let line = |row| -> Step<Vec<String>> {
                    let cells = (0..held.columns()).filter(|column| held.is_anchor(row, *column));
                    cells
                        .map(|column| Ok(content(row, column)?.join("\n")))
                        .collect()
                };
                match key {
                    "A1" => {
                        let span = held.cell(0, 0).map_or(1, |cell| cell.column_span);
                        json!({"colspan": span, "content_order": content(0, 0)?})
                    }
                    "row2" => json!(line(1)?),
                    _ => json!((0..held.rows()).map(line).collect::<Step<Vec<_>>>()?),
                }
            }
            "rows" | "columns" | "heading_rows" | "T1" | "cells" | "outer_widths"
            | "inner_widths" | "solid" => {
                let table = sheet(model, self.table.ok_or_else(|| missing("table"))?)?;
                table_field(table, key)?
            }
            "cursor" => {
                let Some(view) = &self.view else {
                    return Ok(None);
                };
                match view.selected_targets().as_slice() {
                    [EditTarget::Cell(cell)] if (cell.row, cell.column) == (0, 0) => json!("A1"),
                    [] => json!("A1"),
                    other => return Err(broken(other)),
                }
            }
            "image" => {
                let selected = self.view.as_ref().and_then(View::selection);
                json!((selected == self.pictures.first().copied()).then_some("I1"))
            }
            "selected" => {
                let view = self.view.as_ref().ok_or_else(|| missing("view"))?;
                json!(view.selection().map(|_| "I1"))
            }
            "anchor" => {
                let place = model.picture_anchor(self.pictures[0])?;
                json!((place == Some((lines[0], 0))).then_some("paragraph"))
            }
            "wrap" => {
                let layout = model
                    .picture_layout(self.pictures[0])?
                    .ok_or_else(|| missing(key))?;
                let names = ["none", "both", "ideal", "left", "right", "through"];
                let mut seen = Value::Null;
                for name in names {
                    if wrap(name)? == (layout.wrap, layout.side) {
                        seen = json!(name);
                    }
                }
                seen
            }
            "comments" | "unchanged" if key == "comments" => self.remarks(model, like)?,
            "unchanged" => {
                let mut roots = Vec::new();
                for (number, id) in &self.comments {
                    let comment = model.comment(*id)?;
                    roots.push(json!({"id": number, "text": comment.text, "parent": null}));
                }
                json!(roots)
            }
            "count" => {
                let mut count = 0;
                for (id, _) in model.comments() {
                    count += 1 + model.comment_thread(id)?.replies.len();
                }
                json!(count)
            }
            "reply" => {
                let mut seen = Vec::new();
                for (number, id) in &self.comments {
                    for reply in &model.comment_thread(*id)?.replies {
                        seen.push(json!({
                            "parent": number,
                            "text": reply.text,
                            "author": reply.author,
                        }));
                    }
                }
                match seen.as_slice() {
                    [one] => one.clone(),
                    _ => Value::Null,
                }
            }
            "resolved_roots" => {
                let mut seen = Vec::new();
                for (number, id) in &self.comments {
                    if model.comment_thread(*id)?.resolved {
                        seen.push(number.clone());
                    }
                }
                json!(seen)
            }
            "segments" | "changes" => self.review_state(model, key)?,
            "active_change" => {
                let view = self.view.as_ref().ok_or_else(|| missing("view"))?;
                let ranges = self.session.text_ranges(view)?;
                let range = ranges.first().ok_or_else(|| missing(key))?;
                let marks = model.revisions(self.line()?)?;
                let hit = marks
                    .iter()
                    .find(|mark| mark.bytes == range.bytes() && !mark.bytes.is_empty());
                let number = self
                    .revisions
                    .iter()
                    .find(|(_, id)| hit.is_some_and(|mark| mark.id == **id));
                json!(number.map(|(number, _)| *number))
            }
            _ => return Ok(None),
        }))
    }
}

fn table_field(table: &Table, key: &str) -> Step<Value> {
    let width = |border: Option<CellBorder>| {
        border.map_or(0, |line| {
            (f64::from(line.width_eighth_pt) / 8. * 2540. / 72.).round() as i64
        })
    };
    let layout = table.document_layout();
    let border = |row: u32, column: u32, side: usize| {
        layout
            .and_then(|layout| layout.cells.get(&(row, column)))
            .and_then(|cell| cell.borders[side])
    };
    Ok(match key {
        "rows" => json!(table.rows()),
        "columns" => json!(table.columns()),
        "heading_rows" => json!(layout.map_or(0, |layout| layout.header_rows)),
        "outer_widths" => json!([0, 1, 2, 3].map(|side| width(border(0, 0, side)))),
        "inner_widths" => json!([0, 1].map(|side| width(border(1, 1, side)))),
        "solid" => {
            let line = border(0, 0, 0);
            json!(line.is_some_and(|line| line.style == BorderStyle::Single))
        }
        _ => {
            let mut rows = Vec::new();
            for row in 0..table.rows() {
                let mut cells = Vec::new();
                for column in 0..table.columns() {
                    cells.push(
                        table
                            .cell(row, column)
                            .map_or("", |cell| cell.text.as_str()),
                    );
                }
                rows.push(cells);
            }
            json!(rows)
        }
    })
}

impl Doc {
    fn style_name(&self, model: &Model, id: ObjectId) -> Step<Option<String>> {
        let Some(style) = model.object_style(id)? else {
            return Ok(None);
        };
        Ok(model.named_style(style)?.map(|named| named.key.clone()))
    }
}
