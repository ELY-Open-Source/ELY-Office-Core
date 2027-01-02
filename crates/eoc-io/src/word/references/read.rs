use super::*;
use crate::word::boxes;
use eoc_model::{DiagnosticKind, KeptMarkup, Location, ModelError};

#[derive(Default)]
pub(in crate::word) struct Reader<'a> {
    pub(super) notes: notes::Sources<'a>,
    layout: Option<Layout>,
}

/// Where the fields of the whole body are.
struct Layout {
    codes: Vec<Range<usize>>,
    depths: Vec<(usize, usize)>,
    lists: Lists,
}

impl Layout {
    fn new(p: Node<'_, '_>, w: &'static str) -> Result<Self> {
        let body = p
            .ancestors()
            .find(|n| {
                ["body", "hdr", "ftr"]
                    .iter()
                    .any(|root| n.has_tag_name((w, *root)))
            })
            .unwrap_or(p);
        Ok(Self {
            codes: crate::word::runs::codes(body, w),
            depths: crate::word::runs::depths(body, w),
            lists: Lists::new(body, w)?,
        })
    }

    /// Fields that are open where the paragraph starts. None inside an instruction.
    fn open(&self, p: Node<'_, '_>) -> Option<usize> {
        let at = p.range().start;
        if self.codes.iter().any(|code| code.contains(&at)) {
            return None;
        }
        let next = self.depths.partition_point(|&(place, _)| place < at);
        Some(next.checked_sub(1).map_or(0, |i| self.depths[i].1))
    }
}

/// The references of a paragraph, each with the markup that it comes from.
#[derive(Default)]
pub(super) struct Found {
    pub(super) sources: Vec<Range<usize>>,
    pub(super) references: Vec<TextReference>,
}

impl Found {
    fn new(mut items: Vec<(Range<usize>, TextReference)>) -> Self {
        items.sort_by_key(|(source, _)| source.start);
        let (sources, references) = items.into_iter().unzip();
        Self {
            sources,
            references,
        }
    }
}

fn hyperlink(book: &Opc<'_>, node: Node<'_, '_>, remaining: &mut usize) -> Result<ReferenceKind> {
    let w = book.class.word();
    let target = if let Some(id) = node.attribute((book.class.rel(), "id")) {
        let link = book
            .links
            .get(book.main)
            .and_then(|rels| rels.get(id))
            .filter(|r| r.matches(book.class, "hyperlink"))
            .ok_or(Error::Unsupported)?;
        if !valid(&link.target) || link.external == link.target.starts_with('#') {
            return Err(Error::Unsupported);
        }
        charge(remaining, link.target.len())?;
        link.target.clone()
    } else {
        let key = node
            .attribute((w, "anchor"))
            .filter(|s| valid(s))
            .ok_or(Error::Unsupported)?;
        charge(remaining, key.len() + 1)?;
        format!("#{key}")
    };
    Ok(ReferenceKind::Hyperlink(target))
}

fn index_entry(code: &str) -> Option<String> {
    let (command, rest) = code.trim().split_once(char::is_whitespace)?;
    if !command.eq_ignore_ascii_case("XE") {
        return None;
    }
    let argument = rest.trim();
    let value = if let Some(quoted) = argument.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut text = String::new();
        let mut chars = quoted.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next()? {
                    escaped @ ('\\' | '"') => text.push(escaped),
                    _ => return None,
                },
                '"' => return None,
                _ => text.push(c),
            }
        }
        text
    } else if !argument.contains(char::is_whitespace) && !argument.contains(['\\', '"']) {
        argument.into()
    } else {
        return None;
    };
    valid(&value).then_some(value)
}

fn field(
    node: Node<'_, '_>,
    w: &str,
    instruction: String,
    range: &Range<usize>,
    remaining: &mut usize,
) -> Result<ReferenceKind> {
    let body = BodyField {
        instruction,
        locked: on(node, w, "fldLock")?,
        dirty: on(node, w, "dirty")?,
    };
    if body.code().is_none()
        && range.is_empty()
        && !body.locked
        && !body.dirty
        && let Some(value) = index_entry(&body.instruction)
    {
        charge(remaining, value.len())?;
        return Ok(ReferenceKind::IndexEntry(value));
    }
    if !valid(&body.instruction) {
        return Err(Error::Unsupported);
    }
    charge(remaining, body.instruction.len())?;
    Ok(ReferenceKind::Field(body))
}

/// Fields that start and end in this paragraph, as markup that is only kept.
fn whole<'a, 'i>(p: Node<'a, 'i>, w: &str) -> Option<Vec<Range<usize>>> {
    let changed = |n: Node<'_, '_>| {
        let name = n.tag_name().name();
        matches!(name, "ins" | "del" | "moveFrom" | "moveTo") || note_kind(n, w).is_some()
    };
    let mut found = Vec::<Range<usize>>::new();
    let mut depth = 0usize;
    let mut start = 0;
    for n in p
        .descendants()
        .filter(|n| n.tag_name().namespace() == Some(w) && xml::selected(*n))
        .filter(|n| !boxes::inside(*n, p))
    {
        if changed(n) {
            return None;
        }
        let at = n.range();
        if n.has_tag_name((w, "fldSimple")) {
            if depth == 0 && found.last().is_none_or(|last| last.end <= at.start) {
                found.push(at);
            }
        } else if n.has_tag_name((w, "fldChar")) {
            match n.attribute((w, "fldCharType"))? {
                "begin" => {
                    if depth == 0 {
                        start = at.start;
                    }
                    depth += 1;
                }
                "end" => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 && found.last().is_none_or(|last| last.end <= start) {
                        found.push(start..at.end);
                    }
                }
                _ => {}
            }
        }
    }
    (depth == 0).then_some(found)
}

fn edge(segments: &[Segment<'_, '_>], at: usize) -> usize {
    let i = segments.partition_point(|s| s.node.range().start < at);
    if i == 0 { 0 } else { segments[i - 1].bytes.end }
}

fn kept(
    segments: &[Segment<'_, '_>],
    source: Range<usize>,
    kind: KeptMarkup,
) -> (Range<usize>, TextReference) {
    let bytes = edge(segments, source.start)..edge(segments, source.end);
    let kind = ReferenceKind::Kept(kind);
    (source, TextReference { bytes, kind })
}

fn relevant(n: Node<'_, '_>, w: &str) -> bool {
    n.tag_name().namespace() == Some(w)
        && matches!(
            n.tag_name().name(),
            "bookmarkStart"
                | "bookmarkEnd"
                | "hyperlink"
                | "footnoteReference"
                | "endnoteReference"
                | "fldSimple"
                | "fldChar"
                | "instrText"
                | "delInstrText"
        )
        && xml::selected(n)
}

struct Complex<'a, 'i> {
    start: Node<'a, 'i>,
    simple: Option<Node<'a, 'i>>,
    begin: usize,
    /// Where the markup of the separator ends, once it was found.
    result: Option<usize>,
    instruction: String,
}

impl<'input> Reader<'input> {
    pub(in crate::word) fn read(
        &mut self,
        book: &Opc<'input>,
        p: Node<'_, '_>,
        segments: &[Segment<'_, '_>],
        id: ObjectId,
        model: &mut Model,
        remaining: &mut usize,
    ) -> Result<()> {
        let w = book.class.word();
        let role = self.layout(p, w)?.lists.role(p);
        let fields = p
            .descendants()
            .any(|n| relevant(n, w) && !boxes::inside(n, p));
        if role.is_none() && !fields && crate::word::controls::opaque(p, w)?.is_empty() {
            return Ok(());
        }
        let mut budget = *remaining;
        let continues = matches!(role, Some(Role::Middle | Role::Last));
        match self.scan(book, p, segments, role, &mut budget) {
            Ok(found) if found.references.is_empty() && !continues => Ok(()),
            Ok(found) => {
                let opaque: Vec<_> = (found.references.iter().zip(&found.sources))
                    .filter(|(reference, _)| reference.is_opaque())
                    .map(|(_, source)| source.clone())
                    .collect();
                let mut props = model.paragraph_properties(id)?.clone();
                props.references = found.references;
                props.continues_contents = continues;
                match model.set_paragraph_properties(id, props) {
                    Ok(()) => {
                        *remaining = budget;
                        for bytes in opaque {
                            model.report_kept_markup(Location::Source {
                                part: book.main.into(),
                                bytes,
                                object: Some(id),
                            })?;
                        }
                    }
                    Err(ModelError::InvalidLocation) => {
                        model.report(DiagnosticKind::UnsupportedObject, Location::Object(id))?;
                    }
                    Err(error) => return Err(error.into()),
                }
                Ok(())
            }
            Err(Error::Unsupported) => {
                if p.descendants().filter(|n| !boxes::inside(*n, p)).any(|n| {
                    (note_kind(n, w).is_some()
                        || n.has_tag_name((w, "fldSimple"))
                            && !n
                                .descendants()
                                .any(|r| r.has_tag_name((w, "r")) && xml::selected(r)))
                        && xml::selected(n)
                }) {
                    model.report(DiagnosticKind::UnsupportedObject, Location::Object(id))?;
                }
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn layout(&mut self, p: Node<'_, '_>, w: &'static str) -> Result<&Layout> {
        if self.layout.is_none() {
            self.layout = Some(Layout::new(p, w)?);
        }
        self.layout.as_ref().ok_or(Error::InvalidPackage)
    }

    /// The references that are understood, and everything else only as markup to keep.
    pub(super) fn scan(
        &mut self,
        book: &Opc<'input>,
        p: Node<'_, '_>,
        segments: &[Segment<'_, '_>],
        role: Option<Role>,
        remaining: &mut usize,
    ) -> Result<Found> {
        let w = book.class.word();
        let open = match role {
            Some(Role::First | Role::Middle | Role::Last) => Some(0),
            Some(Role::Close) | None => self.layout(p, w)?.open(p),
        };
        let controls = crate::word::controls::opaque(p, w)?;
        let mut budget = *remaining;
        let read = match open {
            Some(open) => self.read_all(book, p, segments, (role, open), &mut budget),
            None => Err(Error::Unsupported),
        };
        let mut items = match read {
            Ok(items) => {
                *remaining = budget;
                items
            }
            Err(Error::Unsupported) if role.is_none() && open == Some(0) => {
                let fields = whole(p, w).ok_or(Error::Unsupported)?;
                if fields.is_empty() && controls.is_empty() {
                    return Err(Error::Unsupported);
                }
                let beside = |field: &Range<usize>| {
                    let inside = |c: &Node<'_, '_>| c.range().contains(&field.start);
                    !controls.iter().any(inside)
                };
                let fields = fields.into_iter().filter(beside);
                let kind = KeptMarkup::Field;
                fields.map(|source| kept(segments, source, kind)).collect()
            }
            Err(error) => return Err(error),
        };
        let kind = KeptMarkup::Control;
        items.extend(controls.iter().map(|n| kept(segments, n.range(), kind)));
        charge(remaining, controls.len() * size_of::<TextReference>())?;
        Ok(Found::new(items))
    }

    fn read_all(
        &mut self,
        book: &Opc<'input>,
        p: Node<'_, '_>,
        segments: &[Segment<'_, '_>],
        (role, mut open): (Option<Role>, usize),
        remaining: &mut usize,
    ) -> Result<Vec<(Range<usize>, TextReference)>> {
        let w = book.class.word();
        let mut items = Vec::new();
        let mut marks = BTreeMap::new();
        let mut active = Vec::<Complex<'_, '_>>::new();
        let mut closes = true;
        for n in (p.descendants()).filter(|n| relevant(*n, w) && !boxes::inside(*n, p)) {
            let mut simple = None;
            let mut depth = active.len();
            for parent in n.ancestors().skip(1).take_while(|a| *a != p) {
                if parent.has_tag_name((w, "fldSimple")) {
                    simple.get_or_insert(parent);
                    depth += 1;
                } else if !parent.has_tag_name((w, "r")) && !parent.has_tag_name((w, "hyperlink")) {
                    return Err(Error::Unsupported);
                }
            }
            let opening = fields::opening(n, w);
            if opening && depth >= 64 {
                return Err(Error::Limit);
            }
            if opening && active.last().is_some_and(|f| f.result.is_none()) {
                return Err(Error::Unsupported);
            }
            let at = edge(segments, n.range().start);
            let end = edge(segments, n.range().end);
            let (source, bytes, kind) = match n.tag_name().name() {
                "bookmarkStart" => {
                    let id = notes::id(n, w)?;
                    if marks.insert(id, (n, at)).is_some() {
                        return Err(Error::Unsupported);
                    }
                    continue;
                }
                "bookmarkEnd" => {
                    let (start, begin) =
                        marks.remove(&notes::id(n, w)?).ok_or(Error::Unsupported)?;
                    let key = start
                        .attribute((w, "name"))
                        .filter(|k| valid(k))
                        .ok_or(Error::Unsupported)?;
                    charge(remaining, key.len())?;
                    let source = start.range().start..n.range().end;
                    (source, begin..at, ReferenceKind::Bookmark(key.into()))
                }
                "hyperlink" if at < end => (n.range(), at..end, hyperlink(book, n, remaining)?),
                "footnoteReference" | "endnoteReference" => {
                    let kind = note_kind(n, w).ok_or(Error::Unsupported)?;
                    let note = self.notes.read(book, n, kind, remaining)?;
                    (n.range(), at..at, note)
                }
                "fldSimple" => {
                    let code = n.attribute((w, "instr")).ok_or(Error::Unsupported)?;
                    let range = at..end;
                    let kind = field(n, w, code.into(), &range, remaining)?;
                    (n.range(), range, kind)
                }
                "fldChar" if n.children().all(whitespace) => {
                    match n.attribute((w, "fldCharType")) {
                        Some("begin") => {
                            active.push(Complex {
                                start: n,
                                simple,
                                begin: at,
                                result: None,
                                instruction: String::new(),
                            });
                            continue;
                        }
                        Some("separate") => {
                            let code = active.last_mut().ok_or(Error::Unsupported)?;
                            if code.simple != simple || code.result.is_some() || code.begin != at {
                                return Err(Error::Unsupported);
                            }
                            code.result = Some(n.range().end);
                            continue;
                        }
                        Some("end") if active.is_empty() && closes && role == Some(Role::Last) => {
                            closes = false;
                            continue;
                        }
                        // The end of a contents list may stand in a paragraph of its own.
                        Some("end")
                            if active.is_empty()
                                && matches!(role, None | Some(Role::Close))
                                && open > 0 =>
                        {
                            open -= 1;
                            let kind = ReferenceKind::Kept(KeptMarkup::FieldEnd);
                            (n.range(), at..at, kind)
                        }
                        Some("end") => {
                            let code = active.pop().ok_or(Error::Unsupported)?;
                            if code.simple != simple
                                || code.result.is_none() && (code.begin != at || depth > 1)
                            {
                                return Err(Error::Unsupported);
                            }
                            let range = code.begin..at;
                            let kind = field(code.start, w, code.instruction, &range, remaining)?;
                            (code.start.range().start..n.range().end, range, kind)
                        }
                        _ => return Err(Error::Unsupported),
                    }
                }
                "instrText" => {
                    let code = active
                        .last_mut()
                        .filter(|f| f.result.is_none() && f.simple == simple)
                        .ok_or(Error::Unsupported)?;
                    for text in n.children() {
                        if !text.is_text() {
                            return Err(Error::Unsupported);
                        }
                        let text = text.text().ok_or(Error::Unsupported)?;
                        if code.instruction.len() + text.len() > *remaining {
                            return Err(Error::Limit);
                        }
                        code.instruction.push_str(text);
                    }
                    continue;
                }
                _ => return Err(Error::Unsupported),
            };
            charge(remaining, size_of::<TextReference>())?;
            items.push((source, TextReference { bytes, kind }));
        }
        if role == Some(Role::First)
            && let Some(code) = active.pop_if(|code| code.result.is_some() && code.simple.is_none())
        {
            let range = code.begin..edge(segments, p.range().end);
            let kind = field(code.start, w, code.instruction, &range, remaining)?;
            charge(remaining, size_of::<TextReference>())?;
            items.push((
                code.start.range().start..p.range().end,
                TextReference { bytes: range, kind },
            ));
        }
        for code in active.drain(..).filter(|_| role.is_none()) {
            let end = code.result.filter(|_| code.simple.is_none());
            let source = code.start.range().start..end.ok_or(Error::Unsupported)?;
            charge(remaining, size_of::<TextReference>())?;
            let kind = ReferenceKind::Kept(KeptMarkup::FieldStart);
            let bytes = code.begin..code.begin;
            items.push((source, TextReference { bytes, kind }));
        }
        if !marks.is_empty() {
            return Err(Error::Unsupported);
        }
        Ok(items)
    }
}
