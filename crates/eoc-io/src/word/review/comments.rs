use super::*;
use roxmltree::{Document, NodeId};

mod edit;
pub(super) use edit::Writer;

// [MS-DOCX] §§2.1.2, 2.5.3.1 and 2.6.2.3.
const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
const W15: &str = crate::opc::relationship::COMMENT_EX_NS;
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

struct Part<'a> {
    path: String,
    doc: Document<'a>,
}

impl<'a> Part<'a> {
    fn open(book: &Opc<'a>, path: String, ns: &str, tag: &str) -> Result<Self> {
        let doc = xml::parse(book.xml(&path)?)?;
        if !doc.root_element().has_tag_name((ns, tag)) {
            return Err(Error::InvalidPackage);
        }
        Ok(Self { path, doc })
    }

    fn node(&self, key: NodeId) -> Result<Node<'_, 'a>> {
        self.doc.get_node(key).ok_or(Error::Unsupported)
    }
}

fn hex(value: &str) -> Result<u32> {
    if value.len() != 8 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Unsupported);
    }
    u32::from_str_radix(value, 16)
        .ok()
        .filter(|n| (1..=0x7fff_ffff).contains(n))
        .ok_or(Error::Unsupported)
}

fn extended<'a>(book: &Opc<'a>) -> Result<Option<Part<'a>>> {
    let Some(path) = book.single_related(book.main, "commentsExtended")? else {
        return Ok(None);
    };
    Part::open(book, path, W15, "commentsEx").map(Some)
}

struct Annotation {
    node: NodeId,
    para: Option<u32>,
    extra: Option<NodeId>,
    done: bool,
    parent: Option<usize>,
}

#[derive(Default)]
struct Catalog<'a> {
    main: Option<Part<'a>>,
    extensions: Option<Part<'a>>,
    notes: BTreeMap<i64, Annotation>,
    replies: BTreeMap<i64, Vec<i64>>,
    paras: BTreeSet<u32>,
}

impl<'a> Catalog<'a> {
    fn open(book: &Opc<'a>) -> Result<Self> {
        let w = book.class.word();
        let mut result = Self::default();
        let extended = extended(book)?;
        let Some(path) = book.single_related(book.main, "comments")? else {
            if extended.is_some() {
                return Err(Error::Unsupported);
            }
            return Ok(result);
        };
        // The threads of remarks that are gone say nothing about the empty ones in their place.
        let extended = extended.filter(|_| !book.parts.absent(&path));
        let main = Part::open(book, path, w, "comments")?;
        let mut extensions = BTreeMap::new();
        if let Some(part) = &extended {
            for ex in part
                .doc
                .root_element()
                .children()
                .filter(|n| n.has_tag_name((W15, "commentEx")))
            {
                let key = hex(ex.attribute((W15, "paraId")).ok_or(Error::Unsupported)?)?;
                let parent = ex.attribute((W15, "paraIdParent")).map(hex).transpose()?;
                let done = crate::word::sections::on(ex.attribute((W15, "done")), false)
                    .map_err(|_| Error::Unsupported)?;
                if extensions.insert(key, (ex.id(), parent, done)).is_some() {
                    return Err(Error::Unsupported);
                }
            }
        }
        let mut owners = BTreeMap::<u32, (i64, Option<usize>)>::new();
        for n in main
            .doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((w, "comment")))
        {
            let id = number(n, w)?;
            let mut para = None;
            for p in n.children().filter(|p| p.has_tag_name((w, "p"))) {
                para = p.attribute((W14, "paraId")).map(hex).transpose()?;
                if let Some(id) = para
                    && !result.paras.insert(id)
                {
                    return Err(Error::Unsupported);
                }
            }
            let extra = para.and_then(|value| extensions.remove(&value));
            let (extra, parent_id, done) = extra
                .map_or((None, None, false), |(node, parent, done)| {
                    (Some(node), parent, done)
                });
            let (root, index, parent) = if let Some(parent_id) = parent_id {
                let &(root, parent) = owners.get(&parent_id).ok_or(Error::Unsupported)?;
                let thread = result.replies.get_mut(&root).ok_or(Error::Unsupported)?;
                let index = thread.len();
                thread.push(id);
                (root, Some(index), parent)
            } else {
                result.replies.insert(id, Vec::new());
                (id, None, None)
            };
            if let Some(para) = para {
                owners.insert(para, (root, index));
            }
            let info = Annotation {
                node: n.id(),
                para,
                extra,
                done,
                parent,
            };
            if result.notes.insert(id, info).is_some() {
                return Err(Error::Unsupported);
            }
        }
        if !extensions.is_empty() {
            return Err(Error::Unsupported);
        }
        result.main = Some(main);
        result.extensions = extended;
        Ok(result)
    }

    /// The comment that an answer belongs to, or the comment itself.
    fn question(&self, key: i64) -> i64 {
        let known = |(_, answers): &(&i64, &Vec<i64>)| answers.contains(&key);
        self.replies
            .iter()
            .find(known)
            .map_or(key, |(root, _)| *root)
    }

    /// Puts the marks of answers to those of their comments.
    fn group(&self, found: Vec<Anchor>) -> Result<Vec<Anchor>> {
        let mut all: Vec<Anchor> = Vec::new();
        for anchor in found {
            let root = self.question(anchor.key);
            if root == anchor.key {
                all.push(anchor);
                continue;
            }
            let comment = all.iter_mut().find(|known| known.key == root);
            let comment = comment.ok_or(Error::Unsupported)?;
            comment.answers.push(anchor.key);
        }
        Ok(all)
    }

    fn value(&self, key: i64, w: &str, budget: &mut usize) -> Result<CommentReply> {
        let note = self.notes.get(&key).ok_or(Error::Unsupported)?;
        let node = self
            .main
            .as_ref()
            .ok_or(Error::Unsupported)?
            .node(note.node)?;
        let (author, date) = match node.attribute((w, "author")) {
            Some("") => ("", created(node, w)?),
            _ => metadata(node, w)?,
        };
        let created_unix_ms = date.ok_or(Error::Unsupported)?;
        charge(budget, author.len())?;
        let mut text = String::new();
        for (i, p) in node.children().filter(Node::is_element).enumerate() {
            if !p.has_tag_name((w, "p"))
                || p.descendants().any(|n| {
                    crate::word::wrapper(n)
                        || changes::tracked(n, w)
                        || n.tag_name().namespace() == Some(w)
                            && matches!(
                                n.tag_name().name(),
                                "drawing"
                                    | "object"
                                    | "pict"
                                    | "tbl"
                                    | "fldChar"
                                    | "fldSimple"
                                    | "sdt"
                            )
                })
            {
                return Err(Error::Unsupported);
            }
            if i != 0 {
                append(&mut text, "\n", budget)?;
            }
            append(&mut text, &collect(p, w)?.text, budget)?;
        }
        if !text.is_empty() && text.trim().is_empty() {
            return Err(Error::Unsupported);
        }
        Ok(CommentReply {
            author: author.into(),
            created_unix_ms,
            text,
            parent: note.parent,
        })
    }

    fn record(
        &self,
        anchor: Anchor,
        w: &str,
        paragraph: ObjectId,
        model: &mut Model,
        budget: &mut usize,
    ) -> Result<()> {
        let replies = self.replies.get(&anchor.key).ok_or(Error::Unsupported)?;
        let resolved = self.notes.get(&anchor.key).ok_or(Error::Unsupported)?.done;
        charge(
            budget,
            size_of::<Comment>()
                + size_of::<CommentThread>()
                + replies.len() * size_of::<CommentReply>(),
        )?;
        let CommentReply {
            author,
            created_unix_ms,
            text,
            ..
        } = self.value(anchor.key, w, budget)?;
        let comment = Comment {
            target: CommentTarget::Text {
                paragraph,
                bytes: anchor.bytes,
            },
            author,
            created_unix_ms,
            text,
        };
        let replies = replies
            .iter()
            .map(|id| self.value(*id, w, budget))
            .collect::<Result<_>>()?;
        let thread = CommentThread { resolved, replies };
        match anchor.spot {
            Some(spot) => model.record_comment_at(comment, thread, spot)?,
            None => model.record_comment(comment, thread)?,
        };
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Anchor {
    pub(super) key: i64,
    pub(super) bytes: Range<usize>,
    pub(super) spot: Option<CommentSpot>,
    /// Word marks the text for every answer again, behind the marks of its comment.
    pub(super) answers: Vec<i64>,
}

impl Anchor {
    pub(super) fn keys(&self) -> Vec<i64> {
        std::iter::once(self.key)
            .chain(self.answers.iter().copied())
            .collect()
    }
}

pub(super) fn mark(n: Node<'_, '_>, w: &str) -> bool {
    n.tag_name().namespace() == Some(w)
        && matches!(
            n.tag_name().name(),
            "commentRangeStart" | "commentRangeEnd" | "commentReference"
        )
}

/// A comment whose letters went with a decision has an empty range until it is taken away.
pub(super) fn anchors(
    p: Node<'_, '_>,
    w: &str,
    segments: &[Segment<'_, '_>],
) -> Result<Vec<Anchor>> {
    let fits = |n: Node<'_, '_>| super::place::reached(n, p, w);
    let removed = |n: Node<'_, '_>| {
        let outer = n.ancestors().skip(1).take_while(|n| *n != p);
        outer
            .into_iter()
            .any(|n| n.has_tag_name((w, "del")) || n.has_tag_name((w, "moveFrom")))
    };
    let mut active = BTreeMap::new();
    let mut closed = BTreeMap::new();
    let mut found: Vec<Anchor> = Vec::new();
    // The removed text behind the last letter that stays, and all of it at each place.
    let (mut gone, mut last) = (0, 0);
    let mut all = BTreeMap::<usize, usize>::new();
    for n in p.descendants().filter(|n| xml::selected(*n)) {
        let at = edge(segments, n.range().start);
        if at != last {
            (gone, last) = (0, at);
        }
        if n.has_tag_name((w, "r")) && removed(n) {
            let len = changes::run_text(n)?.len();
            gone += len;
            *all.entry(at).or_default() += len;
        }
        if !mark(n, w) {
            continue;
        }
        let key = number(n, w)?;
        match n.tag_name().name() {
            "commentRangeStart" if fits(n) => {
                if active.insert(key, found.len()).is_some() {
                    return Err(Error::Unsupported);
                }
                let spot = CommentSpot {
                    hidden: [gone, 0],
                    held: false,
                };
                found.push(Anchor {
                    key,
                    bytes: at..at,
                    spot: Some(spot),
                    answers: Vec::new(),
                });
            }
            "commentRangeEnd" if fits(n) => {
                let index = active.remove(&key).ok_or(Error::Unsupported)?;
                let item = found.get_mut(index).ok_or(Error::Unsupported)?;
                let spot = item.spot.as_mut().ok_or(Error::Unsupported)?;
                if closed.insert(key, index).is_some() {
                    return Err(Error::Unsupported);
                }
                item.bytes.end = at;
                spot.hidden[1] = gone;
            }
            "commentReference" => {
                let index = closed.remove(&key).ok_or(Error::Unsupported)?;
                let run = n.parent_element().filter(|n| n.has_tag_name((w, "r")));
                let run = run.filter(|run| fits(*run)).ok_or(Error::Unsupported)?;
                let item = found.get_mut(index).ok_or(Error::Unsupported)?;
                let spot = item.spot.as_mut().ok_or(Error::Unsupported)?;
                spot.held = removed(run);
                // A removal that holds the reference alone has no letter that could bring it back.
                if spot.held && spot.hidden[1] == 0 {
                    return Err(Error::Unsupported);
                }
            }
            _ => return Err(Error::Unsupported),
        }
    }
    if !active.is_empty() || !closed.is_empty() {
        return Err(Error::Unsupported);
    }
    for anchor in &mut found {
        let before = all.get(&anchor.bytes.start).copied().unwrap_or(0);
        let plain = CommentSpot {
            hidden: [before, 0],
            held: false,
        };
        anchor.spot.take_if(|spot| *spot == plain);
    }
    Ok(found)
}

/// The marks of the comments in a paragraph, with those of their answers.
pub(super) fn questions(book: &Opc<'_>, found: Vec<Anchor>) -> Result<Vec<Anchor>> {
    Catalog::open(book)?.group(found)
}

#[derive(Default)]
pub(super) struct Reader<'a> {
    catalog: Option<Result<Catalog<'a>>>,
    claimed: BTreeSet<i64>,
}

impl<'a> Reader<'a> {
    pub(super) fn read(
        &mut self,
        book: &Opc<'a>,
        p: Node<'_, '_>,
        segments: &[Segment<'_, '_>],
        id: ObjectId,
        model: &mut Model,
        remaining: &mut usize,
    ) -> Result<()> {
        let w = book.class.word();
        if !p.descendants().any(|n| mark(n, w) && xml::selected(n)) {
            return Ok(());
        }
        let found = anchors(p, w, segments)?;
        let catalog = self
            .catalog
            .get_or_insert_with(|| Catalog::open(book))
            .as_ref()
            .map_err(|e| *e)?;
        for anchor in catalog.group(found)? {
            if !anchor
                .keys()
                .into_iter()
                .all(|key| self.claimed.insert(key))
            {
                return Err(Error::Unsupported);
            }
            let removed = |spot: CommentSpot| spot.hidden[0] < spot.hidden[1];
            if anchor.bytes.is_empty() && !anchor.spot.is_some_and(removed) {
                return Err(Error::Unsupported);
            }
            catalog.record(anchor, w, id, model, remaining)?;
        }
        Ok(())
    }
}
