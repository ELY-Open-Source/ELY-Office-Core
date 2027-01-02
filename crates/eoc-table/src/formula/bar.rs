use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{CellRange, ObjectId};

use super::lexer::{Kind, Scan, Syntax, Token, scan};
use super::reference::{name_char, name_start};
use super::{
    COLUMNS, Endpoint, ErrorKind, Formula, MAX_UNITS, Notation, ROWS, Reference, Result, Target,
    error, from_excel_formula, limit, parse, quote_sheet, valid_sheet_name,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AddressMode {
    #[default]
    Relative,
    Absolute,
    AbsoluteRow,
    AbsoluteColumn,
}

impl AddressMode {
    fn apply(self, point: &mut Endpoint) {
        point.absolute_column =
            point.column.is_some() && matches!(self, Self::Absolute | Self::AbsoluteColumn);
        point.absolute_row =
            point.row.is_some() && matches!(self, Self::Absolute | Self::AbsoluteRow);
    }

    fn cycle(point: &mut Endpoint) {
        if !point.cell() {
            if point.absolute_column || point.absolute_row {
                Self::Relative.apply(point);
            } else {
                Self::Absolute.apply(point);
            }
            return;
        }
        let next = match (point.absolute_row, point.absolute_column) {
            (false, false) => Self::Absolute,
            (true, true) => Self::AbsoluteRow,
            (true, false) => Self::AbsoluteColumn,
            (false, true) => Self::Relative,
        };
        next.apply(point);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Highlight {
    pub reference: Reference,
    /// An index into the host's reference palette. Repeated addresses share a slot.
    pub color: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parameter {
    Number,
    Digits,
    Range,
    Criteria,
    SumRange,
    AverageRange,
    Test,
    IfTrue,
    IfFalse,
    Value,
    IfError,
    LookupValue,
    LookupRange,
    ReturnRange,
    IfMissing,
    MatchMode,
    SearchMode,
    Table,
    Column,
    Row,
    Area,
    MatchType,
    Reference,
    Rows,
    Columns,
    Height,
    Width,
    Include,
    IfEmpty,
    Start,
    Step,
    End,
    Name,
    Calculation,
    NameOrCalculation,
    CaseValue,
    CaseResult,
    DefaultValue,
    Index,
    SortKey,
    Order,
    ByColumn,
    ExactlyOnce,
    MaxRange,
    MinRange,
    FunctionNumber,
    Options,
    Rank,
    Percentile,
    Quartile,
    Field,
    Size,
    Divisor,
    Chosen,
    ReferenceStyle,
    Text,
    Length,
    FormatCode,
    Location,
    Label,
    Year,
    Month,
    Day,
    Months,
    Unit,
    FromUnit,
    ToUnit,
    Hex,
    Rate,
    Periods,
    PresentValue,
    FutureValue,
    PaymentType,
    CashFlows,
    Dates,
    Guess,
    Connection,
    Member,
    Server,
    Topic,
    Item,
    Mode,
    SourceLanguage,
    TargetLanguage,
    Url,
    Xml,
    XPath,
    Base,
    Exponent,
    Multiple,
    TargetTime,
    Timeline,
    Seasonality,
    FilledGaps,
    Aggregation,
    ConfidenceLevel,
    StatisticType,
    XNumber,
    YNumber,
    Lowest,
    Highest,
    Whole,
    Payment,
    Period,
    PeriodsPerYear,
    Rates,
    ReinvestmentRate,
    Price,
    Fraction,
    Cost,
    Salvage,
    Life,
    FirstMonths,
    Factor,
    NoSwitch,
    Settlement,
    Maturity,
    Frequency,
    Basis,
    Yield,
    Redemption,
    Issue,
    DiscountRate,
    Par,
    PurchaseDate,
    FirstPeriodEnd,
    FirstInterest,
    LastInterest,
    SinceIssue,
    BesselOrder,
    Shift,
    RealPart,
    ImaginaryPart,
    ImaginaryUnit,
    ComplexNumber,
    LowerLimit,
    UpperLimit,
    Filler,
    ColumnDelimiter,
    RowDelimiter,
    IgnoreEmpty,
    TextCase,
    IgnoredValues,
    TrimmedRows,
    TrimmedColumns,
    Count,
    StartValue,
    RangeOrCalculation,
    Pattern,
    ReturnMode,
    Replacement,
    Occurrence,
    RowFields,
    ColumnFields,
    TableValues,
    FieldHeaders,
    TotalDepth,
    SortOrder,
    RowTotalDepth,
    RowSortOrder,
    ColumnTotalDepth,
    ColumnSortOrder,
    FilterArray,
    FieldRelationship,
    RelativeTo,
    Strict,
    Searched,
    NoSeparators,
    DecimalSeparator,
    GroupSeparator,
    Times,
    Delimiter,
    MatchEnd,
    European,
    Time,
    Holidays,
    Weekend,
    Hour,
    Minute,
    Second,
    Counting,
    Workdays,
    Anchoring,
    SheetName,
    Coefficients,
    KnownX,
    KnownY,
    Bins,
    Chances,
    Mean,
    Deviation,
    Chance,
    Cumulative,
    Freedom,
    Alpha,
    Beta,
    Successes,
    Failures,
    Trials,
    Tails,
    TestKind,
    NewX,
    Constant,
    Details,
    InfoType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParameterHint {
    pub function: String,
    pub bytes: Range<usize>,
    pub argument: usize,
    pub parameter: Option<Parameter>,
    pub optional: Option<bool>,
}

// Only separators owned by this call determine the final calculation or default argument.
fn argument_count(tokens: &[Token]) -> Option<usize> {
    let mut nesting = 0_usize;
    let mut count = 1;
    for token in tokens {
        match token.kind {
            Kind::Open | Kind::Array => nesting += 1,
            Kind::Close if nesting == 0 => return Some(count),
            Kind::EndArray | Kind::Close => nesting = nesting.checked_sub(1)?,
            Kind::Separator if nesting == 0 => count += 1,
            _ => (),
        }
    }
    None
}

fn parameter(
    name: &str,
    index: usize,
    source: &str,
    tokens: &[Token],
) -> Option<(Parameter, bool)> {
    use Parameter::*;
    if index >= super::MAX_ARGUMENTS {
        return None;
    }
    let base = crate::eval::function_name(name);
    let (list, required): (&[Parameter], usize) = match base.as_str() {
        "SUM" | "AVERAGE" | "MIN" | "MAX" | "PRODUCT" | "MEDIAN" | "STDEV" | "STDEV.S"
        | "SUMSQ" => return Some((Number, index > 0)),
        "COUNT" | "COUNTA" | "AND" | "OR" | "XOR" => return Some((Value, index > 0)),
        "SUMPRODUCT" => return Some((Range, index > 0)),
        "LOG10" => (&[Number], 1),
        "MOD" => (&[Number, Divisor], 2),
        "PERMUT" => (&[Number, Chosen], 2),
        "LARGE" => (&[Range, Rank], 2),
        "ROUND" => (&[Number, Digits], 2),
        "SUMIF" => (&[Range, Criteria, SumRange], 2),
        "AVERAGEIF" => (&[Range, Criteria, AverageRange], 2),
        "COUNTIF" => (&[Range, Criteria], 2),
        "SUMIFS" | "COUNTIFS" | "AVERAGEIFS" | "MAXIFS" | "MINIFS" => {
            if base == "COUNTIFS" && index >= 254 {
                return None;
            }
            let skip = usize::from(base != "COUNTIFS");
            let p = if index < skip {
                match base.as_str() {
                    "SUMIFS" => SumRange,
                    "MAXIFS" => MaxRange,
                    "MINIFS" => MinRange,
                    _ => AverageRange,
                }
            } else if (index - skip).is_multiple_of(2) {
                Range
            } else {
                Criteria
            };
            return Some((p, index >= skip + 2));
        }
        "SUBTOTAL" => {
            return Some((
                if index == 0 {
                    FunctionNumber
                } else {
                    Reference
                },
                index >= 2,
            ));
        }
        "AGGREGATE" => {
            let rank = match tokens {
                [
                    Token {
                        kind: Kind::Number,
                        bytes,
                    },
                    Token {
                        kind: Kind::Separator,
                        ..
                    },
                    ..,
                ] => {
                    match source[bytes.clone()]
                        .parse::<f64>()
                        .ok()
                        .filter(|n| n.fract() == 0.0)
                        .map(|n| n as u8)
                    {
                        Some(14 | 15) => Some(Rank),
                        Some(16 | 18) => Some(Percentile),
                        Some(17 | 19) => Some(Quartile),
                        _ => None,
                    }
                }
                _ => None,
            };
            return match (index, rank) {
                (0, _) => Some((FunctionNumber, false)),
                (1, _) => Some((Options, false)),
                (2, Some(_)) => Some((Range, false)),
                (3, Some(p)) => Some((p, false)),
                (_, Some(_)) => None,
                _ => Some((Reference, index >= 3)),
            };
        }
        "DSUM" | "DCOUNT" | "DCOUNTA" | "DAVERAGE" | "DMAX" | "DMIN" | "DPRODUCT" | "DGET"
        | "DSTDEV" | "DSTDEVP" | "DVAR" | "DVARP" => (&[Table, Field, Criteria], 3),
        "NOT" | "ISBLANK" | "ISREF" => (&[Value], 1),
        "IF" => (&[Test, IfTrue, IfFalse], 2),
        "IFERROR" | "IFNA" => (&[Value, IfError], 2),
        "IFS" => {
            return (index < 254).then_some((
                if index.is_multiple_of(2) {
                    Test
                } else {
                    IfTrue
                },
                index >= 2,
            ));
        }
        "CHOOSE" => return Some((if index == 0 { Index } else { Value }, index >= 2)),
        "SWITCH" => {
            let p = match index {
                0 => Value,
                254.. => return None,
                i if i.is_multiple_of(2) => CaseResult,
                253 => DefaultValue,
                i if i >= 3 && argument_count(tokens) == Some(i + 1) => DefaultValue,
                _ => CaseValue,
            };
            return Some((p, index >= 3));
        }
        "LET" => {
            return match index {
                0 => Some((Name, false)),
                252 => Some((Calculation, false)),
                253.. => None,
                i if !i.is_multiple_of(2) => Some((Value, i > 1)),
                i => Some(match argument_count(tokens) {
                    Some(count) if count == i + 1 => (Calculation, false),
                    Some(_) => (Name, true),
                    None => (NameOrCalculation, false),
                }),
            };
        }
        "LAMBDA" => {
            return match (index, argument_count(tokens)) {
                (254.., _) => None,
                (253, _) => Some((Calculation, false)),
                (i, Some(count)) if count == i + 1 => Some((Calculation, false)),
                (_, Some(_)) => Some((Name, true)),
                (_, None) => Some((NameOrCalculation, false)),
            };
        }
        "INDEX" => (&[Range, Row, Column, Area], 2),
        "MATCH" => (&[LookupValue, LookupRange, MatchType], 2),
        "VLOOKUP" => (&[LookupValue, Table, Column, MatchType], 3),
        "HLOOKUP" => (&[LookupValue, Table, Row, MatchType], 3),
        "XMATCH" => (&[LookupValue, LookupRange, MatchMode, SearchMode], 2),
        "XLOOKUP" => (
            &[
                LookupValue,
                LookupRange,
                ReturnRange,
                IfMissing,
                MatchMode,
                SearchMode,
            ],
            3,
        ),
        "OFFSET" => (&[Reference, Rows, Columns, Height, Width], 3),
        "INDIRECT" => (&[Reference, ReferenceStyle], 1),
        "ROW" | "COLUMN" => (&[Reference], 0),
        "ROWS" | "COLUMNS" | "TRANSPOSE" | "MDETERM" | "MINVERSE" => (&[Range], 1),
        "MMULT" => (&[Range, Range], 2),
        "MUNIT" => (&[Size], 1),
        "FILTER" => (&[Range, Include, IfEmpty], 2),
        "SEQUENCE" => (&[Rows, Columns, Start, Step], 1),
        "SORT" => (&[Range, Index, Order, ByColumn], 1),
        "SORTBY" => {
            let p = match index {
                0 => Range,
                i if i.is_multiple_of(2) => Order,
                _ => SortKey,
            };
            return Some((p, index >= 2));
        }
        "UNIQUE" => (&[Range, ByColumn, ExactlyOnce], 1),
        "TAKE" => (&[Range, Rows, Columns], 2),
        "CONCAT" => return (index < 254).then_some((Text, index > 0)),
        "LEN" => (&[Text], 1),
        "LEFT" => (&[Text, Length], 1),
        "TEXT" => (&[Value, FormatCode], 2),
        "HYPERLINK" => (&[Location, Label], 1),
        "DATE" => (&[Year, Month, Day], 3),
        "DATEDIF" => (&[Start, End, Unit], 3),
        "EDATE" => (&[Start, Months], 2),
        "DEC2HEX" => (&[Number, Digits], 1),
        "HEX2DEC" => (&[Hex], 1),
        "CONVERT" => (&[Number, FromUnit, ToUnit], 3),
        "DELTA" => (&[Number, Number], 1),
        "GESTEP" => (&[Number, Step], 1),
        "NPV" => return Some((if index == 0 { Rate } else { Value }, index >= 2)),
        "IRR" => (&[CashFlows, Guess], 1),
        "XIRR" => (&[CashFlows, Dates, Guess], 2),
        "XNPV" => (&[Rate, CashFlows, Dates], 3),
        "PMT" => (&[Rate, Periods, PresentValue, FutureValue, PaymentType], 3),
        "CUBEVALUE" => return Some((if index == 0 { Connection } else { Member }, index > 0)),
        "DDE" => (&[Server, Topic, Item, Mode], 3),
        "TRANSLATE" => (&[Text, SourceLanguage, TargetLanguage], 1),
        "WEBSERVICE" => (&[Url], 1),
        _ => return crate::eval::signature(&base)?.parameter(index),
    };
    list.get(index).map(|&value| (value, index >= required))
}

fn boundary(source: &str, bytes: Range<usize>) -> Result<()> {
    source
        .get(bytes.clone())
        .map(|_| ())
        .ok_or_else(|| error(ErrorKind::InvalidPosition, bytes))
}

fn target_matches(reference: &Reference, selection: &Range<usize>) -> bool {
    reference.bytes.start <= selection.start && selection.end <= reference.bytes.end
}

fn picked(range: CellRange, mode: AddressMode) -> Option<String> {
    let bottom = range
        .first_row
        .checked_add(range.row_count.checked_sub(1)?)?;
    let right = range
        .first_column
        .checked_add(range.column_count.checked_sub(1)?)?;
    if bottom >= ROWS || right >= COLUMNS {
        return None;
    }
    let whole_columns = range.row_count == ROWS;
    let whole_rows = !whole_columns && range.column_count == COLUMNS;
    let endpoint = |row, column| {
        let mut point = Endpoint {
            row: (!whole_columns).then_some(row),
            column: (!whole_rows).then_some(column),
            absolute_column: false,
            absolute_row: false,
        };
        mode.apply(&mut point);
        point
    };
    let mut out = String::new();
    endpoint(range.first_row, range.first_column).write(&mut out);
    if range.row_count > 1 || range.column_count > 1 {
        out.push(':');
        endpoint(bottom, right).write(&mut out);
    }
    Some(out)
}

/// A draft never mutates the workbook. The owner commits the validated formula in its transaction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FormulaBar {
    original: String,
    source: String,
    selection: Range<usize>,
    notation: Notation,
}

impl FormulaBar {
    pub fn new(source: &str) -> Result<Self> {
        limit(source)?;
        Ok(Self {
            original: source.to_owned(),
            source: source.to_owned(),
            selection: source.len()..source.len(),
            notation: Notation::INVARIANT,
        })
    }

    /// A draft of a stored formula as Excel shows it, typed with the separators of a region.
    pub fn with_notation(source: &str, notation: Notation) -> Result<Self> {
        Ok(Self {
            notation,
            ..Self::new(&notation.show(&from_excel_formula(source)?)?)?
        })
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn selection(&self) -> Range<usize> {
        self.selection.clone()
    }

    pub fn select(&mut self, bytes: Range<usize>) -> Result<()> {
        boundary(&self.source, bytes.clone())?;
        self.selection = bytes;
        Ok(())
    }

    pub fn replace(&mut self, bytes: Range<usize>, value: &str) -> Result<()> {
        boundary(&self.source, bytes.clone())?;
        if value.len() > MAX_UNITS * 3 {
            return Err(error(ErrorKind::TooLong, bytes));
        }
        let mut source = self.source.clone();
        source.replace_range(bytes.clone(), value);
        limit(&source)?;
        let end = bytes.start + value.len();
        self.source = source;
        self.selection = end..end;
        Ok(())
    }

    pub fn insert(&mut self, value: &str) -> Result<()> {
        self.replace(self.selection(), value)
    }

    pub fn cancel(&mut self) {
        self.source.clone_from(&self.original);
        self.selection = self.source.len()..self.source.len();
    }

    pub fn commit(&self) -> Result<Formula> {
        if !self.source.starts_with('=') && !self.source.starts_with("{=") {
            return Err(error(ErrorKind::MissingPrefix, 0..0));
        }
        parse(&self.notation.read(&self.source)?)
    }

    fn scan(&self) -> Scan {
        let (source, stop) = self.notation.prefix(&self.source);
        // All mutations enforce the same input bound before publishing the draft.
        let mut scan = scan(&source, Syntax::A1).unwrap();
        scan.error = scan.error.or(stop);
        scan
    }

    pub fn highlights(&self) -> Vec<Highlight> {
        let mut colors = BTreeMap::new();
        let mut output = Vec::new();
        for reference in self.scan().references {
            let mut target = reference.target.clone();
            match &mut target {
                Target::Cells { first, last } => {
                    AddressMode::Relative.apply(first);
                    if let Some(last) = last {
                        AddressMode::Relative.apply(last);
                    }
                }
                Target::Name(name) => *name = name.to_lowercase(),
                Target::Structured(data) => {
                    for s in [
                        &mut data.table,
                        &mut data.first_column,
                        &mut data.last_column,
                    ]
                    .into_iter()
                    .flatten()
                    {
                        *s = s.to_lowercase();
                    }
                }
            }
            let key = (
                reference.workbook.clone(),
                reference.sheet.as_deref().map(str::to_lowercase),
                reference.end_sheet.as_deref().map(str::to_lowercase),
                target,
            );
            let next = colors.len();
            let color = *colors.entry(key).or_insert(next);
            output.push(Highlight { reference, color });
        }
        output
    }

    pub fn reference_at(&self, byte: usize) -> Result<Reference> {
        boundary(&self.source, byte..byte)?;
        self.scan()
            .references
            .into_iter()
            .find(|r| target_matches(r, &(byte..byte)))
            .ok_or_else(|| error(ErrorKind::InvalidReference, byte..byte))
    }

    pub fn jump(&self, current: ObjectId, sheets: &[(ObjectId, &str)]) -> Result<Vec<CellRange>> {
        self.reference_at(self.selection.start)?
            .jump(current, sheets)
    }

    /// Selection is left on the inserted area so a second drag can replace the first.
    pub fn pick(
        &mut self,
        current: ObjectId,
        sheets: &[(ObjectId, &str)],
        range: CellRange,
        mode: AddressMode,
    ) -> Result<()> {
        let invalid = || error(ErrorKind::InvalidSheet, self.selection());
        if !sheets.iter().any(|&(id, _)| id == current) {
            return Err(invalid());
        }
        let sheet = sheets
            .iter()
            .find(|&&(id, _)| id == range.table)
            .ok_or_else(invalid)?
            .1;
        if !valid_sheet_name(sheet) {
            return Err(invalid());
        }
        let mut value = String::new();
        if self.source.is_empty() {
            value.push('=');
        }
        let begin = self.selection.start + value.len();
        if range.table != current {
            value.push_str(&quote_sheet(sheet));
            value.push('!');
        }
        let address = picked(range, mode)
            .ok_or_else(|| error(ErrorKind::InvalidReference, self.selection()))?;
        value.push_str(&address);
        let mut draft = self.clone();
        draft.insert(&value)?;
        draft.selection.start = begin;
        let reference = draft.reference_at(begin)?;
        if reference.bytes != draft.selection || reference.jump(current, sheets)? != [range] {
            return Err(error(ErrorKind::InvalidReference, self.selection()));
        }
        *self = draft;
        Ok(())
    }

    pub fn toggle_absolute(&mut self) -> Result<()> {
        let selection = self.selection();
        let reference = self.reference_at(selection.start)?;
        let Target::Cells {
            mut first,
            mut last,
        } = reference.target
        else {
            return Err(error(ErrorKind::InvalidReference, selection));
        };
        if !target_matches(&reference, &selection) {
            return Err(error(ErrorKind::InvalidReference, selection));
        }
        let area = reference.target_bytes();
        let colon = self.source[area.clone()]
            .find(':')
            .map(|at| area.start + at);
        if colon.is_none_or(|split| selection.start <= split) {
            AddressMode::cycle(&mut first);
        }
        if let Some(point) = &mut last
            && colon.is_some_and(|split| selection.end > split)
        {
            AddressMode::cycle(point);
        }
        let mut value = String::new();
        first.write(&mut value);
        let first_end = area.start + value.len();
        if let Some(point) = last {
            value.push(':');
            point.write(&mut value);
        }
        self.replace(area, &value)?;
        if colon.is_some_and(|split| selection.end <= split) {
            self.selection = first_end..first_end;
        } else if !selection.is_empty() && colon.is_none_or(|split| selection.start <= split) {
            self.selection.start = reference.bytes.start;
        }
        Ok(())
    }

    pub fn parameter_hint(&self) -> Option<ParameterHint> {
        let mut stack = Vec::new();
        let mut function = None;
        let scan = self.scan();
        for (i, token) in scan.tokens.iter().enumerate() {
            if token.bytes.end > self.selection.start {
                break;
            }
            match token.kind {
                Kind::Function => function = Some(token.bytes.clone()),
                Kind::Open => stack.push(function.take().map(|bytes| (bytes, 0, i + 1))),
                Kind::Array => stack.push(None),
                Kind::Close | Kind::EndArray => {
                    stack.pop()?;
                }
                Kind::Separator => {
                    if let Some(Some((_, index, _))) = stack.last_mut() {
                        *index += 1;
                    }
                }
                _ => (),
            }
        }
        let (bytes, argument, start) = stack.into_iter().rev().flatten().next()?;
        let function = self.source[bytes.clone()].to_owned();
        let (source, _) = self.notation.prefix(&self.source);
        let hint = parameter(&function, argument, &source, &scan.tokens[start..]);
        Some(ParameterHint {
            function,
            bytes,
            argument,
            parameter: hint.map(|(p, _)| p),
            optional: hint.map(|(_, optional)| optional),
        })
    }

    fn prefix(&self) -> Option<Range<usize>> {
        if !self.selection.is_empty() {
            return None;
        }
        let end = self.selection.start;
        let head = &self.source[..end];
        let start = head.trim_end_matches(name_char).len();
        if !head[start..].starts_with(name_start) || self.source[end..].starts_with(name_char) {
            return None;
        }
        let scan = self.scan();
        let token = scan.tokens.iter().find(|t| t.bytes == (start..end))?;
        match token.kind {
            Kind::Reference(id) if matches!(scan.references[id].target, Target::Name(_)) => {
                Some(start..end)
            }
            Kind::Function => Some(start..end),
            _ => None,
        }
    }

    pub fn suggestions<'a>(&self, functions: &[&'a str]) -> Vec<&'a str> {
        let Some(prefix) = self.prefix() else {
            return Vec::new();
        };
        let text = &self.source[prefix];
        functions
            .iter()
            .copied()
            .filter(|name| {
                name.get(..text.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(text))
                    && name.chars().all(name_char)
                    && name.encode_utf16().count() <= 255
            })
            .collect()
    }

    pub fn complete(&mut self, name: &str, functions: &[&str]) -> Result<()> {
        let invalid = || error(ErrorKind::InvalidCompletion, self.selection());
        let prefix = self.prefix().ok_or_else(invalid)?;
        if !self.suggestions(functions).contains(&name) {
            return Err(invalid());
        }
        let caret = prefix.start + name.len() + 1;
        if self.source[prefix.end..].starts_with('(') {
            self.replace(prefix, name)?;
        } else {
            self.replace(prefix, &format!("{name}()"))?;
        }
        self.selection = caret..caret;
        Ok(())
    }
}
