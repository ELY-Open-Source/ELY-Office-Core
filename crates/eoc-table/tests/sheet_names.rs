//! Which sheet names stand in quotes, answered by Excel.
use eoc_table::formula::{from_excel_formula, parse, quote_sheet, shift, valid_sheet_name};

const NAMES: &str = include_str!("excel/sheet_names.tsv");

/// Excel shows names that begin with these without quotes, but refuses a file that has them so.
const ONLY_SHOWN: [char; 3] = ['\u{301}', '\u{64b}', '\u{e31}'];

fn named(text: &str) -> String {
    let mut parts = text.split("\\u{");
    let mut name = parts.next().unwrap().to_owned();
    for part in parts {
        let (code, rest) = part.split_once('}').unwrap();
        name.push(char::from_u32(u32::from_str_radix(code, 16).unwrap()).unwrap());
        name.push_str(rest);
    }
    name
}

#[test]
fn sheet_names_have_quotes_only_where_excel_shows_them_and_read_back() {
    let (mut count, mut wrong) = (0, Vec::new());
    for line in NAMES.lines().filter(|line| !line.starts_with('#')) {
        let (text, form) = line.split_once('\t').unwrap();
        let name = named(text);
        if !valid_sheet_name(&name) {
            wrong.push(format!("{text}: refused"));
            continue;
        }
        let always = format!("'{}'", name.replace('\'', "''"));
        let expected = if form == "plain" && !name.starts_with(ONLY_SHOWN) {
            name.clone()
        } else {
            always.clone()
        };
        let written = quote_sheet(&name);
        if written != expected {
            wrong.push(format!("{text}: {written}"));
        }
        for prefix in [&written, &always, &expected] {
            let source = format!("=SUM({prefix}!B2:C3)+1");
            let Ok(formula) = parse(&source) else {
                wrong.push(format!("{text}: cannot read {source}"));
                continue;
            };
            let sheets = formula.references().iter().map(|r| r.sheet.as_deref());
            if sheets.collect::<Vec<_>>() != [Some(name.as_str())] {
                wrong.push(format!("{text}: reads another sheet in {source}"));
            }
            assert_eq!(
                shift(&source, 1, 1).unwrap(),
                format!("=SUM({prefix}!C3:D4)+1")
            );
            assert_eq!(from_excel_formula(&source).unwrap(), source);
        }
        count += 1;
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
    assert!(count > 400, "{count}");
}

#[test]
fn a_workbook_in_brackets_shares_the_quotes_of_its_sheet() {
    for (name, expected) in [
        ("[1]Data", "[1]Data"),
        ("[1]汇总", "[1]汇总"),
        ("[1]Other Sheet", "'[1]Other Sheet'"),
        ("[2]Q1", "'[2]Q1'"),
        ("[Src one.xlsx]Data", "'[Src one.xlsx]Data'"),
        ("[2]it's", "'[2]it''s'"),
    ] {
        assert_eq!(quote_sheet(name), expected);
    }
    // A sign at the beginning is a sheet only before an exclamation mark.
    for source in ["=《表》", "=😀+1", "=A1😀"] {
        assert!(parse(source).is_err(), "{source}");
    }
}
