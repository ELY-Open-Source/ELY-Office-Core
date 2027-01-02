//! MS-XLSX feature property bags. A cell format names one of them, and EOC uses only the check box.
use roxmltree::Node;

use crate::opc::{Opc, attach_part};
use crate::sheet::{child, children, number};
use crate::xml::{self, Edits, parse};
use crate::{Error, Parts, Result};

const REL: &str = "FeaturePropertyBag";
const MIME: &str = "application/vnd.ms-excel.featurepropertybag+xml";
const NS: &str = "http://schemas.microsoft.com/office/spreadsheetml/2022/featurepropertybag";
const EXT: &str = "{C7286773-470A-42A8-94C5-96B5CB345126}";

/// The bags of a workbook, and which format complements stand for a check box.
#[derive(Default)]
pub(in crate::sheet) struct Features {
    path: Option<String>,
    pub(super) boxes: Vec<bool>,
    chosen: Option<u32>,
}

fn bags<'a, 'i>(root: Node<'a, 'i>) -> Vec<Node<'a, 'i>> {
    xml::children(root)
        .filter(|n| n.has_tag_name((NS, "bag")))
        .collect()
}

fn index(node: Node<'_, '_>) -> Result<usize> {
    Ok(number(node.text().ok_or(Error::InvalidXml)?.trim())? as usize)
}

/// The list that the complement number of a cell format counts in.
fn mapped<'a, 'i>(bags: &[Node<'a, 'i>]) -> Option<Node<'a, 'i>> {
    let bag = bags
        .iter()
        .find(|bag| bag.attribute("type") == Some("XFComplements"))?;
    xml::children(*bag).find(|n| {
        n.has_tag_name((NS, "a")) && n.attribute("k") == Some("MappedFeaturePropertyBags")
    })
}

/// Follows a named reference from one bag to another.
fn follow<'a, 'i>(
    bags: &[Node<'a, 'i>],
    from: Node<'a, 'i>,
    key: &str,
) -> Result<Option<Node<'a, 'i>>> {
    let link = xml::children(from)
        .find(|n| n.has_tag_name((NS, "bagId")) && n.attribute("k") == Some(key));
    link.map(|link| bags.get(index(link)?).copied().ok_or(Error::InvalidXml))
        .transpose()
}

fn is_box(bags: &[Node<'_, '_>], complement: usize) -> Result<bool> {
    let bag = *bags.get(complement).ok_or(Error::InvalidXml)?;
    let Some(controls) = follow(bags, bag, "XFControls")? else {
        return Ok(false);
    };
    Ok(follow(bags, controls, "CellControl")?
        .is_some_and(|control| control.attribute("type") == Some("Checkbox")))
}

impl Features {
    pub(in crate::sheet) fn read(book: &Opc<'_>) -> Result<Self> {
        let Some(path) = book.single_related(book.main, REL)? else {
            return Ok(Self::default());
        };
        let doc = parse(book.xml(&path)?)?;
        let root = doc.root_element();
        if !root.has_tag_name((NS, "FeaturePropertyBags")) {
            return Err(Error::InvalidXml);
        }
        let bags = bags(root);
        let boxes = mapped(&bags)
            .into_iter()
            .flat_map(xml::children)
            .filter(|n| n.has_tag_name((NS, "bagId")))
            .map(|n| is_box(&bags, index(n)?))
            .collect::<Result<_>>()?;
        Ok(Self {
            path: Some(path),
            boxes,
            chosen: None,
        })
    }

    /// The complement number of a check box. The first use adds one when the workbook has none.
    pub(in crate::sheet::styles) fn check_box(&mut self) -> u32 {
        let next = self.boxes.len();
        let found = self.boxes.iter().position(|&is_box| is_box).unwrap_or(next);
        if found == next {
            self.boxes.push(true);
            self.chosen = Some(found as u32);
        }
        found as u32
    }

    pub(in crate::sheet) fn write(&self, book: &Opc<'_>, out: &mut Parts) -> Result<()> {
        if self.chosen.is_none() {
            return Ok(());
        }
        let Some(path) = &self.path else {
            let text = format!(
                "{}{}{}{}",
                format_args!(r#"<FeaturePropertyBags xmlns="{NS}"><bag type="Checkbox"/>"#),
                r#"<bag type="XFControls"><bagId k="CellControl">0</bagId></bag>"#,
                r#"<bag type="XFComplement"><bagId k="XFControls">1</bagId></bag>"#,
                concat!(
                    r#"<bag type="XFComplements" extRef="XFComplementsMapperExtRef">"#,
                    r#"<a k="MappedFeaturePropertyBags"><bagId>2</bagId></a></bag></FeaturePropertyBags>"#
                ),
            );
            attach_part(book, out, book.main, REL, "xml", MIME, text.into_bytes())?;
            return Ok(());
        };
        let source = book.xml(path)?;
        let doc = parse(source)?;
        let root = doc.root_element();
        let bags = bags(root);
        let first = bags.len();
        let (controls, complement) = (first + 1, first + 2);
        let mut added = format!(
            r#"<bag xmlns="{NS}" type="Checkbox"/><bag xmlns="{NS}" type="XFControls"><bagId k="CellControl">{first}</bagId></bag><bag xmlns="{NS}" type="XFComplement"><bagId k="XFControls">{controls}</bagId></bag>"#
        );
        let mut edits = Edits::default();
        if let Some(list) = mapped(&bags) {
            edits.append(list, format!(r#"<bagId xmlns="{NS}">{complement}</bagId>"#))?;
        } else {
            added.push_str(&format!(
                r#"<bag xmlns="{NS}" type="XFComplements" extRef="XFComplementsMapperExtRef"><a k="MappedFeaturePropertyBags"><bagId>{complement}</bagId></a></bag>"#
            ));
        }
        edits.append(root, added)?;
        let text = edits.apply(source)?;
        out.set(path, text)
    }
}

fn extension<'a, 'i>(format: Node<'a, 'i>) -> Result<Option<(Node<'a, 'i>, Node<'a, 'i>)>> {
    let Some(list) = child(format, "extLst")? else {
        return Ok(None);
    };
    Ok(children(list, "ext")
        .find(|ext| {
            ext.attribute("uri")
                .is_some_and(|uri| uri.eq_ignore_ascii_case(EXT))
        })
        .map(|ext| (list, ext)))
}

/// The complement number that a cell format names.
pub(super) fn complement(format: Node<'_, '_>) -> Result<Option<u32>> {
    let Some((_, ext)) = extension(format)? else {
        return Ok(None);
    };
    xml::children(ext)
        .find(|n| n.has_tag_name((NS, "xfComplement")))
        .map(|n| number(n.attribute("i").ok_or(Error::InvalidXml)?))
        .transpose()
}

/// Adds the complement to a cell format, or removes it for `None`.
pub(in crate::sheet::styles) fn set_complement(
    format: Node<'_, '_>,
    ns: &str,
    value: Option<u32>,
    edits: &mut Edits,
) -> Result<String> {
    let found = extension(format)?;
    let Some(value) = value else {
        let (list, ext) = found.ok_or(Error::Unrepresentable)?;
        let only = xml::children(list).filter(Node::is_element).count() == 1;
        edits.replace(if only { list } else { ext }.range(), String::new());
        return Ok(String::new());
    };
    if found.is_some() {
        return Err(Error::Unrepresentable);
    }
    let ext = format!(
        r#"<ext xmlns="{ns}" uri="{EXT}" xmlns:xfpb="{NS}"><xfpb:xfComplement i="{value}"/></ext>"#
    );
    if let Some(list) = child(format, "extLst")? {
        edits.append(list, ext)?;
        return Ok(String::new());
    }
    Ok(format!(r#"<extLst xmlns="{ns}">{ext}</extLst>"#))
}
