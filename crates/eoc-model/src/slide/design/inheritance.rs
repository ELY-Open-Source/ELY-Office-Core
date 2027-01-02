use super::{
    BTreeMap, BoxDesign, BoxFont, BoxParagraph, BoxProperties, DrawingStyle, Fill, Format, Model,
    ModelError, Object, ObjectId, PageDesign, Placeholder, PlaceholderKind, ResolvedBox, Shape,
    SlideColorMap, SlideDesign, SlideFonts, SlideId, SlideLayer, SlideLayout, SlideMaster,
    SlidePaint, SlideRect, Theme, ThemeColor,
};

type Result<T> = std::result::Result<T, ModelError>;

fn find<'a, T>(map: &'a BTreeMap<String, T>, name: &str) -> Result<&'a T> {
    map.get(name).ok_or(ModelError::InvalidLocation)
}

fn store<T: Eq>(map: &mut BTreeMap<String, T>, key: &str, value: T) -> String {
    let mut name = key.to_owned();
    let mut suffix = 0_usize;
    while let Some(existing) = map.get(&name) {
        if *existing == value {
            return name;
        }
        suffix += 1;
        name = format!("{key}_{suffix}");
    }
    map.insert(name.clone(), value);
    name
}

pub(super) fn color(theme: Option<&Theme>, slot: ThemeColor) -> Result<[u8; 3]> {
    theme
        .and_then(|t| {
            t.colors
                .get(&slot)
                .or_else(|| t.colors.get(&SlideColorMap::physical(slot)))
        })
        .copied()
        .ok_or(ModelError::InvalidLocation)
}

impl SlideColorMap {
    pub fn physical(slot: ThemeColor) -> ThemeColor {
        use ThemeColor::*;
        match slot {
            Text1 => Dark1,
            Text2 => Dark2,
            Background1 => Light1,
            Background2 => Light2,
            other => other,
        }
    }

    pub fn apply(&self, theme: &Theme) -> Theme {
        let mut mapped = theme.clone();
        if let Self::Override(colors) = self {
            for (&slot, to) in colors {
                if let Some(rgb) = theme.colors.get(to) {
                    mapped.colors.insert(slot, *rgb);
                }
            }
        }
        mapped
    }
}

impl SlidePaint {
    fn resolve(&self, theme: Option<&Theme>) -> Result<Option<Fill>> {
        Ok(match self {
            Self::None => None,
            Self::Fill(fill) => Some(fill.clone()),
            Self::Theme(slot) => {
                let [r, g, b] = color(theme, *slot)?;
                Some(Fill::Solid([r, g, b, 255]))
            }
        })
    }
}

#[derive(Clone, Copy)]
enum Binding<'a> {
    Defaults,
    Bound(Option<&'a Theme>),
}

impl Binding<'_> {
    fn check_fonts(self, fonts: [&Option<BoxFont>; 2]) -> Result<()> {
        for face in fonts.into_iter().flatten() {
            match face {
                BoxFont::Named(name) if name.trim().is_empty() => {
                    return Err(ModelError::InvalidLocation);
                }
                BoxFont::Theme(_) if matches!(self, Self::Bound(None)) => {
                    return Err(ModelError::InvalidLocation);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn check_paint(self, paint: Option<&SlidePaint>) -> Result<()> {
        match paint {
            Some(SlidePaint::Fill(fill)) => DrawingStyle {
                fill: Some(fill.clone()),
                ..DrawingStyle::default()
            }
            .validate(),
            Some(SlidePaint::Theme(slot)) => {
                if let Self::Bound(theme) = self {
                    color(theme, *slot)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn check_paragraph(self, p: &BoxParagraph) -> Result<()> {
        self.check_fonts([&p.east_asian, &p.complex])?;
        let invalid = |f: &Format| {
            f.font_family
                .as_ref()
                .is_some_and(|name| name.trim().is_empty())
                || f.language.as_ref().is_some_and(|tag| tag.trim().is_empty())
                || f.width_percent == Some(0)
        };
        if invalid(&p.format)
            || p.level.is_some_and(|n| n > 8)
            || p.flow
                .numbering
                .as_ref()
                .is_some_and(|n| n.levels.iter().any(|level| invalid(&level.format)))
        {
            return Err(ModelError::InvalidLocation);
        }
        if let Self::Bound(theme) = self {
            if p.theme_font.is_some() && theme.is_none() {
                return Err(ModelError::InvalidLocation);
            }
            if let Some(slot) = p.theme_color {
                color(theme, slot)?;
            }
        }
        p.flow.validate()
    }

    fn check_box(self, properties: &BoxProperties) -> Result<()> {
        if properties.columns.is_some_and(|n| !(1..=16).contains(&n))
            || properties
                .margins
                .iter()
                .flatten()
                .chain(properties.column_gap.iter())
                .any(|&v| i64::try_from(v).is_err())
        {
            return Err(ModelError::InvalidLocation);
        }
        properties.fit.unwrap_or_default().validate()?;
        self.check_paint(properties.fill.as_ref())?;
        self.check_paragraph(&properties.paragraph)?;
        for (&level, p) in &properties.levels {
            if level > 8 || p.level.is_some_and(|n| n != level) {
                return Err(ModelError::InvalidLocation);
            }
            self.check_paragraph(p)?;
        }
        Ok(())
    }

    fn check_layer(self, layer: &SlideLayer) -> Result<()> {
        if let Some(theme) = &layer.theme_override
            && (matches!(self, Self::Defaults | Self::Bound(None))
                || [&theme.major, &theme.minor]
                    .into_iter()
                    .any(|s| !s.is_empty() && s.trim().is_empty())
                || theme
                    .colors
                    .keys()
                    .any(|&slot| SlideColorMap::physical(slot) != slot))
        {
            return Err(ModelError::InvalidLocation);
        }
        if let Some(SlideColorMap::Override(map)) = &layer.color_map {
            for (&slot, &destination) in map {
                if matches!(
                    slot,
                    ThemeColor::Dark1 | ThemeColor::Dark2 | ThemeColor::Light1 | ThemeColor::Light2
                ) || SlideColorMap::physical(destination) != destination
                {
                    return Err(ModelError::InvalidLocation);
                }
                if let Self::Bound(theme) = self {
                    color(theme, destination)?;
                }
            }
        }
        let mut indices = std::collections::BTreeSet::new();
        for index in layer.placeholders.keys().filter_map(|k| k.index) {
            if index == u32::MAX || !indices.insert(index) {
                return Err(ModelError::InvalidLocation);
            }
        }
        for (key, frame) in &layer.placeholder_frames {
            if key.index.is_some() && !layer.placeholders.contains_key(key) {
                return Err(ModelError::InvalidLocation);
            }
            frame.validate()?;
        }
        if layer.placeholder_text.keys().any(|key| {
            !key.kind.is_slide_field()
                || key.index.is_some() && !layer.placeholders.contains_key(key)
        }) || layer
            .placeholder_hidden
            .keys()
            .any(|key| !layer.placeholders.contains_key(key))
            || layer
                .theme_fonts
                .major
                .iter()
                .chain(&layer.theme_fonts.minor)
                .any(|(script, name)| script.trim().is_empty() || name.trim().is_empty())
        {
            return Err(ModelError::InvalidLocation);
        }
        self.check_paint(layer.background.as_ref())?;
        self.check_box(&layer.text)?;
        for properties in layer.placeholders.values() {
            self.check_box(properties)?;
        }
        Ok(())
    }
}

impl BoxDesign {
    pub(super) fn check_ranges(&self, text: &str) -> Result<()> {
        let last = text.matches('\n').count();
        if self
            .paragraphs
            .last_key_value()
            .is_some_and(|(&index, _)| index as usize > last)
            || self.soft_breaks.iter().any(|&index| {
                index == 0 || index as usize > last || self.paragraphs.contains_key(&index)
            })
        {
            return Err(ModelError::InvalidLocation);
        }
        let mut end = 0;
        for run in &self.theme_runs {
            if run.bytes.start < end
                || run.bytes.is_empty()
                || text.get(run.bytes.clone()).is_none()
                || !run.has_style()
            {
                return Err(ModelError::InvalidLocation);
            }
            end = run.bytes.end;
        }
        Ok(())
    }

    pub(super) fn validate(&self, theme: Option<&Theme>) -> Result<()> {
        let bound = Binding::Bound(theme);
        bound.check_box(&self.properties)?;
        for p in self.paragraphs.values() {
            bound.check_paragraph(p)?;
        }
        for run in &self.theme_runs {
            bound.check_fonts([&run.east_asian, &run.complex])?;
            if run.font.is_some() && theme.is_none() {
                return Err(ModelError::InvalidLocation);
            }
            if let Some(slot) = run.color {
                color(theme, slot)?;
            }
        }
        Ok(())
    }
}

pub(super) struct Chain<'a> {
    pub(super) theme: Option<&'a Theme>,
    master: Option<&'a SlideMaster>,
    layout: Option<&'a SlideLayout>,
    defaults: &'a SlideLayer,
    page: &'a SlideLayer,
}

pub(in crate::slide) struct SlideField<'a> {
    pub(in crate::slide) frame: SlideRect,
    text: Option<&'a str>,
}

impl<'a> Chain<'a> {
    fn layers(&self) -> impl Iterator<Item = &'a SlideLayer> {
        [
            Some(self.defaults),
            self.master.map(|m| &m.layer),
            self.layout.map(|l| &l.layer),
            Some(self.page),
        ]
        .into_iter()
        .flatten()
    }

    fn color_map(&self) -> Option<&'a SlideColorMap> {
        let master = self.master.and_then(|m| m.layer.color_map.as_ref());
        match self
            .page
            .color_map
            .as_ref()
            .or_else(|| self.layout.and_then(|l| l.layer.color_map.as_ref()))
        {
            None | Some(SlideColorMap::Master) => master,
            value => value,
        }
    }

    fn mapped_theme(&self) -> Option<std::borrow::Cow<'a, Theme>> {
        let mut theme = std::borrow::Cow::Borrowed(self.theme?);
        for local in self.layers().filter_map(|l| l.theme_override.as_ref()) {
            let inherited = theme.to_mut();
            if !local.major.is_empty() {
                inherited.major.clone_from(&local.major);
            }
            if !local.minor.is_empty() {
                inherited.minor.clone_from(&local.minor);
            }
            inherited
                .colors
                .extend(local.colors.iter().map(|(&k, &v)| (k, v)));
        }
        if let Some(map) = self.color_map() {
            theme = std::borrow::Cow::Owned(map.apply(&theme));
        }
        Some(theme)
    }

    fn scripts(&self) -> Option<&'a SlideFonts> {
        self.layers()
            .filter(|layer| {
                layer.theme_override.as_ref().is_some_and(|theme| {
                    !theme.major.is_empty()
                        || !theme.minor.is_empty()
                        || !layer.theme_fonts.major.is_empty()
                        || !layer.theme_fonts.minor.is_empty()
                })
            })
            .map(|l| &l.theme_fonts)
            .last()
            .or_else(|| self.master.map(|m| &m.layer.theme_fonts))
    }

    fn bound(&self, local: Option<&BoxDesign>) -> Option<Placeholder> {
        let slot = local?.placeholder?;
        slot.index
            .and_then(|index| self.layout?.layer.placeholder_at(index))
            .or(Some(slot))
    }

    fn properties(&self, local: Option<&'a BoxDesign>) -> Vec<&'a BoxProperties> {
        let mut values = Vec::new();
        let slot = self.bound(local);
        for layer in self.layers() {
            values.push(&layer.text);
            let Some(key) = slot else { continue };
            if self.master.is_some_and(|m| std::ptr::eq(&m.layer, layer)) {
                let kind = key.kind.master_kind();
                values.extend(layer.placeholders.get(&Placeholder { kind, index: None }));
                if key.index.is_none() && key.kind != kind {
                    values.extend(layer.placeholders.get(&key));
                }
                if let Some(master) = layer.master_placeholder(kind) {
                    values.extend(layer.placeholders.get(&master));
                }
                continue;
            }
            if self.layout.is_some_and(|l| std::ptr::eq(&l.layer, layer)) {
                if let Some(index) = key.index {
                    if let Some(bound) = layer.placeholder_at(index) {
                        values.extend(layer.placeholders.get(&bound));
                    }
                } else {
                    values.extend(layer.placeholders.get(&key));
                }
                continue;
            }
            values.extend(layer.placeholders.get(&Placeholder { index: None, ..key }));
            if key.index.is_some() {
                values.extend(layer.placeholders.get(&key));
            }
        }
        if let Some(local) = local {
            values.push(&local.properties);
        }
        values
    }
}

impl SlideDesign {
    fn theme(&self, master: &SlideMaster) -> Result<Option<&Theme>> {
        master
            .theme
            .as_deref()
            .map(|key| find(&self.themes, key))
            .transpose()
    }

    pub(super) fn chain<'a>(&'a self, page: &'a PageDesign) -> Result<Chain<'a>> {
        let layout = page
            .layout
            .as_deref()
            .map(|key| find(&self.layouts, key))
            .transpose()?;
        let master = layout.map(|l| find(&self.masters, &l.master)).transpose()?;
        let theme = master.map(|m| self.theme(m)).transpose()?.flatten();
        Ok(Chain {
            theme,
            master,
            layout,
            defaults: page.defaults.as_ref().unwrap_or(&self.defaults),
            page: &page.layer,
        })
    }

    pub fn validate(&self) -> Result<()> {
        if self
            .themes
            .keys()
            .chain(self.masters.keys())
            .chain(self.layouts.keys())
            .any(|key| key.trim().is_empty())
            || self.themes.values().any(|t| {
                [&t.major, &t.minor]
                    .iter()
                    .any(|s| !s.is_empty() && s.trim().is_empty())
            })
        {
            return Err(ModelError::InvalidLocation);
        }
        Binding::Defaults.check_layer(&self.defaults)?;
        for master in self.masters.values() {
            if master.layer.theme_override.is_some() {
                return Err(ModelError::InvalidLocation);
            }
            Binding::Bound(self.theme(master)?).check_layer(&master.layer)?;
        }
        for layout in self.layouts.values() {
            let master = find(&self.masters, &layout.master)?;
            Binding::Bound(self.theme(master)?).check_layer(&layout.layer)?;
        }
        Ok(())
    }

    pub(super) fn validate_page(&self, page: &PageDesign) -> Result<()> {
        let chain = self.chain(page)?;
        let binding = Binding::Bound(chain.theme);
        binding.check_layer(chain.defaults)?;
        binding.check_layer(chain.page)
    }

    /// Import just the selected ancestry, keeping existing definitions and page overrides intact.
    pub fn import(&mut self, source: &Self, page: &PageDesign) -> Result<PageDesign> {
        self.validate()?;
        source.validate()?;
        source.validate_page(page)?;
        let chain = source.chain(page)?;
        let mut result = page.clone();
        if chain.defaults != &self.defaults {
            result.defaults = Some(chain.defaults.clone());
        }
        if let (Some(layout_key), Some(layout), Some(master)) =
            (&page.layout, chain.layout, chain.master)
        {
            let mut master = master.clone();
            if let (Some(name), Some(theme)) = (&master.theme, chain.theme) {
                master.theme = Some(store(&mut self.themes, name, theme.clone()));
            }
            let mut layout = layout.clone();
            layout.master = store(&mut self.masters, &layout.master, master);
            result.layout = Some(store(&mut self.layouts, layout_key, layout));
        }
        Ok(result)
    }
}

impl Model {
    fn slide_chain(&self, id: SlideId) -> Result<Chain<'_>> {
        self.slide_design().chain(self.page_design(id)?)
    }

    pub fn slide_theme(&self, id: SlideId) -> Result<Option<&Theme>> {
        Ok(self.slide_chain(id)?.theme)
    }

    pub fn effective_slide_theme(&self, id: SlideId) -> Result<Option<Theme>> {
        Ok(self
            .slide_chain(id)?
            .mapped_theme()
            .map(std::borrow::Cow::into_owned))
    }

    pub fn effective_slide_fonts(&self, id: SlideId) -> Result<Option<&SlideFonts>> {
        Ok(self.slide_chain(id)?.scripts())
    }

    pub fn slide_color(&self, id: SlideId, slot: ThemeColor) -> Result<[u8; 3]> {
        let chain = self.slide_chain(id)?;
        color(chain.mapped_theme().as_deref(), slot)
    }

    pub fn slide_layout(&self, id: SlideId) -> Result<Option<&SlideLayout>> {
        Ok(self.slide_chain(id)?.layout)
    }

    pub fn slide_master(&self, id: SlideId) -> Result<Option<&SlideMaster>> {
        Ok(self.slide_chain(id)?.master)
    }

    pub fn slide_background(&self, id: SlideId) -> Result<Option<Fill>> {
        let chain = self.slide_chain(id)?;
        match chain.layers().filter_map(|l| l.background.as_ref()).last() {
            Some(paint) => paint.resolve(chain.mapped_theme().as_deref()),
            None => Ok(None),
        }
    }

    pub fn validate_slide_design(&self) -> Result<()> {
        let design = self.slide_design();
        design.validate()?;
        for &id in self.slides() {
            design.validate_page(self.page_design(id)?)?;
        }
        for entry in self.objects.values() {
            if let Some(properties) = &entry.box_design {
                let page = entry.slide.ok_or(ModelError::InvalidLocation)?;
                let Object::Drawing(drawing) = entry.object.as_ref() else {
                    return Err(ModelError::InvalidLocation);
                };
                let Shape::TextBox(text) = &drawing.shape else {
                    return Err(ModelError::InvalidLocation);
                };
                properties.check_ranges(text)?;
                properties.validate(self.slide_theme(page)?)?;
                if properties.inherit_frame
                    && self.placeholder_frame(
                        page,
                        properties.placeholder.ok_or(ModelError::InvalidLocation)?,
                    )? != Some(super::SlideRect::from(drawing))
                {
                    return Err(ModelError::InvalidLocation);
                }
                if properties.frameless && !properties.fits_frameless(drawing) {
                    return Err(ModelError::InvalidLocation);
                }
            }
        }
        Ok(())
    }

    pub fn effective_box(&self, id: ObjectId) -> Result<ResolvedBox> {
        let entry = self.entry(id)?;
        let page = entry.slide.ok_or(ModelError::InvalidLocation)?;
        let mut found =
            self.resolve_slide_box(page, Some(id), &entry.object, entry.box_design.as_deref())?;
        found.report = super::fit::Report::new(self, id, entry);
        Ok(found)
    }

    pub fn slide_object_visible(&self, id: ObjectId) -> Result<bool> {
        if self.slide_object_settings(id)?.hidden {
            return Ok(false);
        }
        let Some(design) = self.box_design(id)? else {
            return Ok(true);
        };
        if design.edit_prompt || design.frameless {
            return Ok(false);
        }
        let Some(key) = design.placeholder else {
            return Ok(true);
        };
        let page = self.slide_of(id)?.ok_or(ModelError::InvalidLocation)?;
        let kind = self
            .slide_chain(page)?
            .bound(Some(design))
            .map_or(key.kind, |k| k.kind);
        Ok(self.slide_display(page)?.visible(kind))
    }

    pub fn presented_box(&self, id: ObjectId) -> Result<ResolvedBox> {
        let mut content = self.effective_box(id)?;
        let Some(design) = self.box_design(id)? else {
            return Ok(content);
        };
        if design.placeholder.is_none() {
            return Ok(content);
        }
        let page = self.slide_of(id)?.ok_or(ModelError::InvalidLocation)?;
        let role = self
            .slide_chain(page)?
            .bound(Some(design))
            .ok_or(ModelError::InvalidLocation)?
            .kind;
        // In PresentationML a placeholder on the slide shows whatever the master switches off.
        let own = self.slide_design().own_fields;
        let value = if design.edit_prompt || !own && !self.slide_display(page)?.visible(role) {
            String::new()
        } else if role == PlaceholderKind::SlideNumber {
            self.slide_number(page)?.to_string()
        } else if !own && role.is_slide_field() && content.text().is_empty() {
            self.slide_field(page, role)?.unwrap_or_default().to_owned()
        } else {
            return Ok(content);
        };
        if value == content.text() {
            return Ok(content);
        }
        let mut first = content
            .paragraphs
            .first()
            .cloned()
            .ok_or(ModelError::InvalidLocation)?;
        if let Some(run) = first.formats.first().filter(|run| run.bytes.start == 0) {
            first.format.overlay(&run.format);
        }
        // The value of a field is not the text of the file.
        content.report.forget();
        content.paragraphs.clear();
        let mut start = 0;
        for line in value.split('\n') {
            first.formats.clear();
            crate::formatting::append(&mut first.formats, 0..line.len(), &first.format);
            first.bytes = start..start + line.len();
            start = first.bytes.end + 1;
            content.paragraphs.push(first.clone());
        }
        let Object::Drawing(shape) = std::sync::Arc::make_mut(&mut content.source) else {
            return Err(ModelError::InvalidLocation);
        };
        shape.shape = Shape::TextBox(value);
        Ok(content)
    }

    pub(in crate::slide) fn slide_field_boxes(
        &self,
        page: SlideId,
        objects: impl IntoIterator<Item = ObjectId>,
    ) -> Result<BTreeMap<Placeholder, SlideField<'_>>> {
        let display = self.slide_display(page)?;
        if self.slide_design().own_fields {
            return Ok(BTreeMap::new());
        }
        let chain = self.slide_chain(page)?;
        let mut fields = BTreeMap::new();
        for layer in chain.layers() {
            let mut listed = std::collections::BTreeSet::new();
            for (&key, &frame) in &layer.placeholder_frames {
                if key.kind.is_slide_field() && display.visible(key.kind) {
                    if !listed.insert(key.kind) {
                        return Err(ModelError::InvalidLocation);
                    }
                    fields.insert(key.kind, frame);
                }
            }
        }
        if fields.is_empty() {
            return Ok(BTreeMap::new());
        }
        for object in objects {
            if let Some(placeholder) = chain.bound(self.box_design(object)?) {
                fields.remove(&placeholder.kind);
                if fields.is_empty() {
                    return Ok(BTreeMap::new());
                }
            }
        }
        let mut result = BTreeMap::new();
        for (kind, frame) in fields {
            let mut layout_keys = chain
                .layout
                .into_iter()
                .flat_map(|l| l.layer.placeholders.keys())
                .filter(|k| k.kind == kind);
            let key = layout_keys
                .next()
                .copied()
                .unwrap_or(Placeholder { kind, index: None });
            if layout_keys.next().is_some() {
                return Err(ModelError::InvalidLocation);
            }
            let text = if kind == PlaceholderKind::SlideNumber {
                None
            } else {
                let Some(value) = self.slide_field(page, kind)?.filter(|s| !s.is_empty()) else {
                    continue;
                };
                Some(value)
            };
            result.insert(key, SlideField { frame, text });
        }
        Ok(result)
    }

    pub fn slide_fields(&self, page: SlideId) -> Result<Vec<(SlideRect, ResolvedBox)>> {
        let fields = self.slide_fields_by_kind(page)?;
        Ok(fields.into_iter().map(|(_, r, b)| (r, b)).collect())
    }

    pub fn slide_fields_by_kind(
        &self,
        page: SlideId,
    ) -> Result<Vec<(PlaceholderKind, SlideRect, ResolvedBox)>> {
        let objects = self.objects.iter().filter_map(|(&id, entry)| {
            (entry.slide == Some(page) && entry.box_design.is_some()).then_some(id)
        });
        let mut result = Vec::new();
        for (key, SlideField { frame, text }) in self.slide_field_boxes(page, objects)? {
            let text = match text {
                Some(value) => value.to_owned(),
                None => self.slide_number(page)?.to_string(),
            };
            let source = std::sync::Arc::new(Object::Drawing(crate::Drawing {
                left_emu: frame.left_emu,
                top_emu: frame.top_emu,
                width_emu: frame.width_emu,
                height_emu: frame.height_emu,
                shape: Shape::TextBox(text),
            }));
            let design = BoxDesign {
                placeholder: Some(key),
                ..Default::default()
            };
            let content = self.resolve_slide_box(page, None, &source, Some(&design))?;
            result.push((key.kind, frame, content));
        }
        Ok(result)
    }

    /// Insets that a text box takes from its layout or master, without its own and without the
    /// defaults of the presentation.
    pub fn inherited_insets(&self, id: ObjectId) -> Result<[Option<u64>; 4]> {
        let page = self.slide_of(id)?.ok_or(ModelError::InvalidLocation)?;
        let chain = self.slide_chain(page)?;
        let local = self.box_design(id)?;
        let mut layers = chain.properties(local);
        layers.retain(|p| {
            !std::ptr::eq(*p, &chain.defaults.text)
                && local.is_none_or(|design| !std::ptr::eq(*p, &design.properties))
        });
        Ok(std::array::from_fn(|side| {
            layers.iter().rev().find_map(|p| p.margins[side])
        }))
    }

    fn resolve_slide_box(
        &self,
        page: SlideId,
        id: Option<ObjectId>,
        source: &std::sync::Arc<Object>,
        design: Option<&BoxDesign>,
    ) -> Result<ResolvedBox> {
        let formats = id.map(|id| self.text_formats(id)).transpose()?;
        self.resolve_slide_text(page, id, source, design, formats.unwrap_or_default())
    }

    /// `formats` are the runs that the text states itself.
    pub(super) fn resolve_slide_text(
        &self,
        page: SlideId,
        id: Option<ObjectId>,
        source: &std::sync::Arc<Object>,
        design: Option<&BoxDesign>,
        formats: &[crate::TextFormat],
    ) -> Result<ResolvedBox> {
        let Object::Drawing(drawing) = source.as_ref() else {
            return Err(ModelError::InvalidLocation);
        };
        let Shape::TextBox(text) = &drawing.shape else {
            return Err(ModelError::InvalidLocation);
        };
        let chain = self.slide_chain(page)?;
        let mut layers = chain.properties(design);
        let supplied = design.and_then(|d| d.style_color).map(|rgb| {
            let mut layer = BoxProperties::default();
            layer.paragraph.format.color_rgb = Some(rgb);
            layer
        });
        if let Some(layer) = &supplied {
            // The last layer is what the box states itself.
            layers.insert(layers.len() - 1, layer);
        }
        let theme = chain.mapped_theme();
        let role = chain.bound(design).map(|p| p.kind.master_kind());
        let mut style = id
            .map(|id| self.drawing_style(id))
            .transpose()?
            .flatten()
            .cloned()
            .unwrap_or_default();
        let mut properties = ResolvedBox {
            source: source.clone(),
            width: drawing.width_emu,
            height: drawing.height_emu,
            style: DrawingStyle::default(),
            margins: [0; 4],
            columns: 1,
            column_gap: 0,
            vertical: Default::default(),
            writing: Default::default(),
            rtl_columns: false,
            rotation: 0,
            fit: Default::default(),
            report: Default::default(),
            wrap: true,
            vertical_overflow: Default::default(),
            clip_horizontal: false,
            paragraphs: Vec::new(),
        };
        for p in &layers {
            for (value, inset) in properties.margins.iter_mut().zip(p.margins) {
                *value = inset.unwrap_or(*value);
            }
            properties.columns = p.columns.unwrap_or(properties.columns);
            properties.column_gap = p.column_gap.unwrap_or(properties.column_gap);
            properties.vertical = p.vertical.unwrap_or(properties.vertical);
            properties.writing = p.writing.unwrap_or(properties.writing);
            properties.rtl_columns = p.rtl_columns.unwrap_or(properties.rtl_columns);
            properties.rotation = p.rotation.unwrap_or(properties.rotation);
            properties.fit = p.fit.unwrap_or(properties.fit);
            properties.wrap = p.wrap.unwrap_or(properties.wrap);
            properties.vertical_overflow =
                p.vertical_overflow.unwrap_or(properties.vertical_overflow);
            properties.clip_horizontal = p.clip_horizontal.unwrap_or(properties.clip_horizontal);
        }
        if style.fill.is_none()
            && let Some(fill) = layers.iter().rev().find_map(|p| p.fill.as_ref())
        {
            style.fill = fill.resolve(theme.as_deref())?;
        }
        properties.style = style;
        let mut base = self.default_text_format();
        if let Some(theme) = theme.as_deref() {
            let title = role == Some(PlaceholderKind::Title);
            let face = if title { &theme.major } else { &theme.minor };
            if !face.is_empty() {
                base.font_family = Some(face.clone());
            }
            base.color_rgb = color(Some(theme), ThemeColor::Text1).ok();
        }
        if matches!(role, Some(PlaceholderKind::Title | PlaceholderKind::Body))
            && let Some(master) = chain.master
        {
            layers.retain(|p| !std::ptr::eq(*p, &master.layer.text));
        }
        let object_style = id
            .map(|id| self.entry(id))
            .transpose()?
            .and_then(|e| e.style)
            .map(|key| self.style_level(key))
            .transpose()?;
        let blank = SlideFonts::default();
        let scripts = chain.scripts().unwrap_or(&blank);
        properties.paragraphs = super::paragraphs::resolve(
            text,
            formats,
            &layers,
            design,
            (theme.as_deref(), scripts, role),
            &base,
            object_style.as_ref(),
        )?;
        if let Some(design) = design {
            super::breaks::spacing(&mut properties.paragraphs, design)?;
        }
        Ok(properties)
    }
}
