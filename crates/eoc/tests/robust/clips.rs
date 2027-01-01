use eoc::clipboard::{Imported, read_html, read_rtf, write_html, write_rtf};
use eoc::table::format::Culture;

use super::observe;
use super::rng::{Rng, digest};
use super::run::Case;
use super::targets::{Verdict, code};

const EXCEL: &str = "<html xmlns:x=\"urn:schemas-microsoft-com:office:excel\">";

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('"', "&quot;")
}

fn run(rng: &mut Rng, expect: &mut Vec<String>) -> String {
    let text = rng.text();
    let &(open, close) = rng.pick(&[
        &("", ""),
        &("<b>", "</b>"),
        &("<span style='color:#102030;mso-spacerun:yes'>", "</span>"),
        &("<a href=\"https://a.example/?a=1&amp;b\">", "</a>"),
        &("<font size=5 face=Arial>", "</font>"),
        &("<sup>", "</sup>"),
    ]);
    let out = format!("{open}{}{close}", escaped(&text));
    expect.push(text);
    out
}

fn table(rng: &mut Rng, expect: &mut Vec<String>) -> String {
    let mut out = String::from("<table border=1 style='border-collapse:collapse'>");
    for _ in 0..1 + rng.below(4) {
        out.push_str("<tr>");
        for _ in 0..1 + rng.below(4) {
            out.push_str(rng.pick(&[
                "<td>",
                "<td colspan=2>",
                "<td rowspan=2 style='background:yellow'>",
                "<th style='mso-number-format:\"0\\.00\"'>",
                "<td x:str sdnum=\"1033;0;@\">",
            ]));
            out.push_str(&run(rng, expect));
            out.push_str(rng.pick(&["</td>", "", "</th>"]));
        }
        out.push_str("</tr>");
    }
    out.push_str("</table>");
    out
}

pub fn html(rng: &mut Rng) -> Case {
    let mut expect = Vec::new();
    let mut out = String::from(
        "<html><head><style>p.MsoNormal{margin:0cm;font-size:11.0pt}</style></head><body>",
    );
    if rng.one_in(3) {
        out = format!("{EXCEL}<body>");
    }
    out.push_str("<!--StartFragment-->");
    for _ in 0..1 + rng.below(5) {
        let part = match rng.below(5) {
            0 => table(rng, &mut expect),
            1 => {
                let &(open, close) =
                    rng.pick(&[&("<ul>", "</ul>"), &("<ol type=a start=3>", "</ol>")]);
                let items = (0..1 + rng.below(3)).map(|_| format!("<li>{}", run(rng, &mut expect)));
                format!("{open}{}{close}", items.collect::<String>())
            }
            2 => format!(
                "<p class=MsoListParagraph style='mso-list:l0 level1 lfo1'><![if !supportLists]>\
                 <span style='mso-list:Ignore'>1.&nbsp;</span><![endif]>{}</p>",
                run(rng, &mut expect)
            ),
            _ => format!(
                "<p class=MsoNormal>{}<o:p></o:p></p>",
                run(rng, &mut expect)
            ),
        };
        out.push_str(&part);
    }
    out.push_str("<!--EndFragment--></body></html>");
    Case::valid(out.into_bytes(), expect)
}

fn text(read: &Imported) -> String {
    observe::text(read.clip.source()).replace('\u{a0}', " ")
}

/// A clip that was read can be written in both formats, and each of them reads back with the same text.
fn check(case: &Case, read: Result<Option<Imported>, eoc::FileError>) -> Verdict {
    let found = match read {
        Ok(Some(found)) => found,
        Ok(None) => {
            assert!(!case.valid, "nothing was read");
            return Err("Nothing".into());
        }
        Err(error) => {
            assert!(!case.valid, "{error:?}");
            return Err(code(error));
        }
    };
    observe::contains(&text(&found), &case.expect).unwrap();
    let html = write_html(&found.clip).unwrap();
    let rtf = write_rtf(&found.clip).unwrap();
    if case.valid {
        let html = read_html(&html.text, Some(html.fragment), Culture::default());
        for again in [html, read_rtf(&rtf.bytes)] {
            let again = again.unwrap().unwrap();
            observe::contains(&text(&again), &case.expect).unwrap();
        }
    }
    let losses: Vec<_> = found
        .differences
        .iter()
        .map(|loss| format!("{loss:?}"))
        .collect();
    let content = observe::content(found.clip.source());
    Ok(digest(format!("{content}{losses:?}").as_bytes()))
}

pub fn read_markup(case: &Case) -> Verdict {
    let source = String::from_utf8_lossy(&case.bytes);
    check(case, read_html(&source, None, Culture::default()))
}

pub fn read_rich_text(case: &Case) -> Verdict {
    check(case, read_rtf(&case.bytes))
}
