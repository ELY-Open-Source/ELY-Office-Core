//! The @ that Excel shows in a plain formula of a file. Such a formula calculates in the old way: where it needs one
//! value, a range gives the cell in its own row or column, and an array its first value.
//! Excel 16.0.20625 answered for every function and argument: bench/office/excel_forms.ps1.
use std::collections::BTreeMap;

use eoc_model::{CellAddress, Model};

use super::stored::{Found, Scan, always_several, role};
use super::{
    Binary, ExpressionKind as Kind, Formula, NodeId, Reference, Result, Target, Unary,
    from_excel_formula, parse,
};

/// Functions that look at every cell or array they get, one by one.
const PASSING: [&str; 11] = [
    "CELL", "COLUMN", "COLUMNS", "COUNTIF", "INDEX", "N", "OFFSET", "ROW", "ROWS", "SUBTOTAL",
    "SUMIF",
];
/// Functions that give a reference to somewhere else, or read one there.
const LEADING: [&str; 5] = ["HLOOKUP", "INDEX", "INDIRECT", "OFFSET", "VLOOKUP"];
/// Functions that give one value of several even where a function around them would take them all.
const CLOSED: [&str; 9] = [
    "CELL",
    "COLUMN",
    "FILTERXML",
    "FORMULATEXT",
    "HYPERLINK",
    "IFERROR",
    "IFNA",
    "ISFORMULA",
    "ROW",
];
/// Functions that pass on a range of theirs, wherever they stand.
const OPEN: [&str; 11] = [
    "CHOOSE", "IF", "IFERROR", "IFNA", "IFS", "INDEX", "INDIRECT", "LET", "OFFSET", "SWITCH",
    "XLOOKUP",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    Single,
    Range,
    Array,
}

#[derive(Clone, Copy)]
struct Place {
    want: Want,
    /// What stands here reaches the cell one value at a time, so an array constant gives only its first one.
    cell: bool,
    /// A range may stand here, but of an array constant only one value is taken.
    thin: bool,
    /// A function that passes values on stands below one that takes them all.
    hidden: bool,
    /// A sign stands right before it.
    signed: bool,
}

/// What a node can still give after its signs are set.
#[derive(Clone, Copy, Default)]
struct Given {
    several: bool,
    reference: bool,
}

struct Signs<'a> {
    scan: Scan<'a>,
    open: BTreeMap<usize, String>,
    close: BTreeMap<usize, usize>,
    /// Columns of a table, which get the sign inside their brackets.
    columns: BTreeMap<usize, (usize, String)>,
}

impl Signs<'_> {
    fn sign(&mut self, node: NodeId) -> Given {
        let formula = self.scan.formula;
        let expression = &formula.nodes()[node];
        let bytes = expression.bytes.clone();
        if let Kind::Reference(index) = expression.kind
            && let Some(column) = own_row(formula, &formula.references()[index])
        {
            self.columns.insert(bytes.start, (bytes.end, column));
            return Given::default();
        }
        let group = match expression.kind {
            Kind::Binary { operator, .. } => !operator.reference(),
            Kind::Unary { operator, .. } => operator == Unary::Percent,
            _ => false,
        };
        // A node further out is signed later and starts here at the earliest.
        let text = if group { "@(" } else { "@" };
        self.open
            .entry(bytes.start)
            .or_default()
            .insert_str(0, text);
        if group {
            *self.close.entry(bytes.end).or_default() += 1;
        }
        Given::default()
    }

    fn several(&mut self, node: NodeId, signed: bool, reference: bool) -> Given {
        if signed {
            return self.sign(node);
        }
        Given {
            several: true,
            reference,
        }
    }

    fn visit(&mut self, node: NodeId, place: Place) -> Given {
        let formula = self.scan.formula;
        let single = place.want == Want::Single;
        let below = Place {
            want: Want::Range,
            thin: false,
            signed: false,
            ..place
        };
        match &formula.nodes()[node].kind {
            Kind::Number | Kind::Text(_) | Kind::Boolean(_) | Kind::Error(_) | Kind::Missing => {
                Given::default()
            }
            Kind::Group(inner) => self.visit(*inner, place),
            Kind::Array { rows, columns, .. } if rows * columns == 1 => Given::default(),
            Kind::Array { .. } => self.several(node, (single || place.thin) && place.cell, false),
            Kind::Reference(index) => {
                let reference = &formula.references()[*index];
                if !self.scan.could_be_several(reference) {
                    return Given {
                        several: false,
                        reference: true,
                    };
                }
                let area = self.scan.gives_reference(reference);
                self.several(node, single, area)
            }
            Kind::Unary { operator, operand } => match operator {
                Unary::ImplicitIntersection => {
                    self.visit(
                        *operand,
                        Place {
                            signed: true,
                            ..below
                        },
                    );
                    Given::default()
                }
                Unary::Spill => self.several(node, (single || place.thin) && place.cell, true),
                Unary::Plus | Unary::Minus | Unary::Percent => self.operand(*operand, place),
            },
            Kind::Binary {
                operator: Binary::Union,
                left,
                right,
            } => {
                self.visit(*left, below);
                self.visit(*right, below);
                Given {
                    several: false,
                    reference: true,
                }
            }
            Kind::Binary { operator, .. } if operator.reference() => {
                self.several(node, single, true)
            }
            Kind::Binary { .. } => self.operand(node, place),
            Kind::Invoke { callee, arguments } => {
                self.visit(*callee, below);
                for &argument in arguments {
                    self.visit(
                        argument,
                        Place {
                            cell: false,
                            ..below
                        },
                    );
                }
                self.several(node, single && place.cell, false)
            }
            Kind::Call { name, arguments } => self.call(node, name, arguments, place),
        }
    }

    /// The operands of an operator. A chain of them can be longer than the stack is deep.
    fn operand(&mut self, mut node: NodeId, place: Place) -> Given {
        let formula = self.scan.formula;
        let below = Place {
            want: match place.want {
                Want::Array => Want::Array,
                _ => Want::Single,
            },
            thin: false,
            signed: false,
            ..place
        };
        let mut several = false;
        while let Kind::Binary {
            operator,
            left,
            right,
        } = &formula.nodes()[node].kind
            && !operator.reference()
        {
            several |= self.visit(*right, below).several;
            node = *left;
        }
        several |= self.visit(node, below).several;
        Given {
            several,
            reference: false,
        }
    }

    fn call(&mut self, node: NodeId, name: &str, arguments: &[NodeId], place: Place) -> Given {
        let name = crate::eval::function_name(name);
        let single = place.want == Want::Single;
        if name == "LAMBDA" || name == "LET" {
            return self.scope(node, &name, arguments, place);
        }
        let Some(roles) = super::stored::arguments(&name) else {
            let below = Place {
                want: if place.want == Want::Array {
                    Want::Array
                } else {
                    Want::Range
                },
                cell: false,
                thin: false,
                signed: false,
                hidden: false,
            };
            for &argument in arguments {
                self.visit(argument, below);
            }
            // A function of Excel that it was not asked about gives one value.
            if crate::eval::built_in(&name) {
                return Given::default();
            }
            return self.several(node, single && place.cell, false);
        };
        let branches = matches!(name.as_str(), "IF" | "CHOOSE");
        let lookup = matches!(name.as_str(), "VLOOKUP" | "HLOOKUP");
        let passing = name == "T" || PASSING.contains(&name.as_str());
        let mut given = vec![Given::default(); arguments.len()];
        // What IF does with its test depends on what its branches give.
        for index in (0..arguments.len()).rev() {
            let argument = arguments[index];
            let mut letter = role(roles, index);
            if name == "SWITCH" && arguments.len().is_multiple_of(2) && index + 1 == arguments.len()
            {
                letter = b'R';
            }
            let whole = place.want == Want::Array;
            let want = match letter {
                b'U' | b'V' => Want::Single,
                b'A' => Want::Array,
                _ if whole => Want::Array,
                b'B' | b'R' | b'T' => Want::Range,
                _ => Want::Single,
            };
            let whole_sign = lookup && index == 2 && !whole && !place.hidden
                || branches
                    && index == 0
                    && single
                    && given[1..].iter().any(|item| item.several && item.reference);
            let cell = match letter {
                _ if lookup && index == 2 => false,
                b'U' | b'M' => false,
                b'V' => true,
                b'O' => !whole && !place.hidden,
                b'L' | b'T' => place.cell,
                _ => place.cell && (passing || self.leads(argument)),
            };
            let below = Place {
                want,
                cell,
                thin: letter == b'T' && want == Want::Range,
                hidden: passing && !place.cell,
                signed: false,
            };
            given[index] = self.visit(argument, below);
            // N and T give one value here. Only a test such as that of IF takes it for several.
            if want == Want::Single && letter != b'U' && self.first_only(argument) {
                given[index].several = false;
            }
            if whole_sign && given[index].several {
                given[index] = self.sign(argument);
            }
        }
        let taken = given.iter().enumerate();
        let split = taken
            .filter(|(index, _)| matches!(role(roles, *index), b'L' | b'U' | b'V' | b'O' | b'B'))
            .any(|(_, item)| item.several);
        let any = given.iter().any(|item| item.several);
        let several = split
            || always_several(&name)
            || match name.as_str() {
                "IF" | "CHOOSE" => any,
                // Of a range they take the first cell.
                "N" | "T" => any && !given[0].reference,
                "INDEX" => self.scan.index(arguments),
                "OFFSET" => {
                    let base = given.first().map(|item| Found {
                        several: item.several,
                        lifted: false,
                    });
                    self.scan.offset(arguments, base.as_ref())
                }
                "XLOOKUP" if given.len() > 2 => {
                    given[1].several && !given[1].reference
                        || given[2].several
                            && self
                                .scan
                                .extent(arguments[2])
                                .is_none_or(|(rows, columns)| rows > 1 && columns > 1)
                }
                _ => false,
            };
        let reference = match name.as_str() {
            "OFFSET" | "INDEX" | "INDIRECT" => true,
            "IF" | "CHOOSE" => given.iter().skip(1).any(|item| item.reference),
            _ => false,
        };
        if !several || name == "INDEX" && !any {
            return Given {
                several: false,
                reference,
            };
        }
        let signed = match place.want {
            Want::Array => false,
            _ if place.signed || matches!(name.as_str(), "N" | "T") => false,
            _ if CLOSED.contains(&name.as_str()) => true,
            Want::Single => place.cell || OPEN.contains(&name.as_str()),
            Want::Range => false,
        };
        self.several(node, signed, reference)
    }

    fn first_only(&self, argument: NodeId) -> bool {
        matches!(self.scan.kind(argument), Kind::Call { name, .. }
            if matches!(crate::eval::function_name(name).as_str(), "N" | "T"))
    }

    fn leads(&self, argument: NodeId) -> bool {
        matches!(self.scan.kind(argument), Kind::Call { name, .. }
            if LEADING.contains(&crate::eval::function_name(name).as_str()))
    }

    fn scope(&mut self, node: NodeId, name: &str, arguments: &[NodeId], place: Place) -> Given {
        let Some((&last, given)) = arguments.split_last() else {
            return Given::default();
        };
        let below = Place {
            want: Want::Range,
            thin: false,
            signed: false,
            ..place
        };
        let known = self.scan.names.len();
        if name == "LAMBDA" {
            for &parameter in given {
                let parameter = self.scan.given(parameter);
                self.scan.names.extend(parameter.map(|name| (name, true)));
            }
        } else {
            for &[name, value] in given.as_chunks::<2>().0 {
                let several = self.visit(value, below).several;
                let name = self.scan.given(name);
                self.scan.names.extend(name.map(|name| (name, several)));
            }
        }
        let result = self.visit(last, below);
        self.scan.names.truncate(known);
        if name == "LAMBDA" {
            return Given {
                several: true,
                reference: false,
            };
        }
        if !result.several {
            return result;
        }
        let signed = place.want == Want::Single && place.cell;
        self.several(node, signed, result.reference)
    }

    fn apply(self, source: &str) -> String {
        let mut text = String::with_capacity(source.len() + 16);
        let mut copied = 0;
        let mut places: Vec<_> = self.open.keys().chain(self.close.keys()).copied().collect();
        places.extend(self.columns.keys());
        places.sort_unstable();
        places.dedup();
        for at in places {
            text.push_str(&source[copied..at]);
            copied = at;
            if let Some(&count) = self.close.get(&at) {
                text.extend(std::iter::repeat_n(')', count));
            }
            if let Some(signs) = self.open.get(&at) {
                text.push_str(signs);
            }
            if let Some((end, column)) = self.columns.get(&at) {
                text.push_str(column);
                copied = *end;
            }
        }
        text.push_str(&source[copied..]);
        text
    }
}

/// One column of a table, as a reference to its cell in the own row.
fn own_row(formula: &Formula, reference: &Reference) -> Option<String> {
    let Target::Structured(place) = &reference.target else {
        return None;
    };
    if !place.items.is_empty() || place.first_column.is_none() || place.last_column.is_some() {
        return None;
    }
    let mut row = place.clone();
    row.items.push(super::Item::ThisRow);
    let end = reference.target_bytes().start + place.table.as_ref().map_or(0, String::len);
    let name = &formula.source()[reference.bytes.start..end];
    Some(format!("{name}{}", row.own_row(true)?))
}

impl Formula {
    /// A plain formula of a file as Excel shows it, or nothing where it means the same without a sign.
    pub fn signed(&self, model: &Model, at: CellAddress) -> Option<String> {
        let mut signs = Signs {
            scan: Scan::new(self, Some((model, at))),
            open: BTreeMap::new(),
            close: BTreeMap::new(),
            columns: BTreeMap::new(),
        };
        signs.visit(
            self.root(),
            Place {
                want: Want::Single,
                cell: true,
                thin: false,
                signed: false,
                hidden: false,
            },
        );
        if signs.open.is_empty() && signs.columns.is_empty() {
            return None;
        }
        Some(signs.apply(self.source()))
    }
}

/// The formula without its signs, if a file that holds it so means the same. Excel writes plain formulas this way, and
/// older versions know no other.
pub fn unsigned(source: &str, model: &Model, at: CellAddress) -> Result<Option<String>> {
    let shown = from_excel_formula(source)?;
    let formula = parse(&shown)?;
    let mut bare = shown.clone();
    let signs = formula.nodes().iter().filter(|node| {
        matches!(
            node.kind,
            Kind::Unary {
                operator: Unary::ImplicitIntersection,
                ..
            }
        )
    });
    let mut places: Vec<_> = signs.map(|node| node.bytes.start).collect();
    if places.is_empty() {
        return Ok(None);
    }
    places.sort_unstable();
    for at in places.into_iter().rev() {
        bare.remove(at);
    }
    let again = parse(&bare)?.signed(model, at);
    Ok((again == Some(shown)).then_some(bare))
}

#[cfg(test)]
mod tests {
    use super::super::stored::tests::book;
    use super::*;

    const ANSWERS: [&str; 2] = [
        include_str!("../../../../tests/functions/excel-signs.tsv"),
        include_str!("../../../../tests/functions/excel-forms.tsv"),
    ];

    /// The table of this workbook has the name of a function, which Excel then shows. In the third one Excel marks the
    /// parts of the test and not the whole, with the same value.
    const DIFFERENT: [&str; 3] = [
        "=SUM(ROWS($A$1:$A$3*1))",
        "=INDEX(A1:A3,ROWS(A1:A2))",
        "=VLOOKUP($A$1:$B$3,A1:B3,IF(({1;2;3}+One)*Pair,\"t1\",IF(A2,A1,$A$1:$A$3)),FALSE)",
    ];

    /// How a formula reads apart from spaces, letter case and the two ways to write a number or an own row.
    fn even(formula: &str) -> String {
        let text = formula.replace("61.0", "61").replace(' ', "");
        text.replace("@Rows[n]", "Rows[@n]").to_uppercase()
    }

    #[test]
    fn plain_formulas_get_the_signs_of_excel() {
        let (snapshot, sheet) = book();
        let model = snapshot.model();
        let at = CellAddress {
            table: sheet,
            row: 99,
            column: 7,
        };
        let (mut count, mut wrong) = (0, Vec::new());
        for line in ANSWERS.iter().flat_map(|answers| answers.lines().skip(1)) {
            let source = line.split('\t').next().unwrap();
            let shown = line.rsplit('\t').next().unwrap();
            let shown = if shown.is_empty() { source } else { shown };
            count += 1;
            let formula = parse(source).unwrap();
            let signed = formula.signed(model, at);
            let text = signed.as_deref().unwrap_or(source);
            if (even(text) != even(shown)) != DIFFERENT.contains(&source) {
                wrong.push(format!("{source}\n  excel {shown}\n  eoc   {text}"));
            }
            if let Some(signed) = &signed {
                let again = parse(signed).unwrap().signed(model, at);
                assert_eq!(again, None, "{signed}");
                let bare = unsigned(signed, model, at).unwrap();
                let back = bare.and_then(|bare| parse(&bare).unwrap().signed(model, at));
                if !signed.contains("[@") {
                    assert_eq!(back.as_ref(), Some(signed), "{source}");
                }
            }
        }
        assert!(count > 14_000, "{count}");
        assert!(
            wrong.is_empty(),
            "{} of {count}\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }
}
