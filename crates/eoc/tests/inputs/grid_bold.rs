use super::*;
use eoc::model::{CellAddress, CellDirection, CellValue};
use eoc::table::{edit, workbook};
use roxmltree::Node;

const CONTENT: &str = "content.xml";
const SHEET: &str = "xl/worksheets/sheet1.xml";
const TABLE_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
const FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";

fn workbooks() -> impl Iterator<Item = FileFormat> {
    formats().filter(|format| format.app() == Table)
}

fn cell(table: ObjectId, column: u32) -> CellAddress {
    CellAddress {
        table,
        row: 0,
        column,
    }
}

pub(super) fn style_path(bytes: &[u8]) -> Result<String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        if file.name()?.starts_with("xl/") && file.name()?.ends_with(".xml") {
            let mut xml = String::new();
            file.read_to_string(&mut xml)?;
            if xml.contains("<styleSheet ") {
                return Ok(file.name()?.into_owned());
            }
        }
    }
    Err(Error::InvalidPackage)
}

fn xml(source: &str) -> Result<roxmltree::Document<'_>> {
    roxmltree::Document::parse(source).map_err(|_| Error::InvalidXml)
}

fn xlsx_font<'a, 'i>(sheet: Node<'_, '_>, styles: Node<'a, 'i>, address: &str) -> Node<'a, 'i> {
    let ns = styles.tag_name().namespace().unwrap();
    let c = sheet
        .descendants()
        .find(|n| n.has_tag_name((ns, "c")) && n.attribute("r") == Some(address))
        .unwrap();
    let s = c.attribute("s").unwrap_or("0").parse::<usize>().unwrap();
    let xf = styles
        .children()
        .find(|n| n.has_tag_name((ns, "cellXfs")))
        .unwrap()
        .children()
        .filter(|n| n.has_tag_name((ns, "xf")))
        .nth(s)
        .unwrap();
    let id = xf
        .attribute("fontId")
        .unwrap_or("0")
        .parse::<usize>()
        .unwrap();
    assert!(!matches!(xf.attribute("applyFont"), Some("false" | "0")));
    styles
        .children()
        .find(|n| n.has_tag_name((ns, "fonts")))
        .unwrap()
        .children()
        .filter(|n| n.has_tag_name((ns, "font")))
        .nth(id)
        .unwrap()
}

fn ods_properties<'a, 'i>(root: Node<'a, 'i>, column: u32) -> Node<'a, 'i> {
    let row = root
        .descendants()
        .find(|n| n.has_tag_name((TABLE_NS, "table-row")))
        .unwrap();
    let mut at = 0;
    let cell = row
        .children()
        .filter(|n| n.has_tag_name((TABLE_NS, "table-cell")))
        .find(|n| {
            at += n
                .attribute((TABLE_NS, "number-columns-repeated"))
                .unwrap_or("1")
                .parse::<u32>()
                .unwrap();
            at > column
        })
        .unwrap();
    let name = cell.attribute((TABLE_NS, "style-name")).unwrap();
    let style = root
        .descendants()
        .find(|n| {
            n.has_tag_name((STYLE, "style"))
                && n.attribute((STYLE, "family")) == Some("table-cell")
                && n.attribute((STYLE, "name")) == Some(name)
        })
        .unwrap();
    style
        .children()
        .find(|n| n.has_tag_name((STYLE, "text-properties")))
        .unwrap()
}

fn verify_native(
    bytes: &[u8],
    format: FileFormat,
    expected: [bool; 4],
    styled: bool,
) -> Result<()> {
    match format {
        Xlsx(_) => {
            let sheet = part(bytes, SHEET)?;
            let styles = part(bytes, &style_path(bytes)?)?;
            let sheet = xml(&sheet)?;
            let styles = xml(&styles)?;
            for (i, address) in ["A1", "B1", "C1", "D1"].into_iter().enumerate() {
                let font = xlsx_font(sheet.root_element(), styles.root_element(), address);
                let ns = font.tag_name().namespace().unwrap();
                let property = |key| font.children().find(|n| n.has_tag_name((ns, key)));
                let bold = property("b")
                    .is_some_and(|b| matches!(b.attribute("val"), None | Some("1" | "true")));
                assert_eq!(bold, expected[i], "{format:?} {address}");
                if styled && i >= 2 {
                    assert!(property("i").is_some());
                    assert_eq!(property("sz").unwrap().attribute("val"), Some("13"));
                    assert_eq!(
                        property("color").unwrap().attribute("rgb"),
                        Some("FF123456")
                    );
                }
            }
        }
        Ods(_) => {
            let content = part(bytes, CONTENT)?;
            let tree = xml(&content)?;
            for (i, bold) in expected.into_iter().enumerate() {
                let props = ods_properties(tree.root_element(), i as u32);
                let value = if bold { "bold" } else { "normal" };
                assert_eq!(
                    props.attribute((FO, "font-weight")),
                    Some(value),
                    "{format:?} {i}"
                );
                for name in ["font-weight-asian", "font-weight-complex"] {
                    assert_eq!(props.attribute((STYLE, name)), Some(value));
                }
                if styled && i >= 2 {
                    assert_eq!(props.attribute((FO, "font-style")), Some("italic"));
                    assert_eq!(props.attribute((FO, "font-size")), Some("13pt"));
                    assert_eq!(props.attribute((FO, "color")), Some("#123456"));
                }
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn verify_model(snapshot: &Snapshot, expected: [bool; 4]) -> Result<()> {
    let table = workbook::table(snapshot.model(), snapshot.model().order()[0])?;
    let grid = table.grid().unwrap();
    assert_eq!(table.value(0, 0), CellValue::Text(ORIGINAL.into()));
    assert_eq!(table.value(0, 1), CellValue::Number(17.25));
    assert_eq!(table.number_format(0, 1), Some("0.00"));
    assert_eq!(table.formula(0, 2), Some("=B1*2"));
    assert_eq!(table.value(0, 3), CellValue::Blank);
    assert_eq!(
        grid.bold_ranges()
            .map(|(r, c)| r.len() * c.len())
            .sum::<usize>(),
        expected.into_iter().filter(|b| *b).count()
    );
    for column in 0..4 {
        assert_eq!(grid.is_bold(0, column), expected[column as usize]);
        assert!(!grid.is_bold(1, column));
        assert_eq!(grid.is_wrapped(0, column), column < 2);
        assert_eq!(grid.is_locked(0, column), column != 1);
        let direction = if column < 2 {
            CellDirection::LeftToRight
        } else {
            CellDirection::RightToLeft
        };
        assert_eq!(grid.direction(0, column), direction);
    }
    assert!(!grid.is_bold(0, 4));
    Ok(())
}

fn headers(format: FileFormat) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let file = session.create(format)?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let sheet = blank.model().order()[0];
    let data = doc.edit(blank.version(), |tx| {
        edit::set_value(tx, cell(sheet, 0), CellValue::Text(ORIGINAL.into()))?;
        edit::set_value(tx, cell(sheet, 1), CellValue::Number(17.25))?;
        edit::set_number_format(tx, cell(sheet, 1), Some("0.00".into()))?;
        edit::set_value(tx, cell(sheet, 2), CellValue::Formula("=B1*2".into()))?;
        edit::configure(tx, sheet, |g| {
            g.set_wrap(0..1, 0..2, true)?;
            g.set_locked(0..1, 1..2, false)?;
            g.set_direction(0..1, 2..4, CellDirection::RightToLeft)
        })
    })?;
    let bold = doc.edit(data.version(), |tx| {
        edit::configure(tx, sheet, |g| g.set_bold(0..1, 0..4, true))
    })?;
    verify_model(&bold, [true; 4])?;
    let undo = doc.undo(bold.version())?;
    verify_model(&undo, [false; 4])?;
    let redo = doc.redo(undo.version())?;
    verify_model(&redo, [true; 4])?;
    session.encode(&redo, SaveTarget::NewFile)
}

#[test]
fn bold_row_keeps_numbers_formulas_blanks_and_other_grid_properties_when_cleared() -> Result<()> {
    for format in workbooks() {
        let bytes = headers(format)?;
        verify_native(&bytes, format, [true; 4], false)?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        assert_eq!(session.input(file)?, Input::Document(format));
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        verify_model(&before, [true; 4])?;
        let sheet = before.model().order()[0];
        let cleared = doc.edit(before.version(), |tx| {
            edit::configure(tx, sheet, |g| g.set_bold(0..1, 0..4, false))
        })?;
        verify_model(&cleared, [false; 4])?;
        let saved = session.encode(&cleared, SaveTarget::NewFile)?;
        verify_native(&saved, format, [false; 4], false)?;
        let file = session.open_bytes(&saved)?;
        assert_eq!(session.input(file)?, Input::Document(format));
        verify_model(&session.document(file)?.snapshot()?, [false; 4])?;
    }
    Ok(())
}

fn shared_font(format: FileFormat) -> Result<Vec<u8>> {
    let bytes = headers(format)?;
    match format {
        Xlsx(_) => {
            let sheet = part(&bytes, SHEET)?;
            let sheet = xml(&sheet)?;
            let path = style_path(&bytes)?;
            let mut styles = part(&bytes, &path)?;
            let at = {
                let tree = xml(&styles)?;
                let root = tree.root_element();
                let font = xlsx_font(sheet.root_element(), root, "C1");
                assert_eq!(font, xlsx_font(sheet.root_element(), root, "D1"));
                font.first_element_child().unwrap().range().start
            };
            styles.insert_str(at, r#"<i/><sz val="13"/><color rgb="FF123456"/>"#);
            with_parts(&bytes, &[(&path, styles.as_bytes())])
        }
        Ods(_) => {
            let mut content = part(&bytes, CONTENT)?;
            let at = {
                let tree = xml(&content)?;
                let root = tree.root_element();
                let props = ods_properties(root, 2);
                assert_eq!(props, ods_properties(root, 3));
                props
                    .attribute_node((FO, "font-weight"))
                    .unwrap()
                    .range()
                    .start
            };
            content.insert_str(
                at,
                r##"fo:font-style="italic" fo:font-size="13pt" fo:color="#123456" "##,
            );
            with_parts(&bytes, &[(CONTENT, content.as_bytes())])
        }
        _ => unreachable!(),
    }
}

#[test]
fn only_the_selected_cell_changes_when_a_formula_and_an_empty_cell_share_a_font() -> Result<()> {
    for format in workbooks() {
        let input = shared_font(format)?;
        verify_native(&input, format, [true; 4], true)?;
        let mut session = Session::default();
        let id = session.open_bytes(&input)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let sheet = before.model().order()[0];
        verify_model(&before, [true; 4])?;
        let edited = doc.edit(before.version(), |tx| {
            edit::configure(tx, sheet, |g| g.set_bold(0..1, 3..4, false))
        })?;
        let expected = [true, true, true, false];
        verify_model(&edited, expected)?;
        let out = session.encode(&edited, SaveTarget::NewFile)?;
        verify_native(&out, format, expected, true)?;
        let file = session.open_bytes(&out)?;
        let doc = session.document(file)?;
        let saved = doc.snapshot()?;
        verify_model(&saved, expected)?;
        let sheet = saved.model().order()[0];
        let restored = doc.edit(saved.version(), |tx| {
            edit::configure(tx, sheet, |g| g.set_bold(0..1, 3..4, true))
        })?;
        let out = session.encode(&restored, SaveTarget::NewFile)?;
        verify_native(&out, format, [true; 4], true)?;
        let file = session.open_bytes(&out)?;
        verify_model(&session.document(file)?.snapshot()?, [true; 4])?;
    }
    Ok(())
}
