//! MS-PPT §§2.5.13, 2.7 and MS-ODRAW §§2.2.13–2.2.17. Preserve group-local coordinates.
mod paths;
mod properties;

use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    BoxDesign, Drawing, DrawingStyle, Model, Object, ObjectId, Placeholder, PlaceholderKind, Shape,
    SlideObjectSettings, SlideRect, TextFormat,
};

use self::properties::Properties;
use super::deck::Palette;
use super::images::Images;
use super::records::{Record, u16_at, u32_at};
use super::show::Click;
use super::text::{self, Body};
use super::{ConversionEffect, Error, Result, Work, emu, unique};
use Error::InvalidPackage as Invalid;

pub(super) type Anchors = BTreeMap<u32, SlideRect>;

fn root<'a>(drawing: Record<'a>, work: &mut Work) -> Result<Record<'a>> {
    drawing.header(15, 0)?;
    let mut children = drawing.children();
    let dg = children.next().ok_or(Invalid)??;
    if dg.kind != 0xf002 || children.next().is_some() {
        return Err(Invalid);
    }
    dg.header(15, 0)?;
    let mut group = None;
    let mut header = None;
    for child in dg.children() {
        work.count()?;
        let child = child?;
        match child.kind {
            0xf008 => {
                if child.version != 0 || child.body.len() != 8 {
                    return Err(Invalid);
                }
                unique(&mut header, child)?;
            }
            0xf003 if group.is_none() => group = Some(child),
            // Non-group top-level objects are backgrounds or deleted shapes.
            _ => work.discard(child)?,
        }
    }
    if header.is_none() {
        return Err(Invalid);
    }
    group.ok_or(Invalid)
}

fn rectangle(rec: Record<'_>) -> Result<SlideRect> {
    let client = rec.kind == 0xf010;
    let coords = match rec.body.len() {
        8 if client => {
            rec.header(0, 0)?;
            let read = |i| u16_at(rec.body, i).map(|n| emu(i32::from(n as i16)));
            [read(2)?, read(0)?, read(4)?, read(6)?]
        }
        16 => {
            rec.header(u16::from(rec.kind == 0xf009), 0)?;
            let read = |i| u32_at(rec.body, i).map(|n| emu(n as i32));
            if client {
                [read(4)?, read(0)?, read(8)?, read(12)?]
            } else {
                [read(0)?, read(4)?, read(8)?, read(12)?]
            }
        }
        _ => return Err(Invalid),
    };
    let [left, top, right, bottom] = coords;
    if right < left || bottom < top {
        return Err(Invalid);
    }
    Ok(SlideRect {
        left_emu: left,
        top_emu: top,
        width_emu: left.abs_diff(right),
        height_emu: top.abs_diff(bottom),
    })
}

fn placeholder(rec: Record<'_>) -> Result<Option<Placeholder>> {
    rec.fixed(0, 8)?;
    let index = u32_at(rec.body, 0)?;
    if index == u32::MAX {
        return Ok(None);
    }
    let kind = match rec.body[4] {
        1 | 13 | 17 => PlaceholderKind::Title,
        2 | 6 | 12 | 14 | 18 => PlaceholderKind::Body,
        3 | 15 => PlaceholderKind::CenterTitle,
        4 | 16 => PlaceholderKind::Subtitle,
        5 | 11 => PlaceholderKind::SlideImage,
        7 => PlaceholderKind::Date,
        8 => PlaceholderKind::SlideNumber,
        9 => PlaceholderKind::Footer,
        10 => PlaceholderKind::Header,
        19 | 25 => PlaceholderKind::Object,
        20 => PlaceholderKind::Chart,
        21 => PlaceholderKind::Table,
        22 => PlaceholderKind::ClipArt,
        23 => PlaceholderKind::Diagram,
        24 => PlaceholderKind::Media,
        26 => PlaceholderKind::Picture,
        _ => return Ok(None),
    };
    Ok(Some(Placeholder {
        kind,
        index: Some(index),
    }))
}

struct Item<'a> {
    record: Record<'a>,
    id: u32,
    preset: u16,
    flags: u32,
    props: Properties<'a>,
    anchor: Option<SlideRect>,
    space: Option<SlideRect>,
    textbox: Option<Record<'a>>,
    placeholder: Option<Placeholder>,
    click: Option<Click>,
}

impl<'a> Item<'a> {
    fn parse(record: Record<'a>, work: &mut Work) -> Result<Self> {
        if record.kind != 0xf004 {
            return Err(Invalid);
        }
        record.header(15, 0)?;
        let mut shape = None;
        let mut props = Properties::default();
        let mut anchor = None;
        let mut space = None;
        let mut textbox = None;
        let mut data = None;
        for child in record.children() {
            work.count()?;
            let child = child?;
            match child.kind {
                0xf009 => unique(&mut space, rectangle(child)?)?,
                0xf00a => unique(&mut shape, child)?,
                0xf00b | 0xf121 | 0xf122 => props.parse(child, work)?,
                0xf00d => unique(&mut textbox, child)?,
                0xf00f | 0xf010 => unique(&mut anchor, rectangle(child)?)?,
                0xf011 => unique(&mut data, child)?,
                _ => work.discard(child)?,
            }
        }
        let shape = shape.ok_or(Invalid)?;
        if shape.version != 2 || shape.body.len() != 8 {
            return Err(Invalid);
        }
        let id = u32_at(shape.body, 0)?;
        let flags = u32_at(shape.body, 4)?;
        let mut role = None;
        let mut click = None;
        if let Some(data) = data {
            data.header(15, 0)?;
            for field in data.children() {
                work.count()?;
                let field = field?;
                if field.kind == 0xbc3 {
                    unique(&mut role, placeholder(field)?)?;
                    work.mark(field, ConversionEffect::Rewrite)?;
                } else if field.kind == 0xff2 && field.instance == 0 {
                    unique(&mut click, Click::parse(field, work)?)?;
                } else {
                    work.discard(field)?;
                }
            }
        }
        Ok(Self {
            record,
            id,
            preset: shape.instance,
            flags,
            props,
            anchor,
            space,
            textbox,
            placeholder: role.flatten(),
            click: click.flatten(),
        })
    }

    fn bounds(&self, masters: [Option<&Anchors>; 2]) -> Option<SlideRect> {
        self.anchor.or_else(|| {
            if self.flags & 0x20 == 0 {
                return None;
            }
            let id = self.props.get(0x301)?;
            masters
                .into_iter()
                .flatten()
                .find_map(|master| master.get(&id).copied())
        })
    }
}

pub(super) fn anchors(drawing: Record<'_>, work: &mut Work) -> Result<Anchors> {
    let group = root(drawing, work)?;
    group.header(15, 0)?;
    let mut result = Anchors::new();
    for child in group.children() {
        work.count()?;
        let child = child?;
        if child.kind == 0xf004 {
            let item = Item::parse(child, work)?;
            if let Some(bounds) = item.anchor
                && item.flags & 0x40c == 0
                && result.insert(item.id, bounds).is_some()
            {
                return Err(Invalid);
            }
        }
    }
    Ok(result)
}

pub(super) struct Page<'a, 'outlines, 'images> {
    pub model: Option<&'a mut Model>,
    pub inherited: [Option<&'a Anchors>; 2],
    pub palette: Option<&'a Palette>,
    pub fonts: &'a [String],
    pub images: &'a mut Images<'images>,
    pub outlines: &'a mut [Body<'outlines>],
    pub clicks: &'a mut Vec<(usize, Click)>,
    pub work: &'a mut Work,
}

#[derive(Default)]
struct Objects {
    ids: BTreeSet<u32>,
    locks: Vec<ObjectId>,
}

impl Page<'_, '_, '_> {
    pub fn read(&mut self, drawing: Record<'_>) -> Result<()> {
        let group = root(drawing, self.work)?;
        let mut objects = Objects::default();
        self.group(group, 0, &mut objects)?;
        // Finish group transforms before enabling locks inherited by ancestors.
        if let Some(model) = self.model.as_deref_mut() {
            for id in objects.locks {
                let mut settings = model.slide_object_settings(id)?.clone();
                settings.lock_position = true;
                model.set_slide_object_settings(id, settings)?;
            }
        }
        Ok(())
    }

    fn group(
        &mut self,
        group: Record<'_>,
        depth: u8,
        objects: &mut Objects,
    ) -> Result<Option<ObjectId>> {
        if depth >= 32 {
            return Err(Error::Limit);
        }
        group.header(15, 0)?;
        let mut records = group.children();
        let head = Item::parse(records.next().ok_or(Invalid)??, self.work)?;
        if head.flags & 1 == 0
            || (head.flags & 4 != 0) != (depth == 0)
            || !objects.ids.insert(head.id)
        {
            return Err(Invalid);
        }
        if head.flags & 8 != 0 {
            self.work.discard(group)?;
            return Ok(None);
        }
        let bounds = head.bounds(self.inherited);
        if depth != 0 && (bounds.is_none_or(empty) || head.space.is_none_or(empty)) {
            self.work.discard(group)?;
            return Ok(None);
        }
        let mut children = Vec::new();
        for child in records {
            self.work.count()?;
            let child = child?;
            let id = match child.kind {
                0xf003 => self.group(child, depth + 1, objects)?,
                0xf004 => self.object(child, objects)?,
                _ => {
                    self.work.discard(child)?;
                    None
                }
            };
            if depth != 0
                && let Some(id) = id
            {
                children.push(id);
            }
        }
        if depth == 0 || self.model.is_none() {
            return Ok(None);
        }
        if children.is_empty() {
            self.work.discard(group)?;
            return Ok(None);
        }
        self.insert(
            &head,
            bounds.ok_or(Invalid)?,
            Shape::Group(children),
            None,
            objects,
        )
    }

    fn object(&mut self, record: Record<'_>, objects: &mut Objects) -> Result<Option<ObjectId>> {
        let item = Item::parse(record, self.work)?;
        if item.flags & 0x408 != 0 {
            self.work.discard(record)?;
            return Ok(None);
        }
        if item.flags & 5 != 0 || !objects.ids.insert(item.id) {
            return Err(Invalid);
        }
        let Some(mut bounds) = item.bounds(self.inherited) else {
            self.work.discard(record)?;
            return Ok(None);
        };
        let (shape, text) = if let Some(textbox) = item.textbox {
            let mut text =
                text::textbox(textbox, self.outlines, self.fonts, self.palette, self.work)?;
            if !matches!(item.preset, 1 | 0xca) {
                self.work.mark(record, ConversionEffect::Flatten)?;
            }
            text.design.placeholder = item.placeholder;
            item.props.text(&mut text.design, record, self.work)?;
            (
                Some(Shape::TextBox(text.value)),
                Some((text.formats, text.design)),
            )
        } else if item.preset == 0x4b
            || item.props.get(0x104).is_some()
            || item.props.bytes(0x104).is_some()
        {
            if item.flags & 0x10 != 0 {
                self.work.mark(record, ConversionEffect::LoseEditability)?;
            }
            (item.props.picture(self.images, record, self.work)?, None)
        } else {
            let shape = paths::shape(item.preset, &item.props, &mut bounds, self.work)?;
            if item.flags & 0x100 != 0 || matches!(item.preset, 4..=6 | 0x20) {
                self.work.mark(record, ConversionEffect::Flatten)?;
            }
            (shape, None)
        };
        let Some(shape) = shape.filter(|_| !empty(bounds)) else {
            self.work.discard(record)?;
            return Ok(None);
        };
        self.insert(&item, bounds, shape, text, objects)
    }

    fn insert(
        &mut self,
        item: &Item<'_>,
        bounds: SlideRect,
        shape: Shape,
        text: Option<(Vec<TextFormat>, BoxDesign)>,
        objects: &mut Objects,
    ) -> Result<Option<ObjectId>> {
        let mut settings = item.props.settings(self.work)?;
        if matches!(shape, Shape::Group(_)) {
            settings.child_space = item.space;
        }
        let style = item
            .props
            .style(item.flags, &shape, item.record, self.palette, self.work)?;
        let Some(model) = self.model.as_deref_mut() else {
            return Ok(None);
        };
        self.work.charge(std::mem::size_of::<Drawing>())?;
        let id = model.insert(Object::Drawing(Drawing {
            left_emu: bounds.left_emu,
            top_emu: bounds.top_emu,
            width_emu: bounds.width_emu,
            height_emu: bounds.height_emu,
            shape,
        }))?;
        if let Some(click) = &item.click {
            self.clicks.push((model.order().len() - 1, click.clone()));
        }
        if style != DrawingStyle::default() {
            model.set_drawing_style(id, style)?;
        }
        if settings.lock_position {
            objects.locks.push(id);
            settings.lock_position = false;
        }
        if settings != SlideObjectSettings::default() {
            model.set_slide_object_settings(id, settings)?;
        }
        if let Some((formats, design)) = text {
            if !formats.is_empty() {
                model.record_text_formats(id, &formats)?;
            }
            if design != BoxDesign::default() {
                model.set_box_design(id, design)?;
            }
            // These files name one font for all letters of a run.
            model.keep_shown_fonts(id, &formats)?;
        }
        Ok(Some(id))
    }
}

fn empty(bounds: SlideRect) -> bool {
    bounds.width_emu == 0 || bounds.height_emu == 0
}
