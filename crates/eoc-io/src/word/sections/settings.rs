mod compatibility;

use std::sync::Arc;

use eoc_model::{
    CharacterSpacingControl, Diagnostic, DiagnosticKind, Location, Model, Section, WordSettings,
};
use roxmltree::{Document, Node};

use super::{flag, measure, on, one, write::attributes};
use crate::opc::{self, Opc};
use crate::word::equations;
use crate::xml::{self, Edits};
use crate::{Error, Parts, Result};

pub(in crate::word) fn source<'a>(book: &Opc<'a>) -> Result<Option<(String, Document<'a>)>> {
    let Some(path) = book.single_related(book.main, "settings")? else {
        return Ok(None);
    };
    let doc = xml::parse(book.xml(&path)?)?;
    if !doc
        .root_element()
        .has_tag_name((book.class.word(), "settings"))
    {
        return Err(Error::InvalidPackage);
    }
    Ok(Some((path, doc)))
}

pub(in crate::word) fn read_settings(
    book: &Opc<'_>,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<()> {
    let Some((path, doc)) = source(book)? else {
        model.set_word_settings(WordSettings::default())?;
        return Ok(());
    };
    let part: Arc<str> = Arc::from(path);
    let root = doc.root_element();
    let w = book.class.word();
    let distance = |name| {
        one(root, w, name)?
            .map(|n| {
                let value = n.attribute((w, "val")).ok_or(Error::InvalidPackage)?;
                measure(Some(value), 0u32)
            })
            .transpose()
    };
    let font_language = one(root, w, "themeFontLang")?;
    if let Some(node) = font_language {
        *remaining = remaining
            .checked_sub(node.range().len())
            .ok_or(Error::Limit)?;
    }
    let language = |attr: &str| {
        font_language
            .and_then(|node| node.attribute((w, attr)))
            .map(str::to_owned)
    };
    let mut unknown = |node: Node<'_, '_>| {
        *remaining = remaining
            .checked_sub(size_of::<Diagnostic>())
            .ok_or(Error::Limit)?;
        model.report(
            DiagnosticKind::UnknownLayoutOption,
            Location::Source {
                part: Arc::clone(&part),
                bytes: node.range(),
                object: None,
            },
        )?;
        Ok::<(), Error>(())
    };
    let mut settings = WordSettings {
        notes: super::notes::read(root, w)?,
        theme_language: language("val"),
        theme_asian_language: language("eastAsia"),
        theme_complex_language: language("bidi"),
        default_tab_stop: distance("defaultTabStop")?,
        auto_hyphenation: one(root, w, "autoHyphenation")?
            .map(|n| on(n.attribute((w, "val")), true))
            .transpose()?,
        hyphenation_zone: distance("hyphenationZone")?,
        borders_leave_out: [
            flag(root, w, "bordersDoNotSurroundHeader")?,
            flag(root, w, "bordersDoNotSurroundFooter")?,
        ],
        ..WordSettings::default()
    };
    let math = crate::math::omml_namespace(book.class);
    if let Some(props) = xml::children(root).find(|n| n.has_tag_name((math, "mathPr"))) {
        let value = |name| {
            let found = xml::children(props).find(|n| n.has_tag_name((math, name)))?;
            found.attribute((math, "val"))
        };
        settings.equation_alignment = value("defJc").and_then(equations::alignment);
        for (margin, name) in settings
            .equation_margins
            .iter_mut()
            .zip(["lMargin", "rMargin"])
        {
            // Word opens a file with a value that is no distance.
            *margin = measure(value(name), 0u32).unwrap_or(0);
        }
        settings.equation_indent = value("wrapIndent").and_then(|v| measure(Some(v), 0u32).ok());
    }
    if let Some(node) = one(root, w, "characterSpacingControl")? {
        settings.character_spacing_control = match node.attribute((w, "val")) {
            Some("doNotCompress") => Some(CharacterSpacingControl::DoNotCompress),
            Some("compressPunctuation") => Some(CharacterSpacingControl::CompressPunctuation),
            Some("compressPunctuationAndJapaneseKana") => {
                Some(CharacterSpacingControl::CompressPunctuationAndJapaneseKana)
            }
            Some(_) => {
                unknown(node)?;
                None
            }
            None => return Err(Error::InvalidPackage),
        };
    }
    if let Some(compat) = one(root, w, "compat")? {
        for node in xml::children(compat).filter(Node::is_element) {
            if !compatibility::read(&mut settings, node, w)? {
                unknown(node)?;
            }
        }
    }
    for name in [
        "noLineBreaksBefore",
        "noLineBreaksAfter",
        "strictFirstAndLastChars",
    ] {
        if let Some(node) = one(root, w, name)? {
            unknown(node)?;
        }
    }
    model.set_word_settings(settings)?;
    Ok(())
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Flags {
    pub mirror: bool,
    pub even: bool,
}

impl Flags {
    pub(super) fn read(book: &Opc<'_>) -> Result<Self> {
        let Some((_, doc)) = source(book)? else {
            return Ok(Self::default());
        };
        let root = doc.root_element();
        let w = book.class.word();
        Ok(Self {
            mirror: flag(root, w, "mirrorMargins")?,
            even: flag(root, w, "evenAndOddHeaders")?,
        })
    }

    pub(super) fn of(section: &Section) -> Self {
        Self {
            mirror: section.page.mirror,
            even: section.different_even,
        }
    }

    pub(super) fn write(self, book: &Opc<'_>, out: &mut Parts) -> Result<()> {
        let w = book.class.word();
        let name = book.single_related(book.main, "settings")?;
        if name.is_none() && self == Self::default() {
            return Ok(());
        }
        let blank = format!(r#"<w:settings xmlns:w="{w}"/>"#);
        let text = match &name {
            Some(path) => out.text(path)?,
            None => &blank,
        };
        let doc = xml::parse(text)?;
        let root = doc.root_element();
        let mut edits = Edits::default();
        let mut tail = String::new();
        for (key, value) in [
            ("mirrorMargins", self.mirror),
            ("evenAndOddHeaders", self.even),
        ] {
            if flag(root, w, key)? == value {
                continue;
            }
            if let Some(node) = one(root, w, key)? {
                if node.parent_element() != Some(root) {
                    return Err(Error::Unrepresentable);
                }
                attributes(
                    node,
                    w,
                    &[("val", Some(u8::from(value).to_string()))],
                    &mut edits,
                )?;
                continue;
            }
            let child = format!(r#"<w:{key} xmlns:w="{w}"/>"#);
            if let Some(next) = following(root, w, key) {
                let at = next.range().start;
                edits.replace(at..at, child);
            } else {
                tail.push_str(&child);
            }
        }
        if !tail.is_empty() {
            edits.append(root, tail)?;
        }
        let xml = edits.apply(text)?;
        if let Some(path) = name {
            if xml != text {
                out.set(&path, xml)?;
            }
        } else {
            opc::attach_word_xml(book, out, "settings", xml)?;
        }
        Ok(())
    }
}

// CT_Settings orders both switches among existing settings, including protection and compatibility.
fn following<'a, 'i>(root: Node<'a, 'i>, w: &str, key: &str) -> Option<Node<'a, 'i>> {
    const PREFIX: &[&str] = &[
        "writeProtection",
        "view",
        "zoom",
        "removePersonalInformation",
        "removeDateAndTime",
        "doNotDisplayPageBoundaries",
        "displayBackgroundShape",
        "printPostScriptOverText",
        "printFractionalCharacterWidth",
        "printFormsData",
        "embedTrueTypeFonts",
        "embedSystemFonts",
        "saveSubsetFonts",
        "saveFormsData",
    ];
    const MIDDLE: &[&str] = &[
        "mirrorMargins",
        "alignBordersAndEdges",
        "bordersDoNotSurroundHeader",
        "bordersDoNotSurroundFooter",
        "gutterAtTop",
        "hideSpellingErrors",
        "hideGrammaticalErrors",
        "activeWritingStyle",
        "proofState",
        "formsDesign",
        "attachedTemplate",
        "linkStyles",
        "stylePaneFormatFilter",
        "stylePaneSortMethod",
        "documentType",
        "mailMerge",
        "revisionView",
        "trackRevisions",
        "doNotTrackMoves",
        "doNotTrackFormatting",
        "documentProtection",
        "autoFormatOverride",
        "styleLockTheme",
        "styleLockQFSet",
        "defaultTabStop",
        "autoHyphenation",
        "consecutiveHyphenLimit",
        "hyphenationZone",
        "doNotHyphenateCaps",
        "showEnvelope",
        "summaryLength",
        "clickAndTypeStyle",
        "defaultTableStyle",
    ];
    root.children().find(|child| {
        let tag = child.tag_name();
        tag.namespace() == Some(w)
            && !PREFIX.contains(&tag.name())
            && (key == "mirrorMargins" || !MIDDLE.contains(&tag.name()))
    })
}
