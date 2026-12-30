// PERF-10 at b5ba82aa, tests/perf/loadfiles.py:149-166 and richfiles.py:258-318.
use eoc_model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue, DefinedName, Document, ObjectId,
    Snapshot, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc_table::{
    calculation::{Calculator, Command},
    edit::set_value,
    eval::Context,
};

pub(super) const CONTEXT: Context = Context {
    now: 45_123.75,
    seed: 57,
    cell_limit: 1_048_576,
};
pub(super) const SORT: &str = "=_xlfn._xlws.SORT(Data!$A$1:$A$10)";
pub(super) const UNIQUE: &str = "=_xlfn.UNIQUE(Data!$G$1:$G$100)";

pub(super) fn amount(r: u32) -> String {
    format!("=SUM(A{r}:E{r})*IF(MOD(A{r},2)=0,1,-1)")
}

fn span(column: char, rows: u32) -> String {
    format!("Data!${column}$1:${column}${rows}")
}

pub(super) fn formulas(rows: u32) -> [String; 16] {
    let [a, b, c, d, e, f, g] = ['A', 'B', 'C', 'D', 'E', 'F', 'G'].map(|col| span(col, rows));
    [
        "=Data!A1*2".into(),
        format!(r#"=SUMIFS({f},{g},"cat3",{a},">50")"#),
        format!(r#"=COUNTIFS({g},"cat1",{b},"<40")"#),
        format!("=VLOOKUP(42,Data!$A$1:$F${rows},6,FALSE)"),
        format!("=INDEX({f},MATCH(MAX({b}),{b},0))"),
        format!(r#"=AVERAGEIFS({c},{d},"<30")"#),
        format!("=SUMPRODUCT(({a}>10)*({b}<90)*{f})"),
        r##"=TEXT(SUM(Amounts),"#,##0")"##.into(),
        "=IFERROR(1/(Data!A1-Data!A1),-1)".into(),
        format!("=ROUND(STDEV({c}),3)"),
        format!("=MEDIAN({d})"),
        format!("=LARGE({e},5)"),
        r#"=IF(SUM(Amounts)>0,"up",IF(SUM(Amounts)<0,"down","flat"))"#.into(),
        "=IF(NOW()>0,RAND()*0+1,0)".into(),
        "=SUM(OFFSET(Data!$A$1,0,0,10,1))".into(),
        r#"=INDIRECT("Data!B2")"#.into(),
    ]
}

pub(super) fn sheets(rows: u32, rounds: u32) -> (Table, Table, DefinedName) {
    let mut data = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
    let mut calc = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
    for r in 1..=rows {
        for c in 0..5 {
            let number = (r * 7 + c * 13) % 100;
            data.set_value(r - 1, c, CellValue::Number(f64::from(number)))
                .unwrap();
        }
        data.set_value(r - 1, 5, CellValue::Formula(amount(r)))
            .unwrap();
        data.set_value(r - 1, 6, CellValue::Text(format!("cat{}", r % 7)))
            .unwrap();
        let chain = if r == 1 {
            "=Data!B1".into()
        } else {
            format!("=B{}+Data!B{r}*0.5", r - 1)
        };
        calc.set_value(r - 1, 1, CellValue::Formula(chain)).unwrap();
    }
    if rounds != 0 {
        data.set_value(0, 0, CellValue::Number(f64::from(1000 + rounds)))
            .unwrap();
        data.set_value(0, 7, CellValue::Number(f64::from(rounds)))
            .unwrap();
    }
    for (i, formula) in formulas(rows).into_iter().enumerate() {
        calc.set_value(i as u32, 0, CellValue::Formula(formula))
            .unwrap();
    }
    calc.set_value(0, 3, CellValue::Formula(SORT.into()))
        .unwrap();
    calc.set_value(0, 4, CellValue::Formula(UNIQUE.into()))
        .unwrap();
    let dot = format!("=SUM({}*{})", span('A', rows), span('B', rows));
    calc.set_value(rows, 2, CellValue::Formula(dot)).unwrap();
    let amounts = DefinedName {
        sheet: None,
        name: "Amounts".into(),
        formula: format!("={}", span('F', rows)),
    };
    (data, calc, amounts)
}

pub(super) fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

pub(super) struct Book<'a> {
    pub(super) document: &'a Document,
    pub(super) data: ObjectId,
    pub(super) calc: ObjectId,
    pub(super) rows: u32,
}

impl<'d> Book<'d> {
    pub(super) fn open(document: &'d Document, rows: u32) -> Self {
        let snapshot = document.snapshot().unwrap();
        let model = snapshot.model();
        let data = model.sheet_by_name("Data").unwrap();
        let calc = model.sheet_by_name("Calc").unwrap();
        assert_eq!(model.order(), &[data, calc]);
        Self {
            document,
            data,
            calc,
            rows,
        }
    }

    pub(super) fn calculate(&self, calculator: &mut Calculator, command: Command) -> Snapshot {
        let version = self.document.snapshot().unwrap().version();
        let result = calculator
            .calculate(self.document, version, command, CONTEXT)
            .unwrap();
        assert!(
            result.failures.is_empty(),
            "{:?}",
            result.failures.first_key_value()
        );
        assert!(result.cycles.is_empty());
        assert!(calculator.pending().is_empty());
        if command == Command::Full {
            assert_eq!(result.evaluated.len(), self.rows as usize * 2 + 19);
        }
        result.snapshot
    }

    pub(super) fn edit(&self, before: &Snapshot, round: u32) {
        self.document
            .edit(before.version(), |tx| {
                set_value(
                    tx,
                    cell(self.data, 0, 7),
                    CellValue::Number(f64::from(round)),
                )?;
                set_value(
                    tx,
                    cell(self.data, 0, 0),
                    CellValue::Number(f64::from(1000 + round)),
                )
            })
            .unwrap();
    }

    fn check_dependent_values<'a>(
        &self,
        first: u32,
        value: &impl Fn(CellAddress) -> Option<&'a Value>,
    ) {
        let mut twice_chain = 0;
        for r in 1..=self.rows {
            let mut row = [0, 13, 26, 39, 52].map(|offset| (r * 7 + offset) % 100);
            if r == 1 {
                row[0] = first;
            }
            let unsigned = f64::from(row.iter().sum::<u32>());
            let signed = if row[0].is_multiple_of(2) {
                unsigned
            } else {
                -unsigned
            };
            let f = cell(self.data, r - 1, 5);
            assert_eq!(value(f), Some(&Value::Number(signed)), "{f:?}");
            twice_chain += if r == 1 { 2 * row[1] } else { row[1] };
            let b = cell(self.calc, r - 1, 1);
            assert_eq!(
                value(b),
                Some(&Value::Number(f64::from(twice_chain) / 2.0)),
                "{b:?}"
            );
        }
    }

    fn check_spill(&self, snapshot: &Snapshot, column: u32, values: &[Value]) {
        let anchor = cell(self.calc, 0, column);
        assert_eq!(
            snapshot.spill(anchor),
            Some(CellRange {
                table: self.calc,
                first_row: 0,
                first_column: column,
                row_count: values.len() as u32,
                column_count: 1,
            })
        );
        for (r, value) in values.iter().enumerate() {
            assert_eq!(
                snapshot.confirmed_result(cell(self.calc, r as u32, column)),
                Some(value)
            );
        }
    }

    pub(super) fn check_scalars<'a>(
        &self,
        first: u32,
        get: impl Fn(CellAddress) -> Option<&'a Value>,
    ) {
        use Value::{Number, Text};
        // Independent integer sums, sample deviation and order statistics for the host data.
        let (sum, count, stdev, product, formatted, dot) = match (self.rows, first) {
            (500, 7) => (-3275.0, 31.0, 28.895, -1150.0, "-250", 1_359_000.0),
            (500, 1001) => (-3275.0, 31.0, 28.895, -2309.0, "-1,244", 1_378_880.0),
            (500, 1002) => (-3275.0, 31.0, 28.895, 10.0, "1,075", 1_378_900.0),
            (500, 1003) => (-3275.0, 31.0, 28.895, -2311.0, "-1,246", 1_378_920.0),
            (20_000, 1003) => (-7010.0, 1145.0, 28.867, -47_161.0, "-10,996", 54_379_920.0),
            _ => unreachable!(),
        };
        let first_value = f64::from(first);
        let sign = if first == 1002 { "up" } else { "down" };
        let expected = [
            Number(2.0 * first_value),
            Number(sum),
            Number(count),
            Number(340.0),
            Number(260.0),
            Number(269.0 / 6.0),
            Number(product),
            Text(formatted.into()),
            Number(-1.0),
            Number(stdev),
            Number(49.5),
            Number(99.0),
            Text(sign.into()),
            Number(1.0),
            Number(378.0 + first_value),
            Number(27.0),
        ];
        for (r, value) in expected.iter().enumerate() {
            let at = cell(self.calc, r as u32, 0);
            let result = get(at);
            if r == 5
                && let (Some(Number(actual)), Number(mean)) = (result, value)
            {
                assert!(
                    (actual - mean).abs() <= mean.abs() * 1E-12,
                    "{at:?} {actual}"
                );
            } else {
                assert_eq!(result, Some(value), "{at:?}");
            }
        }
        assert_eq!(get(cell(self.calc, self.rows, 2)), Some(&Number(dot)));
        self.check_dependent_values(first, &get);
    }

    pub(super) fn check_values(&self, snapshot: &Snapshot, first: u32) {
        use Value::{Number, Text};
        self.check_scalars(first, |at| snapshot.confirmed_result(at));
        let mut sorted = [first, 14, 21, 28, 35, 42, 49, 56, 63, 70];
        sorted.sort_unstable();
        self.check_spill(snapshot, 3, &sorted.map(|n| Number(f64::from(n))));
        self.check_spill(
            snapshot,
            4,
            &[1, 2, 3, 4, 5, 6, 0].map(|n| Text(format!("cat{n}"))),
        );
    }
}
