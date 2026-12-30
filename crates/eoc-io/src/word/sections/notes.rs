//! ISO/IEC 29500-1 §17.11 and [MS-DOCX] §2.5.1.8.
use eoc_model::{
    EndnotePosition, FootnotePosition, NoteNumbering, NoteRestart, NoteSettings, NumberFormat,
};
use roxmltree::Node;

use super::write::{Patch, attributes};
use super::{flag, one, page};
use crate::xml::Edits;
use crate::{Error, Result};

const W15: &str = "http://schemas.microsoft.com/office/word/2012/wordml";
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const KEYS: [&str; 4] = ["pos", "numFmt", "numStart", "numRestart"];

pub(in crate::word) fn footnote_columns(node: Node<'_, '_>, w: &str) -> bool {
    node.has_tag_name((W15, "footnoteColumns"))
        && node.children().all(super::super::whitespace)
        && crate::xml::parent(node).is_some_and(|section| {
            section.has_tag_name((w, "sectPr"))
                && crate::xml::parent(section).is_some_and(|parent| {
                    parent.has_tag_name((w, "pPr")) || parent.has_tag_name((w, "body"))
                })
        })
}

fn value<'a>(node: Node<'a, '_>, w: &str, key: &str) -> Result<Option<&'a str>> {
    one(node, w, key)?
        .map(|n| n.attribute((w, "val")).ok_or(Error::InvalidPackage))
        .transpose()
}

fn numbering(node: Node<'_, '_>, w: &str) -> Result<NoteNumbering> {
    let format = match value(node, w, "numFmt")? {
        None => None,
        Some("decimal") => Some(NumberFormat::Decimal),
        Some("upperRoman") => Some(NumberFormat::UpperRoman),
        Some("lowerRoman") => Some(NumberFormat::LowerRoman),
        Some("upperLetter") => Some(NumberFormat::UpperLetter),
        Some("lowerLetter") => Some(NumberFormat::LowerLetter),
        Some(_) => return Err(Error::Unsupported),
    };
    let start = value(node, w, "numStart")?
        .map(|raw| raw.trim_ascii().parse().map_err(|_| Error::InvalidPackage))
        .transpose()?;
    let restart = match value(node, w, "numRestart")? {
        None => None,
        Some("continuous") => Some(NoteRestart::Continuous),
        Some("eachSect") => Some(NoteRestart::EachSection),
        Some("eachPage") => Some(NoteRestart::EachPage),
        Some(_) => return Err(Error::Unsupported),
    };
    Ok(NoteNumbering {
        format,
        start,
        restart,
    })
}

pub(super) fn read(node: Node<'_, '_>, w: &str) -> Result<NoteSettings> {
    let mut notes = NoteSettings {
        suppress_endnotes: flag(node, w, "noEndnote")?,
        ..NoteSettings::default()
    };
    if let Some(foot) = one(node, w, "footnotePr")? {
        notes.footnotes = numbering(foot, w)?;
        notes.footnote_position = match value(foot, w, "pos")? {
            None => None,
            Some("pageBottom") => Some(FootnotePosition::PageBottom),
            Some("beneathText") => Some(FootnotePosition::BeneathText),
            Some("sectEnd") => Some(FootnotePosition::SectionEnd),
            Some("docEnd") => Some(FootnotePosition::DocumentEnd),
            Some(_) => return Err(Error::Unsupported),
        };
    }
    if let Some(end) = one(node, w, "endnotePr")? {
        notes.endnotes = numbering(end, w)?;
        notes.endnote_position = match value(end, w, "pos")? {
            None => None,
            Some("sectEnd") => Some(EndnotePosition::SectionEnd),
            Some("docEnd") => Some(EndnotePosition::DocumentEnd),
            Some(_) => return Err(Error::Unsupported),
        };
    }
    if let Some(extension) = one(node, W15, "footnoteColumns")? {
        let columns = match (
            extension.attribute((w, "val")),
            extension.attribute((W15, "val")),
        ) {
            (Some(raw), None) | (None, Some(raw)) => raw,
            _ => return Err(Error::InvalidPackage),
        };
        notes.footnote_columns = Some(
            columns
                .trim_ascii()
                .parse()
                .map_err(|_| Error::InvalidPackage)?,
        );
    }
    Ok(notes)
}

fn fields(pos: Option<&str>, numbering: NoteNumbering) -> [Option<String>; 4] {
    [
        pos.map(str::to_owned),
        numbering.format.map(|n| page::format_name(n).to_owned()),
        numbering.start.map(|n| n.to_string()),
        numbering.restart.map(|value| {
            match value {
                NoteRestart::Continuous => "continuous",
                NoteRestart::EachSection => "eachSect",
                NoteRestart::EachPage => "eachPage",
            }
            .to_owned()
        }),
    ]
}

fn remove(edits: &mut Edits, node: Node<'_, '_>, w: &str) -> Result<()> {
    if node.children().any(|n| !super::super::whitespace(n))
        || node.attributes().any(|a| {
            !(a.namespace() == Some(w) && a.name() == "val"
                || node.has_tag_name((W15, "footnoteColumns"))
                    && a.namespace() == Some(MC)
                    && a.name() == "Ignorable"
                    && a.value() == "w15")
        })
    {
        return Err(Error::Unrepresentable);
    }
    edits.replace(node.range(), String::new());
    Ok(())
}

fn group(
    patch: &mut Patch<'_, '_>,
    key: &str,
    old: [Option<String>; 4],
    new: [Option<String>; 4],
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let w = patch.w;
    if let Some(node) = one(patch.node, w, key)? {
        if node.parent_element() != Some(patch.node) {
            return Err(Error::Unrepresentable);
        }
        return update(node, w, &mut patch.edits, old, new);
    }
    let mut body = String::new();
    for (name, value) in KEYS.into_iter().zip(new) {
        if let Some(value) = value {
            body.push_str(&format!(r#"<w:{name} w:val="{value}"/>"#));
        }
    }
    patch.insert(key, format!(r#"<w:{key} xmlns:w="{w}">{body}</w:{key}>"#))
}

fn update(
    node: Node<'_, '_>,
    w: &str,
    edits: &mut Edits,
    old: [Option<String>; 4],
    new: [Option<String>; 4],
) -> Result<()> {
    let mut tail = String::new();
    for (index, &name) in KEYS.iter().enumerate() {
        if old[index] == new[index] {
            continue;
        }
        if let Some(child) = one(node, w, name)? {
            if child.parent_element() != Some(node) {
                return Err(Error::Unrepresentable);
            }
            if new[index].is_some() {
                attributes(child, w, &[("val", new[index].clone())], edits)?;
            } else {
                remove(edits, child, w)?;
            }
        } else if let Some(value) = &new[index] {
            let xml = format!(r#"<w:{name} xmlns:w="{w}" w:val="{value}"/>"#);
            if let Some(next) = node.children().find(|n| {
                let tag = n.tag_name();
                tag.namespace() == Some(w)
                    && (KEYS[index + 1..].contains(&tag.name())
                        || matches!(tag.name(), "footnote" | "endnote"))
            }) {
                let at = next.range().start;
                edits.replace(at..at, xml);
            } else {
                tail.push_str(&xml);
            }
        }
    }
    if !tail.is_empty() {
        edits.append(node, tail)?;
    }
    Ok(())
}

pub(super) fn write(patch: &mut Patch<'_, '_>, old: NoteSettings, new: NoteSettings) -> Result<()> {
    let foot = |s: NoteSettings| {
        fields(
            s.footnote_position.map(|pos| match pos {
                FootnotePosition::PageBottom => "pageBottom",
                FootnotePosition::BeneathText => "beneathText",
                FootnotePosition::SectionEnd => "sectEnd",
                FootnotePosition::DocumentEnd => "docEnd",
            }),
            s.footnotes,
        )
    };
    let end = |s: NoteSettings| {
        fields(
            s.endnote_position.map(|pos| match pos {
                EndnotePosition::SectionEnd => "sectEnd",
                EndnotePosition::DocumentEnd => "docEnd",
            }),
            s.endnotes,
        )
    };
    group(patch, "footnotePr", foot(old), foot(new))?;
    group(patch, "endnotePr", end(old), end(new))
}

pub(super) fn trailing(
    patch: &mut Patch<'_, '_>,
    old: NoteSettings,
    new: NoteSettings,
) -> Result<()> {
    let w = patch.w;
    if old.suppress_endnotes != new.suppress_endnotes {
        let value = u8::from(new.suppress_endnotes).to_string();
        if let Some(node) = one(patch.node, w, "noEndnote")? {
            if node.parent_element() != Some(patch.node) {
                return Err(Error::Unrepresentable);
            }
            attributes(node, w, &[("val", Some(value))], &mut patch.edits)?;
        } else {
            patch.insert(
                "noEndnote",
                format!(r#"<w:noEndnote xmlns:w="{w}" w:val="{value}"/>"#),
            )?;
        }
    }
    if old.footnote_columns != new.footnote_columns {
        if let Some(node) = one(patch.node, W15, "footnoteColumns")? {
            if node.parent_element() != Some(patch.node) {
                return Err(Error::Unrepresentable);
            }
            let ns = if node.has_attribute((W15, "val")) {
                W15
            } else {
                w
            };
            if let Some(count) = new.footnote_columns {
                attributes(
                    node,
                    ns,
                    &[("val", Some(count.to_string()))],
                    &mut patch.edits,
                )?;
            } else {
                remove(&mut patch.edits, node, ns)?;
            }
        } else if let Some(count) = new.footnote_columns {
            patch.insert("noEndnote", format!(
                r#"<w15:footnoteColumns xmlns:w15="{W15}" xmlns:mc="{MC}" mc:Ignorable="w15" xmlns:w="{w}" w:val="{count}"/>"#,
            ))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Conformance, xml};

    fn parse(source: &str, w: &str) -> Result<NoteSettings> {
        read(xml::parse(source)?.root_element(), w)
    }

    #[test]
    fn patching_one_note_group_keeps_foreign_bytes_and_cannot_delete_unknown_attributes()
    -> Result<()> {
        let w = Conformance::Strict.word();
        let source = format!(
            r#"<x:sectPr xmlns:x="{w}" xmlns:z="urn:eoc"><x:footnotePr><x:numStart z:key='A' x:val='3'/><x:numRestart x:val='continuous'/><z:p/></x:footnotePr></x:sectPr>"#
        );
        let doc = xml::parse(&source)?;
        let root = doc.root_element();
        let parent = one(root, w, "footnotePr")?.unwrap();
        let before = fields(None, read(root, w)?.footnotes);
        let mut edits = Edits::default();
        let updated = NoteNumbering {
            start: Some(5),
            format: Some(NumberFormat::UpperRoman),
            restart: None,
        };
        update(
            parent,
            w,
            &mut edits,
            before.clone(),
            fields(Some("beneathText"), updated),
        )?;
        let output = edits.apply(&source)?;
        assert!(output.contains("<x:numStart z:key='A' x:val='5'/><z:p/>"));
        assert!(output.find("<w:pos ").unwrap() < output.find("<w:numFmt ").unwrap());
        assert!(output.find("<w:numFmt ").unwrap() < output.find("<x:numStart ").unwrap());
        assert_eq!(parse(&output, w)?.footnotes, updated);
        assert_eq!(
            update(
                parent,
                w,
                &mut Edits::default(),
                before,
                fields(None, NoteNumbering::default())
            ),
            Err(Error::Unrepresentable)
        );
        Ok(())
    }

    #[test]
    fn note_properties_inherit_individually_and_custom_note_references_stay_out_of_numbering()
    -> Result<()> {
        for class in [Conformance::Strict, Conformance::Transitional] {
            let w = class.word();
            let doc = parse(
                &format!(
                    r#"<w:settings xmlns:w="{w}"><w:footnotePr><w:pos w:val="beneathText"/><w:numFmt w:val="lowerLetter"/><w:numStart w:val="4"/><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr><w:endnotePr><w:numFmt w:val="lowerRoman"/><w:numRestart w:val="eachSect"/></w:endnotePr></w:settings>"#
                ),
                w,
            )?;
            let current = parse(
                &format!(
                    r#"<x:sectPr xmlns:x="{w}" xmlns:w15="{W15}"><x:footnotePr><x:numStart x:val="7"/><x:numRestart x:val="eachPage"/></x:footnotePr><x:endnotePr><x:pos x:val="sectEnd"/></x:endnotePr><x:noEndnote/><w15:footnoteColumns x:val="1"/></x:sectPr>"#
                ),
                w,
            )?;
            assert!(current.footnotes.format.is_none());
            let merged = current.inherit(doc);
            assert_eq!(merged.footnote_columns, Some(1));
            assert_eq!(
                merged.footnote_position,
                Some(FootnotePosition::BeneathText)
            );
            assert_eq!(
                merged.footnotes,
                NoteNumbering {
                    format: Some(NumberFormat::LowerLetter),
                    start: Some(7),
                    restart: Some(NoteRestart::EachPage),
                }
            );
            assert_eq!(merged.endnote_position, Some(EndnotePosition::SectionEnd));
            assert_eq!(merged.endnotes.format, Some(NumberFormat::LowerRoman));
            assert_eq!(merged.endnotes.restart, Some(NoteRestart::EachSection));
            assert!(merged.suppress_endnotes);
        }
        Ok(())
    }

    #[test]
    fn malformed_or_unrepresentable_properties_cannot_select_invented_defaults() {
        let w = Conformance::Strict.word();
        for (xml, expected) in [
            ("<w:footnotePr/><w:footnotePr/>", Error::InvalidPackage),
            (
                "<w:footnotePr><w:numStart/></w:footnotePr>",
                Error::InvalidPackage,
            ),
            (
                "<w:footnotePr><w:numStart w:val='-1'/></w:footnotePr>",
                Error::InvalidPackage,
            ),
            (
                "<w:footnotePr><w:numFmt w:val='custom'/></w:footnotePr>",
                Error::Unsupported,
            ),
            (
                "<w:endnotePr><w:pos w:val='pageBottom'/></w:endnotePr>",
                Error::Unsupported,
            ),
            (
                "<w:endnotePr><w:numRestart w:val='0'/></w:endnotePr>",
                Error::Unsupported,
            ),
            (
                "<w15:footnoteColumns w:val='1' w15:val='2'/>",
                Error::InvalidPackage,
            ),
        ] {
            let source = format!(r#"<w:sectPr xmlns:w="{w}" xmlns:w15="{W15}">{xml}</w:sectPr>"#);
            assert_eq!(parse(&source, w), Err(expected));
        }
    }
}
