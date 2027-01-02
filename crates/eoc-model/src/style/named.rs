use std::collections::BTreeMap;
use std::sync::Arc;

use crate::{
    Model, ModelError, ObjectId, ParagraphFlow, ParagraphFormat, Style, StyleId, Transaction,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StyleKind {
    Paragraph,
    Character,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeFont {
    Major,
    Minor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThemeColor {
    Dark1,
    Light1,
    Dark2,
    Light2,
    Accent1,
    Accent2,
    Accent3,
    Accent4,
    Accent5,
    Accent6,
    Hyperlink,
    FollowedHyperlink,
    Text1,
    Text2,
    Background1,
    Background2,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    pub major: String,
    pub minor: String,
    pub colors: BTreeMap<ThemeColor, [u8; 3]>,
}

impl ThemeColor {
    /// The slot of a theme that a role of text or background stands for.
    pub fn slot(self) -> Self {
        crate::SlideColorMap::physical(self)
    }
}

impl Theme {
    pub fn font(&self, slot: ThemeFont) -> &str {
        match slot {
            ThemeFont::Major => &self.major,
            ThemeFont::Minor => &self.minor,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedStyle {
    pub key: String,
    pub name: String,
    pub kind: StyleKind,
    pub paragraph: ParagraphFormat,
    pub flow: ParagraphFlow,
    pub theme_font: Option<ThemeFont>,
    pub theme_color: Option<ThemeColor>,
    /// Key of the style for a paragraph typed after one of this style. Without it the style goes on.
    pub next: Option<String>,
}

impl NamedStyle {
    pub fn new(key: impl Into<String>, kind: StyleKind) -> Self {
        let key = key.into();
        Self {
            name: key.clone(),
            key,
            kind,
            paragraph: ParagraphFormat::default(),
            flow: ParagraphFlow::default(),
            theme_font: None,
            theme_color: None,
            next: None,
        }
    }

    fn check(
        &self,
        model: &Model,
        style: &Style,
        except: Option<StyleId>,
    ) -> Result<(), ModelError> {
        if self.key.trim().is_empty()
            || self.name.trim().is_empty()
            || self.kind == StyleKind::Character
                && (self.paragraph != ParagraphFormat::default()
                    || self.flow != ParagraphFlow::default())
            || self.theme_font.is_some() && model.theme.is_none()
            || self.theme_color.is_some_and(|slot| {
                model
                    .theme
                    .as_ref()
                    .is_none_or(|t| !t.colors.contains_key(&slot.slot()))
            })
        {
            return Err(ModelError::InvalidLocation);
        }
        self.flow.validate()?;
        if let Some(parent) = style.parent
            && model
                .named_style(parent)?
                .is_none_or(|p| p.kind != self.kind)
        {
            return Err(ModelError::InvalidLocation);
        }
        if let Some(id) = model.style_by_key(&self.key)
            && Some(id) != except
        {
            return Err(ModelError::StyleConflict(id));
        }
        Ok(())
    }
}

impl Model {
    pub(crate) fn join_style_keys(&mut self, base: &Model) -> Result<(), ModelError> {
        if let (Some(old), Some(new)) = (&base.document_language, &self.document_language) {
            if old != new {
                return Err(ModelError::WrongDocument);
            }
            self.document_language = None;
        }
        if let (Some(old), Some(new)) = (&base.document_format, &self.document_format) {
            if old != new {
                return Err(ModelError::WrongDocument);
            }
            self.document_format = None;
        }
        if let (Some(old), Some(new)) = (&base.word_settings, &self.word_settings) {
            if old != new {
                return Err(ModelError::WrongDocument);
            }
            self.word_settings = None;
        }
        if let (Some(old), Some(new)) = (&base.theme, &self.theme) {
            if old != new {
                return Err(ModelError::WrongDocument);
            }
            self.theme = None;
        }
        let mut ids = BTreeMap::new();
        for (key, &id) in self.style_keys.iter() {
            if let Some(existing) = base.style_by_key(key) {
                if self.names.get(&id) != base.names.get(&existing) {
                    return Err(ModelError::StyleConflict(existing));
                }
                ids.insert(id, existing);
            }
        }
        if ids.is_empty() {
            return Ok(());
        }
        let remap = |id: &mut StyleId| {
            if let Some(existing) = ids.get(id) {
                *id = *existing;
            }
        };
        for (key, mut style) in self.styles.clone() {
            if let Some(parent) = &mut style.parent {
                remap(parent);
            }
            if let Some(&existing) = ids.get(&key) {
                if base.style(existing)? != &style {
                    return Err(ModelError::StyleConflict(existing));
                }
                let name = self.names.remove(&key).ok_or(ModelError::InternalError)?;
                self.style_keys.remove(&name.key);
                self.styles.remove(&key);
            } else {
                self.styles.insert(key, style);
            }
        }
        let data = self.chart_tables.values().copied();
        let blocks: Vec<_> = self.walk().chain(data).collect();
        for key in blocks {
            let entry = self
                .objects
                .get_mut(&key)
                .ok_or(ModelError::InternalError)?;
            if let Some(style) = &mut entry.style {
                remap(style);
            }
            if let Some(props) = &mut entry.properties {
                for span in &mut Arc::make_mut(props).characters {
                    remap(&mut span.style);
                }
            }
            if let crate::Object::Table(t) = entry.object.as_ref()
                && t.cells()
                    .any(|(_, cell)| cell.style.is_some_and(|id| ids.contains_key(&id)))
            {
                return Err(ModelError::InvalidLocation);
            }
        }
        Ok(())
    }

    pub fn style_by_key(&self, key: &str) -> Option<StyleId> {
        self.style_keys.get(key).copied()
    }

    pub fn style_ids(&self) -> impl Iterator<Item = StyleId> + '_ {
        self.styles.keys().copied()
    }

    pub fn named_style(&self, id: StyleId) -> Result<Option<&NamedStyle>, ModelError> {
        self.style(id)?;
        Ok(self.names.get(&id).map(Arc::as_ref))
    }

    pub fn insert_named_style(
        &mut self,
        mut name: NamedStyle,
        style: Style,
    ) -> Result<StyleId, ModelError> {
        name.check(self, &style, None)?;
        name.theme_color = name.theme_color.map(ThemeColor::slot);
        let id = self.insert_style(style)?;
        self.style_keys.insert(name.key.clone(), id);
        self.names.insert(id, Arc::new(name));
        Ok(id)
    }

    pub fn update_named_style(
        &mut self,
        id: StyleId,
        mut name: NamedStyle,
        style: Style,
    ) -> Result<(), ModelError> {
        let previous = self.named_style(id)?.ok_or(ModelError::InvalidLocation)?;
        if previous.kind != name.kind || previous.key != name.key {
            return Err(ModelError::InvalidLocation);
        }
        name.check(self, &style, Some(id))?;
        name.theme_color = name.theme_color.map(ThemeColor::slot);
        self.update_style(id, style)?;
        self.names.insert(id, Arc::new(name));
        Ok(())
    }

    pub fn theme(&self) -> Option<&Theme> {
        self.theme.as_deref()
    }

    /// A theme holds colors for its twelve slots. Roles such as `Text1` only point to them.
    pub fn set_theme(&mut self, theme: Theme) -> Result<(), ModelError> {
        if theme.major.trim().is_empty()
            || theme.minor.trim().is_empty()
            || theme.colors.keys().any(|color| color.slot() != *color)
            || self.names.values().any(|n| {
                n.theme_color
                    .is_some_and(|slot| !theme.colors.contains_key(&slot))
            })
        {
            return Err(ModelError::InvalidLocation);
        }
        self.theme = Some(Arc::new(theme));
        Ok(())
    }

    pub(crate) fn inherited_paragraph(
        &self,
        id: StyleId,
    ) -> Result<(ParagraphFormat, ParagraphFlow), ModelError> {
        let mut format = ParagraphFormat::default();
        let mut flow = ParagraphFlow::default();
        let mut current = Some(id);
        while let Some(key) = current {
            if let Some(meta) = self.named_style(key)? {
                format.heading_level = format.heading_level.or(meta.paragraph.heading_level);
                format.alignment = format.alignment.or(meta.paragraph.alignment);
                flow.inherit_below_list(&meta.flow);
            }
            current = self.style(key)?.parent;
        }
        Ok((format, flow))
    }

    pub fn resolved_paragraph(
        &self,
        id: ObjectId,
    ) -> Result<(ParagraphFormat, ParagraphFlow), ModelError> {
        let mut format = self.paragraph_format(id)?;
        let mut flow = self.paragraph_properties(id)?.flow.clone();
        if let Some(style) = self.object_style(id)? {
            let (inherited, parent) = self.inherited_paragraph(style)?;
            format.heading_level = format.heading_level.or(inherited.heading_level);
            format.alignment = format.alignment.or(inherited.alignment);
            flow.inherit_below_list(&parent);
        }
        if let Some(layout) = self.cell_layout(id) {
            format.alignment = format.alignment.or(layout.horizontal);
            if let Some(defaults) = &layout.flow {
                flow.inherit_below_list(defaults);
            }
            flow.line = flow.line.or(layout.line);
        }
        if let Some(settings) = self.word_settings.as_deref() {
            let defaults = &settings.default_paragraph;
            format.heading_level = format.heading_level.or(defaults.heading_level);
            format.alignment = format.alignment.or(defaults.alignment);
            flow.inherit_below_list(&settings.default_flow);
        }
        Ok((format, flow))
    }
}

impl ParagraphFlow {
    /// Word 16 puts the indents of a list level directly below the element that names the list, each
    /// on its own, and an element that takes a paragraph out of its list sets both of them to zero.
    pub(crate) fn inherit_below_list(&mut self, parent: &Self) {
        let (start, first_line) = match &self.numbering {
            Some(list) => list
                .levels
                .get(usize::from(list.level))
                .map_or((None, None), |level| (level.indent, level.first_line)),
            None if self.suppress_numbering => (Some(0), Some(0)),
            None => (None, None),
        };
        if parent.start.is_some() {
            self.start = self.start.or(start);
        }
        if parent.first_line.is_some() {
            self.first_line = self.first_line.or(first_line);
        }
        self.inherit(parent);
    }

    pub fn inherit(&mut self, parent: &Self) {
        self.start = self.start.or(parent.start);
        self.end = self.end.or(parent.end);
        self.first_line = self.first_line.or(parent.first_line);
        self.character_indents.inherit(&parent.character_indents);
        self.before = self.before.or(parent.before);
        self.after = self.after.or(parent.after);
        self.before_lines = self.before_lines.or(parent.before_lines);
        self.after_lines = self.after_lines.or(parent.after_lines);
        self.before_auto = self.before_auto.or(parent.before_auto);
        self.after_auto = self.after_auto.or(parent.after_auto);
        self.contextual_spacing = self.contextual_spacing.or(parent.contextual_spacing);
        self.snap_to_grid = self.snap_to_grid.or(parent.snap_to_grid);
        self.kinsoku = self.kinsoku.or(parent.kinsoku);
        self.word_wrap = self.word_wrap.or(parent.word_wrap);
        self.overflow_punct = self.overflow_punct.or(parent.overflow_punct);
        self.top_line_punct = self.top_line_punct.or(parent.top_line_punct);
        self.auto_space_de = self.auto_space_de.or(parent.auto_space_de);
        self.auto_space_dn = self.auto_space_dn.or(parent.auto_space_dn);
        self.bidi = self.bidi.or(parent.bidi);
        self.adjust_right_indent = self.adjust_right_indent.or(parent.adjust_right_indent);
        self.suppress_auto_hyphens = self.suppress_auto_hyphens.or(parent.suppress_auto_hyphens);
        self.suppress_line_numbers = self.suppress_line_numbers.or(parent.suppress_line_numbers);
        self.line = self.line.or(parent.line);
        if self.numbering.is_none() && !self.suppress_numbering {
            self.suppress_numbering = parent.suppress_numbering;
            self.numbering.clone_from(&parent.numbering);
        }
        if self.page_break_before.is_none() && self.column_break_before.is_none() {
            self.page_break_before = parent.page_break_before;
            self.column_break_before = parent.column_break_before;
        }
        self.keep_next = self.keep_next.or(parent.keep_next);
        self.keep_lines = self.keep_lines.or(parent.keep_lines);
        self.widow_control = self.widow_control.or(parent.widow_control);
        self.shading = self.shading.or(parent.shading);
        if self.frame.is_none() {
            self.frame.clone_from(&parent.frame);
        }
        if let Some(above) = &parent.borders {
            match &mut self.borders {
                Some(own) => Arc::make_mut(own).inherit(above),
                own => *own = Some(Arc::clone(above)),
            }
        }
        if !parent.tabs.is_empty() {
            let mut tabs: BTreeMap<_, _> = parent.tabs.iter().map(|t| (t.position, *t)).collect();
            tabs.extend(self.tabs.iter().map(|t| (t.position, *t)));
            self.tabs = tabs.into_values().collect();
        }
    }
}

impl Transaction<'_> {
    pub fn set_theme(&mut self, theme: Theme) -> Result<(), ModelError> {
        self.0.set_theme(theme)
    }
    pub fn insert_named_style(
        &mut self,
        name: NamedStyle,
        style: Style,
    ) -> Result<StyleId, ModelError> {
        self.0.insert_named_style(name, style)
    }
    pub fn update_named_style(
        &mut self,
        id: StyleId,
        name: NamedStyle,
        style: Style,
    ) -> Result<(), ModelError> {
        let mut name = name;
        if let Some(old) = self.0.named_style(id)? {
            let inherited = match style.parent {
                Some(parent) => self.0.inherited_paragraph(parent)?.1,
                None => ParagraphFlow::default(),
            };
            name.flow.settle_indents(&old.flow, &inherited);
        }
        self.0.update_named_style(id, name, style)
    }
}
