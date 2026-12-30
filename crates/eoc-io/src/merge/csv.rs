use crate::{Error, MergeData, Result};

#[test]
fn records_keep_escaped_fields_and_empty_columns() -> Result<()> {
    let data = MergeData::csv(
        "\u{feff}A,D,E\r\nB,0012000,\"A,\"\"B\"\"\r\nC\"\r\n,8000,\r\n,,\r\n".as_bytes(),
    )?;
    assert_eq!(data.headers(), &["A", "D", "E"]);
    assert_eq!(data.record_count(), 3);
    assert_eq!(data.value(1, 1)?, "0012000");
    assert_eq!(data.value(1, 2)?, "A,\"B\"\r\nC");
    assert_eq!(data.value(2, 0)?, "");
    assert_eq!(data.value(2, 1)?, "8000");
    assert_eq!(data.value(3, 2)?, "");
    for (row, column) in [(0, 0), (4, 0), (1, 3)] {
        assert_eq!(data.value(row, column), Err(Error::InvalidRange));
    }
    let data = MergeData::csv(b"A,D\n=1+2,\" 1 \"")?;
    assert_eq!(data.value(1, 0)?, "=1+2");
    assert_eq!(data.value(1, 1)?, " 1 ");
    Ok(())
}

#[test]
fn malformed_or_ambiguous_sources_do_not_produce_a_partial_table() {
    for bytes in [
        b"".as_slice(),
        b"A",
        b"A,\n1,2",
        b"A,a \n1,2",
        b"A\n1\n1,2",
        b"A,B\n1",
        b"A\n\"B",
        b"A\n\"B\"C",
        b"A\nB\"",
        b"A\rB",
        b"A\n\0",
        b"A\n\xff",
    ] {
        assert!(MergeData::csv(bytes).is_err(), "{bytes:?}");
    }
}
