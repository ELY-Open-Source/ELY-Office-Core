pub(crate) mod boxes;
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
pub(crate) use properties::{write_defaults, writes};
pub(crate) use sections::{RunningLine, RunningText, running_texts, write_running_lines};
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

/// Where a new document has its styles and settings.
pub(crate) const STYLES: &str = "word/styles.xml";
pub(crate) const SETTINGS: &str = "word/settings.xml";
const SPACE: (&str, &str) = ("http://www.w3.org/XML/1998/namespace", "space");

/// The body of an empty document alone. Word then gives its paragraphs its own spacing.
pub(crate) fn unstyled(b: &mut Builder) -> Result<()> {
    let ns = b.class.word();
    let kind = b.class.as_str();
    b.main(
        "word/document.xml",
        format!(
            r#"<w:document xmlns:w="{ns}" w:conformance="{kind}"><w:body><w:p/><w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
        ),
    )?;
    Ok(())
}

/// The fonts and the size of a new file of Word 16.0.20625, and no spacing of paragraphs, as they look here.
const NEW_DEFAULTS: &str = r#"<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Aptos" w:hAnsi="Aptos" w:eastAsia="等线" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults>"#;

/// The rules of layout by their mode. In mode 15 they are those of a new file of Word.
fn compat(mode: u32) -> String {
    let further = [
        ("overrideTableStyleFontSizeAndJustification", 1),
        ("enableOpenTypeFeatures", 1),
        ("doNotFlipMirrorIndents", 1),
        ("differentiateMultirowTableHeaders", 1),
        ("useWord2013TrackBottomHyphenation", 0),
    ];
    let further = further.iter().filter(|_| mode == 15);
    let all: String = [("compatibilityMode", mode)]
        .iter()
        .chain(further)
        .map(|(name, value)| {
            format!(r#"<w:compatSetting w:name="{name}" w:uri="http://schemas.microsoft.com/office/word" w:val="{value}"/>"#)
        })
        .collect();
    format!("<w:compat>{all}</w:compat>")
}

/// A new document states all that Word would otherwise take from itself.
pub(crate) fn blank(b: &mut Builder) -> Result<()> {
    unstyled(b)?;
    let ns = b.class.word();
    let styles = format!(r#"<w:styles xmlns:w="{ns}">{NEW_DEFAULTS}</w:styles>"#);
    let settings = format!(r#"<w:settings xmlns:w="{ns}">{}</w:settings>"#, compat(15));
    for (id, kind, path, xml) in [
        ("rId1", "styles", STYLES, styles),
        ("rId2", "settings", SETTINGS, settings),
    ] {
        let content =
            format!("application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml");
        b.part(path, &content, xml)?;
        b.rel("word/document.xml", id, kind, path)?;
    }
    Ok(())
}

/// Gives a new file the layout mode of the document that it is made from.
pub(crate) fn write_mode(parts: &mut Parts, mode: u32) -> Result<()> {
    let text = parts.text(SETTINGS)?;
    let new = compat(15);
    if !text.contains(&new) {
        return Err(Error::InvalidPackage);
    }
    let text = text.replacen(&new, &compat(mode), 1);
    parts.set(SETTINGS, text)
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
        let mut framed = Vec::new();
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
            // A box in the text of another one stays in the source.
            let boxes = match story {
                Some(StoryId::Box(_)) => Vec::new(),
                _ => boxes::collect(p, book.class, fields)?,
            };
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
                    Inline::Equation(node, value, (sizes, side), look) => {
                        let id = append(model, story, Object::Equation(value.clone()))?;
                        model.set_equation_sizes(id, sizes.clone())?;
                        model.set_equation_alignment(id, *side)?;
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
                for item in boxes_of(&boxes, &segments) {
                    let (text_box, byte) = item;
                    *remaining = remaining
                        .checked_sub(size_of::<Object>() + size_of::<eoc_model::PictureLayout>())
                        .ok_or(Error::Limit)?;
                    let object = Object::Drawing(text_box.drawing.clone());
                    let frame = append(model, story, object)?;
                    model.set_picture_layout(frame, text_box.layout.clone())?;
                    if let Some(layer) = text_box.layer {
                        model.set_picture_layer(frame, layer)?;
                    }
                    if let Some(style) = &text_box.style {
                        model.record_drawing_style(frame, style.clone())?;
                    }
                    model.set_picture_anchor(frame, id, byte)?;
                    framed.extend(text_box.content.map(|content| (frame, content)));
                }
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
                index.paragraph(book, model, p, id, &objects, &boxes)?;
                undrawn::paragraph(model, main, p, w, (id, model.cell_of(id).is_some()))?;
                unread.paragraph(model, p, w, id, &objects)?;
                shared.undrawn.read(model, main, p, w, Some(id))?;
                shared.fonts.record(model, id, p, &segments, w)?;
            }
            seen.index += 1;
            seen.body += usize::from(story.is_none());
        }
        for (frame, content) in framed {
            self.frame(shared, content, frame, unread, model, remaining)?;
        }
        Ok(())
    }

    /// Reads the text of a box. Its paragraphs are numbered by themselves.
    fn frame(
        &mut self,
        shared: &Shared<'_, '_, '_>,
        content: Node<'i, '_>,
        frame: ObjectId,
        unread: &mut unread::Recorder<'_, '_>,
        model: &mut Model,
        remaining: &mut usize,
    ) -> Result<()> {
        let outer = std::mem::take(&mut self.seen);
        for top in blocks(content, self.w) {
            if top.has_tag_name((self.w, "p")) || top.has_tag_name((self.w, "tbl")) {
                let story = Some(StoryId::Box(frame));
                self.block(shared, top, story, unread, model, remaining)?;
            }
        }
        let inner = std::mem::replace(&mut self.seen, outer);
        flow::read(self.book, content, self.w, &inner.paragraphs, model, None)
    }
}

/// Each box with its place in the text.
fn boxes_of<'s, 'a, 'i>(
    boxes: &'s [boxes::TextBox<'a, 'i>],
    segments: &[Segment<'_, '_>],
) -> Vec<(&'s boxes::TextBox<'a, 'i>, usize)> {
    let place = |item: &'s boxes::TextBox<'a, 'i>| (item, picture::byte_at(segments, item.node));
    boxes.iter().map(place).collect()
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
    Equation(
        Node<'a, 'i>,
        Equation,
        (
            Vec<Option<std::num::NonZeroU32>>,
            Option<eoc_model::EquationAlignment>,
        ),
        Option<Node<'a, 'i>>,
    ),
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
    if !after.keeps_running_blocks(before) || !after.keeps_boxes(before) {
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
    let formatted = late.formats.keys().copied().collect();
    references::write(book, before, after, &formatted, out)?;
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
    // An equation alone in its paragraph stands behind the text typed there, as a picture does.
    let math = p.children().find(|n| equations::is_math(*n));
    if let Some(math) = math.filter(|_| p.has_tag_name((w, "p"))) {
        let name = prefix(p, w)?;
        let inner = content(&name, value)?;
        let at = math.range().start;
        edits.replace(at..at, format!("<{name}r>{inner}</{name}r>"));
        return Ok(());
    }
    // Only what is not read stands here, such as a ruby text or a deletion. New text comes behind it.
    let unread = |n: Node<'_, '_>| {
        n.has_tag_name((w, "ruby")) || n.has_tag_name((w, "del")) || n.has_tag_name((w, "moveFrom"))
    };
    if p.has_tag_name((w, "p")) && p.descendants().any(unread) {
        let simple = |n: Node<'_, '_>| {
            n.tag_name().namespace() == Some(w)
                && matches!(
                    n.tag_name().name(),
                    "pPr" | "r" | "del" | "moveFrom" | "proofErr"
                )
                && !n
                    .descendants()
                    .any(|n| wrapper(n) || n.has_tag_name((w, "drawing")))
        };
        if !p.children().all(|n| whitespace(n) || simple(n)) {
            return Err(Error::Unrepresentable);
        }
        let name = prefix(p, w)?;
        let inner = content(&name, value)?;
        return edits.append(p, format!("<{name}r>{inner}</{name}r>"));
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

/// Whether nothing outside the paragraph depends on it. Links that point at it stay, and sections, notes and comments follow it
/// later. Its open changes go with it.
fn removable(p: Node<'_, '_>, w: &str) -> bool {
    let mut open = BTreeSet::new();
    let whole = p.descendants().all(|n| {
        if n.tag_name().namespace() != Some(w) {
            return true;
        }
        let id = n.attribute((w, "id"));
        match n.tag_name().name() {
            "moveFrom" => false,
            "commentRangeStart" | "moveToRangeStart" => open.insert(id),
            "commentRangeEnd" | "moveToRangeEnd" => open.remove(&id),
            _ => true,
        }
    });
    whole && open.is_empty()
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
    for id in after.walk_text() {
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
            removable: structural
                && match node.has_tag_name((w, "p")) {
                    true => removable(node, w),
                    false => review::closed(&[node], w),
                },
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
            && let Some(reformatted) = review::defer(before, source, after, id)?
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
        // Another prefix for the main namespace would change the meaning of copied blocks.
        if table::same_grid(original, grid)
            || table::bound(node, class)
            || !matches!(node.lookup_namespace_uri(Some("w")), Some(ns) if ns == w)
        {
            return table::update(node, original, grid, class, &mut |content| match content {
                table::Content::Kept(tc, [from, to], edits) => {
                    let places = [cell(source, from), cell(id, to)];
                    self.container(tc, None, places, edits)?;
                    Ok(String::new())
                }
                table::Content::New(at) => self.new_cell(id, at, &BTreeMap::new()),
            });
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
        table::write(grid, self.class, &mut |at| self.new_cell(id, at, sources))
    }

    /// The blocks of a cell that the file does not have, with the markup of those it knows.
    fn new_cell(
        &mut self,
        table: ObjectId,
        (row, column): (u32, u32),
        sources: &BTreeMap<ObjectId, Node<'a, 'i>>,
    ) -> Result<String> {
        let cell = CellAddress { table, row, column };
        let mut text = String::new();
        for block in self.new.get(&Some(cell)).cloned().unwrap_or_default() {
            let source = self.after.copy_source(block).unwrap_or(block);
            let origin = sources.get(&source).map(|&node| (source, node));
            text.push_str(&self.block(origin, block)?);
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests;
