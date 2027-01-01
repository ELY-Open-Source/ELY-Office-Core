use eoc::model::{Cell, Equation, MathOperator, Model, Object, ObjectId, Table};

use super::container::{escape, zip};
use super::ooxml::{self, Kind, TRANSITIONAL};
use super::rng::Rng;
use super::run::Case;

fn atom(value: &str) -> Equation {
    Equation::Atom(value.into())
}

pub fn equation(rng: &mut Rng, depth: usize) -> Equation {
    if depth == 0 || rng.one_in(4) {
        return atom(rng.pick(&["x", "y", "12", "α", "+", "="]));
    }
    let mut next = || Box::new(equation(rng, depth - 1));
    let (first, second, third) = (next(), next(), next());
    match rng.below(9) {
        0 => Equation::Row(vec![*first, atom("+"), *second]),
        1 => Equation::Fraction {
            numerator: first,
            denominator: second,
        },
        2 => Equation::Power {
            base: first,
            exponent: second,
        },
        3 => Equation::Radical {
            degree: rng.one_in(2).then_some(second),
            radicand: first,
        },
        4 => Equation::Subscript {
            base: first,
            subscript: second,
        },
        5 => Equation::Scripts {
            base: first,
            subscript: second,
            superscript: third,
        },
        6 => Equation::Matrix(vec![vec![*first, *second], vec![*third, atom("0")]]),
        7 => Equation::Nary {
            operator: if rng.one_in(2) {
                MathOperator::Sum
            } else {
                MathOperator::Integral
            },
            lower: Some(first),
            upper: rng.one_in(2).then_some(second),
            body: third,
        },
        _ => Equation::Delimiter {
            open: "(".into(),
            close: ")".into(),
            body: first,
        },
    }
}

fn reference(rng: &mut Rng) -> String {
    let mut cell = || {
        let (a, b) = (rng.pick(&["", "$"]), rng.pick(&["", "$"]));
        let column = rng.pick(&["A", "B", "Z", "AA", "XFD"]);
        format!("{a}{column}{b}{}", 1 + rng.below(1_048_576))
    };
    let first = cell();
    let second = cell();
    match rng.below(4) {
        0 => format!("{first}:{second}"),
        1 => format!("Sheet1!{first}"),
        2 => format!("'A b'!{first}"),
        _ => first,
    }
}

fn expression(rng: &mut Rng, depth: usize) -> String {
    if depth == 0 {
        return match rng.below(5) {
            0 => rng.below(10_000).to_string(),
            1 => format!("{}.5", rng.below(100)),
            2 => rng.pick(&["\"a\"", "\"a\"\"b\"", "\"文\""]).to_owned(),
            3 => rng.pick(&["TRUE", "FALSE", "#N/A", "#DIV/0!"]).to_owned(),
            _ => reference(rng),
        };
    }
    let first = expression(rng, depth - 1);
    let second = expression(rng, depth - 1);
    match rng.below(7) {
        0 => format!("({first})"),
        1 => format!("-{first}"),
        2 => format!("{first}%"),
        3 => format!("IF({first},{second},0)"),
        4 => format!("SUM({first},{second})"),
        5 => format!("LEN({first})"),
        _ => {
            let operator = rng.pick(&["+", "-", "*", "/", "^", "&", "=", "<>", "<=", ">"]);
            format!("({first}){operator}({second})")
        }
    }
}

pub fn formula(rng: &mut Rng) -> Case {
    let depth = rng.below(5);
    Case::valid(format!("={}", expression(rng, depth)).into_bytes(), vec![])
}

pub fn open_formula(rng: &mut Rng) -> Case {
    let depth = rng.below(4);
    let source = format!("={}", expression(rng, depth));
    let open = eoc::table::formula::to_open_formula(&source).unwrap();
    Case::valid(open.into_bytes(), vec![])
}

pub fn number_format(rng: &mut Rng) -> Case {
    let part = |rng: &mut Rng| {
        rng.pick(&[
            "0",
            "0.00",
            "#,##0",
            "#,##0.00_);(#,##0.00)",
            "0%",
            "0.00E+00",
            "# ?/?",
            "@",
            "yyyy-mm-dd",
            "h:mm:ss AM/PM",
            "[h]:mm",
            "[Red]0",
            "\"x\"0",
            "General",
        ])
        .to_owned()
    };
    let value = part(rng);
    Case::valid(value.into_bytes(), vec![])
}

pub fn sheets() -> (Model, ObjectId) {
    let mut model = Model::default();
    let mut table = Table::new(1_048_576, 16_384).unwrap();
    for row in 0..4 {
        for column in 0..4 {
            let text = (row * 4 + column).to_string();
            table
                .set(
                    row,
                    column,
                    Cell {
                        text,
                        ..Cell::default()
                    },
                )
                .unwrap();
        }
    }
    let id = model.insert(Object::Table(table)).unwrap();
    (model, id)
}

pub fn chart_xml(rng: &mut Rng, sheet: &str, draw: &str) -> String {
    let mut series = String::new();
    for n in 0..1 + rng.below(3) {
        let points = |column: usize| {
            (0..3)
                .map(|row| {
                    format!(
                        r#"<c:pt idx="{row}"><c:v>{}</c:v></c:pt>"#,
                        (row + 1) * 4 + column
                    )
                })
                .collect::<String>()
        };
        let column = ["B", "C", "D"][n];
        series.push_str(&format!(
            r#"<c:ser><c:idx val="{n}"/><c:order val="{n}"/><c:tx><c:v>{}</c:v></c:tx><c:cat><c:strRef><c:f>{sheet}!$A$2:$A$4</c:f><c:strCache><c:ptCount val="3"/>{}</c:strCache></c:strRef></c:cat><c:val><c:numRef><c:f>{sheet}!${column}$2:${column}$4</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="3"/>{}</c:numCache></c:numRef></c:val></c:ser>"#,
            escape(&rng.text()),
            points(0),
            points(n + 1),
        ));
    }
    format!(
        r#"<c:chartSpace xmlns:c="{draw}/chart"><c:chart><c:plotArea><c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>{series}<c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx><c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx></c:plotArea></c:chart></c:chartSpace>"#
    )
}

pub fn chart(rng: &mut Rng) -> Case {
    Case::valid(chart_xml(rng, "S1", CHART).into_bytes(), vec![])
}

pub fn open_chart(rng: &mut Rng) -> Case {
    let xml = chart_xml(rng, "S1", CHART);
    let (mut model, sheet) = sheets();
    let names = [(sheet, "S1")];
    let chart = eoc::chart::read_ooxml(&xml, &names).unwrap();
    let id = model.insert(Object::Chart(chart)).unwrap();
    let snapshot = eoc::model::Document::new(model)
        .unwrap()
        .snapshot()
        .unwrap();
    let xml = eoc::chart::write_odf(&snapshot, id, &names, eoc::OdfVersion::V1_4).unwrap();
    Case::valid(xml.into_bytes(), vec![])
}

const CHART: &str = "http://schemas.openxmlformats.org/drawingml/2006";
pub const CHART_LINK: &str = "rId1";

// Two inputs travel in one stored archive so that one byte string replays the whole case.
pub fn embedded_chart(rng: &mut Rng) -> Case {
    let xml = chart_xml(rng, "S1", CHART).replace(
        "</c:chartSpace>",
        &format!(
            r#"<c:externalData xmlns:r="{TRANSITIONAL}/officeDocument/2006/relationships" r:id="{CHART_LINK}"/></c:chartSpace>"#
        ),
    );
    let book = ooxml::workbook(rng, Kind::Document).bytes;
    let parts = [
        ("chart.xml".to_owned(), xml.into_bytes()),
        ("book.xlsx".to_owned(), book),
    ];
    Case::valid(zip(&parts, false), vec![]).uncertain()
}

fn quoted(rng: &mut Rng, text: &str, delimiter: char) -> String {
    if rng.one_in(3) || text.contains([delimiter, '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

pub fn delimited(rng: &mut Rng, delimiter: char) -> Case {
    let mut expect = Vec::new();
    let columns = 1 + rng.below(5);
    let mut out = String::new();
    let ending = rng.pick(&["\n", "\r\n"]);
    for _ in 0..1 + rng.below(6) {
        let row: Vec<_> = (0..columns)
            .map(|_| {
                if rng.one_in(3) {
                    rng.below(100_000).to_string()
                } else {
                    let text = format!("t {}", rng.text());
                    expect.push(text.clone());
                    quoted(rng, &text, delimiter)
                }
            })
            .collect();
        out.push_str(&row.join(&delimiter.to_string()));
        out.push_str(ending);
    }
    Case::valid(out.into_bytes(), expect)
}

pub fn plain(rng: &mut Rng) -> Case {
    let expect: Vec<String> = (0..1 + rng.below(8)).map(|_| rng.text()).collect();
    let text = expect.join(rng.pick(&["\n", "\r\n", "\r"]));
    let bytes = match rng.below(4) {
        0 => text.into_bytes(),
        1 => format!("\u{feff}{text}").into_bytes(),
        order => std::iter::once(0xfeff)
            .chain(text.encode_utf16())
            .flat_map(if order == 2 {
                u16::to_le_bytes
            } else {
                u16::to_be_bytes
            })
            .collect(),
    };
    Case::valid(bytes, expect)
}

pub fn rtf(rng: &mut Rng) -> Case {
    let mut expect = Vec::new();
    let mut out = String::from(r"{\rtf1\ansi\ansicpg1252\deff0\uc1{\fonttbl{\f0\froman Times;}}");
    for _ in 0..1 + rng.below(6) {
        out.push_str(rng.pick(&[r"\pard ", r"\pard\qc ", r"\pard\li720 ", r"\pard\qj\sb120 "]));
        for _ in 0..1 + rng.below(3) {
            let text = rng.text();
            out.push('{');
            out.push_str(rng.pick(&["", r"\b ", r"\i ", r"\fs48 ", r"\ul "]));
            for c in text.chars() {
                match c {
                    '\\' | '{' | '}' => out.extend(['\\', c]),
                    ' '..='~' => out.push(c),
                    _ => {
                        for unit in c.encode_utf16(&mut [0; 2]) {
                            out.push_str(&format!(r"\u{}?", *unit as i16));
                        }
                    }
                }
            }
            out.push('}');
            expect.push(text);
        }
        out.push_str(r"\par ");
    }
    out.push('}');
    Case::valid(out.into_bytes(), expect)
}

pub fn words(rng: &mut Rng) -> Case {
    let words: std::collections::BTreeSet<_> = (0..1 + rng.below(20))
        .map(|_| {
            let mut word: String = (0..3 + rng.below(8))
                .map(|_| char::from(b'a' + rng.below(26) as u8))
                .collect();
            if rng.one_in(5) {
                word.push('é');
            }
            word
        })
        .collect();
    let words: Vec<_> = words.into_iter().collect();
    Case::valid(words.join("\n").into_bytes(), words)
}

pub fn captions(rng: &mut Rng) -> Case {
    let mut out = "WEBVTT\n\n".to_owned();
    let mut expect = Vec::new();
    let mut at = 0;
    for index in 0..1 + rng.below(6) {
        at += rng.below(4000);
        let end = at + 1 + rng.below(4000);
        let time = |ms: usize| {
            format!(
                "00:{:02}:{:02}.{:03}",
                ms / 60000,
                ms / 1000 % 60,
                ms % 1000
            )
        };
        if rng.one_in(3) {
            out.push_str("NOTE skipped\n\n");
        }
        if rng.one_in(2) {
            out.push_str(&format!("cue {index}\n"));
        }
        let text = rng.text();
        out.push_str(&format!(
            "{} --> {} line:0\n{text}\n\n",
            time(at),
            time(end)
        ));
        expect.push(text);
    }
    Case::valid(out.into_bytes(), expect)
}
