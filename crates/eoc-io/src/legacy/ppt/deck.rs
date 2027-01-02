//! MS-PPT §§2.4.1–2.4.3, 2.4.14, 2.5, 2.6. Never infer slide order from stream offsets.
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{CustomShow, Model, SlideId, SlideSize, SlideTransition};

use super::drawing::{self, Anchors};
use super::images::Images;
use super::records::{Directory, Record, u16_at, u32_at, unicode};
use super::show::{self, Click};
use super::text::{self, Body};
use super::{ConversionEffect, Error, Result, Work, emu, unique};
use Error::InvalidPackage as Invalid;

pub(super) type Palette = [[u8; 3]; 8];

/// Click actions by position in the object order of the whole file.
pub(super) type Clicks = Vec<(usize, Click)>;

struct Document<'a> {
    size: SlideSize,
    masters: Option<Record<'a>>,
    slides: Option<Record<'a>>,
    fonts: Vec<text::Face>,
    images: Images<'a>,
}

impl<'a> Document<'a> {
    fn parse(record: Record<'a>, pictures: &'a [u8], work: &mut Work) -> Result<Self> {
        let mut records = record.children();
        let header = records.next().ok_or(Invalid)??;
        if header.kind != 0x3e9 {
            return Err(Invalid);
        }
        header.fixed(1, 40)?;
        let dimension = |offset| {
            let n = u32_at(header.body, offset)?;
            if !(0x240..=0x7e00).contains(&n) {
                return Err(Invalid);
            }
            Ok(emu(n as i32) as u64)
        };
        let size = SlideSize {
            width_emu: dimension(0)?,
            height_emu: dimension(4)?,
        };
        work.mark(header, ConversionEffect::Rewrite)?;
        let mut masters = None;
        let mut slides = None;
        let mut shows = None;
        let mut environment = None;
        let mut drawing = None;
        let mut ended = false;
        for child in records {
            work.count()?;
            let child = child?;
            if ended {
                if matches!(child.kind, 0x3ea | 0x3e9 | 0xff0 | 0x410 | 0x40b | 0x3f2) {
                    return Err(Invalid);
                }
                work.discard(child)?;
                continue;
            }
            match (child.kind, child.instance) {
                (0x3e9, _) => return Err(Invalid),
                (0x3ea, _) => {
                    child.fixed(0, 0)?;
                    ended = true;
                }
                (0x3f2, _) => unique(&mut environment, child)?,
                (0x40b, _) => unique(&mut drawing, child)?,
                (0xff0, 1) => unique(&mut masters, child)?,
                (0xff0, 0) => unique(&mut slides, child)?,
                (0x410, _) => unique(&mut shows, child)?,
                (0x401, _) => work.mark(child, ConversionEffect::Rewrite)?,
                (0x409, _) => show::mark_links(child, work)?,
                _ => work.discard(child)?,
            }
        }
        if !ended {
            return Err(Invalid);
        }
        let fonts = text::fonts(environment, work)?;
        let images = Images::parse(drawing, pictures, work)?;
        Ok(Self {
            size,
            masters,
            slides,
            fonts,
            images,
        })
    }
}

struct Slide<'a> {
    id: u32,
    record: Record<'a>,
    outlines: Vec<Body<'a>>,
}

fn list<'a>(
    directory: &Directory<'a>,
    record: Option<Record<'a>>,
    masters: bool,
    used: &mut BTreeSet<u32>,
    work: &mut Work,
) -> Result<Vec<Slide<'a>>> {
    let mut slides: Vec<Slide<'_>> = Vec::new();
    let Some(record) = record else {
        return Ok(slides);
    };
    record.header(15, u16::from(masters))?;
    let mut ids = BTreeSet::new();
    for child in record.children() {
        work.count()?;
        let child = child?;
        if child.kind == 0x3f3 {
            child.fixed(0, 20)?;
            let id = u32_at(child.body, 12)?;
            let key = u32_at(child.body, 0)?;
            if id < 256
                || (id >= 0x8000_0000) != masters
                || !ids.insert(id)
                || !used.insert(key)
                || (!masters && u32_at(child.body, 8)? > 8)
            {
                return Err(Invalid);
            }
            let record = directory.get(key)?;
            record.header(15, 0)?;
            if !(record.kind == 0x3ee || masters && record.kind == 0x3f8) {
                return Err(Invalid);
            }
            slides.push(Slide {
                id,
                record,
                outlines: Vec::new(),
            });
        } else if masters {
            work.discard(child)?;
        } else {
            let slide = slides.last_mut().ok_or(Invalid)?;
            if child.kind == 0xf9f {
                if slide.outlines.len() == 8 {
                    return Err(Invalid);
                }
                slide.outlines.push(Body::new(child)?);
            } else {
                slide.outlines.last_mut().ok_or(Invalid)?.add(child, work)?;
            }
        }
    }
    Ok(slides)
}

struct Page<'a> {
    drawing: Record<'a>,
    master: u32,
    inherit: bool,
    hidden: bool,
    transition: SlideTransition,
    palette: Option<Palette>,
}

impl<'a> Page<'a> {
    fn parse(record: Record<'a>, work: &mut Work) -> Result<Self> {
        let mut children = record.children();
        let atom = children.next().ok_or(Invalid)??;
        if atom.kind != 0x3ef {
            return Err(Invalid);
        }
        atom.fixed(2, 24)?;
        let master = u32_at(atom.body, 12)?;
        let flags = u16_at(atom.body, 20)?;
        if master != 0 && record.kind == 0x3f8 {
            return Err(Invalid);
        }
        if master != 0 || flags != 0 || u32_at(atom.body, 16)? != 0 {
            work.mark(atom, ConversionEffect::Flatten)?;
        }
        let mut hidden = None;
        let mut drawing = None;
        let mut palette = None;
        for child in children {
            work.count()?;
            let child = child?;
            match child.kind {
                0x3ef => return Err(Invalid),
                0x3f9 => {
                    child.fixed(0, 16)?;
                    let transition = show::transition(child, record.kind == 0x3ee, work)?;
                    unique(&mut hidden, (child.body[10] & 4 != 0, transition))?;
                }
                0x40c => unique(&mut drawing, child)?,
                0x7f0 if child.instance == 1 => {
                    child.header(0, 1)?;
                    if child.body.len() != 32 {
                        return Err(Invalid);
                    }
                    let colors = std::array::from_fn(|i| {
                        let p = i * 4;
                        [child.body[p], child.body[p + 1], child.body[p + 2]]
                    });
                    unique(&mut palette, colors)?;
                    work.mark(child, ConversionEffect::Flatten)?;
                }
                _ => work.discard(child)?,
            }
        }
        let (hidden, transition) = hidden.unwrap_or_default();
        Ok(Self {
            drawing: drawing.ok_or(Invalid)?,
            master,
            inherit: master != 0 && flags & 2 != 0,
            hidden,
            transition,
            palette,
        })
    }
}

struct Master {
    anchors: Anchors,
    main: bool,
    parent: u32,
    own: Option<Palette>,
    inherit: bool,
}

fn masters(slides: Vec<Slide<'_>>, work: &mut Work) -> Result<BTreeMap<u32, Master>> {
    let mut masters = BTreeMap::new();
    for slide in slides {
        let page = Page::parse(slide.record, work)?;
        let anchors = drawing::anchors(page.drawing, work)?;
        masters.insert(
            slide.id,
            Master {
                anchors,
                main: slide.record.kind == 0x3f8,
                parent: page.master,
                own: page.palette,
                inherit: page.inherit,
            },
        );
        work.mark(slide.record, ConversionEffect::Flatten)?;
    }
    for master in masters.values() {
        if master.parent != 0 && !masters.get(&master.parent).is_some_and(|m| m.main) {
            return Err(Invalid);
        }
    }
    Ok(masters)
}

pub(super) fn slide_ids(
    directory: &Directory<'_>,
    pages: &[SlideId],
    work: &mut Work,
) -> Result<BTreeMap<u32, SlideId>> {
    let mut slides = None;
    for child in directory.get(1)?.children() {
        work.count()?;
        let child = child?;
        if (child.kind, child.instance) == (0xff0, 0) {
            unique(&mut slides, child)?;
        }
    }
    let slides = list(directory, slides, false, &mut BTreeSet::new(), work)?;
    if slides.len() != pages.len() {
        return Err(Error::InvalidRange);
    }
    Ok(slides
        .into_iter()
        .map(|s| s.id)
        .zip(pages.iter().copied())
        .collect())
}

pub(super) fn custom_shows(
    directory: &Directory<'_>,
    ids: &BTreeMap<u32, SlideId>,
    work: &mut Work,
) -> Result<Vec<CustomShow>> {
    let mut record = None;
    for child in directory.get(1)?.children() {
        work.count()?;
        let child = child?;
        if child.kind == 0x410 {
            unique(&mut record, child)?;
        }
    }
    let Some(record) = record else {
        return Ok(Vec::new());
    };
    record.header(15, 0)?;
    let mut shows = Vec::new();
    for show in record.children() {
        work.count()?;
        let show = show?;
        if show.kind != 0x411 {
            work.discard(show)?;
            continue;
        }
        show.header(15, 0)?;
        let mut name = None;
        let mut slides = None;
        for field in show.children() {
            work.count()?;
            let field = field?;
            match field.kind {
                0xfba => {
                    field.header(0, 0)?;
                    work.charge(field.body.len())?;
                    unique(&mut name, unicode(field.body)?)?;
                }
                0x412 => {
                    field.header(0, 0)?;
                    let (keys, tail) = field.body.as_chunks::<4>();
                    if !tail.is_empty() {
                        return Err(Invalid);
                    }
                    let mut order = Vec::new();
                    for &key in keys {
                        work.count()?;
                        if let Some(&id) = ids.get(&u32::from_le_bytes(key)) {
                            order.push(id);
                        }
                    }
                    if order.len() != keys.len() {
                        work.mark(field, ConversionEffect::Rewrite)?;
                    }
                    unique(&mut slides, order)?;
                }
                _ => work.discard(field)?,
            }
        }
        let name = name.ok_or(Invalid)?;
        let slides = slides.unwrap_or_default();
        if slides.is_empty() || name.trim().is_empty() {
            work.discard(show)?;
        } else {
            shows.push(CustomShow { name, slides });
        }
    }
    Ok(shows)
}

pub(super) fn load(
    directory: &Directory<'_>,
    pictures: &[u8],
    range: Range<usize>,
    work: &mut Work,
) -> Result<(Model, usize, Clicks)> {
    let mut doc = Document::parse(directory.get(1)?, pictures, work)?;
    let mut model = Model::default();
    let mut design = eoc_model::SlideDesign::default();
    design.defaults.text.margins = crate::slides::TEXT_INSETS.map(Some);
    model.set_slide_design(design)?;
    let mut used = BTreeSet::from([1]);
    let masters = masters(list(directory, doc.masters, true, &mut used, work)?, work)?;
    let slides = list(directory, doc.slides, false, &mut used, work)?;
    let total = slides.len();
    let mut first = true;
    let mut clicks = Vec::new();
    for (index, mut slide) in slides.into_iter().enumerate() {
        let selected = range.contains(&index);
        if !selected && !work.report {
            continue;
        }
        let page = Page::parse(slide.record, work)?;
        let master = masters.get(&page.master);
        if page.master != 0 && master.is_none() {
            return Err(Invalid);
        }
        let main = master.and_then(|m| masters.get(&m.parent));
        let palette = if page.inherit {
            master.and_then(|m| {
                if m.inherit {
                    main.and_then(|p| p.own)
                } else {
                    m.own
                }
            })
        } else {
            page.palette
        };
        if selected {
            let id = model.begin_slide()?;
            if first {
                model.set_slide_size(doc.size)?;
                first = false;
            }
            model.set_slide_hidden(id, page.hidden)?;
            model.record_slide_transition(id, page.transition)?;
        }
        let mut target = drawing::Page {
            model: selected.then_some(&mut model),
            inherited: [master.map(|m| &m.anchors), main.map(|m| &m.anchors)],
            palette: palette.as_ref(),
            fonts: &doc.fonts,
            images: &mut doc.images,
            outlines: &mut slide.outlines,
            clicks: &mut clicks,
            work,
        };
        target.read(page.drawing)?;
        for body in slide.outlines {
            body.finish(work)?;
        }
    }
    if work.report {
        for id in directory.entries().filter(|id| !used.contains(id)) {
            work.discard(directory.get(id)?)?;
        }
        doc.images.finish(work)?;
    }
    Ok((model, total, clicks))
}
