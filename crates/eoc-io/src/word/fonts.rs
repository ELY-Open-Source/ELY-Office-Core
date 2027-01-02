use std::collections::BTreeMap;

use eoc_model::{Model, ObjectId, WordFonts};
use roxmltree::Node;

use super::{
    Segment,
    theme::{Faces, ThemeFace},
};
use crate::xml::{children, parent};
use crate::{Error, Result};

fn child<'a, 'i>(node: Node<'a, 'i>, w: &str, name: &str) -> Option<Node<'a, 'i>> {
    children(node).find(|n| n.has_tag_name((w, name)))
}

fn declared(faces: &WordFonts) -> bool {
    faces.theme_slots.iter().any(Option::is_some)
        || faces.ascii.is_some()
        || faces.ansi.is_some()
        || faces.asian.is_some()
        || faces.complex.is_some()
        || faces.cs
        || faces.rtl
}

#[derive(Clone, Copy, PartialEq)]
enum Layer {
    Defaults,
    Named,
    /// A character style. Word 16.0.20625 reads no `cs` and `rtl` there.
    Character,
    Direct,
}

fn apply_properties(
    themes: &Faces,
    faces: &mut WordFonts,
    properties: Node<'_, '_>,
    w: &str,
    layer: Layer,
) {
    if let Some(fonts) = child(properties, w, "rFonts") {
        let managed =
            !matches!(layer, Layer::Defaults) && super::properties::common_font(fonts, w).is_some();
        if managed && matches!(layer, Layer::Named | Layer::Character) {
            faces.inherit_missing = true;
        }
        for (slot, (field, name, theme)) in [
            (&mut faces.ascii, "ascii", "asciiTheme"),
            (&mut faces.ansi, "hAnsi", "hAnsiTheme"),
            (&mut faces.asian, "eastAsia", "eastAsiaTheme"),
            (&mut faces.complex, "cs", "cstheme"),
        ]
        .into_iter()
        .enumerate()
        {
            if managed && matches!(layer, Layer::Direct) {
                continue;
            }
            let reference = fonts.attribute((w, theme)).or_else(|| {
                if name == "cs" {
                    fonts.attribute((w, "csTheme"))
                } else {
                    None
                }
            });
            if managed || reference.is_some() || fonts.has_attribute((w, name)) {
                faces.theme_slots[slot] = None;
                *field = None;
                if !managed {
                    match reference.and_then(|k| themes.get(k)) {
                        Some(ThemeFace::Latin(binding)) => faces.theme_slots[slot] = Some(*binding),
                        Some(ThemeFace::Localized(font)) => *field = Some(font.clone()),
                        None if reference.is_none() => {
                            *field = fonts
                                .attribute((w, name))
                                .filter(|s| !s.trim().is_empty())
                                .map(Into::into)
                        }
                        None => {}
                    }
                }
            }
        }
        if let Some(hint) = fonts.attribute((w, "hint")) {
            faces.hint_asian = hint == "eastAsia";
        }
    }
    if let Some(lang) = child(properties, w, "lang").and_then(|n| n.attribute((w, "eastAsia"))) {
        faces.chinese = lang
            .split('-')
            .next()
            .is_some_and(|primary| primary.eq_ignore_ascii_case("zh"));
    }
    let mut own = false;
    if layer != Layer::Character {
        for (field, name) in [(&mut faces.cs, "cs"), (&mut faces.rtl, "rtl")] {
            if let Some(flag) = child(properties, w, name) {
                *field = !matches!(flag.attribute((w, "val")), Some("0" | "false" | "off"));
                own |= *field;
            }
        }
    }
    // The format of a run that is complex by itself holds these values already.
    if layer != Layer::Direct || !own && (faces.cs || faces.rtl) {
        let values = super::properties::complex_values(properties, w);
        if layer == Layer::Defaults {
            faces.look.defaults = values.or(faces.look.defaults);
        } else {
            faces.look.styled = values.or(faces.look.styled);
        }
        faces.look.direct = layer == Layer::Direct;
    }
}

pub(super) struct Styles<'a, 'i> {
    themes: Faces,
    named: BTreeMap<(&'a str, &'a str), Node<'a, 'i>>,
    normal: Option<&'a str>,
    defaults: WordFonts,
}

impl<'a, 'i> Styles<'a, 'i> {
    pub(super) fn new(sheet: Option<Node<'a, 'i>>, w: &str, themes: Faces) -> Self {
        let mut styles = Self {
            themes,
            named: BTreeMap::new(),
            normal: None,
            defaults: WordFonts::default(),
        };
        if let Some(root) = sheet {
            if let Some(properties) = child(root, w, "docDefaults")
                .and_then(|n| child(n, w, "rPrDefault"))
                .and_then(|n| child(n, w, "rPr"))
            {
                apply_properties(
                    &styles.themes,
                    &mut styles.defaults,
                    properties,
                    w,
                    Layer::Defaults,
                );
            }
            for node in children(root).filter(|n| n.has_tag_name((w, "style"))) {
                if let (Some(kind), Some(id)) =
                    (node.attribute((w, "type")), node.attribute((w, "styleId")))
                {
                    styles.named.insert((kind, id), node);
                    if kind == "paragraph"
                        && matches!(node.attribute((w, "default")), Some("1" | "true" | "on"))
                    {
                        styles.normal = Some(id);
                    }
                }
            }
        }
        styles
    }

    fn apply(&self, w: &str, kind: &str, name: Option<&str>, faces: &mut WordFonts) -> Result<()> {
        let mut chain = Vec::new();
        let mut current = name.and_then(|id| self.named.get(&(kind, id)).copied());
        while let Some(style) = current {
            if chain.len() == self.named.len() {
                return Err(Error::InvalidXml);
            }
            chain.push(style);
            current = child(style, w, "basedOn")
                .and_then(|n| n.attribute((w, "val")))
                .and_then(|id| self.named.get(&(kind, id)).copied());
        }
        let character = kind == "character";
        let layer = if character {
            Layer::Character
        } else {
            Layer::Named
        };
        let paragraph = character.then(|| std::mem::take(&mut faces.look.styled));
        for style in chain.into_iter().rev() {
            if let Some(properties) = child(style, w, "rPr") {
                apply_properties(&self.themes, faces, properties, w, layer);
            }
        }
        if let Some(paragraph) = paragraph {
            // Bold in both the paragraph style and the character style is not bold, as with the usual set.
            let base = self.defaults.look.defaults;
            let below = paragraph.or(base);
            let toggle = |own: Option<bool>, below: Option<bool>, base: Option<bool>| {
                own.map(|own| own ^ below.unwrap_or(false) ^ base.unwrap_or(false))
            };
            let mut own = faces.look.styled;
            own.bold = toggle(own.bold, below.bold, base.bold);
            own.italic = toggle(own.italic, below.italic, base.italic);
            faces.look.styled = own.or(paragraph);
        }
        Ok(())
    }

    fn run_fonts(
        &self,
        mut faces: WordFonts,
        run: Node<'_, '_>,
        w: &str,
        layer: Layer,
    ) -> Result<WordFonts> {
        if let Some(properties) = child(run, w, "rPr") {
            let style = child(properties, w, "rStyle").and_then(|n| n.attribute((w, "val")));
            self.apply(w, "character", style, &mut faces)?;
            apply_properties(&self.themes, &mut faces, properties, w, layer);
        }
        Ok(faces)
    }

    pub(super) fn default_asian(&self) -> Option<&str> {
        self.defaults.asian.as_deref()
    }

    /// Fonts of the default paragraph style over the document defaults.
    pub(super) fn default_fonts(&self, w: &str) -> Result<Option<WordFonts>> {
        let mut faces = self.defaults.clone();
        self.apply(w, "paragraph", self.normal, &mut faces)?;
        Ok(declared(&faces).then_some(faces))
    }

    pub(super) fn record(
        &self,
        model: &mut Model,
        id: ObjectId,
        p: Node<'_, '_>,
        segments: &[Segment<'_, '_>],
        w: &str,
    ) -> Result<()> {
        let name = child(p, w, "pPr")
            .and_then(|n| child(n, w, "pStyle"))
            .and_then(|n| n.attribute((w, "val")));
        let mut paragraph = self.defaults.clone();
        self.apply(w, "paragraph", name.or(self.normal), &mut paragraph)?;
        let mark = match child(p, w, "pPr") {
            Some(properties) => self.run_fonts(paragraph.clone(), properties, w, Layer::Direct)?,
            None => paragraph.clone(),
        };
        self.record_runs(model, id, (p, segments), w, paragraph)?;
        if declared(&mark) {
            model.record_mark_fonts(id, mark)?;
        }
        Ok(())
    }

    fn record_runs(
        &self,
        model: &mut Model,
        id: ObjectId,
        (p, segments): (Node<'_, '_>, &[Segment<'_, '_>]),
        w: &str,
        mut paragraph: WordFonts,
    ) -> Result<()> {
        if segments.last().is_none_or(|s| s.bytes.end == 0) {
            let run = match segments.first() {
                Some(first) => Some(parent(first.node).ok_or(Error::InvalidXml)?),
                None => child(p, w, "r"),
            };
            if let Some(run) = run {
                paragraph = self.run_fonts(paragraph, run, w, Layer::Defaults)?;
            }
            if declared(&paragraph) {
                model.record_word_fonts(id, 0..0, paragraph)?;
            }
            return Ok(());
        }
        for group in segments.chunk_by(|a, b| parent(a.node) == parent(b.node)) {
            let bytes = group[0].bytes.start..group[group.len() - 1].bytes.end;
            if bytes.is_empty() {
                continue;
            }
            let run = parent(group[0].node).ok_or(Error::InvalidXml)?;
            let faces = self.run_fonts(paragraph.clone(), run, w, Layer::Direct)?;
            if declared(&faces) {
                model.record_word_fonts(id, bytes, faces)?;
            }
        }
        Ok(())
    }
}
