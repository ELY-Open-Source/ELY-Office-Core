//! Spreadsheet input and source-preserving references. All offsets are UTF-8 bytes.
mod bar;
mod lexer;
pub(crate) mod names;
mod notation;
mod open;
mod operators;
mod parser;
mod quotes;
mod reference;
mod signs;
mod storage;
mod stored;
mod structured;
pub use signs::unsigned;
pub use storage::{from_excel_formula, to_excel_formula};

use std::ops::Range;
use std::sync::Arc;

pub use bar::{AddressMode, FormulaBar, Highlight, Parameter, ParameterHint};
pub use eoc_model::valid_sheet_name;
use eoc_model::{WORKSHEET_COLUMNS as COLUMNS, WORKSHEET_ROWS as ROWS};
pub use notation::Notation;
pub use open::{from_open_formula, to_open_formula};
pub(crate) use quotes::placed_sheet;
pub use quotes::{quote_sheet, quoted_sheet};
pub(crate) use reference::parameter_name;
pub use reference::{Endpoint, Reference, Target, shift, transpose, valid_name};
pub(crate) use storage::entered;
pub(crate) use structured::escaped;
pub use structured::{Item, Structured};

pub(crate) fn microsoft_extension(name: &str) -> bool {
    matches!(
        name,
        "AGGREGATE"
            | "CONCAT"
            | "FILTER"
            | "IFNA"
            | "IFS"
            | "LET"
            | "MAXIFS"
            | "MINIFS"
            | "MUNIT"
            | "SEQUENCE"
            | "SORT"
            | "SORTBY"
            | "STDEV.S"
            | "SWITCH"
            | "TAKE"
            | "UNIQUE"
            | "XLOOKUP"
            | "XMATCH"
    )
}

const MAX_UNITS: usize = 8192;
const MAX_ARGUMENTS: usize = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    InvalidPosition,
    TooLong,
    TooManyArguments,
    TooManyFunctions,
    InvalidToken,
    InvalidName,
    InvalidSheet,
    InvalidReference,
    InvalidStructure,
    InvalidNumber,
    InvalidArray,
    UnclosedString,
    UnclosedGroup,
    ExpectedExpression,
    ExpectedOperator,
    UnexpectedToken,
    MissingPrefix,
    InvalidCompletion,
    Unrepresentable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormulaError {
    pub kind: ErrorKind,
    pub bytes: Range<usize>,
}

type Result<T> = std::result::Result<T, FormulaError>;

fn error(kind: ErrorKind, bytes: Range<usize>) -> FormulaError {
    FormulaError { kind, bytes }
}

fn limit(source: &str) -> Result<()> {
    let mut remaining = MAX_UNITS;
    for (at, ch) in source.char_indices() {
        if ch.len_utf16() > remaining {
            return Err(error(ErrorKind::TooLong, at..source.len()));
        }
        if (ch.is_control() && !matches!(ch, '\t' | '\n' | '\r'))
            || matches!(ch, '\u{fffe}' | '\u{ffff}')
        {
            return Err(error(ErrorKind::InvalidToken, at..at + ch.len_utf8()));
        }
        remaining -= ch.len_utf16();
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unary {
    Plus,
    Minus,
    Percent,
    ImplicitIntersection,
    Spill,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binary {
    Range,
    Intersection,
    Union,
    Power,
    Multiply,
    Divide,
    Add,
    Subtract,
    Concat,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
}

impl Binary {
    fn reference(self) -> bool {
        matches!(self, Self::Range | Self::Intersection | Self::Union)
    }
}

pub type NodeId = usize;

/// Child indices always precede the parent. A long arithmetic chain needs no recursive drop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expression {
    pub bytes: Range<usize>,
    pub kind: ExpressionKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExpressionKind {
    /// Read the exact decimal literal from the source before applying workbook precision rules.
    Number,
    Text(String),
    Boolean(bool),
    Error(String),
    Reference(usize),
    Missing,
    Group(NodeId),
    Unary {
        operator: Unary,
        operand: NodeId,
    },
    Binary {
        operator: Binary,
        left: NodeId,
        right: NodeId,
    },
    Call {
        name: String,
        arguments: Vec<NodeId>,
    },
    Invoke {
        callee: NodeId,
        arguments: Vec<NodeId>,
    },
    Array {
        rows: usize,
        columns: usize,
        items: Vec<NodeId>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Formula {
    code: Arc<Program>,
    offset: (i64, i64),
}

#[derive(Debug, PartialEq, Eq)]
struct Program {
    source: String,
    references: Vec<Reference>,
    nodes: Vec<Expression>,
    root: NodeId,
    legacy_array: bool,
}

impl Formula {
    pub fn array_result(&self) -> bool {
        let mut root = self.root();
        while let ExpressionKind::Group(inner) = self.nodes()[root].kind {
            root = inner;
        }
        match &self.nodes()[root].kind {
            ExpressionKind::Array { .. }
            | ExpressionKind::Unary {
                operator: Unary::Spill,
                ..
            } => true,
            ExpressionKind::Call { name, .. } => {
                matches!(
                    crate::eval::function_name(name).as_str(),
                    "FILTER"
                        | "UNIQUE"
                        | "TAKE"
                        | "SORT"
                        | "SORTBY"
                        | "TRANSPOSE"
                        | "MINVERSE"
                        | "MMULT"
                        | "MUNIT"
                        | "SEQUENCE"
                ) || crate::eval::signature(name).is_some_and(|row| row.array)
            }
            _ => false,
        }
    }

    pub fn source(&self) -> &str {
        &self.code.source
    }

    /// Bytes that only this copy holds. Filled copies share one parsed program.
    pub(crate) fn own_bytes(&self) -> usize {
        if Arc::strong_count(&self.code) > 1 {
            return 0;
        }
        size_of::<Program>()
            + self.code.source.len()
            + size_of_val(self.code.references.as_slice())
            + size_of_val(self.code.nodes.as_slice())
    }

    pub fn root(&self) -> NodeId {
        self.code.root
    }

    pub fn nodes(&self) -> &[Expression] {
        &self.code.nodes
    }

    pub fn legacy_array(&self) -> bool {
        self.code.legacy_array
    }

    /// Includes names and structured references, in source order. No external source is opened.
    pub fn references(&self) -> &[Reference] {
        &self.code.references
    }

    pub fn shifted(&self, rows: i64, columns: i64) -> Result<String> {
        reference::shifted(self, rows, columns)
    }
}

/// Accepts an A1 expression, its formula-bar form with '=', or the legacy '{=...}' array form.
pub fn parse(source: &str) -> Result<Formula> {
    let mut scan = lexer::scan(source, lexer::Syntax::A1)?;
    parser::build(source, &mut scan, lexer::Syntax::A1)
}
