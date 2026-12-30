use super::*;

fn row(tab: &mut Vec<u8>, row: u16, flags: u8) {
    let mut payload = [0; 16];
    payload[..2].copy_from_slice(&row.to_le_bytes());
    payload[4..6].copy_from_slice(&5u16.to_le_bytes());
    payload[6..8].copy_from_slice(&300u16.to_le_bytes());
    payload[12] = flags;
    payload[13] = 1;
    record(tab, 0x0208, &payload);
}

fn sample(merged: [u16; 4], pending: bool, visible_formula: bool) -> Result<Vec<u8>> {
    let mut tab = bof(WORKSHEET);
    if pending {
        record(&mut tab, 0x005e, &[0, 0]);
    }
    record(&mut tab, WS_BOOL, &[0xc1, 4]);
    record(&mut tab, 0x0012, &[1, 0]);
    record(&mut tab, 0x0055, &[8, 0]);
    record(&mut tab, 0x007d, &[1, 0, 2, 0, 0, 8, 0, 0, 1, 0, 0, 0]);
    record(&mut tab, 0x0200, &dimensions((0, 0), (7, 5)));
    for (index, flags) in [
        (0, 0x20),
        (1, 0),
        (2, 0),
        (3, 0x20),
        (4, 1),
        (5, 0x10),
        (6, 0),
    ] {
        row(&mut tab, index, flags);
    }
    cell(&mut tab, 0x0205, 0, 0, &[7, 1]);
    for (col, ch) in [(0, b'A'), (1, b'A'), (3, b'D'), (4, b'E')] {
        cell(&mut tab, 0x0204, 1, col, &[1, 0, 0, ch]);
    }
    cell(&mut tab, 0x0204, 2, 0, &[1, 0, 0, b'B']);
    let mut expression = 12000f64.to_le_bytes().to_vec();
    expression.extend([0; 6]);
    expression.extend([3, 0, 0x1e, 0xe0, 0x2e]);
    cell(&mut tab, 0x0006, 2, 1, &expression);
    if visible_formula {
        cell(&mut tab, 0x0006, 2, 3, &expression);
    } else {
        cell(&mut tab, 0x0203, 2, 3, &12000f64.to_le_bytes());
    }
    cell(&mut tab, 0x0205, 2, 4, &[1, 0]);
    cell(&mut tab, 0x0205, 3, 0, &[7, 1]);
    cell(&mut tab, 0x0205, 4, 0, &[7, 1]);
    cell(&mut tab, 0x0204, 6, 0, &[1, 0, 0, b'A']);
    cell(&mut tab, 0x0203, 6, 3, &8000f64.to_le_bytes());
    record(&mut tab, 0x023e, &[0; 18]);
    record(&mut tab, 0x00e5, &ranges(&[merged]));
    record(&mut tab, EOF, &[]);
    source(&[("Data", 0, tab)], &[])
}

#[test]
fn protected_cells_are_read_but_hidden_and_collapsed_records_are_excluded() -> Result<()> {
    for (pending, visible_formula) in [(false, true), (true, false)] {
        let bytes = sample([5, 5, 1, 2], pending, visible_formula)?;
        let data = MergeData::worksheet(&bytes, "Data")?;
        assert_eq!(data.headers(), ["A", "D", "E"]);
        assert_eq!(data.record_count(), 3);
        assert_eq!(data.value(1, 0)?, "B");
        assert_eq!(data.value(1, 1)?, "12000");
        assert_eq!(data.value(1, 2)?, "TRUE");
        assert_eq!(data.value(2, 0)?, "");
        assert_eq!(data.value(3, 0)?, "A");
        assert_eq!(data.value(3, 1)?, "8000");
        assert_eq!(data.value(3, 3), Err(Error::InvalidRange));
    }
    for rejected in [
        sample([5, 5, 1, 2], true, true)?,
        sample([5, 5, 2, 3], false, true)?,
    ] {
        assert_eq!(
            MergeData::worksheet(&rejected, "Data").unwrap_err(),
            Error::Unrepresentable
        );
    }
    Ok(())
}

#[test]
fn hidden_tracks_still_require_valid_biff_dimensions_and_unique_rows() -> Result<()> {
    let mut rows = Vec::new();
    row(&mut rows, 0, 0x20);
    row(&mut rows, 0, 0x20);
    assert_eq!(one(&rows, &[]), Err(Error::InvalidPackage));
    let mut inverted = Vec::new();
    record(&mut inverted, 0x007d, &[2, 0, 1, 0, 0, 8, 0, 0, 1, 0, 0, 0]);
    assert_eq!(one(&inverted, &[]), Err(Error::InvalidPackage));
    Ok(())
}
