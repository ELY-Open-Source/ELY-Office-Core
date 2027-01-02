//! Text functions. Positions count characters or UTF-16 units, as the compatibility version of the workbook says.
use super::signature::Signature;
use super::{Engine, EvalError, Operand, Result, Shape, Value, pages, scalar, start};
use crate::format::{CodePage, Culture, Locale, display, general, round_number};
use crate::formula::Parameter;
use crate::formula::Parameter::{
    DecimalSeparator, Delimiter, Digits, GroupSeparator, IfMissing, IgnoreEmpty, Length, MatchEnd,
    MatchMode, NoSeparators, Number, Occurrence, Range, Replacement, Searched, Start, Strict, Text,
    Times,
};
use eoc_model::halves;
use scalar::{Scalar, error, number};

mod baht;
mod split;

pub(super) const SIGNATURES: &[Signature] = &[
    Signature::new("ARRAYTOTEXT", &[Range, Strict], 1).lifting(0b10),
    Signature::new("ASC", &[Text], 1),
    Signature::new("BAHTTEXT", &[Number], 1),
    Signature::new("CHAR", &[Number], 1),
    Signature::new("CLEAN", &[Text], 1),
    Signature::new("CODE", &[Text], 1),
    Signature::new("CONCATENATE", &[Text], 1).repeating(1, 255),
    Signature::new("DBCS", &[Text], 1),
    Signature::new("DOLLAR", &[Number, Digits], 1),
    Signature::new("EXACT", &[Text, Text], 2),
    Signature::new("FIND", &[Searched, Text, Start], 2),
    Signature::new("FINDB", &[Searched, Text, Start], 2),
    Signature::new("FIXED", &[Number, Digits, NoSeparators], 1),
    Signature::new("LEFTB", &[Text, Length], 1),
    Signature::new("LENB", &[Text], 1),
    Signature::new("LOWER", &[Text], 1),
    Signature::new("MID", &[Text, Start, Length], 3),
    Signature::new("MIDB", &[Text, Start, Length], 3),
    Signature::new("NUMBERVALUE", &[Text, DecimalSeparator, GroupSeparator], 1),
    Signature::new("PROPER", &[Text], 1),
    Signature::new("REPLACE", &[Text, Start, Length, Replacement], 4),
    Signature::new("REPLACEB", &[Text, Start, Length, Replacement], 4),
    Signature::new("REPT", &[Text, Times], 2),
    Signature::new("RIGHT", &[Text, Length], 1),
    Signature::new("RIGHTB", &[Text, Length], 1),
    Signature::new("SEARCH", &[Searched, Text, Start], 2),
    Signature::new("SEARCHB", &[Searched, Text, Start], 2),
    Signature::new("SUBSTITUTE", &[Text, Searched, Replacement, Occurrence], 3),
    Signature::new("T", &[Parameter::Value], 1),
    Signature::new(
        "TEXTAFTER",
        &[Text, Delimiter, Occurrence, MatchMode, MatchEnd, IfMissing],
        2,
    ),
    Signature::new(
        "TEXTBEFORE",
        &[Text, Delimiter, Occurrence, MatchMode, MatchEnd, IfMissing],
        2,
    ),
    Signature::new("TEXTJOIN", &[Delimiter, IgnoreEmpty, Text], 3)
        .repeating(1, 255)
        .lifting(0b10),
    Signature::new("TRIM", &[Text], 1),
    Signature::new("UNICHAR", &[Number], 1),
    Signature::new("UNICODE", &[Text], 1),
    Signature::new("UPPER", &[Text], 1),
    Signature::new("VALUE", &[Text], 1),
    Signature::new("VALUETOTEXT", &[Parameter::Value, Strict], 1),
];

pub(super) fn evaluate(
    engine: &mut Engine<'_>,
    name: &str,
    args: Vec<Operand>,
    _: u64,
) -> Result<Operand> {
    engine.text_function(name, args)
}

/// The most UTF-16 units that a cell holds.
const LONGEST: usize = 32_767;
const PLACES: f64 = 127.0;
/// The longest text that FIXED and DOLLAR write.
const AMOUNT: usize = 255;
/// The functions that cut a text take no larger position or count.
const REACH: f64 = i32::MAX as f64;

fn invalid() -> Value {
    error("#VALUE!")
}

fn fitting(text: String) -> Scalar<Value> {
    if halves::count(&text, false) > LONGEST {
        return Err(invalid());
    }
    Ok(Value::Text(halves::join(text)))
}

/// Letters that change into several ones, such as "ß", stay as they are.
fn simple(c: char, mut changed: impl Iterator<Item = char>) -> char {
    match (changed.next(), changed.next()) {
        (Some(one), None) => one,
        _ => c,
    }
}

fn upper(c: char) -> char {
    simple(c, c.to_uppercase())
}

fn lower(c: char) -> char {
    match c {
        'İ' => 'i',
        c => simple(c, c.to_lowercase()),
    }
}

/// The columns of a letter in the functions whose names end in B.
fn width(letter: u32, culture: Culture) -> usize {
    let double = culture.page.is_double_byte();
    let single = matches!(letter, 0..=0x7f | 0xff61..=0xff9f);
    (1 + usize::from(letter > 0xffff)) * (1 + usize::from(double && !single))
}

struct Inputs<'a> {
    values: &'a [Value],
    culture: Culture,
}

impl Inputs<'_> {
    fn text(&self, index: usize) -> Scalar<String> {
        scalar::text(&self.values[index], self.culture)
    }

    /// What positions count: characters, or UTF-16 units in the workbooks of older versions.
    fn letters(&self, index: usize, fold: bool) -> Scalar<Vec<u32>> {
        let mut text = self.text(index)?;
        if fold {
            text = text.chars().map(upper).collect();
        }
        Ok(halves::letters(&text, self.culture.characters))
    }

    fn number(&self, index: usize, default: f64) -> Scalar<f64> {
        match self.values.get(index) {
            Some(value) => scalar::numeric(value, self.culture),
            None => Ok(default),
        }
    }

    /// A count that may be zero but not negative.
    fn count(&self, index: usize, default: f64) -> Scalar<usize> {
        let n = self.number(index, default)?;
        if n < 0.0 {
            return Err(invalid());
        }
        Ok(n as usize)
    }

    /// What cannot be read as a number comes before what is out of range.
    fn numbers(&self, places: std::ops::Range<usize>) -> Scalar<()> {
        for index in places {
            self.number(index, 0.0)?;
        }
        Ok(())
    }

    /// A count for the functions that refuse one beyond the longest text by far.
    fn limited(&self, index: usize) -> Scalar<usize> {
        if self.number(index, 0.0)? > REACH {
            return Err(invalid());
        }
        self.count(index, 0.0)
    }

    /// A position that starts from one.
    fn position(&self, index: usize, default: f64) -> Scalar<usize> {
        self.count(index, default)?
            .checked_sub(1)
            .ok_or_else(invalid)
    }

    fn logical(&self, index: usize) -> Scalar<bool> {
        self.values.get(index).map_or(Ok(false), scalar::logical)
    }
}

/// The byte where the first characters that fit the count end.
/// Where the letters end that fit into a size.
fn prefix(text: &[u32], count: usize, size: impl Fn(u32) -> usize) -> usize {
    let mut used = 0;
    let fits = text.iter().position(|&letter| {
        used += size(letter);
        used > count
    });
    fits.unwrap_or(text.len())
}

fn middle(
    text: &[u32],
    first: usize,
    count: usize,
    size: impl Fn(u32) -> usize,
) -> std::ops::Range<usize> {
    let from = prefix(text, first, &size);
    from..from + prefix(&text[from..], count, size)
}

fn right(text: &[u32], count: usize, size: impl Fn(u32) -> usize) -> &[u32] {
    let mut used = 0;
    let last = text.iter().rposition(|&letter| {
        used += size(letter);
        used > count
    });
    &text[last.map_or(0, |at| at + 1)..]
}

fn proper(text: &str) -> String {
    let mut inside = false;
    text.chars()
        .map(|c| {
            let changed = if inside { lower(c) } else { upper(lower(c)) };
            inside = c.is_alphabetic();
            changed
        })
        .collect()
}

fn trimmed(text: &str) -> String {
    let words: Vec<_> = text.split(' ').filter(|word| !word.is_empty()).collect();
    words.join(" ")
}

/// None stands for any one letter.
type Mask = Vec<Option<u32>>;

/// The parts of a search text between its asterisks.
fn masks(pattern: &[u32]) -> Vec<Mask> {
    const ANY: u32 = '*' as u32;
    const ONE: u32 = '?' as u32;
    const PLAIN: u32 = '~' as u32;
    let mut parts = vec![Mask::new()];
    let mut letters = pattern.iter().copied().peekable();
    while let Some(letter) = letters.next() {
        let item = match letter {
            ANY => {
                parts.push(Mask::new());
                continue;
            }
            ONE => None,
            PLAIN if letters.peek().is_none() => continue,
            PLAIN => Some(
                letters
                    .next_if(|letter| matches!(*letter, ANY | ONE | PLAIN))
                    .unwrap_or(letter),
            ),
            other => Some(other),
        };
        if let Some(part) = parts.last_mut() {
            part.push(item);
        }
    }
    parts
}

fn locate(part: &[Option<u32>], text: &[u32], from: usize) -> Option<usize> {
    let last = text.len().checked_sub(part.len())?;
    (from..=last).find(|&at| {
        part.iter()
            .zip(&text[at..])
            .all(|(mask, letter)| mask.is_none_or(|mask| mask == *letter))
    })
}

fn search(pattern: &[u32], text: &[u32], from: usize) -> Option<usize> {
    let parts = masks(pattern);
    let (first, rest) = parts.split_first()?;
    let found = locate(first, text, from)?;
    // Parts that are not found after the first place are not found after a later one either.
    let mut at = found + first.len();
    for part in rest {
        at = locate(part, text, at)? + part.len();
    }
    Some(found)
}

/// FIND compares exactly, SEARCH ignores case and knows wildcards.
fn find(inputs: &Inputs<'_>, exact: bool, bytes: bool) -> Scalar<Value> {
    let size = |letter| {
        if bytes {
            width(letter, inputs.culture)
        } else {
            1
        }
    };
    let needle = inputs.letters(0, !exact)?;
    let text = inputs.letters(1, !exact)?;
    let from = inputs.position(2, 1.0)?;
    let mut passed = 0;
    let mut first = 0;
    while passed < from {
        passed += size(*text.get(first).ok_or_else(invalid)?);
        first += 1;
    }
    let from = first;
    if !exact && from >= text.len() {
        return Err(invalid());
    }
    let found = if exact {
        let needle: Mask = needle.into_iter().map(Some).collect();
        locate(&needle, &text, from)
    } else {
        search(&needle, &text, from)
    };
    found
        .map(|at| number(text[..at].iter().map(|&c| size(c)).sum::<usize>() as f64 + 1.0))
        .ok_or_else(invalid)
}

/// Every place of `old`, or only one of them, with `new` instead.
fn exchanged(text: &[u32], old: &[u32], new: &[u32], which: Option<usize>) -> Vec<u32> {
    let mut result = Vec::with_capacity(text.len());
    let (mut at, mut passed) = (0, 0);
    while at < text.len() {
        if text[at..].starts_with(old) {
            let chosen = which.is_none_or(|which| which == passed);
            result.extend_from_slice(if chosen { new } else { old });
            passed += 1;
            at += old.len();
        } else {
            result.push(text[at]);
            at += 1;
        }
    }
    result
}

fn substitute(inputs: &Inputs<'_>) -> Scalar<Value> {
    let text = inputs.text(0)?;
    let old = inputs.text(1)?;
    let new = inputs.text(2)?;
    let which = match inputs.values.get(3) {
        Some(Value::Boolean(_)) => return Err(invalid()),
        Some(_) => Some(inputs.position(3, 1.0)?),
        None => None,
    };
    if old.is_empty() {
        return Ok(Value::Text(text));
    }
    // Half a character is found inside whole ones too.
    if halves::has_halves(&old) {
        let text = inputs.letters(0, false)?;
        return fitting(halves::from_letters(&exchanged(
            &text,
            &inputs.letters(1, false)?,
            &inputs.letters(2, false)?,
            which,
        )));
    }
    let Some(which) = which else {
        let count = text.matches(&old).count();
        let size = text.len() + count * new.len();
        // Four bytes hold at most one unit more than the limit counts.
        if size > 4 * LONGEST + count * old.len() {
            return Err(invalid());
        }
        return fitting(text.replace(&old, &new));
    };
    match text.match_indices(&old).nth(which) {
        Some((at, _)) => fitting(format!("{}{new}{}", &text[..at], &text[at + old.len()..])),
        None => Ok(Value::Text(text)),
    }
}

fn replace(inputs: &Inputs<'_>, bytes: bool) -> Scalar<Value> {
    let text = inputs.letters(0, false)?;
    inputs.numbers(1..3)?;
    let new = inputs.text(3)?;
    let first = inputs.limited(1)?.checked_sub(1).ok_or_else(invalid)?;
    let count = inputs.limited(2)?;
    let size = |letter| {
        if bytes {
            width(letter, inputs.culture)
        } else {
            1
        }
    };
    let cut = middle(&text, first, count, size);
    let [before, after] = [&text[..cut.start], &text[cut.end..]].map(halves::from_letters);
    fitting(format!("{before}{new}{after}"))
}

/// FIXED and DOLLAR: the format code that shows the rounded number.
fn rounded(inputs: &Inputs<'_>, money: bool) -> Scalar<Value> {
    let value = inputs.number(0, 0.0)?;
    let places = inputs.number(1, 2.0)?.trunc();
    let plain = !money && inputs.logical(2)?;
    if places > PLACES {
        return Err(invalid());
    }
    let places = places.max(-400.0) as i32;
    let negative = value < 0.0;
    let value = round_number(value, places).map_err(|_| error("#NUM!"))?;
    // Dollars show the brackets of a negative amount even if no digit is left of it.
    let brackets =
        money && inputs.culture.locale == Locale::EnUs && negative && (places >= 0 || value != 0.0);
    let value = if brackets { value.abs() } else { value };
    let mut digits = String::from(if plain { "0" } else { "#,##0" });
    if places > 0 {
        digits.push('.');
        digits.push_str(&"0".repeat(places as usize));
    }
    let locale = inputs.culture.locale;
    let code = if money {
        locale
            .currency_format()
            .replace("#,##0.00", "#,##0")
            .replace("#,##0", &digits)
    } else {
        digits
    };
    let shown = display(&Value::Number(value), &code, locale, inputs.culture.system)
        .map_err(|_| invalid())?;
    if shown.len() > AMOUNT {
        return Err(invalid());
    }
    Ok(Value::Text(if brackets {
        format!("({shown})")
    } else {
        shown
    }))
}

fn separator(inputs: &Inputs<'_>, index: usize, default: char) -> Scalar<char> {
    match inputs.values.get(index) {
        None => Ok(default),
        Some(_) => inputs.text(index)?.chars().next().ok_or_else(invalid),
    }
}

/// NUMBERVALUE reads a number with the separators it is given.
fn number_value(inputs: &Inputs<'_>) -> Scalar<Value> {
    let text = inputs.text(0)?;
    let locale = inputs.culture.locale;
    for index in 1..inputs.values.len() {
        inputs.text(index)?;
    }
    let decimal = separator(inputs, 1, locale.decimal())?;
    let mut group = separator(inputs, 2, locale.group())?;
    if decimal == group && inputs.values.len() < 3 {
        group = if decimal == ',' { '.' } else { ',' };
    }
    if decimal == group {
        return Err(invalid());
    }
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let digits = text.trim_end_matches('%');
    let percents = text.len() - digits.len();
    if digits.is_empty() && percents == 0 {
        return Ok(Value::Number(0.0));
    }
    let (whole, rest) = digits.split_once(decimal).unwrap_or((digits, ""));
    if rest.contains([decimal, group]) {
        return Err(invalid());
    }
    let mut source: String = whole.chars().filter(|&c| c != group).collect();
    if digits.contains(decimal) {
        source.push('.');
        source.push_str(rest);
    }
    // What is left reads like an amount that is typed into a formula.
    let value = match source.as_str() {
        "" => 0.0,
        "." => return Err(invalid()),
        source if source.contains(['/', ':']) => return Err(invalid()),
        source => scalar::parse_in(source, Culture::default())?,
    };
    Ok(number(value / 100f64.powi(percents as i32)))
}

fn character(code: f64, page: CodePage) -> Scalar<Value> {
    let code = code.trunc();
    if !(1.0..=f64::from(u16::MAX)).contains(&code) {
        return Err(invalid());
    }
    pages::character(page, code as u16)
        .map(|c| Value::Text(c.to_string()))
        .ok_or_else(invalid)
}

fn unicode_character(code: f64) -> Scalar<Value> {
    let code = code.trunc();
    if !(1.0..=f64::from(u32::from(char::MAX))).contains(&code) {
        return Err(invalid());
    }
    // Surrogates and the code points that are no characters.
    char::from_u32(code as u32)
        .filter(|&c| u32::from(c) & 0xfffe != 0xfffe && !matches!(c, '\u{fdd0}'..='\u{fdef}'))
        .map(|c| Value::Text(c.to_string()))
        .ok_or_else(|| error("#N/A"))
}

/// VALUETOTEXT and ARRAYTOTEXT. The strict form can be typed into a formula again.
fn shown(value: &Value, strict: bool, culture: Culture) -> Scalar<String> {
    Ok(match value {
        Value::Error(code) => code.clone(),
        Value::Text(text) if strict => format!("\"{}\"", text.replace('"', "\"\"")),
        Value::Number(n) if strict => scalar::text(value, Culture::default())
            .or_else(|_| general(*n, Locale::EnUs).map_err(|_| error("#NUM!")))?,
        _ => scalar::text(value, culture)?,
    })
}

fn strictness(inputs: &Inputs<'_>) -> Scalar<bool> {
    match inputs.number(1, 0.0)?.trunc() {
        0.0 => Ok(false),
        1.0 => Ok(true),
        _ => Err(invalid()),
    }
}

fn apply(name: &str, inputs: &Inputs<'_>) -> Scalar<Value> {
    let plain = |_: u32| 1;
    let bytes = |letter| width(letter, inputs.culture);
    match name {
        "MID" | "MIDB" => {
            let text = inputs.letters(0, false)?;
            inputs.numbers(1..3)?;
            let first = inputs.limited(1)?.checked_sub(1).ok_or_else(invalid)?;
            let count = inputs.limited(2)?;
            let part = if name == "MID" {
                middle(&text, first, count, plain)
            } else {
                middle(&text, first, count, bytes)
            };
            Ok(Value::Text(halves::from_letters(&text[part])))
        }
        "RIGHT" | "RIGHTB" | "LEFTB" => {
            // These count whole characters in every workbook.
            let text = halves::letters(&inputs.text(0)?, true);
            let count = inputs.count(1, 1.0)?;
            Ok(Value::Text(halves::from_letters(match name {
                "RIGHT" => right(&text, count, plain),
                "RIGHTB" => right(&text, count, bytes),
                _ => {
                    let size = |letter| bytes(letter) / (1 + usize::from(letter > 0xffff));
                    &text[..prefix(&text, count, size)]
                }
            })))
        }
        "LENB" => {
            let text = inputs.letters(0, false)?;
            let count: usize = text.into_iter().map(bytes).sum();
            Ok(number(count as f64))
        }
        // Only a page with double-width letters converts them.
        "ASC" | "DBCS" if !inputs.culture.page.is_double_byte() => Ok(Value::Text(inputs.text(0)?)),
        "ASC" => fitting(pages::narrow(&inputs.text(0)?)),
        "DBCS" => Ok(Value::Text(pages::wide(&inputs.text(0)?))),
        "UPPER" => Ok(Value::Text(inputs.text(0)?.chars().map(upper).collect())),
        "LOWER" => Ok(Value::Text(inputs.text(0)?.chars().map(lower).collect())),
        "PROPER" => Ok(Value::Text(proper(&inputs.text(0)?))),
        "TRIM" => Ok(Value::Text(trimmed(&inputs.text(0)?))),
        // Excel keeps the delete character.
        "CLEAN" => Ok(Value::Text(
            inputs
                .text(0)?
                .chars()
                .filter(|&c| !c.is_control() || c == '\u{7f}')
                .collect(),
        )),
        "EXACT" => Ok(Value::Boolean(inputs.text(0)? == inputs.text(1)?)),
        "FIND" | "FINDB" => find(inputs, true, name == "FINDB"),
        "SEARCH" | "SEARCHB" => find(inputs, false, name == "SEARCHB"),
        "SUBSTITUTE" => substitute(inputs),
        "REPLACE" => replace(inputs, false),
        "REPLACEB" => replace(inputs, true),
        "REPT" => {
            let text = inputs.text(0)?;
            let count = inputs.count(1, 0.0)?;
            if halves::count(&text, false)
                .checked_mul(count)
                .is_none_or(|size| size > LONGEST)
            {
                return Err(invalid());
            }
            Ok(Value::Text(if text.is_empty() {
                text
            } else {
                halves::join(text.repeat(count))
            }))
        }
        "CHAR" => character(inputs.number(0, 0.0)?, inputs.culture.page),
        "CODE" => inputs
            .text(0)?
            .chars()
            .next()
            .map(|c| number(f64::from(pages::code(inputs.culture.page, c))))
            .ok_or_else(invalid),
        "UNICHAR" => unicode_character(inputs.number(0, 0.0)?),
        "UNICODE" => {
            let text = halves::letters(&inputs.text(0)?, true);
            let first = text
                .first()
                .filter(|first| !matches!(first, 0xd800..0xdc00));
            first
                .map(|&first| number(f64::from(first)))
                .ok_or_else(invalid)
        }
        "VALUE" => match &inputs.values[0] {
            Value::Boolean(_) => Err(invalid()),
            value => scalar::numeric(value, inputs.culture).map(number),
        },
        "NUMBERVALUE" => number_value(inputs),
        "FIXED" => rounded(inputs, false),
        "DOLLAR" => rounded(inputs, true),
        "BAHTTEXT" => baht::spelled(inputs.number(0, 0.0)?).map(Value::Text),
        "VALUETOTEXT" => {
            let strict = strictness(inputs)?;
            shown(&inputs.values[0], strict, inputs.culture).map(Value::Text)
        }
        _ => Err(invalid()),
    }
}

impl Engine<'_> {
    fn text_function(&mut self, name: &str, mut args: Vec<Operand>) -> Result<Operand> {
        let culture = self.culture;
        match name {
            "CONCATENATE" => self.concatenate(args),
            "TEXTJOIN" => self.text_join(args),
            "TEXTBEFORE" | "TEXTAFTER" => self.text_beside(name == "TEXTBEFORE", args),
            "ARRAYTOTEXT" => self.array_to_text(args),
            // T looks at the first cell only of a range.
            "T" => {
                let mut arg = args.remove(0);
                if let Operand::Areas(areas) = &arg {
                    let first = Operand::area(*areas.first().ok_or(EvalError::Limit)?);
                    arg = Operand::Scalar(self.selected(&first, 0, 0)?);
                }
                self.map_scalars(vec![arg], |values| match &values[0] {
                    value @ (Value::Text(_) | Value::Error(_)) => value.clone(),
                    _ => Value::Text(String::new()),
                })
            }
            _ => {
                if name == "FIXED" && matches!(args.get(1), Some(Operand::Missing)) {
                    args[1] = Operand::Scalar(Value::Number(2.0));
                }
                self.map_scalars(args, |values| {
                    apply(name, &Inputs { values, culture }).unwrap_or_else(|e| e)
                })
            }
        }
    }

    fn concatenate(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let culture = self.culture;
        self.map_scalars(args, |values| {
            let mut joined = String::new();
            for value in values {
                match scalar::text(value, culture) {
                    Ok(part) => joined.push_str(&part),
                    Err(error) => return error,
                }
            }
            fitting(joined).unwrap_or_else(|e| e)
        })
    }

    /// Every value of an argument in the order of its rows.
    pub(super) fn every_value(&mut self, arg: Operand, blanks: bool) -> Result<Vec<Value>> {
        let Operand::Areas(areas) = arg else {
            return Ok(match arg {
                Operand::Missing => vec![Value::Blank],
                other => self.materialize(other)?.values,
            });
        };
        let mut values = Vec::new();
        for area in areas {
            if blanks {
                values.extend(self.materialize(Operand::area(area))?.values);
                continue;
            }
            let cells = if Shape::of(area).single() {
                self.dependency(area)?;
                vec![start(area)]
            } else {
                self.populated(area)?
            };
            for cell in cells {
                values.push(self.value(cell)?);
            }
        }
        Ok(values)
    }

    fn text_join(&mut self, args: Vec<Operand>) -> Result<Operand> {
        if let Some(error) = args
            .iter()
            .find(|arg| matches!(arg, Operand::Scalar(Value::Error(_))))
        {
            return Ok(error.clone());
        }
        let culture = self.culture;
        let mut args = args.into_iter();
        let mut delimiters = Vec::new();
        for value in self.every_value(args.next().ok_or(EvalError::Limit)?, true)? {
            match scalar::text(&value, culture) {
                Ok(text) => delimiters.push(text),
                Err(error) => return Ok(Operand::Scalar(error)),
            }
        }
        let skip = match args.next().ok_or(EvalError::Limit)? {
            Operand::Missing => true,
            other => match scalar::logical(&self.scalar(other)?) {
                Ok(skip) => skip,
                Err(error) => return Ok(Operand::Scalar(error)),
            },
        };
        let mut joined = String::new();
        let mut count = 0;
        for arg in args {
            for value in self.every_value(arg, !skip)? {
                self.batch(count)?;
                let text = match scalar::text(&value, culture) {
                    Ok(text) => text,
                    Err(error) => return Ok(Operand::Scalar(error)),
                };
                if skip && text.is_empty() {
                    continue;
                }
                if count > 0 {
                    joined.push_str(&delimiters[(count - 1) % delimiters.len()]);
                }
                joined.push_str(&text);
                count += 1;
                if joined.len() > 4 * LONGEST {
                    return Ok(Operand::Scalar(invalid()));
                }
            }
        }
        self.charge(joined.len())?;
        Ok(Operand::Scalar(fitting(joined).unwrap_or_else(|e| e)))
    }

    fn array_to_text(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let culture = self.culture;
        let mut args = args.into_iter();
        let source = match args.next().ok_or(EvalError::Limit)? {
            error @ Operand::Scalar(Value::Error(_)) => return Ok(error),
            Operand::Missing => return Ok(Operand::Scalar(invalid())),
            Operand::Areas(areas) if areas.len() != 1 => return Ok(Operand::Scalar(invalid())),
            other => self.materialize(other)?,
        };
        let format = match args.next() {
            None | Some(Operand::Missing) => Value::Blank,
            Some(other) => self.scalar(other)?,
        };
        let values = [Value::Blank, format];
        let inputs = Inputs {
            values: &values,
            culture,
        };
        let strict = match strictness(&inputs) {
            Ok(strict) => strict,
            Err(error) => return Ok(Operand::Scalar(error)),
        };
        let columns = source.shape.columns as usize;
        let mut text = String::from(if strict { "{" } else { "" });
        for (index, value) in source.values.iter().enumerate() {
            self.batch(index)?;
            if index > 0 {
                text.push_str(match strict {
                    false => ", ",
                    true if index % columns == 0 => ";",
                    true => ",",
                });
            }
            match shown(value, strict, culture) {
                Ok(part) => text.push_str(&part),
                Err(error) => return Ok(Operand::Scalar(error)),
            }
            if text.len() > 4 * LONGEST {
                return Ok(Operand::Scalar(invalid()));
            }
        }
        if strict {
            text.push('}');
        }
        self.charge(text.len())?;
        Ok(Operand::Scalar(fitting(text).unwrap_or_else(|e| e)))
    }
}
