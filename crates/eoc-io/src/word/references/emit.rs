use super::*;
use fields::Form;

fn allowed(node: Node<'_, '_>, w: &str, rel: Option<&str>) -> bool {
    if whitespace(node) || crate::word::simple_content(node, w) {
        return true;
    }
    if node.tag_name().namespace() != Some(w) {
        return false;
    }
    let attrs: &[&str] = match node.tag_name().name() {
        "r" => &["rsidR", "rsidRPr", "rsidDel"],
        "hyperlink" => &["anchor", "history"],
        "bookmarkStart" => &["name", "id"],
        "bookmarkEnd" | "commentRangeStart" | "commentRangeEnd" | "commentReference" => &["id"],
        "fldSimple" => &["instr", "fldLock", "dirty"],
        "fldChar" if fields::opening(node, w) => &["fldCharType", "fldLock", "dirty"],
        "fldChar" => &["fldCharType"],
        "footnoteReference" | "endnoteReference" => &["id", "customMarkFollows"],
        "instrText" => {
            return node
                .attributes()
                .all(|a| (a.namespace(), a.name()) == (Some(crate::word::SPACE.0), "space"))
                && node.children().all(|n| n.is_text());
        }
        "rPr" => return crate::word::repeatable(node, w),
        _ => return false,
    };
    let hyperlink = node.has_tag_name((w, "hyperlink"));
    let mut target = false;
    for attr in node.attributes() {
        if hyperlink
            && (attr.name() == "anchor" && attr.namespace() == Some(w)
                || attr.name() == "id"
                    && attr.namespace().is_some_and(|ns| {
                        rel.map_or_else(
                            || {
                                [crate::Conformance::Strict, crate::Conformance::Transitional]
                                    .into_iter()
                                    .any(|class| class.rel() == ns)
                            },
                            |r| ns == r,
                        )
                    }))
        {
            if target {
                return false;
            }
            target = true;
        } else if attr.namespace() != Some(w) || !attrs.contains(&attr.name()) {
            return false;
        }
    }
    if hyperlink || matches!(node.tag_name().name(), "r" | "fldSimple") {
        return node.children().all(|n| allowed(n, w, rel));
    }
    node.children().all(whitespace)
}

pub(super) fn ordinary(p: Node<'_, '_>, w: &str, rel: Option<&str>) -> bool {
    if p.ancestors().any(crate::word::wrapper) {
        return false;
    }
    let first = p.first_element_child();
    p.children()
        .all(|n| Some(n) == first && n.has_tag_name((w, "pPr")) || allowed(n, w, rel))
}

/// A paragraph's part in a contents field that reaches into other paragraphs.
pub(super) struct Listed {
    pub(super) open: Option<usize>,
    pub(super) close: bool,
    pub(super) styles: Option<Vec<(usize, String)>>,
}

pub(super) struct Bindings<'a> {
    pub(super) links: &'a BTreeMap<String, String>,
    pub(super) marks: BTreeMap<usize, i64>,
    pub(super) notes: BTreeMap<usize, i64>,
    pub(super) comments: Vec<(Range<usize>, Vec<i64>)>,
}

#[derive(Default)]
struct Edge<'a> {
    starts: Vec<usize>,
    ends: Vec<usize>,
    /// Comment marks at this place, closing before opening.
    comments: [String; 2],
    style: Option<&'a str>,
}

fn styles<'a>(
    p: Node<'a, '_>,
    w: &str,
    text: &str,
    edges: &mut BTreeMap<usize, Edge<'a>>,
) -> Result<()> {
    if !p
        .descendants()
        .any(|n| n.has_tag_name((w, "r")) && n.children().any(|c| c.has_tag_name((w, "rPr"))))
    {
        return Ok(());
    }
    let parsed = collect(p, w)?;
    if parsed.text != text {
        return Err(Error::Unrepresentable);
    }
    let raw = p.document().input_text();
    for run in p.descendants().filter(|n| n.has_tag_name((w, "r"))) {
        let Some(pr) = run
            .first_element_child()
            .filter(|n| n.has_tag_name((w, "rPr")))
        else {
            continue;
        };
        // Runs that only hold field or comment marks show no formatted text.
        if run.children().all(|n| {
            n == pr
                || whitespace(n)
                || ["fldChar", "instrText", "commentReference"]
                    .into_iter()
                    .any(|name| n.has_tag_name((w, name)))
        }) {
            continue;
        }
        if !run
            .children()
            .all(|n| n == pr || crate::word::simple_content(n, w))
        {
            return Err(Error::Unrepresentable);
        }
        let first = parsed
            .segments
            .partition_point(|s| s.node.range().start < run.range().start);
        let last = parsed
            .segments
            .partition_point(|s| s.node.range().start < run.range().end);
        if first == last {
            return Err(Error::Unrepresentable);
        }
        let start = parsed.segments[first].bytes.start;
        let end = parsed.segments[last - 1].bytes.end;
        if start == end {
            return Err(Error::Unrepresentable);
        }
        edges.entry(start).or_default().style = Some(&raw[pr.range()]);
        edges.entry(end).or_default().style = Some("");
    }
    Ok(())
}

/// Run properties of a regenerated contents entry, each from its place in the new text onwards.
pub(super) fn entry_styles(model: &Model, id: ObjectId, w: &str) -> Result<Vec<(usize, String)>> {
    let formats = model.text_formats(id)?;
    let characters = &model.paragraph_properties(id)?.characters;
    let cuts: BTreeSet<_> = formats
        .iter()
        .map(|run| &run.bytes)
        .chain(characters.iter().map(|run| &run.bytes))
        .flat_map(|bytes| [bytes.start, bytes.end])
        .collect();
    let source = format!(r#"<w:rPr xmlns:w="{w}"/>"#);
    let parent = xml::parse(&source)?;
    let mut result = Vec::with_capacity(cuts.len());
    for at in cuts {
        let mut inner = String::new();
        if let Some(run) = characters.iter().find(|run| run.bytes.contains(&at)) {
            let style = model
                .named_style(run.style)?
                .ok_or(Error::Unrepresentable)?;
            inner.push_str(&format!(
                r#"<w:rStyle w:val="{}"/>"#,
                attribute(&style.key)?
            ));
        }
        if let Some(run) = formats.iter().find(|run| run.bytes.contains(&at)) {
            inner.push_str(&crate::word::properties::render_format(
                parent.root_element(),
                w,
                &run.format,
            )?);
        }
        result.push((
            at,
            if inner.is_empty() {
                inner
            } else {
                format!(r#"<w:rPr xmlns:w="{w}">{inner}</w:rPr>"#)
            },
        ));
    }
    Ok(result)
}

fn code(instruction: &str) -> Result<String> {
    if instruction.contains(['\r', '\n']) {
        return Err(Error::Unrepresentable);
    }
    attribute(instruction)
}

fn index_instruction(key: &str) -> Result<String> {
    let value = key.replace('\\', "\\\\").replace('"', "\\\"");
    code(&format!("XE \"{value}\""))
}

/// The attribute that new `w:` elements need where the paragraph lacks the prefix.
pub(super) fn declaration(p: Node<'_, '_>, w: &str) -> String {
    if p.lookup_namespace_uri(Some("w")) == Some(w) {
        String::new()
    } else {
        format!(r#" xmlns:w="{w}""#)
    }
}

/// The run that refers to a stored note.
pub(super) fn note_mark(ns: &str, reference: &TextReference, id: i64) -> Result<String> {
    let (kind, note) = notes::Kind::from_ref(&reference.kind).ok_or(Error::Unrepresentable)?;
    let tag = kind.reference();
    Ok(if let Some(value) = &note.citation {
        let custom = crate::word::content("w:", value)?;
        format!(r#"<w:r{ns}><w:{tag} w:id="{id}" w:customMarkFollows="1"/>{custom}</w:r>"#)
    } else {
        format!(r#"<w:r{ns}><w:{tag} w:id="{id}"/></w:r>"#)
    })
}

struct Output<'a> {
    xml: String,
    budget: &'a mut usize,
    declaration: String,
    rel: &'a str,
    forms: BTreeMap<usize, Form<'a>>,
    default: Form<'a>,
    history: &'a str,
}

impl Output<'_> {
    fn append(&mut self, value: &str) -> Result<()> {
        charge(self.budget, value.len())?;
        self.xml
            .try_reserve(value.len())
            .map_err(|_| Error::Limit)?;
        self.xml.push_str(value);
        Ok(())
    }

    fn start(
        &mut self,
        bindings: &Bindings<'_>,
        index: usize,
        reference: &TextReference,
    ) -> Result<()> {
        let ns = &self.declaration;
        let xml = match &reference.kind {
            ReferenceKind::Bookmark(name) => {
                let id = bindings.marks.get(&index).ok_or(Error::Unrepresentable)?;
                let name = attribute(name)?;
                format!(r#"<w:bookmarkStart{ns} w:id="{id}" w:name="{name}"/>"#)
            }
            ReferenceKind::Hyperlink(target) => {
                if let Some(name) = target.strip_prefix('#') {
                    if !valid(name) {
                        return Err(Error::Unrepresentable);
                    }
                    let name = attribute(name)?;
                    format!(r#"<w:hyperlink{ns} w:anchor="{name}"{}>"#, self.history)
                } else {
                    let id = attribute(bindings.links.get(target).ok_or(Error::Unrepresentable)?)?;
                    format!(
                        r#"<w:hyperlink{ns} xmlns:r="{}" r:id="{id}"{}>"#,
                        self.rel, self.history
                    )
                }
            }
            ReferenceKind::Footnote(_) | ReferenceKind::Endnote(_) => {
                let id = bindings.notes.get(&index).ok_or(Error::Unrepresentable)?;
                note_mark(ns, reference, *id)?
            }
            ReferenceKind::IndexEntry(value) => {
                let instruction = index_instruction(value)?;
                format!(r#"<w:fldSimple{ns} w:instr="{instruction}"/>"#)
            }
            ReferenceKind::Kept(_) => return Err(Error::Unrepresentable),
            ReferenceKind::Field(field) => {
                let instruction = code(&field.instruction)?;
                let locked = if field.locked {
                    r#" w:fldLock="1""#
                } else {
                    ""
                };
                let dirty = if field.dirty { r#" w:dirty="1""# } else { "" };
                if let Form::Complex(original) =
                    self.forms.get(&index).copied().unwrap_or(self.default)
                {
                    let runs = original.map(str::to_owned).unwrap_or_else(|| format!(
                        r#"<w:r{ns}><w:instrText xml:space="preserve">{instruction}</w:instrText></w:r>"#
                    ));
                    format!(
                        r#"<w:r{ns}><w:fldChar w:fldCharType="begin"{locked}{dirty}/></w:r>{runs}<w:r{ns}><w:fldChar w:fldCharType="separate"/></w:r>"#
                    )
                } else {
                    format!(r#"<w:fldSimple{ns} w:instr="{instruction}"{locked}{dirty}>"#)
                }
            }
        };
        self.append(&xml)
    }

    fn end(
        &mut self,
        bindings: &Bindings<'_>,
        index: usize,
        reference: &TextReference,
    ) -> Result<()> {
        match reference.kind {
            ReferenceKind::Bookmark(_) => {
                let id = bindings.marks.get(&index).ok_or(Error::Unrepresentable)?;
                self.append(&format!(
                    r#"<w:bookmarkEnd{} w:id="{id}"/>"#,
                    self.declaration
                ))
            }
            ReferenceKind::Hyperlink(_) => self.append("</w:hyperlink>"),
            ReferenceKind::Field(_)
                if matches!(
                    self.forms.get(&index).copied().unwrap_or(self.default),
                    Form::Complex(_)
                ) =>
            {
                self.append(&format!(
                    r#"<w:r{}><w:fldChar w:fldCharType="end"/></w:r>"#,
                    self.declaration
                ))
            }
            ReferenceKind::Field(_) => self.append("</w:fldSimple>"),
            _ => Ok(()),
        }
    }

    fn run(&mut self, value: &str, style: &str) -> Result<()> {
        if !value.is_empty() {
            self.append(&format!("<w:r{}>", self.declaration))?;
            self.append(style)?;
            self.append(&crate::word::content("w:", value)?)?;
            self.append("</w:r>")?;
        }
        Ok(())
    }
}

pub(super) fn render(
    book: &Opc<'_>,
    p: Node<'_, '_>,
    text: &str,
    (old, refs): (&[TextReference], &[TextReference]),
    bindings: &Bindings<'_>,
    listed: &Listed,
    budget: &mut usize,
) -> Result<String> {
    let w = book.class.word();
    // An open field needs separate markers, which a simple field cannot offer.
    let mut forms = fields::forms(p, w, old, refs)?;
    if let Some(index) = listed.open
        && !matches!(forms.get(&index), Some(Form::Complex(_)))
    {
        forms.insert(index, Form::Complex(None));
    }
    if !ordinary(p, w, Some(book.class.rel())) {
        return Err(Error::Unrepresentable);
    }
    let mut edges = BTreeMap::<usize, Edge<'_>>::new();
    for (index, entry) in refs.iter().enumerate() {
        edges
            .entry(entry.bytes.start)
            .or_default()
            .starts
            .push(index);
        if !entry.bytes.is_empty() {
            edges.entry(entry.bytes.end).or_default().ends.push(index);
        }
    }
    if let Some(entry) = &listed.styles {
        for (at, style) in entry {
            edges.entry(*at).or_default().style = Some(style);
        }
    } else {
        styles(p, w, text, &mut edges)?;
    }
    let declaration = declaration(p, w);
    for (bytes, keys) in &bindings.comments {
        let (start, end) = crate::word::review::comment_marks(&declaration, keys);
        edges.entry(bytes.start).or_default().comments[1].push_str(&start);
        edges.entry(bytes.end).or_default().comments[0].insert_str(0, &end);
    }
    let mut out = Output {
        xml: String::new(),
        budget,
        declaration,

        rel: book.class.rel(),
        forms,
        history: if p.descendants().any(|n| {
            n.has_tag_name((w, "hyperlink"))
                && matches!(n.attribute((w, "history")), Some("1" | "true" | "on"))
        }) {
            r#" w:history="1""#
        } else {
            ""
        },
        default: if p.descendants().any(|n| n.has_tag_name((w, "fldChar")))
            || refs
                .iter()
                .any(|r| matches!(r.kind, ReferenceKind::Hyperlink(_)))
        {
            Form::Complex(None)
        } else {
            Form::Simple
        },
    };
    if let Some(pr) = p
        .first_element_child()
        .filter(|n| n.has_tag_name((w, "pPr")))
    {
        out.append(&p.document().input_text()[pr.range()])?;
    }
    let mut cursor = 0;
    let mut style = "";
    for (at, edge) in edges {
        out.run(text.get(cursor..at).ok_or(Error::Unrepresentable)?, style)?;
        if let Some(value) = edge.style {
            style = value;
        }
        for index in edge.ends.into_iter().rev() {
            if Some(index) == listed.open {
                continue;
            }
            out.end(bindings, index, &refs[index])?;
        }
        for marks in &edge.comments {
            out.append(marks)?;
        }
        for index in edge.starts {
            out.start(bindings, index, &refs[index])?;
            if refs[index].bytes.is_empty() && Some(index) != listed.open {
                out.end(bindings, index, &refs[index])?;
            }
        }
        cursor = at;
    }
    out.run(text.get(cursor..).ok_or(Error::Unrepresentable)?, style)?;
    if listed.close {
        out.append(&closing(w))?;
    }
    Ok(out.xml)
}
