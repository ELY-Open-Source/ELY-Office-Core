//! Functions as values: which names stand for one, and what other functions read where they are given one.
use super::{
    Engine, EvalError, Expr, Formula, Grid, NodeId, Operand, Program, Result, Value, call, helpers,
    locals::{Closure, Frame, Item, identifier},
    scalar::{error, number},
};
use crate::eval::reference::Load;
use crate::formula::{self, Target};
use eoc_model::ObjectId;
use std::borrow::Cow;
use std::collections::HashMap;

/// A text that no cell holds, because a function equals nothing else.
const NOTHING: char = '\u{ffff}';

/// Functions that need a connection. They are known, but not calculated.
const CONNECTED: [&str; 8] = [
    "CUBEKPIMEMBER",
    "CUBEMEMBER",
    "CUBEMEMBERPROPERTY",
    "CUBERANKEDMEMBER",
    "CUBESET",
    "CUBESETCOUNT",
    "CUBEVALUE",
    "RTD",
];

/// Whether a name without brackets stands for a function.
pub(crate) fn callable(name: &str) -> bool {
    !matches!(name, "DDE" | "FALSE" | "LAMBDA" | "LET" | "LOG10" | "TRUE")
        && (formula::names::known(name)
            || CONNECTED.contains(&name)
            || (0..=254).any(|count| matches!(call::arity(name, count), Ok(true))))
}

/// Whether a call by this name reaches a function even where a parameter has the same name.
pub(crate) fn built_in(name: &str) -> bool {
    let name = call::function(name);
    callable(&name) || matches!(name.as_str(), "FALSE" | "LAMBDA" | "LET" | "LOG10" | "TRUE")
}

/// The function that a stored name with the prefix for functions stands for.
pub(in crate::eval) fn stored(code: &Formula, index: usize) -> Option<String> {
    let reference = &code.references()[index];
    let Target::Name(name) = &reference.target else {
        return None;
    };
    let (head, tail) = name.split_once('.')?;
    let function = reference.qualifier.is_none() && head.eq_ignore_ascii_case("_xleta");
    function.then(|| call::function(tail))
}

/// A name that is not marked as a function.
pub(super) fn bare(code: &Formula, id: NodeId) -> Option<&str> {
    let Expr::Reference(index) = code.nodes()[id].kind else {
        return None;
    };
    identifier(code, id).filter(|_| stored(code, index).is_none())
}

/// Functions that evaluate their arguments themselves.
pub(super) fn lazy(name: &str) -> bool {
    helpers::callback(name, usize::MAX).is_some()
        || matches!(
            name,
            "CHOOSE"
                | "FILTER"
                | "IF"
                | "IFERROR"
                | "IFNA"
                | "IFS"
                | "INDIRECT"
                | "SWITCH"
                | "XLOOKUP"
        )
}

/// The LAMBDA made for each function, number of arguments and sheet.
pub(super) type Stands = HashMap<(String, usize, ObjectId), Closure>;

/// A LAMBDA that hands its arguments to a function.
pub(super) fn stand_in(
    programs: &mut Vec<Program<'_>>,
    stands: &mut Stands,
    name: String,
    count: usize,
    sheet: ObjectId,
) -> Result<Closure> {
    let key = (name, count, sheet);
    if let Some(&closure) = stands.get(&key) {
        return Ok(closure);
    }
    let name = &key.0;
    let names: Vec<String> = (0..count).map(|at| format!("p_{at}")).collect();
    let names = names.join(",");
    let comma = if count == 0 { "" } else { "," };
    let source = format!("=LAMBDA({names}{comma}{name}({names}))");
    let formula = formula::parse(&source).map_err(|_| EvalError::Limit)?;
    let lambda = formula.root();
    programs.push(Program {
        sheet,
        formula: Cow::Owned(formula),
    });
    let frame = Frame {
        program: programs.len() - 1,
        root: lambda,
        locals: None,
        seed: 0,
        depth: 0,
    };
    let closure = Closure { frame, lambda };
    stands.insert(key, closure);
    Ok(closure)
}

/// What a function reads where one of its arguments is a function.
fn reading(name: &str, index: usize, shown: String) -> Value {
    let code = match (name, index) {
        ("ARRAYTOTEXT" | "VALUETOTEXT", 0) => return Value::Text(shown),
        ("COLUMNS" | "ISERR" | "ISERROR" | "ISREF" | "ROWS", _) => return number(0.0),
        ("SWITCH", _) => {
            return Value::Text(NOTHING.to_string().repeat(1 + usize::from(index > 0)));
        }
        ("AVERAGEIF" | "COUNTIF" | "SUMIF", 1)
        | ("HLOOKUP" | "VLOOKUP", 0)
        | ("MATCH" | "XLOOKUP" | "XMATCH", 0 | 1) => return Value::Text(NOTHING.into()),
        ("COUNTIFS", _) if !index.is_multiple_of(2) => return Value::Text(NOTHING.into()),
        ("AVERAGEIFS" | "MAXIFS" | "MINIFS" | "SUMIFS", 1..) if index.is_multiple_of(2) => {
            return Value::Text(NOTHING.into());
        }
        ("FREQUENCY", 1) => return number(0.0),
        ("CHOOSECOLS" | "CHOOSEROWS" | "EXACT", _)
        | ("HYPERLINK", 1)
        | ("WRAPCOLS" | "WRAPROWS", 0 | 2)
        | ("EXPAND", 3) => "#CALC!",
        ("GROWTH" | "LINEST" | "LOGEST" | "TREND", 1) | ("HLOOKUP" | "VLOOKUP", 2) => "#REF!",
        ("PERCENTOF", _) | ("WORKDAY.INTL", 2) => "#NUM!",
        (
            "CHISQ.TEST" | "CHITEST" | "CORREL" | "COVAR" | "COVARIANCE.P" | "COVARIANCE.S"
            | "ERROR.TYPE" | "INTERCEPT" | "LOOKUP" | "PEARSON" | "RSQ" | "SHEET" | "SLOPE"
            | "STEYX" | "SUMX2MY2" | "SUMX2PY2" | "SUMXMY2",
            _,
        )
        | ("FORECAST" | "FORECAST.LINEAR", 1 | 2)
        | ("PROB", 0 | 1)
        | ("HLOOKUP" | "VLOOKUP", 1)
        | ("FIND" | "FINDB", 2) => "#N/A",
        _ => "#VALUE!",
    };
    error(code)
}

/// Functions that take another one as an array of one cell, which shows an error.
fn arrays(name: &str, index: usize) -> bool {
    match name {
        "FILTER" | "HSTACK" | "VSTACK" => true,
        "PIVOTBY" => index < 2,
        "CHOOSECOLS" | "CHOOSEROWS" | "DROP" | "EXPAND" | "GROUPBY" | "INDEX" | "SORT"
        | "SORTBY" | "TAKE" | "TOCOL" | "TOROW" | "TRANSPOSE" | "TRIMRANGE" | "UNIQUE" => {
            index == 0
        }
        _ => false,
    }
}

/// Whether a function takes this many values where it is called by another name.
pub(super) fn takes(name: &str, count: usize) -> Result<bool> {
    let fits = match name {
        "COUNT" | "COUNTA" | "MAX" | "MIN" | "SUM" => count > 0,
        "SORTBY" => count == 2 || !count.is_multiple_of(2),
        _ => true,
    };
    Ok(call::arity(name, count)? && fits)
}

impl Item {
    /// The value of an argument. A function has none, so what counts is how the other one reads it.
    pub fn read_by(self, name: &str, index: usize) -> Operand {
        let shown = match self {
            Self::Data(data) => return data,
            Self::Lambda(_) => "λ".to_owned(),
            Self::Function(name) => name,
            Self::Functions(bundle) => return Operand::Array(bundle.grid()),
        };
        if arrays(name, index) {
            return Operand::Array(Grid::one(error("#CALC!")));
        }
        Operand::Scalar(reading(name, index, shown))
    }
}

/// Conditional functions read cells only. Each value handed over instead of a range gives an error.
pub(super) fn without_cells(name: &str, items: &[Item]) -> Option<Operand> {
    let range = |index: usize| match name {
        "COUNTIF" => index == 0,
        "AVERAGEIF" | "SUMIF" => index == 0 || index == 2,
        "COUNTIFS" => index.is_multiple_of(2),
        "AVERAGEIFS" | "MAXIFS" | "MINIFS" | "SUMIFS" => index == 0 || !index.is_multiple_of(2),
        _ => false,
    };
    let places = items.iter().enumerate().filter(|(index, _)| range(*index));
    places.into_iter().find_map(|(_, item)| match item {
        Item::Data(Operand::Array(grid)) => Some(Operand::Array(Grid {
            shape: grid.shape,
            values: vec![error("#VALUE!"); grid.values.len()],
        })),
        Item::Data(Operand::Scalar(Value::Error(_))) => None,
        Item::Data(Operand::Scalar(_)) => Some(Operand::error("#VALUE!")),
        _ => None,
    })
}

/// What brackets after something that is not a function give.
pub(super) fn refused(callee: Item) -> Operand {
    match callee {
        Item::Data(Operand::Scalar(failure @ Value::Error(_))) => Operand::Scalar(failure),
        Item::Data(Operand::Scalar(Value::Boolean(_)) | Operand::Areas(_)) => {
            Operand::error("#REF!")
        }
        Item::Data(Operand::Array(mut grid)) => {
            grid.values.fill(error("#VALUE!"));
            Operand::Array(grid)
        }
        _ => Operand::error("#VALUE!"),
    }
}

impl Engine<'_> {
    /// Call a function with arguments that may be functions themselves.
    pub(super) fn perform(
        &mut self,
        name: &str,
        items: Vec<Item>,
        sheet: ObjectId,
        site: u64,
    ) -> Result<Load> {
        if matches!(items.as_slice(), [Item::Lambda(_) | Item::Function(_)]) {
            match name {
                "TYPE" => return Ok(Load::Done(Operand::Scalar(number(128.0)))),
                "ERROR.TYPE" => return Ok(Load::Done(Operand::error("#N/A"))),
                _ => {}
            }
        }
        // An order that is a function leaves the rows as they are.
        if name == "SORTBY"
            && let [Item::Data(_), Item::Lambda(_) | Item::Function(_)] = items.as_slice()
        {
            let source = items.into_iter().next().map(Item::data);
            return Ok(Load::Done(source.ok_or(EvalError::Limit)?));
        }
        let read = |(index, item): (usize, Item)| item.read_by(name, index);
        let args = items.into_iter().enumerate().map(read).collect();
        self.call(name, args, sheet, site)
    }
}
