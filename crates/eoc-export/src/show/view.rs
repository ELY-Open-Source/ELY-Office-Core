//! A slide as an editing view keeps it from one picture to the next.

use eoc_model::memory::Charge;
use eoc_model::{Fill, ResolvedBox, SlideObjectLayer};
use eoc_render::{DeviceRect, DisplayList, Target};

use super::*;

/// One whole slide for an editing view, premultiplied, with what the next picture can take over.
pub(crate) struct View {
    pub image: ImagePage,
    pub issues: Vec<FontIssue>,
    pub lists: Vec<DisplayList>,
    /// The part that was drawn. The rest was taken over.
    pub drawn: Option<DeviceRect>,
    background: Option<Fill>,
    fields: Vec<(SlideRect, ResolvedBox)>,
    roots: Vec<ObjectId>,
    read: scene::Known,
    /// Covers the picture.
    room: Vec<Charge>,
}

impl View {
    /// Draws a slide. Text that leaves its box is shown. `last` is a picture of the same slide in
    /// the same size and with the same fonts, and every object that can look different since then.
    pub fn new(
        snapshot: &Snapshot,
        slide: SlideId,
        fonts: &mut Fonts,
        resolution: Resolution,
        last: Option<(Self, &BTreeSet<ObjectId>)>,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Self> {
        let model = snapshot.model();
        let size = model.slide_size().ok_or(Error::MissingSize)?;
        let layers = model.slide_layers(slide)?;
        let (mut issues, mut remaining) = (Vec::new(), LIMIT);
        let none = BTreeSet::new();
        let (last, changed) = match last {
            Some((last, changed)) => (Some(last), changed),
            None => (None, &none),
        };
        let read = last.iter().flat_map(|last| &last.read);
        let known = read
            .filter(|(id, _)| !changed.contains(id))
            .map(|(id, read)| (*id, read.clone()))
            .collect();
        let scene = scene::read(
            snapshot,
            slide,
            scene::Purpose::View(&known),
            &layers,
            fonts,
            &mut issues,
            &mut remaining,
            cancelled,
        )?;
        let [width, height] = [size.width_emu, size.height_emu]
            .map(|side| resolution.pixels(side).unwrap_or(u32::MAX));
        let count = u64::from(width) * u64::from(height);
        if count == 0 {
            return Err(Error::InvalidResolution);
        }
        if count > (LIMIT / 4) as u64 {
            return Err(Error::Limit);
        }
        let area = DeviceRect {
            x: 0,
            y: 0,
            width,
            height,
        };
        let whole = bitmap::Scenery {
            snapshot,
            size,
            background: scene.background.as_ref(),
            fields: &scene.fields,
            roots: &scene.roots,
            items: &scene.items,
            medium: Medium::Window,
        };
        let base = last.as_ref().map_or(&[][..], |last| last.lists.as_slice());
        let lists = whole.lists(fonts, area, (base, changed), cancelled)?;
        let roots = scene.roots.iter().map(|root| match root {
            scene::Root::Drawing(id) => *id,
            scene::Root::Structured(index) => scene.items[*index].id,
        });
        let mut next = Self {
            image: ImagePage {
                width,
                height,
                rgba: Vec::new(),
            },
            issues,
            lists,
            drawn: Some(area),
            background: scene.background.clone(),
            fields: scene
                .fields
                .iter()
                .map(|field| (field.bounds, field.content.clone()))
                .collect(),
            roots: roots.collect(),
            read: scene.read,
            room: Vec::new(),
        };
        match last {
            Some(last) if last.same_stage(&next) => {
                next.drawn = last.changed_area(&next, &layers, changed, (area, size))?;
                next.image = last.image;
                next.room = last.room;
                if let Some(part) = next.drawn {
                    bitmap::clear(&mut next.image, part);
                }
            }
            _ => {
                let (white, room) = collect(|| bitmap::plain(count as usize, [255; 4], cancelled));
                (next.image.rgba, next.room) = (white?, room);
            }
        }
        if let Some(part) = next.drawn {
            let image = &mut next.image;
            whole.paint(&next.lists, fonts, image, (area, part), cancelled)?;
        }
        Ok(next)
    }

    /// Whether both pictures show the same objects in the same order on the same background.
    fn same_stage(&self, next: &Self) -> bool {
        (self.image.width, self.image.height) == (next.image.width, next.image.height)
            && self.background == next.background
            && self.fields == next.fields
            && self.roots == next.roots
            && self.lists.len() == next.lists.len()
    }

    /// Where changed objects were and are, including those that hold them.
    fn changed_area(
        &self,
        next: &Self,
        layers: &[SlideObjectLayer],
        changed: &BTreeSet<ObjectId>,
        (area, size): (DeviceRect, SlideSize),
    ) -> Result<Option<DeviceRect>> {
        let mut roots = BTreeSet::new();
        let mut root = None;
        for layer in layers {
            if layer.parent.is_none() {
                root = Some(layer.id);
            }
            if changed.contains(&layer.id) {
                roots.extend(root);
            }
        }
        let mut found = None;
        let mut add = |part| {
            found = Some(found.map_or(part, |all| bitmap::join(all, part)));
        };
        for view in [self, next] {
            for list in &view.lists {
                let viewport = list.key().viewport;
                let commands = list.commands().iter();
                let commands = commands.filter(
                    |command| matches!(command.target, Target::Drawing(id) if roots.contains(&id)),
                );
                commands
                    .filter_map(|command| command.device_bounds(viewport))
                    .for_each(&mut add);
            }
            let tables = view.read.iter().filter(|(id, _)| roots.contains(id));
            for (bounds, _) in tables.filter_map(|(_, read)| read.data.as_ref()) {
                add(bitmap::subrect(area, size, *bounds)?);
            }
        }
        Ok(found)
    }
}
