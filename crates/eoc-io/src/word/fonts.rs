use std::collections::BTreeMap;

use eoc_model::{Model, ObjectId, WordFonts};
use roxmltree::Node;

use super::Segment;
use crate::xml::{children, parent};
use crate::{Error, Result};

fn child<'a, 'i>(node: Node<'a, 'i>, w: &str, name: &str) -> Option<Node<'a, 'i>> {
    children(node).find(|n| n.has_tag_name((w, name)))
}

fn declared(faces: &WordFonts) -> bool {
    faces.ascii.is_some()
        || faces.ansi.is_some()
        || faces.asian.is_some()
        || faces.complex.is_some()
}

enum Layer {
    Defaults,
    Named,
    Direct,
}

fn apply_properties(faces: &mut WordFonts, properties: Node<'_, '_>, w: &str, layer: Layer) {
    if let Some(fonts) = child(properties, w, "rFonts") {
        let managed =
            !matches!(layer, Layer::Defaults) && super::properties::common_font(fonts, w).is_some();
        if managed && matches!(layer, Layer::Named) {
            faces.inherit_missing = true;
        }
        for (field, name, theme) in [
            (&mut faces.ascii, "ascii", "asciiTheme"),
            (&mut faces.ansi, "hAnsi", "hAnsiTheme"),
            (&mut faces.asian, "eastAsia", "eastAsiaTheme"),
            (&mut faces.complex, "cs", "cstheme"),
        ] {
            if managed && matches!(layer, Layer::Direct) {
                continue;
            }
            if managed
                || fonts.has_attribute((w, theme))
                || (name == "cs" && fonts.has_attribute((w, "csTheme")))
            {
                *field = None;
            } else if let Some(value) = fonts.attribute((w, name)) {
                *field = (!value.trim().is_empty()).then(|| value.into());
            }
        }
        if let Some(hint) = fonts.attribute((w, "hint")) {
            faces.hint_asian = hint == "eastAsia";
        }
    }
    if let Some(lang) = child(properties, w, "lang").and_then(|n| n.attribute((w, "eastAsia"))) {
        faces.chinese = matches!(lang, "zh-CN" | "zh-TW");
    }
    for (field, name) in [(&mut faces.cs, "cs"), (&mut faces.rtl, "rtl")] {
        if let Some(flag) = child(properties, w, name) {
            *field = !matches!(flag.attribute((w, "val")), Some("0" | "false" | "off"));
        }
    }
}

pub(super) struct Styles<'a, 'i> {
    named: BTreeMap<(&'a str, &'a str), Node<'a, 'i>>,
    normal: Option<&'a str>,
    defaults: WordFonts,
}

impl<'a, 'i> Styles<'a, 'i> {
    pub(super) fn new(sheet: Option<Node<'a, 'i>>, w: &str) -> Self {
        let mut styles = Self {
            named: BTreeMap::new(),
            normal: None,
            defaults: WordFonts::default(),
        };
        if let Some(root) = sheet {
            if let Some(properties) = child(root, w, "docDefaults")
                .and_then(|n| child(n, w, "rPrDefault"))
                .and_then(|n| child(n, w, "rPr"))
            {
                apply_properties(&mut styles.defaults, properties, w, Layer::Defaults);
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
        for style in chain.into_iter().rev() {
            if let Some(properties) = child(style, w, "rPr") {
                apply_properties(faces, properties, w, Layer::Named);
            }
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
            apply_properties(&mut faces, properties, w, layer);
        }
        Ok(faces)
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
