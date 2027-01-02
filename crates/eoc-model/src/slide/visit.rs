//! One pass over the text formats or the fills of boxes, pages, masters and layouts.
use std::sync::Arc;

use super::{
    BoxDesign, BoxParagraph, BoxProperties, Deck, PageDesign, SlideDesign, SlideLayer, SlidePaint,
    SlidePaper,
};
use crate::formatting::property::{Change, flow, revise};
use crate::{Fill, LineJoin, Model, ModelError, Object, ObjectId, Shape, Transaction};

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

type Visit<'a> = &'a mut dyn FnMut(&mut SlideLayer);

fn deck(value: &mut SlideDesign, visit: Visit<'_>) {
    visit(&mut value.defaults);
    for master in value.masters.values_mut() {
        visit(&mut master.layer);
    }
    for layout in value.layouts.values_mut() {
        visit(&mut layout.layer);
    }
}

fn page(value: &mut PageDesign, visit: Visit<'_>) {
    visit(&mut value.layer);
    if let Some(defaults) = &mut value.defaults {
        visit(defaults);
    }
}

fn fills(value: &mut SlideLayer, change: &mut dyn FnMut(&mut Fill)) {
    let placeholders = value.placeholders.values_mut().map(|p| &mut p.fill);
    for paint in [&mut value.background, &mut value.text.fill]
        .into_iter()
        .chain(placeholders)
    {
        if let Some(SlidePaint::Fill(fill)) = paint {
            change(fill);
        }
    }
}

fn paper(value: &mut SlidePaper, change: Change<'_>) {
    for field in value.fields.values_mut() {
        change(&mut field.format);
    }
}

impl Deck {
    /// Every master, layout and page with its defaults.
    fn change_layers(&mut self, visit: Visit<'_>) {
        revise(&mut self.design, |value| deck(value, visit));
        let mut pages = Vec::new();
        for (&id, old) in &self.page_designs {
            let mut next = Arc::clone(old);
            revise(&mut next, |value| page(value, visit));
            if !Arc::ptr_eq(&next, old) {
                pages.push((id, next));
            }
        }
        for (id, next) in pages {
            self.page_designs.insert(id, next);
        }
    }

    pub(crate) fn change_formats(&mut self, change: Change<'_>) {
        self.change_layers(&mut |value| layer(value, change));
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

impl Model {
    /// Makes every text box a rectangle and returns those that were not.
    pub fn drop_forms(&mut self) -> Vec<ObjectId> {
        let formed = |entry: &crate::Entry| {
            entry
                .drawing_style
                .as_ref()
                .is_some_and(|style| style.form.is_some())
        };
        let entries = self.objects.iter().filter(|(_, entry)| formed(entry));
        let ids: Vec<_> = entries.map(|(&id, _)| id).collect();
        for id in &ids {
            if let Some(mut entry) = self.objects.get(id).cloned() {
                if let Some(style) = &mut entry.drawing_style {
                    revise(style, |style| style.form = None);
                }
                self.objects.insert(*id, entry);
            }
        }
        ids
    }

    /// Passes the corners of every drawing that has a stroke to `change`.
    pub fn change_joins(&mut self, mut change: impl FnMut(ObjectId, &Shape, &mut LineJoin)) {
        let mut entries = Vec::new();
        for (&id, old) in &self.objects {
            let mut next = old.clone();
            if let (Object::Drawing(drawing), Some(style)) =
                (old.object.as_ref(), &mut next.drawing_style)
                && style.stroke.is_some()
            {
                revise(style, |style| change(id, &drawing.shape, &mut style.join));
            }
            if next != *old {
                entries.push((id, next));
            }
        }
        for (id, next) in entries {
            self.objects.insert(id, next);
        }
    }

    /// Passes every fill of a drawing, slide, layout and master to `change`, with the object that
    /// has it. Theme colors are left out.
    pub fn change_fills(&mut self, mut change: impl FnMut(Option<ObjectId>, &mut Fill)) {
        let mut entries = Vec::new();
        for (&id, old) in &self.objects {
            let mut next = old.clone();
            if let Some(style) = &mut next.drawing_style {
                revise(style, |style| {
                    if let Some(fill) = &mut style.fill {
                        change(Some(id), fill);
                    }
                });
            }
            if let Some(design) = &mut next.box_design {
                revise(design, |design| {
                    if let Some(SlidePaint::Fill(fill)) = &mut design.properties.fill {
                        change(Some(id), fill);
                    }
                });
            }
            if next != *old {
                entries.push((id, next));
            }
        }
        for (id, next) in entries {
            self.objects.insert(id, next);
        }
        self.deck
            .change_layers(&mut |value| fills(value, &mut |fill| change(None, fill)));
    }
}

impl Transaction<'_> {
    /// See [`Model::drop_forms`].
    pub fn drop_forms(&mut self) -> Vec<ObjectId> {
        self.0.drop_forms()
    }

    /// See [`Model::change_joins`].
    pub fn change_joins(&mut self, change: impl FnMut(ObjectId, &Shape, &mut LineJoin)) {
        self.0.change_joins(change);
    }

    /// See [`Model::change_fills`].
    pub fn change_fills(
        &mut self,
        change: impl FnMut(Option<ObjectId>, &mut Fill),
    ) -> Result<(), ModelError> {
        self.0.change_fills(change);
        Ok(())
    }
}
