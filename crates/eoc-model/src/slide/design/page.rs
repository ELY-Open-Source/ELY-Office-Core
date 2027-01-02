use super::*;

type Result<T> = std::result::Result<T, ModelError>;

impl PlaceholderKind {
    pub fn master_kind(self) -> Self {
        match self {
            Self::CenterTitle => Self::Title,
            Self::Subtitle
            | Self::Object
            | Self::Picture
            | Self::Table
            | Self::Chart
            | Self::Diagram
            | Self::ClipArt
            | Self::Media => Self::Body,
            _ => self,
        }
    }

    pub fn is_slide_field(self) -> bool {
        matches!(
            self,
            Self::Date | Self::Footer | Self::SlideNumber | Self::Header
        )
    }
}

impl SlideLayer {
    pub fn placeholder_at(&self, index: u32) -> Option<Placeholder> {
        self.placeholders
            .keys()
            .find(|k| k.index == Some(index))
            .copied()
    }

    pub fn master_placeholder(&self, kind: PlaceholderKind) -> Option<Placeholder> {
        let mut matches = self
            .placeholders
            .keys()
            .filter(|k| k.index.is_some() && k.kind == kind.master_kind());
        let key = *matches.next()?;
        matches.next().is_none().then_some(key)
    }
}

impl SlideDisplay {
    pub fn visible(&self, kind: PlaceholderKind) -> bool {
        match kind {
            PlaceholderKind::Date => self.show_date,
            PlaceholderKind::Footer => self.show_footer,
            PlaceholderKind::SlideNumber => self.show_slide_number,
            PlaceholderKind::Header => self.show_header,
            _ => true,
        }
    }
}

impl SlideDesign {
    pub(super) fn frame(&self, page: &PageDesign, key: Placeholder) -> Option<SlideRect> {
        let layout = self.layouts.get(page.layout.as_ref()?)?;
        let Some(index) = key.index else {
            return layout
                .layer
                .placeholder_frames
                .get(&key)
                .copied()
                .or_else(|| {
                    self.masters
                        .get(&layout.master)?
                        .layer
                        .placeholder_frames
                        .get(&key)
                        .copied()
                });
        };
        let bound = layout.layer.placeholder_at(index)?;
        layout
            .layer
            .placeholder_frames
            .get(&bound)
            .copied()
            .or_else(|| {
                let master = &self.masters.get(&layout.master)?.layer;
                master
                    .placeholder_frames
                    .get(&master.master_placeholder(bound.kind)?)
                    .copied()
            })
    }
}

impl Model {
    pub fn slide_display(&self, id: SlideId) -> Result<SlideDisplay> {
        let page = self.page_design(id)?;
        let layout = self.slide_layout(id)?;
        let master = self.slide_master(id)?;
        let visible = |kind| {
            ![
                Some(&page.layer),
                layout.map(|l| &l.layer),
                master.map(|m| &m.layer),
            ]
            .into_iter()
            .flatten()
            .find_map(|layer| {
                let mut explicit = layer
                    .placeholder_hidden
                    .iter()
                    .filter(|(key, _)| key.kind == kind)
                    .map(|(_, v)| *v);
                explicit.next().map(|value| value || explicit.any(|v| v))
            })
            .unwrap_or(false)
        };
        let flag = |get: fn(&SlideLayer) -> Option<bool>| {
            get(&page.layer)
                .or_else(|| layout.and_then(|l| get(&l.layer)))
                .or_else(|| master.and_then(|m| get(&m.layer)))
                .or_else(|| {
                    get(page
                        .defaults
                        .as_ref()
                        .unwrap_or(&self.slide_design().defaults))
                })
                .unwrap_or(true)
        };
        Ok(SlideDisplay {
            show_master_shapes: flag(|l| l.show_master_shapes),
            show_master_placeholder_animations: flag(|l| l.show_master_placeholder_animations),
            show_header: flag(|l| l.show_header) && visible(PlaceholderKind::Header),
            show_footer: flag(|l| l.show_footer) && visible(PlaceholderKind::Footer),
            show_date: flag(|l| l.show_date) && visible(PlaceholderKind::Date),
            show_slide_number: flag(|l| l.show_slide_number)
                && visible(PlaceholderKind::SlideNumber),
        })
    }

    pub fn slide_field(&self, id: SlideId, kind: PlaceholderKind) -> Result<Option<&str>> {
        if !kind.is_slide_field() {
            return Err(ModelError::InvalidLocation);
        }
        if !self.slide_display(id)?.visible(kind) {
            return Ok(None);
        }
        for layer in [
            Some(&self.page_design(id)?.layer),
            self.slide_layout(id)?.map(|l| &l.layer),
            self.slide_master(id)?.map(|m| &m.layer),
        ]
        .into_iter()
        .flatten()
        {
            let mut values = layer
                .placeholder_text
                .iter()
                .filter(|(k, _)| k.kind == kind);
            if let Some((_, text)) = values.next() {
                if values.next().is_some() {
                    return Err(ModelError::InvalidLocation);
                }
                return Ok(Some(text));
            }
        }
        Ok(None)
    }

    pub fn placeholder_frame(&self, page: SlideId, key: Placeholder) -> Result<Option<SlideRect>> {
        Ok(self.slide_design().frame(self.page_design(page)?, key))
    }

    fn position_box(&mut self, id: ObjectId, frame: SlideRect) -> Result<()> {
        let Object::Drawing(old) = self.object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        if SlideRect::from(old) == frame {
            return Ok(());
        }
        self.check_edit_target(EditTarget::Object(id))?;
        let mut drawing = old.clone();
        drawing.left_emu = frame.left_emu;
        drawing.top_emu = frame.top_emu;
        drawing.width_emu = frame.width_emu;
        drawing.height_emu = frame.height_emu;
        self.replace(id, Object::Drawing(drawing))
    }

    pub(super) fn update_frames(
        &mut self,
        updates: Vec<(ObjectId, Option<SlideRect>)>,
    ) -> Result<()> {
        if updates.is_empty() {
            return Ok(());
        }
        let mut next = self.fork();
        for (id, frame) in updates {
            if let Some(frame) = frame {
                next.position_box(id, frame)?;
            } else {
                next.check_edit_target(EditTarget::Object(id))?;
            }
            let entry = next
                .objects
                .get_mut(&id)
                .ok_or(ModelError::MissingObject(id))?;
            let props = entry
                .box_design
                .as_mut()
                .ok_or(ModelError::InvalidLocation)?;
            let props = Arc::make_mut(props);
            props.inherit_frame = frame.is_some();
            props.frameless &= frame.is_none();
        }
        *self = next;
        Ok(())
    }

    pub(super) fn affected_frame(
        &self,
        design: &SlideDesign,
        page: &PageDesign,
        id: ObjectId,
        props: &BoxDesign,
    ) -> Result<Option<(ObjectId, Option<SlideRect>)>> {
        if !props.inherit_frame {
            return Ok(None);
        }
        let key = props.placeholder.ok_or(ModelError::InvalidLocation)?;
        let target = design.frame(page, key);
        let Object::Drawing(drawing) = self.object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        Ok((target != Some(SlideRect::from(drawing))).then_some((id, target)))
    }

    fn reapply_layout(&mut self, slide: SlideId, name: &str) -> Result<()> {
        let mut page = self.page_design(slide)?.clone();
        let layout = self
            .slide_design()
            .layouts
            .get(name)
            .ok_or(ModelError::InvalidLocation)?;
        page.layout = Some(name.to_owned());
        let mut changes = Vec::new();
        for layer in self.slide_layers(slide)? {
            let Some(design) = self.box_design(layer.id)? else {
                continue;
            };
            let Some(slot) = design.placeholder else {
                continue;
            };
            let mut revised = design.clone();
            if let Some(index) = slot.index
                && let Some(bound) = layout.layer.placeholder_at(index)
            {
                revised.placeholder = Some(bound);
            }
            let frame = self.slide_design().frame(&page, slot);
            revised.inherit_frame = frame.is_some();
            revised.frameless &= frame.is_none();
            if revised != *design || frame.is_some() {
                changes.push((layer.id, revised, frame));
            }
        }
        let mut next = self.fork();
        next.set_page_design(slide, page)?;
        for (id, revised, frame) in changes {
            if let Some(frame) = frame {
                next.position_box(id, frame)?;
            }
            if next.box_design(id)? != Some(&revised) {
                next.set_box_design(id, revised)?;
            }
        }
        self.publish_deck(next)
    }

    fn reset_box_format(&mut self, id: ObjectId) -> Result<()> {
        let mut next = self.fork();
        let mut clean = BoxDesign::default();
        if let Some(current) = self.box_design(id)? {
            clean.placeholder = current.placeholder;
            clean.inherit_frame = current.inherit_frame;
            clean.frameless = current.frameless;
            clean.edit_prompt = current.edit_prompt;
            clean.soft_breaks.clone_from(&current.soft_breaks);
            for (&index, paragraph) in &current.paragraphs {
                if let Some(level) = paragraph.level {
                    clean.paragraphs.entry(index).or_default().level = Some(level);
                }
            }
        }
        next.set_box_design(id, clean)?;
        let len = EditTarget::Object(id).text(&next)?.len();
        if len != 0 && !next.text_formats(id)?.is_empty() {
            next.set_text_format(id, 0..len, Format::default())?;
        }
        self.publish_deck(next)
    }
}

impl Transaction<'_> {
    pub fn reset_box_format(&mut self, id: ObjectId) -> Result<()> {
        self.0.reset_box_format(id)
    }

    pub fn reapply_layout(&mut self, slide: SlideId, layout: &str) -> Result<()> {
        self.0.reapply_layout(slide, layout)
    }
}
