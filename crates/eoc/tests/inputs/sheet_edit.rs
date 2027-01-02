use super::*;
use eoc::model::{
    CalculatedValue, CellAddress, CellDirection, CellRange, CellValue, EMU_PER_LOGICAL_PX,
    EMU_PER_PT, GridPanes, SheetProtection, SheetVisibility, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc::table::{edit, organize, workbook};

fn workbooks() -> impl Iterator<Item = FileFormat> {
    formats().filter(|format| format.app() == Table)
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn reopen(session: &Session<'_>, snapshot: &Snapshot, format: FileFormat) -> Result<Snapshot> {
    let bytes = session.encode(snapshot, SaveTarget::NewFile)?;
    let mut copy = Session::default();
    let id = copy.open_bytes(&bytes)?;
    assert_eq!(copy.input(id)?, Input::Document(format));
    let doc = copy.document(id)?;
    assert!(!doc.is_modified()? && !doc.is_read_only());
    Ok(doc.snapshot()?)
}

#[test]
fn typed_values_do_not_depend_on_the_display_text_or_the_last_cell_position() -> Result<()> {
    for format in workbooks() {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let blank = doc.snapshot()?;
        let first = blank.model().order()[0];
        let values = [
            CellValue::Number(17.25),
            CellValue::Boolean(false),
            CellValue::Formula("=SUM(A1,2)".into()),
            CellValue::Text("=1+1".into()),
            CellValue::Text(String::new()),
            CellValue::Blank,
        ];
        let last = at(first, WORKSHEET_ROWS - 1, WORKSHEET_COLUMNS - 1);
        let edited = doc.edit(blank.version(), |tx| {
            for (column, value) in values.iter().enumerate() {
                edit::set_value(tx, at(first, 0, column as u32), value.clone())?;
            }
            edit::set_value(tx, last, CellValue::Number(-2.5))
        })?;
        let denied = doc.edit(edited.version(), |tx| {
            edit::set_value(tx, last, CellValue::Number(0.))?;
            edit::set_value(tx, at(first, 0, 2), CellValue::Formula("=1+".into()))
        });
        assert!(matches!(denied, Err(ModelError::InvalidFormula)));
        assert_eq!(doc.snapshot()?.version(), edited.version());
        let saved = reopen(&session, &edited, format)?;
        let saved_id = saved.model().order()[0];
        let grid = workbook::table(saved.model(), saved_id)?;
        for (column, value) in values.into_iter().enumerate() {
            assert_eq!(grid.value(0, column as u32), value, "{format:?} {column}");
        }
        assert_eq!(grid.value(last.row, last.column), CellValue::Number(-2.5));
        assert_eq!(grid.allocated_blocks(), 2);
        assert_eq!(saved.model().formula_cache(at(saved_id, 0, 2)), None);
        assert_eq!(workbook::table(blank.model(), first)?.cells().count(), 0);
        let undone = doc.undo(edited.version())?;
        check_contents(&reopen(&session, &undone, format)?, Table, None)?;
        let redone = doc.redo(undone.version())?;
        let again = reopen(&session, &redone, format)?;
        assert_eq!(
            workbook::table(again.model(), again.model().order()[0])?,
            grid
        );
    }
    Ok(())
}

#[test]
fn cross_sheet_formulas_and_scoped_names_follow_copies_and_a_renamed_target() -> Result<()> {
    for format in workbooks() {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let blank = doc.snapshot()?;
        let first = blank.model().order()[0];
        let staged = doc.edit(blank.version(), |tx| {
            edit::set_value(tx, at(first, 0, 0), CellValue::Number(17.))?;
            let other = workbook::add_sheet(tx, "B")?;
            workbook::define_name(tx, None, "ABC", "='Sheet1'!$A$1")?;
            workbook::define_name(tx, Some(other), "_A", "=3")?;
            edit::set_value(
                tx,
                at(other, 1, 0),
                CellValue::Formula("='Sheet1'!$A$1+ABC".into()),
            )?;
            workbook::copy_sheet(tx, other, "Data")?;
            workbook::set_visibility(tx, other, SheetVisibility::Hidden)?;
            workbook::move_sheet(tx, other, 0)
        })?;
        let bytes = session.encode(&staged, SaveTarget::NewFile)?;
        let mut loaded = Session::default();
        let id = loaded.open_bytes(&bytes)?;
        assert_eq!(loaded.input(id)?, Input::Document(format));
        let doc = loaded.document(id)?;
        let initial = doc.snapshot()?;
        let tabs = initial.model().order();
        assert_eq!(tabs.len(), 3);
        for (&tab, name) in tabs.iter().zip(["B", "Sheet1", "Data"]) {
            assert_eq!(initial.model().sheet(tab).unwrap().name, name);
        }
        assert_eq!(
            initial.model().sheet(tabs[0]).unwrap().visibility,
            SheetVisibility::Hidden
        );
        let conflict = doc.edit(initial.version(), |tx| {
            workbook::rename_sheet(tx, tabs[1], "data")
        });
        assert!(matches!(conflict, Err(ModelError::NameConflict)));
        let edited = doc.edit(initial.version(), |tx| {
            workbook::rename_sheet(tx, tabs[1], "A' B")?;
            workbook::move_sheet(tx, tabs[2], 0)?;
            workbook::set_visibility(tx, tabs[0], SheetVisibility::Visible)
        })?;
        let saved = reopen(&loaded, &edited, format)?;
        let model = saved.model();
        let ids = model.order();
        assert_eq!(ids.len(), 3);
        assert_eq!(
            model.defined_name(None, "ABC").unwrap().formula,
            "='A'' B'!$A$1"
        );
        for (&tab, name) in ids.iter().zip(["Data", "B", "A' B"]) {
            let sheet = model.sheet(tab).unwrap();
            assert_eq!(sheet.name, name);
            assert_eq!(sheet.visibility, SheetVisibility::Visible);
        }
        for &tab in &ids[..2] {
            assert_eq!(model.defined_name(Some(tab), "_A").unwrap().formula, "=3");
            assert_eq!(
                workbook::table(model, tab)?.formula(1, 0),
                Some("='A'' B'!$A$1+ABC")
            );
        }
        assert!(model.defined_name(Some(ids[2]), "_A").is_none());
        assert_eq!(
            workbook::table(model, ids[2])?.value(0, 0),
            CellValue::Number(17.)
        );
        let undone = doc.undo(edited.version())?;
        let restored = reopen(&loaded, &undone, format)?;
        // Excel files keep a formula as it was typed, OpenDocument files write it in their own notation.
        let sheet = if matches!(format, FileFormat::Xlsx(_)) {
            "'Sheet1'"
        } else {
            "Sheet1"
        };
        let model = restored.model();
        assert_eq!(
            model.sheet(model.order()[0]).unwrap().visibility,
            SheetVisibility::Hidden
        );
        assert_eq!(
            model.defined_name(None, "ABC").unwrap().formula,
            format!("={sheet}!$A$1")
        );
        assert_eq!(
            workbook::table(model, model.order()[2])?.formula(1, 0),
            Some(format!("={sheet}!$A$1+ABC").as_str())
        );
    }
    Ok(())
}

#[test]
fn merging_and_splitting_after_reopen_keep_the_typed_anchor_and_adjacent_text() -> Result<()> {
    for format in workbooks() {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let blank = doc.snapshot()?;
        let first = blank.model().order()[0];
        let merged = doc.edit(blank.version(), |tx| {
            edit::set_value(tx, at(first, 1, 1), CellValue::Number(17.))?;
            edit::set_value(tx, at(first, 2, 4), CellValue::Text(ORIGINAL.into()))?;
            edit::merge(
                tx,
                CellRange {
                    table: first,
                    first_row: 1,
                    first_column: 1,
                    row_count: 2,
                    column_count: 3,
                },
            )
        })?;
        let bytes = session.encode(&merged, SaveTarget::NewFile)?;
        let mut loaded = Session::default();
        let input = loaded.open_bytes(&bytes)?;
        let doc = loaded.document(input)?;
        let before = doc.snapshot()?;
        let table = before.model().order()[0];
        let data = workbook::table(before.model(), table)?;
        let anchor = data.cell(1, 1).unwrap();
        assert_eq!((anchor.row_span, anchor.column_span), (2, 3));
        assert!(!data.is_anchor(2, 3));
        assert_eq!(data.value(1, 1), CellValue::Number(17.));
        let other = at(table, 2, 3);
        assert!(
            doc.edit(before.version(), |tx| edit::set_value(
                tx,
                other,
                CellValue::Boolean(true)
            ))
            .is_err()
        );
        let split = doc.edit(before.version(), |tx| {
            edit::split(tx, at(table, 1, 1))?;
            edit::set_value(tx, other, CellValue::Boolean(true))
        })?;
        let after = reopen(&loaded, &split, format)?;
        let data = workbook::table(after.model(), after.model().order()[0])?;
        assert_eq!(data.merged_cells().count(), 0);
        assert!(data.is_anchor(2, 3));
        assert_eq!(data.value(1, 1), CellValue::Number(17.));
        assert_eq!(data.value(2, 3), CellValue::Boolean(true));
        assert_eq!(data.value(2, 4), CellValue::Text(ORIGINAL.into()));
        let restored = reopen(&loaded, &doc.undo(split.version())?, format)?;
        let data = workbook::table(restored.model(), restored.model().order()[0])?;
        assert!(!data.is_anchor(2, 3));
        assert_eq!(data.value(1, 1), CellValue::Number(17.));
    }
    Ok(())
}

#[test]
fn view_geometry_and_cell_formatting_survive_sheet_protection() -> Result<()> {
    for format in workbooks() {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let blank = doc.snapshot()?;
        let table = blank.model().order()[0];
        let current = doc.edit(blank.version(), |tx| {
            edit::set_value(tx, at(table, 0, 0), CellValue::Text(ORIGINAL.into()))?;
            edit::set_value(tx, at(table, 0, 1), CellValue::Text(REVISED.into()))?;
            edit::configure(tx, table, |grid| {
                grid.rtl = true;
                grid.freeze(2, 1)?;
                grid.rows.set_size(2..4, Some(18 * EMU_PER_PT as u64))?;
                grid.columns
                    .set_size(1..3, Some(80 * EMU_PER_LOGICAL_PX as u64))?;
                grid.rows.set_hidden(7..9, true)?;
                grid.set_wrap(0..1, 0..1, true)?;
                grid.set_direction(0..1, 0..1, CellDirection::RightToLeft)?;
                grid.set_direction(0..1, 1..2, CellDirection::TopToBottom)?;
                grid.set_locked(0..1, 1..2, false)?;
                grid.set_concealed(0..1, 1..3, true)
            })
        })?;
        let locked = doc.edit(current.version(), |tx| {
            workbook::protect_sheet(tx, table, true)
        })?;
        let bytes = session.encode(&locked, SaveTarget::NewFile)?;
        let mut loaded = Session::default();
        let input = loaded.open_bytes(&bytes)?;
        let doc = loaded.document(input)?;
        let before = doc.snapshot()?;
        let model = before.model();
        let first = model.order()[0];
        let grid = workbook::table(model, first)?.grid().unwrap();
        assert_eq!(
            Some(grid),
            workbook::table(current.model(), table)?.grid(),
            "{format:?}"
        );
        assert!(grid.rtl);
        assert_eq!(
            grid.panes(),
            GridPanes::Frozen {
                rows: 2,
                columns: 1
            }
        );
        assert!(grid.is_wrapped(0, 0));
        assert_eq!(grid.direction(0, 0), CellDirection::RightToLeft);
        assert_eq!(grid.direction(0, 1), CellDirection::TopToBottom);
        assert_eq!(
            model.sheet(first).unwrap().protection,
            SheetProtection::Locked
        );
        assert!(grid.is_locked(0, 0));
        assert!(!grid.is_locked(0, 1));
        assert!(!grid.is_concealed(0, 0) && grid.is_concealed(0, 1) && grid.is_concealed(0, 2));
        let denied = doc.edit(before.version(), |tx| {
            edit::set_value(tx, at(first, 0, 0), CellValue::Number(1.))
        });
        assert!(matches!(denied, Err(ModelError::Restricted { .. })));
        let changed = doc.edit(before.version(), |tx| {
            edit::set_value(tx, at(first, 0, 1), CellValue::Number(2.))
        })?;
        let read = reopen(&loaded, &changed, format)?;
        let data = workbook::table(read.model(), read.model().order()[0])?;
        assert_eq!(data.value(0, 0), CellValue::Text(ORIGINAL.into()));
        assert_eq!(data.value(0, 1), CellValue::Number(2.));
        assert_eq!(data.grid(), Some(grid));
        let undone = doc.undo(changed.version())?;
        let read = reopen(&loaded, &undone, format)?;
        assert_eq!(
            workbook::table(read.model(), read.model().order()[0])?.value(0, 1),
            CellValue::Text(REVISED.into())
        );
    }
    Ok(())
}

#[test]
fn a_protected_sheet_keeps_hidden_formulas_from_every_reader() -> Result<()> {
    for format in workbooks() {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let blank = doc.snapshot()?;
        let sheet = blank.model().order()[0];
        let made = doc.edit(blank.version(), |tx| {
            edit::set_value(tx, at(sheet, 0, 0), CellValue::Number(20.))?;
            for (row, text) in [(1, "=A1*2"), (2, "=A1*3")] {
                edit::set_value(tx, at(sheet, row, 0), CellValue::Formula(text.into()))?;
            }
            edit::configure(tx, sheet, |grid| grid.set_concealed(1..2, 0..1, true))
        })?;
        let round = doc.begin_calculation(made.version())?;
        let results = [(1, 40.), (2, 60.)];
        let results = results.map(|(row, n)| (at(sheet, row, 0), CalculatedValue::Number(n)));
        let known = doc.publish_calculation(round, results)?;
        let bytes = session.encode(&known, SaveTarget::NewFile)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let sheet = doc.snapshot()?.model().order()[0];
        let shut = doc.edit(doc.snapshot()?.version(), |tx| {
            workbook::protect_sheet(tx, sheet, true)
        })?;
        let bytes = session.encode(&shut, SaveTarget::NewFile)?;

        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let range = CellRange {
            table: sheet,
            first_row: 0,
            first_column: 0,
            row_count: 3,
            column_count: 1,
        };
        let seen = |version| -> Result<Vec<_>> {
            let cells = session.region(version, range).unwrap().value.cells;
            Ok(cells
                .into_iter()
                .map(|cell| (cell.value, cell.result))
                .collect())
        };
        let formula = |text: &str| CellValue::Formula(text.into());
        let hits = |snapshot: &Snapshot| {
            let query = organize::Find {
                text: "A1",
                search_in: organize::SearchIn::Formulas,
                whole_cell: false,
                case_sensitive: false,
            };
            organize::find(snapshot, range, query, 10)
        };
        let cells = seen(start.version())?;
        assert_eq!(cells[1], (formula(""), Some(CalculatedValue::Number(40.))));
        assert_eq!(
            cells[2],
            (formula("=A1*3"), Some(CalculatedValue::Number(60.)))
        );
        assert_eq!(hits(&start)?, [at(sheet, 2, 0)]);

        // Within one workbook a hidden formula gives its value as well.
        let place = |base: &Snapshot, table, column| {
            let copied = organize::CopiedCells {
                source: base,
                range,
                address: None,
                above: organize::Arriving::default(),
            };
            let limits = organize::PasteLimits {
                cells: 100,
                excel: false,
            };
            let selected = CellRange {
                table,
                first_column: column,
                row_count: 1,
                ..range
            };
            organize::paste_cells(doc, base.version(), copied, selected, limits)
        };
        assert!(matches!(
            place(&start, sheet, 2),
            Err(ModelError::Restricted { .. })
        ));
        let open = doc.edit(start.version(), |tx| {
            workbook::protect_sheet(tx, sheet, false)?;
            workbook::add_sheet(tx, "free").map(drop)
        })?;
        assert_eq!(seen(open.version())?[1].0, formula("=A1*2"));
        assert_eq!(hits(&open)?.len(), 2);
        let other = open.model().order()[1];
        let known = |base: &Snapshot| -> Result<Snapshot> {
            let round = doc.begin_calculation(base.version())?;
            let results = [(1, 40.), (2, 60.)];
            let results = results.map(|(row, n)| (at(sheet, row, 0), CalculatedValue::Number(n)));
            Ok(doc.publish_calculation(round, results)?)
        };
        let paste = |base: &Snapshot| -> Result<Vec<_>> {
            let next = place(base, other, 0)?.snapshot;
            let table = workbook::table(next.model(), other)?;
            Ok((1..3).map(|row| table.value(row, 0)).collect())
        };
        assert_eq!(paste(&open)?, [formula("=A1*2"), formula("=A1*3")]);
        let shut = doc.edit(doc.snapshot()?.version(), |tx| {
            workbook::protect_sheet(tx, sheet, true)
        })?;
        assert_eq!(
            paste(&known(&shut)?)?,
            [CellValue::Number(40.), formula("=A1*3")],
            "{format:?}"
        );

        // Shown again and hidden elsewhere, next to a lock that stays.
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let open = doc.edit(start.version(), |tx| {
            workbook::protect_sheet(tx, sheet, false)
        })?;
        let moved = doc.edit(open.version(), |tx| {
            edit::configure(tx, sheet, |grid| {
                grid.set_concealed(1..2, 0..1, false)?;
                grid.set_concealed(2..3, 0..1, true)?;
                grid.set_locked(2..3, 0..1, false)
            })
        })?;
        let read = reopen(&session, &moved, format)?;
        let table = workbook::table(read.model(), read.model().order()[0])?;
        let grid = table.grid().unwrap();
        assert_eq!(grid.concealed().collect::<Vec<_>>(), [(2..3, 0..1)]);
        assert_eq!(grid.unlocked().collect::<Vec<_>>(), [(2..3, 0..1)]);
        // Nothing but this attribute changes.
        let bare = doc.edit(moved.version(), |tx| {
            edit::configure(tx, sheet, |grid| grid.set_concealed(2..3, 0..1, false))
        })?;
        let read = reopen(&session, &bare, format)?;
        let table = workbook::table(read.model(), read.model().order()[0])?;
        assert_eq!(table.grid().unwrap().concealed().count(), 0);
    }
    Ok(())
}

fn template(format: FileFormat) -> Result<Vec<u8>> {
    match format {
        Xlsx(class) => openxml(
            Table,
            class,
            "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml",
        ),
        Ods(version) => {
            let number = match version {
                OdfVersion::V1_2 => "1.2",
                OdfVersion::V1_3 => "1.3",
                OdfVersion::V1_4 | OdfVersion::V1_4Extended => "1.4",
            };
            let bytes = odf(
                Table,
                "application/vnd.oasis.opendocument.spreadsheet",
                number,
            )?;
            if version != OdfVersion::V1_4Extended {
                return Ok(bytes);
            }
            let extra = r#"<s:style s:name="g1" s:family="graphic"><s:graphic-properties
                xmlns:ext="urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0"
                ext:allow-overlap="true"/></s:style>"#;
            let styles = part(&bytes, "styles.xml")?.replace(
                "</o:automatic-styles>",
                &format!("{extra}</o:automatic-styles>"),
            );
            with_parts(&bytes, &[("styles.xml", styles.as_bytes())])
        }
        _ => Err(Error::Unsupported),
    }
}

#[test]
fn xltx_and_ots_produce_editable_native_copies_with_their_original_profile() -> Result<()> {
    for format in workbooks() {
        let bytes = template(format)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        assert_eq!(session.input(id)?, Input::Template(format));
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        let other = initial.model().order()[1];
        let current = doc.edit(initial.version(), |tx| {
            edit::set_value(tx, at(other, 0, 0), CellValue::Number(17.))?;
            edit::set_value(tx, at(other, 1, 0), CellValue::Formula("=A1+2".into()))
        })?;
        assert_eq!(
            session.encode(&current, SaveTarget::Original),
            Err(Error::NeedsNewFile)
        );
        let saved = session.encode(&current, SaveTarget::NewFile)?;
        if matches!(format, Ods(_)) {
            assert_eq!(part(&saved, "styles.xml")?, part(&bytes, "styles.xml")?);
            assert_eq!(
                part(&saved, "mimetype")?,
                "application/vnd.oasis.opendocument.spreadsheet"
            );
        } else {
            assert_eq!(part(&saved, "grid/s.xml")?, part(&bytes, "grid/s.xml")?);
            assert_eq!(part(&saved, "grid/z.xml")?, part(&bytes, "grid/z.xml")?);
        }
        let mut copy = Session::default();
        let id = copy.open_bytes(&saved)?;
        assert_eq!(copy.input(id)?, Input::Document(format));
        let reopened = copy.document(id)?.snapshot()?;
        let model = reopened.model();
        let ids = model.order();
        assert_eq!(ids.len(), 2);
        assert_eq!(model.sheet(ids[0]).unwrap().name, ORIGINAL);
        assert_eq!(model.sheet(ids[1]).unwrap().name, REVISED);
        assert_eq!(
            workbook::table(model, ids[0])?.value(2, 1),
            CellValue::Text(ORIGINAL.into())
        );
        let data = workbook::table(model, ids[1])?;
        assert_eq!(data.value(0, 0), CellValue::Number(17.));
        assert_eq!(data.formula(1, 0), Some("=A1+2"));
        assert_eq!(workbook::table(initial.model(), other)?.cells().count(), 0);
        assert!(doc.is_modified()?);
    }
    Ok(())
}

#[test]
fn removing_plain_protection_releases_cells_and_undo_reinstates_it() -> Result<()> {
    use eoc::model::Capability;
    for format in workbooks() {
        let mut create = Session::default();
        let id = create.create(format)?;
        let doc = create.document(id)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let locked = doc.edit(start.version(), |tx| {
            edit::set_value(tx, at(id, 0, 0), CellValue::Number(1.0))?;
            edit::set_value(tx, at(id, 0, 1), CellValue::Formula("=A1+1".into()))?;
            workbook::protect_sheet(tx, id, true)
        })?;
        let mut session = Session::default();
        let id = session.open_bytes(&create.encode(&locked, SaveTarget::NewFile)?)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let a = at(id, 0, 0);
        assert_eq!(
            before.model().cell_capability(a)?,
            Capability::ReadOnly,
            "{format:?}"
        );
        let open = doc.edit(before.version(), |tx| {
            workbook::protect_sheet(tx, id, false)
        })?;
        assert_eq!(open.model().cell_capability(a)?, Capability::Editable);
        let changed = doc.edit(open.version(), |tx| {
            edit::set_value(tx, a, CellValue::Number(17.))
        })?;
        let saved = reopen(&session, &changed, format)?;
        let other = saved.model().order()[0];
        assert_eq!(
            saved.model().sheet(other).unwrap().protection,
            SheetProtection::None
        );
        let grid = workbook::table(saved.model(), other)?;
        assert_eq!(grid.value(0, 0), CellValue::Number(17.));
        assert_eq!(grid.formula(0, 1), Some("=A1+1"));
        let old = doc.undo(changed.version())?;
        let again = doc.undo(old.version())?;
        assert_eq!(again.model().cell_capability(a)?, Capability::ReadOnly);
        assert!(matches!(
            doc.edit(again.version(), |tx| edit::set_value(
                tx,
                a,
                CellValue::Blank
            )),
            Err(ModelError::Restricted { .. })
        ));
        let restored = reopen(&session, &again, format)?;
        let t = restored.model().order()[0];
        assert_eq!(
            restored.model().cell_capability(at(t, 0, 0))?,
            Capability::ReadOnly
        );
        assert_eq!(
            workbook::table(restored.model(), t)?.value(0, 0),
            CellValue::Number(1.)
        );
    }
    Ok(())
}

// Measured in Excel 16.0.20625 on a screen at 150 %: without a view a row of 40 points opens with 26.7.
#[test]
fn every_new_worksheet_has_the_view_that_excel_needs_for_its_row_heights() -> Result<()> {
    let view = r#"<sheetView workbookViewId="0""#;
    for format in [Xlsx(Strict), Xlsx(Transitional), Ods(OdfVersion::V1_4)] {
        let mut session = Session::default();
        let file = session.create(format)?;
        let doc = session.document(file)?;
        let blank = doc.snapshot()?;
        let state = doc.edit(blank.version(), |tx| {
            let added = workbook::add_sheet(tx, "B")?;
            edit::set_value(
                tx,
                CellAddress {
                    table: added,
                    row: 0,
                    column: 0,
                },
                CellValue::Number(1.),
            )
        })?;
        let mut files = Vec::new();
        if matches!(format, Xlsx(_)) {
            files.push(session.encode(&state, SaveTarget::NewFile)?);
        }
        for target in [Xlsx(Strict), Xlsx(Transitional)] {
            if target != format {
                let plan = session.plan_conversion(&state, target)?;
                files.push(plan.encode_confirmed()?);
            }
        }
        for bytes in files {
            for sheet in ["xl/worksheets/sheet1.xml", "xl/worksheets/sheet2.xml"] {
                let text = part(&bytes, sheet)?;
                assert_eq!(text.matches(view).count(), 1, "{format:?} {sheet}: {text}");
            }
        }
    }
    Ok(())
}
