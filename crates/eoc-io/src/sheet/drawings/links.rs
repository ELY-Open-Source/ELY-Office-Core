//! Cells that a chart part names outside the chart model. They follow moved cells and renamed sheets.
use eoc_model::{CellRange, LOST_REFERENCE, ObjectId};
use roxmltree::Node;

use super::elements;
use crate::xml::{self, Edits, escape};
use crate::{Conformance, Error, Result, chart};

type Names<'a> = &'a [(ObjectId, &'a str)];

enum Link {
    Cells(Vec<CellRange>),
    /// A defined name, another workbook or a lost reference, which no edit of cells changes.
    Fixed,
    Unknown,
}

/// Whether the model holds this formula as a range of a series.
pub(super) fn modelled(formula: Node<'_, '_>, c: &str) -> bool {
    let mut names = formula.ancestors().skip(1).map(|n| {
        let tag = n.tag_name();
        if tag.namespace() == Some(c) {
            tag.name()
        } else {
            ""
        }
    });
    matches!(
        (names.next(), names.next(), names.next()),
        (
            Some("numRef" | "strRef" | "multiLvlStrRef"),
            Some("cat" | "val" | "xVal" | "yVal" | "tx"),
            Some("ser")
        )
    )
}

fn formulas<'a, 'i>(
    root: Node<'a, 'i>,
    c: &'a str,
    drawn: bool,
) -> impl Iterator<Item = Node<'a, 'i>> {
    root.descendants().filter(move |&n| {
        n.is_element() && matches!(n.tag_name().name(), "f" | "sqref") && !(drawn && modelled(n, c))
    })
}

fn areas(text: &str) -> Vec<&str> {
    let inner = text
        .strip_prefix('(')
        .and_then(|text| text.strip_suffix(')'))
        .unwrap_or(text);
    let mut quoted = false;
    let comma = |c: char| {
        quoted ^= c == '\'';
        c == ',' && !quoted
    };
    inner.split(comma).map(str::trim).collect()
}

fn owner(text: &str, names: Names<'_>) -> Option<ObjectId> {
    let (sheet, rest) = chart::split_sheet(text, false).ok()?;
    let named = !rest.is_empty() && !rest.contains(['$', ':', ',']);
    let found = names
        .iter()
        .find(|(_, name)| name.eq_ignore_ascii_case(&sheet));
    found.filter(|_| named).map(|(id, _)| *id)
}

fn link(text: &str, names: Names<'_>) -> Link {
    let text = text.trim();
    if text.contains(LOST_REFERENCE) || text.contains('[') || !text.contains('!') {
        return Link::Fixed;
    }
    let ranges = areas(text)
        .into_iter()
        .map(|area| chart::parse_reference(area, names, false).ok());
    match ranges.collect() {
        Some(ranges) => Link::Cells(ranges),
        None if owner(text, names).is_some() => Link::Fixed,
        None => Link::Unknown,
    }
}

/// The ranges in the order of the part, and whether some reference cannot be followed.
pub(super) fn read(
    root: Node<'_, '_>,
    class: Conformance,
    drawn: bool,
    names: Names<'_>,
) -> (Vec<CellRange>, bool) {
    let mut found = Vec::new();
    let mut untracked = false;
    for node in formulas(root, chart::namespace(class), drawn) {
        match link(node.text().unwrap_or_default(), names) {
            Link::Cells(ranges) => found.extend(ranges),
            Link::Fixed => {}
            Link::Unknown => untracked = true,
        }
    }
    (found, untracked)
}

/// The stored points of a reference whose cells are now others. Excel fails on some charts without them.
fn points(cache: Node<'_, '_>, c: &str, values: &[Option<String>]) -> Result<String> {
    let name = cache.tag_name().name();
    let numeric = match name {
        "numCache" => true,
        "strCache" => false,
        _ => return Ok(String::new()),
    };
    let mut text = format!(r#"<c:{name} xmlns:c="{c}">"#);
    if numeric {
        let code = elements(cache).find(|n| n.has_tag_name((c, "formatCode")));
        let code = code.and_then(|n| n.text()).unwrap_or("General");
        text.push_str(&format!("<c:formatCode>{}</c:formatCode>", escape(code)?));
    }
    text.push_str(&format!(r#"<c:ptCount val="{}"/>"#, values.len()));
    for (index, value) in values.iter().enumerate() {
        let known = value
            .as_deref()
            .filter(|value| !numeric || value.parse::<f64>().is_ok_and(f64::is_finite));
        if let Some(value) = known {
            let value = escape(value)?;
            text.push_str(&format!(r#"<c:pt idx="{index}"><c:v>{value}</c:v></c:pt>"#));
        }
    }
    text.push_str(&format!("</c:{name}>"));
    Ok(text)
}

/// Leaves the reference error of Excel where all cells are gone. Categories and places go without it,
/// and so do the names when `named` says that no series has one left.
pub(super) fn lose(formula: Node<'_, '_>, c: &str, named: bool, edits: &mut Edits) -> Result<()> {
    let list = formula.parent().ok_or(Error::InvalidXml)?;
    let optional = |n: &Node<'_, '_>| {
        let name =
            n.has_tag_name((c, "tx")) && n.parent().is_some_and(|n| n.has_tag_name((c, "ser")));
        n.has_tag_name((c, "cat")) || n.has_tag_name((c, "xVal")) || name && !named
    };
    if let Some(part) = list.parent().filter(optional) {
        edits.replace(part.range(), String::new());
        return Ok(());
    }
    edits.set_inner(formula, LOST_REFERENCE.into())?;
    // A linked title shows its last text until the file is calculated again, as the model does.
    let title = list.ancestors().all(|n| !n.has_tag_name((c, "ser")));
    let caches = elements(list).filter(|n| n.tag_name().name().ends_with("Cache"));
    for cache in caches.filter(|_| !title) {
        let text = cache.tag_name().name() == "strCache";
        let value = if text { LOST_REFERENCE } else { "1" };
        edits.replace(cache.range(), points(cache, c, &[Some(value.into())])?);
    }
    Ok(())
}

/// Write the new ranges and sheet names over the old ones. `cells` gives the texts of a range.
pub(super) fn follow(
    source: &str,
    class: Conformance,
    drawn: bool,
    [old, new]: [&[Option<CellRange>]; 2],
    [was, now]: [Names<'_>; 2],
    cells: &dyn Fn(CellRange) -> Vec<Option<String>>,
) -> Result<String> {
    if old.len() != new.len() {
        return Err(Error::Unrepresentable);
    }
    let renamed = |id: ObjectId| {
        let own = |entry: &&(ObjectId, &str)| entry.0 == id;
        was.iter().find(own).map(|n| n.1) != now.iter().find(own).map(|n| n.1)
    };
    let doc = xml::parse(source)?;
    let mut edits = Edits::default();
    let mut at = 0;
    for node in formulas(doc.root_element(), chart::namespace(class), drawn) {
        let text = node.text().unwrap_or_default();
        let ranges = match link(text, was) {
            Link::Cells(ranges) => ranges,
            Link::Fixed if owner(text.trim(), was).is_some_and(renamed) => {
                return Err(Error::Unrepresentable);
            }
            Link::Unknown if was.iter().any(|(id, _)| renamed(*id)) => {
                return Err(Error::Unrepresentable);
            }
            Link::Fixed | Link::Unknown => continue,
        };
        let span = at..at + ranges.len();
        at = span.end;
        let next = new.get(span.clone()).ok_or(Error::Unrepresentable)?;
        if !old[span].iter().flatten().eq(&ranges) {
            return Err(Error::Unrepresentable);
        }
        let Some(next) = next.iter().copied().collect::<Option<Vec<_>>>() else {
            lose(node, chart::namespace(class), true, &mut edits)?;
            continue;
        };
        if next == ranges && !ranges.iter().any(|range| renamed(range.table)) {
            continue;
        }
        let names = next
            .iter()
            .map(|range| chart::reference(*range, now, false))
            .collect::<Result<Vec<_>>>()?;
        let text = if let [only] = &names[..] {
            only.clone()
        } else {
            format!("({})", names.join(","))
        };
        edits.set_inner(node, escape(&text)?)?;
        let size = |range: &CellRange| (range.row_count, range.column_count);
        if !next.iter().map(size).eq(ranges.iter().map(size)) {
            let parent = node.parent().ok_or(Error::InvalidXml)?;
            let values: Vec<_> = next.iter().flat_map(|range| cells(*range)).collect();
            for cache in elements(parent).filter(|n| n.tag_name().name().ends_with("Cache")) {
                edits.replace(
                    cache.range(),
                    points(cache, chart::namespace(class), &values)?,
                );
            }
        }
    }
    if at != old.len() {
        return Err(Error::Unrepresentable);
    }
    edits.apply(source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eoc_model::{Model, Object, Table};

    #[test]
    fn a_new_sheet_name_reaches_every_reference_or_is_refused() -> Result<()> {
        let mut model = Model::default();
        let mut sheet =
            || -> Result<ObjectId> { Ok(model.insert(Object::Table(Table::new(9, 9)?))?) };
        let (front, data) = (sheet()?, sheet()?);
        let was = [(front, "Front"), (data, "Data")];
        let now = [(front, "Front"), (data, "New name")];
        for class in [Conformance::Strict, Conformance::Transitional] {
            let ns = chart::namespace(class);
            let part = |text: &str| {
                format!(
                    r#"<c:chartSpace xmlns:c="{ns}"><c:f>{text}</c:f><c:f>Front!$A$1</c:f><c:f>Total</c:f></c:chartSpace>"#
                )
            };
            let source = part("(Data!$C$2,data!$C$5:$C$6)");
            let doc = xml::parse(&source)?;
            let (found, untracked) = read(doc.root_element(), class, false, &was);
            assert!(found.len() == 3 && !untracked);
            let found: Vec<_> = found.into_iter().map(Some).collect();
            let same = [&found[..], &found[..]];
            assert_eq!(
                follow(&source, class, false, same, [&was, &now], &|_| Vec::new())?,
                part("(&apos;New name&apos;!$C$2,&apos;New name&apos;!$C$5:$C$6)")
            );
            assert_eq!(
                follow(&source, class, false, same, [&was, &was], &|_| Vec::new())?,
                source
            );

            let source = part("Data!$C$X");
            let doc = xml::parse(&source)?;
            let (found, untracked) = read(doc.root_element(), class, false, &was);
            assert!(found.len() == 1 && untracked);
            let found: Vec<_> = found.into_iter().map(Some).collect();
            let same = [&found[..], &found[..]];
            assert_eq!(
                follow(&source, class, false, same, [&was, &now], &|_| Vec::new()),
                Err(Error::Unrepresentable)
            );
        }
        Ok(())
    }
}
