use super::*;
use eoc_model::{
    Alignment, BorderStyle, CellAddress, CellBorder, CellLayout, EditTarget, Table as Grid,
    VerticalAlign,
};

const MAIN: &str = "entry/body.xml";
const STYLES: &str = "x/s.xml";
const MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";
const BIND: &str = r#"<d:tblStyle d:val="T1"/>"#;
const ALL: &str = r#"<d:tblLook d:firstRow="1" d:lastRow="1" d:firstColumn="1" d:lastColumn="1" d:noHBand="0" d:noVBand="0"/>"#;
const P: &str = "<d:p><d:r><d:t>1</d:t></d:r></d:p>";
const DECLARATIONS: &str = r#"
    <d:style d:type="table" d:styleId="T0">
        <d:name d:val="T0"/>
        <d:pPr><d:jc d:val="start"/></d:pPr>
        <d:rPr><d:color d:val="010203"/><d:sz d:val="24"/></d:rPr>
        <d:tblPr><d:tblBorders><d:top d:val="single" d:sz="8" d:color="070809"/>
            <d:insideH d:val="dotted" d:sz="4" d:color="090807"/></d:tblBorders>
            <d:shd d:val="clear" d:fill="010101"/></d:tblPr>
        <d:tblStylePr d:type="firstRow">
            <d:pPr><d:jc d:val="center"/></d:pPr>
            <d:rPr><d:b/></d:rPr>
            <d:trPr><d:cantSplit/></d:trPr>
            <d:tcPr><d:tcBorders><d:bottom d:val="double" d:sz="12" d:color="010203"/></d:tcBorders>
                <d:vAlign d:val="center"/></d:tcPr>
        </d:tblStylePr>
    </d:style>
    <d:style d:type="table" d:styleId="T1">
        <d:name d:val="T1"/><d:basedOn d:val="T0"/><d:uiPriority d:val="1"/>
        <d:tblStylePr d:type="nwCell"><d:tcPr><d:shd d:val="clear" d:fill="111111"/></d:tcPr></d:tblStylePr>
        <d:tblStylePr d:type="neCell"><d:tcPr><d:shd d:val="clear" d:fill="121212"/></d:tcPr></d:tblStylePr>
        <d:tblStylePr d:type="swCell"><d:tcPr><d:shd d:val="clear" d:fill="131313"/></d:tcPr></d:tblStylePr>
        <d:tblStylePr d:type="seCell"><d:tcPr><d:shd d:val="clear" d:fill="141414"/></d:tcPr></d:tblStylePr>
        <d:tblStylePr d:type="firstRow"><d:tcPr><d:shd d:val="clear" d:fill="212121"/></d:tcPr></d:tblStylePr>
        <d:tblStylePr d:type="lastRow"><d:tcPr><d:shd d:val="clear" d:fill="222222"/></d:tcPr></d:tblStylePr>
        <d:tblStylePr d:type="firstCol"><d:rPr><d:i/></d:rPr><d:tcPr><d:shd d:val="clear" d:fill="313131"/><d:vAlign d:val="bottom"/></d:tcPr></d:tblStylePr>
        <d:tblStylePr d:type="lastCol"><d:tcPr><d:shd d:val="clear" d:fill="323232"/></d:tcPr></d:tblStylePr>
        <d:tblStylePr d:type="band1Vert"><d:tcPr><d:shd d:val="clear" d:fill="414141"/></d:tcPr></d:tblStylePr>
        <d:tblStylePr d:type="band2Vert"><d:tcPr><d:shd d:val="clear" d:fill="424242"/></d:tcPr></d:tblStylePr>
        <d:tblStylePr d:type="band1Horz"><d:rPr><d:b/></d:rPr><d:tcPr><d:shd d:val="clear" d:fill="515151"/></d:tcPr></d:tblStylePr>
        <d:tblStylePr d:type="band2Horz"><d:tcPr><d:shd d:val="clear" d:fill="525252"/></d:tcPr></d:tblStylePr>
    </d:style>"#;

fn fixture(class: Conformance, body: &str, styles: &str) -> Result<Vec<u8>> {
    let (w, rel) = match class {
        Strict => (
            "http://purl.oclc.org/ooxml/wordprocessingml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        ),
    };
    let types = format!(
        r#"<Types xmlns="{TYPES}">
        <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
        <Override PartName="/{MAIN}" ContentType="{MIME}.document.main+xml"/>
        <Override PartName="/{STYLES}" ContentType="{MIME}.styles+xml"/></Types>"#
    );
    pack(vec![
        ("[Content_Types].xml", types),
        ("_rels/.rels", links(rel, &[("a", "officeDocument", MAIN)])),
        (
            "entry/_rels/body.xml.rels",
            links(rel, &[("s", "styles", "../x/s.xml")]),
        ),
        (
            MAIN,
            format!(r#"<d:document xmlns:d="{w}"><d:body>{body}</d:body></d:document>"#),
        ),
        (
            STYLES,
            format!(r#"<d:styles xmlns:d="{w}">{styles}</d:styles>"#),
        ),
    ])
}

fn table(look: &str) -> String {
    let mut xml = format!("<d:tbl><d:tblPr>{BIND}{look}</d:tblPr>");
    for row in 0..5 {
        xml.push_str("<d:tr>");
        for column in 0..5 {
            let value = row * 10 + column;
            xml.push_str(&format!(
                "<d:tc><d:p><d:r><d:t>{value}</d:t></d:r></d:p></d:tc>"
            ));
        }
        xml.push_str("</d:tr>");
    }
    xml.push_str("</d:tbl>");
    xml
}

/// The table with the text of its cells in one piece.
fn grid(snapshot: &Snapshot, index: usize) -> Result<Grid> {
    let model = snapshot.model();
    let id = *model.order().get(index).ok_or(Error::InvalidPackage)?;
    Ok(model.plain_table(id)?)
}

fn line(
    snapshot: &Snapshot,
    table: eoc_model::ObjectId,
    index: usize,
) -> Result<eoc_model::ObjectId> {
    let cell = CellAddress {
        table,
        row: 0,
        column: 0,
    };
    let story = snapshot.model().story(cell)?;
    Ok(*story.get(index).ok_or(Error::InvalidPackage)?)
}

fn cell(grid: &Grid, row: u32, column: u32) -> &CellLayout {
    &grid.document_layout().unwrap().cells[&(row, column)]
}

#[test]
fn style_inheritance_conditions_and_cell_overrides_reach_layout() -> Result<()> {
    for class in [Strict, Transitional] {
        let body=table(ALL)
            .replace("<d:tc><d:p><d:r><d:t>2</d:t>",r#"<d:tc><d:tcPr><d:tcBorders><d:bottom d:val="nil"/></d:tcBorders><d:shd d:val="clear" d:fill="666666"/><d:vAlign d:val="top"/></d:tcPr><d:p><d:pPr><d:jc d:val="end"/></d:pPr><d:r><d:rPr><d:b d:val="0"/><d:color d:val="030201"/></d:rPr><d:t>2</d:t>"#);
        let input = fixture(class, &body, DECLARATIONS)?;
        let mut session = Session::default();
        let owner = session.open_bytes(&input)?;
        let doc = session.document(owner)?;
        let snapshot = doc.snapshot()?;
        let g = grid(&snapshot, 0)?;
        let layout = g.document_layout().unwrap();
        assert!(layout.rows[&0].keep_together);
        assert_eq!(layout.header_rows, 0);
        for (r, c, fill) in [
            (0, 0, 0x11),
            (0, 4, 0x12),
            (4, 0, 0x13),
            (4, 4, 0x14),
            (0, 1, 0x21),
            (4, 2, 0x22),
            (1, 0, 0x31),
            (2, 4, 0x32),
            (1, 1, 0x41),
            (1, 2, 0x42),
            (2, 3, 0x41),
            (0, 2, 0x66),
        ] {
            assert_eq!(cell(&g, r, c).fill, Some([fill; 3]));
        }
        let first = cell(&g, 0, 0);
        assert_eq!(first.horizontal, Some(Alignment::Center));
        assert_eq!(first.vertical, VerticalAlign::Center);
        assert_eq!(cell(&g, 1, 3).vertical, VerticalAlign::Bottom);
        assert_eq!(first.format.bold, Some(true));
        assert_eq!(first.format.italic, Some(true));
        assert_eq!(first.borders[0].unwrap().style, BorderStyle::Single);
        assert_eq!(first.borders[2].unwrap().style, BorderStyle::Double);
        assert_eq!(
            cell(&g, 1, 1).borders[2].unwrap().style,
            BorderStyle::Dotted
        );
        let direct = cell(&g, 0, 2);
        assert_eq!(direct.borders[2], None);
        assert_eq!(direct.horizontal, Some(Alignment::End));
        assert_eq!(direct.vertical, VerticalAlign::Top);
        let table = snapshot.model().order()[0];
        for (row, column) in [(0, 0), (0, 2), (1, 1), (2, 4)] {
            let story = snapshot.model().story(CellAddress { table, row, column })?;
            assert_eq!(story.len(), 1);
            let runs = snapshot
                .model()
                .layout_formats(EditTarget::Object(story[0]))?;
            assert_eq!(runs.len(), 1);
            assert_eq!(runs[0].format, cell(&g, row, column).format);
            assert_eq!(runs[0].bytes, 0..g.cell(row, column).unwrap().text.len());
        }
        assert_eq!(direct.format.color_rgb, Some([3, 2, 1]));
        assert_eq!(direct.format.bold, Some(false));
        assert_eq!(direct.format.font_size_hundredths_pt.unwrap().get(), 1200);
        assert_eq!(cell(&g, 1, 1).format.bold, Some(true));
        assert_eq!(cell(&g, 2, 1).format.bold, None);
    }
    Ok(())
}

#[test]
fn explicit_switches_legacy_masks_and_missing_look_keep_separate_band_origins() -> Result<()> {
    for class in [Strict, Transitional] {
        let flags = if class == Strict {
            r#"<d:tblLook d:noHBand="1" d:noVBand="1"/>"#
        } else {
            r#"<d:tblLook d:val="0600"/>"#
        };
        let mixed = if class == Strict {
            r#"<d:tblLook d:firstRow="0" d:firstColumn="0" d:noHBand="0" d:noVBand="1"/>"#
        } else {
            r#"<d:tblLook d:val="0600" d:firstRow="0" d:firstColumn="0" d:noHBand="0" d:noVBand="1"/>"#
        };
        let wider = table(&format!(r#"<d:tblStyleRowBandSize d:val="2"/>{mixed}"#));
        let body = [table(""), table(flags), wider, table(ALL)].concat();
        let input = fixture(class, &body, DECLARATIONS)?;
        let mut session = Session::default();
        let owner = session.open_first_bytes(&input, 1)?;
        let initial = session.document(owner)?.snapshot()?;
        let first = grid(&initial, 0)?;
        assert_eq!(cell(&first, 0, 0).fill, Some([0x11; 3]));
        assert_eq!(cell(&first, 0, 4).fill, Some([0x21; 3]));
        assert_eq!(cell(&first, 1, 1).fill, Some([0x51; 3]));
        assert_eq!(cell(&first, 2, 2).fill, Some([0x52; 3]));
        while let Some(batch) = session.prepare_load(owner, 1)? {
            session.publish_load(owner, batch)?;
        }
        let after = session.document(owner)?.snapshot()?;
        assert_eq!(grid(&after, 0)?, first);
        assert_eq!(cell(&grid(&after, 1)?, 0, 0).fill, Some([1; 3]));
        for (i, fill) in [0x51, 0x51, 0x52, 0x52, 0x51].into_iter().enumerate() {
            assert_eq!(cell(&grid(&after, 2)?, i as u32, 0).fill, Some([fill; 3]));
        }
        assert_eq!(cell(&grid(&after, 3)?, 4, 4).fill, Some([0x14; 3]));
    }
    Ok(())
}

#[test]
fn editing_styled_cells_keeps_the_source_links_and_changes_only_selected_properties() -> Result<()>
{
    for class in [Strict, Transitional] {
        let row = if class == Strict {
            r#"<d:trPr><d:cnfStyle d:firstRow="1"/></d:trPr>"#
        } else {
            r#"<d:trPr><d:cnfStyle d:val="100000000000"/></d:trPr>"#
        };
        let vertex = if class == Strict {
            r#"<d:tcPr><d:cnfStyle d:firstColumn="1" d:firstRowFirstColumn="1"/></d:tcPr>"#
        } else {
            r#"<d:tcPr><d:cnfStyle d:val="001000000100"/></d:tcPr>"#
        };
        let body = table(ALL).replacen("<d:tr><d:tc>", &format!("<d:tr>{row}<d:tc>{vertex}"), 1);
        let input = fixture(class, &body, DECLARATIONS)?;
        let (package, doc) = Package::open(&input)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let mut changed = grid(&before, 0)?;
        assert_eq!(cell(&changed, 0, 0).fill, Some([0x11; 3]));
        let mut value = changed.cell(0, 0).unwrap().clone();
        value.text = "形式".into();
        changed.set(0, 0, value)?;
        let line = line(&before, id, 0)?;
        let edited = doc.edit(before.version(), |tx| {
            tx.replace(line, Object::Paragraph("形式".into()))
        })?;
        let first = package.encode(&edited)?;
        assert_eq!(
            part(&first, MAIN)?,
            part(&input, MAIN)?.replace(">0<", ">形式<")
        );
        assert_eq!(part(&first, STYLES)?, part(&input, STYLES)?);
        let (_, copy) = Package::open(&first)?;
        assert_eq!(grid(&copy.snapshot()?, 0)?, changed);
        let mut layout = changed.document_layout().unwrap().clone();
        let restyle = |style: &mut CellLayout| {
            style.fill = None;
            style.borders[2] = None;
            style.borders[1] = Some(CellBorder {
                width_eighth_pt: 8,
                style: BorderStyle::Dashed,
                color: [3, 2, 1],
            });
            style.vertical = VerticalAlign::Bottom;
        };
        let style = layout.cells.get_mut(&(0, 0)).unwrap();
        restyle(style);
        style.horizontal = Some(Alignment::End);
        style.format.bold = Some(false);
        changed.set_document_layout(layout)?;
        let Object::Table(mut real) = edited.model().object(id)?.clone() else {
            return Err(Error::InvalidPackage);
        };
        let mut layout = real.document_layout().unwrap().clone();
        restyle(layout.cells.get_mut(&(0, 0)).unwrap());
        real.set_document_layout(layout)?;
        let formatted = doc.edit(edited.version(), |tx| {
            tx.replace(id, Object::Table(real))?;
            tx.set_paragraph_format(
                line,
                eoc_model::ParagraphFormat {
                    alignment: Some(Alignment::End),
                    ..Default::default()
                },
            )?;
            tx.set_text_format(
                line,
                0.."形式".len(),
                eoc_model::Format {
                    bold: Some(false),
                    ..Default::default()
                },
            )
        })?;
        let second = package.encode(&formatted)?;
        let main = part(&second, MAIN)?;
        assert!(main.contains(BIND) && main.contains(ALL) && main.contains(row));
        assert_eq!(main.matches("cnfStyle").count(), 2);
        assert_eq!(main.matches("tcBorders").count(), 2);
        assert!(!main.contains("010203") && !main.contains("sz=\"24\""));
        assert_eq!(part(&second, STYLES)?, part(&input, STYLES)?);
        let (_, copy) = Package::open(&second)?;
        assert_eq!(grid(&copy.snapshot()?, 0)?, changed);
        let undo = doc.undo(formatted.version())?;
        assert_eq!(part(&package.encode(&undo)?, MAIN)?, part(&first, MAIN)?);
        let redo = doc.redo(undo.version())?;
        assert_eq!(part(&package.encode(&redo)?, MAIN)?, main);
    }
    Ok(())
}

#[test]
fn cycles_invalid_masks_and_geometry_changes_cannot_silently_detach_a_style() -> Result<()> {
    for class in [Strict, Transitional] {
        let cycle = DECLARATIONS.replace(
            r#"<d:name d:val="T0"/>"#,
            r#"<d:name d:val="T0"/><d:basedOn d:val="T1"/>"#,
        );
        let bad = fixture(class, &table(ALL), &cycle)?;
        assert_eq!(Package::open(&bad).err(), Some(Error::InvalidPackage));
        for invalid in [
            r#"<d:tblStyleColBandSize d:val="0"/>"#,
            r#"<d:tblLook d:firstRow="2"/>"#,
            r#"<d:tblLook/><d:tblLook/>"#,
        ] {
            let bad = fixture(class, &table(invalid), DECLARATIONS)?;
            assert_eq!(Package::open(&bad).err(), Some(Error::InvalidPackage));
        }
        let body = format!("{}{P}", table(ALL));
        let bytes = fixture(class, &body, DECLARATIONS)?;
        let (package, doc) = Package::open(&bytes)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let lost = doc.edit(before.version(), |tx| {
            tx.replace(id, Object::Table(Grid::new(1, 1)?))
        });
        assert!(matches!(lost, Err(eoc_model::ModelError::CellContent(_))));
        let next = doc.edit(before.version(), |tx| {
            tx.edit_table(id, |table| {
                table.delete_rows(1, 4)?;
                table.delete_columns(1, 4)
            })
        })?;
        assert_eq!(package.encode(&next), Err(Error::Unrepresentable));
        let mut undo = doc.undo(next.version())?;
        let saved = package.encode(&undo)?;
        assert_eq!(part(&saved, MAIN)?, part(&bytes, MAIN)?);
        assert_eq!(part(&saved, STYLES)?, part(&bytes, STYLES)?);
        // Rows alone come and go. The bands of the style follow their new places.
        for (at, rows) in [(1, 4), (5, 6)] {
            let next = doc.edit(undo.version(), |tx| {
                if rows < 5 {
                    tx.delete_table_rows(id, at, 1)
                } else {
                    tx.insert_table_rows(id, at, 1, at - 1)
                }
            })?;
            let (_, again) = Package::open(&package.encode(&next)?)?;
            let again = again.snapshot()?;
            let Object::Table(table) = again.model().object(again.model().order()[0])? else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(table.rows(), rows);
            undo = doc.undo(next.version())?;
        }
    }
    Ok(())
}

#[test]
fn nested_tables_resolve_their_own_binding_and_keep_revision_identifiers() -> Result<()> {
    for class in [Strict, Transitional] {
        let styles = DECLARATIONS.replace(r#"d:styleId="T0""#, r#"d:styleId="T0" d:default="1""#);
        let inner=table(ALL).replacen("<d:tr>",r#"<d:tr d:rsidR="12345678">"#,1)
            .replacen("<d:p><d:r>",r#"<d:p xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" w14:paraId="10000001" d:rsidP="00112233"><d:r d:rsidR="00112233">"#,1);
        let body = format!("<d:tbl><d:tr><d:tc>{inner}{P}</d:tc></d:tr></d:tbl>");
        let bytes = fixture(class, &body, &styles)?;
        let (pkg, doc) = Package::open(&bytes)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let mut parent = grid(&before, 0)?;
        assert_eq!(cell(&parent, 0, 0).fill, Some([1; 3]));
        let mut layout = parent.document_layout().unwrap().clone();
        let child = &mut layout.cells.get_mut(&(0, 0)).unwrap().nested[0].1;
        assert_eq!(cell(child, 0, 0).fill, Some([0x11; 3]));
        let mut changed = child.cell(0, 0).unwrap().clone();
        changed.text = "形势".into();
        child.set(0, 0, changed)?;
        parent.set_document_layout(layout)?;
        let inner = line(&before, id, 0)?;
        let text = line(&before, inner, 0)?;
        let edited = doc.edit(before.version(), |tx| {
            tx.replace(text, Object::Paragraph("形势".into()))
        })?;
        let saved = pkg.encode(&edited)?;
        assert_eq!(
            part(&saved, MAIN)?,
            part(&bytes, MAIN)?.replace(">0<", ">形势<")
        );
        assert_eq!(part(&saved, STYLES)?, part(&bytes, STYLES)?);
        let (_, copy) = Package::open(&saved)?;
        assert_eq!(grid(&copy.snapshot()?, 0)?, parent);
    }
    Ok(())
}
