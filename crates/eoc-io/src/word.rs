pub(crate) mod diagnostics;
mod divide;
mod equations;
mod fonts;
use properties::styles;
mod controls;
mod flow;
pub(crate) mod theme;
pub(crate) fn repeatable_numbering(node: Node<'_, '_>, w: &str) -> bool {
    node.has_tag_name((w, "numPr")) && flow::repeatable(node, w)
}
pub(crate) mod order;
mod picture;
mod properties;
mod references;
pub(crate) use references::Lists;
mod review;
mod runs;
mod sections;
pub(crate) use sections::{RunningText, running_texts};
mod table;
mod undrawn;
mod unread;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{CellAddress, Equation, Model, Object, ObjectId, StoryId, StyleId, Table};
use roxmltree::Node;

use crate::opc::{Builder, Opc};
use crate::xml::{self, Edits};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Parts, Result};

pub(crate) use divide::divide_source;
pub(crate) use review::join_source;

const SPACE: (&str, &str) = ("http://www.w3.org/XML/1998/namespace", "space");

pub(crate) fn blank(b: &mut Builder) -> Result<()> {
    let ns = b.class.word();
    let kind = b.class.as_str();
    b.main(
        "word/document.xml",
        format!(
            r#"<w:document xmlns:w="{ns}" w:conformance="{kind}"><w:body><w:p/></w:body></w:document>"#
        ),
    )?;
    Ok(())
}

pub(crate) fn read(
    book: &Opc<'_>,
    range: Range<usize>,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<usize> {
    let body = body(book.tree().root_element(), book.class)?;
    let w = book.class.word();
    let index = diagnostics::Index::new(book, body, model)?;
    let mut unread = unread::Recorder::body(book.main, body, w);
    let sheet = book.styles()?;
    sections::read_settings(book, model, remaining)?;
    let theme_faces = theme::read(book, model)?;
    let default = styles::read(
        sheet.as_ref().map(|d| d.root_element()),
        w,
        model,
        remaining,
    )?;
    let table_styles = table::Styles::new(sheet.as_ref().map(|d| d.root_element()), book.class)?
        .with_theme(model.theme());
    let (table_margins, table_indent) = table_styles.defaults(remaining)?;
    if table_margins != [None; 4] || table_indent.is_some() {
        let mut settings = model.word_settings().clone();
        (settings.table_margins, settings.table_indent) = (table_margins, table_indent);
        model.set_word_settings(settings)?;
    }
    let fonts = fonts::Styles::new(sheet.as_ref().map(|doc| doc.root_element()), w, theme_faces);
    model.set_default_fonts(fonts.default_fonts(w)?);
    if let Some(family) = fonts.default_asian() {
        let mut settings = model.word_settings().clone();
        settings.default_asian_font = Some(family.to_owned());
        model.set_word_settings(settings)?;
    }
    let undrawn = undrawn::Reader::new(book, sheet.as_ref().map(|doc| doc.root_element()))?;
    let mut total: usize = 0;
    let mut refs = references::Reader::default();
    refs.separators(book, model, remaining, range.start == 0)?;
    let shared = Shared {
        tables: &table_styles,
        fonts: &fonts,
        undrawn: &undrawn,
        default,
    };
    let mut part = Part {
        refs,
        ..Part::new(book, body, index, default)
    };
    for top in blocks(body, w) {
        let held = range.contains(&total.saturating_sub(1));
        unread.gap(model, top.range().start, w, held)?;
        let table = top.has_tag_name((w, "tbl"));
        if !table && !top.has_tag_name((w, "p")) {
            if held {
                part.index.block(model, top, w)?;
                unread.block(model, top, w)?;
            }
            continue;
        }
        if !range.contains(&total) {
            part.seen.index += if table { cell_paragraphs(top, w) } else { 1 };
            part.seen.body += usize::from(!table);
            total += 1;
            continue;
        }
        part.block(&shared, top, None, &mut unread, model, remaining)?;
        total += 1;
    }
    unread.gap(
        model,
        usize::MAX,
        w,
        range.contains(&total.saturating_sub(1)),
    )?;
    flow::read(
        book,
        body,
        w,
        &part.seen.paragraphs,
        model,
        sheet.as_ref().map(|doc| doc.root_element()),
    )?;
    sections::read(book, body, w, &part.seen.bodies, model, &shared)?;
    if range.start == 0 {
        undrawn.around(book, model)?;
    }
    // One batch names what the styles of the whole body state.
    if range.contains(&0)
        && let Some(sheet) = &sheet
        && let Some(part) = book.single_related(book.main, "styles")?
    {
        undrawn::styles(model, &part, sheet.root_element(), body, w)?;
    }
    Ok(total)
}

/// What the readers of all parts take from the styles.
pub(super) struct Shared<'s, 'a, 'i> {
    tables: &'s table::Styles<'a, 'i>,
    fonts: &'s fonts::Styles<'a, 'i>,
    undrawn: &'s undrawn::Reader,
    default: Option<StyleId>,
}

/// The paragraphs that were read, by their number in the part and by that among the paragraphs of the body alone.
#[derive(Default)]
struct Seen {
    paragraphs: Vec<(usize, ObjectId)>,
    index: usize,
    bodies: Vec<(usize, ObjectId)>,
    body: usize,
}

/// A part with blocks: the document itself, a header or a footer.
struct Part<'b, 'a, 'i> {
    book: &'b Opc<'a>,
    w: &'static str,
    fields: Vec<Range<usize>>,
    index: diagnostics::Index<'i>,
    main: std::sync::Arc<str>,
    refs: references::Reader<'a>,
    review: review::Reader<'a>,
    images: picture::Images<'i>,
    seen: Seen,
}

impl<'b, 'a, 'i> Part<'b, 'a, 'i> {
    fn new(
        book: &'b Opc<'a>,
        root: Node<'i, '_>,
        index: diagnostics::Index<'i>,
        default: Option<StyleId>,
    ) -> Self {
        let w = book.class.word();
        Self {
            book,
            w,
            fields: runs::fields(root, w),
            index,
            main: book.main.into(),
            refs: references::Reader::default(),
            review: review::Reader::new(default),
            images: picture::Images::default(),
            seen: Seen::default(),
        }
    }

    /// Reads a paragraph or table with everything in it into the body or to the end of a story.
    fn block(
        &mut self,
        shared: &Shared<'_, '_, '_>,
        top: Node<'i, '_>,
        story: Option<StoryId>,
        unread: &mut unread::Recorder<'_, '_>,
        model: &mut Model,
        remaining: &mut usize,
    ) -> Result<()> {
        let Self {
            book,
            w,
            fields,
            index,
            main,
            refs,
            review,
            images,
            seen,
        } = self;
        let w = *w;
        book.load_images(book.main, top)?;
        let mut pending: Vec<(Node<'_, '_>, Option<StoryId>)> = vec![(top, story)];
        while let Some((p, story)) = pending.pop() {
            if p.has_tag_name((w, "tbl")) {
                let Some(shape) = table::shape(p, w)? else {
                    index.block(model, p, w)?;
                    unread.table(model, p, w)?;
                    continue;
                };
                let grid = shared.tables.read(p, &shape, remaining)?;
                let id = append(model, story, Object::Table(grid))?;
                index.object(model, p, w, id)?;
                if let Some(option) = table::unknown(p, w) {
                    index.option(model, option, id)?;
                }
                let span = p.range();
                let i = fields.partition_point(|r| r.end <= span.start);
                // A field that reaches across the edge of the table belongs to no paragraph alone.
                if fields[i..]
                    .iter()
                    .take_while(|r| r.start < span.end)
                    .any(|r| r.start < span.start || r.end > span.end)
                {
                    model.report(
                        eoc_model::DiagnosticKind::UnsupportedObject,
                        eoc_model::Location::Object(id),
                    )?;
                }
                for &((row, column), tc) in shape.cells.iter().rev() {
                    let cell = CellAddress {
                        table: id,
                        row,
                        column,
                    };
                    let inner: Vec<_> = blocks(tc, w).collect();
                    pending.extend(
                        inner
                            .into_iter()
                            .rev()
                            .map(|block| (block, Some(cell.into()))),
                    );
                }
                continue;
            }
            if !p.has_tag_name((w, "p")) {
                index.block(model, p, w)?;
                unread.block(model, p, w)?;
                continue;
            }
            let objects = inline(p, book.class, fields, remaining)?;
            let mut owner = None;
            if !standalone(p, &objects) {
                let Paragraph { text, segments } = collect(p, w)?;
                *remaining = remaining
                    .checked_sub(text.len() + size_of::<Object>())
                    .ok_or(Error::Limit)?;
                let id = append(model, story, Object::Paragraph(text))?;
                seen.paragraphs.push((seen.index, id));
                if story.is_none() {
                    seen.bodies.push((seen.body, id));
                }
                let format = properties::paragraph(p, w);
                if format != Default::default() {
                    model.set_paragraph_format(id, format)?;
                }
                runs::record(model, id, &segments, remaining)?;
                properties::record(model, id, p, &segments, w, shared.default, remaining)?;
                flow::read_breaks(&segments, w, model, id, remaining)?;
                owner = Some((id, segments));
            }
            for item in &objects {
                match item {
                    Inline::Picture(frame) => {
                        let object = frame.read(book, images, remaining)?;
                        let id = append(model, story, object)?;
                        let layout = frame.layout(book.class)?;
                        *remaining = remaining
                            .checked_sub(
                                size_of::<eoc_model::PictureLayout>()
                                    + layout.contour.len() * size_of::<(i32, i32)>(),
                            )
                            .ok_or(Error::Limit)?;
                        model.set_picture_layout(id, layout)?;
                        if let Some(layer) = frame.layer(book.class)? {
                            model.set_picture_layer(id, layer)?;
                        }
                        if let Some(style) = frame.style() {
                            *remaining = remaining
                                .checked_sub(size_of::<eoc_model::DrawingStyle>())
                                .ok_or(Error::Limit)?;
                            model.set_drawing_style(id, style)?;
                        }
                        if let Some((paragraph, segments)) = &owner {
                            let byte = picture::byte_at(segments, frame.node);
                            model.set_picture_anchor(id, *paragraph, byte)?;
                        }
                        index.picture(book, model, frame.node, id)?;
                    }
                    Inline::Equation(node, value, look) => {
                        let id = append(model, story, Object::Equation(value.clone()))?;
                        if let Some((paragraph, segments)) = &owner {
                            let byte = picture::byte_at(segments, *node);
                            model.set_picture_anchor(id, *paragraph, byte)?;
                        }
                        index.object(model, *node, w, id)?;
                        if let Some(look) = look {
                            index.option(model, *look, id)?;
                        }
                    }
                }
            }
            if let Some((id, segments)) = owner {
                // Content locks reject later reference changes, including those of the source itself.
                refs.read(book, p, &segments, id, model, remaining)?;
                controls::read(p, &segments, w, id, model)?;
                review.read(book, p, &segments, id, model, remaining)?;
                for ctl in &model.paragraph_properties(id)?.controls {
                    *remaining = remaining
                        .checked_sub(
                            size_of::<eoc_model::ContentControl>()
                                + ctl.tag.len()
                                + ctl.alias.as_ref().map_or(0, String::len),
                        )
                        .ok_or(Error::Limit)?;
                }
                index.paragraph(book, model, p, id, &objects)?;
                undrawn::paragraph(model, main, p, w, (id, model.cell_of(id).is_some()))?;
                unread.paragraph(model, p, w, id, &objects)?;
                shared.undrawn.read(model, main, p, w, Some(id))?;
                shared.fonts.record(model, id, p, &segments, w)?;
            }
            seen.index += 1;
            seen.body += usize::from(story.is_none());
        }
        Ok(())
    }
}

/// Reads a header or footer part into the story of its section. Nothing of it is counted in the body.
pub(super) fn read_running(
    book: &Opc<'_>,
    path: &str,
    story: StoryId,
    shared: &Shared<'_, '_, '_>,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<()> {
    let view = book.view(path)?;
    let w = view.class.word();
    let root = view.tree().root_element();
    let index = diagnostics::Index::read(&view, root)?;
    let mut unread = unread::Recorder::story(path, story);
    let mut part = Part::new(&view, root, index, shared.default);
    for top in blocks(root, w) {
        if top.has_tag_name((w, "p")) || top.has_tag_name((w, "tbl")) {
            part.block(shared, top, Some(story), &mut unread, model, remaining)?;
        } else {
            part.index.block(model, top, w)?;
            unread.block(model, top, w)?;
        }
    }
    flow::read(book, root, w, &part.seen.paragraphs, model, None)
}

/// Adds a block to the body or to the end of a story.
fn append(model: &mut Model, story: Option<StoryId>, object: Object) -> Result<ObjectId> {
    let Some(story) = story else {
        return Ok(model.insert(object)?);
    };
    let end = model.story(story)?.len();
    Ok(model.insert_in_story(story, end, object)?)
}

fn collect_units<'a, 'i>(container: Node<'a, 'i>, w: &'static str, out: &mut Vec<Node<'a, 'i>>) {
    for node in blocks(container, w) {
        if node.has_tag_name((w, "p")) {
            out.push(node);
        } else if node.has_tag_name((w, "tbl")) {
            out.push(node);
            if let Ok(Some(shape)) = table::shape(node, w) {
                for (_, cell) in shape.cells {
                    collect_units(cell, w, out);
                }
            }
        }
    }
}

/// Paragraphs of the body and of all cells that are read, in the order of `Model::walk`.
pub(crate) fn paragraphs<'a, 'i>(
    body: Node<'a, 'i>,
    w: &'static str,
) -> impl Iterator<Item = Node<'a, 'i>> {
    let mut units = Vec::new();
    collect_units(body, w, &mut units);
    units.into_iter().filter(move |n| n.has_tag_name((w, "p")))
}

fn cell_paragraphs(table: Node<'_, '_>, w: &'static str) -> usize {
    let cells = table::shape(table, w).ok().flatten().map(|s| s.cells);
    let cells = cells.into_iter().flatten();
    cells.map(|(_, cell)| paragraphs(cell, w).count()).sum()
}

enum Inline<'a, 'i> {
    Picture(picture::Frame<'a, 'i>),
    /// With the first font setting of the equation that we do not show.
    Equation(Node<'a, 'i>, Equation, Option<Node<'a, 'i>>),
}

impl<'a, 'i> Inline<'a, 'i> {
    fn node(&self) -> Node<'a, 'i> {
        match self {
            Self::Picture(frame) => frame.node,
            Self::Equation(node, ..) => *node,
        }
    }
}

fn inline<'a, 'i>(
    p: Node<'a, 'i>,
    class: Conformance,
    fields: &[Range<usize>],
    remaining: &mut usize,
) -> Result<Vec<Inline<'a, 'i>>> {
    let mut items: Vec<_> = picture::frames(p, class, fields)?
        .into_iter()
        .map(Inline::Picture)
        .collect();
    equations::collect(p, class, fields, remaining, &mut items)?;
    items.sort_unstable_by_key(|item| item.node().range().start);
    Ok(items)
}

fn standalone(p: Node<'_, '_>, items: &[Inline<'_, '_>]) -> bool {
    match items {
        [Inline::Picture(frame)] => picture::standalone(p, std::slice::from_ref(frame)),
        [Inline::Equation(node, ..)] => {
            p.attributes().len() == 0 && p.children().all(|n| n == *node || whitespace(n))
        }
        _ => false,
    }
}

fn wrapper(node: Node<'_, '_>) -> bool {
    node.tag_name().namespace()
        == Some("http://schemas.openxmlformats.org/markup-compatibility/2006")
        && matches!(
            node.tag_name().name(),
            "AlternateContent" | "Choice" | "Fallback"
        )
}

pub(crate) fn blocks<'a, 'i>(
    body: Node<'a, 'i>,
    w: &'static str,
) -> impl Iterator<Item = Node<'a, 'i>> {
    body.descendants().skip(1).filter(move |node| {
        if !node.is_element() || wrapper(*node) || !xml::selected(*node) {
            return false;
        }
        let mut parent = xml::parent(*node);
        while let Some(content) = parent.filter(|p| p.has_tag_name((w, "sdtContent"))) {
            let Some(control) = xml::parent(content).filter(|p| p.has_tag_name((w, "sdt"))) else {
                return false;
            };
            parent = xml::parent(control);
        }
        parent == Some(body)
    })
}

/// Changed formats of paragraphs whose text is only written together with their marks.
#[derive(Default)]
pub(crate) struct Late {
    units: Vec<ObjectId>,
    formats: BTreeMap<ObjectId, properties::Difference>,
}

impl Late {
    fn write(&self, book: &Opc<'_>, after: &Model, out: &mut Parts) -> Result<()> {
        if self.formats.is_empty() {
            return Ok(());
        }
        let text = out.text(book.main)?;
        let text = properties::write_changed(text, book.class, after, &self.units, &self.formats)?;
        out.set(book.main, text)
    }
}

pub(crate) fn write(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<Late> {
    // Their plain text can be changed, but single blocks of headers and footers are not written yet.
    if !after.keeps_running_blocks(before) {
        return Err(Error::Unrepresentable);
    }
    let original = book.xml(book.main)?;
    let (updated, late) = encode(book, before, after, out)?;
    if updated != original {
        out.set(book.main, updated)?;
    }
    Ok(late)
}

pub(crate) fn paragraph_ids(
    book: &Opc<'_>,
    out: &Parts,
    after: &Model,
) -> Result<Vec<(usize, ObjectId)>> {
    let doc = xml::parse(out.text(book.main)?)?;
    ids_in(body(doc.root_element(), book.class)?, book.class, after)
}

/// The paragraphs of a body and its cells that hold the state of this model.
fn paragraph_places<'a, 'i>(
    body: Node<'a, 'i>,
    class: Conformance,
    model: &Model,
) -> Result<Vec<(Node<'a, 'i>, ObjectId)>> {
    let ids = ids_in(body, class, model)?;
    let mut ids = ids.into_iter().peekable();
    let found = paragraphs(body, class.word())
        .enumerate()
        .filter_map(|(index, p)| {
            let (_, id) = ids.next_if(|(i, _)| *i == index)?;
            Some((p, id))
        });
    Ok(found.collect())
}

fn ids_in(body: Node<'_, '_>, class: Conformance, after: &Model) -> Result<Vec<(usize, ObjectId)>> {
    let fields = runs::fields(body, class.word());
    let layout = picture::Layout::new(body, class, after, after, &fields)?;
    let mut ids = Vec::new();
    let mut index = 0;
    for id in layout.target {
        match after.object(id)? {
            Object::Table(_) => continue,
            Object::Paragraph(_) => ids.push((index, id)),
            _ => {}
        }
        index += 1;
    }
    Ok(ids)
}

/// Paragraphs of the body alone with their index among them.
pub(crate) fn body_ids(
    book: &Opc<'_>,
    out: &Parts,
    after: &Model,
) -> Result<Vec<(usize, ObjectId)>> {
    let doc = xml::parse(out.text(book.main)?)?;
    let body = body(doc.root_element(), book.class)?;
    let fields = runs::fields(body, book.class.word());
    let layout = picture::Layout::new(body, book.class, after, after, &fields)?;
    let mut ids = Vec::new();
    let mut index = 0;
    for id in layout.target {
        if after.cell_of(id).is_some() {
            continue;
        }
        match after.object(id)? {
            Object::Table(_) => continue,
            Object::Paragraph(_) => ids.push((index, id)),
            _ => {}
        }
        index += 1;
    }
    Ok(ids)
}

pub(crate) fn write_structure(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    late: &Late,
    out: &mut Parts,
) -> Result<()> {
    let initial = out.clone();
    references::write(book, before, after, out)?;
    references::drop_notes(book, before, after, out)?;
    late.write(book, after, out)?;
    review::write(book, before, after, out)?;
    theme::write(book, before, after, out)?;
    styles::write(book, before, after, out)?;
    controls::write(book, before, after, out)?;
    flow::write(book, before, after, out)?;
    sections::write(book, before, after, out)?;
    review::write_earlier(book, before, after, out)?;
    out.check_size()?;
    crate::opc::check_word_structure(&initial, out)
}

pub(crate) fn body<'a, 'input>(
    root: Node<'a, 'input>,
    class: Conformance,
) -> Result<Node<'a, 'input>> {
    let w = class.word();
    if !root.has_tag_name((w, "document"))
        || root
            .attribute((w, "conformance"))
            .is_some_and(|c| c != class.as_str())
    {
        return Err(Error::InvalidPackage);
    }
    let mut bodies = xml::children(root).filter(|node| node.has_tag_name((w, "body")));
    let body = bodies.next().ok_or(Error::InvalidPackage)?;
    if bodies.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    Ok(body)
}

struct Segment<'a, 'input> {
    node: Node<'a, 'input>,
    bytes: Range<usize>,
}

#[derive(Default)]
struct Paragraph<'a, 'input> {
    text: String,
    segments: Vec<Segment<'a, 'input>>,
}

fn preserves_space(node: Node<'_, '_>) -> Result<bool> {
    match node.ancestors().find_map(|n| n.attribute(SPACE)) {
        Some("preserve") => Ok(true),
        Some("default") | None => Ok(false),
        _ => Err(Error::InvalidXml),
    }
}

fn xml_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// Markup between a paragraph and its runs that shows them.
fn visible(n: Node<'_, '_>, w: &str) -> bool {
    wrapper(n)
        || n.tag_name().namespace() == Some(w)
            && matches!(
                n.tag_name().name(),
                "hyperlink"
                    | "ins"
                    | "moveTo"
                    | "sdt"
                    | "sdtContent"
                    | "fldSimple"
                    | "smartTag"
                    | "customXml"
                    | "dir"
                    | "bdo"
            )
}

fn collect<'a, 'input>(p: Node<'a, 'input>, w: &str) -> Result<Paragraph<'a, 'input>> {
    let mut paragraph = Paragraph::default();
    let mut instructions = Vec::new();
    for run in p
        .descendants()
        .filter(|n| n.has_tag_name((w, "r")) && xml::selected(*n))
    {
        if !run
            .ancestors()
            .skip(1)
            .take_while(|n| *n != p)
            .all(|n| visible(n, w))
        {
            continue;
        }
        for node in xml::children(run).filter(|n| n.tag_name().namespace() == Some(w)) {
            if node.tag_name().name() == "fldChar" {
                match node.attribute((w, "fldCharType")) {
                    Some("begin") => {
                        if instructions.len() == 64 {
                            return Err(Error::Limit);
                        }
                        instructions.push(true);
                    }
                    Some("separate") => {
                        if let Some(state) = instructions.last_mut() {
                            *state = false;
                        }
                    }
                    Some("end") => {
                        instructions.pop();
                    }
                    _ => {}
                }
                continue;
            }
            if instructions.contains(&true)
                && (instructions.last() == Some(&false)
                    || run
                        .ancestors()
                        .take_while(|n| *n != p)
                        .any(|n| n.has_tag_name((w, "fldSimple"))))
            {
                continue;
            }
            let start = paragraph.text.len();
            match node.tag_name().name() {
                "t" => {
                    if references::citation(node, w)? {
                        continue;
                    }
                    let mut text = String::new();
                    for child in node.children() {
                        if child.is_element() {
                            return Err(Error::InvalidXml);
                        }
                        if child.is_text() {
                            text.push_str(child.text().ok_or(Error::InvalidXml)?);
                        }
                    }
                    paragraph.text.push_str(if preserves_space(node)? {
                        &text
                    } else {
                        text.trim_matches(xml_space)
                    });
                }
                "tab" => paragraph.text.push('\t'),
                "br" | "cr" => paragraph.text.push('\n'),
                "noBreakHyphen" => paragraph.text.push('\u{2011}'),
                "softHyphen" => paragraph.text.push('\u{ad}'),
                _ => continue,
            }
            paragraph.segments.push(Segment {
                node,
                bytes: start..paragraph.text.len(),
            });
        }
    }
    Ok(paragraph)
}

pub(crate) fn prefix(parent: Node<'_, '_>, w: &str) -> Result<String> {
    if parent.lookup_namespace_uri(None) == Some(w) {
        Ok(String::new())
    } else {
        let name = parent.lookup_prefix(w).ok_or(Error::InvalidPackage)?;
        Ok(format!("{name}:"))
    }
}

pub(crate) fn content(prefix: &str, text: &str) -> Result<String> {
    let mut output = String::new();
    for part in text.split_inclusive(['\n', '\t']) {
        let (plain, control) = if let Some(s) = part.strip_suffix('\n') {
            (s, Some("br"))
        } else if let Some(s) = part.strip_suffix('\t') {
            (s, Some("tab"))
        } else {
            (part, None)
        };
        if !plain.is_empty() {
            let value = xml::escape(plain)?;
            output.push_str(&format!(
                r#"<{prefix}t xml:space="preserve">{value}</{prefix}t>"#
            ));
        }
        if let Some(tag) = control {
            output.push_str(&format!("<{prefix}{tag}/>"));
        }
        if output.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    Ok(output)
}

fn model_text(model: &Model, id: ObjectId) -> Result<&str> {
    match model.object(id)? {
        Object::Paragraph(text) => Ok(text),
        _ => Err(Error::Unrepresentable),
    }
}

pub(crate) fn new_paragraph(prefix: &str, text: &str) -> Result<String> {
    if text.is_empty() {
        return Ok(format!("<{prefix}p/>"));
    }
    let inner = content(prefix, text)?;
    Ok(format!(
        "<{prefix}p><{prefix}r>{inner}</{prefix}r></{prefix}p>"
    ))
}

fn whitespace(node: Node<'_, '_>) -> bool {
    node.is_text() && node.text().is_some_and(|s| s.chars().all(xml_space))
}

fn last_rendered_page_break(node: Node<'_, '_>, w: &str) -> bool {
    node.has_tag_name((w, "lastRenderedPageBreak"))
        && !node.has_children()
        && node.attributes().len() == 0
}

fn simple_content(node: Node<'_, '_>, w: &str) -> bool {
    if last_rendered_page_break(node, w) {
        return true;
    }
    if node.has_tag_name((w, "t")) {
        return node.children().all(|n| n.is_text())
            && node
                .attributes()
                .all(|a| (a.namespace(), a.name()) == (Some(SPACE.0), SPACE.1));
    }
    whitespace(node)
        || (node.tag_name().namespace() == Some(w)
            && matches!(
                node.tag_name().name(),
                "tab" | "br" | "cr" | "softHyphen" | "noBreakHyphen"
            )
            && !node.has_children()
            && node.attributes().all(|a| {
                node.has_tag_name((w, "br"))
                    && a.namespace() == Some(w)
                    && a.name() == "type"
                    && matches!(a.value(), "page" | "column" | "textWrapping")
            }))
}

fn simple_run(node: Node<'_, '_>, w: &str) -> bool {
    whitespace(node)
        || (node.has_tag_name((w, "r"))
            && node.attributes().len() == 0
            && node.children().all(|n| simple_content(n, w)))
}

fn fill_empty(p: Node<'_, '_>, w: &str, value: &str, edits: &mut Edits) -> Result<()> {
    if p.has_tag_name((w, "p"))
        && p.children().all(|child| {
            whitespace(child)
                || child.has_tag_name((w, "pPr"))
                || child.has_tag_name((w, "r"))
                    && child.children().all(|n| {
                        whitespace(n)
                            || n.has_tag_name((w, "rPr"))
                            || n.has_tag_name((w, "drawing"))
                    })
        })
        && let Some(first) = p
            .children()
            .filter(|n| n.has_tag_name((w, "r")))
            .flat_map(|n| n.children())
            .find(|n| n.has_tag_name((w, "drawing")))
    {
        let run = first.parent_element().ok_or(Error::InvalidXml)?;
        let at = first.range().start;
        edits.replace(at..at, content(&prefix(run, w)?, value)?);
        return Ok(());
    }
    let mut run = None;
    for node in xml::children(p).filter(|n| n.is_element() && !n.has_tag_name((w, "pPr"))) {
        if run.is_some()
            || !node.has_tag_name((w, "r"))
            || xml::children(node).any(|n| {
                n.is_element() && !n.has_tag_name((w, "rPr")) && !last_rendered_page_break(n, w)
            })
        {
            return Err(Error::Unrepresentable);
        }
        run = Some(node);
    }
    if let Some(r) = run {
        if r.children().any(wrapper) {
            return Err(Error::Unrepresentable);
        }
        edits.append(r, content(&prefix(r, w)?, value)?)
    } else {
        if p.children().any(wrapper) {
            return Err(Error::Unrepresentable);
        }
        let name = prefix(p, w)?;
        let inner = content(&name, value)?;
        edits.append(p, format!("<{name}r>{inner}</{name}r>"))
    }
}

pub(crate) fn set_text(node: Node<'_, '_>, w: &str, value: &str, edits: &mut Edits) -> Result<()> {
    let run = node.parent_element().ok_or(Error::InvalidXml)?;
    if !node.has_tag_name((w, "t")) {
        if !simple_content(node, w) {
            return Err(Error::Unrepresentable);
        }
        edits.replace(node.range(), content(&prefix(run, w)?, value)?);
        return Ok(());
    }
    if node.children().any(|n| !n.is_text()) {
        return Err(Error::Unrepresentable);
    }
    let (first, rest) = value.split_at(value.find(['\n', '\t']).unwrap_or(value.len()));
    if (first.starts_with(xml_space) || first.ends_with(xml_space)) && !preserves_space(node)? {
        if let Some(space) = node.attribute_node(SPACE) {
            edits.replace(space.range(), r#"xml:space="preserve""#.to_owned());
        } else {
            let raw = &node.document().input_text()[node.range()];
            let end = raw
                .find(|c| xml_space(c) || c == '/' || c == '>')
                .ok_or(Error::InvalidXml)?;
            let at = node.range().start + end;
            edits.replace(at..at, r#" xml:space="preserve""#.to_owned());
        }
    }
    edits.set_inner(node, xml::escape(first)?)?;
    if !rest.is_empty() {
        let end = node.range().end;
        edits.replace(end..end, content(&prefix(run, w)?, rest)?);
    }
    Ok(())
}

fn update(
    p: Node<'_, '_>,
    w: &str,
    old: &str,
    new: &str,
    ranges: Option<&[runs::Span]>,
    edits: &mut Edits,
) -> Result<()> {
    let Paragraph { text, segments } = collect(p, w)?;
    if text != old {
        return Err(Error::InvalidPackage);
    }
    if p.descendants()
        .any(|n| n.has_tag_name((w, "fldChar")) && xml::selected(n))
    {
        return Err(Error::Unrepresentable);
    }
    if old.is_empty()
        && let Some(node) = xml::children(p).find(|c| c.has_tag_name((w, "sdt")))
    {
        let content = xml::children(node)
            .find(|n| n.has_tag_name((w, "sdtContent")))
            .ok_or(Error::Unrepresentable)?;
        if !controls::editable(content, p, w)? {
            return Err(Error::Unrepresentable);
        }
        if let Some(text) = content.descendants().find(|n| n.has_tag_name((w, "t"))) {
            return set_text(text, w, new, edits);
        }
        return fill_empty(content, w, new, edits);
    }
    if segments.is_empty() {
        return fill_empty(p, w, new, edits);
    }
    if let Some(ranges) = ranges {
        return runs::write(p, w, &segments, old, new, ranges, edits);
    }
    let (range, inserted) = eoc_model::text_change(old, new);
    let (first, last) = if range.is_empty() {
        if !p
            .children()
            .all(|n| n.has_tag_name((w, "pPr")) || simple_run(n, w))
            && segments.windows(2).any(|pair| {
                pair[0].bytes.end == range.start
                    && pair[1].bytes.start == range.start
                    && !p.document().input_text()
                        [pair[0].node.range().end..pair[1].node.range().start]
                        .trim()
                        .is_empty()
            })
        {
            return Err(Error::Unrepresentable);
        }
        let index = segments
            .iter()
            .position(|s| {
                s.node.has_tag_name((w, "t"))
                    && s.bytes.start <= range.start
                    && range.start <= s.bytes.end
            })
            .or_else(|| segments.iter().position(|s| s.bytes.end >= range.start))
            .ok_or(Error::InvalidXml)?;
        (index, index)
    } else {
        let first = segments.partition_point(|s| s.bytes.end <= range.start);
        let end = segments.partition_point(|s| s.bytes.start < range.end);
        (first, end - 1)
    };
    let start = &segments[first];
    let end = &segments[last];
    let run = xml::parent(start.node).ok_or(Error::InvalidXml)?;
    let parent = xml::parent(run).ok_or(Error::InvalidXml)?;
    if parent != p
        && !controls::editable(parent, p, w)?
        && !(parent.has_tag_name((w, "hyperlink")) && xml::parent(parent) == Some(p))
    {
        return Err(Error::Unrepresentable);
    }
    if first != last {
        let safe = if xml::parent(end.node) == Some(run) {
            run.children()
                .all(|n| n.has_tag_name((w, "rPr")) || simple_content(n, w))
        } else {
            p.children()
                .all(|n| n.has_tag_name((w, "pPr")) || simple_run(n, w))
        };
        if !safe {
            return Err(Error::Unrepresentable);
        }
    }
    let value = [
        &old[start.bytes.start..range.start],
        inserted,
        &old[range.end..end.bytes.end],
    ]
    .concat();
    set_text(start.node, w, &value, edits)?;
    for segment in &segments[first + 1..last + 1] {
        set_text(segment.node, w, "", edits)?;
    }
    Ok(())
}

fn repeatable(p: Node<'_, '_>, w: &str) -> bool {
    p.descendants().all(|n| {
        if n.is_text() {
            return whitespace(n) || n.parent_element().is_some_and(|a| a.has_tag_name((w, "t")));
        }
        if n.tag_name().namespace() != Some(w) {
            return false;
        }
        if let Some(parent) = n.parent_element() {
            if parent.has_tag_name((w, "pPr")) && flow::repeatable(n, w) {
                return true;
            }
            if matches!(parent.tag_name().name(), "tabs" | "numPr")
                && parent
                    .parent_element()
                    .is_some_and(|pr| pr.has_tag_name((w, "pPr")))
            {
                return matches!(
                    (parent.tag_name().name(), n.tag_name().name()),
                    ("tabs", "tab") | ("numPr", "ilvl" | "numId")
                );
            }
        }
        if plain_format(n, w) {
            return true;
        }
        match n.tag_name().name() {
            "lastRenderedPageBreak" => true,
            "t" | "br" | "cr" | "tab" | "noBreakHyphen" | "softHyphen" => simple_content(n, w),
            "p" | "r" | "pPr" | "rPr" => n
                .attributes()
                .all(|a| numbered(&a) || a.namespace() == Some(w) && a.name().starts_with("rsid")),
            "pStyle" | "rStyle" | "jc" | "outlineLvl" | "b" | "i" | "u" | "bCs" | "iCs"
            | "noProof" | "webHidden" | "color" | "sz" | "szCs" | "strike" | "highlight"
            | "vertAlign" | "vanish" => n
                .attributes()
                .all(|a| a.namespace() == Some(w) && a.name() == "val"),
            "lang" => {
                !n.has_children()
                    && n.attributes().all(|a| {
                        a.namespace() == Some(w) && matches!(a.name(), "val" | "eastAsia" | "bidi")
                    })
            }
            "rFonts" => n.attributes().all(|a| {
                a.namespace() == Some(w)
                    && matches!(
                        a.name(),
                        "ascii"
                            | "hAnsi"
                            | "eastAsia"
                            | "cs"
                            | "hint"
                            | "asciiTheme"
                            | "hAnsiTheme"
                            | "eastAsiaTheme"
                            | "cstheme"
                    )
            }),
            _ => false,
        }
    })
}

/// Whether nothing outside the paragraph depends on it. Links that point at it stay, and sections and notes follow it later.
fn removable(p: Node<'_, '_>, w: &str) -> bool {
    !p.descendants().any(|n| {
        n.tag_name().namespace() == Some(w)
            && matches!(
                n.tag_name().name(),
                "commentReference" | "ins" | "del" | "moveFrom" | "moveTo"
            )
    })
}

/// Word numbers paragraphs for itself. A copy gets new numbers when Word saves it.
fn numbered(attr: &roxmltree::Attribute<'_, '_>) -> bool {
    attr.namespace() == Some("http://schemas.microsoft.com/office/word/2010/wordml")
        && matches!(attr.name(), "paraId" | "textId")
}

/// Formatting that refers to nothing else in the document.
fn plain_format(n: Node<'_, '_>, w: &str) -> bool {
    let format = |a: &Node<'_, '_>| a.has_tag_name((w, "pPr")) || a.has_tag_name((w, "rPr"));
    let tied = |name: &str| {
        name.ends_with("Change")
            || matches!(
                name,
                "numPr" | "ilvl" | "numId" | "ins" | "del" | "moveFrom" | "moveTo" | "sectPr"
            )
    };
    n.ancestors().skip(1).any(|a| format(&a))
        && !tied(n.tag_name().name())
        && n.attributes()
            .all(|a| a.namespace().is_none_or(|ns| ns == w) && !a.name().eq_ignore_ascii_case("id"))
}

fn anchored(p: Node<'_, '_>, w: &str) -> bool {
    p.descendants().any(|n| {
        wrapper(n)
            || (n.tag_name().namespace() == Some(w)
                && matches!(
                    n.tag_name().name(),
                    "sectPr"
                        | "sdt"
                        | "fldSimple"
                        | "commentReference"
                        | "ins"
                        | "del"
                        | "moveFrom"
                        | "moveTo"
                ))
    })
}

fn encode(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<(String, Late)> {
    let source = book.xml(book.main)?;
    let class = book.class;
    let doc = xml::parse(source)?;
    let body = body(doc.root_element(), class)?;
    let w = class.word();
    let fields = runs::fields(body, w);
    let codes = runs::codes(body, w);
    let layout = picture::Layout::new(body, class, before, after, &fields)?;
    let skipped = order::opaque_blocks(before, book.main);
    let lists = references::Lists::new(body, w)?;
    let changed = touched(before, after, &layout)?;
    let mut encoder = Encoder {
        class,
        body,
        before,
        after,
        codes: &codes,
        layout: &layout,
        skipped: &skipped,
        lists: &lists,
        changed: &changed,
        old: containers(before, layout.original()),
        new: containers(after, &layout.target),
        pictures: picture::Writer::new(book, out, before, after, doc.root_element()),
        formats: BTreeMap::new(),
        late: BTreeMap::new(),
    };
    let terminal = xml::children(body).find(|n| n.has_tag_name((w, "sectPr")));
    let mut edits = Edits::default();
    encoder.container(body, terminal, [None, None], &mut edits)?;
    let Encoder {
        mut pictures,
        formats,
        late,
        ..
    } = encoder;
    let text = edits.apply(source)?;
    let text = if !formats.is_empty() {
        properties::write_changed(&text, class, after, &layout.target, &formats)?
    } else {
        text
    };
    let text = pictures.write_anchors(&layout, text)?;
    let late = Late {
        units: layout.target,
        formats: late,
    };
    Ok((text, late))
}

/// Blocks by the cell that holds them. None stands for the body.
type Containers = BTreeMap<Option<CellAddress>, Vec<ObjectId>>;

fn containers(model: &Model, ids: &[ObjectId]) -> Containers {
    let mut result = Containers::new();
    for &id in ids {
        result.entry(model.cell_of(id)).or_default().push(id);
    }
    result
}

/// Changed blocks and every table around one, whose own object can still be the same.
fn touched(
    before: &Model,
    after: &Model,
    layout: &picture::Layout<'_, '_>,
) -> Result<BTreeSet<ObjectId>> {
    let mut result = layout.changed().clone();
    for id in after.walk() {
        if before.object(id).is_ok()
            && !layout.changed().contains(&id)
            && !order::differs(before, after, id)?
        {
            continue;
        }
        let mut cell = after.cell_of(id);
        while let Some(outer) = cell {
            result.insert(outer.table);
            cell = after.cell_of(outer.table);
        }
    }
    Ok(result)
}

struct Encoder<'e, 'a, 'i, 'b> {
    class: Conformance,
    body: Node<'a, 'i>,
    before: &'e Model,
    after: &'e Model,
    codes: &'e [Range<usize>],
    layout: &'e picture::Layout<'a, 'i>,
    skipped: &'e BTreeSet<usize>,
    lists: &'e references::Lists,
    changed: &'e BTreeSet<ObjectId>,
    old: Containers,
    new: Containers,
    pictures: picture::Writer<'e, 'b>,
    formats: BTreeMap<ObjectId, properties::Difference>,
    late: BTreeMap<ObjectId, properties::Difference>,
}

type Origin<'a, 'i> = Option<(ObjectId, Node<'a, 'i>)>;

impl<'a, 'i> Encoder<'_, 'a, 'i, '_> {
    /// Writes the blocks of the body or of one cell. Everything between them stays as it is.
    fn container(
        &mut self,
        node: Node<'a, 'i>,
        terminal: Option<Node<'a, 'i>>,
        [from, to]: [Option<CellAddress>; 2],
        edits: &mut Edits,
    ) -> Result<()> {
        let w = self.class.word();
        let old = self.old.get(&from).cloned().unwrap_or_default();
        let new = self.new.get(&to).cloned().unwrap_or_default();
        let structural = old != new;
        let (layout, lists) = (self.layout, self.lists);
        let nodes = self.sources(node).into_iter().enumerate();
        let nodes = nodes.map(|(index, node)| order::SourceParagraph {
            node,
            fixed: structural && anchored(node, w),
            repeatable: structural
                && (node.has_tag_name((w, "tbl"))
                    || old.get(index).is_some_and(|&id| layout.repeatable(id))
                    || repeatable(node, w)),
            removable: structural && node.has_tag_name((w, "p")) && removable(node, w),
            entry: match lists.role(node).filter(|_| structural) {
                Some(role @ (references::Role::Middle | references::Role::Last)) => {
                    Some(order::Entry {
                        removable: references::removable(node, w),
                        closing: (role == references::Role::Last).then(|| references::closing(w)),
                    })
                }
                _ => None,
            },
        });
        let original = order::Sequence {
            model: self.before,
            units: &old,
            changed: None,
        };
        let target = order::Sequence {
            model: self.after,
            units: &new,
            changed: Some(self.changed),
        };
        order::write(
            node,
            terminal,
            nodes,
            original,
            target,
            edits,
            |origin, id| self.block(origin, id),
        )
    }

    fn sources(&self, container: Node<'a, 'i>) -> Vec<Node<'a, 'i>> {
        let w = self.class.word();
        let read = |n: &Node<'a, 'i>| {
            n.has_tag_name((w, "p"))
                || n.has_tag_name((w, "tbl")) && !self.skipped.contains(&n.range().start)
        };
        blocks(container, w).filter(read).collect()
    }

    fn block(&mut self, origin: Origin<'a, 'i>, id: ObjectId) -> Result<String> {
        let (before, after, class) = (self.before, self.after, self.class);
        let w = class.word();
        match after.object(id)? {
            Object::Table(grid) => return self.table(origin, id, grid),
            Object::Equation(value) => {
                return equations::standalone(self.body, class, self.layout, before, origin, value);
            }
            Object::Drawing(_) => return self.pictures.standalone(self.layout, origin, id),
            _ => {}
        }
        let value = model_text(after, id)?;
        if let Some((source, node)) = origin
            && let Some(reformatted) = review::defer(before, source, after, id, node, w)?
        {
            if reformatted {
                let change = properties::paragraph_difference(before, after, id)?;
                self.formats.insert(id, change);
            }
            return Ok(node.document().input_text()[node.range()].to_owned());
        }
        let change = properties::difference(before, origin.map(|(id, _)| id), after, id)?;
        if change.any()
            && !references::implicit_formats(before, origin.map(|(id, _)| id), after, id)?
        {
            self.formats.insert(id, change);
        }
        let Some((source_id, node)) = origin else {
            return new_paragraph(&prefix(self.body, w)?, value);
        };
        let original = model_text(before, source_id)?;
        let ranges = after.text_edits(id);
        let mut local = Edits::default();
        if source_id != id {
            for attr in node.attributes().filter(numbered) {
                local.replace(attr.range(), String::new());
            }
        }
        self.pictures
            .paragraph(self.layout, source_id, node, &mut local)?;
        if references::defer((before, source_id), (after, id), node, w)? {
            self.late.extend(self.formats.remove_entry(&id));
            return local.apply_node(node);
        }
        if original == value && ranges.is_none_or(|runs| runs.iter().all(|(a, b)| a == b)) {
            return local.apply_node(node);
        }
        // The result of a field is text like any other. Its code is not, even where it looks so.
        let start = node.range().start;
        if self.codes.iter().any(|code| code.contains(&start)) {
            return Err(Error::Unrepresentable);
        }
        update(node, w, original, value, ranges, &mut local)?;
        local.apply_node(node)
    }

    fn table(&mut self, origin: Origin<'a, 'i>, id: ObjectId, grid: &Table) -> Result<String> {
        let (before, class) = (self.before, self.class);
        let w = class.word();
        let Some((source, node)) = origin else {
            return self.new_table(id, grid, &BTreeMap::new());
        };
        let Object::Table(original) = before.object(source)? else {
            return Err(Error::Unrepresentable);
        };
        if !node.has_tag_name((w, "tbl")) {
            return Err(Error::Unrepresentable);
        }
        if original == grid && !self.changed.contains(&id) {
            return Ok(node.document().input_text()[node.range()].to_owned());
        }
        let cell = |table, (row, column)| Some(CellAddress { table, row, column });
        if table::same_grid(original, grid) {
            return table::update(node, original, grid, class, &mut |tc, at, edits| {
                self.container(tc, None, [cell(source, at), cell(id, at)], edits)
            });
        }
        // Another prefix for the main namespace would change the meaning of copied blocks.
        if table::bound(node, class)
            || !matches!(node.lookup_namespace_uri(Some("w")), Some(ns) if ns == w)
        {
            return Err(Error::Unrepresentable);
        }
        let shape = table::shape(node, w)?.ok_or(Error::Unrepresentable)?;
        let mut sources = BTreeMap::new();
        for (at, tc) in shape.cells {
            let ids = self.old.get(&cell(source, at)).into_iter().flatten();
            sources.extend(ids.copied().zip(self.sources(tc)));
        }
        self.new_table(id, grid, &sources)
    }

    /// Writes a table anew, with the markup of the blocks it kept.
    fn new_table(
        &mut self,
        id: ObjectId,
        grid: &Table,
        sources: &BTreeMap<ObjectId, Node<'a, 'i>>,
    ) -> Result<String> {
        table::write(grid, self.class, &mut |(row, column)| {
            let cell = CellAddress {
                table: id,
                row,
                column,
            };
            let mut text = String::new();
            for block in self.new.get(&Some(cell)).cloned().unwrap_or_default() {
                let source = self.after.copy_source(block).unwrap_or(block);
                let origin = sources.get(&source).map(|&node| (source, node));
                text.push_str(&self.block(origin, block)?);
            }
            Ok(text)
        })
    }
}

#[cfg(test)]
mod tests {
    use eoc_model::{DiagnosticKind, Document, Location, ModelError, Transaction};

    use super::*;
    use Conformance::{Strict, Transitional};

    const OLD: &str = "初版往返校验文本";
    const NEW: &str = "修订后往返校验文本";

    fn load(source: &str, class: Conformance) -> Result<Model> {
        let mut model = Model::default();
        let mut parts = crate::opc::blank(crate::DocumentApp::Doc, class)?;
        parts.set("word/document.xml", source.to_owned())?;
        let mut budget = MAX_EXPANDED_BYTES;
        read(&Opc::open(&parts)?, 0..usize::MAX, &mut model, &mut budget)?;
        Ok(model)
    }

    fn rewrite(
        source: &str,
        class: Conformance,
        apply: impl FnOnce(&mut Transaction<'_>, &[ObjectId]) -> std::result::Result<(), ModelError>,
    ) -> Result<String> {
        let doc = Document::new(load(source, class)?)?;
        let before = doc.snapshot()?;
        let after = doc.edit(before.version(), |tx| apply(tx, before.model().order()))?;
        let mut parts = crate::opc::blank(crate::DocumentApp::Doc, class)?;
        parts.set("word/document.xml", source.to_owned())?;
        encode(
            &Opc::open(&parts)?,
            before.model(),
            after.model(),
            &mut parts.clone(),
        )
        .map(|(text, _)| text)
    }

    fn check(source: &str, class: Conformance, values: &[&str]) -> Result<()> {
        let model = load(source, class)?;
        let actual = model
            .order()
            .iter()
            .map(|&id| model_text(&model, id))
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(actual, values);
        Ok(())
    }

    #[test]
    fn paragraph_identity_keeps_extensions_and_clones_only_the_source_style() -> Result<()> {
        let marked = r#"<w:p x:k='A'><x:z x:k="B"/><w:r><w:t x:q="C">1</w:t></w:r></w:p>"#;
        let bold = r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>1</w:t></w:r></w:p>"#;
        let deleted = "<w:p><w:r><w:t>0</w:t></w:r></w:p>";
        for class in [Strict, Transitional] {
            let w = class.word();
            let original = format!("{marked}{bold}{deleted}");
            let source = format!(
                r#"<w:document xmlns:w="{w}" xmlns:x="urn:x"><w:body>{original}<w:sectPr/></w:body></w:document>"#
            );
            let output = rewrite(&source, class, |tx, ids| {
                tx.move_to(ids[1], 0)?;
                tx.replace(ids[0], Object::Paragraph("2".into()))?;
                let copy = tx.duplicate(ids[1])?;
                tx.replace(copy, Object::Paragraph("3".into()))?;
                tx.remove(ids[2])?;
                Ok(())
            })?;
            let expected = [bold, &marked.replace('1', "2"), &bold.replace('1', "3")].concat();
            assert_eq!(output, source.replace(&original, &expected));
            check(&output, class, &["1", "2", "3"])?;
        }
        Ok(())
    }

    #[test]
    fn a_copy_never_loses_an_unknown_attribute_or_repeats_a_bookmark() -> Result<()> {
        let w = Strict.word();
        let source = format!(
            r#"<w:document xmlns:w="{w}" xmlns:x="urn:x"><w:body>
            <w:p x:k="A"><w:r><w:t>0</w:t></w:r></w:p>
            <w:p><w:bookmarkStart w:id="1" w:name="A"/><w:r><w:t>1</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
            <w:p><w:hyperlink w:anchor="A"><w:r><w:t>2</w:t></w:r></w:hyperlink></w:p>
            </w:body></w:document>"#
        );
        for index in 0..3 {
            assert_eq!(
                rewrite(&source, Strict, |tx, ids| tx
                    .duplicate(ids[index])
                    .map(drop)),
                Err(Error::Unrepresentable)
            );
            // Deleting a paragraph takes all of it, as in Word.
            let left = rewrite(&source, Strict, |tx, ids| tx.remove(ids[index]).map(drop))?;
            let mut values = vec!["0", "1", "2"];
            values.remove(index);
            check(&left, Strict, &values)?;
        }
        assert_eq!(
            rewrite(&source, Strict, |tx, ids| tx.move_to(ids[2], 0)),
            Err(Error::Unrepresentable)
        );
        check(&source, Strict, &["0", "1", "2"])
    }

    #[test]
    fn range_across_paragraphs_guards_plain_middle_slots() -> Result<()> {
        let w = Strict.word();
        let source = format!(
            r#"<w:document xmlns:w="{w}"><w:body>
            <w:p><w:bookmarkStart w:id="1" w:name="A"/></w:p>
            <w:p><w:r><w:t>1</w:t></w:r></w:p>
            <w:p><w:bookmarkEnd w:id="1"/></w:p>
            <w:p><w:r><w:t>2</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        assert_eq!(
            rewrite(&source, Strict, |tx, ids| tx.remove(ids[1]).map(drop)),
            Err(Error::Unrepresentable)
        );
        let result = rewrite(&source, Strict, |tx, ids| tx.remove(ids[3]).map(drop))?;
        check(&result, Strict, &["", "1", ""])
    }

    #[test]
    fn only_selected_mc_paragraphs_runs_and_text_are_read_and_patched() -> Result<()> {
        for class in [Strict, Transitional] {
            let w = class.word();
            let source = format!(
                r#"<w:document xmlns:w="{w}" xmlns:m="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:x="urn:x"><w:body>
                <m:AlternateContent><m:Choice Requires="w"><w:p><w:r><w:t>1</w:t></w:r></w:p></m:Choice>
                <m:Fallback><w:p><w:hyperlink w:anchor="Q"><w:r><w:t>7</w:t></w:r></w:hyperlink></w:p></m:Fallback></m:AlternateContent>
                <w:p><m:AlternateContent><m:Choice Requires="x"><w:r><w:fldChar w:fldCharType="begin"/><w:t>8</w:t></w:r></m:Choice>
                <m:Fallback><w:r><w:t>2</w:t></w:r></m:Fallback></m:AlternateContent></w:p>
                <w:p><w:r><m:AlternateContent><m:Choice Requires="w"><w:t>3</w:t></m:Choice>
                <m:Fallback><w:t>9</w:t></m:Fallback></m:AlternateContent></w:r></w:p>
                </w:body></w:document>"#
            );
            check(&source, class, &["1", "2", "3"])?;
            assert_eq!(load(&source, class)?.diagnostics().count(), 0);
            let output = rewrite(&source, class, |tx, ids| {
                for (&id, value) in ids.iter().zip(["4", "5", "6"]) {
                    tx.replace(id, Object::Paragraph(value.into()))?;
                }
                Ok(())
            })?;
            let expected = source
                .replace(">1<", ">4<")
                .replace(">2<", ">5<")
                .replace(">3<", ">6<");
            assert_eq!(output, expected);
            check(&output, class, &["4", "5", "6"])?;
            assert_eq!(
                rewrite(&source, class, |tx, ids| tx.remove(ids[0]).map(drop)),
                Err(Error::Unrepresentable)
            );
        }
        Ok(())
    }

    #[test]
    fn localized_edit_leaves_other_runs_unknown_xml_and_tables_intact() -> Result<()> {
        for class in [Strict, Transitional] {
            let ns = class.word();
            let source = format!(
                r#"<x:document xmlns:x="{ns}" xmlns:w="urn:x"><x:body>
                <x:p><x:pPr><x:jc x:val="center"/></x:pPr><w:t>{OLD}</w:t>
                <x:r><x:t>{OLD}</x:t><x:tab/></x:r><x:bookmarkStart x:name="x" x:id="1"/>
                <x:r><x:rPr><x:b/></x:rPr><x:t w:a='>'>{OLD}</x:t></x:r>
                <x:bookmarkEnd x:id="1"/><!--1--></x:p>
                <x:tbl><x:tr><x:tc><x:p><x:r><x:t>{OLD}</x:t></x:r></x:p></x:tc></x:tr></x:tbl>
                <x:p/><x:sectPr/></x:body></x:document>"#
            );
            let model = load(&source, class)?;
            let [first, table, last] = *model.order() else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(model_text(&model, first)?, format!("{OLD}\t{OLD}"));
            assert_eq!(model_text(&model, last)?, "");
            let Object::Table(grid) = model.object(table)? else {
                return Err(Error::InvalidPackage);
            };
            let cell = CellAddress {
                table,
                row: 0,
                column: 0,
            };
            let &[line] = model.story(cell)? else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(grid.cells().count(), 0);
            assert_eq!(model_text(&model, line)?, OLD);
            let result = rewrite(&source, class, |tx, ids| {
                tx.replace(ids[0], Object::Paragraph(format!("{OLD}\t{NEW}")))
            })?;
            assert_eq!(
                result,
                source.replace(&format!("'>'>{OLD}"), &format!("'>'>{NEW}"))
            );
            let loaded = load(&result, class)?;
            assert_eq!(
                model_text(&loaded, loaded.order()[0])?,
                format!("{OLD}\t{NEW}")
            );
            assert_eq!(
                loaded.plain_table(loaded.order()[1])?,
                model.plain_table(table)?
            );
            assert_eq!(model_text(&loaded, loaded.order()[2])?, "");
        }
        Ok(())
    }

    #[test]
    fn empty_elements_preserve_spaces_unicode_and_xml_characters() -> Result<()> {
        let ns = Strict.word();
        let source = format!(
            r#"<document xmlns="{ns}"><body><p/><p><r/></p><p><r><rPr><i/></rPr><t/></r></p>
            <p><r><t xml:space="default"> {OLD} </t></r></p><sectPr/></body></document>"#
        );
        check(&source, Strict, &["", "", "", OLD])?;
        let text = format!(" {NEW} <&>\"'\t\n\r ");
        let result = rewrite(&source, Strict, |tx, ids| {
            for &id in ids {
                tx.replace(id, Object::Paragraph(text.clone()))?;
            }
            Ok(())
        })?;
        assert!(result.contains("<rPr><i/></rPr>"));
        assert!(result.contains("&lt;&amp;&gt;&quot;&apos;</t><tab/><br/>"));
        assert!(!result.contains("xml:space=\"default\""));
        check(&result, Strict, &[text.as_str(); 4])?;
        let next = rewrite(&result, Strict, |tx, ids| {
            tx.replace(ids[2], Object::Paragraph(OLD.into()))
        })?;
        check(&next, Strict, &[&text, &text, OLD, &text])
    }

    #[test]
    fn insert_between_and_after_paragraphs_before_the_final_section() -> Result<()> {
        let w = Transitional.word();
        let source = format!(r#"<document xmlns="{w}"><body><p/><p/><sectPr/></body></document>"#);
        let result = rewrite(&source, Transitional, |tx, ids| {
            let id = tx.insert(Object::Paragraph(NEW.into()))?;
            tx.move_to(id, 1)?;
            tx.replace(ids[1], Object::Paragraph(OLD.into()))?;
            tx.insert(Object::Paragraph(String::new()))?;
            Ok(())
        })?;
        assert!(result.ends_with("<p/><sectPr/></body></document>"));
        check(&result, Transitional, &["", NEW, OLD, ""])?;
        let next = rewrite(&result, Transitional, |tx, ids| {
            tx.remove(ids[1])?;
            Ok(())
        })?;
        check(&next, Transitional, &["", OLD, ""])?;
        let empty = format!(r#"<a:document xmlns:a="{w}"><a:body/></a:document>"#);
        let added = rewrite(&empty, Transitional, |tx, ids| {
            assert!(ids.is_empty());
            tx.insert(Object::Paragraph(OLD.into()))?;
            Ok(())
        })?;
        check(&added, Transitional, &[OLD])
    }

    #[test]
    fn unsupported_blocks_fields_and_objects_leave_link_text_editable() -> Result<()> {
        use eoc_model::Capability::{Editable, Preserve};
        for class in [Strict, Transitional] {
            let w = class.word();
            let source = format!(
                r#"<w:document xmlns:w="{w}"><w:body>
                <w:tbl><w:tr><w:tc><w:p><w:r><w:pict/></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:tbl><w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p/></w:tc></w:tr>
                <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p><w:r><w:t>2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:r><w:fldChar w:fldCharType="begin"/><w:t>1</w:t><w:fldChar w:fldCharType="end"/></w:r></w:p>
                <w:p><w:r><w:pict/></w:r></w:p>
                <w:p><w:hyperlink w:anchor="Q"><w:r><w:t>{OLD}</w:t></w:r></w:hyperlink></w:p>
                </w:body></w:document>"#
            );
            let model = load(&source, class)?;
            let (table, ids) = model.order().split_first().unwrap();
            let cell = CellAddress {
                table: *table,
                row: 0,
                column: 0,
            };
            let &[line] = model.story(cell)? else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(model.capability(line)?, Preserve);
            assert!(model.diagnostics().any(|d| {
                d.kind == DiagnosticKind::UnsupportedObject && d.location.object() == Some(line)
            }));
            assert_eq!(ids.len(), 3);
            // A field that is not understood is kept, and the text beside it stays open.
            assert_eq!(model.capability(ids[0])?, Editable);
            let field = &model.paragraph_properties(ids[0])?.references;
            assert!(
                matches!(field.as_slice(), [whole] if whole.is_opaque() && whole.bytes == (0..1))
            );
            assert_eq!(model.capability(ids[1])?, Preserve);
            assert_eq!(model.capability(ids[2])?, Editable);
            assert!(model.diagnostics().any(|d|d.kind==DiagnosticKind::UnsupportedObject &&
                matches!(&d.location, Location::Source { object:None, bytes,.. } if source[bytes.clone()].starts_with("<w:tbl>"))));
            assert!(model.diagnostics().any(
                |d| d.kind == DiagnosticKind::BrokenLink && d.location.object() == Some(ids[2])
            ));
            let updated = rewrite(&source, class, |tx, ids| {
                tx.replace(ids[3], Object::Paragraph(NEW.into()))
            })?;
            assert_eq!(updated, source.replace(OLD, NEW));
            let loaded = load(&updated, class)?;
            let values: Result<Vec<_>> = loaded.order()[1..]
                .iter()
                .map(|&id| model_text(&loaded, id))
                .collect();
            assert_eq!(values?, ["1", "", NEW]);
        }
        Ok(())
    }

    #[test]
    fn ambiguous_style_revision_and_field_edits_are_rejected() -> Result<()> {
        let w = Strict.word();
        for inner in [
            format!("<r><rPr><b/></rPr><t>{OLD}</t></r><r><t>{OLD}</t></r>"),
            format!("<del><r><delText>{NEW}</delText></r></del><ins><r><t>{OLD}</t></r></ins>"),
            format!(r#"<r><fldChar xmlns:w="{w}" w:fldCharType="begin"/><t>{OLD}</t></r>"#),
            format!("<r><t><!--1-->{OLD}</t></r>"),
        ] {
            let source = format!(r#"<document xmlns="{w}"><body><p>{inner}</p></body></document>"#);
            assert_eq!(rewrite(&source, Strict, |_, _| Ok(()))?, source);
            let result = rewrite(&source, Strict, |tx, ids| {
                tx.replace(ids[0], Object::Paragraph(String::new()))
            });
            if inner.contains("<fldChar") || inner.contains("<ins>") {
                assert!(matches!(
                    result,
                    Err(Error::Model(ModelError::Restricted {
                        reason: DiagnosticKind::UnsupportedObject,
                        ..
                    }))
                ));
            } else {
                assert_eq!(result, Err(Error::Unrepresentable));
            }
        }
        Ok(())
    }

    #[test]
    fn namespace_class_and_body_must_agree() {
        let w = Strict.word();
        for source in [
            format!(
                r#"<s:document xmlns:s="{w}" s:conformance="transitional"><s:body/></s:document>"#
            ),
            format!(r#"<document xmlns="{w}"><body/><body/></document>"#),
            format!(r#"<document xmlns="{w}"><body xmlns="urn:x"/></document>"#),
            format!(
                r#"<document xmlns="{}"><body/></document>"#,
                Transitional.word()
            ),
        ] {
            assert!(matches!(load(&source, Strict), Err(Error::InvalidPackage)));
        }
    }

    #[test]
    fn late_locked_content_keeps_five_diagnostics_and_utf8_offsets() -> Result<()> {
        use DiagnosticKind::{
            BrokenLink, MissingFont, MissingGlyph, ProtectedRegion, UnsupportedObject,
        };
        for class in [Strict, Transitional] {
            let w = class.word();
            let r = class.rel();
            let source = format!(
                r#"<w:document xmlns:w="{w}" xmlns:r="{r}" xmlns:x="urn:x"><w:body>
                <w:p><w:hyperlink w:anchor="A"><w:r><w:t>1</w:t></w:r></w:hyperlink></w:p>
                <w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent>
                <w:p><w:bookmarkStart w:id="0" w:name="A"/><w:r><w:rPr>
                <w:rFonts w:ascii="EOCMissingFontFixture" w:eastAsia="B"/></w:rPr>
                <w:t>A初</w:t><x:z/></w:r><w:bookmarkEnd w:id="0"/>
                <w:hyperlink r:id="missing"><w:r><w:t>2</w:t></w:r></w:hyperlink></w:p>
                </w:sdtContent></w:sdt></w:body></w:document>"#
            );
            let mut parts = crate::opc::blank(crate::DocumentApp::Doc, class)?;
            parts.set("word/document.xml", source.clone())?;
            let (mut package, doc) = crate::Package::open_first_bytes(&parts.encode()?, 1)?;
            let first = doc.snapshot()?;
            assert_eq!(first.model().order().len(), 1);
            assert!(
                first
                    .model()
                    .diagnostics()
                    .all(|d| d.kind == DiagnosticKind::Loading)
            );
            let batch = package.prepare_load(1)?.ok_or(Error::Incomplete)?;
            package.publish_load(&doc, batch)?;
            let snapshot = doc.snapshot()?;
            let id = snapshot.model().order()[1];
            assert_eq!(model_text(snapshot.model(), id)?, "A初2");
            let fonts = BTreeMap::from([("B".to_owned(), BTreeSet::from(['1']))]);
            let issues = snapshot.diagnostics(&fonts)?;
            assert_eq!(issues.len(), 5);
            for (kind, start) in [
                (BrokenLink, r#"<w:hyperlink r:id="missing""#),
                (ProtectedRegion, "<w:p><w:bookmarkStart"),
                (UnsupportedObject, "<x:z/>"),
            ] {
                let issue = issues.iter().find(|d| d.kind == kind).unwrap();
                let Location::Source {
                    part,
                    bytes,
                    object,
                } = &issue.location
                else {
                    return Err(Error::InvalidPackage);
                };
                assert_eq!(part.as_ref(), "word/document.xml");
                assert_eq!(*object, Some(id));
                assert!(source[bytes.clone()].starts_with(start));
            }
            for (kind, family, bytes) in [
                (MissingFont, "EOCMissingFontFixture", 0..1),
                (MissingGlyph, "B", 1..4),
            ] {
                assert!(issues.iter().any(|d| d.kind == kind
                    && d.location
                        == Location::Text {
                            object: id,
                            bytes: bytes.clone(),
                            family: family.into()
                        }));
            }
            assert!(matches!(
                doc.edit(snapshot.version(), |tx| tx
                    .replace(id, Object::Paragraph(NEW.into()))),
                Err(ModelError::Restricted { .. })
            ));
            assert!(
                first
                    .model()
                    .diagnostics()
                    .all(|d| d.kind == DiagnosticKind::Loading)
            );
        }
        Ok(())
    }

    #[test]
    fn relationship_precedes_anchor_and_deletion_lock_allows_content() -> Result<()> {
        let w = Strict.word();
        let r = Strict.rel();
        let mut parts = crate::opc::blank(crate::DocumentApp::Doc, Strict)?;
        parts.add("word/_rels/document.xml.rels", format!(
            r##"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="a" Type="{r}/hyperlink" TargetMode="External" Target="https://example.invalid"/>
            <Relationship Id="b" Type="{r}/hyperlink" Target="#%41"/>
            <Relationship Id="c" Type="{r}/hyperlink" Target="#C"/>
            </Relationships>"##
        ))?;
        let source = format!(
            r#"<w:document xmlns:w="{w}" xmlns:r="{r}"><w:body><w:p>
            <w:bookmarkStart w:id="1" w:name="A"/><w:bookmarkEnd w:id="1"/>
            <w:hyperlink r:id="a" w:anchor="B"><w:r><w:t>0</w:t></w:r></w:hyperlink>
            <w:hyperlink r:id="b"><w:r><w:t>2</w:t></w:r></w:hyperlink>
            <w:hyperlink r:id="c"><w:r><w:t>3</w:t></w:r></w:hyperlink>
            <w:hyperlink w:anchor="B"><w:r><w:t>1</w:t></w:r></w:hyperlink></w:p>
            <w:sdt><w:sdtPr><w:lock w:val="sdtLocked"/></w:sdtPr><w:sdtContent>
            <w:p><w:r><w:t>{OLD}</w:t></w:r></w:p></w:sdtContent></w:sdt></w:body></w:document>"#
        );
        parts.set("word/document.xml", source.clone())?;
        let (package, doc) = crate::Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let issues = before.diagnostics(&BTreeMap::new())?;
        assert_eq!(issues.len(), 2);
        for start in [r#"<w:hyperlink r:id="c""#, "<w:hyperlink w:anchor"] {
            assert!(issues.iter().any(|issue| {
                issue.kind == DiagnosticKind::BrokenLink
                    && matches!(&issue.location, Location::Source { bytes, .. }
                        if source[bytes.clone()].starts_with(start))
            }));
        }
        let after = doc.edit(before.version(), |tx| {
            tx.replace(before.model().order()[1], Object::Paragraph(NEW.into()))
        })?;
        let (copy, _) = crate::Package::open(&package.encode(&after)?)?;
        assert_eq!(
            copy.part("word/document.xml")?,
            source.replace(OLD, NEW).as_bytes()
        );
        Ok(())
    }

    #[test]
    fn settings_enforcement_and_permission_ranges_follow_their_relationships() -> Result<()> {
        let w = Transitional.word();
        let r = Transitional.rel();
        let mut parts = crate::opc::blank(crate::DocumentApp::Doc, Transitional)?;
        parts.add("word/_rels/document.xml.rels", format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="a" Type="{r}/settings" Target="/z.xml"/></Relationships>"#
        ))?;
        parts.set(
            "word/document.xml",
            format!(
                r#"<w:document xmlns:w="{w}"><w:body><w:p/>
            <w:permStart w:id="0" w:edGrp="everyone"/><w:p/><w:permEnd w:id="0"/>
            <w:p/></w:body></w:document>"#
            ),
        )?;
        let settings = format!(
            r#"<w:settings xmlns:w="{w}"><w:documentProtection w:edit="readOnly" w:enforcement="true"/></w:settings>"#
        );
        parts.add("z.xml", settings.clone())?;
        let mut model = Model::default();
        let mut remaining = MAX_EXPANDED_BYTES;
        read(&Opc::open(&parts)?, 0..3, &mut model, &mut remaining)?;
        let locked = model
            .diagnostics()
            .filter(|d| d.kind != DiagnosticKind::ProtectedStructure)
            .map(|d| {
                assert_eq!(d.kind, DiagnosticKind::ProtectedRegion);
                d.location.object().unwrap()
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(locked, BTreeSet::from([model.order()[0], model.order()[2]]));
        parts.set("z.xml", settings.replace("true", "false"))?;
        let mut model = Model::default();
        read(&Opc::open(&parts)?, 0..3, &mut model, &mut remaining)?;
        assert_eq!(model.diagnostics().count(), 0);
        Ok(())
    }

    #[test]
    fn direct_fonts_override_character_and_paragraph_styles_by_script() -> Result<()> {
        let w = Strict.word();
        let r = Strict.rel();
        let mut parts = crate::opc::blank(crate::DocumentApp::Doc, Strict)?;
        parts.add("word/_rels/document.xml.rels", format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="a" Type="{r}/styles" Target="/y.xml"/></Relationships>"#
        ))?;
        parts.add("y.xml", format!(
            r#"<w:styles xmlns:w="{w}">
            <w:style w:styleId="P" w:type="paragraph" w:default="1">
            <w:rPr><w:rFonts w:ascii="D" w:eastAsia="B"/></w:rPr></w:style>
            <w:style w:styleId="T" w:type="character"><w:rPr><w:rFonts w:ascii="A"/></w:rPr></w:style>
            <w:style w:styleId="U" w:type="character"><w:basedOn w:val="T"/></w:style></w:styles>"#
        ))?;
        parts.set(
            "word/document.xml",
            format!(
                r#"<w:document xmlns:w="{w}"><w:body><w:p>
            <w:r><w:rPr><w:rStyle w:val="U"/></w:rPr><w:t>0初</w:t></w:r>
            <w:r><w:rPr><w:rStyle w:val="U"/><w:rFonts w:ascii="C"/></w:rPr><w:t>1</w:t></w:r>
            <w:r><w:rPr><w:rFonts w:asciiTheme="majorAscii" w:ascii="X"/></w:rPr><w:t>2</w:t></w:r>
            <w:r><w:t>3</w:t></w:r></w:p></w:body></w:document>"#
            ),
        )?;
        let mut model = Model::default();
        let mut remaining = MAX_EXPANDED_BYTES;
        read(&Opc::open(&parts)?, 0..1, &mut model, &mut remaining)?;
        let id = model.order()[0];
        let issues = Document::new(model)?
            .snapshot()?
            .diagnostics(&BTreeMap::new())?;
        assert_eq!(issues.len(), 4);
        for (issue, (family, bytes)) in
            issues
                .iter()
                .zip([("A", 0..1), ("B", 1..4), ("C", 4..5), ("D", 6..7)])
        {
            assert_eq!(issue.kind, DiagnosticKind::MissingFont);
            assert_eq!(
                issue.location,
                Location::Text {
                    object: id,
                    bytes,
                    family: family.into()
                }
            );
        }
        Ok(())
    }
}
