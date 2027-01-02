//! The form in which Excel stores a formula. It calculates a plain one in the old way, which picks single values from
//! ranges, so a formula that calculates with several values has to be stored as an array, also when it fills one cell.
//! Excel 16.0.20625 answered for every function and argument: bench/office/excel_forms.ps1.
use std::collections::HashMap;
use std::sync::LazyLock;

use eoc_model::{CellAddress, Model, ObjectId};

use super::{
    Binary, ExpressionKind as Kind, Formula, Item, NodeId, Reference, Target, Unary, parse,
};

/// Each argument of a function. The last two letters repeat.
/// A takes an array and R a range. T takes a range too, but only one value of an array constant.
/// All others take a single value. They differ in what a plain formula does with several:
/// - L gives the one of the own row or column, and inside an argument A all of them.
/// - V gives one everywhere, U too, but leaves array constants whole. M is like L and leaves them whole.
/// - O takes one value of an array constant also below a function that takes ranges.
/// - B leaves the choice to the result of the function.
static ARGUMENTS: LazyLock<HashMap<&str, &[u8]>> = LazyLock::new(|| {
    let rows = include_str!("stored.tsv").lines();
    rows.filter_map(|row| row.split_once('\t'))
        .map(|(name, arguments)| (name, arguments.as_bytes()))
        .collect()
});

/// Functions whose result Excel takes for several values, whatever their arguments are.
const SEVERAL: [&str; 42] = [
    "BYCOL",
    "BYROW",
    "CELL",
    "CHOOSECOLS",
    "CHOOSEROWS",
    "DDE",
    "DROP",
    "EXPAND",
    "FILTER",
    "FILTERXML",
    "FREQUENCY",
    "GROUPBY",
    "GROWTH",
    "HSTACK",
    "IFS",
    "INDIRECT",
    "LINEST",
    "LOGEST",
    "MAKEARRAY",
    "MAP",
    "MINVERSE",
    "MMULT",
    "MODE.MULT",
    "MUNIT",
    "PIVOTBY",
    "RANDARRAY",
    "REDUCE",
    "REGEXEXTRACT",
    "SCAN",
    "SEQUENCE",
    "SORT",
    "SORTBY",
    "SWITCH",
    "TAKE",
    "TEXTSPLIT",
    "TOCOL",
    "TOROW",
    "TRANSPOSE",
    "TREND",
    "TRIMRANGE",
    "UNIQUE",
    "VSTACK",
];
const WRAPPED: [&str; 2] = ["WRAPCOLS", "WRAPROWS"];
/// Among them, those that give one value where each argument does.
const PICKING: [&str; 3] = ["CELL", "IFS", "SWITCH"];
/// Names that lead to each other end here.
const DEEPEST: usize = 16;

/// The letters of a function that Excel was asked about.
pub(super) fn arguments(name: &str) -> Option<&'static [u8]> {
    ARGUMENTS.get(name).copied()
}

pub(super) fn role(roles: &[u8], index: usize) -> u8 {
    let count = roles.len();
    match count {
        0 => b'R',
        _ if index < count => roles[index],
        1 => roles[0],
        _ => roles[count - 2 + (index - count) % 2],
    }
}

pub(super) fn always_several(name: &str) -> bool {
    SEVERAL.contains(&name) || WRAPPED.contains(&name)
}

#[derive(Clone, Copy, Default)]
pub(super) struct Found {
    /// The value can have more than one cell.
    pub several: bool,
    /// Something below calculates with several values one by one.
    pub lifted: bool,
}

pub(super) struct Scan<'a> {
    pub formula: &'a Formula,
    /// The workbook and the cell. Without them every name can stand for several values.
    place: Option<(&'a Model, CellAddress)>,
    /// The names of LET and LAMBDA, and whether they can stand for several values.
    pub names: Vec<(String, bool)>,
    depth: usize,
}

fn plain(name: &str) -> String {
    name.strip_prefix("_xlpm.").unwrap_or(name).to_uppercase()
}

impl<'a> Scan<'a> {
    pub fn new(formula: &'a Formula, place: Option<(&'a Model, CellAddress)>) -> Self {
        Self {
            formula,
            place,
            names: Vec::new(),
            depth: 0,
        }
    }

    pub fn kind(&self, node: NodeId) -> &Kind {
        &self.formula.nodes()[node].kind
    }

    fn inner(&self, mut node: NodeId) -> NodeId {
        while let Kind::Group(next) = self.kind(node) {
            node = *next;
        }
        node
    }

    /// The name that LET or LAMBDA gives.
    pub fn given(&self, node: NodeId) -> Option<String> {
        match self.kind(self.inner(node)) {
            Kind::Reference(index) => match &self.formula.references()[*index].target {
                Target::Name(name) => Some(plain(name)),
                _ => None,
            },
            _ => None,
        }
    }

    /// Rows and columns of a reference whose size is known.
    fn size(&self, reference: &Reference) -> Option<(u32, u32)> {
        if reference.end_sheet.is_some() {
            return None;
        }
        // Also beside the rows of its table, where it is an error.
        if let Target::Structured(place) = &reference.target
            && place.items == [Item::ThisRow]
            && place.first_column.is_some()
            && place.last_column.is_none()
        {
            return Some((1, 1));
        }
        let Target::Cells { first, last } = &reference.target else {
            let (model, at) = self.place?;
            let area = reference.structured_range(model, at)?;
            return Some((area.row_count, area.column_count));
        };
        let last = last.as_ref().unwrap_or(first);
        let count = |a: Option<u32>, b: Option<u32>| match (a, b) {
            (Some(a), Some(b)) => a.abs_diff(b) + 1,
            _ => u32::MAX,
        };
        Some((count(first.row, last.row), count(first.column, last.column)))
    }

    fn definition(&self, reference: &Reference, name: &str) -> Option<(ObjectId, Formula)> {
        if reference.workbook.is_some() || self.depth == DEEPEST {
            return None;
        }
        let (model, at) = self.place?;
        let sheet = match &reference.sheet {
            Some(title) => model.sheet_by_name(title)?,
            None => at.table,
        };
        let entry = model
            .defined_name(Some(sheet), name)
            .or_else(|| model.defined_name(None, name))?;
        Some((sheet, parse(&entry.formula).ok()?))
    }

    /// The size behind a reference or the name of one.
    pub fn extent(&self, node: NodeId) -> Option<(u32, u32)> {
        let Kind::Reference(index) = self.kind(self.inner(node)) else {
            return None;
        };
        let reference = &self.formula.references()[*index];
        if let Target::Name(name) = &reference.target
            && !self.names.iter().any(|(known, _)| *known == plain(name))
            && let Some((sheet, formula)) = self.definition(reference, name)
        {
            return self.within(sheet, &formula).extent(formula.root());
        }
        self.size(reference)
    }

    fn within<'b>(&'b self, sheet: ObjectId, formula: &'b Formula) -> Scan<'b> {
        Scan {
            formula,
            place: self
                .place
                .map(|(model, at)| (model, CellAddress { table: sheet, ..at })),
            names: Vec::new(),
            depth: self.depth + 1,
        }
    }

    /// A name that nobody defined counts as several, as Excel has it in a file.
    pub fn could_be_several(&self, reference: &Reference) -> bool {
        if let Target::Name(name) = &reference.target
            && !self.names.iter().any(|(known, _)| *known == plain(name))
            && self.size(reference).is_none()
            && self.definition(reference, &plain(name)).is_none()
        {
            return true;
        }
        self.reference(reference)
    }

    /// Whether a name stands for cells, and not for an array or a value of LET.
    pub fn gives_reference(&self, reference: &Reference) -> bool {
        let Target::Name(name) = &reference.target else {
            return true;
        };
        let name = plain(name);
        !self.names.iter().any(|(known, _)| *known == name)
            && self
                .definition(reference, &name)
                .is_none_or(|(sheet, formula)| {
                    let scan = self.within(sheet, &formula);
                    match scan.kind(scan.inner(formula.root())) {
                        Kind::Reference(index) => {
                            scan.gives_reference(&formula.references()[*index])
                        }
                        Kind::Binary { operator, .. } => operator.reference(),
                        Kind::Call { name, .. } => matches!(
                            crate::eval::function_name(name).as_str(),
                            "INDEX" | "INDIRECT" | "OFFSET"
                        ),
                        _ => false,
                    }
                })
    }

    fn reference(&self, reference: &Reference) -> bool {
        if let Target::Name(name) = &reference.target {
            let name = plain(name);
            if let Some((_, several)) = self.names.iter().rev().find(|(known, _)| *known == name) {
                return *several;
            }
            if let Some((sheet, formula)) = self.definition(reference, &name) {
                let mut scan = self.within(sheet, &formula);
                return scan.visit(formula.root()).several;
            }
            return match self.place {
                Some(_) => self.size(reference).is_some_and(|size| size != (1, 1)),
                None => true,
            };
        }
        match &reference.target {
            Target::Cells { last: None, .. } => reference.end_sheet.is_some(),
            _ => self.size(reference) != Some((1, 1)),
        }
    }

    fn visit(&mut self, node: NodeId) -> Found {
        let formula = self.formula;
        match &formula.nodes()[node].kind {
            Kind::Number | Kind::Text(_) | Kind::Boolean(_) | Kind::Error(_) | Kind::Missing => {
                Found::default()
            }
            Kind::Group(inner) => self.visit(*inner),
            Kind::Array { rows, columns, .. } => Found {
                several: rows * columns > 1,
                lifted: false,
            },
            Kind::Reference(index) => Found {
                several: self.reference(&formula.references()[*index]),
                lifted: false,
            },
            Kind::Unary { operator, operand } => {
                let found = self.visit(*operand);
                let several = match operator {
                    Unary::Spill => true,
                    Unary::ImplicitIntersection => false,
                    Unary::Plus | Unary::Minus | Unary::Percent => {
                        return Found {
                            several: found.several,
                            lifted: found.lifted || found.several,
                        };
                    }
                };
                Found { several, ..found }
            }
            Kind::Binary { left, right, .. } => self.binary(node, *left, *right),
            Kind::Invoke { callee, arguments } => {
                let mut lifted = self.visit(*callee).lifted;
                for &argument in arguments {
                    lifted |= self.visit(argument).lifted;
                }
                Found {
                    several: true,
                    lifted,
                }
            }
            Kind::Call { name, arguments } => self.call(name, arguments),
        }
    }

    /// A chain of operators can be longer than the stack is deep, so its left side is followed in a loop.
    fn binary(&mut self, node: NodeId, left: NodeId, right: NodeId) -> Found {
        let formula = self.formula;
        let mut chain = vec![(node, right)];
        let mut first = left;
        while let Kind::Binary { left, right, .. } = &formula.nodes()[first].kind {
            chain.push((first, *right));
            first = *left;
        }
        let mut found = self.visit(first);
        for (node, right) in chain.into_iter().rev() {
            let Kind::Binary { operator, .. } = &formula.nodes()[node].kind else {
                continue;
            };
            let next = self.visit(right);
            let lifted = found.lifted || next.lifted;
            found = match operator {
                Binary::Union => Found {
                    several: false,
                    lifted,
                },
                Binary::Range | Binary::Intersection => Found {
                    several: true,
                    lifted,
                },
                _ => {
                    let several = found.several || next.several;
                    Found {
                        several,
                        lifted: lifted || several,
                    }
                }
            };
        }
        found
    }

    fn call(&mut self, name: &str, arguments: &[NodeId]) -> Found {
        let name = crate::eval::function_name(name);
        let known = self.names.len();
        if name == "LAMBDA" || name == "LET" {
            let Some((&last, given)) = arguments.split_last() else {
                return Found::default();
            };
            let mut lifted = false;
            if name == "LAMBDA" {
                // Nobody knows yet what the parameters will be.
                for &parameter in given {
                    let given = self.given(parameter);
                    self.names.extend(given.map(|name| (name, true)));
                }
            } else {
                for &[name, value] in given.as_chunks::<2>().0 {
                    let value = self.visit(value);
                    lifted |= value.lifted;
                    let given = self.given(name);
                    self.names.extend(given.map(|name| (name, value.several)));
                }
            }
            let found = self.visit(last);
            self.names.truncate(known);
            return Found {
                several: found.several || name == "LAMBDA",
                lifted: found.lifted || lifted,
            };
        }
        let values: Vec<_> = arguments.iter().map(|&node| self.visit(node)).collect();
        let lifted = values.iter().any(|value| value.lifted);
        let Some(roles) = ARGUMENTS.get(name.as_str()) else {
            // The name of a LAMBDA, or a function that Excel was not asked about.
            return Found {
                several: true,
                lifted,
            };
        };
        let single = |index: usize| !matches!(role(roles, index), b'A' | b'R' | b'T');
        let split = values
            .iter()
            .enumerate()
            .any(|(index, value)| value.several && single(index));
        let several = split
            || always_several(&name)
                && (self.place.is_some()
                    || !PICKING.contains(&name.as_str())
                    || values.iter().any(|value| value.several))
            || match name.as_str() {
                "IF" | "CHOOSE" => values.iter().any(|value| value.several),
                "INDEX" => self.index(arguments),
                "OFFSET" => self.offset(arguments, values.first()),
                "XLOOKUP" => arguments.get(2).is_some_and(|&node| {
                    let several = values[2].several;
                    let extent = self.extent(node);
                    extent.map_or(several, |(rows, columns)| rows > 1 && columns > 1)
                }),
                _ => false,
            };
        Found {
            several,
            lifted: lifted || split || name == "CELL",
        }
    }

    fn number(&self, node: NodeId) -> Option<f64> {
        let node = self.inner(node);
        let Kind::Number = self.kind(node) else {
            return None;
        };
        let source = self.formula.source();
        source
            .get(self.formula.nodes()[node].bytes.clone())?
            .parse()
            .ok()
    }

    /// Zero takes a whole row or column. Only a number in the formula and a match are surely something else.
    pub fn index(&self, arguments: &[NodeId]) -> bool {
        let open = arguments.iter().skip(1).take(2).any(|&node| {
            let matched = matches!(self.kind(self.inner(node)), Kind::Call { name, .. }
                if matches!(crate::eval::function_name(name).as_str(), "MATCH" | "XMATCH"));
            !matched && self.number(node).is_none_or(|number| number < 1.0)
        });
        let array = arguments
            .first()
            .is_some_and(|&node| self.extent(node).is_none());
        open || arguments.len() == 2 && array
    }

    pub fn offset(&self, arguments: &[NodeId], base: Option<&Found>) -> bool {
        match arguments.get(3..) {
            None | Some([]) => base.is_some_and(|base| base.several),
            Some(sizes) => sizes.iter().any(|&node| self.number(node) != Some(1.0)),
        }
    }
}

impl Formula {
    /// Whether Excel stores this formula of a cell as an array formula.
    pub fn stores_array(&self, model: &Model, at: CellAddress) -> bool {
        // A plain formula whose signs the reader sets itself means the same.
        let signed = self.nodes().iter().any(|node| {
            let operator = Unary::ImplicitIntersection;
            matches!(node.kind, Kind::Unary { operator: found, .. } if found == operator)
        });
        if signed && matches!(super::unsigned(self.source(), model, at), Ok(Some(_))) {
            return false;
        }
        let found = self.found(Some((model, at)));
        found.several || found.lifted
    }

    /// Whether the formula gives one value for certain, whatever the names in it stand for.
    pub fn gives_one_value(&self) -> bool {
        !self.found(None).several
    }

    fn found(&self, place: Option<(&Model, CellAddress)>) -> Found {
        Scan::new(self, place).visit(self.root())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::edit::set_value;
    use crate::workbook::{define_name, new_workbook};
    use eoc_model::{CellRange, CellValue};

    const ANSWERS: &str = include_str!("../../../../tests/functions/excel-forms.tsv");
    /// Stored as an array without need, which changes neither the formula nor its value in Excel.
    const SPARE: [&str; 4] = [
        "=SUM(IF({TRUE;FALSE},1,3))",
        "=SUM(IF({TRUE;FALSE},$A$1:$A$3,3))",
        "=SUM(IF({TRUE;FALSE},1,$A$1:$A$3))",
        "=SUM(SWITCH(A1,1,7,2,9,$A$1:$A$3))",
    ];

    /// The data of bench/office/excel_forms.ps1.
    pub fn book() -> (eoc_model::Snapshot, ObjectId) {
        let doc = new_workbook().unwrap();
        let start = doc.snapshot().unwrap();
        let sheet = start.model().order()[0];
        let made = doc.edit(start.version(), |tx| {
            let at = |row, column| CellAddress {
                table: sheet,
                row,
                column,
            };
            for (column, title) in [(4, "n"), (5, "m")] {
                set_value(tx, at(0, column), CellValue::Text(title.into()))?;
                for row in 1..3 {
                    set_value(tx, at(row, column), CellValue::Number(row.into()))?;
                }
            }
            crate::structured::create(
                tx,
                CellRange {
                    table: sheet,
                    first_row: 0,
                    first_column: 4,
                    row_count: 3,
                    column_count: 2,
                },
                "Rows",
            )?;
            define_name(tx, None, "Area", "=Sheet1!$A$1:$A$3")?;
            define_name(tx, None, "One", "=Sheet1!$A$2")?;
            define_name(tx, None, "Plus", "=LAMBDA(a,b,a+b)")?;
            define_name(tx, None, "Pair", "={1,2}")
        });
        (made.unwrap(), sheet)
    }

    #[test]
    fn formulas_are_stored_like_excel_stores_them() {
        let (snapshot, sheet) = book();
        let at = CellAddress {
            table: sheet,
            row: 99,
            column: 7,
        };
        let mut count = 0;
        let mut wrong = Vec::new();
        for line in ANSWERS.lines().skip(1) {
            let fields: Vec<_> = line.split('\t').collect();
            let Ok(formula) = parse(fields[0]) else {
                wrong.push(format!("not read: {}", fields[0]));
                continue;
            };
            count += 1;
            let array = formula.stores_array(snapshot.model(), at);
            if array != (fields[1] == "array") && !(array && SPARE.contains(&fields[0])) {
                wrong.push(format!("{} {}", fields[1], fields[0]));
            }
        }
        assert!(
            wrong.is_empty(),
            "{} of {count}\n{}",
            wrong.len(),
            wrong.join("\n")
        );
        assert!(count > 2_400, "{count}");
    }

    #[test]
    fn a_choice_between_single_values_gives_one() {
        for (source, one) in [
            ("=IFS(A1>3,8,A1>0,7)", true),
            ("=SWITCH(A1,3,6,4,8,0)", true),
            ("=CELL(\"row\",A2)", true),
            ("=SUM(FILTER(A1:A4,A1:A4>2))", true),
            ("=IFS(A1:A3>3,8,TRUE,7)", false),
            ("=SWITCH(A1,3,B1:B3,0)", false),
            ("=IFS(A1>3,Some_name,TRUE,7)", false),
            ("=FILTER(A1:A4,A1:A4>2)", false),
        ] {
            assert_eq!(parse(source).unwrap().gives_one_value(), one, "{source}");
        }
    }

    #[test]
    fn a_long_chain_and_names_that_lead_to_each_other_end() {
        let (snapshot, sheet) = book();
        let at = CellAddress {
            table: sheet,
            row: 99,
            column: 7,
        };
        let long = format!("=A1{}", "+1".repeat(4_000));
        assert!(!parse(&long).unwrap().stores_array(snapshot.model(), at));
        let long = format!("=SUM(A1:A3{})", "+1".repeat(4_000));
        assert!(parse(&long).unwrap().stores_array(snapshot.model(), at));
    }
}
