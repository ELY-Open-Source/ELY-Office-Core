use std::collections::BTreeMap;

use eoc_model::{Model, ObjectId};
use roxmltree::Node;

use super::{Segment, record_font_runs};
use crate::{Error, Result};

fn child<'a, 'i>(node: Node<'a, 'i>, w: &str, name: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|n| n.has_tag_name((w, name)))
}

#[derive(Clone, Copy, Default)]
struct Faces<'a> {
    ascii: Option<&'a str>,
    ansi: Option<&'a str>,
    asian: Option<&'a str>,
    complex: Option<&'a str>,
    hint_asian: bool,
    chinese: bool,
    cs: bool,
    rtl: bool,
}

impl<'a> Faces<'a> {
    fn apply(&mut self, properties: Node<'a, '_>, w: &str) {
        if let Some(fonts) = child(properties, w, "rFonts") {
            for (field, name, theme) in [
                (&mut self.ascii, "ascii", "asciiTheme"),
                (&mut self.ansi, "hAnsi", "hAnsiTheme"),
                (&mut self.asian, "eastAsia", "eastAsiaTheme"),
                (&mut self.complex, "cs", "cstheme"),
            ] {
                if fonts.has_attribute((w, theme))
                    || (name == "cs" && fonts.has_attribute((w, "csTheme")))
                {
                    *field = None;
                } else if let Some(value) = fonts.attribute((w, name)) {
                    *field = Some(value);
                }
            }
            if let Some(hint) = fonts.attribute((w, "hint")) {
                self.hint_asian = hint == "eastAsia";
            }
        }
        if let Some(lang) = child(properties, w, "lang").and_then(|n| n.attribute((w, "eastAsia")))
        {
            self.chinese = matches!(lang, "zh-CN" | "zh-TW");
        }
        for (field, name) in [(&mut self.cs, "cs"), (&mut self.rtl, "rtl")] {
            if let Some(flag) = child(properties, w, name) {
                *field = !matches!(flag.attribute((w, "val")), Some("0" | "false" | "off"));
            }
        }
    }

    fn family(&self, c: char) -> Option<&'a str> {
        if c.is_control() {
            return None;
        }
        if self.cs || self.rtl {
            return self.complex;
        }
        if self.asian == Some("Times New Roman") && self.ascii.is_some() && self.ascii == self.ansi
        {
            return self.ascii;
        }
        match c as u32 {
            0..=0x7f | 0x590..=0x7bf | 0xfb1d..=0xfdff | 0xfe70..=0xfefe => self.ascii,
            0x1100..=0x11ff
            | 0x2f00..=0x2fdf
            | 0x2ff0..=0x319f
            | 0x3200..=0x4dbf
            | 0x4e00..=0x9faf
            | 0xa000..=0xa4cf
            | 0xac00..=0xd7af
            | 0xf900..=0xfaff
            | 0xfe30..=0xfe6f
            | 0xff00..=0xffef
            | 0x10000.. => self.asian,
            0xa1
            | 0xa4
            | 0xa7..=0xa8
            | 0xaa
            | 0xad
            | 0xaf..=0xb4
            | 0xb6..=0xba
            | 0xbc..=0xbf
            | 0xd7
            | 0xf7
            | 0x2b0..=0x4ff
            | 0x2000..=0x27bf
            | 0x2e80..=0x2eff
            | 0xe000..=0xf8ff
            | 0xfb00..=0xfb1c
                if self.hint_asian =>
            {
                self.asian
            }
            0xe0..=0xe1
            | 0xe8..=0xea
            | 0xec..=0xed
            | 0xf2..=0xf3
            | 0xf9..=0xfa
            | 0xfc
            | 0x100..=0x2af
            | 0x1e00..=0x1eff
                if self.hint_asian && self.chinese =>
            {
                self.asian
            }
            0x100..=0x2af if self.hint_asian => None,
            _ => self.ansi,
        }
    }
}

pub(super) struct Styles<'a, 'i> {
    named: BTreeMap<(&'a str, &'a str), Node<'a, 'i>>,
    normal: Option<&'a str>,
    defaults: Faces<'a>,
}

impl<'a, 'i> Styles<'a, 'i> {
    pub(super) fn new(sheet: Option<Node<'a, 'i>>, w: &str) -> Self {
        let mut styles = Self {
            named: BTreeMap::new(),
            normal: None,
            defaults: Faces::default(),
        };
        if let Some(root) = sheet {
            if let Some(properties) = child(root, w, "docDefaults")
                .and_then(|n| child(n, w, "rPrDefault"))
                .and_then(|n| child(n, w, "rPr"))
            {
                styles.defaults.apply(properties, w);
            }
            for node in root.children().filter(|n| n.has_tag_name((w, "style"))) {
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

    fn apply<'s>(
        &'s self,
        w: &str,
        kind: &str,
        name: Option<&str>,
        faces: &mut Faces<'s>,
    ) -> Result<()> {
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
                faces.apply(properties, w);
            }
        }
        Ok(())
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
        let mut paragraph = self.defaults;
        self.apply(w, "paragraph", name.or(self.normal), &mut paragraph)?;
        for group in segments.chunk_by(|a, b| a.node.parent() == b.node.parent()) {
            let run = group[0].node.parent_element().ok_or(Error::InvalidXml)?;
            let mut faces = paragraph;
            if let Some(properties) = child(run, w, "rPr") {
                let style = child(properties, w, "rStyle").and_then(|n| n.attribute((w, "val")));
                self.apply(w, "character", style, &mut faces)?;
                faces.apply(properties, w);
            }
            let bytes = group[0].bytes.start..group[group.len() - 1].bytes.end;
            record_font_runs(model, id, bytes, |c| faces.family(c))?;
        }
        Ok(())
    }
}
