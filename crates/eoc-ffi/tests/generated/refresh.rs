use super::*;

/// Renames a column, refreshes the report and returns the names of the fields that left.
fn refreshed(
    objects: &Texts,
    edit: impl Fn(&eoc_edit) -> eoc_status,
    refresh: impl Fn(&eoc_target, &mut eoc_buffer, &mut u64) -> eoc_status,
) -> Vec<u8> {
    let place = |object, row, column| eoc_target {
        object,
        row,
        column,
        kind: EOC_TARGET_CELL,
        reserved: 0,
    };
    let (report, data) = (objects[0].0, objects[1].0);
    let mut heading: eoc_edit = sized();
    (heading.kind, heading.value_kind) = (EOC_EDIT_SET_CELL, EOC_VALUE_TEXT);
    heading.target = place(data, 0, 2);
    (heading.text, heading.text_length) = (c"Extra".as_ptr(), 5);
    must(edit(&heading));
    let (mut names, mut more) = (0, 9);
    assert_eq!(
        refresh(&place(data, 0, 0), &mut names, &mut more),
        EOC_CONFLICT
    );
    must(refresh(&place(report, 8, 1), &mut names, &mut more));
    assert_eq!(more, 0);
    taken(names)
}

#[test]
fn a_refresh_names_lost_fields_here_and_in_a_worker() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    let bytes = fs::read(fixtures.join("form_compact.xlsx")).unwrap();
    let (host, folder) = (Host::new(), scratch("refresh"));
    let paper = host.open(&bytes).unwrap();
    let names = refreshed(
        &paper.objects(),
        |edit| {
            let (now, mut next) = (paper.revision(), paper.revision());
            // SAFETY: The values are readable, the revision is writable and no objects are asked for.
            unsafe { eoc_document_edit(paper.0, &now, edit, 1, null_mut(), &mut next) }
        },
        |report, names, more| {
            let (now, mut next) = (paper.revision(), paper.revision());
            // SAFETY: The values are readable and the others writable.
            unsafe { eoc_document_refresh_pivot(paper.0, &now, report, &mut next, names, more) }
        },
    );
    assert_eq!(names, b"Seller\0");
    let desk = Desk::new(&host, &folder, EOC_APP_TABLE);
    let (mut document, length) = (0, bytes.len() as u64);
    // SAFETY: The bytes are readable, there is no credential, and the number is writable.
    must(unsafe {
        eoc_worker_open_bytes(desk.0, bytes.as_ptr(), length, null(), 0, &mut document)
    });
    let names = refreshed(
        &desk.objects(document),
        |edit| {
            let now = desk.info(document).revision;
            let mut next = now;
            // SAFETY: The values are readable, the revision is writable and no objects are asked for.
            unsafe { eoc_worker_edit(desk.0, document, &now, edit, 1, null_mut(), &mut next) }
        },
        |report, names, more| {
            let now = desk.info(document).revision;
            let mut next = now;
            // SAFETY: The values are readable and the others writable.
            unsafe {
                eoc_worker_refresh_pivot(desk.0, document, &now, report, &mut next, names, more)
            }
        },
    );
    assert_eq!(names, b"Seller\0");
    must(eoc_worker_discard_document(desk.0, document));
}
