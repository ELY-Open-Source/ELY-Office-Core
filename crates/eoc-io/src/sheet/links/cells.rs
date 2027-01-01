//! The cells of a linked workbook that its link part keeps, ECMA-376 Part 1 §18.14.
use std::collections::BTreeMap;
use std::sync::Arc;

use eoc_model::{CalculatedValue, LinkedCells};
use roxmltree::Node;

use crate::sheet::update::reference;
use crate::sheet::{area, cache::error_code, child, children, number, strings};
use crate::xml::{Edits, finite_number, parse};
use crate::{Conformance, Error, Result};

/// More cells than this are left to the file.
const MAX_CELLS: usize = 1 << 20;

type Sheets = BTreeMap<String, BTreeMap<(u32, u32), CalculatedValue>>;

fn book<'a, 'i>(root: Node<'a, 'i>, class: Conformance) -> Result<Node<'a, 'i>> {
    if !root.has_tag_name((class.sheet(), "externalLink")) {
        return Err(Error::Unrepresentable);
    }
    child(root, "externalBook")?.ok_or(Error::Unrepresentable)
}

fn names(book: Node<'_, '_>) -> Result<Vec<String>> {
    let Some(list) = child(book, "sheetNames")? else {
        return Ok(Vec::new());
    };
    let name = |node: Node<'_, '_>| {
        let value = node.attribute("val").ok_or(Error::InvalidXml)?;
        Ok(strings::decode(value)?.to_string())
    };
    children(list, "sheetName").map(name).collect()
}

fn place(cell: Node<'_, '_>) -> Result<(u32, u32)> {
    let (rows, columns) = area(cell.attribute("r").ok_or(Error::InvalidXml)?)?;
    Ok((rows.start, columns.start))
}

fn value(cell: Node<'_, '_>) -> Result<Option<CalculatedValue>> {
    let Some(text) = child(cell, "v")?.map(|v| v.text().unwrap_or_default()) else {
        return Ok(None);
    };
    Ok(Some(match cell.attribute("t").unwrap_or("n") {
        "n" => CalculatedValue::Number(finite_number(text)?),
        "b" => CalculatedValue::Boolean(matches!(text, "1" | "true")),
        "str" => CalculatedValue::Text(strings::decode(text)?.to_string()),
        "e" => CalculatedValue::Error(text.to_owned()),
        _ => return Err(Error::Unsupported),
    }))
}

/// None for a link without a copy of its cells, or with one that is larger than a model should hold.
pub(super) fn read(source: &str, class: Conformance) -> Result<Option<LinkedCells>> {
    let doc = parse(source)?;
    let book = book(doc.root_element(), class)?;
    let names = names(book)?;
    if names.is_empty() {
        return Ok(None);
    }
    let mut sheets: Sheets = names.iter().map(|n| (n.clone(), BTreeMap::new())).collect();
    let mut count = 0;
    for data in child(book, "sheetDataSet")?
        .into_iter()
        .flat_map(|set| children(set, "sheetData"))
    {
        let index = number(data.attribute("sheetId").ok_or(Error::InvalidXml)?)?;
        let name = names.get(index as usize).ok_or(Error::InvalidXml)?;
        let cells = sheets.entry(name.clone()).or_default();
        for cell in children(data, "row").flat_map(|row| children(row, "cell")) {
            if let Some(value) = value(cell)? {
                count += 1;
                if count > MAX_CELLS {
                    return Ok(None);
                }
                cells.insert(place(cell)?, value);
            }
        }
    }
    Ok(Some(Arc::new(sheets)))
}

fn cell((row, column): (u32, u32), value: &CalculatedValue) -> Result<Option<String>> {
    let (kind, text, space) = match value {
        CalculatedValue::Blank => return Ok(None),
        CalculatedValue::Number(n) if n.is_finite() => ("n", n.to_string(), false),
        CalculatedValue::Number(_) => return Err(Error::Unrepresentable),
        CalculatedValue::Boolean(b) => ("b", u8::from(*b).to_string(), false),
        CalculatedValue::Text(text) => ("str", strings::encode(text)?, text.trim() != text),
        CalculatedValue::Error(code) if error_code(code) => ("e", strings::encode(code)?, false),
        CalculatedValue::Error(_) => return Err(Error::Unrepresentable),
    };
    let space = if space {
        r#" xml:space="preserve""#
    } else {
        ""
    };
    Ok(Some(format!(
        r#"<cell r="{}" t="{kind}"><v{space}>{text}</v></cell>"#,
        reference(row, column)
    )))
}

type Rows<'a> = BTreeMap<u32, Vec<(u32, &'a CalculatedValue)>>;

fn rows(rows: &Rows<'_>, ns: &str) -> Result<String> {
    let mut out = String::new();
    for (&row, cells) in rows {
        out.push_str(&format!(r#"<row xmlns="{ns}" r="{}">"#, row + 1));
        for &(column, value) in cells {
            out.push_str(&cell((row, column), value)?.unwrap_or_default());
        }
        out.push_str("</row>");
    }
    Ok(out)
}

/// Adds the cells of `after` that `before` does not have. Everything else in the part stays.
pub(super) fn write(
    source: &str,
    class: Conformance,
    before: Option<&LinkedCells>,
    after: &LinkedCells,
) -> Result<String> {
    let ns = class.sheet();
    let doc = parse(source)?;
    let book = book(doc.root_element(), class)?;
    let known = names(book)?;
    let mut edits = Edits::default();
    let (mut titles, mut sets) = (String::new(), String::new());
    let mut count = known.len();
    let set = child(book, "sheetDataSet")?;
    for (name, cells) in &**after {
        let old = before.and_then(|before| before.get(name));
        let mut added = Rows::new();
        for (&(row, column), value) in cells {
            if old.and_then(|old| old.get(&(row, column))) != Some(value) {
                added.entry(row).or_default().push((column, value));
            }
        }
        let index = known.iter().position(|known| known == name);
        let index = index.unwrap_or_else(|| {
            count += 1;
            count - 1
        });
        if index >= known.len() {
            let name = strings::encode(name)?.replace('"', "&quot;");
            titles.push_str(&format!(r#"<sheetName xmlns="{ns}" val="{name}"/>"#));
        }
        if added.is_empty() {
            continue;
        }
        let id = index.to_string();
        let data = set
            .into_iter()
            .flat_map(|set| children(set, "sheetData"))
            .find(|data| data.attribute("sheetId") == Some(id.as_str()));
        match data {
            Some(data) => merge(data, added, ns, &mut edits)?,
            None => sets.push_str(&format!(
                r#"<sheetData xmlns="{ns}" sheetId="{id}">{}</sheetData>"#,
                rows(&added, ns)?
            )),
        }
    }
    if !titles.is_empty() {
        if let Some(list) = child(book, "sheetNames")? {
            edits.append(list, titles)?;
        } else {
            let titles = format!(r#"<sheetNames xmlns="{ns}">{titles}</sheetNames>"#);
            let next = child(book, "definedNames")?.or(set);
            match next.map(|next| next.range().start) {
                Some(at) => edits.replace(at..at, titles),
                // Both new lists go to the end, in this order.
                None if !sets.is_empty() => {
                    sets = format!(r#"{titles}<sheetDataSet xmlns="{ns}">{sets}</sheetDataSet>"#);
                    edits.append(book, std::mem::take(&mut sets))?;
                }
                None => edits.append(book, titles)?,
            }
        }
    }
    if !sets.is_empty() {
        match set {
            Some(set) => edits.append(set, sets)?,
            None => edits.append(
                book,
                format!(r#"<sheetDataSet xmlns="{ns}">{sets}</sheetDataSet>"#),
            )?,
        }
    }
    edits.apply(source)
}

fn merge(data: Node<'_, '_>, mut added: Rows<'_>, ns: &str, edits: &mut Edits) -> Result<()> {
    for row in children(data, "row") {
        let index = number(row.attribute("r").ok_or(Error::InvalidXml)?)?;
        let index = index.checked_sub(1).ok_or(Error::InvalidXml)?;
        let later = added.split_off(&index);
        if !added.is_empty() {
            let at = row.range().start;
            edits.replace(at..at, rows(&added, ns)?);
        }
        added = later;
        let Some(cells) = added.remove(&index) else {
            continue;
        };
        let mut cells = cells.into_iter().peekable();
        let text = |(column, value): (u32, &CalculatedValue)| -> Result<String> {
            let text = cell((index, column), value)?.unwrap_or_default();
            Ok(text.replacen("<cell ", &format!(r#"<cell xmlns="{ns}" "#), 1))
        };
        for node in children(row, "cell") {
            let (_, column) = place(node)?;
            let mut before = String::new();
            while let Some(next) = cells.next_if(|next| next.0 < column) {
                before.push_str(&text(next)?);
            }
            let at = node.range();
            if let Some(next) = cells.next_if(|next| next.0 == column) {
                before.push_str(&text(next)?);
                edits.replace(at, before);
            } else if !before.is_empty() {
                edits.replace(at.start..at.start, before);
            }
        }
        let rest: String = cells.map(text).collect::<Result<_>>()?;
        if !rest.is_empty() {
            edits.append(row, rest)?;
        }
    }
    if !added.is_empty() {
        edits.append(data, rows(&added, ns)?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

    fn link(content: &str) -> String {
        format!(
            r#"<externalLink xmlns="{NS}" xmlns:r="r"><externalBook r:id="rId1">{content}</externalBook></externalLink>"#
        )
    }

    type Listed<'a> = (&'a str, &'a [(u32, u32, CalculatedValue)]);

    fn cells(list: &[Listed<'_>]) -> LinkedCells {
        let sheets = list.iter().map(|(name, cells)| {
            let cells = cells.iter().map(|(r, c, v)| ((*r, *c), v.clone()));
            ((*name).to_owned(), cells.collect())
        });
        Arc::new(sheets.collect())
    }

    fn n(value: f64) -> CalculatedValue {
        CalculatedValue::Number(value)
    }

    #[test]
    fn added_cells_join_the_stored_ones_in_order() {
        let class = Conformance::Transitional;
        let text = |s: &str| CalculatedValue::Text(s.to_owned());
        let first = cells(&[
            ("A & \"B\"", &[(0, 0, n(1.5)), (4, 2, text(" x<y "))]),
            ("Empty", &[]),
            ("Z", &[(0, 1, CalculatedValue::Error("#N/A".into()))]),
        ]);
        let written = write(&link(""), class, None, &first).unwrap();
        assert_eq!(read(&written, class).unwrap().unwrap(), first);

        // What Excel stores beside the cells stays, and so do its own cells.
        let source = link(
            r#"<sheetNames><sheetName val="S"/></sheetNames><definedNames><definedName name="N" refersTo="='S'!$A$1"/></definedNames><sheetDataSet><sheetData sheetId="0" refreshError="1"><row r="2"><cell r="B2"><v>2</v></cell><cell r="D2"><v>4</v></cell></row><row r="5"/></sheetData></sheetDataSet>"#,
        );
        let before = read(&source, class).unwrap().unwrap();
        let after = cells(&[
            (
                "S",
                &[
                    (0, 0, n(0.)),
                    (1, 0, n(1.)),
                    (1, 1, n(20.)),
                    (1, 2, n(3.)),
                    (1, 3, n(4.)),
                    (1, 4, CalculatedValue::Boolean(true)),
                    (4, 0, n(5.)),
                    (9, 0, n(6.)),
                ],
            ),
            ("T", &[(0, 0, n(7.))]),
        ]);
        let written = write(&source, class, Some(&before), &after).unwrap();
        assert_eq!(read(&written, class).unwrap().unwrap(), after);
        let order = ["A1", "A2", "B2", "C2", "D2", "E2", "A5", "A10"]
            .map(|at| written.find(&format!("r=\"{at}\"")).unwrap());
        assert!(order.is_sorted(), "{written}");
        assert!(written.contains("definedName name=\"N\"") && written.contains("refreshError"));
        let same = write(&written, class, Some(&after), &after).unwrap();
        assert_eq!(same, written);
    }
}
