//! Reads finished files with hayro-syntax. Nothing here depends on how the writer spells them.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use hayro_syntax::Pdf;
use hayro_syntax::object::{
    Array, Dict, MaybeRef, Name, Object, ObjectIdentifier, Stream, String as Text,
};

#[derive(Debug)]
pub struct Glyph {
    pub text: String,
    /// Page coordinates in points from the lower left.
    pub origin: [f64; 2],
}

#[derive(Default)]
pub struct Page {
    /// Text of each marked sequence with the language of its spans.
    pub marked: BTreeMap<i32, Vec<(Option<String>, String)>>,
    pub artifacts: String,
    pub glyphs: Vec<Glyph>,
}

pub struct File {
    pdf: Pdf,
    ids: Vec<ObjectIdentifier>,
    pub pages: Vec<Page>,
}

pub fn text(value: &Text<'_>) -> String {
    let bytes = value.as_bytes();
    let Some(units) = bytes.strip_prefix(&[0xfe, 0xff]) else {
        return String::from_utf8(bytes.to_vec()).unwrap();
    };
    let units: Vec<_> = units
        .chunks(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).unwrap()
}

fn concat(a: [f64; 6], b: [f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

/// Character codes of an embedded font, from its ToUnicode CMap.
fn characters(font: &Dict<'_>) -> BTreeMap<u8, String> {
    assert_eq!(font.get::<Name>("Subtype").unwrap().as_str(), "Type3");
    let programs = font.get::<Dict>("CharProcs").unwrap();
    let descriptor = font.get::<Dict>("FontDescriptor").unwrap();
    assert!(descriptor.contains_key("Flags") && descriptor.contains_key("FontName"));
    let map = font.get::<Stream>("ToUnicode").unwrap().decoded().unwrap();
    let map = std::str::from_utf8(&map).unwrap();
    let mut result = BTreeMap::new();
    for block in map.split("beginbfchar").skip(1) {
        let (block, _) = block.split_once("endbfchar").unwrap();
        let mut items = block.split_ascii_whitespace();
        while let (Some(code), Some(value)) = (items.next(), items.next()) {
            let hex = |s: &str| {
                let s = s.trim_matches(['<', '>']);
                (0..s.len() / 2)
                    .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
                    .collect::<Vec<_>>()
            };
            let units: Vec<_> = hex(value)
                .chunks(2)
                .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                .collect();
            result.insert(hex(code)[0], String::from_utf16(&units).unwrap());
        }
    }
    assert_eq!(programs.len(), result.len());
    result
}

#[derive(Clone)]
enum Mark {
    Content(i32),
    Artifact,
    Span(Option<String>),
}

fn read(page: &hayro_syntax::page::Page<'_>) -> Page {
    let mut out = Page::default();
    let mut fonts = BTreeMap::new();
    let mut font = String::new();
    let mut matrix = [1., 0., 0., 1., 0., 0.];
    let mut saved = Vec::new();
    let mut place = matrix;
    let mut marks: Vec<Mark> = Vec::new();
    let mut operations = page.operations();
    while let Some(item) = operations.next() {
        let operands: Vec<_> = item.operands().cloned().collect();
        let numbers = || -> [f64; 6] {
            std::array::from_fn(|i| match &operands[i] {
                Object::Number(n) => n.as_f64(),
                other => panic!("{other:?}"),
            })
        };
        let owner = marks
            .iter()
            .rev()
            .find(|mark| !matches!(mark, Mark::Span(_)))
            .cloned();
        match &item.operator[..] {
            b"q" => saved.push(matrix),
            b"Q" => matrix = saved.pop().unwrap(),
            b"cm" => matrix = concat(numbers(), matrix),
            b"Tm" => place = numbers(),
            b"Tf" => {
                let Object::Name(name) = &operands[0] else {
                    panic!()
                };
                font = name.as_str().to_owned();
                fonts
                    .entry(font.clone())
                    .or_insert_with(|| characters(&page.resources().get_font(name).unwrap()));
            }
            b"BMC" => {
                assert_eq!(
                    operands[0].clone().into_name().unwrap().as_str(),
                    "Artifact"
                );
                marks.push(Mark::Artifact);
            }
            b"BDC" => {
                let name = operands[0].clone().into_name().unwrap();
                let dict = operands[1].clone().into_dict().unwrap();
                let mark = if name.as_str() == "Artifact" {
                    Mark::Artifact
                } else if let Some(id) = dict.get::<i32>("MCID") {
                    assert!(out.marked.insert(id, Vec::new()).is_none());
                    // Nested marked content would give the same glyphs two owners.
                    assert!(owner.is_none());
                    Mark::Content(id)
                } else {
                    assert_eq!(name.as_str(), "Span");
                    Mark::Span(dict.get::<Text>("Lang").map(|tag| text(&tag)))
                };
                marks.push(mark);
            }
            b"EMC" => drop(marks.pop().unwrap()),
            b"Tj" => {
                let Object::String(codes) = &operands[0] else {
                    panic!()
                };
                let value: String = codes.as_bytes().iter().map(|c| &*fonts[&font][c]).collect();
                let at = concat(place, matrix);
                out.glyphs.push(Glyph {
                    text: value.clone(),
                    origin: [at[4], at[5]],
                });
                match owner.expect("text outside the structure and the artifacts") {
                    Mark::Content(id) => {
                        let language = marks.iter().rev().find_map(|mark| match mark {
                            Mark::Span(language) => language.clone(),
                            _ => None,
                        });
                        let runs = out.marked.get_mut(&id).unwrap();
                        match runs.last_mut() {
                            Some((known, run)) if *known == language => run.push_str(&value),
                            _ => runs.push((language, value)),
                        }
                    }
                    _ => out.artifacts.push_str(&value),
                }
            }
            b"f" | b"f*" | b"S" | b"sh" | b"Do" => {
                assert!(
                    owner.is_some(),
                    "ink outside the structure and the artifacts"
                );
            }
            _ => {}
        }
    }
    assert!(marks.is_empty() && saved.is_empty());
    out
}

fn reference(item: &MaybeRef<Object<'_>>) -> Option<ObjectIdentifier> {
    item.as_obj_ref().map(Into::into)
}

#[derive(Default)]
struct Walk {
    marks: BTreeMap<(ObjectIdentifier, i32), ObjectIdentifier>,
    annotations: BTreeMap<ObjectIdentifier, ObjectIdentifier>,
    notes: BTreeSet<Vec<u8>>,
}

impl File {
    pub fn open(bytes: Vec<u8>) -> Self {
        let pdf = Pdf::new(bytes).unwrap();
        let (ids, pages) = {
            let root: Dict = pdf.xref().get(pdf.xref().root_id()).unwrap();
            let kids = root
                .get::<Dict>("Pages")
                .unwrap()
                .get::<Array>("Kids")
                .unwrap();
            let ids: Vec<_> = kids
                .raw_iter()
                .map(|kid| reference(&kid).unwrap())
                .collect();
            let pages: Vec<_> = pdf.pages().iter().map(read).collect();
            (ids, pages)
        };
        assert_eq!(ids.len(), pages.len());
        Self { pdf, ids, pages }
    }

    pub fn catalog(&self) -> Dict<'_> {
        self.pdf.xref().get(self.pdf.xref().root_id()).unwrap()
    }

    pub fn metadata(&self) -> &hayro_syntax::metadata::Metadata {
        self.pdf.metadata()
    }

    pub fn page(&self, index: usize) -> Dict<'_> {
        self.pdf.xref().get(self.ids[index]).unwrap()
    }

    fn number(&self, id: ObjectIdentifier) -> usize {
        self.ids.iter().position(|page| *page == id).unwrap()
    }

    /// One line for each child of the document element, with every tree invariant checked.
    pub fn structure(&self) -> Vec<String> {
        let root = self.catalog().get::<Dict>("StructTreeRoot").unwrap();
        assert!(
            self.catalog()
                .get::<Dict>("MarkInfo")
                .unwrap()
                .get::<bool>("Marked")
                .unwrap()
        );
        let root_id: ObjectIdentifier = self.catalog().get_ref("StructTreeRoot").unwrap().into();
        let document: ObjectIdentifier = root.get_ref("K").unwrap().into();
        let mut walk = Walk::default();
        let element: Dict = self.pdf.xref().get(document).unwrap();
        assert_eq!(element.get::<Name>("S").unwrap().as_str(), "Document");
        assert_eq!(
            ObjectIdentifier::from(element.get_ref("P").unwrap()),
            root_id
        );
        let mut lines = Vec::new();
        for kid in element.get::<Array>("K").unwrap().raw_iter() {
            let id = reference(&kid).expect("page content directly below the document");
            let mut line = String::new();
            self.element(id, document, &mut walk, &mut line);
            lines.push(line);
        }
        self.parents(&root, &walk);
        lines
    }

    fn element(
        &self,
        id: ObjectIdentifier,
        parent: ObjectIdentifier,
        walk: &mut Walk,
        out: &mut String,
    ) {
        let element: Dict = self.pdf.xref().get(id).unwrap();
        assert_eq!(
            ObjectIdentifier::from(element.get_ref("P").unwrap()),
            parent
        );
        let role = element.get::<Name>("S").unwrap();
        out.push_str(role.as_str());
        let mut details = Vec::new();
        if let Some(tag) = element.get::<Text>("Lang") {
            details.push(text(&tag));
        }
        if let Some(alt) = element.get::<Text>("Alt") {
            details.push(format!("alt={}", text(&alt)));
        }
        if let Some(attributes) = element.get::<Dict>("A") {
            for key in ["ListNumbering", "Scope"] {
                if let Some(value) = attributes.get::<Name>(key) {
                    details.push(value.as_str().to_owned());
                }
            }
            for (key, name) in [("RowSpan", "rows"), ("ColSpan", "columns")] {
                if let Some(value) = attributes.get::<i32>(key) {
                    details.push(format!("{name}={value}"));
                }
            }
        }
        if matches!(role.as_str(), "Figure" | "Formula") {
            let bounds = element
                .get::<Dict>("A")
                .unwrap()
                .get::<Array>("BBox")
                .unwrap();
            let [x, y, right, top] =
                <[f32; 4]>::try_from(bounds.iter::<f32>().collect::<Vec<_>>()).unwrap();
            assert!(x < right && y < top);
        }
        if role.as_str() == "Note" {
            let key = element.get::<Text>("ID").unwrap().as_bytes().to_vec();
            assert!(walk.notes.insert(key), "note identifiers are unique");
        }
        if !details.is_empty() {
            write!(out, "({})", details.join(",")).unwrap();
        }
        out.push('[');
        let own = element.get_ref("Pg").map(ObjectIdentifier::from);
        let mut parts: Vec<String> = Vec::new();
        for kid in element.get::<Array>("K").unwrap().raw_iter() {
            let (page, index) = match &kid {
                MaybeRef::Ref(target) => {
                    let mut part = String::new();
                    self.element((*target).into(), id, walk, &mut part);
                    parts.push(part);
                    continue;
                }
                MaybeRef::NotRef(Object::Number(index)) => (own.unwrap(), index.as_i64() as i32),
                MaybeRef::NotRef(Object::Dict(item)) => {
                    let page: ObjectIdentifier = item.get_ref("Pg").unwrap().into();
                    if item.get::<Name>("Type").unwrap().as_str() == "OBJR" {
                        let target: ObjectIdentifier = item.get_ref("Obj").unwrap().into();
                        assert!(walk.annotations.insert(target, id).is_none());
                        parts.push(self.annotation(target, page));
                        continue;
                    }
                    (page, item.get::<i32>("MCID").unwrap())
                }
                MaybeRef::NotRef(other) => panic!("{other:?}"),
            };
            assert!(walk.marks.insert((page, index), id).is_none());
            for (language, value) in &self.pages[self.number(page)].marked[&index] {
                match language {
                    Some(tag) => parts.push(format!("{tag}:{value:?}")),
                    None => match parts.last_mut() {
                        // Lines of one element read as one run of text.
                        Some(last) if last.starts_with('"') => {
                            last.pop();
                            last.push_str(&format!("{value:?}")[1..]);
                        }
                        _ => parts.push(format!("{value:?}")),
                    },
                }
            }
        }
        out.push_str(&parts.join(" "));
        out.push(']');
    }

    fn annotation(&self, id: ObjectIdentifier, page: ObjectIdentifier) -> String {
        let item: Dict = self.pdf.xref().get(id).unwrap();
        assert_eq!(item.get::<Name>("Subtype").unwrap().as_str(), "Link");
        assert!(!text(&item.get::<Text>("Contents").unwrap()).is_empty());
        let listed = self.page(self.number(page)).get::<Array>("Annots").unwrap();
        assert!(listed.raw_iter().any(|entry| reference(&entry) == Some(id)));
        if let Some(target) = item.get::<Array>("Dest") {
            let page = target.raw_iter().next().unwrap();
            return format!("@{}", self.number(reference(&page).unwrap()) + 1);
        }
        let action = item.get::<Dict>("A").unwrap();
        format!("@{}", text(&action.get::<Text>("URI").unwrap()))
    }

    // The parent tree must lead back to the element that lists each piece of content.
    fn parents(&self, root: &Dict<'_>, walk: &Walk) {
        let entries = root
            .get::<Dict>("ParentTree")
            .unwrap()
            .get::<Array>("Nums")
            .unwrap();
        let mut items = entries.raw_iter();
        let mut tree = BTreeMap::new();
        while let Some(MaybeRef::NotRef(Object::Number(key))) = items.next() {
            tree.insert(key.as_i64() as i32, items.next().unwrap());
        }
        assert_eq!(
            root.get::<i32>("ParentTreeNextKey").unwrap() as usize,
            tree.len()
        );
        let mut marks = 0;
        for (index, page) in self.pages.iter().enumerate() {
            let dict = self.page(index);
            assert_eq!(dict.get::<Name>("Tabs").unwrap().as_str(), "S");
            let key = dict.get::<i32>("StructParents").unwrap();
            let Some(MaybeRef::NotRef(Object::Array(owners))) = tree.get(&key) else {
                panic!()
            };
            let owners: Vec<_> = owners.raw_iter().map(|o| reference(&o).unwrap()).collect();
            assert_eq!(owners.len(), page.marked.len());
            for (mark, owner) in owners.iter().enumerate() {
                assert_eq!(walk.marks[&(self.ids[index], mark as i32)], *owner);
            }
            marks += owners.len();
            for entry in dict.get::<Array>("Annots").unwrap().raw_iter() {
                let id = reference(&entry).unwrap();
                let item: Dict = self.pdf.xref().get(id).unwrap();
                let key = item.get::<i32>("StructParent").unwrap();
                assert_eq!(reference(&tree[&key]).unwrap(), walk.annotations[&id]);
            }
        }
        assert_eq!(marks, walk.marks.len());
    }

    /// Titles indented by depth, with the one-based target page.
    pub fn bookmarks(&self) -> Vec<String> {
        let Some(root) = self.catalog().get::<Dict>("Outlines") else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        let count = self.siblings(&root, 0, &mut lines);
        assert_eq!(root.get::<i32>("Count").unwrap(), count);
        lines
    }

    fn siblings(&self, parent: &Dict<'_>, depth: usize, lines: &mut Vec<String>) -> i32 {
        let mut next = parent.get_ref("First");
        let mut previous = None;
        let mut total = 0;
        while let Some(id) = next {
            let item: Dict = self.pdf.xref().get(id.into()).unwrap();
            assert_eq!(item.get_ref("Prev"), previous);
            let target = item
                .get::<Array>("Dest")
                .unwrap()
                .raw_iter()
                .next()
                .unwrap();
            lines.push(format!(
                "{}{} {}",
                "  ".repeat(depth),
                text(&item.get::<Text>("Title").unwrap()),
                self.number(reference(&target).unwrap()) + 1
            ));
            let below = self.siblings(&item, depth + 1, lines);
            assert_eq!(item.get::<i32>("Count").unwrap_or(0), below);
            total += 1 + below;
            previous = Some(id);
            next = item.get_ref("Next");
        }
        assert_eq!(parent.get_ref("Last"), previous);
        total
    }
}
