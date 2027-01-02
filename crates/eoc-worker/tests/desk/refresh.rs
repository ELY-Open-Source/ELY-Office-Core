use super::*;
use eoc::desk::LostFields;

#[test]
fn a_refresh_names_the_fields_that_left_and_one_step_brings_them_back() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    let file = std::fs::read(folder.join("form_compact.xlsx")).unwrap();
    both(|trace| {
        trace.open(&file)?;
        let objects = trace.objects()?;
        let (report, data) = (objects[0].id, objects[1].id);
        let shown = |trace: &mut Trace| -> Result<Vec<String>> {
            let rows = 5..63;
            rows.map(|row| trace.text(EditTarget::Cell(cell(report, row, 0))))
                .collect()
        };
        let before = shown(trace)?;
        let heading = |column, text: &str| {
            Command::Transaction(vec![Operation::SetCell {
                cell: cell(data, 0, column),
                value: CellValue::Text(text.to_owned()),
            }])
        };
        // Any cell of the report will do.
        let refresh = || Command::RefreshPivot(cell(report, 8, 1));
        assert_eq!(trace.edit(refresh())?.lost_fields, LostFields::default());

        let renamed = trace.edit(heading(2, "Extra"))?;
        assert_eq!(renamed.lost_fields, LostFields::default());
        assert_eq!(shown(trace)?, before);
        let update = trace.edit(refresh())?;
        let lost = LostFields {
            names: vec!["Seller".to_owned()],
            more: 0,
        };
        assert_eq!(update.lost_fields, lost);
        assert_ne!(shown(trace)?, before);
        let revision = trace.revision;
        let again = trace.edit(refresh())?;
        assert_eq!(
            (again.lost_fields, trace.revision),
            (LostFields::default(), revision)
        );
        trace.edit(Command::Undo)?;
        assert_eq!(shown(trace)?, before);

        // Without its only value the report cannot be shown, and nothing changes.
        trace.edit(heading(4, "Other"))?;
        let revision = trace.revision;
        let refused = trace.edit(refresh()).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        assert!(refused.subject.place.is_some());
        assert_eq!((shown(trace)?, trace.revision), (before, revision));
        let outside = trace.edit(Command::RefreshPivot(cell(data, 0, 0)));
        let place = eoc_worker::Place::Cell { row: 0, column: 0 };
        assert_eq!(outside.unwrap_err().subject.place, Some(place));
        Ok(())
    });
}
