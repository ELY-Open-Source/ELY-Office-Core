// MS-XLSX §2.2.3. The XMATCH storage spelling is also documented by XlsxWriter.
use std::collections::{BTreeMap, BTreeSet};

use super::lexer::{self, Kind, Syntax};
use super::operators::Operators;
use super::{
    ErrorKind, ExpressionKind as Expr, Formula, NodeId, Result, Target, error, microsoft_extension,
    names, parser, valid_name,
};

const PARAM: &str = "_xlpm.";
const OPTIONAL: &str = "_xlop.";

fn future(name: &str) -> Option<&'static str> {
    match name {
        "FILTER" | "SORT" => Some("_xlfn._xlws."),
        "LAMBDA" => Some("_xlfn."),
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
    locals: Vec<(String, &'static str)>,
    insert: BTreeMap<usize, &'static str>,
    tagged: BTreeSet<usize>,
}

impl Storage {
    // MS-XLSB Ftab, lambda-params and let-params. Keep existing optional parameter tags intact.
    fn bind(&mut self, formula: &Formula, id: NodeId) -> Result<()> {
        let node = &formula.nodes()[id];
        let invalid = || error(ErrorKind::InvalidName, node.bytes.clone());
        let Expr::Reference(index) = node.kind else {
            return Err(invalid());
        };
        let name = unqualified(formula, index).ok_or_else(invalid)?;
        let (plain, prefix) = match name.split_once('.') {
            Some((head, tail)) if head.eq_ignore_ascii_case("_xlpm") => {
                self.tagged.insert(node.bytes.start);
                (tail, PARAM)
            }
            Some((head, tail)) if head.eq_ignore_ascii_case("_xlop") => (tail, OPTIONAL),
            _ => {
                self.insert.insert(node.bytes.start, PARAM);
                (name, PARAM)
            }
        };
        if !valid_name(plain) || prefix.len() + plain.encode_utf16().count() > 255 {
            return Err(invalid());
        }
        self.locals.push((plain.to_uppercase(), prefix));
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
                .any(|(bound, _)| *bound == tail.to_uppercase())
        {
            self.tagged.insert(at);
            return true;
        }
        let key = name.to_uppercase();
        if let Some((_, prefix)) = self.locals.iter().rev().find(|(name, _)| *name == key) {
            self.insert.insert(at, prefix);
            true
        } else {
            false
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
                    if let Some(name) = unqualified(formula, *index) {
                        self.local(name, node.bytes.start);
                    }
                }
                Expr::Call { name, arguments } => {
                    let upper = name.to_ascii_uppercase();
                    let local = self.local(name, node.bytes.start);
                    if !local && let Some(prefix) = future(&upper) {
                        self.insert.insert(node.bytes.start, prefix);
                    }
                    let bare = upper.strip_prefix("_XLFN.").unwrap_or(&upper);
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

pub(super) fn tagged_parameters(formula: &Formula) -> Result<BTreeSet<usize>> {
    let mut storage = Storage::default();
    storage.collect(formula)?;
    Ok(storage.tagged)
}

/// Encode explicit @/# and future functions for Excel, retaining '=' and the original references.
pub fn to_excel_formula(source: &str) -> Result<String> {
    if !source.starts_with('=') {
        return Err(error(ErrorKind::MissingPrefix, 0..0));
    }
    let mut scan = lexer::scan(source, Syntax::A1)?;
    let formula = parser::build(source, &mut scan, Syntax::A1)?;
    let mut storage = Storage::default();
    storage.collect(&formula)?;
    let operators = Operators::collect(&formula, Syntax::A1, Syntax::A1);
    if storage.insert.is_empty() && !operators.changed() {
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
        result.push_str(replacement.unwrap_or(&source[start..end]));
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

/// The formula as Excel shows it: without storage prefixes, and with @ and # for their storage calls.
pub fn from_excel_formula(source: &str) -> Result<String> {
    let mut scan = lexer::scan(source, Syntax::A1)?;
    let formula = parser::build(source, &mut scan, Syntax::A1)?;
    let tagged = tagged_parameters(&formula)?;
    let operators = Operators::symbols(&formula);
    let mut result = String::with_capacity(source.len());
    let mut cursor = 0;
    for token in scan.tokens {
        let start = token.bytes.start;
        let text = &source[token.bytes.clone()];
        result.push_str(&source[cursor..start]);
        let symbol = operators.begin(start, &mut result);
        result.push_str(match symbol {
            Some(symbol) => symbol,
            None if tagged.contains(&start) => without(text, PARAM).unwrap_or(text),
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
