mod formats;
mod import;
mod visible;

use std::io::Write;

use super::*;
use crate::MergeData;

fn record(bytes: &mut Vec<u8>, kind: u16, payload: &[u8]) {
    bytes.extend(kind.to_le_bytes());
    bytes.extend(u16::try_from(payload.len()).unwrap().to_le_bytes());
    bytes.extend(payload);
}

fn bof(kind: u16) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut data = vec![0, 6];
    data.extend(kind.to_le_bytes());
    data.extend([0xbb, 0x0d, 0xcc, 0x07, 0x41, 0, 0, 0, 6, 0, 0, 0]);
    record(&mut bytes, 0x0809, &data);
    bytes
}

fn unicode(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn cell(bytes: &mut Vec<u8>, kind: u16, row: u16, col: u16, value: &[u8]) {
    let mut data = row.to_le_bytes().to_vec();
    data.extend(col.to_le_bytes());
    data.extend(0u16.to_le_bytes());
    data.extend(value);
    record(bytes, kind, &data);
}

fn dimensions(first: (u32, u16), end: (u32, u16)) -> Vec<u8> {
    let mut data = first.0.to_le_bytes().to_vec();
    data.extend(end.0.to_le_bytes());
    data.extend(first.1.to_le_bytes());
    data.extend(end.1.to_le_bytes());
    data.extend([0, 0]);
    data
}

fn worksheet(bounds: &[u8], rows: &[u8]) -> Vec<u8> {
    worksheet_with_merges(bounds, rows, &[])
}

fn worksheet_with_merges(bounds: &[u8], rows: &[u8], groups: &[&[u8]]) -> Vec<u8> {
    let mut result = bof(0x0010);
    record(&mut result, 0x0081, &[0xc1, 0x04]);
    record(&mut result, 0x0200, bounds);
    result.extend(rows);
    record(&mut result, 0x023e, &[0; 18]);
    for data in groups {
        record(&mut result, 0x00e5, data);
    }
    record(&mut result, 0x000a, &[]);
    result
}

fn plain(rows: &[u8]) -> Vec<u8> {
    worksheet(&dimensions((0, 0), (5, 8)), rows)
}

fn book(sheets: &[(&str, u16, Vec<u8>)], globals: &[u8]) -> Vec<u8> {
    let mut result = bof(0x0005);
    record(&mut result, 0x0042, &1200u16.to_le_bytes());
    record(&mut result, 0x003d, &[0; 18]);
    record(&mut result, 0x00e0, &[0; 20]);
    let mut pointers = Vec::new();
    for (name, flags, _) in sheets {
        let mut data = vec![0; 4];
        data.extend(flags.to_le_bytes());
        data.push(u8::try_from(name.encode_utf16().count()).unwrap());
        data.push(u8::from(!name.is_ascii()));
        if name.is_ascii() {
            data.extend(name.as_bytes());
        } else {
            data.extend(unicode(name));
        }
        pointers.push(result.len() + 4);
        record(&mut result, 0x0085, &data);
    }
    result.extend(globals);
    record(&mut result, 0x000a, &[]);
    for (at, (_, _, content)) in pointers.into_iter().zip(sheets) {
        let pos = u32::try_from(result.len()).unwrap();
        result[at..at + 4].copy_from_slice(&pos.to_le_bytes());
        result.extend(content);
    }
    result
}

fn ole(stream: &str, bytes: &[u8]) -> Result<Vec<u8>> {
    let mut file = CompoundFile::create(Cursor::new(Vec::new()))?;
    file.create_stream(stream)?.write_all(bytes)?;
    file.flush()?;
    Ok(file.into_inner().into_inner())
}

fn source(sheets: &[(&str, u16, Vec<u8>)], globals: &[u8]) -> Result<Vec<u8>> {
    ole("Workbook", &book(sheets, globals))
}

fn one(rows: &[u8], globals: &[u8]) -> Result<Table> {
    let file = source(&[("Data", 0, plain(rows))], globals)?;
    read(&file, "Data")
}

fn text(table: &Table, row: u32, col: u32) -> &str {
    &table.cell(row, col).unwrap().text
}

#[test]
fn selected_tab_keeps_headers_offsets_blank_rows_and_rk_values() -> Result<()> {
    let mut globals = Vec::new();
    record(
        &mut globals,
        0x00fc,
        &[3, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, b'A', 1, 0, 0, b'D'],
    );
    let mut rows = Vec::new();
    cell(&mut rows, 0x00fd, 0, 0, &0u32.to_le_bytes());
    cell(&mut rows, 0x00fd, 0, 3, &1u32.to_le_bytes());
    cell(&mut rows, 0x00fd, 2, 0, &0u32.to_le_bytes());
    cell(&mut rows, 0x0203, 2, 3, &12000f64.to_le_bytes());
    cell(&mut rows, 0x0205, 2, 4, &[1, 0]);
    cell(&mut rows, 0x0205, 2, 5, &[0, 0]);
    cell(&mut rows, 0x0201, 3, 0, &[]);
    record(&mut rows, 0x00be, &[3, 0, 1, 0, 0, 0, 0, 0, 2, 0]);
    cell(
        &mut rows,
        0x027e,
        4,
        0,
        &((-1234i32 << 2) | 3).to_le_bytes(),
    );
    let mut packed = vec![4, 0, 1, 0, 0, 0];
    packed.extend(((8000u32 << 2) | 2).to_le_bytes());
    packed.extend([0, 0]);
    packed.extend(0x3ff8_0000u32.to_le_bytes());
    packed.extend([0, 0]);
    packed.extend(0x4059_0001u32.to_le_bytes());
    packed.extend([3, 0]);
    record(&mut rows, 0x00bd, &packed);
    let mut chart = bof(0x0020);
    cell(&mut chart, 0x0203, 2, 3, &3f64.to_le_bytes());
    record(&mut chart, 0x000a, &[]);
    rows.extend(chart);
    let mut other = Vec::new();
    cell(&mut other, 0x0203, 0, 0, &5f64.to_le_bytes());
    let file = source(
        &[("Data", 0, plain(&other)), ("形式", 0, plain(&rows))],
        &globals,
    )?;
    assert_eq!(text(&read(&file, "Data")?, 0, 0), "5");
    let table = read(&file, "形式")?;
    assert_eq!((table.rows(), table.columns()), (5, 8));
    assert_eq!(text(&table, 0, 0), "A");
    assert_eq!(text(&table, 0, 3), "D");
    assert_eq!(text(&table, 2, 0), "A");
    assert_eq!(text(&table, 2, 3), "12000");
    assert_eq!(text(&table, 2, 4), "TRUE");
    assert_eq!(text(&table, 2, 5), "FALSE");
    assert_eq!(text(&table, 4, 0), "-12.34");
    assert_eq!(text(&table, 4, 1), "8000");
    assert_eq!(text(&table, 4, 2), "1.5");
    assert_eq!(text(&table, 4, 3), "1");
    assert_eq!(table.cells().count(), 10);
    assert!(table.cell(1, 0).is_none() && table.cell(3, 2).is_none());
    Ok(())
}

#[test]
fn continued_sst_switches_encoding_and_starts_a_new_string_at_a_record_boundary() -> Result<()> {
    let mut global = Vec::new();
    let mut data = vec![3, 0, 0, 0, 3, 0, 0, 0];
    data.extend(8215u16.to_le_bytes());
    data.push(0);
    data.resize(8224, b'1');
    record(&mut global, 0x00fc, &data);
    let mut more = vec![1];
    more.extend(unicode("形式"));
    record(&mut global, 0x003c, &more);
    let mut rich = vec![3, 0, 9, 2, 0];
    rich.extend(unicode("形势"));
    record(&mut global, 0x003c, &rich);
    record(
        &mut global,
        0x003c,
        &[0, b'2', 0, 0, 0, 0, 2, 0, 1, 0, 1, 0, 0, 0xe9],
    );
    let mut rows = Vec::new();
    for i in 0..3u16 {
        cell(&mut rows, 0x00fd, i, 0, &u32::from(i).to_le_bytes());
    }
    let file = source(&[("Data", 0, plain(&rows))], &global)?;
    assert!(workbook_stream(&file)?.len() >= 4096);
    let data = MergeData::worksheet(&file, "Data")?;
    assert_eq!(data.headers(), &[format!("{}形式", "1".repeat(8213))]);
    assert_eq!(data.record_count(), 2);
    assert_eq!(data.value(1, 0)?, "形势2");
    assert_eq!(data.value(2, 0)?, "\u{e9}");
    Ok(())
}

fn ranges(items: &[[u16; 4]]) -> Vec<u8> {
    let mut payload = u16::try_from(items.len()).unwrap().to_le_bytes().to_vec();
    for item in items {
        payload.extend(item.iter().copied().flat_map(u16::to_le_bytes));
    }
    payload
}

fn merge_book(groups: &[&[u8]]) -> Result<Vec<u8>> {
    let mut global = Vec::new();
    record(
        &mut global,
        0x00fc,
        &[2, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, b'A'],
    );
    let mut rows = Vec::new();
    cell(&mut rows, 0x00fd, 0, 0, &0u32.to_le_bytes());
    cell(&mut rows, 0x0203, 2, 0, &12000f64.to_le_bytes());
    let sheet = worksheet_with_merges(&dimensions((0, 0), (2048, 8)), &rows, groups);
    source(&[("D", 0, sheet), ("Data", 0, plain(&rows))], &global)
}

#[test]
fn only_cross_cell_merges_on_the_selected_tab_block_the_data_source() -> Result<()> {
    for range in [[0, 0, 0, 1], [1, 2, 0, 0], [0, 0, 0, 255], [0, 65535, 7, 7]] {
        let file = merge_book(&[&ranges(&[range])])?;
        assert!(workbook_stream(&file)?.len() < 4096);
        let data = MergeData::worksheet(&file, "Data")?;
        assert_eq!(data.headers(), &["A"]);
        assert_eq!(data.record_count(), 2);
        assert_eq!(data.value(1, 0)?, "");
        assert_eq!(data.value(2, 0)?, "12000");
        assert_eq!(
            MergeData::worksheet(&file, "D").unwrap_err(),
            Error::Unrepresentable
        );
    }
    let file = merge_book(&[&ranges(&[]), &ranges(&[[2, 2, 0, 0]])])?;
    let data = MergeData::worksheet(&file, "D")?;
    assert_eq!(data.headers(), &["A"]);
    assert_eq!(data.value(2, 0)?, "12000");
    Ok(())
}

#[test]
fn malformed_merges_fail_before_a_valid_range_can_hide_the_error() -> Result<()> {
    let valid = ranges(&[[0, 1, 0, 1]]);
    for invalid in [
        vec![],
        vec![1],
        vec![0, 0, 1],
        valid[..9].to_vec(),
        ranges(&[[4, 3, 1, 1]]),
        ranges(&[[0, 1, 3, 2]]),
        ranges(&[[0, 2048, 1, 1]]),
        ranges(&[[0, 1, 7, 8]]),
        ranges(&[[0, 1, 0, 256]]),
        ranges(&[[0, 1, 0, 1], [1, 2, 1, 2]]),
    ] {
        let file = merge_book(&[&invalid])?;
        assert_eq!(
            MergeData::worksheet(&file, "D").unwrap_err(),
            Error::InvalidPackage
        );
    }
    let mut many: Vec<_> = (0..1026u16).map(|r| [r, r, 2, 3]).collect();
    let first = ranges(&many);
    let file = merge_book(&[&first, &valid])?;
    assert_eq!(
        MergeData::worksheet(&file, "D").unwrap_err(),
        Error::Unrepresentable
    );
    for second in [ranges(&[[1025, 1026, 3, 3]]), valid[..9].to_vec()] {
        let file = merge_book(&[&first, &second])?;
        assert_eq!(
            MergeData::worksheet(&file, "D").unwrap_err(),
            Error::InvalidPackage
        );
    }
    many.push([1026, 1026, 2, 3]);
    let file = merge_book(&[&ranges(&many)])?;
    assert_eq!(
        MergeData::worksheet(&file, "D").unwrap_err(),
        Error::InvalidPackage
    );
    let mut rows = Vec::new();
    record(&mut rows, 0x00e5, &valid);
    let sheet = worksheet_with_merges(
        &dimensions((0, 0), (5, 8)),
        &rows,
        &[&ranges(&[[2, 3, 0, 0]])],
    );
    let file = source(&[("D", 0, sheet)], &[])?;
    assert_eq!(
        MergeData::worksheet(&file, "D").unwrap_err(),
        Error::InvalidPackage
    );
    Ok(())
}

fn formula(bytes: &mut Vec<u8>, col: u16, value: [u8; 8], expression: &[u8]) {
    let mut data = value.to_vec();
    data.extend([0; 6]);
    data.extend(u16::try_from(expression.len()).unwrap().to_le_bytes());
    data.extend(expression);
    cell(bytes, 0x0006, 1, col, &data)
}

fn special(kind: u8, value: u8) -> [u8; 8] {
    [kind, 0, value, 0, 0, 0, 0xff, 0xff]
}

#[test]
fn formula_results_come_only_from_explicit_caches() -> Result<()> {
    let mut rows = Vec::new();
    formula(&mut rows, 0, 12000f64.to_le_bytes(), &[0x1e, 1, 0]);
    formula(&mut rows, 1, special(1, 1), &[0x1d, 1]);
    formula(&mut rows, 2, special(1, 0), &[0x1d, 0]);
    formula(&mut rows, 3, special(3, 0), &[0x17, 0, 0]);
    formula(&mut rows, 4, special(0, 0), &[0x17, 1, 0, b'1']);
    record(&mut rows, 0x0207, &[3, 0, 0, b'1']);
    let mut more = vec![1];
    more.extend(unicode("形式"));
    record(&mut rows, 0x003c, &more);
    let table = one(&rows, &[])?;
    assert_eq!(text(&table, 1, 0), "12000");
    assert_eq!(text(&table, 1, 1), "TRUE");
    assert_eq!(text(&table, 1, 2), "FALSE");
    assert!(table.cell(1, 3).is_none());
    assert_eq!(text(&table, 1, 4), "1形式");
    Ok(())
}

#[test]
fn names_and_visibility_never_fall_back_to_a_different_tab() -> Result<()> {
    let mut dialog = bof(0x0010);
    record(&mut dialog, 0x0081, &[0x10, 0]);
    record(&mut dialog, 0x000a, &[]);
    let mut chart = bof(0x0020);
    record(&mut chart, 0x000a, &[]);
    let mut macros = bof(0x0040);
    record(&mut macros, 0x000a, &[]);
    let file = source(
        &[
            ("A", 1, plain(&[])),
            ("B", 2, plain(&[])),
            ("3", 0x0200, chart),
            ("4", 0x0100, macros),
            ("5", 0, dialog),
            ("Data", 0, plain(&[])),
        ],
        &[],
    )?;
    for name in ["", "A", "B", "3", "4", "5", "data", "D"] {
        assert_eq!(read(&file, name), Err(Error::InvalidRange));
    }
    assert_eq!(read(&file, "Data")?.columns(), 8);
    for name in ["Data", "data", "", "A/B", "'A", "A'", &"1".repeat(32)] {
        let invalid = source(&[("Data", 0, plain(&[])), (name, 1, plain(&[]))], &[])?;
        assert_eq!(read(&invalid, "Data"), Err(Error::InvalidPackage));
    }
    let invalid = source(&[("Data", 3, plain(&[]))], &[])?;
    assert_eq!(read(&invalid, "Data"), Err(Error::InvalidPackage));
    Ok(())
}

#[test]
fn directory_must_address_distinct_complete_sheet_substreams() -> Result<()> {
    let valid = book(&[("A", 1, plain(&[])), ("Data", 0, plain(&[]))], &[]);
    let offsets = valid
        .windows(2)
        .enumerate()
        .filter_map(|(i, code)| (code == [0x85, 0]).then_some(i + 4))
        .collect::<Vec<_>>();
    assert_eq!(offsets.len(), 2);
    let first = dword(&valid, offsets[0])?;
    let second = dword(&valid, offsets[1])?;
    for value in [0, first, second - 1, second + 4, u32::MAX] {
        let mut invalid = valid.clone();
        invalid[offsets[1]..offsets[1] + 4].copy_from_slice(&value.to_le_bytes());
        assert_eq!(
            read(&ole("Workbook", &invalid)?, "Data"),
            Err(Error::InvalidPackage)
        );
    }
    for stop in [1, 20, valid.len() - 4, valid.len() - 1] {
        assert_eq!(
            read(&ole("Workbook", &valid[..stop])?, "Data"),
            Err(Error::InvalidPackage)
        );
    }
    let mut padded = valid.clone();
    padded.resize(4096, 0);
    assert!(read(&ole("Workbook", &padded)?, "Data").is_ok());
    padded.push(1);
    assert_eq!(
        read(&ole("Workbook", &padded)?, "Data"),
        Err(Error::InvalidPackage)
    );
    let mut other = valid.clone();
    other[5] = 5;
    assert_eq!(
        read(&ole("Workbook", &other)?, "Data"),
        Err(Error::Unsupported)
    );
    assert_eq!(read(&ole("Book", &valid)?, "Data"), Err(Error::Unsupported));
    assert_eq!(
        read(&ole("EOC", &valid)?, "Data"),
        Err(Error::InvalidPackage)
    );
    assert_eq!(read(&valid, "Data"), Err(Error::InvalidPackage));
    let mut encrypted = bof(0x0005);
    record(&mut encrypted, 0x002f, &[0; 6]);
    assert_eq!(
        read(&ole("Workbook", &encrypted)?, "Data"),
        Err(Error::CredentialRequired)
    );
    Ok(())
}

#[test]
fn sparse_ranges_include_the_unused_prefix_and_reject_duplicate_or_out_of_range_cells() -> Result<()>
{
    let mut last = Vec::new();
    cell(&mut last, 0x0203, u16::MAX, 255, &1f64.to_le_bytes());
    let end = dimensions((65535, 255), (65536, 256));
    let load = |area: &[u8], rows: &[u8]| {
        let file = source(&[("Data", 0, worksheet(area, rows))], &[])?;
        read(&file, "Data")
    };
    let table = load(&end, &last)?;
    assert_eq!(
        (table.rows(), table.columns(), table.cells().count()),
        (65536, 256, 1)
    );
    assert_eq!(text(&table, 65535, 255), "1");
    assert_eq!(
        load(&dimensions((0, 0), (0, 0)), &[]),
        Err(Error::InvalidRange)
    );
    for bad in [
        (65537, 256),
        (65536, 257),
        (65535, 256),
        (65536, 255),
        (0, 1),
    ] {
        assert_eq!(
            load(&dimensions((0, 0), bad), &last),
            Err(Error::InvalidPackage)
        );
    }
    let mut repeated = Vec::new();
    record(&mut repeated, 0x00be, &[1, 0, 2, 0, 0, 0, 0, 0, 3, 0]);
    cell(&mut repeated, 0x0203, 1, 3, &1.0f64.to_le_bytes());
    assert_eq!(one(&repeated, &[]), Err(Error::InvalidPackage));
    assert_eq!(load(&end, &repeated), Err(Error::InvalidPackage));
    let mut duplicate = last.clone();
    duplicate.extend(&last);
    assert_eq!(load(&end, &duplicate), Err(Error::InvalidPackage));
    for (kind, data) in [
        (0x00bd, &[1, 0, 0, 0, 1, 0][..]),
        (0x00be, &[0, 0, 7, 0, 0, 0, 0, 0, 8, 0]),
        (0x0205, &[0; 4]),
        (0x0200, end.as_slice()),
        (0x0081, &[0; 2]),
    ] {
        let mut rows = Vec::new();
        record(&mut rows, kind, data);
        assert_eq!(one(&rows, &[]), Err(Error::InvalidPackage));
    }
    Ok(())
}

#[test]
fn missing_or_unreliable_formula_caches_never_become_merge_values() -> Result<()> {
    for cached in [special(0, 0), special(2, 7)] {
        let mut rows = Vec::new();
        formula(&mut rows, 2, cached, &[0x1e, 7, 0]);
        assert_eq!(one(&rows, &[]), Err(Error::Unrepresentable));
    }
    let mut pending = Vec::new();
    record(&mut pending, 0x005e, &[0, 0]);
    formula(&mut pending, 1, 1.0f64.to_le_bytes(), &[0x1e, 1, 0]);
    assert_eq!(one(&pending, &[]), Err(Error::Unrepresentable));
    let mut rows = Vec::new();
    cell(&mut rows, 0x0205, 0, 0, &[7, 1]);
    assert_eq!(one(&rows, &[]), Err(Error::Unrepresentable));
    for cached in [special(1, 2), special(4, 0), f64::INFINITY.to_le_bytes()] {
        let mut rows = Vec::new();
        formula(&mut rows, 0, cached, &[0x1e, 1, 0]);
        assert_eq!(one(&rows, &[]), Err(Error::InvalidPackage));
    }
    let mut rows = Vec::new();
    formula(&mut rows, 1, special(3, 0), &[]);
    assert_eq!(one(&rows, &[]), Err(Error::InvalidPackage));
    let mut orphan = Vec::new();
    record(&mut orphan, 0x0207, &[1, 0, 0, b'1']);
    assert_eq!(one(&orphan, &[]), Err(Error::InvalidPackage));
    Ok(())
}

#[test]
fn invalid_shared_strings_fail_before_any_table_is_published() -> Result<()> {
    let mut rows = Vec::new();
    cell(&mut rows, 0x00fd, 0, 0, &0u32.to_le_bytes());
    assert_eq!(one(&rows, &[]), Err(Error::InvalidPackage));
    for (first, more) in [
        (&[1, 0][..], &[0, b'1'][..]),
        (&[1, 0, 1, 1], &[1, 0]),
        (&[1, 0, 1, 0, 0xd8], &[]),
        (&[2, 0, 0, b'1'], &[2, b'2']),
        (&[2, 0, 0, b'1'], &[]),
        (&[1, 0, 0, b'1', b'2'], &[]),
        (&[1, 0, 8, 1, 0, b'1'], &[0, 0]),
        (&[1, 0, 4, 0xff, 0xff, 0xff, 0xff, b'1'], &[]),
    ] {
        let mut globals = Vec::new();
        let mut sst = vec![1, 0, 0, 0, 1, 0, 0, 0];
        sst.extend(first);
        record(&mut globals, 0x00fc, &sst);
        if !more.is_empty() {
            record(&mut globals, 0x003c, more);
        }
        assert_eq!(one(&rows, &globals), Err(Error::InvalidPackage));
    }
    let mut globals = Vec::new();
    record(
        &mut globals,
        0x00fc,
        &[0xff, 0xff, 0xff, 0x7f, 0xff, 0xff, 0xff, 0x7f],
    );
    assert_eq!(one(&rows, &globals), Err(Error::Limit));
    Ok(())
}
