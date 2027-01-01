use std::fmt::Write;

use eoc::model::{MediaSource, Model, Object, Shape, SlideMedia, Snapshot, Table};

// Allocation order differs between load paths, so every handle is renamed by first appearance.
fn rename(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut seen: Vec<&str> = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("Id(") {
        let start = at + 3;
        let digits = rest[start..].bytes().take_while(u8::is_ascii_digit).count();
        out.push_str(&rest[..start]);
        let value = &rest[start..start + digits];
        if digits > 0 && rest[start + digits..].starts_with(')') {
            let index = seen
                .iter()
                .position(|old| *old == value)
                .unwrap_or_else(|| {
                    seen.push(value);
                    seen.len() - 1
                });
            write!(out, "{index}").unwrap();
        } else {
            out.push_str(value);
        }
        rest = &rest[start + digits..];
    }
    out + rest
}

fn table(out: &mut String, table: &Table) {
    writeln!(out, "table {}x{}", table.rows(), table.columns()).unwrap();
    for ((row, column), cell) in table.cells() {
        writeln!(
            out,
            "{row},{column} {cell:?} {:?} {:?}",
            table.value(row, column),
            table.formula_kind(row, column)
        )
        .unwrap();
    }
    for ((row, column), code) in table.number_formats() {
        writeln!(out, "format {row},{column} {code:?}").unwrap();
    }
    writeln!(
        out,
        "{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}",
        table.document_layout(),
        table.grid(),
        table.annotations(),
        table.filters(),
        table.formula_regions(),
        table.structured_tables(),
        table.pivots(),
        table.print_settings()
    )
    .unwrap();
}

// Media bytes stay in the container during a block-wise read. paths() compares the bytes themselves.
fn media(value: Option<&SlideMedia>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    let mut value = value.clone();
    if let MediaSource::Embedded { mime, .. } | MediaSource::Part { mime, .. } = &value.source {
        value.source = MediaSource::Online(mime.clone());
    }
    format!("{value:?}")
}

fn write_model(out: &mut String, model: &Model) {
    for &id in model.order() {
        match model.object(id).unwrap() {
            Object::Table(value) => table(out, value),
            Object::Drawing(drawing) => {
                writeln!(out, "{drawing:?}").unwrap();
                if let Shape::Picture(picture) = &drawing.shape {
                    writeln!(out, "{:x}", super::rng::digest(picture.data.bytes())).unwrap();
                }
            }
            object => writeln!(out, "{object:?}").unwrap(),
        }
        writeln!(
            out,
            "{id:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
            model.object_style(id),
            model.paragraph_format(id),
            model.text_formats(id),
            model.paragraph_properties(id),
            model.revisions(id),
            model.drawing_style(id),
            model.picture_layout(id),
            model.picture_anchor(id),
            model.picture_layer(id),
            model.slide_of(id),
            model.sheet(id)
        )
        .unwrap();
        if model.slide_of(id).unwrap().is_some() {
            writeln!(
                out,
                "{:?} {:?} {:?} {:?} {}",
                model.slide_frame(id),
                model.slide_link(id),
                model.box_design(id),
                model.slide_object_settings(id),
                media(model.slide_media(id).unwrap())
            )
            .unwrap();
        }
    }
    for (id, comment) in model.comments() {
        writeln!(out, "{id:?} {comment:?} {:?}", model.comment_thread(id)).unwrap();
    }
    for &id in model.slides() {
        writeln!(
            out,
            "{id:?} {:?} {:?} {:?} {:?} {:?}",
            model.slide_settings(id),
            model.slide_notes(id),
            model.slide_transition(id),
            model.slide_animations(id),
            model.page_design(id)
        )
        .unwrap();
    }
    for id in model.style_ids() {
        writeln!(out, "{:?} {:?}", model.style(id), model.named_style(id)).unwrap();
    }
    for name in model.defined_names() {
        writeln!(out, "{name:?}").unwrap();
    }
    for cell in model.cached_formula_cells() {
        writeln!(out, "{cell:?} {:?}", model.formula_cache(cell)).unwrap();
    }
    writeln!(
        out,
        "{:?} {:?} {:?} {:?} {:?} {:?} {:?}",
        model.theme(),
        model.document_language(),
        model.word_settings(),
        model.slide_size(),
        model.slide_sections(),
        model.custom_shows(),
        model.calculation_settings()
    )
    .unwrap();
}

pub fn content(snapshot: &Snapshot) -> String {
    let mut out = String::new();
    write_model(&mut out, snapshot.model());
    rename(&out)
}

pub fn text(snapshot: &Snapshot) -> String {
    let model = snapshot.model();
    let mut out = String::new();
    for &id in model.order() {
        match model.object(id).unwrap() {
            Object::Paragraph(text) => out.push_str(text),
            Object::Table(table) => {
                for (_, cell) in table.cells() {
                    out.push_str(&cell.text);
                    out.push('\u{1}');
                }
            }
            Object::Drawing(drawing) => {
                if let Shape::TextBox(text) = &drawing.shape {
                    out.push_str(text);
                }
            }
            _ => {}
        }
        out.push('\u{1}');
    }
    out
}

// Every expected string must appear, in order. The generator is the item-by-item reference reader.
pub fn contains(text: &str, expect: &[String]) -> Result<(), String> {
    let mut rest = text;
    for (index, value) in expect.iter().enumerate() {
        let at = rest
            .find(value.as_str())
            .ok_or_else(|| format!("text {index} of {} is lost: {value:?}", expect.len()))?;
        rest = &rest[at + value.len()..];
    }
    Ok(())
}
