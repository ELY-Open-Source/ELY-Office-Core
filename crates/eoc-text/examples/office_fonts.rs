//! Compares the fonts of this computer with the answers of Office, text by text.
use std::collections::BTreeMap;

use eoc_text::{DeclaredFont, FontKind, Fonts, OfficeApp, OfficeFonts, Paragraph, TextStyle};

const TEXTS: [&str; 12] = [
    "Hamburg fonts 123",
    "Αθήνα λόγος",
    "Москва слово",
    "汉语简体说话",
    "漢語繁體說話",
    "ひらがなカタカナ",
    "한국어 글꼴",
    "العربية",
    "עברית",
    "ภาษาไทย",
    "हिन्दी",
    "→∑■☆①",
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: office_fonts <office_fonts.tsv>")?;
    let data = std::fs::read_to_string(path)?;
    let mut installed = Fonts::default();
    installed.discover_system();
    let mut counts = BTreeMap::<(String, &str), [u32; 3]>::new();
    for line in data.lines().skip(2) {
        let cells: Vec<_> = line.split('\t').collect();
        let [app, font, charset, family, panose, _, _, answers @ ..] = &*cells else {
            return Err("a row has too few columns".into());
        };
        let program = match *app {
            "word" => OfficeApp::Word,
            "excel" => OfficeApp::Excel,
            _ => OfficeApp::PowerPoint,
        };
        let kind = match *family {
            "" => None,
            "roman" => Some(FontKind::Serif),
            "swiss" => Some(FontKind::Sans),
            "modern" => Some(FontKind::Fixed),
            _ => Some(FontKind::Other),
        };
        let charset = charset.parse().ok();
        let entry = kind.is_some() || charset.is_some() || !panose.is_empty();
        let declared = entry.then(|| ((*font).to_owned(), DeclaredFont { charset, kind }));
        let heads = [
            "latin",
            "greek",
            "cyrillic",
            "hans",
            "hant",
            "kana",
            "hangul",
            "arabic",
            "hebrew",
            "thai",
            "devanagari",
            "symbol",
        ];
        for rule in [false, true] {
            let mut fonts = installed.fork();
            if rule {
                fonts.follow_office(OfficeFonts::new(program, declared.clone()));
            }
            let style = TextStyle {
                families: vec![(*font).to_owned()],
                ..TextStyle::default()
            };
            for ((text, answer), head) in TEXTS.iter().zip(answers).zip(heads) {
                let layout = fonts
                    .layout(
                        text,
                        &style,
                        &[],
                        &Paragraph::new(i64::from(i32::MAX), 200_000),
                    )
                    .map_err(|error| format!("{error:?}"))?;
                let mut used = BTreeMap::<String, usize>::new();
                for cluster in layout.lines.iter().flat_map(|line| &line.clusters) {
                    let part = &text[cluster.bytes.clone()];
                    if part == " " {
                        continue;
                    }
                    let info = fonts
                        .info(cluster.font)
                        .map_err(|error| format!("{error:?}"))?;
                    let names = &info.names;
                    let office = answer.split(',').filter_map(|a| a.rsplit_once(':'));
                    // A font has several names. The one that Office's answer uses is taken.
                    let name = office
                        .map(|(name, _)| name)
                        .find(|n| names.iter().any(|m| m == n));
                    let name = name.map_or_else(|| names.join("/"), str::to_owned);
                    *used.entry(name).or_default() += part.chars().count();
                }
                let wanted: BTreeMap<String, usize> = answer
                    .split(',')
                    .filter_map(|a| a.rsplit_once(':'))
                    .map(|(name, n)| (name.to_owned(), n.parse().unwrap_or(0)))
                    .collect();
                let count = counts.entry(((*app).to_owned(), head)).or_default();
                count[0] += u32::from(!rule);
                if used == wanted {
                    count[1 + usize::from(rule)] += 1;
                } else if rule {
                    println!("{app}\t{font}\t{head}\toffice {answer}\teoc {used:?}");
                }
            }
        }
    }
    for ((app, text), [all, before, after]) in counts {
        println!("== {app} {text}: {all} texts, {before} without the rule, {after} with it");
    }
    Ok(())
}
