use std::num::NonZeroU32;

use crate::{Model, ModelError, NEXT_ID, Object, StyleId, allocate};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub parent: Option<StyleId>,
    pub format: Format,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Format {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub font_family: Option<String>,
    pub font_size_hundredths_pt: Option<NonZeroU32>,
    pub color_rgb: Option<[u8; 3]>,
}

impl Model {
    pub fn insert_style(&mut self, style: Style) -> Result<StyleId, ModelError> {
        if let Some(parent) = style.parent {
            self.style(parent)?;
        }
        let id = StyleId(allocate(&NEXT_ID)?);
        self.styles.insert(id, style);
        Ok(id)
    }

    pub fn update_style(&mut self, id: StyleId, style: Style) -> Result<(), ModelError> {
        if self.style(id)? == &style {
            return Ok(());
        }
        let mut ancestor = style.parent;
        while let Some(parent) = ancestor {
            if parent == id {
                return Err(ModelError::StyleCycle(id));
            }
            ancestor = self.style(parent)?.parent;
        }
        self.styles.insert(id, style);
        Ok(())
    }

    pub fn remove_style(&mut self, id: StyleId) -> Result<(), ModelError> {
        let referenced = self.objects.values().any(|entry| {
            entry.style == Some(id)
                || matches!(entry.object.as_ref(), Object::Table(table)
                if table.cells().any(|(_, cell)| cell.style == Some(id)))
        });
        if referenced || self.styles.values().any(|style| style.parent == Some(id)) {
            return Err(ModelError::StyleInUse(id));
        }
        self.styles
            .remove(&id)
            .map(|_| ())
            .ok_or(ModelError::MissingStyle(id))
    }

    pub fn has_styles(&self) -> bool {
        !self.styles.is_empty()
    }

    pub fn style(&self, id: StyleId) -> Result<&Style, ModelError> {
        self.styles.get(&id).ok_or(ModelError::MissingStyle(id))
    }

    pub fn resolve_style(&self, id: StyleId) -> Result<Format, ModelError> {
        let mut resolved = Format::default();
        let mut current = Some(id);
        while let Some(next) = current {
            let style = self.style(next)?;
            let format = &style.format;
            resolved.bold = resolved.bold.or(format.bold);
            resolved.italic = resolved.italic.or(format.italic);
            if resolved.font_family.is_none() {
                resolved.font_family.clone_from(&format.font_family);
            }
            resolved.font_size_hundredths_pt = resolved
                .font_size_hundredths_pt
                .or(format.font_size_hundredths_pt);
            resolved.color_rgb = resolved.color_rgb.or(format.color_rgb);
            current = style.parent;
        }
        Ok(resolved)
    }
}
