use super::*;
use roxmltree::{Document, NodeId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    Foot,
    End,
}

impl Kind {
    fn part(self) -> &'static str {
        match self {
            Self::Foot => "footnotes",
            Self::End => "endnotes",
        }
    }

    fn element(self) -> &'static str {
        match self {
            Self::Foot => "footnote",
            Self::End => "endnote",
        }
    }

    fn mark(self) -> &'static str {
        match self {
            Self::Foot => "footnoteRef",
            Self::End => "endnoteRef",
        }
    }

    pub(super) fn reference(self) -> &'static str {
        match self {
            Self::Foot => "footnoteReference",
            Self::End => "endnoteReference",
        }
    }

    pub(super) fn from_ref(kind: &ReferenceKind) -> Option<(Self, &Note)> {
        match kind {
            ReferenceKind::Footnote(n) => Some((Self::Foot, n)),
            ReferenceKind::Endnote(n) => Some((Self::End, n)),
            _ => None,
        }
    }
}

/// The separators that the document settings name for both kinds of notes. Word ignores any other one.
pub(super) fn named(book: &Opc<'_>) -> Result<[Vec<i64>; 2]> {
    let mut found = [Vec::new(), Vec::new()];
    let Some((_, document)) = crate::word::sections::settings_source(book)? else {
        return Ok(found);
    };
    let w = book.class.word();
    for (kind, group) in [(Kind::Foot, "footnotePr"), (Kind::End, "endnotePr")] {
        for node in xml::children(document.root_element())
            .filter(|n| n.has_tag_name((w, group)))
            .flat_map(xml::children)
            .filter(|n| n.has_tag_name((w, kind.element())))
        {
            found[kind as usize].push(id(node, w).map_err(|_| Error::InvalidPackage)?);
        }
    }
    Ok(found)
}

pub(super) fn id(n: Node<'_, '_>, w: &str) -> Result<i64> {
    n.attribute((w, "id"))
        .and_then(|s| s.trim().parse().ok())
        .ok_or(Error::Unsupported)
}

struct Source<'a> {
    path: String,
    document: Document<'a>,
    ids: BTreeMap<i64, NodeId>,
}

impl<'a> Source<'a> {
    fn open(book: &Opc<'a>, kind: Kind) -> Result<Option<Self>> {
        let Some(path) = book.single_related(book.main, kind.part())? else {
            return Ok(None);
        };
        let w = book.class.word();
        let document = xml::parse(book.xml(&path)?)?;
        let root = document.root_element();
        if !root.has_tag_name((w, kind.part())) {
            return Err(Error::InvalidPackage);
        }
        let mut ids = BTreeMap::new();
        for note in xml::children(root).filter(|n| n.has_tag_name((w, kind.element()))) {
            let key = id(note, w).map_err(|_| Error::InvalidPackage)?;
            if ids.insert(key, note.id()).is_some() {
                return Err(Error::InvalidPackage);
            }
        }
        Ok(Some(Self {
            path,
            document,
            ids,
        }))
    }

    fn get(&self, key: i64) -> Result<Node<'_, 'a>> {
        self.ids
            .get(&key)
            .and_then(|&id| self.document.get_node(id))
            .ok_or(Error::Unsupported)
    }
}

fn custom(mark: Node<'_, '_>, w: &str) -> Result<Option<String>> {
    if !on(mark, w, "customMarkFollows")? {
        return Ok(None);
    }
    let text = mark.next_sibling_element().ok_or(Error::Unsupported)?;
    if !citation(text, w)? || !text.children().all(|t| t.is_text()) {
        return Err(Error::Unsupported);
    }
    let value: String = text.children().filter_map(|n| n.text()).collect();
    valid(&value)
        .then_some(Some(value))
        .ok_or(Error::Unsupported)
}

fn contents(
    source: Node<'_, '_>,
    w: &str,
    kind: Kind,
    mark: Option<&str>,
    remaining: &mut usize,
) -> Result<(String, NoteFormat)> {
    if !matches!(source.attribute((w, "type")), None | Some("normal")) {
        return Err(Error::Unsupported);
    }
    let mut body = String::new();
    let mut format = NoteFormat::default();
    let mut first = true;
    for p in source.children().filter(Node::is_element) {
        if !p.has_tag_name((w, "p"))
            || p.descendants().any(|n| {
                note_kind(n, w).is_some()
                    || crate::word::wrapper(n)
                    || n.tag_name().namespace() == Some(w)
                        && matches!(
                            n.tag_name().name(),
                            "fldSimple"
                                | "instrText"
                                | "fldChar"
                                | "drawing"
                                | "object"
                                | "pict"
                                | "sdt"
                                | "tbl"
                        )
            })
        {
            return Err(Error::Unsupported);
        }
        if !crate::word::unread::scan(p, w, 0, |_| false)?.is_empty() {
            return Err(Error::Unsupported);
        }
        let paragraph = collect(p, w)?;
        let mut text = paragraph.text.as_str();
        let mut skipped = 0;
        if first {
            if let Some(custom) = mark
                && !p.descendants().any(|n| n.has_tag_name((w, kind.mark())))
                && paragraph
                    .segments
                    .first()
                    .is_some_and(|s| text.get(s.bytes.clone()) == Some(custom))
            {
                text = &text[custom.len()..];
                skipped = custom.len();
            }
            first = false;
        } else {
            charge(remaining, 1)?;
            body.push('\n');
        }
        charge(remaining, text.len())?;
        let start = body.len();
        body.push_str(text);
        super::note_format::read(p, w, &paragraph, (start, skipped), &mut format, remaining)?;
    }
    if first
        || body
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n'))
    {
        return Err(Error::Unsupported);
    }
    super::note_format::simplify(&mut format, &body);
    Ok((body, format))
}

#[derive(Default)]
pub(super) struct Sources<'a>([Option<Source<'a>>; 2]);

impl<'a> Sources<'a> {
    /// The note of this type among those that the settings name. The outer option tells whether there are notes.
    pub(super) fn special(
        &mut self,
        book: &Opc<'a>,
        kind: Kind,
        tag: &str,
        named: &[i64],
    ) -> Result<Option<Option<Node<'_, 'a>>>> {
        let slot = &mut self.0[kind as usize];
        if slot.is_none() {
            *slot = Source::open(book, kind)?;
        }
        let w = book.class.word();
        Ok(slot.as_ref().map(|source| {
            source
                .ids
                .iter()
                .filter(|(id, _)| named.contains(id))
                .filter_map(|(_, &id)| source.document.get_node(id))
                .find(|note| note.attribute((w, "type")) == Some(tag))
        }))
    }

    pub(super) fn path(&self, kind: Kind) -> Option<&str> {
        self.0[kind as usize]
            .as_ref()
            .map(|source| source.path.as_str())
    }

    pub(super) fn read(
        &mut self,
        book: &Opc<'a>,
        mark: Node<'_, '_>,
        kind: Kind,
        remaining: &mut usize,
    ) -> Result<ReferenceKind> {
        let slot = &mut self.0[kind as usize];
        if slot.is_none() {
            *slot = Source::open(book, kind)?;
        }
        let w = book.class.word();
        let source = slot.as_ref().ok_or(Error::Unsupported)?.get(id(mark, w)?)?;
        let citation = custom(mark, w)?;
        charge(remaining, citation.as_ref().map_or(0, String::len))?;
        let (body, format) = contents(source, w, kind, citation.as_deref(), remaining)?;
        let note = Note {
            citation,
            body,
            format,
        };
        Ok(match kind {
            Kind::Foot => ReferenceKind::Footnote(note),
            Kind::End => ReferenceKind::Endnote(note),
        })
    }
}

fn paragraphs(note: &Note, w: &str, kind: Kind) -> Result<String> {
    let mark = if let Some(value) = &note.citation {
        crate::word::content("w:", value)?
    } else {
        format!("<w:{}/>", kind.mark())
    };
    let mut result = String::new();
    for (index, item) in super::note_format::paragraphs(note, w)?
        .into_iter()
        .enumerate()
    {
        result.push_str(&format!(r#"<w:p xmlns:w="{w}">{}"#, item.properties));
        if index == 0 {
            result.push_str(&format!("<w:r>{mark}</w:r>"));
        }
        result.push_str(&item.runs);
        result.push_str("</w:p>");
        if result.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    Ok(result)
}

fn plain(note: Node<'_, '_>, w: &str, kind: Kind) -> bool {
    note.children().all(|p| {
        whitespace(p)
            || p.has_tag_name((w, "p"))
                && p.attributes().len() == 0
                && p.children().all(|run| {
                    whitespace(run)
                        || run.has_tag_name((w, "r"))
                            && run.attributes().len() == 0
                            && run.children().all(|n| {
                                crate::word::simple_content(n, w)
                                    || n.has_tag_name((w, kind.mark()))
                                        && !n.has_children()
                                        && n.attributes().len() == 0
                            })
                })
    })
}

#[derive(Default)]
struct Plan<'a> {
    source: Option<Source<'a>>,
    uses: BTreeMap<i64, usize>,
    next: i64,
    edits: Edits,
    appended: String,
    changed: bool,
}

impl<'a> Plan<'a> {
    fn allocate(&mut self) -> Result<i64> {
        loop {
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
            if !self.uses.contains_key(&self.next)
                && !self
                    .source
                    .as_ref()
                    .is_some_and(|s| s.ids.contains_key(&self.next))
            {
                return Ok(self.next);
            }
        }
    }

    fn bind(
        &mut self,
        w: &str,
        kind: Kind,
        previous: Option<(i64, &Note)>,
        note: &Note,
        budget: &mut usize,
    ) -> Result<i64> {
        if let Some((key, old)) = previous {
            if old == note {
                return Ok(key);
            }
            if self.uses.get(&key) == Some(&1) {
                let source = self
                    .source
                    .as_ref()
                    .ok_or(Error::Unrepresentable)?
                    .get(key)?;
                if !plain(source, w, kind) {
                    return Err(Error::Unrepresentable);
                }
                let body = paragraphs(note, w, kind)?;
                charge(budget, body.len())?;
                self.edits.set_inner(source, body)?;
                self.changed = true;
                return Ok(key);
            }
        }
        let key = self.allocate()?;
        let body = paragraphs(note, w, kind)?;
        let tag = kind.element();
        let fragment = format!(r#"<w:{tag} xmlns:w="{w}" w:id="{key}">{body}</w:{tag}>"#);
        charge(budget, fragment.len())?;
        self.appended.push_str(&fragment);
        self.changed = true;
        Ok(key)
    }

    fn remove(&mut self, w: &str, kind: Kind, key: i64) -> Result<()> {
        let count = self.uses.get_mut(&key).ok_or(Error::Unrepresentable)?;
        *count = count.checked_sub(1).ok_or(Error::Unrepresentable)?;
        if *count == 0 {
            let node = self
                .source
                .as_ref()
                .ok_or(Error::Unrepresentable)?
                .get(key)?;
            if !plain(node, w, kind)
                || node
                    .attributes()
                    .any(|a| a.namespace() != Some(w) || !matches!(a.name(), "id" | "type"))
            {
                return Err(Error::Unrepresentable);
            }
            self.edits.replace(node.range(), String::new());
            self.changed = true;
        }
        Ok(())
    }

    fn save(self, book: &Opc<'_>, out: &mut Parts, kind: Kind) -> Result<()> {
        if !self.changed {
            return Ok(());
        }
        if let Some(source) = self.source {
            let mut edits = self.edits;
            if !self.appended.is_empty() {
                edits.append(source.document.root_element(), self.appended)?;
            }
            out.set(&source.path, edits.apply(source.document.input_text())?)?;
        } else {
            let root = kind.part();
            let w = book.class.word();
            let body = self.appended;
            crate::opc::attach_word_xml(
                book,
                out,
                root,
                format!(r#"<w:{root} xmlns:w="{w}">{body}</w:{root}>"#),
            )?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Writer<'a>([Option<Plan<'a>>; 2]);

impl<'a> Writer<'a> {
    pub(super) fn bind(
        &mut self,
        book: &Opc<'a>,
        p: Node<'_, '_>,
        old: &[TextReference],
        new: &[TextReference],
        budget: &mut usize,
    ) -> Result<BTreeMap<usize, i64>> {
        let w = book.class.word();
        let mut keys = BTreeMap::new();
        for kind in [Kind::Foot, Kind::End] {
            let prior = old
                .iter()
                .filter_map(|r| Kind::from_ref(&r.kind))
                .filter(|(k, _)| *k == kind);
            let mut markers = p
                .descendants()
                .filter(|n| note_kind(*n, w) == Some(kind) && xml::selected(*n));
            let mut available = Vec::new();
            for (_, note) in prior {
                let key = id(markers.next().ok_or(Error::Unrepresentable)?, w)?;
                available.push((key, note));
            }
            if markers.next().is_some() {
                return Err(Error::Unrepresentable);
            }
            let mut entries = new
                .iter()
                .enumerate()
                .filter_map(|(index, r)| {
                    let (k, note) = Kind::from_ref(&r.kind)?;
                    (k == kind).then_some((index, note))
                })
                .peekable();
            if available.is_empty() && entries.peek().is_none() {
                continue;
            }
            let plan = &mut self.0[kind as usize];
            if plan.is_none() {
                let mut uses = BTreeMap::new();
                for mark in p
                    .document()
                    .descendants()
                    .filter(|n| note_kind(*n, w) == Some(kind))
                {
                    if let Ok(key) = id(mark, w) {
                        *uses.entry(key).or_insert(0) += 1;
                    }
                }
                *plan = Some(Plan {
                    source: Source::open(book, kind)?,
                    uses,
                    ..Plan::default()
                });
            }
            let plan = plan.as_mut().ok_or(Error::Unrepresentable)?;
            // Notes that are only added or only removed leave the others with their own entries.
            let mut rest = entries.clone();
            let grown = available
                .iter()
                .all(|(_, old)| rest.any(|(_, note)| note == *old));
            let mut rest = available.iter();
            let shrunk = entries
                .clone()
                .all(|(_, note)| rest.any(|(_, old)| *old == note));
            let mut prior = available.into_iter().peekable();
            for (index, note) in entries {
                while shrunk && let Some((key, _)) = prior.next_if(|(_, old)| *old != note) {
                    plan.remove(w, kind, key)?;
                }
                let previous = prior.next_if(|(_, old)| !grown || *old == note);
                let key = plan.bind(w, kind, previous, note, budget)?;
                keys.insert(index, key);
            }
            for (key, _) in prior {
                plan.remove(w, kind, key)?;
            }
        }
        Ok(keys)
    }

    pub(super) fn save(self, book: &Opc<'_>, out: &mut Parts) -> Result<()> {
        for (kind, plan) in [Kind::Foot, Kind::End].into_iter().zip(self.0) {
            if let Some(plan) = plan {
                plan.save(book, out, kind)?;
            }
        }
        Ok(())
    }
}

/// Notes whose reference went with its paragraph go too, as in Word.
pub(in crate::word) fn drop_notes(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<()> {
    let source = book.xml(book.main)?;
    if before.walk_text().eq(after.walk_text()) || !source.contains("noteReference") {
        return Ok(());
    }
    let w = book.class.word();
    let source = xml::parse(source)?;
    let text = out.text(book.main)?.to_owned();
    let current = xml::parse(&text)?;
    for kind in [Kind::Foot, Kind::End] {
        let used = |document: &Document<'_>| -> BTreeSet<i64> {
            document
                .descendants()
                .filter(|n| note_kind(*n, w) == Some(kind))
                .filter_map(|n| id(n, w).ok())
                .collect()
        };
        let gone = &used(&source) - &used(&current);
        if gone.is_empty() {
            continue;
        }
        let Some(path) = book.single_related(book.main, kind.part())? else {
            continue;
        };
        let notes = out.text(&path)?.to_owned();
        let document = xml::parse(&notes)?;
        let mut edits = Edits::default();
        for note in xml::children(document.root_element())
            .filter(|n| n.has_tag_name((w, kind.element())))
            .filter(|n| id(*n, w).is_ok_and(|key| gone.contains(&key)))
        {
            edits.replace(note.range(), String::new());
        }
        out.set(&path, edits.apply(&notes)?)?;
    }
    Ok(())
}
