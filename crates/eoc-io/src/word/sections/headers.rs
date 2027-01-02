#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use eoc_model::{
    Alignment, BodyField, Field, FieldCode, HeaderFooter, HeaderRun, Model, ObjectId, RunningPages,
    Section, StoryId,
};
use roxmltree::{Document, Node};

use crate::opc::{self, Opc};
use crate::word::unread::{Found, Recorder, scan};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result, xml};

#[derive(Clone, Copy)]
pub(super) struct Slot {
    pub kind: &'static str,
    pub variant: &'static str,
}

pub(super) const SLOTS: [Slot; 6] = [
    Slot {
        kind: "header",
        variant: "default",
    },
    Slot {
        kind: "header",
        variant: "first",
    },
    Slot {
        kind: "header",
        variant: "even",
    },
    Slot {
        kind: "footer",
        variant: "default",
    },
    Slot {
        kind: "footer",
        variant: "first",
    },
    Slot {
        kind: "footer",
        variant: "even",
    },
];

impl Slot {
    pub(super) fn tag(self) -> &'static str {
        if self.kind == "header" {
            "headerReference"
        } else {
            "footerReference"
        }
    }

    fn pages(self) -> RunningPages {
        match self.variant {
            "even" => RunningPages::Even,
            "first" => RunningPages::First,
            _ => RunningPages::Odd,
        }
    }

    pub(super) fn story(self, section: ObjectId) -> StoryId {
        StoryId::Header {
            section,
            footer: self.kind == "footer",
            pages: self.pages(),
        }
    }

    fn root(self) -> &'static str {
        if self.kind == "header" { "hdr" } else { "ftr" }
    }

    fn part(self, section: &Section) -> &HeaderFooter {
        if self.kind == "header" {
            &section.header
        } else {
            &section.footer
        }
    }

    pub(super) fn runs(self, section: &Section) -> Option<&[HeaderRun]> {
        let part = self.part(section);
        match self.variant {
            "even" => part.even.as_deref(),
            "first" => part.first.as_deref(),
            _ => part.odd.as_deref(),
        }
    }

    fn set(self, section: &mut Section, runs: Vec<HeaderRun>) {
        let part = if self.kind == "header" {
            &mut section.header
        } else {
            &mut section.footer
        };
        match self.variant {
            "even" => part.even = Some(runs),
            "first" => part.first = Some(runs),
            _ => part.odd = Some(runs),
        }
    }

    pub(super) fn reference<'a, 'i>(
        self,
        node: Node<'a, 'i>,
        w: &str,
    ) -> Result<Option<Node<'a, 'i>>> {
        let mut found = None;
        for child in xml::children(node).filter(|c| c.has_tag_name((w, self.tag()))) {
            let variant = child.attribute((w, "type")).ok_or(Error::InvalidPackage)?;
            if !matches!(variant, "default" | "even" | "first") {
                return Err(Error::InvalidPackage);
            }
            if variant == self.variant && found.replace(child).is_some() {
                return Err(Error::InvalidPackage);
            }
        }
        Ok(found)
    }

    /// `lines` begins each paragraph. Without it all the text is one.
    fn xml(
        self,
        w: &str,
        runs: &[HeaderRun],
        original: Option<&Parsed>,
        lines: &[String],
    ) -> Result<String> {
        let mut saved = BTreeMap::<String, VecDeque<Option<&Source>>>::new();
        if let Some(part) = original
            && !part.sources.is_empty()
        {
            let mut sources = part.sources.iter().peekable();
            for (index, previous) in part.runs.iter().enumerate() {
                let HeaderRun::Field(previous) = previous else {
                    continue;
                };
                if matches!(previous, Field::Stored { .. }) {
                    continue;
                }
                // Even an empty generated occurrence occupies its position among equal fields.
                saved
                    .entry(instruction(previous)?)
                    .or_default()
                    .push_back(sources.next_if(|source| source.index == index));
            }
        }
        let root = self.root();
        let mut lines = lines.iter();
        let first = lines.next().map_or("<w:p>", String::as_str);
        let mut result = format!(r#"<w:{root} xmlns:w="{w}">{first}"#);
        for run in runs {
            match run {
                HeaderRun::Text(text) if text == "\n" && lines.len() != 0 => {
                    result.push_str("</w:p>");
                    result.extend(lines.next().map(String::as_str));
                }
                HeaderRun::Text(text) => write_run(&mut result, text)?,
                HeaderRun::Field(Field::Stored {
                    field,
                    result: cached,
                    complex,
                }) => {
                    write_field(
                        &mut result,
                        &field.instruction,
                        cached,
                        *complex,
                        Some(field),
                    )?;
                }
                HeaderRun::Field(field) => {
                    let name = instruction(field)?;
                    if let Some(Some(source)) = saved.get_mut(&name).and_then(VecDeque::pop_front) {
                        write_field(
                            &mut result,
                            &source.instruction,
                            &source.result,
                            source.complex,
                            None,
                        )?;
                    } else {
                        let name = xml::escape(&name)?;
                        result.push_str(&format!(
                            r#"<w:fldSimple w:instr=" {name} " w:dirty="true"/>"#
                        ));
                    }
                }
            }
            if result.len() > MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
        }
        result.push_str(&format!("</w:p></w:{root}>"));
        Ok(result)
    }
}

fn instruction(field: &Field) -> Result<String> {
    Ok(match field {
        Field::Page => "PAGE".to_owned(),
        Field::NumPages => "NUMPAGES".to_owned(),
        Field::SectionPages => "SECTIONPAGES".to_owned(),
        Field::Date => "DATE".to_owned(),
        Field::Reference(name) if reference_name(name) => format!("REF {name}"),
        _ => return Err(Error::Unrepresentable),
    })
}

fn write_run(xml: &mut String, text: &str) -> Result<()> {
    xml.push_str("<w:r>");
    if text.is_empty() {
        xml.push_str("<w:t/>");
    } else {
        xml.push_str(&super::super::content("w:", text)?);
    }
    xml.push_str("</w:r>");
    Ok(())
}

fn write_field(
    xml: &mut String,
    instruction: &str,
    cached: &str,
    complex: bool,
    state: Option<&BodyField>,
) -> Result<()> {
    let flags = state.map_or_else(String::new, |field| {
        format!(r#" w:fldLock="{}" w:dirty="{}""#, field.locked, field.dirty)
    });
    let code = xml::escape(instruction)?;
    if complex {
        xml.push_str(&format!(
            r#"<w:r><w:fldChar w:fldCharType="begin"{flags}/></w:r><w:r><w:instrText xml:space="preserve">{code}</w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>"#
        ));
        if !cached.is_empty() {
            write_run(xml, cached)?;
        }
        xml.push_str(r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#);
    } else {
        let code = code.replace('\n', "&#10;").replace('\t', "&#9;");
        xml.push_str(&format!(r#"<w:fldSimple w:instr="{code}"{flags}>"#));
        if !cached.is_empty() {
            write_run(xml, cached)?;
        }
        xml.push_str("</w:fldSimple>");
    }
    Ok(())
}

// Plain fields keep their legacy model shape. Retain the source when adjacent runs change.
struct Source {
    index: usize,
    instruction: String,
    result: String,
    complex: bool,
}

/// What a header or footer of the source holds, with the style of each line.
pub(crate) struct RunningText {
    pub(crate) footer: bool,
    pub(crate) runs: Vec<HeaderRun>,
    pub(crate) lines: Vec<RunningLine>,
    /// It has more formats than these.
    pub(crate) lost: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RunningLine {
    pub(crate) style: Option<String>,
    /// Where it stands if its style says something else.
    pub(crate) alignment: Option<Alignment>,
}

impl RunningLine {
    fn open(&self, known: &BTreeSet<&str>) -> Result<String> {
        let mut properties = String::new();
        if let Some(style) = self.style.as_deref().filter(|name| known.contains(name)) {
            let style = xml::escape(style)?;
            properties.push_str(&format!(r#"<w:pStyle w:val="{style}"/>"#));
        }
        if let Some(alignment) = self.alignment {
            let name = crate::word::properties::align_name(alignment);
            properties.push_str(&format!(r#"<w:jc w:val="{name}"/>"#));
        }
        Ok(if properties.is_empty() {
            "<w:p>".to_owned()
        } else {
            format!("<w:p><w:pPr>{properties}</w:pPr>")
        })
    }
}

/// Divides the headers and footers of a new file into paragraphs with their styles.
pub(crate) fn write_lines(parts: &mut Parts, texts: &[RunningText]) -> Result<()> {
    if texts.is_empty() {
        return Ok(());
    }
    let mut changed = BTreeMap::new();
    {
        let book = Opc::open(parts)?;
        let w = book.class.word();
        let styles = book.styles()?;
        let known = styles.iter().flat_map(|tree| tree.descendants());
        let known: BTreeSet<_> = known
            .filter(|n| {
                n.has_tag_name((w, "style")) && n.attribute((w, "type")) == Some("paragraph")
            })
            .filter_map(|n| n.attribute((w, "styleId")))
            .collect();
        let document = xml::parse(book.xml(book.main)?)?;
        let mut catalog = Catalog::new(&book)?;
        let sections = document.descendants();
        for section in sections.filter(|n| n.has_tag_name((w, "sectPr"))) {
            for slot in SLOTS {
                let Some(reference) = slot.reference(section, w)? else {
                    continue;
                };
                let part = catalog.get(&book, reference, slot)?;
                let footer = slot.kind == "footer";
                let found = texts
                    .iter()
                    .find(|text| text.footer == footer && text.runs == part.runs);
                let Some(text) = found.filter(|text| !text.lines.is_empty()) else {
                    continue;
                };
                let lines: Vec<_> = text
                    .lines
                    .iter()
                    .map(|line| line.open(&known))
                    .collect::<Result<_>>()?;
                let xml = slot.xml(w, &part.runs, Some(part), &lines)?;
                changed.insert(part.path.clone(), xml);
            }
        }
    }
    for (path, xml) in changed {
        parts.set(&path, xml)?;
    }
    Ok(())
}

/// All headers and footers that the sections of a Word file name.
pub(crate) fn texts(parts: &Parts) -> Result<Vec<RunningText>> {
    let book = Opc::open(parts)?;
    let document = xml::parse(book.xml(book.main)?)?;
    let w = book.class.word();
    let mut catalog = Catalog::new(&book)?;
    for section in document
        .descendants()
        .filter(|n| n.has_tag_name((w, "sectPr")))
    {
        for slot in SLOTS {
            if let Some(reference) = slot.reference(section, w)? {
                catalog.get(&book, reference, slot)?;
            }
        }
    }
    Ok(catalog
        .parts
        .into_values()
        .map(|part| RunningText {
            footer: part.root == "ftr",
            runs: part.runs,
            lines: part
                .styles
                .into_iter()
                .map(|style| RunningLine {
                    style,
                    alignment: None,
                })
                .collect(),
            lost: false,
        })
        .collect())
}

struct Parsed {
    path: String,
    styles: Vec<Option<String>>,
    unread: Vec<Found>,
    undrawn: Vec<std::ops::Range<usize>>,
    root: &'static str,
    runs: Vec<HeaderRun>,
    sources: Vec<Source>,
    editable: bool,
    cost: usize,
}

pub(super) struct Catalog<'a> {
    types: Document<'a>,
    parts: BTreeMap<String, Parsed>,
    line: i64,
}

impl<'a> Catalog<'a> {
    pub(super) fn new(book: &Opc<'a>) -> Result<Self> {
        Ok(Self {
            types: xml::parse(book.xml(opc::TYPES)?)?,
            parts: BTreeMap::new(),
            line: 0,
        })
    }

    /// Line height for the size of tables that cannot be read.
    pub(super) fn measured(mut self, line: i64) -> Self {
        self.line = line;
        self
    }

    /// Reads the headers and footers of a section as blocks. Of one that cannot be read like that only the text
    /// remains, and what is missing from it is named.
    pub(super) fn stories(
        &mut self,
        book: &Opc<'_>,
        node: Node<'_, '_>,
        owner: ObjectId,
        model: &mut Model,
        shared: &crate::word::Shared<'_, '_, '_>,
        remaining: &mut usize,
    ) -> Result<()> {
        for slot in SLOTS {
            let Some(reference) = slot.reference(node, book.class.word())? else {
                continue;
            };
            let part = self.get(book, reference, slot)?;
            let story = slot.story(owner);
            let (before, budget) = (model.trial(), *remaining);
            match crate::word::read_running(book, &part.path, story, shared, model, remaining) {
                Ok(()) => {
                    model.settle_header_issues(&before)?;
                    continue;
                }
                Err(Error::Limit) => return Err(Error::Limit),
                Err(_) => (*model, *remaining) = (before, budget),
            }
            Recorder::new(&part.path).running(
                model,
                owner,
                slot.kind == "footer",
                slot.pages(),
                &part.unread,
            )?;
            crate::word::undrawn::name_all(model, &part.path, &part.undrawn)?;
        }
        Ok(())
    }

    fn get(&mut self, book: &Opc<'_>, reference: Node<'_, '_>, slot: Slot) -> Result<&Parsed> {
        let id = reference
            .attribute((book.class.rel(), "id"))
            .ok_or(Error::InvalidPackage)?;
        let path = book.related(book.main, id, slot.kind)?;
        if !self.parts.contains_key(&path) {
            // What stands in for a lost header has no entry in the list of types.
            if !book.parts.absent(&path) {
                let kind = opc::declaration(self.types.root_element(), &path)?
                    .attribute("ContentType")
                    .ok_or(Error::InvalidPackage)?;
                let required = format!(
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.{}+xml",
                    slot.kind
                );
                if kind != required {
                    return Err(Error::InvalidPackage);
                }
            }
            let doc = xml::parse(book.xml(&path)?)?;
            let parsed = parse(
                doc.root_element(),
                book.class.word(),
                slot.root(),
                &path,
                self.line,
            )?;
            self.parts.insert(path.clone(), parsed);
        }
        self.parts
            .get(&path)
            .filter(|part| part.root == slot.root())
            .ok_or(Error::InvalidPackage)
    }

    pub(super) fn check_edit(
        &mut self,
        book: &Opc<'_>,
        reference: Node<'_, '_>,
        slot: Slot,
    ) -> Result<()> {
        if !self.get(book, reference, slot)?.editable {
            return Err(Error::Unrepresentable);
        }
        Ok(())
    }

    pub(super) fn xml(
        &mut self,
        book: &Opc<'_>,
        existing: Option<Node<'_, '_>>,
        slot: Slot,
        runs: &[HeaderRun],
    ) -> Result<String> {
        let original = match existing {
            Some(node) => Some(self.get(book, node, slot)?),
            None => None,
        };
        slot.xml(book.class.word(), runs, original, &[])
    }

    pub(super) fn load(
        &mut self,
        book: &Opc<'_>,
        node: Node<'_, '_>,
        section: &mut Section,
        remaining: &mut usize,
    ) -> Result<()> {
        for slot in SLOTS {
            if let Some(reference) = slot.reference(node, book.class.word())? {
                let part = self.get(book, reference, slot)?;
                *remaining = remaining.checked_sub(part.cost).ok_or(Error::Limit)?;
                slot.set(section, part.runs.clone());
            }
        }
        Ok(())
    }
}

fn reference_name(name: &str) -> bool {
    !name.is_empty()
        && !name
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '\\' | '"'))
}

fn plain(field: &BodyField) -> Option<Field> {
    if field.instruction.trim().eq_ignore_ascii_case("DATE") {
        return Some(Field::Date);
    }
    match field.code()? {
        FieldCode::Page => Some(Field::Page),
        FieldCode::NumPages => Some(Field::NumPages),
        FieldCode::SectionPages => Some(Field::SectionPages),
        FieldCode::Reference(name) => Some(Field::Reference(name.to_owned())),
        _ => None,
    }
}

#[derive(Default)]
struct Flags {
    locked: Option<bool>,
    dirty: Option<bool>,
}

impl Flags {
    fn read(node: Node<'_, '_>, w: &str) -> Result<Self> {
        let read = |name| {
            node.attribute((w, name))
                .map(|s| super::on(Some(s), false))
                .transpose()
        };
        Ok(Self {
            locked: read("fldLock")?,
            dirty: read("dirty")?,
        })
    }
}

#[derive(Default)]
struct Complex {
    instruction: String,
    result: String,
    flags: Flags,
    separated: bool,
    nested_instruction: bool,
}

struct Parser {
    runs: Vec<HeaderRun>,
    fields: Vec<Complex>,
    sources: Vec<Source>,
    editable: bool,
}

impl Parser {
    fn text(&mut self, value: String) {
        if let Some(code) = self.fields.last_mut() {
            if code.separated {
                code.result.push_str(&value);
            } else if !value.is_empty() {
                self.editable = false;
                code.nested_instruction = true;
            }
        } else {
            self.runs.push(HeaderRun::Text(value));
        }
    }

    fn finish_field(&mut self, item: Complex, complex: bool) {
        let Complex {
            instruction: raw,
            result,
            flags,
            nested_instruction,
            ..
        } = item;
        let field = BodyField {
            instruction: raw,
            locked: flags.locked.unwrap_or(false),
            dirty: flags.dirty.unwrap_or(false),
        };
        if let Some(value) = plain(&field)
            && !nested_instruction
            && self.fields.is_empty()
        {
            if flags.locked.is_none()
                && !field.instruction.contains('\\')
                && let Ok(command) = instruction(&value)
            {
                if flags.dirty.is_none() {
                    self.sources.push(Source {
                        index: self.runs.len(),
                        instruction: field.instruction,
                        result,
                        complex,
                    });
                    self.runs.push(HeaderRun::Field(value));
                    return;
                }
                if field.dirty
                    && !complex
                    && result.is_empty()
                    && field.instruction == format!(" {command} ")
                {
                    self.runs.push(HeaderRun::Field(value));
                    return;
                }
            }
            self.runs.push(HeaderRun::Field(Field::Stored {
                field,
                result,
                complex,
            }));
        } else {
            self.editable = false;
            if let Some(outer) = self.fields.last_mut()
                && !outer.separated
            {
                outer.nested_instruction = true;
            }
            if !result.is_empty() {
                self.text(result);
            }
        }
    }

    fn marker(&mut self, node: Node<'_, '_>, w: &str) -> Result<()> {
        let flags = Flags::read(node, w)?;
        let kind = node
            .attribute((w, "fldCharType"))
            .ok_or(Error::InvalidPackage)?;
        self.editable &= node.first_element_child().is_none()
            && node.attributes().all(|a| {
                a.namespace() == Some(w)
                    && (a.name() == "fldCharType"
                        || kind == "begin" && matches!(a.name(), "fldLock" | "dirty"))
            });
        match kind {
            "begin" => {
                if self.fields.len() >= 256 {
                    return Err(Error::Limit);
                }
                self.fields.push(Complex {
                    flags,
                    ..Complex::default()
                });
            }
            "separate" => {
                let top = self.fields.last_mut().ok_or(Error::InvalidPackage)?;
                if top.separated {
                    return Err(Error::InvalidPackage);
                }
                top.separated = true;
            }
            "end" => {
                let top = self.fields.pop().ok_or(Error::InvalidPackage)?;
                self.finish_field(top, true);
            }
            _ => return Err(Error::InvalidPackage),
        }
        Ok(())
    }

    fn run(&mut self, run: Node<'_, '_>, w: &str) -> Result<()> {
        self.editable &= run.attributes().len() == 0;
        let mut text: Option<String> = None;
        for child in xml::children(run).filter(Node::is_element) {
            if child.tag_name().namespace() != Some(w) {
                self.editable = false;
                continue;
            }
            if !child.has_tag_name((w, "fldChar")) {
                self.editable &= plain_content(child, w);
            }
            match child.tag_name().name() {
                "fldChar" | "instrText" => {
                    if let Some(value) = text.take() {
                        self.text(value);
                    }
                    if child.has_tag_name((w, "fldChar")) {
                        self.marker(child, w)?;
                    } else {
                        let field = self.fields.last_mut().ok_or(Error::InvalidPackage)?;
                        if field.separated {
                            return Err(Error::InvalidPackage);
                        }
                        field.instruction.push_str(child.text().unwrap_or_default());
                    }
                }
                "t" => {
                    let value = child.text().unwrap_or_default();
                    let value = if super::super::preserves_space(child)? {
                        value
                    } else {
                        value.trim_matches(super::super::xml_space)
                    };
                    text.get_or_insert_default().push_str(value);
                }
                "tab" => text.get_or_insert_default().push('\t'),
                "br" | "cr" => text.get_or_insert_default().push('\n'),
                "softHyphen" => text.get_or_insert_default().push('\u{ad}'),
                "noBreakHyphen" => text.get_or_insert_default().push('\u{2011}'),
                _ => self.editable = false,
            }
        }
        if let Some(value) = text {
            self.text(value);
        }
        Ok(())
    }

    fn paragraph(&mut self, p: Node<'_, '_>, w: &str) -> Result<()> {
        self.editable &= p.attributes().len() == 0;
        for child in xml::children(p).filter(Node::is_element) {
            if child.has_tag_name((w, "r")) {
                self.run(child, w)?;
            } else if child.has_tag_name((w, "fldSimple")) {
                let instruction = child.attribute((w, "instr")).ok_or(Error::InvalidPackage)?;
                self.editable &= child.attributes().all(|a| {
                    a.namespace() == Some(w) && matches!(a.name(), "instr" | "fldLock" | "dirty")
                }) && child.children().filter(Node::is_element).all(|run| {
                    run.has_tag_name((w, "r"))
                        && run.attributes().len() == 0
                        && run
                            .children()
                            .filter(Node::is_element)
                            .all(|n| !n.has_tag_name((w, "instrText")) && plain_content(n, w))
                });
                let result = super::super::collect(child, w)?.text;
                self.finish_field(
                    Complex {
                        instruction: instruction.into(),
                        flags: Flags::read(child, w)?,
                        result,
                        ..Complex::default()
                    },
                    false,
                );
            } else {
                self.editable = false;
                let text = super::super::collect(child, w)?.text;
                if !text.is_empty() {
                    self.text(text);
                }
            }
        }
        Ok(())
    }
}

fn plain_content(node: Node<'_, '_>, w: &str) -> bool {
    node.tag_name().namespace() == Some(w)
        && node.first_element_child().is_none()
        && match node.tag_name().name() {
            "t" | "instrText" => node.attributes().all(|a| {
                (a.namespace(), a.name()) == (Some(super::super::SPACE.0), super::super::SPACE.1)
            }),
            "tab" | "br" | "cr" | "softHyphen" | "noBreakHyphen" => node.attributes().len() == 0,
            _ => false,
        }
}

fn parse(
    root: Node<'_, '_>,
    w: &'static str,
    tag: &'static str,
    path: &str,
    line: i64,
) -> Result<Parsed> {
    if !root.has_tag_name((w, tag)) {
        return Err(Error::InvalidPackage);
    }
    let mut parser = Parser {
        runs: Vec::new(),
        fields: Vec::new(),
        sources: Vec::new(),
        editable: root.attributes().len() == 0,
    };
    let mut paragraphs = 0;
    let mut styles = Vec::new();
    for child in super::super::blocks(root, w) {
        parser.editable &= xml::parent(child) == Some(root);
        if child.has_tag_name((w, "p")) {
            if paragraphs > 0 {
                parser.text("\n".into());
                parser.editable = false;
            }
            paragraphs += 1;
            let start = parser.runs.len();
            parser.paragraph(child, w)?;
            let style = super::one(child, w, "pPr")?
                .map(|properties| super::one(properties, w, "pStyle"))
                .transpose()?
                .flatten()
                .and_then(|style| style.attribute((w, "val")));
            let breaks: usize = parser.runs[start..]
                .iter()
                .map(|run| match run {
                    HeaderRun::Text(text) => text.matches('\n').count(),
                    HeaderRun::Field(_) => 0,
                })
                .sum();
            styles.extend(std::iter::repeat_n(style.map(str::to_owned), breaks + 1));
        } else {
            parser.editable = false;
        }
    }
    if !parser.fields.is_empty() {
        return Err(Error::InvalidPackage);
    }
    let cost = parser.runs.iter().try_fold(0usize, |used, run| {
        let bytes = match run {
            HeaderRun::Text(text) | HeaderRun::Field(Field::Reference(text)) => text.len(),
            HeaderRun::Field(Field::Stored { field, result, .. }) => field
                .instruction
                .len()
                .checked_add(result.len())
                .ok_or(Error::Limit)?,
            _ => 0,
        };
        used.checked_add(size_of::<HeaderRun>() + bytes)
            .ok_or(Error::Limit)
    })?;
    Ok(Parsed {
        path: path.to_owned(),
        styles,
        unread: scan(root, w, line, |_| false)?,
        undrawn: crate::word::undrawn::running(root, w),
        root: tag,
        runs: parser.runs,
        sources: parser.sources,
        editable: parser.editable,
        cost,
    })
}
