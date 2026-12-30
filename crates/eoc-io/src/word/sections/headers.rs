use std::collections::BTreeMap;

use eoc_model::{Field, HeaderFooter, HeaderRun, Section};
use roxmltree::{Document, Node};

use crate::opc::{self, Opc};
use crate::{Error, MAX_EXPANDED_BYTES, Result, xml};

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

    pub(super) fn xml(self, w: &str, runs: &[HeaderRun]) -> Result<String> {
        let root = self.root();
        let mut result = format!(r#"<w:{root} xmlns:w="{w}"><w:p>"#);
        for run in runs {
            match run {
                HeaderRun::Text(text) => {
                    result.push_str("<w:r>");
                    if text.is_empty() {
                        result.push_str("<w:t/>");
                    } else {
                        result.push_str(&super::super::content("w:", text)?);
                    }
                    result.push_str("</w:r>");
                }
                HeaderRun::Field(field) => {
                    let instruction = match field {
                        Field::Page => "PAGE".to_owned(),
                        Field::NumPages => "NUMPAGES".to_owned(),
                        Field::Date => "DATE".to_owned(),
                        Field::Reference(name) if reference_name(name) => {
                            format!("REF {}", xml::escape(name)?)
                        }
                        _ => return Err(Error::Unrepresentable),
                    };
                    result.push_str(&format!(
                        r#"<w:fldSimple w:instr=" {instruction} " w:dirty="true"/>"#
                    ));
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

struct Parsed {
    root: &'static str,
    runs: Vec<HeaderRun>,
    editable: bool,
    cost: usize,
}

pub(super) struct Catalog<'a> {
    types: Document<'a>,
    parts: BTreeMap<String, Parsed>,
}

impl<'a> Catalog<'a> {
    pub(super) fn new(book: &Opc<'a>) -> Result<Self> {
        Ok(Self {
            types: xml::parse(book.xml(opc::TYPES)?)?,
            parts: BTreeMap::new(),
        })
    }

    fn get(&mut self, book: &Opc<'_>, reference: Node<'_, '_>, slot: Slot) -> Result<&Parsed> {
        let id = reference
            .attribute((book.class.rel(), "id"))
            .ok_or(Error::InvalidPackage)?;
        let path = book.related(book.main, id, slot.kind)?;
        if !self.parts.contains_key(&path) {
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
            let doc = xml::parse(book.xml(&path)?)?;
            let parsed = parse(doc.root_element(), book.class.word(), slot.root())?;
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

fn field(instruction: &str) -> Option<Field> {
    let mut words = instruction.split_whitespace();
    let command = words.next()?;
    if command.eq_ignore_ascii_case("PAGE") {
        Some(Field::Page)
    } else if command.eq_ignore_ascii_case("NUMPAGES") {
        Some(Field::NumPages)
    } else if command.eq_ignore_ascii_case("DATE") {
        Some(Field::Date)
    } else if command.eq_ignore_ascii_case("REF") {
        let mut name = words.next()?;
        if let Some(quoted) = name.strip_prefix('"') {
            name = quoted.strip_suffix('"')?;
        }
        reference_name(name).then(|| Field::Reference(name.to_owned()))
    } else {
        None
    }
}

#[derive(Default)]
struct Complex {
    instruction: String,
    result: String,
    separated: bool,
}

struct Parser {
    runs: Vec<HeaderRun>,
    fields: Vec<Complex>,
    editable: bool,
}

impl Parser {
    fn text(&mut self, value: String) {
        if let Some(code) = self.fields.last_mut() {
            if code.separated {
                code.result.push_str(&value);
            }
        } else {
            self.runs.push(HeaderRun::Text(value));
        }
    }

    fn finish_field(&mut self, instruction: &str, result: String) {
        if let Some(value) = field(instruction)
            && self.fields.is_empty()
        {
            self.editable &= !instruction.contains('\\');
            self.runs.push(HeaderRun::Field(value));
        } else {
            self.editable = false;
            if !result.is_empty() {
                self.text(result);
            }
        }
    }

    fn marker(&mut self, kind: &str) -> Result<()> {
        match kind {
            "begin" => {
                if self.fields.len() >= 256 {
                    return Err(Error::Limit);
                }
                self.fields.push(Complex::default());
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
                self.finish_field(&top.instruction, top.result);
            }
            _ => return Err(Error::InvalidPackage),
        }
        Ok(())
    }

    fn run(&mut self, run: Node<'_, '_>, w: &str) -> Result<()> {
        let mut text: Option<String> = None;
        for child in xml::children(run).filter(Node::is_element) {
            if child.tag_name().namespace() != Some(w) {
                self.editable = false;
                continue;
            }
            match child.tag_name().name() {
                "fldChar" | "instrText" => {
                    if let Some(value) = text.take() {
                        self.text(value);
                    }
                    if child.has_tag_name((w, "fldChar")) {
                        let kind = child
                            .attribute((w, "fldCharType"))
                            .ok_or(Error::InvalidPackage)?;
                        self.marker(kind)?;
                    } else {
                        let field = self.fields.last_mut().ok_or(Error::InvalidPackage)?;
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
        for child in xml::children(p).filter(Node::is_element) {
            if child.has_tag_name((w, "r")) {
                self.run(child, w)?;
            } else if child.has_tag_name((w, "fldSimple")) {
                let instruction = child.attribute((w, "instr")).ok_or(Error::InvalidPackage)?;
                let result = super::super::collect(child, w)?.text;
                self.finish_field(instruction, result);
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

fn parse(root: Node<'_, '_>, w: &str, tag: &'static str) -> Result<Parsed> {
    if !root.has_tag_name((w, tag)) {
        return Err(Error::InvalidPackage);
    }
    let mut parser = Parser {
        runs: Vec::new(),
        fields: Vec::new(),
        editable: true,
    };
    let mut paragraphs = 0;
    for child in xml::children(root).filter(Node::is_element) {
        if child.has_tag_name((w, "p")) {
            if paragraphs > 0 {
                parser.text("\n".into());
                parser.editable = false;
            }
            paragraphs += 1;
            parser.paragraph(child, w)?;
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
            _ => 0,
        };
        used.checked_add(size_of::<HeaderRun>() + bytes)
            .ok_or(Error::Limit)
    })?;
    Ok(Parsed {
        root: tag,
        runs: parser.runs,
        editable: parser.editable,
        cost,
    })
}
