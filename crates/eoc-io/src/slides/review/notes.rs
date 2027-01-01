use super::*;
use eoc_model::{PlaceholderKind, SlidePaper, SlideRect, SlideSize};

pub(super) const MIME: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml";
const MASTER: &str = "application/vnd.openxmlformats-officedocument.presentationml.notesMaster+xml";
const THEME: &str = "application/vnd.openxmlformats-officedocument.theme+xml";

fn body_shape<'a, 'i>(root: Node<'a, 'i>, p: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut result = None;
    for shape in children(root).filter(|n| n.has_tag_name((p, "sp"))) {
        let nv = required(shape, p, "nvSpPr")?;
        let props = required(nv, p, "nvPr")?;
        if let Some(ph) = child(props, p, "ph")?
            && attr(ph, "type") == Some("body")
        {
            ensure(result.replace(shape).is_none())?;
        }
    }
    Ok(result)
}

pub(super) fn read(
    book: &Opc<'_>,
    owner: &str,
    path: &str,
    layout: Option<(&super::super::design::paper::Master, &mut Model, SlideId)>,
) -> Result<String> {
    parts::typed(book, path, MIME)?;
    if let Some(link) = book.single_related(path, "slide")? {
        ensure(link == owner)?;
    }
    let p = book.class.presentation();
    let doc = parse(book.xml(path)?)?;
    let root = tree(&doc, p, "notes")?;
    if let Some((master, model, slide)) = layout {
        master.apply(book, path, root, model, slide)?;
    }
    if let Some(shape) = body_shape(root, p)?
        && let Some(body) = child(shape, p, "txBody")?
    {
        return super::super::text(body, book.class.drawing());
    }
    Ok(String::new())
}

fn text_body(class: Conformance, value: &str) -> Result<String> {
    let p = class.presentation();
    let a = class.drawing();
    let text = text_xml(value, a)?;
    Ok(format!(
        r#"<p:txBody xmlns:p="{p}" xmlns:a="{a}"><a:bodyPr/><a:lstStyle/>{text}</p:txBody>"#
    ))
}

fn placeholder(
    class: Conformance,
    id: u32,
    idx: u32,
    kind: &str,
    geometry: &str,
    body: &str,
) -> String {
    let p = class.presentation();
    format!(
        r#"<p:sp xmlns:p="{p}"><p:nvSpPr><p:cNvPr id="{id}" name=""/><p:cNvSpPr/><p:nvPr><p:ph type="{kind}" idx="{idx}"/></p:nvPr></p:nvSpPr><p:spPr>{geometry}</p:spPr>{body}</p:sp>"#
    )
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Frames {
    image: Option<SlideRect>,
    body: Option<SlideRect>,
}

impl Frames {
    fn read(paper: &SlidePaper, size: &mut Option<SlideSize>) -> Result<Self> {
        if let Some(local) = paper.size {
            ensure(size.is_none_or(|s| s == local))?;
            *size = Some(local);
        }
        ensure(paper.background.is_none() && paper.thumbnails.is_empty())?;
        let mut frames = Self::default();
        for (kind, field) in &paper.fields {
            if *field == Default::default() {
                continue;
            }
            ensure(
                field.format == Default::default()
                    && field.visibility.is_none()
                    && field.text.is_none(),
            )?;
            match kind {
                PlaceholderKind::SlideImage => frames.image = field.frame,
                PlaceholderKind::Body => frames.body = field.frame,
                _ => return Err(Error::Unrepresentable),
            }
        }
        Ok(frames)
    }

    fn local(self, master: Self) -> Self {
        Self {
            image: self.image.filter(|&rect| Some(rect) != master.image),
            body: self.body.filter(|&rect| Some(rect) != master.body),
        }
    }

    fn standard(width: u32, height: u32) -> Result<Self> {
        ensure(width >= 10 && height >= 20)?;
        let frame = |top: u32| SlideRect {
            left_emu: i64::from(width / 10),
            top_emu: i64::from((height / 20) * top),
            width_emu: u64::from((width / 10) * 8),
            height_emu: u64::from((height / 20) * 8),
        };
        Ok(Self {
            image: Some(frame(1)),
            body: Some(frame(11)),
        })
    }
}

pub(super) fn prepare(out: &mut Parts, model: &Model) -> Result<BTreeMap<SlideId, Frames>> {
    let mut size = model.slide_setup().notes_size;
    let master = Frames::read(model.notes_master(), &mut size)?;
    let mut local = BTreeMap::new();
    for &page in model.slides() {
        let frames = Frames::read(model.notes_layout(page)?, &mut size)?.local(master);
        if frames != Frames::default() {
            local.insert(page, frames);
        }
    }
    if master != Frames::default()
        || !local.is_empty()
        || model.notes_master().size.is_some()
        || size != model.slide_setup().notes_size
    {
        let book = Opc::open(out)?;
        let mut staged = out.clone();
        ensure(book.single_related(book.main, "notesMaster")?.is_none())?;
        ensure_master(&book, &mut staged, &mut None, Some((master, size)))?;
        *out = staged;
    }
    Ok(local)
}

fn scene(class: Conformance, value: &str, frames: Frames) -> Result<String> {
    let bounds = |frame: Option<SlideRect>| -> Result<String> {
        let Some(rect) = frame else {
            return Ok(String::new());
        };
        let a = class.drawing();
        let (x, y, cx, cy) = (rect.left_emu, rect.top_emu, rect.width_emu, rect.height_emu);
        ensure(super::super::valid_bounds((x, y, cx, cy)))?;
        Ok(format!(
            r#"<a:xfrm xmlns:a="{a}"><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>"#
        ))
    };
    let image = placeholder(class, 2, 1, "sldImg", &bounds(frames.image)?, "");
    let body = placeholder(
        class,
        3,
        2,
        "body",
        &bounds(frames.body)?,
        &text_body(class, value)?,
    );
    Ok(super::super::EMPTY_TREE.replace("</p:spTree>", &format!("{image}{body}</p:spTree>")))
}

fn ensure_master(
    book: &Opc<'_>,
    out: &mut Parts,
    master: &mut Option<String>,
    source: Option<(Frames, Option<SlideSize>)>,
) -> Result<()> {
    let p = book.class.presentation();
    let r = book.class.rel();
    let main = parse(out.text(book.main)?)?;
    let root = main.root_element();
    if let Some(path) = master {
        parts::typed(book, path, MASTER)?;
        let index = required(required(root, p, "notesMasterIdLst")?, p, "notesMasterId")?;
        let id = index.attribute((r, "id")).ok_or(Error::InvalidPackage)?;
        ensure(book.related(book.main, id, "notesMaster")? == *path)?;
        return Ok(());
    }
    ensure(child(root, p, "notesMasterIdLst")?.is_none())?;
    let size = required(root, p, "notesSz")?;
    let mut edits = Edits::default();
    let frames = if let Some((frames, paper)) = source {
        if let Some(paper) = paper {
            ensure(paper.width_emu.max(paper.height_emu) <= u64::from(u32::MAX))?;
            set_attribute(size, "cx", &paper.width_emu.to_string(), &mut edits)?;
            set_attribute(size, "cy", &paper.height_emu.to_string(), &mut edits)?;
        }
        frames
    } else {
        Frames::standard(number(get(size, "cx")?)?, number(get(size, "cy")?)?)?
    };
    let list = required(root, p, "sldMasterIdLst")?;
    let first = children(list)
        .find(|n| n.has_tag_name((p, "sldMasterId")))
        .ok_or(Error::Unrepresentable)?;
    let slide_master = book.related(
        book.main,
        first.attribute((r, "id")).ok_or(Error::InvalidPackage)?,
        "slideMaster",
    )?;
    let theme = book
        .single_related(&slide_master, "theme")?
        .ok_or(Error::Unrepresentable)?;
    let tree = scene(book.class, "", frames)?;
    let source = format!(
        r#"<p:notesMaster xmlns:p="{p}"><p:cSld>{tree}</p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/></p:notesMaster>"#
    );
    let insert = list.range().end;
    ensure(list.parent_element() == Some(root))?;
    let (id, name) = parts::add(book, out, book.main, "notesMaster", MASTER, source)?;
    // PowerPoint refuses a presentation in which two masters share one theme part.
    let colors = book.xml(&theme)?.to_owned();
    let (_, own) = parts::add(book, out, &name, "theme", THEME, colors)?;
    parts::copy_links(book, out, ("", ""), &theme, &own)?;
    edits.replace(insert..insert,format!(r#"<p:notesMasterIdLst xmlns:p="{p}" xmlns:r="{r}"><p:notesMasterId r:id="{id}"/></p:notesMasterIdLst>"#));
    out.set(book.main, edits.apply(out.text(book.main)?)?)?;
    *master = Some(name);
    Ok(())
}

fn add_body(book: &Opc<'_>, root: Node<'_, '_>, value: &str, edits: &mut Edits) -> Result<()> {
    let p = book.class.presentation();
    let mut ids = BTreeSet::new();
    let mut indices = BTreeSet::new();
    for n in root.descendants().filter(Node::is_element) {
        if n.has_tag_name((p, "cNvPr")) {
            ids.insert(number::<u32>(get(n, "id")?)?);
        } else if n.has_tag_name((p, "ph")) {
            indices.insert(number::<u32>(attr(n, "idx").unwrap_or("0"))?);
        }
    }
    let first = |used: BTreeSet<u32>| {
        (2..=u32::MAX)
            .find(|n| !used.contains(n))
            .ok_or(Error::Limit)
    };
    let shape = placeholder(
        book.class,
        first(ids)?,
        first(indices)?,
        "body",
        "",
        &text_body(book.class, value)?,
    );
    if let Some(end) = child(root, p, "extLst")? {
        edits.replace(end.range().start..end.range().start, shape);
        Ok(())
    } else {
        edits.append(root, shape)
    }
}

pub(super) fn write(
    book: &Opc<'_>,
    out: &mut Parts,
    path: &str,
    master: &mut Option<String>,
    before: &str,
    after: &str,
    frames: Frames,
) -> Result<()> {
    let p = book.class.presentation();
    if let Some(old) = book.single_related(path, "notesSlide")? {
        parts::owned(book, path, &old)?;
        ensure(read(book, path, &old, None)? == before)?;
        let doc = parse(book.xml(&old)?)?;
        let root = tree(&doc, p, "notes")?;
        let mut edits = Edits::default();
        if let Some(shape) = body_shape(root, p)? {
            if let Some(body) = child(shape, p, "txBody")? {
                change_text(body, book.class.drawing(), after, &mut edits)?;
            } else if let Some(end) = child(shape, p, "extLst")? {
                edits.replace(
                    end.range().start..end.range().start,
                    text_body(book.class, after)?,
                );
            } else {
                edits.append(shape, text_body(book.class, after)?)?;
            }
        } else {
            add_body(book, root, after, &mut edits)?;
        }
        return out.set(&old, edits.apply(doc.input_text())?);
    }
    ensure(before.is_empty())?;
    if master.as_ref().is_none_or(|path| book.parts.contains(path)) {
        ensure_master(book, out, master, None)?;
    }
    let target = master.as_deref().ok_or(Error::Unrepresentable)?;
    let tree = scene(book.class, after, frames)?;
    let source = format!(r#"<p:notes xmlns:p="{p}"><p:cSld>{tree}</p:cSld></p:notes>"#);
    let (_, name) = parts::add(book, out, path, "notesSlide", MIME, source)?;
    parts::links(
        book,
        out,
        &name,
        &[("notesMaster", target), ("slide", path)],
    )
}
