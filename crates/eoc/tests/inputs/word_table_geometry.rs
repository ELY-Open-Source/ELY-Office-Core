use super::word_settings::fixture;
use super::*;
use eoc_model::{
    AnchorAlign, Cell, CellLayout, FloatingTable, HorizontalOrigin,
    PreferredWidth::{Auto, MillionthsOfPercent, Nil, Percent, Twips},
    Table as Grid, TableLayout, VerticalOrigin,
};

const MAIN: &str = "entry/body.xml";
const STYLES: &str = "x/2.xml";
const STYLE: &str = r#"<d:style d:type="table" d:styleId="T0"><d:name d:val="T0"/>
    <d:tblPr><d:tblCellMar><d:top d:w="20" d:type="dxa"/><d:start d:w="40" d:type="dxa"/></d:tblCellMar></d:tblPr>
    </d:style>"#;
const POSITION: &str = r#"<d:tblpPr d:horzAnchor="margin" d:vertAnchor="text" d:tblpX="721" d:tblpY="1" d:topFromText="5" d:rightFromText="6" d:bottomFromText="7" d:leftFromText="8"/>"#;

/// The table with the text of its cells in one piece.
fn grid(snapshot: &Snapshot, index: usize) -> Result<Grid> {
    let model = snapshot.model();
    Ok(model.plain_table(model.order()[index])?)
}

/// Changes the layout of a table of the document and the same plain table.
fn relayout(
    tx: &mut eoc_model::Transaction<'_>,
    id: eoc_model::ObjectId,
    plain: &mut Grid,
    change: impl Fn(&mut TableLayout),
) -> std::result::Result<(), eoc_model::ModelError> {
    let Object::Table(mut real) = tx.model().object(id)?.clone() else {
        return Err(eoc_model::ModelError::InvalidLocation);
    };
    for table in [&mut real, plain] {
        let mut layout = table.document_layout().cloned().unwrap_or_default();
        change(&mut layout);
        table.set_document_layout(layout)?;
    }
    tx.replace(id, Object::Table(real))
}

fn create(format: FileFormat, grid: Grid) -> Result<Vec<u8>> {
    let (package, doc) = Package::create(format)?;
    let initial = doc.snapshot()?;
    let after = doc.edit(initial.version(), |tx| {
        tx.insert(Object::Table(grid))?;
        Ok(())
    })?;
    package.encode(&after)
}

#[test]
fn source_grid_preferred_widths_and_inherited_margins_remain_independent() -> Result<()> {
    for class in [Strict, Transitional] {
        let (pct, start, end) = if class == Strict {
            ("75%", "start", "end")
        } else {
            ("3750", "left", "right")
        };
        let body = format!(
            r#"<d:tbl><d:tblPr><d:tblStyle d:val="T0"/>{POSITION}<d:tblOverlap d:val="never"/>
            <d:tblW d:w="{pct}" d:type="pct"/><d:tblCellMar><d:{start} d:w="0" d:type="dxa"/>
            <d:{end} d:w="00108" d:type="dxa"/></d:tblCellMar></d:tblPr>
            <d:tblGrid><d:gridCol d:w="1in"/><d:gridCol/><d:gridCol d:w="2160"/></d:tblGrid>
            <d:tr><d:tc><d:tcPr><d:tcW d:w="33.33%" d:type="pct"/><d:gridSpan d:val="2"/>
            <d:tcMar><d:bottom d:w="11" d:type="dxa"/><d:{end} d:w="0" d:type="nil"/></d:tcMar>
            </d:tcPr><d:p><d:r><d:t>1</d:t></d:r></d:p></d:tc>
            <d:tc><d:tcPr><d:tcW d:w="3333" d:type="dxa"/></d:tcPr><d:p/></d:tc></d:tr></d:tbl>"#
        );
        let input = fixture(class, &body, "", STYLE)?;
        let (package, doc) = Package::open(&input)?;
        let initial = doc.snapshot()?;
        let id = initial.model().order()[0];
        let mut table = grid(&initial, 0)?;
        let layout = table.document_layout().unwrap().clone();
        assert_eq!(layout.widths, [1440, 0, 2160]);
        assert_eq!(layout.preferred_width, Some(Percent(3750)));
        assert_eq!(layout.margins, [Some(20), Some(108), None, Some(0)]);
        assert_eq!(
            layout.word_cell_margins(&eoc::model::WordSettings::default(), 0, 0),
            [20, 0, 11, 0]
        );
        assert_eq!(
            layout.word_cell_margins(&eoc::model::WordSettings::default(), 0, 2),
            [20, 108, 0, 0]
        );
        assert_eq!(
            layout.cells[&(0, 0)].preferred_width,
            Some(MillionthsOfPercent(33_330_000))
        );
        assert_eq!(layout.cells[&(0, 2)].preferred_width, Some(Twips(3333)));
        assert_eq!(
            layout.floating,
            Some(FloatingTable {
                horizontal: HorizontalOrigin::Margin,
                vertical: VerticalOrigin::Paragraph,
                x: 720,
                distances: [5, 6, 7, 8],
                allow_overlap: false,
                ..Default::default()
            })
        );
        let mut cell = table.cell(0, 0).unwrap().clone();
        cell.text = "形式".into();
        table.set(0, 0, cell)?;
        let line = initial.model().story(eoc_model::CellAddress {
            table: id,
            row: 0,
            column: 0,
        })?[0];
        let edited = doc.edit(initial.version(), |tx| {
            tx.replace(line, Object::Paragraph("形式".into()))
        })?;
        let first = package.encode(&edited)?;
        assert_eq!(
            part(&first, MAIN)?,
            part(&input, MAIN)?.replace(">1<", ">形式<")
        );
        assert_eq!(part(&first, STYLES)?, part(&input, STYLES)?);
        let (_, copy) = Package::open(&first)?;
        assert_eq!(grid(&copy.snapshot()?, 0)?, table);
        let changed = doc.edit(edited.version(), |tx| {
            relayout(tx, id, &mut table, |layout| {
                layout.margins[2] = Some(80);
                layout.preferred_width = Some(Twips(6120));
                layout.widths[1] = 1080;
                layout.fixed = true;
                layout.floating.as_mut().unwrap().allow_overlap = true;
                let cell = layout.cells.get_mut(&(0, 0)).unwrap();
                cell.preferred_width = Some(Percent(2500));
                cell.margins[0] = Some(90);
            })
        })?;
        let second = package.encode(&changed)?;
        let xml = part(&second, MAIN)?;
        for raw in [
            POSITION,
            r#"<d:tblStyle d:val="T0"/>"#,
            r#"<d:gridCol d:w="1in"/>"#,
            r#"d:w="00108""#,
            r#"<d:tcW d:w="3333" d:type="dxa"/>"#,
        ] {
            assert!(xml.contains(raw));
        }
        assert_eq!(part(&second, STYLES)?, part(&input, STYLES)?);
        let (_, copy) = Package::open(&second)?;
        assert_eq!(grid(&copy.snapshot()?, 0)?, table);
        let undo = doc.undo(changed.version())?;
        assert_eq!(part(&package.encode(&undo)?, MAIN)?, part(&first, MAIN)?);
        let redo = doc.redo(undo.version())?;
        assert_eq!(part(&package.encode(&redo)?, MAIN)?, xml);
    }
    Ok(())
}

#[test]
fn newly_written_tables_use_the_target_percentage_syntax_and_actual_zero_offsets() -> Result<()> {
    let mut nested = Grid::new(1, 1)?;
    nested.set_document_layout(TableLayout {
        preferred_width: Some(Auto),
        cells: [(
            (0, 0),
            CellLayout {
                preferred_width: Some(Nil),
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    })?;
    let mut table = Grid::new(2, 2)?;
    table.set(
        0,
        0,
        Cell {
            text: "1".into(),
            row_span: 2,
            ..Default::default()
        },
    )?;
    table.set_document_layout(TableLayout {
        preferred_width: Some(Percent(5000)),
        fixed: true,
        floating: Some(FloatingTable::default()),
        margins: [Some(20), None, Some(30), None],
        cells: [
            (
                (0, 0),
                CellLayout {
                    preferred_width: Some(Percent(1665)),
                    margins: [None, Some(0), None, None],
                    ..Default::default()
                },
            ),
            (
                (0, 1),
                CellLayout {
                    preferred_width: Some(MillionthsOfPercent(66_666_667)),
                    nested: vec![(0, nested)],
                    ..Default::default()
                },
            ),
        ]
        .into(),
        ..Default::default()
    })?;
    for class in [Strict, Transitional] {
        let input = create(Docx(class), table.clone())?;
        let xml = part(&input, "word/document.xml")?;
        let (table_width, cell_width) = if class == Strict {
            ("100%", "33.3%")
        } else {
            ("5000", "1665")
        };
        for raw in [table_width, cell_width, "66.666667%"] {
            assert!(xml.contains(&format!(r#"w:w="{raw}" w:type="pct""#)));
        }
        assert!(xml.contains(r#"w:tblpX="1" w:tblpY="1""#));
        let (package, doc) = Package::open(&input)?;
        let first = doc.snapshot()?;
        assert_eq!(grid(&first, 1)?, table);
        let layout = table.document_layout().unwrap();
        assert!(layout.widths.is_empty());
        assert_eq!(
            layout.word_cell_margins(&eoc::model::WordSettings::default(), 0, 0),
            [20, 0, 30, 10]
        );
        assert_eq!(layout.cell_margins(0, 0), [20, 0, 30, 0]);
        let mut after = table.clone();
        let id = first.model().order()[1];
        let positioned = doc.edit(first.version(), |tx| {
            relayout(tx, id, &mut after, |layout| {
                layout.floating = Some(FloatingTable {
                    horizontal: HorizontalOrigin::Page,
                    vertical: VerticalOrigin::Page,
                    align_x: Some(AnchorAlign::Outside),
                    align_y: Some(AnchorAlign::End),
                    allow_overlap: false,
                    distances: [10, 20, 30, 40],
                    ..Default::default()
                });
                layout.preferred_width = None;
            })
        })?;
        let bytes = package.encode(&positioned)?;
        let xml = part(&bytes, "word/document.xml")?;
        assert!(xml.contains(r#"w:tblpXSpec="outside" w:tblpYSpec="bottom""#));
        assert!(!xml.contains("tblpX="));
        let (package, copy) = Package::open(&bytes)?;
        let snapshot = copy.snapshot()?;
        assert_eq!(grid(&snapshot, 1)?, after);
        let id = snapshot.model().order()[1];
        let inline = copy.edit(snapshot.version(), |tx| {
            relayout(tx, id, &mut after, |layout| layout.floating = None)
        })?;
        let bytes = package.encode(&inline)?;
        let xml = part(&bytes, "word/document.xml")?;
        assert!(!xml.contains("tblpPr") && !xml.contains("tblOverlap"));
        let (_, reopened) = Package::open(&bytes)?;
        assert_eq!(grid(&reopened.snapshot()?, 1)?, after);
    }
    Ok(())
}

#[test]
fn changing_a_spanning_cells_width_and_padding_updates_vertical_continuations() -> Result<()> {
    for class in [Strict, Transitional] {
        let source = r#"<d:tbl><d:tblPr><d:tblStyle d:val="T0"/></d:tblPr>
           <d:tr><d:tc><d:tcPr><d:tcW d:type="dxa" d:w="1000"/><d:vMerge d:val="restart"/>
           <d:tcMar><d:top d:w="50"/></d:tcMar></d:tcPr><d:p><d:r><d:t>1</d:t></d:r></d:p></d:tc></d:tr>
           <d:tr><d:tc><d:tcPr><d:tcW d:type="dxa" d:w="1000"/><d:vMerge/>
           <d:tcMar><d:top d:w="50"/></d:tcMar></d:tcPr><d:p/></d:tc></d:tr></d:tbl>"#;
        let input = fixture(class, source, "", STYLE)?;
        let (package, doc) = Package::open(&input)?;
        let snapshot = doc.snapshot()?;
        let id = snapshot.model().order()[0];
        let mut changed = grid(&snapshot, 0)?;
        assert_eq!(changed.cell(0, 0).unwrap().row_span, 2);
        assert!(changed.document_layout().unwrap().widths.is_empty());
        let updated = doc.edit(snapshot.version(), |tx| {
            relayout(tx, id, &mut changed, |layout| {
                layout.widths = vec![2240];
                let cell = layout.cells.get_mut(&(0, 0)).unwrap();
                cell.preferred_width = Some(Twips(2160));
                cell.margins = [Some(24), None, Some(36), None];
            })
        })?;
        let bytes = package.encode(&updated)?;
        let raw = part(&bytes, MAIN)?;
        assert!(raw.contains(r#"<d:tblStyle d:val="T0"/>"#) && raw.contains("<d:vMerge/>"));
        for value in [2160, 24, 36] {
            assert_eq!(raw.matches(&format!(r#"w:w="{value}""#)).count(), 2);
        }
        assert_eq!(part(&input, STYLES)?, part(&bytes, STYLES)?);
        let (_, reopened) = Package::open(&bytes)?;
        assert_eq!(grid(&reopened.snapshot()?, 0)?, changed);
    }
    Ok(())
}

#[test]
fn malformed_lengths_and_conflicting_defaults_are_distinct_from_extreme_geometry() -> Result<()> {
    for class in [Strict, Transitional] {
        let sample = |pr: &str| {
            fixture(
                class,
                &format!(
                    "<d:tbl><d:tblPr>{pr}</d:tblPr><d:tr><d:tc><d:p/></d:tc></d:tr></d:tbl><d:p/>"
                ),
                "",
                "",
            )
        };
        let bytes = sample(r#"<d:tblW d:w="32.4%" d:type="dxa"/>"#)?;
        let (_, doc) = Package::open(&bytes)?;
        assert_eq!(
            grid(&doc.snapshot()?, 0)?
                .document_layout()
                .unwrap()
                .preferred_width,
            Some(Percent(1620))
        );
        for pr in [
            r#"<d:tblW d:type="pct" d:w="33.3.3%"/>"#,
            r#"<d:tblW d:type="dxa" d:w="-5"/>"#,
            r#"<d:tblCellMar><d:start d:w="20"/><d:start d:w="32"/></d:tblCellMar>"#,
            r#"<d:tblpPr d:tblpX="1"/><d:tblOverlap d:val="0"/>"#,
        ] {
            assert!(matches!(
                Package::open(&sample(pr)?),
                Err(Error::InvalidPackage)
            ));
        }
        // Values finer or larger than Word uses are read and stay in the file.
        for (pr, width, x) in [
            (
                r#"<d:tblW d:type="pct" d:w="17.0000001%"/>"#,
                Some(Percent(850)),
                None,
            ),
            (r#"<d:tblpPr d:tblpX="32768"/>"#, None, Some(31679)),
        ] {
            let bytes = sample(pr)?;
            let (package, doc) = Package::open(&bytes)?;
            let snapshot = doc.snapshot()?;
            let table = grid(&snapshot, 0)?;
            let layout = table.document_layout().unwrap();
            assert_eq!(layout.preferred_width, width);
            assert_eq!(layout.floating.map(|floating| floating.x), x);
            assert_eq!(
                part(&package.encode(&snapshot)?, MAIN)?,
                part(&bytes, MAIN)?
            );
        }
        for pr in [
            r#"<d:tblpPr/>"#,
            r#"<d:tblpPr d:tblpX="0" d:tblpY="0" d:horzAnchor="text" d:vertAnchor="page"/>"#,
        ] {
            let (_, doc) = Package::open(&sample(pr)?)?;
            let snapshot = doc.snapshot()?;
            assert!(
                grid(&snapshot, 0)?
                    .document_layout()
                    .and_then(|l| l.floating)
                    .is_none()
            );
        }
    }
    Ok(())
}

#[test]
fn preserving_geometry_when_resizing_and_rejecting_lossy_output() -> Result<()> {
    assert_eq!(Auto.resolve(3600), None);
    assert_eq!(Nil.resolve(3600), Some(0));
    assert_eq!(Twips(600).resolve(3600), Some(600));
    assert_eq!(Percent(1250).resolve(3600), Some(900));
    assert_eq!(MillionthsOfPercent(33_333_333).resolve(3600), Some(1200));
    assert_eq!(Percent(u32::MAX).resolve(u32::MAX), Some(u32::MAX));
    let mut grid = Grid::new(1, 2)?;
    grid.set_document_layout(TableLayout {
        preferred_width: Some(MillionthsOfPercent(75_000_000)),
        widths: vec![720, 0],
        margins: [Some(10), None, None, Some(30)],
        floating: Some(FloatingTable::default()),
        cells: [(
            (0, 1),
            CellLayout {
                preferred_width: Some(Twips(360)),
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    })?;
    let original = grid.clone();
    grid.insert_rows(0, 1)?;
    grid.insert_columns(1, 1)?;
    let layout = grid.document_layout().unwrap();
    assert_eq!(layout.preferred_width, Some(Percent(3750)));
    assert_eq!(layout.widths, [720, 720, 0]);
    assert_eq!(layout.cells[&(1, 2)].preferred_width, Some(Twips(360)));
    grid.delete_rows(0, 1)?;
    grid.delete_columns(1, 1)?;
    assert_eq!(grid, original);
    for position in [
        FloatingTable {
            align_x: Some(AnchorAlign::Center),
            x: 5,
            ..Default::default()
        },
        FloatingTable {
            horizontal: HorizontalOrigin::Character,
            ..Default::default()
        },
        FloatingTable {
            vertical: VerticalOrigin::Line,
            ..Default::default()
        },
    ] {
        let mut layout = grid.document_layout().unwrap().clone();
        layout.floating = Some(position);
        assert_eq!(
            grid.set_document_layout(layout),
            Err(eoc_model::TableError::InvalidLayout)
        );
        assert_eq!(grid, original);
    }
    assert!(matches!(
        create(Odt(OdfVersion::V1_4), grid.clone()),
        Err(Error::Unrepresentable)
    ));
    for position in [
        FloatingTable {
            y: 32767,
            ..Default::default()
        },
        FloatingTable {
            distances: [0, 32768, 0, 0],
            ..Default::default()
        },
    ] {
        let mut layout = grid.document_layout().unwrap().clone();
        layout.floating = Some(position);
        grid.set_document_layout(layout)?;
        for class in [Strict, Transitional] {
            assert!(matches!(
                create(Docx(class), grid.clone()),
                Err(Error::Unrepresentable)
            ));
        }
    }
    Ok(())
}
