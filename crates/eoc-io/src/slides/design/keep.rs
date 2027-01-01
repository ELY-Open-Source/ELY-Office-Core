//! Settings of a text body that the model does not hold and a rewrite puts back.
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use super::*;

/// Attributes of a run about proofing, bookmarks and glyph placement.
const FLAGS: &[&str] = &[
    "dirty",
    "err",
    "noProof",
    "kumimoji",
    "normalizeH",
    "smtClean",
    "smtId",
    "bmk",
];
const FACE: &[&str] = &["panose", "pitchFamily", "charset"];

#[derive(Default)]
pub(super) struct Kept {
    /// Ranges of the new text with the attributes that their runs had.
    pub runs: Vec<(Range<usize>, String)>,
    /// Attributes by font element and typeface.
    faces: BTreeMap<(&'static str, String), String>,
    /// The mark of the last paragraph, as it was.
    pub ending: String,
}

fn ending<'a, 'i>(body: Node<'a, 'i>, a: &str) -> Result<Option<Node<'a, 'i>>> {
    match xml::children(body)
        .filter(|n| n.has_tag_name((a, "p")))
        .last()
    {
        Some(paragraph) => child(paragraph, a, "endParaRPr"),
        None => Ok(None),
    }
}

/// Whether the mark means the same when its source stands in a new body.
fn portable(mark: Node<'_, '_>, body: Node<'_, '_>, class: Conformance) -> bool {
    let scope = |node: Node<'_, '_>| -> BTreeSet<_> {
        node.namespaces()
            .map(|n| (n.name().map(str::to_owned), n.uri().to_owned()))
            .collect()
    };
    let same = |prefix, uri| {
        mark.lookup_namespace_uri(Some(prefix))
            .is_none_or(|found| found == uri)
    };
    body.parent_element()
        .is_some_and(|parent| scope(parent) == scope(mark))
        && same("a", class.drawing())
        && same("p", class.presentation())
}

fn attributes(node: Node<'_, '_>, names: &[&str]) -> Result<String> {
    let mut out = String::new();
    for attr in node.attributes() {
        if attr.namespace().is_none() && names.contains(&attr.name()) {
            let value = encode::attribute(attr.value())?;
            out.push_str(&format!(r#" {}="{value}""#, attr.name()));
        }
    }
    Ok(out)
}

fn faces(body: Node<'_, '_>, a: &str) -> Result<Option<BTreeMap<(&'static str, String), String>>> {
    let mut found = BTreeMap::new();
    for node in body.descendants() {
        for tag in ["latin", "ea", "cs", "buFont"] {
            if let Some(name) = node.attribute("typeface")
                && node.has_tag_name((a, tag))
            {
                let value = attributes(node, FACE)?;
                let first = found
                    .entry((tag, name.to_owned()))
                    .or_insert_with(|| value.clone());
                if *first != value {
                    return Ok(None);
                }
            }
        }
    }
    Ok(Some(found))
}

/// Whether a rewrite of the body loses nothing.
pub(super) fn safe(body: Node<'_, '_>, class: Conformance) -> Result<bool> {
    let a = class.drawing();
    let mark = ending(body, a)?;
    if mark.is_some_and(|mark| !portable(mark, body, class)) || faces(body, a)?.is_none() {
        return Ok(false);
    }
    let flagged = |node: Node<'_, '_>, name: &str| {
        let holds: &[&str] = match node.tag_name().name() {
            "rPr" | "endParaRPr" => FLAGS,
            "latin" | "ea" | "cs" | "buFont" => FACE,
            _ => &[],
        };
        holds.contains(&name)
    };
    Ok(decode::safe_but(body, class, mark, flagged))
}

/// Where the bytes of the old text are in the new one. Text put into a run belongs to it.
fn moved(old: &str, new: &str, bytes: Range<usize>) -> impl Iterator<Item = Range<usize>> {
    let same = |pairs: &mut dyn Iterator<Item = (char, char)>| -> usize {
        pairs
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum()
    };
    let head = same(&mut old.chars().zip(new.chars()));
    let tail = same(&mut old[head..].chars().rev().zip(new[head..].chars().rev()));
    let (from, to) = (old.len() - tail, new.len() - tail);
    let parts = if (bytes.start < head || bytes.start == 0) && bytes.end >= from {
        [Some(bytes.start..bytes.end - from + to), None]
    } else {
        let before = bytes.start..bytes.end.min(head);
        let after = bytes.start.max(from)..bytes.end;
        [
            (!before.is_empty()).then_some(before),
            (!after.is_empty()).then(|| after.start - from + to..after.end - from + to),
        ]
    };
    parts.into_iter().flatten()
}

impl Kept {
    /// Reads what stands beside the model in a body that `safe` accepts.
    pub fn read(body: Node<'_, '_>, class: Conformance, new: &str) -> Result<Self> {
        let a = class.drawing();
        let old = text(body, a)?;
        let mut stated = Vec::new();
        let mut cursor = 0;
        let mut previous = None;
        for (index, paragraph) in xml::children(body)
            .filter(|n| n.has_tag_name((a, "p")))
            .enumerate()
        {
            if index != 0 {
                stated.push((cursor..cursor + 1, previous));
                cursor += 1;
            }
            previous = child(paragraph, a, "endParaRPr")?;
            for item in xml::children(paragraph) {
                let length = if item.has_tag_name((a, "br")) {
                    1
                } else if item.has_tag_name((a, "r")) {
                    child(item, a, "t")?.map_or(0, |t| {
                        t.children().filter_map(|n| n.text()).map(str::len).sum()
                    })
                } else {
                    0
                };
                if length > 0 {
                    stated.push((cursor..cursor + length, child(item, a, "rPr")?));
                    cursor += length;
                }
            }
        }
        if cursor != old.len() {
            return Err(Error::Unrepresentable);
        }
        let mut runs: Vec<(Range<usize>, String)> = Vec::new();
        for (bytes, props) in stated {
            let value = props
                .map(|n| attributes(n, FLAGS))
                .transpose()?
                .unwrap_or_default();
            if !value.is_empty() {
                runs.extend(moved(&old, new, bytes).map(|range| (range, value.clone())));
            }
        }
        runs.sort_by_key(|(range, _)| range.start);
        runs.dedup_by(|next, last| {
            let joined = last.0.end == next.0.start && last.1 == next.1;
            if joined {
                last.0.end = next.0.end;
            }
            joined
        });
        Ok(Self {
            runs,
            faces: faces(body, a)?.ok_or(Error::Unrepresentable)?,
            ending: ending(body, a)?.map_or_else(String::new, |mark| {
                mark.document().input_text()[mark.range()].to_owned()
            }),
        })
    }

    /// Puts the attributes of its fonts back into markup from `encode`.
    pub fn fonts(&self, mut markup: String) -> Result<String> {
        for ((tag, name), value) in &self.faces {
            if !value.is_empty() {
                let plain = format!(r#"<a:{tag} typeface="{}""#, encode::attribute(name)?);
                markup = markup.replace(&plain, &format!("{plain}{value}"));
            }
        }
        Ok(markup)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_stay_with_their_text_when_it_changes() {
        for (old, new, bytes, found) in [
            ("one two", "one two", 0..3, Some(0..3)),
            // Typing inside a run, at its end and between two runs.
            ("one two", "onXe two", 0..3, Some(0..4)),
            ("one two", "one twoX", 3..7, Some(3..8)),
            ("one two", "oneX two", 0..3, Some(0..4)),
            ("one two", "oneX two", 3..7, Some(4..8)),
            // Replaced in part and in full.
            ("one two", "one six", 3..7, Some(3..7)),
            ("one two", "on", 3..7, None),
            ("abcd", "aXd", 1..3, None),
            ("\u{4e2d}\u{6587}", "\u{4e2d}a\u{6587}", 3..6, Some(4..7)),
        ] {
            assert!(
                moved(old, new, bytes.clone()).eq(found),
                "{old} {new} {bytes:?}"
            );
        }
    }
}
