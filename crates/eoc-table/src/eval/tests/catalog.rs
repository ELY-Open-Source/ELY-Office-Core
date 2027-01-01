use super::*;
use crate::formula::{ErrorKind, from_open_formula, to_excel_formula, to_open_formula};

const CATALOG: &str = include_str!("../../../../../specs/functions.tsv");

fn inputs() -> (Model, CellAddress) {
    let (mut model, at) = book();
    use CellValue::{Number as N, Text as S};
    let mut data = vec![
        (0, 5, S("key".into())),
        (0, 6, S("amount".into())),
        (0, 8, S("key".into())),
        (1, 8, S(">0".into())),
        (2, 8, S("key".into())),
        (3, 8, N(2.0)),
    ];
    for (i, a) in [2., 1., 3.].into_iter().enumerate() {
        let i = i as u32;
        let b = f64::from(i + 1);
        data.extend([
            (i, 0, N(a)),
            (i, 1, N(b)),
            (i + 1, 5, N(b)),
            (i + 1, 6, N(b)),
        ]);
    }
    put(&mut model, at.table, data);
    (model, at)
}

fn check(actual: &Output, expected: &str, tolerance: &str, source: &str) {
    let rows: Vec<_> = expected.split(';').collect();
    let columns = rows[0].split(',').count();
    assert_eq!(
        (actual.rows as usize, actual.columns as usize),
        (rows.len(), columns),
        "{source}"
    );
    assert_eq!(actual.values.len(), rows.len() * columns, "{source}");
    for (row, values) in rows.iter().zip(actual.values.chunks_exact(columns)) {
        assert_eq!(row.split(',').count(), columns, "{source}");
        for (value, encoded) in values.iter().zip(row.split(',')) {
            match (value, encoded.split_once(':')) {
                (Number(n), Some(("n", reference))) => {
                    let reference = reference.parse::<f64>().unwrap();
                    assert!(n.is_finite() && reference.is_finite(), "{source}");
                    assert_eq!(*n == 0., reference == 0., "{source}");
                    assert_eq!(
                        n.is_sign_negative(),
                        reference.is_sign_negative(),
                        "{source}"
                    );
                    if tolerance == "relative" && reference.fract() != 0. {
                        assert!(
                            (n - reference).abs() <= 1e-12_f64.max(reference.abs() * 1e-12),
                            "{source}: {n} vs {reference}"
                        );
                    } else {
                        assert_eq!(*n, reference, "{source}");
                    }
                }
                (Boolean(b), Some(("b", s))) => {
                    assert_eq!(*b, s.parse::<bool>().unwrap(), "{source}")
                }
                (Text(t), Some(("t", s))) | (Error(t), Some(("e", s))) => {
                    assert_eq!(t, s, "{source}")
                }
                (Number(n), None) if encoded == "random" && tolerance == "seed" => {
                    assert!((0.0..1.0).contains(n))
                }
                _ => panic!("{source}: {value:?} vs {encoded}"),
            }
        }
    }
}

#[test]
fn every_function_matches_its_typed_reference() {
    let (model, at) = inputs();
    for line in CATALOG.lines().skip(1) {
        let [
            name,
            _,
            category,
            _,
            _,
            _,
            _,
            _,
            _,
            volatility,
            excel,
            open,
            formula,
            expected,
            _,
            tolerance,
            _,
        ]: [&str; 17] = line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        assert_eq!(
            volatile(&parse(formula).unwrap(), at, &model),
            volatility == "true",
            "{name}"
        );
        if category == "unsupported" {
            assert_eq!(
                run(&model, at, formula),
                Err(EvalError::Unsupported(name.to_owned())),
                "{formula}"
            );
            assert_eq!(expected, format!("u:{name}"));
            continue;
        }
        let verify = |source: &str| {
            let result = run(&model, at, source).unwrap_or_else(|e| panic!("{source}: {e:?}"));
            check(&result, expected, tolerance, source);
        };
        verify(formula);
        let stored = to_excel_formula(formula).unwrap();
        assert!(
            stored.starts_with(&format!("={excel}(")),
            "{name}: {stored}"
        );
        assert_eq!(to_excel_formula(&stored).unwrap(), stored);
        verify(&stored);
        if open == "-" {
            assert_eq!(
                to_open_formula(&stored).unwrap_err().kind,
                ErrorKind::Unrepresentable
            );
        } else {
            for original in [formula, &stored] {
                let encoded =
                    to_open_formula(original).unwrap_or_else(|e| panic!("{original}: {e:?}"));
                assert!(
                    encoded.starts_with(&format!("of:={open}(")),
                    "{name}: {encoded}"
                );
                let back =
                    from_open_formula(&encoded).unwrap_or_else(|e| panic!("{encoded}: {e:?}"));
                verify(&back);
            }
        }
    }
}

#[test]
fn function_catalog_matches_arity_and_alias_dispatch() {
    for line in CATALOG.lines().skip(1) {
        let row: Vec<_> = line.split('\t').collect();
        let name = row[0];
        if row[2] == "unsupported" {
            assert!(matches!(
                call::arity(name, 1),
                Err(EvalError::Unsupported(_))
            ));
            continue;
        }
        let (limits, step) = row[5].split_once('/').unwrap_or((row[5], "1"));
        let (min, max) = limits.split_once('-').unwrap_or((limits, limits));
        let (min, max, step) = (
            min.parse::<usize>().unwrap(),
            max.parse::<usize>().unwrap(),
            step.parse::<usize>().unwrap(),
        );
        for n in 0..=255 {
            let valid = (min..=max).contains(&n) && (n - min).is_multiple_of(step);
            assert_eq!(call::arity(name, n), Ok(valid), "{name}({n})");
            if row[1] != "-" {
                assert_eq!(call::arity(row[1], n), Ok(valid), "{}({n})", row[1]);
            }
        }
        assert_eq!(function_name(&row[10].to_ascii_lowercase()), name);
        if row[11] != "-" {
            let of = crate::formula::names::from_open(row[11]).unwrap_or(row[11]);
            let of = function_name(of);
            assert!(of == name || of == row[1], "{name}: {of}");
        }
    }
}
