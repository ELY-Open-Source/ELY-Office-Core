use std::collections::BTreeMap;

use roxmltree::Node;

use super::Opc;
use crate::xml::{children, parent, parse, selected};
use crate::{Error, Parts, Result};

const COMMENTS: &str = "http://schemas.microsoft.com/office/2018/10/relationships/comments";
const COMMAND: &str = "http://schemas.microsoft.com/office/drawing/2013/main/command";

fn shape_ids<'a>(root: Node<'a, '_>, p: &str) -> Result<BTreeMap<u32, (&'a str, Option<&'a str>)>> {
    let mut shapes = BTreeMap::new();
    let xml = root.document().input_text();
    for n in root
        .descendants()
        .filter(|n| n.has_tag_name((p, "cNvPr")) && selected(*n))
    {
        let id = n
            .attribute("id")
            .ok_or(Error::Unrepresentable)?
            .trim()
            .parse::<u32>()
            .map_err(|_| Error::Unrepresentable)?;
        let shape = parent(n).and_then(parent).ok_or(Error::Unrepresentable)?;
        let content = children(shape)
            .find(|e| e.has_tag_name((p, "txBody")))
            .map(|e| &xml[e.range()]);
        if shapes.insert(id, (&xml[n.range()], content)).is_some() {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(shapes)
}

fn check_comments(p: &str, before: &str, after: &str, comments: &str) -> Result<()> {
    let refs = parse(comments)?;
    let old_doc = parse(before)?;
    let new_doc = parse(after)?;
    let old = shape_ids(old_doc.root_element(), p)?;
    let new = shape_ids(new_doc.root_element(), p)?;
    for item in refs
        .descendants()
        .filter(|n| n.tag_name().namespace() == Some(COMMAND))
    {
        if !matches!(
            item.tag_name().name(),
            "spMk" | "grpSpMk" | "graphicFrameMk" | "cxnSpMk" | "picMk" | "inkMk"
        ) {
            continue;
        }
        let id = item
            .attribute("id")
            .ok_or(Error::Unrepresentable)?
            .trim()
            .parse::<u32>()
            .map_err(|_| Error::Unrepresentable)?;
        let text_range = item
            .ancestors()
            .any(|n| n.has_tag_name((COMMAND, "txMkLst")));
        match (old.get(&id), new.get(&id)) {
            (Some((previous, text)), Some((current, changed)))
                if previous == current && (!text_range || text == changed) => {}
            (None, None) => {}
            _ => return Err(Error::Unrepresentable),
        }
    }
    Ok(())
}

pub(super) fn check(book: &Opc<'_>, out: &Parts) -> Result<()> {
    for (from, links) in &book.links {
        if from.is_empty() || book.parts.unchanged(out, from) || from == super::TYPES {
            continue;
        }
        for link in links.values().filter(|link| link.kind == COMMENTS) {
            let path = link.internal(from, book.parts)?;
            if !book.parts.unchanged(out, &path) {
                return Err(Error::Unrepresentable);
            }
            check_comments(
                book.class.presentation(),
                book.xml(from)?,
                out.text(from)?,
                book.xml(&path)?,
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Conformance;

    #[test]
    fn comment_target_survives_reordering_but_cannot_be_reassigned() -> Result<()> {
        let p = Conformance::Strict.presentation();
        let first = r#"<sp><nvSpPr><cNvPr id="2" name="a"/></nvSpPr><txBody>A</txBody></sp>"#;
        let second = r#"<sp><nvSpPr><cNvPr id="3" name="b"/></nvSpPr><txBody>B</txBody></sp>"#;
        let slide = |a: &str, b: &str| format!(r#"<spTree xmlns="{p}">{a}{b}</spTree>"#);
        let old = slide(first, second);
        let marker = |list: &str| {
            format!(r#"<ac:{list} xmlns:ac="{COMMAND}"><ac:spMk id="2"/></ac:{list}>"#)
        };
        for kind in ["deMkLst", "txMkLst"] {
            let refs = marker(kind);
            check_comments(p, &old, &slide(second, first), &refs)?;
            check_comments(p, &old, &old.replace(">B<", ">C<"), &refs)?;
            assert_eq!(
                check_comments(p, &old, &slide("", second), &refs),
                Err(Error::Unrepresentable)
            );
            assert_eq!(
                check_comments(p, &old, &old.replace("name=\"a\"", "name=\"x\""), &refs),
                Err(Error::Unrepresentable)
            );
        }
        let edited = old.replace(">A<", ">C<");
        check_comments(p, &old, &edited, &marker("deMkLst"))?;
        assert_eq!(
            check_comments(p, &old, &edited, &marker("txMkLst")),
            Err(Error::Unrepresentable)
        );
        Ok(())
    }
}
