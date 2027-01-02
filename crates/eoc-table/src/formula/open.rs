//! OpenDocument 1.3, Part 4 §§5.3–5.14. Both notations go through the same expression parser.
use std::ops::Range;

use super::lexer::{Kind, Syntax, quoted, scan};
use super::operators::{self, Operators};
use super::reference::{Read, name_char};
use super::storage::bare_name;
use super::{
    Binary, Endpoint, ErrorKind, ExpressionKind, Formula, Reference, Result, Target, error, limit,
    parameter_name, parser, quote_sheet, quoted_sheet, valid_sheet_name,
};

fn single(source: &str, start: usize) -> Result<(String, usize)> {
    let end = quoted(source, start, '\'')?;
    Ok((source[start + 1..end - 1].replace("''", "'"), end))
}

fn locator(source: &str, start: usize) -> Result<(Option<String>, usize)> {
    if source[start..].starts_with('.') {
        return Ok((None, start + 1));
    }
    let pos = start + usize::from(source[start..].starts_with('$'));
    let (name, end) = if source[pos..].starts_with('\'') {
        single(source, pos)?
    } else {
        let stop = source[pos..]
            .find(['.', ']', ' ', '#', '$', '\''])
            .map_or(source.len(), |n| n + pos);
        (source[pos..stop].to_owned(), stop)
    };
    if !source[end..].starts_with('.') || !valid_sheet_name(&name) {
        return Err(error(ErrorKind::InvalidSheet, start..end));
    }
    Ok((Some(name), end + 1))
}

fn point(source: &str, pos: usize) -> Result<(Endpoint, usize)> {
    let end = source.len()
        - source[pos..]
            .trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '$')
            .len();
    let point = Endpoint::parse(&source[pos..end])
        .ok_or_else(|| error(ErrorKind::InvalidReference, pos..end))?;
    Ok((point, end))
}

fn external(source: &str, start: usize) -> Result<(Option<String>, usize)> {
    if source[start..].starts_with('\'') {
        let (name, after) = single(source, start)?;
        if source[after..].starts_with('#') {
            if name.is_empty() || name.contains(['[', ']']) {
                return Err(error(ErrorKind::Unrepresentable, start..after));
            }
            return Ok((Some(name), after + 1));
        }
    }
    Ok((None, start))
}

fn area(source: &str, start: usize) -> Result<Read> {
    if source[start..]
        .get(..7)
        .is_some_and(|s| s.eq_ignore_ascii_case("[#REF!]"))
    {
        return Ok(Read::Broken(start + 7));
    }
    let (workbook, pos) = external(source, start + 1)?;
    let (sheet, pos) = locator(source, pos)?;
    let (first, mut end) = point(source, pos)?;
    let mut last = None;
    let mut end_sheet = None;
    if source[end..].starts_with(':') {
        let (name, pos) = locator(source, end + 1)?;
        let (second, stop) = point(source, pos)?;
        if !first.matches(second) || (sheet.is_none() && name.is_some()) {
            return Err(error(ErrorKind::InvalidReference, start..stop));
        }
        if name != sheet {
            end_sheet = name;
        }
        last = Some(second);
        end = stop;
    }
    if !source[end..].starts_with(']') || (last.is_none() && !first.cell()) {
        return Err(error(ErrorKind::InvalidReference, start..end));
    }
    Ok(Read::Reference(Box::new(Reference {
        bytes: start..end + 1,
        qualifier: None,
        sheet,
        end_sheet,
        workbook,
        target: Target::Cells { first, last },
    })))
}

pub(super) fn reference(source: &str, start: usize) -> Result<Read> {
    let tail = &source[start..];
    if tail.starts_with('[') {
        return area(source, start);
    }
    if tail.starts_with(|c: char| c == '.' || c.is_ascii_digit()) {
        return Ok(Read::Other);
    }
    let (workbook, mut pos) = external(source, start)?;
    let mut sheet = None;
    if source[pos..].starts_with('\'') || source[pos..].starts_with("$'") {
        (sheet, pos) = locator(source, pos)?;
    }
    let escaped = source[pos..].starts_with("$$");
    if escaped {
        pos += 2;
    }
    let (name, end) = if escaped && source[pos..].starts_with('\'') {
        single(source, pos)?
    } else {
        let end = source.len() - source[pos..].trim_start_matches(name_char).len();
        (source[pos..end].to_owned(), end)
    };
    if pos == start && source[end..].starts_with('(') {
        let known = bare_name(&name).is_some()
            || super::names::to_open(&name.to_ascii_uppercase()).is_some();
        if !name.starts_with(char::is_alphabetic) && !known {
            return Err(error(ErrorKind::InvalidName, start..end));
        }
        return Ok(Read::Other);
    }
    let plain = identifier(&name) || bare_name(&name).is_some();
    if !parameter_name(&name) || (!escaped && !plain) {
        return Err(error(ErrorKind::InvalidName, pos..end));
    }
    Ok(Read::Reference(Box::new(Reference {
        bytes: start..end,
        qualifier: None,
        sheet,
        end_sheet: None,
        workbook,
        target: Target::Name(name),
    })))
}

fn identifier(name: &str) -> bool {
    let body = name.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    name.starts_with(char::is_alphabetic)
        && name.chars().all(|c| c == '_' || c.is_alphanumeric())
        && (body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()))
}

fn sheet_name(sheet: Option<&str>, out: &mut String) {
    if let Some(name) = sheet {
        out.push('$');
        out.push_str(&quoted_sheet(name));
    }
    out.push('.');
}

fn open_address(reference: &Reference, out: &mut String) -> Result<()> {
    let unsupported = || error(ErrorKind::Unrepresentable, reference.bytes.clone());
    if matches!(reference.target, Target::Cells { .. }) {
        out.push('[');
    }
    if let Some(book) = &reference.workbook {
        if book.bytes().all(|b| b.is_ascii_digit()) || book.contains([' ', '"', '#', '\\']) {
            return Err(unsupported());
        }
        out.push_str(&quoted_sheet(book));
        out.push('#');
    }
    match &reference.target {
        Target::Cells { first, last } => {
            sheet_name(reference.sheet.as_deref(), out);
            first.write(out);
            if let Some(&last) = last
                .as_ref()
                .or_else(|| reference.end_sheet.as_ref().map(|_| first))
            {
                out.push(':');
                sheet_name(reference.end_sheet.as_deref(), out);
                last.write(out);
            }
            out.push(']');
        }
        Target::Name(name) => {
            if reference.sheet.is_some() {
                sheet_name(reference.sheet.as_deref(), out);
            }
            if identifier(name) {
                out.push_str(name);
            } else {
                out.push_str("$$");
                out.push_str(&quoted_sheet(name));
            }
        }
        Target::Structured(_) => return Err(unsupported()),
    }
    Ok(())
}

fn excel_address(reference: &Reference, out: &mut String) {
    let mut qualifier = String::new();
    if let Some(book) = &reference.workbook {
        qualifier.push('[');
        qualifier.push_str(book);
        qualifier.push(']');
    }
    if let Some(name) = &reference.sheet {
        qualifier.push_str(name);
    }
    if let Some(name) = &reference.end_sheet {
        qualifier.push(':');
        qualifier.push_str(name);
    }
    if !qualifier.is_empty() {
        out.push_str(&quote_sheet(&qualifier));
        out.push('!');
    }
    match &reference.target {
        Target::Cells { first, last } => {
            first.write(out);
            if let Some(last) = last {
                out.push(':');
                last.write(out);
            }
        }
        Target::Name(name) => out.push_str(name),
        Target::Structured(_) => unreachable!(),
    }
}

fn number(text: &str, out: &mut String) {
    if text.starts_with('.') {
        out.push('0');
    }
    if let Some((before, tail)) = text.split_once('.')
        && (tail.is_empty() || tail.starts_with(['E', 'e']))
    {
        out.push_str(before);
        out.push_str(".0");
        out.push_str(tail);
    } else {
        out.push_str(text);
    }
}

// In A1 a comma at the top of an argument separates arguments. Group a union there.
fn unions(formula: &Formula) -> Vec<Range<usize>> {
    let nodes = formula.nodes();
    let mut grouped = vec![false; nodes.len()];
    for node in nodes {
        match node.kind {
            ExpressionKind::Group(child) => grouped[child] = true,
            ExpressionKind::Binary {
                operator: Binary::Union,
                left,
                right,
            } => {
                grouped[left] = true;
                grouped[right] = true;
            }
            _ => (),
        }
    }
    nodes
        .iter()
        .zip(grouped)
        .filter(|(node, grouped)| {
            !*grouped
                && matches!(
                    node.kind,
                    ExpressionKind::Binary {
                        operator: Binary::Union,
                        ..
                    }
                )
        })
        .map(|(node, _)| node.bytes.clone())
        .collect()
}

fn function(text: &str, excel: bool, bytes: Range<usize>, out: &mut String) -> Result<()> {
    let upper = text.to_ascii_uppercase();
    if upper == BETA_OPEN || upper == BETA_EXCEL {
        out.push_str(if excel { "BETADIST" } else { "BETA.DIST" });
        return Ok(());
    }
    if !excel {
        if let Some(name) = upper
            .strip_prefix("COM.MICROSOFT.")
            .filter(|name| *name == "LAMBDA" || super::microsoft_extension(name))
        {
            out.push_str(name);
        } else if let Some(name) = bare_name(text) {
            out.push_str(name);
        } else {
            out.push_str(super::names::from_open(&upper).unwrap_or(text));
        }
        return Ok(());
    }
    if operators::alias(text, Syntax::Open).is_some() {
        return Err(error(ErrorKind::Unrepresentable, bytes));
    }
    let name = upper.strip_prefix("_XLFN.").unwrap_or(&upper);
    let name = name.strip_prefix("_XLWS.").unwrap_or(name);
    if let Some(open) = super::names::to_open(name) {
        out.push_str(open);
        return Ok(());
    }
    match name {
        "LAMBDA" => out.push_str("COM.MICROSOFT.LAMBDA"),
        "STDEV.S" => out.push_str("STDEV"),
        "IFNA" | "MUNIT" => out.push_str(name),
        _ if super::microsoft_extension(name) => {
            out.push_str("COM.MICROSOFT.");
            out.push_str(name);
        }
        _ if !text.starts_with(char::is_alphabetic) || text.contains(['?', '\\']) => {
            return Err(error(ErrorKind::Unrepresentable, bytes));
        }
        _ => out.push_str(text),
    }
    Ok(())
}

/// The density flag of a beta distribution stands before the bounds in Excel and after them in ODF.
fn reorder_beta(source: &str, syntax: Syntax) -> Result<String> {
    let excel = syntax == Syntax::A1;
    let (from, to) = if excel {
        ("BETA.DIST", BETA_OPEN)
    } else {
        ("BETADIST", BETA_EXCEL)
    };
    let mut source = source.to_owned();
    while source.to_ascii_uppercase().contains(from) {
        let mut scan = scan(&source, syntax)?;
        let formula = parser::build(&source, &mut scan, syntax)?;
        let found = formula.nodes().iter().find_map(|node| match &node.kind {
            ExpressionKind::Call { name, arguments } => {
                let upper = name.to_ascii_uppercase();
                let bare = upper.strip_prefix("_XLFN.").unwrap_or(&upper);
                (bare == from).then(|| (node.bytes.clone(), arguments.clone()))
            }
            _ => None,
        });
        let Some((bytes, arguments)) = found else {
            break;
        };
        let part = |index: usize, default: &'static str| match arguments.get(index) {
            Some(&id) if !formula.nodes()[id].bytes.is_empty() => {
                source[formula.nodes()[id].bytes.clone()].to_owned()
            }
            _ => default.to_owned(),
        };
        let first = [part(0, ""), part(1, ""), part(2, "")];
        let rest = if excel {
            [part(4, "0"), part(5, "1"), part(3, "FALSE")]
        } else {
            // A flag that is left out means the distribution, an empty one the density.
            let flag = part(
                5,
                if arguments.len() > 5 {
                    "FALSE()"
                } else {
                    "TRUE()"
                },
            );
            [flag, part(3, "0"), part(4, "1")]
        };
        let separator = if excel { "," } else { ";" };
        let call = format!("{to}({})", [first, rest].concat().join(separator));
        source.replace_range(bytes, &call);
    }
    Ok(source)
}

/// Stand-ins that `function` replaces, so that a call is not reordered twice.
const BETA_OPEN: &str = "EOC.BETA.OPEN";
const BETA_EXCEL: &str = "EOC.BETA.EXCEL";

fn translate(source: &str, syntax: Syntax) -> Result<String> {
    let source = &reorder_beta(source, syntax)?;
    let mut scan = scan(source, syntax)?;
    let formula = parser::build(source, &mut scan, syntax)?;
    let excel = syntax == Syntax::A1;
    if formula.legacy_array() {
        return Err(error(ErrorKind::Unrepresentable, 0..source.len()));
    }
    if let Some(invoke) = formula
        .nodes()
        .iter()
        .find(|n| matches!(n.kind, ExpressionKind::Invoke { .. }))
    {
        return Err(error(ErrorKind::Unrepresentable, invoke.bytes.clone()));
    }
    let prefixes = if excel {
        super::storage::open_prefixes(&formula, source)?
    } else {
        Default::default()
    };
    let mut starts = vec![false; source.len() + 1];
    let mut ends = vec![false; source.len() + 1];
    if !excel {
        for group in unions(&formula) {
            starts[group.start] = true;
            ends[group.end] = true;
        }
    }
    let target = if excel { Syntax::Open } else { Syntax::A1 };
    let operators = Operators::collect(&formula, syntax, target);
    let mut out = String::from(if excel { "of:=" } else { "=" });
    let mut copied = if !excel && source.starts_with("of:=") {
        4
    } else {
        usize::from(source.starts_with('='))
    };
    // Before a sheet, A1 takes the name and the colon for the first of several sheets.
    let references = formula.references();
    for run in scan.tokens.windows(3).filter(|_| !excel) {
        if let [
            Kind::Reference(name),
            Kind::Binary(Binary::Range),
            Kind::Reference(cell),
        ] = [&run[0], &run[1], &run[2]].map(|token| token.kind)
            && matches!(references[name].target, Target::Name(_))
            && references[name].qualifier.is_none()
            && references[cell].sheet.is_some()
        {
            return Err(error(ErrorKind::Unrepresentable, run[2].bytes.clone()));
        }
    }
    for token in scan.tokens {
        let text = &source[token.bytes.clone()];
        out.push_str(&source[copied..token.bytes.start]);
        if starts[token.bytes.start] {
            out.push('(');
        }
        if let Some(replacement) = operators.begin(token.bytes.start, &mut out) {
            out.push_str(replacement);
        } else if let Some(prefix) = prefixes.get(&token.bytes.start) {
            out.push_str(prefix);
            out.push_str(bare_name(text).unwrap_or(text));
        } else {
            match token.kind {
                Kind::Reference(id) if excel => open_address(&formula.references()[id], &mut out)?,
                Kind::Reference(id) => match bare_name(text) {
                    Some(name) => out.push_str(name),
                    None => excel_address(&formula.references()[id], &mut out),
                },
                Kind::Binary(Binary::Intersection) => out.push(if excel { '!' } else { ' ' }),
                Kind::Binary(Binary::Union) => out.push(if excel { '~' } else { ',' }),
                Kind::Separator => out.push(if excel { ';' } else { ',' }),
                Kind::EndRow => out.push(if excel { '|' } else { ';' }),
                Kind::Number if excel => number(text, &mut out),
                Kind::Boolean(value) => {
                    out.push_str(if value { "TRUE" } else { "FALSE" });
                    if excel {
                        out.push_str("()");
                    }
                }
                Kind::Error
                    if text
                        .to_ascii_uppercase()
                        .trim_end_matches(']')
                        .ends_with("#REF!") =>
                {
                    out.push_str(if excel { "[#REF!]" } else { "#REF!" });
                }
                Kind::Implicit | Kind::Spill => {
                    return Err(error(ErrorKind::Unrepresentable, token.bytes));
                }
                Kind::Function => function(text, excel, token.bytes.clone(), &mut out)?,
                _ => out.push_str(text),
            }
        }
        operators.end(token.bytes.end, &mut out);
        if ends[token.bytes.end] {
            out.push(')');
        }
        copied = token.bytes.end;
    }
    out.push_str(&source[copied..]);
    limit(if excel { &out[4..] } else { &out }).map_err(|e| error(e.kind, 0..source.len()))?;
    if operators.changed() {
        let mut check =
            super::lexer::scan(&out, target).map_err(|e| error(e.kind, 0..source.len()))?;
        parser::build(&out, &mut check, target).map_err(|e| error(e.kind, 0..source.len()))?;
    }
    Ok(out)
}

/// Translate a decoded ODF formula attribute or its expression body to A1 with a leading '='.
pub fn from_open_formula(source: &str) -> Result<String> {
    translate(source, Syntax::Open)
}

/// Return the unescaped ODF attribute value including the 'of:=' namespace prefix.
pub fn to_open_formula(source: &str) -> Result<String> {
    translate(source, Syntax::A1)
}
