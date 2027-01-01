//! One pass over the text formats of boxes, pages, masters and layouts.
use std::sync::Arc;

use super::{
    BoxDesign, BoxParagraph, BoxProperties, Deck, PageDesign, SlideDesign, SlideLayer, SlidePaper,
};
use crate::formatting::property::{Change, flow, revise};

fn paragraph(value: &mut BoxParagraph, change: Change<'_>) {
    change(&mut value.format);
    flow(&mut value.flow, change);
}

fn text_box(value: &mut BoxProperties, change: Change<'_>) {
    paragraph(&mut value.paragraph, change);
    for level in value.levels.values_mut() {
        paragraph(level, change);
    }
}

impl BoxDesign {
    pub(crate) fn change_formats(&mut self, change: Change<'_>) {
        text_box(&mut self.properties, change);
        self.paragraphs.retain(|_, local| {
            let stated = *local != BoxParagraph::default();
            paragraph(local, change);
            !stated || *local != BoxParagraph::default()
        });
    }
}

fn layer(value: &mut SlideLayer, change: Change<'_>) {
    text_box(&mut value.text, change);
    for local in value.placeholders.values_mut() {
        text_box(local, change);
    }
}

fn deck(value: &mut SlideDesign, change: Change<'_>) {
    layer(&mut value.defaults, change);
    for master in value.masters.values_mut() {
        layer(&mut master.layer, change);
    }
    for layout in value.layouts.values_mut() {
        layer(&mut layout.layer, change);
    }
}

fn page(value: &mut PageDesign, change: Change<'_>) {
    layer(&mut value.layer, change);
    if let Some(defaults) = &mut value.defaults {
        layer(defaults, change);
    }
}

fn paper(value: &mut SlidePaper, change: Change<'_>) {
    for field in value.fields.values_mut() {
        change(&mut field.format);
    }
}

impl Deck {
    pub(crate) fn change_formats(&mut self, change: Change<'_>) {
        revise(&mut self.design, |value| deck(value, change));
        let mut pages = Vec::new();
        for (&id, old) in &self.page_designs {
            let mut next = Arc::clone(old);
            revise(&mut next, |value| page(value, change));
            if !Arc::ptr_eq(&next, old) {
                pages.push((id, next));
            }
        }
        for (id, next) in pages {
            self.page_designs.insert(id, next);
        }
        revise(&mut self.notes_master, |value| paper(value, change));
        revise(&mut self.handout_master, |value| paper(value, change));
        let mut layouts = Vec::new();
        for (&id, old) in &self.notes_layouts {
            let mut next = Arc::clone(old);
            revise(&mut next, |value| paper(value, change));
            if !Arc::ptr_eq(&next, old) {
                layouts.push((id, next));
            }
        }
        for (id, next) in layouts {
            self.notes_layouts.insert(id, next);
        }
    }
}
