use std::collections::{BTreeMap, BTreeSet};

use super::{Copy, Result, SlideLossKind, SlideThemeMode, formats::overlay};
use crate::{
    BoxProperties, Fill, Model, ModelError, ObjectId, PageDesign, Placeholder, PlaceholderKind,
    SlideDesign, SlideId, SlideLayer, SlideLayout, SlideMaster, SlidePaint,
};

pub(super) enum Look {
    /// The source design travels with the page.
    Bound,
    /// Inherited values are written into each object.
    Explicit,
    /// Only the source object's own overrides are kept.
    Local,
}

pub(super) struct Target {
    pub page: SlideId,
    pub look: Look,
    pub placeholders: BTreeMap<Placeholder, Placeholder>,
    pub project: BTreeSet<ObjectId>,
}

fn fresh<T>(map: &BTreeMap<String, T>, name: &str) -> Result<String> {
    if !map.contains_key(name) {
        return Ok(name.to_owned());
    }
    let (stem, extension) = name
        .rsplit_once('.')
        .map_or((name, String::new()), |(a, b)| (a, format!(".{b}")));
    let stem = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    (1..=u32::MAX)
        .map(|n| format!("{stem}{n}{extension}"))
        .find(|key| !map.contains_key(key))
        .ok_or(ModelError::ResourceLimit)
}

fn place<T: Eq>(
    map: &mut BTreeMap<String, T>,
    name: &str,
    value: T,
    keys: Option<&BTreeMap<String, String>>,
) -> Result<String> {
    if let Some(keys) = keys {
        let key = keys.get(name).ok_or(ModelError::InvalidLocation)?;
        map.entry(key.clone()).or_insert(value);
        return Ok(key.clone());
    }
    if let Some((key, _)) = map.iter().find(|(_, existing)| **existing == value) {
        return Ok(key.clone());
    }
    let key = fresh(map, name)?;
    map.insert(key.clone(), value);
    Ok(key)
}

// Page defaults cannot be stored, so an imported master absorbs them.
fn absorb(master: &mut SlideLayer, defaults: &BoxProperties) {
    if *defaults == BoxProperties::default() {
        return;
    }
    for kind in [PlaceholderKind::Title, PlaceholderKind::Body] {
        let own = master
            .placeholders
            .entry(Placeholder { kind, index: None })
            .or_default();
        *own = beneath(own, defaults);
    }
    master.text = beneath(&master.text, defaults);
    for (own, inset) in master.text.margins.iter_mut().zip(defaults.margins) {
        *own = own.or(inset);
    }
}

fn beneath(own: &BoxProperties, defaults: &BoxProperties) -> BoxProperties {
    let mut result = own.clone();
    result.paragraph = defaults.paragraph.clone();
    overlay(&mut result.paragraph, &own.paragraph);
    let levels: BTreeSet<_> = defaults.levels.keys().chain(own.levels.keys()).collect();
    result.levels = levels
        .into_iter()
        .map(|level| {
            let mut value = defaults.levels.get(level).cloned().unwrap_or_default();
            overlay(&mut value, &own.paragraph);
            if let Some(top) = own.levels.get(level) {
                overlay(&mut value, top);
            }
            (*level, value)
        })
        .collect();
    result
}

fn kinds(layer: &SlideLayer) -> BTreeSet<Placeholder> {
    layer
        .placeholders
        .keys()
        .filter(|key| key.index.is_some() && !key.kind.is_slide_field())
        .copied()
        .collect()
}

// Matching uses the index and role. Names and object order never decide a binding.
fn bindings(
    wanted: &BTreeSet<Placeholder>,
    offered: &BTreeSet<Placeholder>,
) -> BTreeMap<Placeholder, Placeholder> {
    let mut result = BTreeMap::new();
    let mut free = offered.clone();
    let mut open = wanted.clone();
    for key in wanted.intersection(offered) {
        result.insert(*key, *key);
        free.remove(key);
        open.remove(key);
    }
    for role in [|kind| kind, PlaceholderKind::master_kind] {
        let same = |set: &BTreeSet<Placeholder>, kind| {
            let mut found = set.iter().filter(|key| role(key.kind) == kind);
            let first = found.next().copied();
            first.filter(|_| found.next().is_none())
        };
        for key in open.clone() {
            let kind = role(key.kind);
            if let (Some(source), Some(target)) = (same(&open, kind), same(&free, kind)) {
                result.insert(source, target);
                free.remove(&target);
                open.remove(&source);
            }
        }
    }
    result
}

fn role(kind: PlaceholderKind) -> Option<PlaceholderKind> {
    use PlaceholderKind::*;
    match kind {
        CenterTitle => Some(Title),
        ClipArt => Some(Picture),
        Media => Some(Object),
        SlideImage => None,
        other => Some(other),
    }
}

impl Copy<'_> {
    fn wanted(&self, page: SlideId, members: &[ObjectId]) -> Result<BTreeSet<Placeholder>> {
        let layout = self.source.slide_layout(page)?;
        let mut wanted = BTreeSet::new();
        for &id in members {
            if let Some(slot) = self.source.box_design(id)?.and_then(|d| d.placeholder) {
                wanted.insert(
                    slot.index
                        .and_then(|index| layout?.layer.placeholder_at(index))
                        .unwrap_or(slot),
                );
            }
        }
        Ok(wanted)
    }

    pub(super) fn bound(&self, page: SlideId, slot: Placeholder) -> Result<Placeholder> {
        Ok(slot
            .index
            .zip(self.source.slide_layout(page)?)
            .and_then(|(index, layout)| layout.layer.placeholder_at(index))
            .unwrap_or(slot))
    }

    fn import(&self, design: &mut SlideDesign, page: SlideId) -> Result<PageDesign> {
        let source = self.source.slide_design();
        let mut local = self.source.page_design(page)?.clone();
        let defaults = local.defaults.take();
        let defaults = &defaults.as_ref().unwrap_or(&source.defaults).text;
        let name = local.layout.as_ref().ok_or(ModelError::InvalidLocation)?;
        let mut layout = source
            .layouts
            .get(name)
            .ok_or(ModelError::InvalidLocation)?
            .clone();
        let mut master = source
            .masters
            .get(&layout.master)
            .ok_or(ModelError::InvalidLocation)?
            .clone();
        let keys = self.how.native.as_ref();
        let theme = master.theme.as_ref().ok_or(ModelError::InvalidLocation)?;
        let value = source
            .themes
            .get(theme)
            .ok_or(ModelError::InvalidLocation)?;
        master.theme = Some(place(&mut design.themes, theme, value.clone(), keys)?);
        if *defaults != design.defaults.text {
            absorb(&mut master.layer, defaults);
        }
        layout.master = place(&mut design.masters, &layout.master, master, keys)?;
        local.layout = Some(place(&mut design.layouts, name, layout, keys)?);
        Ok(local)
    }

    fn reduced(
        &mut self,
        design: &mut SlideDesign,
        page: SlideId,
        members: &[ObjectId],
    ) -> Result<PageDesign> {
        let background = self.source.slide_background(page)?;
        let base = design
            .masters
            .values()
            .find(|master| master.theme.is_some())
            .cloned()
            .unwrap_or_default();
        let master = SlideMaster {
            theme: base.theme,
            layer: SlideLayer {
                background: Some(background.map_or(SlidePaint::None, SlidePaint::Fill)),
                color_map: base.layer.color_map,
                ..Default::default()
            },
        };
        let fields: Vec<_> = self
            .source
            .slide_field_boxes(page, members.iter().copied())?
            .into_keys()
            .collect();
        for field in fields {
            self.lose(page, None, SlideLossKind::MasterField(field.kind));
        }
        let known = design
            .masters
            .iter()
            .find(|(key, value)| {
                **value == master
                    && design.layouts.get(*key).is_some_and(|layout| {
                        layout.master == **key && layout.layer == SlideLayer::default()
                    })
            })
            .map(|(key, _)| key.clone());
        let key = if let Some(key) = known {
            key
        } else {
            let key = (1..=u32::MAX)
                .map(|n| format!("EOCMaster{n}"))
                .find(|key| !design.masters.contains_key(key) && !design.layouts.contains_key(key))
                .ok_or(ModelError::ResourceLimit)?;
            design.masters.insert(key.clone(), master);
            design.layouts.insert(
                key.clone(),
                SlideLayout {
                    master: key.clone(),
                    ..Default::default()
                },
            );
            key
        };
        Ok(PageDesign {
            layout: Some(key),
            ..Default::default()
        })
    }

    // The layout of an adjacent page selects the destination master.
    fn adopt(
        &self,
        model: &Model,
        neighbor: Option<SlideId>,
        wanted: &BTreeSet<Placeholder>,
    ) -> Result<(Option<String>, BTreeMap<Placeholder, Placeholder>)> {
        let design = model.slide_design();
        let near = neighbor
            .map(|page| model.page_design(page))
            .transpose()?
            .and_then(|page| page.layout.clone());
        let master = near
            .as_ref()
            .and_then(|key| design.layouts.get(key))
            .map(|layout| layout.master.as_str());
        // The last maximum wins, so the reversed order prefers the first layout on a tie.
        let best = design
            .layouts
            .iter()
            .rev()
            .map(|(key, layout)| {
                let offered = kinds(&layout.layer);
                let map = bindings(wanted, &offered);
                let score = (
                    Some(layout.master.as_str()) == master,
                    map.len(),
                    std::cmp::Reverse(offered.len() - map.len()),
                    Some(key) == near.as_ref(),
                );
                (score, key, map)
            })
            .max_by_key(|(score, ..)| *score);
        Ok(best.map_or((near, BTreeMap::new()), |(_, key, map)| {
            (Some(key.clone()), map)
        }))
    }

    fn local_layer(&mut self, page: SlideId, themed: bool) -> Result<SlideLayer> {
        let source = self.source;
        let old = &source.page_design(page)?.layer;
        let plain = source.slide_design().themes.is_empty();
        let mut layer = SlideLayer {
            background: old.background.clone(),
            show_master_shapes: old.show_master_shapes,
            ..Default::default()
        };
        if themed {
            if !plain {
                layer.show_master_placeholder_animations = old.show_master_placeholder_animations;
            }
        } else {
            if let Some(SlidePaint::Theme(slot)) = layer.background {
                let [r, g, b] = source.slide_color(page, slot)?;
                layer.background = Some(SlidePaint::Fill(Fill::Solid([r, g, b, 255])));
            }
            if plain {
                layer.show_date = old.show_date;
                layer.show_footer = old.show_footer;
                layer.show_header = old.show_header;
                layer.show_slide_number = old.show_slide_number;
                layer.placeholder_text = old.placeholder_text.clone();
                return Ok(layer);
            }
        }
        for key in old.placeholder_text.keys() {
            self.lose(page, None, SlideLossKind::MasterField(key.kind));
        }
        Ok(layer)
    }

    pub(super) fn page_design(
        &mut self,
        model: &mut Model,
        page: SlideId,
        to: SlideId,
        neighbor: Option<SlideId>,
        members: &[ObjectId],
    ) -> Result<Target> {
        let themed = !model.slide_design().themes.is_empty();
        let mut placeholders = BTreeMap::new();
        let (look, local) = match self.how.theme {
            SlideThemeMode::KeepSource => {
                let mut design = model.slide_design().clone();
                let bound = themed && self.source.slide_theme(page)?.is_some();
                let local = if bound {
                    self.import(&mut design, page)?
                } else if self.how.native.is_some() {
                    return Err(ModelError::InvalidLocation);
                } else {
                    self.reduced(&mut design, page, members)?
                };
                model.set_slide_design(design)?;
                (if bound { Look::Bound } else { Look::Explicit }, local)
            }
            SlideThemeMode::UseDestination => {
                let wanted = self.wanted(page, members)?;
                let (layout, map) = self.adopt(model, neighbor, &wanted)?;
                placeholders = map;
                let layer = self.local_layer(page, themed)?;
                let local = PageDesign {
                    layout,
                    layer,
                    defaults: None,
                };
                (Look::Local, local)
            }
        };
        if !themed {
            // OpenDocument classes carry a role without an index.
            for key in self.wanted(page, members)? {
                if let Some(kind) = role(key.kind) {
                    placeholders.insert(key, Placeholder { kind, index: None });
                }
            }
        }
        model.set_page_design(to, local)?;
        Ok(Target {
            page: to,
            look,
            placeholders,
            project: BTreeSet::new(),
        })
    }
}
