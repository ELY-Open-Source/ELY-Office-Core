use std::collections::{BTreeMap, BTreeSet};

use roxmltree::Node;

use super::{Opc, TYPES, declaration, relationship};
use crate::xml::{children, parse};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

#[cfg(test)]
mod tests;

const FONT_TABLE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml";
const FONT: &str = "application/x-font-ttf";
const EMPTY_KEY: &str = "00000000-0000-0000-0000-000000000000";

/// What a file says about a font it names, in the numbers of Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontEntry {
    pub name: String,
    pub charset: Option<u8>,
    /// 1 roman, 2 swiss, 3 modern, 4 script, 5 decorative.
    pub family: Option<u8>,
}

fn type_of<'a>(types: Node<'a, '_>, name: &str) -> Result<&'a str> {
    declaration(types, name)?
        .attribute("ContentType")
        .ok_or(Error::InvalidPackage)
}

/// Whether the package can declare embedded fonts, without parsing its main part.
pub(crate) fn possible(parts: &Parts, app: DocumentApp) -> Result<bool> {
    Ok(match app {
        DocumentApp::Doc => relationship::read(parts)?
            .values()
            .flat_map(BTreeMap::values)
            .any(|link| link.kind.ends_with("/fontTable")),
        DocumentApp::Show => true,
        DocumentApp::Table => false,
    })
}

impl<'a> Opc<'a> {
    /// The fonts that the file describes. A value that is no number says nothing about the font.
    pub(crate) fn font_entries(&self) -> Result<Vec<FontEntry>> {
        match self.input.app() {
            DocumentApp::Doc => self.word_entries(),
            DocumentApp::Table => self.sheet_entries(),
            DocumentApp::Show => self.slide_entries(),
        }
    }

    fn word_entries(&self) -> Result<Vec<FontEntry>> {
        let Some(table) = self.single_related(self.main, "fontTable")? else {
            return Ok(Vec::new());
        };
        let xml = parse(self.xml(&table)?)?;
        let w = self.class.word();
        let value = |font: Node<'_, 'a>, tag| -> Option<String> {
            let node = children(font).find(|n| n.has_tag_name((w, tag)))?;
            node.attribute((w, "val")).map(str::to_owned)
        };
        let fonts = children(xml.root_element()).filter(|n| n.has_tag_name((w, "font")));
        Ok(fonts
            .filter_map(|font| {
                Some(FontEntry {
                    name: font.attribute((w, "name"))?.to_owned(),
                    charset: value(font, "charset").and_then(|v| u8::from_str_radix(&v, 16).ok()),
                    family: value(font, "family").and_then(|v| {
                        let names = ["roman", "swiss", "modern", "script", "decorative"];
                        let at = names.iter().position(|name| *name == v)?;
                        Some(at as u8 + 1)
                    }),
                })
            })
            .collect())
    }

    fn sheet_entries(&self) -> Result<Vec<FontEntry>> {
        let Some(styles) = self.single_related(self.main, "styles")? else {
            return Ok(Vec::new());
        };
        let xml = parse(self.xml(&styles)?)?;
        let s = self.class.sheet();
        let value = |font: Node<'_, 'a>, tag| -> Option<String> {
            let node = children(font).find(|n| n.has_tag_name((s, tag)))?;
            node.attribute("val").map(str::to_owned)
        };
        let fonts = xml.descendants().filter(|n| n.has_tag_name((s, "font")));
        Ok(fonts
            .filter_map(|font| {
                Some(FontEntry {
                    name: value(font, "name")?,
                    charset: value(font, "charset").and_then(|v| v.parse().ok()),
                    family: value(font, "family").and_then(|v| v.parse().ok()),
                })
            })
            .collect())
    }

    /// PowerPoint describes a font wherever it names it, and only the character set counts there.
    fn slide_entries(&self) -> Result<Vec<FontEntry>> {
        let a = self.class.drawing();
        let mut entries: Vec<FontEntry> = Vec::new();
        for part in self.parts.names().filter(|name| name.ends_with(".xml")) {
            let marked = self.parts.peek(part, |bytes| {
                bytes.windows(9).any(|window| window == b" charset=")
            })?;
            if !marked {
                continue;
            }
            let xml = parse(self.xml(part)?)?;
            for font in xml.descendants() {
                let tags = ["latin", "ea", "cs", "sym", "buFont", "font"];
                if !tags.iter().any(|&tag| font.has_tag_name((a, tag))) {
                    continue;
                }
                let charset = font.attribute("charset").and_then(|v| v.parse::<i8>().ok());
                let (Some(name), Some(charset)) = (font.attribute("typeface"), charset) else {
                    continue;
                };
                let entry = FontEntry {
                    name: name.to_owned(),
                    charset: Some(charset.cast_unsigned()),
                    family: None,
                };
                if !entries.contains(&entry) {
                    entries.push(entry);
                }
            }
        }
        Ok(entries)
    }

    /// Names only. PowerPoint stores the files in an encoding that is not supported.
    pub(crate) fn embedded_families(&self) -> Result<BTreeSet<String>> {
        let p = self.class.presentation();
        let doc = parse(self.xml(self.main)?)?;
        Ok(doc
            .descendants()
            .filter(|n| n.has_tag_name((p, "embeddedFont")))
            .flat_map(children)
            .filter(|n| n.has_tag_name((p, "font")))
            .filter_map(|n| n.attribute("typeface"))
            .map(str::to_owned)
            .collect())
    }

    pub(crate) fn embedded_fonts(&self) -> Result<Vec<(String, &'a [u8])>> {
        let table;
        let (from, ns, tag, styles) = match self.input.app() {
            DocumentApp::Doc => {
                let Some(name) = self.single_related(self.main, "fontTable")? else {
                    return Ok(Vec::new());
                };
                table = name;
                (
                    table.as_str(),
                    self.class.word(),
                    "font",
                    [
                        "embedRegular",
                        "embedBold",
                        "embedItalic",
                        "embedBoldItalic",
                    ],
                )
            }
            DocumentApp::Show => (
                self.main,
                self.class.presentation(),
                "embeddedFont",
                ["regular", "bold", "italic", "boldItalic"],
            ),
            DocumentApp::Table => return Ok(Vec::new()),
        };
        let xml = parse(self.xml(from)?)?;
        let root = xml.root_element();
        let declarations = parse(self.xml(TYPES)?)?;
        let types = declarations.root_element();
        let word = self.input.app() == DocumentApp::Doc;
        let list = if word {
            if !root.has_tag_name((ns, "fonts")) || type_of(types, from)? != FONT_TABLE {
                return Err(Error::InvalidPackage);
            }
            root
        } else {
            let mut lists = children(root).filter(|n| n.has_tag_name((ns, "embeddedFontLst")));
            let Some(list) = lists.next() else {
                return Ok(Vec::new());
            };
            if lists.next().is_some() {
                return Err(Error::InvalidPackage);
            }
            list
        };
        let mut result = Vec::new();
        let mut remaining = MAX_EXPANDED_BYTES;
        let mut paths = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for face in children(list).filter(|n| n.has_tag_name((ns, tag))) {
            let family = if word {
                face.attribute((ns, "name"))
            } else {
                let mut names = children(face).filter(|n| n.has_tag_name((ns, "font")));
                let name = names.next().ok_or(Error::InvalidPackage)?;
                if names.next().is_some() {
                    return Err(Error::InvalidPackage);
                }
                name.attribute("typeface")
            };
            let mut used = [false; 4];
            for slot in children(face) {
                let Some(i) = styles
                    .iter()
                    .position(|&style| slot.has_tag_name((ns, style)))
                else {
                    continue;
                };
                if std::mem::replace(&mut used[i], true) {
                    return Err(Error::InvalidPackage);
                }
                let family = family
                    .filter(|s| !s.trim().is_empty() && !s.contains(char::is_control))
                    .ok_or(Error::InvalidPackage)?;
                if word
                    && let Some(key) = slot.attribute((ns, "fontKey"))
                    && key != EMPTY_KEY
                    && key.strip_prefix('{').and_then(|s| s.strip_suffix('}')) != Some(EMPTY_KEY)
                {
                    return Err(Error::Unsupported);
                }
                let id = slot
                    .attribute((self.class.rel(), "id"))
                    .ok_or(Error::InvalidPackage)?;
                let path = self.related(from, id, "font")?;
                let data = if let Some(&data) = paths.get(&path) {
                    data
                } else {
                    if type_of(types, &path)? != FONT {
                        return Err(Error::Unsupported);
                    }
                    let data = self.parts.font_bytes(&path)?;
                    paths.insert(path.clone(), data);
                    data
                };
                if seen.insert((path, family)) {
                    remaining = remaining
                        .checked_sub(family.len())
                        .and_then(|v| v.checked_sub(data.len()))
                        .ok_or(Error::Limit)?;
                    result.push((family.to_owned(), data));
                }
            }
        }
        Ok(result)
    }
}
