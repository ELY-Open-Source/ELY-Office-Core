use super::{
    BTreeMap, BoxDesign, BoxParagraph, BoxProperties, DrawingStyle, Fill, Format, Model,
    ModelError, Object, ObjectId, PageDesign, Placeholder, PlaceholderKind, ResolvedBox, Shape,
    SlideDesign, SlideId, SlideLayer, SlideLayout, SlideMaster, SlidePaint, Theme, ThemeColor,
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
        .and_then(|t| t.colors.get(&slot))
        .copied()
        .ok_or(ModelError::InvalidLocation)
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
        if self
            .paragraphs
            .last_key_value()
            .is_some_and(|(&last, _)| last as usize > text.matches('\n').count())
        {
            return Err(ModelError::InvalidLocation);
        }
        let mut end = 0;
        for run in &self.theme_runs {
            if run.bytes.start < end
                || run.bytes.is_empty()
                || text.get(run.bytes.clone()).is_none()
                || run.font.is_none() && run.color.is_none()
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

    fn properties(&self, local: Option<&'a BoxDesign>) -> Vec<&'a BoxProperties> {
        let mut values = Vec::new();
        for layer in self.layers() {
            values.push(&layer.text);
            if let Some(key) = local.and_then(|d| d.placeholder) {
                let master = self.master.is_some_and(|m| std::ptr::eq(&m.layer, layer));
                let inherited = match key.kind {
                    PlaceholderKind::CenterTitle => Some(PlaceholderKind::Title),
                    PlaceholderKind::Subtitle
                    | PlaceholderKind::Object
                    | PlaceholderKind::Picture
                    | PlaceholderKind::Table
                    | PlaceholderKind::Chart
                    | PlaceholderKind::Diagram
                    | PlaceholderKind::ClipArt
                    | PlaceholderKind::Media => Some(PlaceholderKind::Body),
                    _ => None,
                };
                if master && let Some(kind) = inherited {
                    values.extend(layer.placeholders.get(&Placeholder { kind, index: None }));
                }
                let role = Placeholder { index: None, ..key };
                values.extend(layer.placeholders.get(&role));
                let exact = key.index.and_then(|_| layer.placeholders.get(&key));
                if let Some(properties) = exact {
                    values.push(properties);
                } else if master {
                    let kind = inherited.unwrap_or(key.kind);
                    let mut candidates = layer
                        .placeholders
                        .iter()
                        .filter(|(k, _)| k.index.is_some() && k.kind == kind);
                    if let (Some((_, properties)), None) = (candidates.next(), candidates.next()) {
                        values.push(properties);
                    }
                } else if let Some(index) = key.index
                    && self.layout.is_some_and(|l| std::ptr::eq(&l.layer, layer))
                    && let Some((_, properties)) = layer
                        .placeholders
                        .iter()
                        .find(|(k, _)| k.index == Some(index))
                {
                    values.push(properties);
                }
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

    pub fn slide_layout(&self, id: SlideId) -> Result<Option<&SlideLayout>> {
        Ok(self.slide_chain(id)?.layout)
    }

    pub fn slide_master(&self, id: SlideId) -> Result<Option<&SlideMaster>> {
        Ok(self.slide_chain(id)?.master)
    }

    pub fn slide_background(&self, id: SlideId) -> Result<Option<Fill>> {
        let chain = self.slide_chain(id)?;
        match chain.layers().filter_map(|l| l.background.as_ref()).last() {
            Some(paint) => paint.resolve(chain.theme),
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
            }
        }
        Ok(())
    }

    pub fn effective_box(&self, id: ObjectId) -> Result<ResolvedBox> {
        let entry = self.entry(id)?;
        let Object::Drawing(drawing) = entry.object.as_ref() else {
            return Err(ModelError::InvalidLocation);
        };
        let Shape::TextBox(text) = &drawing.shape else {
            return Err(ModelError::InvalidLocation);
        };
        let chain = self.slide_chain(entry.slide.ok_or(ModelError::InvalidLocation)?)?;
        let design = entry.box_design.as_deref();
        let layers = chain.properties(design);
        let mut style = self.drawing_style(id)?.cloned().unwrap_or_default();
        let mut properties = ResolvedBox {
            source: entry.object.clone(),
            width: drawing.width_emu,
            height: drawing.height_emu,
            style: DrawingStyle::default(),
            margins: [0; 4],
            columns: 1,
            column_gap: 0,
            vertical: Default::default(),
            rotation: 0,
            fit: Default::default(),
            wrap: true,
            paragraphs: Vec::new(),
        };
        for p in &layers {
            for (value, inset) in properties.margins.iter_mut().zip(p.margins) {
                *value = inset.unwrap_or(*value);
            }
            properties.columns = p.columns.unwrap_or(properties.columns);
            properties.column_gap = p.column_gap.unwrap_or(properties.column_gap);
            properties.vertical = p.vertical.unwrap_or(properties.vertical);
            properties.rotation = p.rotation.unwrap_or(properties.rotation);
            properties.fit = p.fit.unwrap_or(properties.fit);
            properties.wrap = p.wrap.unwrap_or(properties.wrap);
        }
        if style.fill.is_none()
            && let Some(fill) = layers.iter().rev().find_map(|p| p.fill.as_ref())
        {
            style.fill = fill.resolve(chain.theme)?;
        }
        properties.style = style;
        let mut base = self.default_text_format();
        if let Some(theme) = chain.theme {
            let title = design.and_then(|d| d.placeholder).is_some_and(|p| {
                matches!(
                    p.kind,
                    PlaceholderKind::Title | PlaceholderKind::CenterTitle
                )
            });
            let face = if title { &theme.major } else { &theme.minor };
            if !face.is_empty() {
                base.font_family = Some(face.clone());
            }
            base.color_rgb = theme.colors.get(&ThemeColor::Dark1).copied();
        }
        let object_style = entry.style.map(|key| self.style_level(key)).transpose()?;
        properties.paragraphs = super::paragraphs::resolve(
            text,
            self.text_formats(id)?,
            &layers,
            design,
            chain.theme,
            &base,
            object_style.as_ref(),
        )?;
        Ok(properties)
    }
}
