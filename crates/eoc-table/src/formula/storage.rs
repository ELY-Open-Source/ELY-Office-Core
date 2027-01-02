// MS-XLSX §2.2.3. The XMATCH storage spelling is also documented by XlsxWriter.
use std::collections::{BTreeMap, BTreeSet};

use super::lexer::{self, Kind, Syntax};
use super::operators::Operators;
use super::{
    ErrorKind, ExpressionKind as Expr, Formula, NodeId, Result, Target, error, microsoft_extension,
    names, parameter_name, parser, quote_sheet, quoted_sheet, valid_name,
};

const PARAM: &str = "_xlpm.";
const OPTIONAL: &str = "_xlop.";
const FUNCTION: &str = "_xleta.";

/// A name without the prefix that marks a parameter or a function used as a value.
pub(super) fn bare_name(name: &str) -> Option<&str> {
    let (head, tail) = name.split_once('.')?;
    let head = head.to_ascii_lowercase();
    (matches!(head.as_str(), "_xlpm" | "_xleta") && parameter_name(tail)).then_some(tail)
}

fn future(name: &str) -> Option<&'static str> {
    match name {
        "FILTER" | "SORT" => Some("_xlfn._xlws."),
        "ENCODEURL" | "FILTERXML" | "LAMBDA" | "WEBSERVICE" => Some("_xlfn."),
        _ if microsoft_extension(name) || names::future(name) => Some("_xlfn."),
        _ => None,
    }
}

fn unqualified(formula: &Formula, index: usize) -> Option<&str> {
    let reference = &formula.references()[index];
    let Target::Name(name) = &reference.target else {
        return None;
    };
    reference.qualifier.is_none().then_some(name)
}

enum Visit {
    Node(NodeId),
    Bind(NodeId),
    Leave(usize),
}

#[derive(Default)]
struct Storage {
    locals: Vec<String>,
    insert: BTreeMap<usize, &'static str>,
    tagged: BTreeSet<usize>,
    /// Words with another form in the file: optional parameters in brackets, and references to the own row.
    rewritten: BTreeMap<usize, String>,
    optional: BTreeSet<usize>,
    /// Functions named where a LAMBDA is expected, and marked ones everywhere.
    functions: BTreeSet<usize>,
    /// Other names that could stand for a function.
    named: BTreeSet<usize>,
}

impl Storage {
    // MS-XLSB Ftab, lambda-params and let-params. Keep existing optional parameter tags intact.
    fn bind(&mut self, formula: &Formula, id: NodeId) -> Result<()> {
        let node = &formula.nodes()[id];
        let invalid = || error(ErrorKind::InvalidName, node.bytes.clone());
        let Expr::Reference(index) = node.kind else {
            return Err(invalid());
        };
        if let Target::Structured(place) = &formula.references()[index].target
            && let Some(name) = place.bracketed().filter(|name| parameter_name(name))
        {
            let stored = format!("{OPTIONAL}{name}");
            self.rewritten.insert(node.bytes.start, stored);
            self.optional.insert(node.bytes.start);
            self.locals.push(name.to_uppercase());
            return Ok(());
        }
        let name = unqualified(formula, index).ok_or_else(invalid)?;
        let (plain, prefix) = match name.split_once('.') {
            Some((head, tail)) if head.eq_ignore_ascii_case("_xlpm") => {
                self.tagged.insert(node.bytes.start);
                (tail, PARAM)
            }
            Some((head, tail)) if head.eq_ignore_ascii_case("_xlop") => {
                self.optional.insert(node.bytes.start);
                (tail, OPTIONAL)
            }
            _ => {
                self.insert.insert(node.bytes.start, PARAM);
                (name, PARAM)
            }
        };
        if !parameter_name(plain) || prefix.len() + plain.encode_utf16().count() > 255 {
            return Err(invalid());
        }
        self.locals.push(plain.to_uppercase());
        Ok(())
    }

    fn local(&mut self, name: &str, at: usize) -> bool {
        if self.locals.is_empty() {
            return false;
        }
        if let Some((head, tail)) = name.split_once('.')
            && head.eq_ignore_ascii_case("_xlpm")
            && self
                .locals
                .iter()
                .rev()
                .any(|bound| *bound == tail.to_uppercase())
        {
            self.tagged.insert(at);
            return true;
        }
        let key = name.to_uppercase();
        let bound = self.locals.contains(&key);
        if bound {
            self.insert.insert(at, PARAM);
        }
        bound
    }

    /// BYROW and its kin take a function by its name, which Excel stores with a prefix of its own. GROUPBY also
    /// takes several of them in HSTACK or VSTACK.
    fn function(&mut self, formula: &Formula, id: NodeId) {
        let node = &formula.nodes()[id];
        if let Expr::Call { name, arguments } = &node.kind
            && matches!(
                crate::eval::function_name(name).as_str(),
                "HSTACK" | "VSTACK"
            )
        {
            for &argument in arguments {
                if matches!(formula.nodes()[argument].kind, Expr::Reference(_)) {
                    self.function(formula, argument);
                }
            }
            return;
        }
        let Expr::Reference(index) = node.kind else {
            return;
        };
        let Some(name) = unqualified(formula, index) else {
            return;
        };
        if self.locals.contains(&name.to_uppercase()) {
            return;
        }
        if name.to_ascii_lowercase().starts_with(FUNCTION) {
            self.functions.insert(node.bytes.start);
        } else if crate::eval::callable(&crate::eval::function_name(name)) {
            self.functions.insert(node.bytes.start);
            self.insert.insert(node.bytes.start, FUNCTION);
        }
    }

    fn collect(&mut self, formula: &Formula) -> Result<()> {
        let mut work = vec![Visit::Node(formula.root())];
        while let Some(task) = work.pop() {
            let id = match task {
                Visit::Node(id) => id,
                Visit::Bind(id) => {
                    self.bind(formula, id)?;
                    continue;
                }
                Visit::Leave(count) => {
                    self.locals.truncate(count);
                    continue;
                }
            };
            let node = &formula.nodes()[id];
            match &node.kind {
                Expr::Reference(index) => {
                    let start = node.bytes.start;
                    if let Some(name) = unqualified(formula, *index)
                        && !self.local(name, start)
                    {
                        if !valid_name(name) {
                            return Err(error(ErrorKind::InvalidName, node.bytes.clone()));
                        }
                        if without(name, FUNCTION).is_some() {
                            self.functions.insert(start);
                        } else if crate::eval::callable(&crate::eval::function_name(name)) {
                            self.named.insert(start);
                        }
                    }
                }
                Expr::Call { name, arguments } => {
                    let upper = name.to_ascii_uppercase();
                    let local = !crate::eval::built_in(name) && self.local(name, node.bytes.start);
                    if !local && let Some(prefix) = future(&upper) {
                        self.insert.insert(node.bytes.start, prefix);
                    }
                    let bare = upper.strip_prefix("_XLFN.").unwrap_or(&upper);
                    if let Some(at) = crate::eval::callback(bare, arguments.len())
                        && !local
                    {
                        self.function(formula, arguments[at]);
                    }
                    if local || !matches!(bare, "LET" | "LAMBDA") {
                        work.extend(arguments.iter().copied().map(Visit::Node));
                        continue;
                    }
                    let Some((&body, params)) = arguments.split_last() else {
                        return Err(error(ErrorKind::ExpectedExpression, node.bytes.clone()));
                    };
                    work.push(Visit::Leave(self.locals.len()));
                    work.push(Visit::Node(body));
                    if bare == "LAMBDA" {
                        work.extend(params.iter().rev().copied().map(Visit::Bind));
                    } else {
                        if params.is_empty() || !params.len().is_multiple_of(2) {
                            return Err(error(ErrorKind::Unrepresentable, node.bytes.clone()));
                        }
                        // LET's initializer sees only preceding bindings, including outer bindings.
                        for &[name, value] in params.as_chunks::<2>().0.iter().rev() {
                            work.push(Visit::Bind(name));
                            work.push(Visit::Node(value));
                        }
                    }
                }
                Expr::Invoke { callee, arguments } => {
                    work.push(Visit::Node(*callee));
                    work.extend(arguments.iter().copied().map(Visit::Node));
                }
                Expr::Group(id) | Expr::Unary { operand: id, .. } => work.push(Visit::Node(*id)),
                Expr::Binary { left, right, .. } => {
                    work.push(Visit::Node(*left));
                    work.push(Visit::Node(*right));
                }
                Expr::Number
                | Expr::Text(_)
                | Expr::Boolean(_)
                | Expr::Error(_)
                | Expr::Missing
                | Expr::Array { .. } => {}
            }
        }
        Ok(())
    }
}

/// Refuses names that only a parameter may have where no LET or LAMBDA defines them.
pub(super) fn check_names(formula: &Formula) -> Result<()> {
    let plain = |index| unqualified(formula, index).is_none_or(valid_name);
    if (0..formula.references().len()).all(plain) {
        return Ok(());
    }
    Storage::default().collect(formula)
}

/// Marks the functions that an entered formula names as values, as Excel does. Defined names come first.
pub(crate) fn entered(formula: &Formula, defined: impl Fn(&str) -> bool) -> Result<String> {
    let source = formula.source();
    let function = |index| {
        unqualified(formula, index)
            .is_some_and(|name| crate::eval::callable(&crate::eval::function_name(name)))
    };
    if !(0..formula.references().len()).any(function) {
        return Ok(source.to_owned());
    }
    let mut storage = Storage::default();
    storage.collect(formula)?;
    let mut result = String::with_capacity(source.len());
    let mut cursor = 0;
    for reference in formula.references() {
        let bytes = reference.bytes.clone();
        // Where a LAMBDA is expected, the name alone says enough.
        let marked = storage.named.contains(&bytes.start)
            && !storage.functions.contains(&bytes.start)
            && !defined(&source[bytes.clone()]);
        if marked {
            result.push_str(&source[cursor..bytes.start]);
            result.push_str(FUNCTION);
            cursor = bytes.start;
        }
    }
    result.push_str(&source[cursor..]);
    super::parse(&result)?;
    Ok(result)
}

/// The prefix of each parameter and function name in OpenDocument. Without them Excel keeps only the last value of the
/// cell and loses its formula.
pub(super) fn open_prefixes(
    formula: &Formula,
    source: &str,
) -> Result<BTreeMap<usize, &'static str>> {
    let mut needed = source.to_ascii_lowercase().contains(PARAM);
    for node in formula.nodes() {
        if let Expr::Call { name, arguments } = &node.kind {
            let name = crate::eval::function_name(name);
            needed |= matches!(name.as_str(), "LAMBDA" | "LET")
                || crate::eval::callback(&name, arguments.len()).is_some();
        }
    }
    let mut found = BTreeMap::new();
    if !needed {
        return Ok(found);
    }
    let mut storage = Storage::default();
    storage.collect(formula)?;
    // How Excel writes optional parameters there has not been seen.
    if let Some(&at) = storage.optional.first() {
        return Err(error(ErrorKind::Unrepresentable, at..at));
    }
    for at in storage.functions {
        found.insert(at, FUNCTION);
    }
    for at in storage.tagged {
        found.insert(at, PARAM);
    }
    for (at, prefix) in storage.insert {
        if prefix == PARAM {
            found.insert(at, PARAM);
        }
    }
    Ok(found)
}

/// Encode explicit @/# and future functions for Excel, retaining '=' and the original references.
pub fn to_excel_formula(source: &str) -> Result<String> {
    if !source.starts_with('=') {
        return Err(error(ErrorKind::MissingPrefix, 0..0));
    }
    let mut scan = lexer::scan(source, Syntax::A1)?;
    let formula = parser::build(source, &mut scan, Syntax::A1)?;
    if let Some(quoted) = quoted_spans(source, &formula) {
        return to_excel_formula(&quoted);
    }
    let mut storage = Storage::default();
    storage.collect(&formula)?;
    storage.rewritten.extend(own_rows(&formula, false));
    let operators = Operators::collect(&formula, Syntax::A1, Syntax::A1);
    if storage.insert.is_empty() && storage.rewritten.is_empty() && !operators.changed() {
        return Ok(source.to_owned());
    }
    let mut result = String::with_capacity(source.len());
    let mut cursor = 0;
    for token in scan.tokens {
        let start = token.bytes.start;
        let end = token.bytes.end;
        result.push_str(&source[cursor..start]);
        let replacement = operators.begin(start, &mut result);
        if let Some(prefix) = storage.insert.get(&start) {
            result.push_str(prefix);
        }
        let rewritten = storage.rewritten.get(&start).map(String::as_str);
        result.push_str(rewritten.or(replacement).unwrap_or(&source[start..end]));
        operators.end(end, &mut result);
        cursor = end;
    }
    result.push_str(&source[cursor..]);
    if result.encode_utf16().count() > super::MAX_UNITS {
        return Err(error(ErrorKind::TooLong, 0..source.len()));
    }
    if operators.changed() {
        super::parse(&result).map_err(|e| error(e.kind, 0..source.len()))?;
    }
    Ok(result)
}

/// Quotes around spans of sheets such as Q1:Q4, whose names look like cells. Excel 16.0.20625 refuses a workbook with a
/// defined name that lacks them.
fn quoted_spans(source: &str, formula: &Formula) -> Option<String> {
    let mut quoted: Option<String> = None;
    for reference in formula.references().iter().rev() {
        let (Some(first), Some(last), Some(place)) = (
            reference.sheet.as_deref(),
            reference.end_sheet.as_deref(),
            reference.qualifier.clone(),
        ) else {
            continue;
        };
        let plain = [first, last].iter().all(|name| quote_sheet(name) == *name);
        if !plain && !source[place.clone()].starts_with('\'') {
            let span = quoted_sheet(&source[place.clone()]);
            quoted
                .get_or_insert_with(|| source.to_owned())
                .replace_range(place, &span);
        }
    }
    quoted
}

/// The references to the own row that are written in the other of their two forms.
fn own_rows(formula: &Formula, short: bool) -> BTreeMap<usize, String> {
    let source = formula.source();
    let rows = formula.references().iter().filter_map(|reference| {
        let Target::Structured(place) = &reference.target else {
            return None;
        };
        let columns = place.own_row(short)?;
        let at = reference.target_bytes();
        let (name, brackets) = source[at.clone()].split_once('[')?;
        if brackets.trim_start().starts_with('@') == short {
            return None;
        }
        let start = reference.bytes.start;
        Some((
            start,
            format!("{}{name}{columns}", &source[start..at.start]),
        ))
    });
    rows.collect()
}

fn without<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    let (head, tail) = name.split_at_checked(prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then_some(tail)
}

/// The name Excel shows. It keeps the prefix of a function that it does not know.
fn shown(name: &str) -> &str {
    without(name, "_xlfn.")
        .map(|bare| without(bare, "_xlws.").unwrap_or(bare))
        .filter(|bare| future(&bare.to_ascii_uppercase()).is_some())
        .unwrap_or(name)
}

/// The formula as Excel shows it: without storage prefixes, and with @ and # for what stands for them in a file.
pub fn from_excel_formula(source: &str) -> Result<String> {
    let mut scan = lexer::scan(source, Syntax::A1)?;
    let formula = parser::build(source, &mut scan, Syntax::A1)?;
    let mut names = Storage::default();
    names.collect(&formula)?;
    let rows = own_rows(&formula, true);
    let operators = Operators::symbols(&formula);
    let mut result = String::with_capacity(source.len());
    let mut cursor = 0;
    for token in scan.tokens {
        let start = token.bytes.start;
        let text = &source[token.bytes.clone()];
        result.push_str(&source[cursor..start]);
        let symbol = operators.begin(start, &mut result);
        if let Some(name) = without(text, OPTIONAL).filter(|_| names.optional.contains(&start)) {
            result.push_str(&format!("[{name}]"));
            cursor = token.bytes.end;
            continue;
        }
        result.push_str(match symbol {
            Some(symbol) => symbol,
            None if rows.contains_key(&start) => &rows[&start],
            None if names.tagged.contains(&start) => without(text, PARAM).unwrap_or(text),
            None if names.functions.contains(&start) => without(text, FUNCTION).unwrap_or(text),
            None if token.kind == Kind::Function => shown(text),
            None => text,
        });
        cursor = token.bytes.end;
    }
    result.push_str(&source[cursor..]);
    if operators.changed() {
        super::parse(&result).map_err(|e| error(e.kind, 0..source.len()))?;
    }
    Ok(result)
}
