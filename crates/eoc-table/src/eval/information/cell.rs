//! CELL and INFO. What this engine cannot know, such as the last cell that was changed, stays uncalculated.
use super::super::{Engine, EvalError, Operand, Result, Shape, Value, scalar, single, start};
use eoc_model::{CalculationMode, CellAddress, CellHorizontal, EMU_PER_LOGICAL_PX, Table};
use scalar::{error, number};

/// The parts of a number format that decide the code of CELL.
#[derive(Debug, PartialEq)]
enum Part {
    Plain(char),
    Quoted(String),
    Bracket(String),
}

fn sections(code: &str) -> Vec<Vec<Part>> {
    let mut sections = vec![Vec::new()];
    let mut chars = code.chars();
    while let Some(ch) = chars.next() {
        let part = match ch {
            ';' => {
                sections.push(Vec::new());
                continue;
            }
            '"' => Part::Quoted(chars.by_ref().take_while(|&c| c != '"').collect()),
            '[' => Part::Bracket(chars.by_ref().take_while(|&c| c != ']').collect()),
            '\\' | '_' | '*' => {
                chars.next();
                continue;
            }
            ch => Part::Plain(ch.to_ascii_lowercase()),
        };
        if let Some(section) = sections.last_mut() {
            section.push(part);
        }
    }
    sections
}

fn color(section: &[Part]) -> bool {
    section.iter().any(|part| {
        matches!(part, Part::Bracket(s) if s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && s.len() > 2 && !s.to_ascii_uppercase().starts_with("DBNUM"))
    })
}

fn date(section: &[Part]) -> Option<&'static str> {
    if section
        .iter()
        .any(|part| matches!(part, Part::Bracket(s) if s.starts_with('$')))
    {
        return None;
    }
    let text = section
        .iter()
        .map(|part| match part {
            Part::Plain(ch) => *ch,
            _ => ' ',
        })
        .collect::<String>();
    let clock = text.contains("am/pm") || text.contains("a/p");
    let mut units = Vec::new();
    let mut last = ' ';
    for ch in text
        .replace("am/pm", "")
        .replace("a/p", "")
        .chars()
        .filter(|c| c.is_ascii_alphabetic() || *c == ' ')
    {
        if ch != last && ch != ' ' {
            units.push(ch);
        }
        last = ch;
    }
    Some(match (units.as_slice(), clock) {
        (['d', 'm', 'y', ..], _) => "D1",
        (['d', 'm', ..], _) => "D2",
        (['m', 'y', ..], _) => "D3",
        (['m', 'd', 'y', ..], _) => "D4",
        (['m', 'd', ..], _) => "D5",
        (['h', 'm', 's', ..], true) => "D6",
        (['h', 'm', ..], true) => "D7",
        (['h', 'm', 's', ..], false) => "D8",
        (['h', 'm', ..], false) => "D9",
        _ => return None,
    })
}

/// The code of CELL("format"), then CELL("color") and CELL("parentheses").
fn described(code: &str) -> (String, bool, bool) {
    let sections = sections(code);
    let first = &sections[0];
    // A condition decides about its own section, so only the color of the second one counts then.
    let conditional = first
        .iter()
        .any(|part| matches!(part, Part::Bracket(s) if s.starts_with(['<', '=', '>'])));
    let colored = sections
        .get(1)
        .is_some_and(|second| color(second) || color(first) && !conditional);
    let open = first.contains(&Part::Plain('('));
    let plain = first
        .iter()
        .filter_map(|part| match part {
            Part::Plain(ch) => Some(*ch),
            _ => None,
        })
        .collect::<String>();
    let digit = |c: char| matches!(c, '0' | '#' | '?');
    let currency = plain.contains('$') || first.contains(&Part::Quoted("$".into()));
    let base = if first.is_empty() && sections.get(1).is_some_and(Vec::is_empty) {
        "H".to_owned()
    } else if plain.contains("general") || plain.contains('@') {
        "G".to_owned()
    } else if plain.contains(['d', 'm', 'y', 'h', 's']) {
        date(first).unwrap_or("G").to_owned()
    } else if !plain.contains(digit) && !plain.contains('.') || plain.contains('/') && !currency {
        "G".to_owned()
    } else {
        let mantissa = plain.split('e').next().unwrap_or_default();
        let (whole, rest) = mantissa.split_once(['.', '/']).unwrap_or((mantissa, ""));
        let places = rest.chars().filter(|&c| digit(c)).count().min(15);
        let grouped = whole
            .split_once(',')
            .is_some_and(|(left, right)| left.contains(digit) && right.contains(digit));
        let kind = if currency {
            'C'
        } else if plain.contains('%') {
            'P'
        } else if plain.contains('e') {
            'S'
        } else if grouped {
            ','
        } else {
            'F'
        };
        format!("{kind}{places}")
    };
    let name = format!(
        "{base}{}{}",
        if colored { "-" } else { "" },
        if open { "()" } else { "" }
    );
    (name, colored, open)
}

fn absolute(row: u32, column: u32) -> String {
    let mut letters = Vec::new();
    let mut rest = column + 1;
    while rest > 0 {
        letters.push(char::from(b'A' + ((rest - 1) % 26) as u8));
        rest = (rest - 1) / 26;
    }
    letters.reverse();
    format!("${}${}", letters.iter().collect::<String>(), row + 1)
}

/// The prefix character of Lotus 1-2-3 for a text that was typed in.
fn prefix(table: &Table, at: CellAddress, value: &Value) -> &'static str {
    if !matches!(value, Value::Text(_)) || table.formula(at.row, at.column).is_some() {
        return "";
    }
    let look = table.grid().and_then(|g| g.look(at.row, at.column));
    match look.map_or(CellHorizontal::General, |look| look.alignment.horizontal) {
        CellHorizontal::Right => "\"",
        CellHorizontal::Center | CellHorizontal::CenterAcross => "^",
        CellHorizontal::Fill => "\\",
        _ => "'",
    }
}

/// The width in characters of the default font, and whether it is the width of the sheet.
fn width(table: &Table, column: u32) -> (f64, bool) {
    const PADDING: f64 = 5.0;
    const DIGIT: f64 = 7.0;
    const DEFAULT: f64 = 64.0;
    let Some(tracks) = table.grid().map(|grid| &grid.columns) else {
        return (((DEFAULT - PADDING) / DIGIT).round(), true);
    };
    if tracks.is_hidden(column) {
        return (0.0, false);
    }
    let own = tracks.size(column);
    let pixels = own
        .or(tracks.default_size())
        .map_or(DEFAULT, |emu| emu as f64 / EMU_PER_LOGICAL_PX as f64);
    let characters = if pixels < PADDING + DIGIT {
        pixels / (PADDING + DIGIT)
    } else {
        (pixels - PADDING) / DIGIT
    };
    (characters.round(), own.is_none())
}

impl Engine<'_> {
    pub(super) fn cell(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let mut args = args.into_iter();
        let kind = self.scalar(args.next().ok_or(EvalError::Limit)?)?;
        let kind = match scalar::text(&kind, self.culture) {
            Ok(kind) => kind.to_ascii_lowercase(),
            Err(error) => return Ok(Operand::Scalar(error)),
        };
        const KINDS: [&str; 13] = [
            "address",
            "col",
            "color",
            "contents",
            "coord",
            "filename",
            "format",
            "parentheses",
            "prefix",
            "protect",
            "row",
            "type",
            "width",
        ];
        if !KINDS.contains(&kind.as_str()) {
            return Ok(Operand::error("#VALUE!"));
        }
        let unknown = || EvalError::Unsupported("CELL".into());
        let areas = match args.next() {
            // Without a reference Excel looks at the cell that was changed last.
            None => return Err(unknown()),
            Some(Operand::Areas(areas)) => areas,
            Some(Operand::Scalar(error @ Value::Error(_))) => return Ok(Operand::Scalar(error)),
            Some(_) => return Ok(Operand::error("#VALUE!")),
        };
        let area = *areas.first().ok_or(EvalError::Limit)?;
        let at = start(area);
        let table = self.sheet_values(at.table)?;
        let format = || described(table.number_format(at.row, at.column).unwrap_or("General"));
        let flag = |on: bool| number(f64::from(u8::from(on)));
        let value = match kind.as_str() {
            "row" => number(f64::from(at.row) + 1.0),
            "col" => number(f64::from(at.column) + 1.0),
            "address" => {
                let mut cells = Vec::with_capacity(areas.len());
                for area in &areas {
                    let place = absolute(area.first_row, area.first_column);
                    // Another sheet comes with the name of the workbook.
                    cells.push(if area.table == self.at.table {
                        place
                    } else {
                        let sheet = self.model.sheet(area.table).ok_or_else(unknown)?;
                        let file = self.file.ok_or_else(unknown)?;
                        let sheet = crate::formula::placed_sheet(&file.name, &sheet.name);
                        format!("{sheet}!{place}")
                    });
                }
                Value::Text(cells.join(","))
            }
            // A notation of another program, whose first sheet is always A.
            "coord" => Value::Text(format!("$A:{}", absolute(at.row, at.column))),
            "filename" => {
                let sheet = self.model.sheet(at.table).ok_or_else(unknown)?;
                let file = self.file.ok_or_else(unknown)?;
                Value::Text(match &file.folder {
                    Some(folder) => format!("{folder}[{}]{}", file.name, sheet.name),
                    None => String::new(),
                })
            }
            "format" => Value::Text(format().0),
            "color" => flag(format().1),
            "parentheses" => flag(format().2),
            "protect" => flag(table.grid().is_none_or(|g| g.is_locked(at.row, at.column))),
            "width" => {
                let (characters, standard) = width(table, at.column);
                let mut grid = self.grid(Shape {
                    rows: 1,
                    columns: 2,
                })?;
                grid.values = vec![number(characters), Value::Boolean(standard)];
                return Ok(Operand::Array(grid));
            }
            kind => {
                let value = self.selected(&Operand::area(single(at)), 0, 0)?;
                match kind {
                    "contents" => value,
                    "prefix" => Value::Text(prefix(table, at, &value).to_owned()),
                    _ => Value::Text(
                        match value {
                            Value::Blank => "b",
                            Value::Text(_) => "l",
                            _ => "v",
                        }
                        .to_owned(),
                    ),
                }
            }
        };
        Ok(Operand::Scalar(value))
    }

    /// INFO tells about the application. Only what the workbook itself says has an answer.
    pub(super) fn info(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let kind = self.scalar(args.into_iter().next().ok_or(EvalError::Limit)?)?;
        let kind = match scalar::text(&kind, self.culture) {
            Ok(kind) => kind.to_ascii_lowercase(),
            Err(error) => return Ok(Operand::Scalar(error)),
        };
        Ok(Operand::Scalar(match kind.as_str() {
            "numfile" => {
                let order = self.model.order();
                let sheets = order.iter().filter(|&&id| self.model.sheet(id).is_some());
                number(sheets.count() as f64)
            }
            "recalc" => {
                let manual = self.model.calculation_settings().mode == CalculationMode::Manual;
                Value::Text(if manual { "Manual" } else { "Automatic" }.to_owned())
            }
            "memavail" | "memused" | "totmem" => error("#N/A"),
            "directory" | "origin" | "osversion" | "release" | "system" => {
                return Err(EvalError::Unsupported("INFO".into()));
            }
            _ => error("#VALUE!"),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::described;

    /// Number formats with the codes that CELL gave in Excel 16.0.20625.
    const MEASURED: &str = include_str!("../../../../../tests/functions/cell-formats.tsv");

    #[test]
    fn every_number_format_has_the_code_that_excel_gives_it() {
        for line in MEASURED.lines() {
            let (code, name) = line.split_once('\t').unwrap();
            let expected = (name.to_owned(), name.contains('-'), name.ends_with("()"));
            assert_eq!(described(code), expected, "{code}");
        }
    }
}
