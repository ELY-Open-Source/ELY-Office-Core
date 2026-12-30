use eoc_model::Section;
use roxmltree::Node;

use super::{flag, one, write::attributes};
use crate::opc::{self, Opc};
use crate::xml::{self, Edits};
use crate::{Error, Parts, Result};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Flags {
    pub mirror: bool,
    pub even: bool,
}

impl Flags {
    pub(super) fn read(book: &Opc<'_>) -> Result<Self> {
        let Some(path) = book.single_related(book.main, "settings")? else {
            return Ok(Self::default());
        };
        let doc = xml::parse(book.xml(&path)?)?;
        let root = doc.root_element();
        let w = book.class.word();
        if !root.has_tag_name((w, "settings")) {
            return Err(Error::InvalidPackage);
        }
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
