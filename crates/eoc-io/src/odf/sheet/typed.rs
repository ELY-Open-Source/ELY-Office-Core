//! ODF Part 3 §19.389: keep the cell scalar separate from displayed text and cached results.
use eoc_model::{CalculatedValue, Cell, CellKind, CellValue, Table};
use eoc_table::format::DateSystem;
use eoc_table::formula::{from_open_formula, to_open_formula};
use roxmltree::Node;

use super::{
    OFFICE, TABLE, TEXT, append, append_attribute, constraints, edit_cell, editable_content,
    protected, text,
};
use crate::xml::{Edits, finite_number};
use crate::{Error, Result};

const OF: &str = "urn:oasis:names:tc:opendocument:xmlns:of:1.2";

pub(super) fn errors(node: Node<'_, '_>) -> bool {
    node.document()
        .root_element()
        .attribute((OFFICE, "version"))
        == Some("1.4")
}

fn boolean(text: &str) -> Result<bool> {
    match text.trim() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(Error::InvalidXml),
    }
}

pub(crate) fn formula(node: Node<'_, '_>) -> Option<String> {
    let raw = node.attribute((TABLE, "formula"))?;
    let body = constraints::expression(node, raw)?;
    if body.starts_with('=') || body.starts_with("of:=") {
        return None;
    }
    let source = from_open_formula(body).ok()?;
    if super::scenario::reserved(&source) {
        return None;
    }
    Some(source)
}

pub(super) fn read(node: Node<'_, '_>, text: &str, system: DateSystem) -> Result<CellValue> {
    Ok(match node.attribute((OFFICE, "value-type")) {
        Some("float" | "currency" | "percentage") => CellValue::Number(finite_number(text)?),
        Some(kind @ ("date" | "time")) => match super::dates::value(kind, text, system) {
            Ok(value) => CellValue::Number(value),
            Err(Error::Unsupported) => CellValue::Text(text.to_owned()),
            Err(error) => return Err(error),
        },
        Some("boolean") => CellValue::Boolean(boolean(text)?),
        Some("error") if text.is_empty() => return Err(Error::InvalidXml),
        Some("error") => CellValue::Error(text.to_owned()),
        None if text.is_empty() && !node.has_attribute((OFFICE, "string-value")) => {
            CellValue::Blank
        }
        Some("void") => CellValue::Blank,
        _ => CellValue::Text(text.to_owned()),
    })
}

pub(super) fn same(old: &Table, new: &Table, row: u32, column: u32) -> bool {
    let kind = new.cell_kind(row, column);
    if old.cell_kind(row, column) != kind {
        return false;
    }
    match kind {
        CellKind::Formula => old.formula(row, column) == new.formula(row, column),
        CellKind::Boolean | CellKind::Number => {
            match (old.value(row, column), new.value(row, column)) {
                (CellValue::Number(a), CellValue::Number(b)) => a.to_bits() == b.to_bits(),
                (CellValue::Boolean(a), CellValue::Boolean(b)) => a == b,
                _ => false,
            }
        }
        _ => true,
    }
}

pub(super) fn scalar(node: Node<'_, '_>) -> bool {
    if node.has_tag_name((TABLE, "covered-table-cell")) || node.has_attribute((TABLE, "formula")) {
        return false;
    }
    let kind = node.attribute((OFFICE, "value-type"));
    let key = match kind {
        Some("string") | None => "string-value",
        Some("float" | "percentage" | "currency") => "value",
        Some(kind @ ("date" | "time")) => {
            let key = if kind == "date" {
                "date-value"
            } else {
                "time-value"
            };
            if node
                .attribute((OFFICE, key))
                .is_none_or(|s| super::dates::value(kind, s, DateSystem::ODF).is_err())
            {
                return false;
            }
            key
        }
        Some("boolean") => "boolean-value",
        Some("error") if errors(node) => "error",
        Some("void") => "",
        _ => return false,
    };
    node.attributes().all(|attr| {
        if attr.namespace() == Some(OFFICE) {
            attr.name() == "value-type"
                || attr.name() == key
                || kind == Some("currency") && attr.name() == "currency"
        } else if attr.namespace() == Some(TABLE) {
            !matches!(
                attr.name(),
                "number-matrix-columns-spanned" | "number-matrix-rows-spanned"
            )
        } else {
            !matches!(attr.name(), "formula" | "value-type")
        }
    })
}

#[derive(Clone, Copy)]
enum Scalar {
    Absent,
    Blank,
    Text,
    Number(f64),
    Boolean(bool),
    Error,
}

#[derive(Clone, Copy)]
pub(super) struct Value<'a> {
    pub text: &'a str,
    scalar: Scalar,
    formula: Option<&'a str>,
    matrix: Option<(usize, usize)>,
    trial: Option<super::scenario::Call>,
}

impl<'a> Value<'a> {
    pub(super) fn result(value: &'a CalculatedValue) -> Self {
        let (scalar, text) = match value {
            CalculatedValue::Number(n) => (Scalar::Number(*n), ""),
            CalculatedValue::Boolean(b) => (Scalar::Boolean(*b), if *b { "TRUE" } else { "FALSE" }),
            CalculatedValue::Text(s) => (Scalar::Text, s.as_str()),
            CalculatedValue::Error(s) => (Scalar::Error, s.as_str()),
            CalculatedValue::Blank => (Scalar::Blank, ""),
        };
        Self {
            text,
            scalar,
            formula: None,
            matrix: None,
            trial: None,
        }
    }

    pub(super) fn trial(
        formula: super::scenario::Call,
        cache: Option<&'a CalculatedValue>,
    ) -> Self {
        let mut value = cache.map(Self::result).unwrap_or(Self {
            text: "",
            scalar: Scalar::Absent,
            formula: None,
            matrix: None,
            trial: None,
        });
        value.trial = Some(formula);
        value
    }

    pub(super) fn display(self) -> std::borrow::Cow<'a, str> {
        if let Scalar::Number(n) = self.scalar
            && self.text.is_empty()
        {
            return n.to_string().into();
        }
        self.text.into()
    }

    pub(super) fn from_cell(
        table: &'a Table,
        row: u32,
        column: u32,
        cell: &'a Cell,
        cache: Option<&CalculatedValue>,
    ) -> Result<Self> {
        let text = cell.text.as_str();
        let formula = table.formula(row, column);
        let scalar = match table.cell_kind(row, column) {
            CellKind::Blank if cache.is_none() && table.formula_region(row, column).is_some() => {
                Scalar::Absent
            }
            CellKind::Blank => Scalar::Blank,
            CellKind::Text => Scalar::Text,
            CellKind::Error => Scalar::Error,
            CellKind::Formula => match cache {
                None => Scalar::Absent,
                Some(CalculatedValue::Blank) if text.is_empty() => Scalar::Absent,
                Some(CalculatedValue::Number(n)) => Scalar::Number(*n),
                Some(CalculatedValue::Boolean(b)) => Scalar::Boolean(*b),
                Some(CalculatedValue::Text(s)) if s == text => Scalar::Text,
                Some(CalculatedValue::Error(s)) if s == text => Scalar::Error,
                _ => return Err(Error::Unrepresentable),
            },
            CellKind::Boolean | CellKind::Number => match table.value(row, column) {
                CellValue::Number(n) => Scalar::Number(n),
                CellValue::Boolean(b) => Scalar::Boolean(b),
                _ => return Err(Error::Unrepresentable),
            },
        };
        let matrix = if let Some(source) = formula
            && let Some(region) = table.formula_region(row, column)
            && region.anchor() == (row, column)
            && !matches!(region.kind, eoc_model::FormulaKind::Shared { .. })
        {
            if !super::matrix::fits(source, &region.kind)? {
                return Err(Error::Unrepresentable);
            }
            Some((region.rows.len(), region.columns.len()))
        } else {
            None
        };
        Ok(Self {
            // A moved formula still shows its old text. Without a result nothing vouches for it.
            text: if matches!(scalar, Scalar::Absent) {
                ""
            } else {
                text
            },
            scalar,
            formula,
            matrix,
            trial: None,
        })
    }

    fn simple(self) -> bool {
        self.formula.is_none() && self.trial.is_none() && matches!(self.scalar, Scalar::Text)
    }

    pub(super) fn attributes(
        self,
        original: Option<(Node<'_, '_>, DateSystem)>,
        allow_errors: bool,
    ) -> Result<String> {
        let existing = original.map(|(node, _)| node);
        let mut attrs = String::new();
        if let Some(trial) = self.trial {
            let t = prefix(existing, TABLE, "table", &mut attrs);
            let of = prefix(existing, OF, "of", &mut attrs);
            append(
                &mut attrs,
                &format!(r#" {t}:formula="{of}:={}""#, trial.expression()),
            )?;
        } else if let Some(source) = self.formula {
            if super::scenario::reserved(source) {
                return Err(Error::Unrepresentable);
            }
            let formula = to_open_formula(source).map_err(|_| Error::Unrepresentable)?;
            let t = prefix(existing, TABLE, "table", &mut attrs);
            let of = prefix(existing, OF, "of", &mut attrs);
            append(&mut attrs, &format!(r#" {t}:formula="{of}:="#))?;
            append_attribute(&mut attrs, &formula[4..])?;
            append(&mut attrs, "\"")?;
            if let Some((rows, cols)) = self.matrix {
                append(
                    &mut attrs,
                    &format!(
                        r#" {t}:number-matrix-rows-spanned="{rows}" {t}:number-matrix-columns-spanned="{cols}""#
                    ),
                )?;
            }
        }
        let (kind, value) = match self.scalar {
            Scalar::Absent => return Ok(attrs),
            Scalar::Blank => ("void", None),
            Scalar::Text => ("string", None),
            Scalar::Number(n) => {
                let previous =
                    original
                        .filter(|_| self.formula.is_none())
                        .and_then(|(node, system)| {
                            node.attribute((OFFICE, "value-type"))
                                .map(|kind| (kind, system))
                        });
                if let Some((kind @ ("date" | "time"), system)) = previous {
                    let key = if kind == "date" {
                        "date-value"
                    } else {
                        "time-value"
                    };
                    (kind, Some((key, super::dates::write(kind, n, system)?)))
                } else {
                    let raw = if finite_number(self.text).is_ok_and(|x| x.to_bits() == n.to_bits())
                    {
                        self.text.to_owned()
                    } else {
                        n.to_string()
                    };
                    let kind = match previous {
                        Some((kind @ ("percentage" | "currency"), _)) => kind,
                        _ => "float",
                    };
                    (kind, Some(("value", raw)))
                }
            }
            Scalar::Boolean(b) => {
                let raw = if boolean(self.text) == Ok(b) {
                    self.text.to_owned()
                } else {
                    b.to_string()
                };
                ("boolean", Some(("boolean-value", raw)))
            }
            Scalar::Error if allow_errors => ("error", Some(("error", self.text.to_owned()))),
            Scalar::Error => return Err(Error::Unrepresentable),
        };
        let o = prefix(existing, OFFICE, "office", &mut attrs);
        append(&mut attrs, &format!(r#" {o}:value-type="{kind}""#))?;
        if kind == "currency"
            && let Some(currency) = existing.and_then(|n| n.attribute((OFFICE, "currency")))
        {
            append(&mut attrs, &format!(r#" {o}:currency=""#))?;
            append_attribute(&mut attrs, currency)?;
            append(&mut attrs, "\"")?;
        }
        if let Some((key, value)) = value {
            append(&mut attrs, &format!(r#" {o}:{key}=""#))?;
            append_attribute(&mut attrs, &value)?;
            append(&mut attrs, "\"")?;
        }
        Ok(attrs)
    }
}

fn prefix(existing: Option<Node<'_, '_>>, uri: &str, base: &str, attrs: &mut String) -> String {
    if let Some(node) = existing {
        if let Some(prefix) = node.lookup_prefix(uri) {
            return prefix.to_owned();
        }
    } else if uri != OF {
        return base.to_owned();
    }
    let mut prefix = base.to_owned();
    let mut n = 0;
    while existing.is_some_and(|node| node.lookup_namespace_uri(Some(&prefix)).is_some()) {
        n += 1;
        prefix = format!("{base}{n}");
    }
    attrs.push_str(&format!(r#" xmlns:{prefix}="{uri}""#));
    prefix
}

pub(super) fn edit(
    node: Node<'_, '_>,
    value: Option<Value<'_>>,
    edits: &mut Edits,
    complete: bool,
    trial: bool,
    system: DateSystem,
) -> Result<()> {
    let matrix = super::matrix::present(node);
    let formula = trial && super::matrix::safe(node, true)?
        || (matrix || super::cache::eligible(node, complete)?) && formula(node).is_some();
    if (!formula && !scalar(node)) || protected(node)? {
        return Err(Error::Unrepresentable);
    }
    if !formula
        && matches!(
            node.attribute((OFFICE, "value-type")),
            None | Some("string")
        )
        && value.is_none_or(Value::simple)
    {
        return edit_cell(node, value.map(|v| v.text), edits);
    }
    let p = editable_content(node)?;
    let display = value.map_or("", |v| v.text);
    if display.is_empty()
        && node
            .children()
            .filter(Node::is_element)
            .any(|n| Some(n) != p && !super::notes::plain(n))
    {
        return Err(Error::Unrepresentable);
    }
    if let Some(attr) = node.attribute_node((TABLE, "formula")) {
        edits.replace(attr.range(), String::new());
    }
    if matrix {
        super::matrix::remove_spans(node, edits);
    }
    for attr in node.attributes().filter(|a| a.namespace() == Some(OFFICE)) {
        edits.replace(attr.range(), String::new());
    }
    if let Some(value) = value {
        let range = node.range();
        let xml = &node.document().input_text()[range.clone()];
        let at = range.start
            + xml
                .find([' ', '\n', '\r', '\t', '>', '/'])
                .ok_or(Error::InvalidXml)?;
        edits.replace(
            at..at,
            value.attributes(Some((node, system)), errors(node))?,
        );
    }
    if let Some(p) = p {
        text::set(p, display, edits)?;
    } else if !display.is_empty() {
        edits.append(node, text::paragraph(display)?)?;
    }
    Ok(())
}

// Formula caches keep their prior lexical projection. Newly entered booleans display TRUE/FALSE.
pub(super) fn projection(cell: Node<'_, '_>, value: &str) -> Option<&'static str> {
    if cell.attribute((OFFICE, "value-type")) != Some("boolean")
        || !matches!(value, "true" | "false")
    {
        return None;
    }
    let display = if boolean(value).ok()? {
        "TRUE"
    } else {
        "FALSE"
    };
    let p = cell.children().find(|n| n.has_tag_name((TEXT, "p")))?;
    (p.has_tag_name((TEXT, "p")) && p.children().count() == 1 && p.text() == Some(display))
        .then_some(display)
}
