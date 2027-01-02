//! Lays out the cases in tests/word and compares them with the rules of ECMA-376 and with answers frozen from Word.
use std::fmt::Write as _;
use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};

use eoc::doc::{OutputPage, Pagination, PaginationError, PrintOptions, paginate};
use eoc::export::{DocumentOutput, OutputError, PageSelection};
use eoc::model::{DocumentId, EMU_PER_PT, Object, Snapshot, UnreadKind};
use eoc::text::Fonts;
use eoc::{Conformance, FileFormat, SaveTarget, Session};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const FONTS: [&[u8]; 2] = [
    include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf"),
    include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf"),
];
const TOLERANCE: f64 = 0.06;
/// `geometry.within_pt` of specs/layout-thresholds.toml, from PRD 13.3.
const WITHIN: f64 = 0.5;

/// A word or tab field, or a whole line, with its left edge in points.
#[derive(Clone, Debug, PartialEq)]
struct Piece {
    x: Option<f64>,
    text: String,
}

#[derive(Clone, Debug)]
struct Line {
    page: usize,
    top: Option<f64>,
    baseline: Option<f64>,
    pieces: Vec<Piece>,
}

struct Case {
    name: String,
    parts: Vec<(String, String)>,
    expected: Vec<Line>,
    /// What Word printed.
    word: Vec<Line>,
}

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/word")
}

fn number(text: &str) -> Option<f64> {
    (text.trim() != "*").then(|| text.trim().parse().expect("a number or *"))
}

/// `page | top | x:text | x:text` or `page | top/baseline | ...`, where `*` leaves a value open.
fn line(text: &str) -> Line {
    let mut fields = text.split(" | ");
    let page = fields.next().unwrap().trim().parse().expect("page");
    let height = fields.next().expect("top");
    let (top, baseline) = height.split_once('/').unwrap_or((height, "*"));
    let pieces = fields
        .map(|field| {
            let (x, text) = field.split_once(':').expect("x:text");
            Piece {
                x: number(x),
                text: text.replace("\\t", "\t").replace("\\n", "\n"),
            }
        })
        .collect();
    Line {
        page,
        top: number(top),
        baseline: number(baseline),
        pieces,
    }
}

fn read(path: &Path) -> Case {
    let source = std::fs::read_to_string(path).unwrap();
    let template = std::fs::read_to_string(folder().join("parts.xml")).unwrap();
    let mut sections: Vec<(String, String)> = Vec::new();
    for row in source.lines() {
        if let Some(name) = row.strip_prefix("=== ") {
            sections.push((name.trim().to_owned(), String::new()));
        } else if let Some((_, body)) = sections.last_mut() {
            body.push_str(row);
            body.push('\n');
        }
    }
    let section = |name: &str| {
        sections
            .iter()
            .find(|(n, _)| n == name)
            .map_or("", |(_, body)| body.trim_end())
    };
    let mut parts = Vec::new();
    for part in template.split("=== ").skip(1) {
        let (name, body) = part.split_once('\n').unwrap();
        let mut body = body.trim().to_owned();
        for key in [
            "body",
            "section",
            "styles",
            "settings",
            "defaults",
            "numbering",
            "asian",
        ] {
            let mut value = section(key);
            if key == "section" && value.is_empty() {
                value = r#"<w:pgSz w:w="6000" w:h="6000"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720" w:header="360" w:footer="360" w:gutter="0"/>"#;
            }
            if key == "asian" && value.is_empty() {
                value = "EOC-Hans";
            }
            body = body.replace(&format!("{{{key}}}"), value);
        }
        parts.push((name.trim().to_owned(), body));
    }
    Case {
        name: path.file_stem().unwrap().to_string_lossy().into_owned(),
        parts,
        expected: section("lines").lines().map(line).collect(),
        word: sections
            .iter()
            .filter(|(name, _)| name.starts_with("word "))
            .flat_map(|(_, body)| body.lines().map(line))
            .collect(),
    }
}

fn package(case: &Case) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in &case.parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn open(bytes: &[u8]) -> (Session<'static>, DocumentId, Snapshot, Fonts) {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    let mut fonts = session.document_fonts(id).unwrap();
    for font in FONTS {
        fonts.add_embedded(font.into()).unwrap();
    }
    (session, id, snapshot, fonts)
}

fn laid_out(bytes: &[u8]) -> Result<Vec<OutputPage>, PaginationError> {
    let (_, _, snapshot, mut fonts) = open(bytes);
    paginate(&snapshot, &mut fonts, &PrintOptions::default())
}

fn points(emu: i64) -> f64 {
    emu as f64 / EMU_PER_PT as f64
}

/// Lines in reading order. Every cluster keeps the origin of its first glyph.
fn lines(pages: &[OutputPage]) -> Vec<Line> {
    let mut found: Vec<Line> = Vec::new();
    for (page, output) in (1..).zip(pages) {
        let mut previous = None;
        for run in &output.lines {
            let key = (run.object, run.cell, run.path.clone(), run.baseline);
            if previous.as_ref() != Some(&key) {
                found.push(Line {
                    page,
                    top: Some(points(run.baseline - run.line.ascent)),
                    baseline: Some(points(run.baseline)),
                    pieces: Vec::new(),
                });
                previous = Some(key);
            }
            let mut clusters: Vec<_> = run.line.clusters.iter().collect();
            clusters.sort_by_key(|c| c.bytes.start);
            found
                .last_mut()
                .unwrap()
                .pieces
                .extend(clusters.iter().map(|c| Piece {
                    x: Some(points(
                        run.x + c.start + c.glyphs.first().map_or(0, |g| g.x_offset),
                    )),
                    text: run.text[c.bytes.clone()].to_owned(),
                }));
        }
    }
    found
}

/// Joins clusters into words so that a report stays short.
fn show(lines: &[Line]) -> String {
    let mut out = String::new();
    for line in lines {
        write!(
            out,
            "{} | {:.2}/{:.2}",
            line.page,
            line.top.unwrap_or(f64::NAN),
            line.baseline.unwrap_or(f64::NAN)
        )
        .unwrap();
        let mut open = false;
        for piece in &line.pieces {
            if !open {
                write!(out, " | {:.2}:", piece.x.unwrap_or(f64::NAN)).unwrap();
            }
            out.push_str(&piece.text.replace('\t', "\\t").replace('\n', "\\n"));
            open = !piece.text.ends_with([' ', '\t']) && piece.text.chars().all(|c| c < '\u{2e80}');
        }
        out.push('\n');
    }
    out
}

fn near(wanted: Option<f64>, found: Option<f64>) -> bool {
    match (wanted, found) {
        (None, _) => true,
        (Some(a), Some(b)) => (a - b).abs() <= TOLERANCE,
        _ => false,
    }
}

fn matches(wanted: &Line, found: &Line) -> bool {
    let mut clusters = found.pieces.iter();
    wanted.page == found.page
        && near(wanted.top, found.top)
        && near(wanted.baseline, found.baseline)
        && wanted.pieces.iter().all(|piece| {
            let mut text = String::new();
            let mut first = true;
            while text.len() < piece.text.len() {
                let Some(cluster) = clusters.next() else {
                    return false;
                };
                if std::mem::take(&mut first) && !near(piece.x, cluster.x) {
                    return false;
                }
                text.push_str(&cluster.text);
            }
            text == piece.text
        })
        && clusters.all(|rest| rest.text.trim().is_empty())
}

fn cases(folder: &Path) -> Vec<Case> {
    let mut paths: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "txt"))
        .collect();
    paths.sort();
    paths.iter().map(|path| read(path)).collect()
}

#[test]
fn lines_follow_the_stated_rules() {
    let mut report = String::new();
    let cases = cases(&folder());
    assert!(!cases.is_empty());
    for case in cases {
        let found = match laid_out(&package(&case)) {
            Ok(pages) => lines(&pages),
            Err(error) => {
                writeln!(report, "## {}\n{error:?}", case.name).unwrap();
                continue;
            }
        };
        let same = case.expected.len() == found.len()
            && case.expected.iter().zip(&found).all(|(a, b)| matches(a, b));
        if !same {
            write!(
                report,
                "## {}\nwanted\n{}found\n{}",
                case.name,
                show(&case.expected),
                show(&found)
            )
            .unwrap();
        }
    }
    assert!(report.is_empty(), "\n{report}");
}

/// A space is 3 pt wide here, so the limit of the project tells a line with its last space from one without.
#[test]
fn aligned_lines_stand_where_word_prints_them() {
    let cases = cases(&folder().join("aligned"));
    assert!(!cases.is_empty());
    let mut report = String::new();
    for case in cases {
        let found = lines(&laid_out(&package(&case)).unwrap());
        assert!(!case.word.is_empty(), "{} has no answer", case.name);
        let same = found.len() == case.word.len()
            && case.word.iter().zip(&found).all(|(word, line)| {
                let first = |line: &Line| line.pieces.first().and_then(|piece| piece.x);
                let text: String = line.pieces.iter().map(|p| p.text.as_str()).collect();
                let wanted: String = word.pieces.iter().map(|p| p.text.as_str()).collect();
                let near = first(word).zip(first(line));
                text.trim_end() == wanted.trim_end()
                    && near.is_some_and(|(a, b)| (a - b).abs() <= WITHIN)
            });
        if !same {
            write!(
                report,
                "## {}\nWord\n{}found\n{}",
                case.name,
                show(&case.word),
                show(&found)
            )
            .unwrap();
        }
    }
    assert!(report.is_empty(), "\n{report}");
}

/// Every line ends where it ends in Word, and every letter stands within the limit of the project. Word states
/// these places in half points, and the caret before a mark that opens instead of the mark.
#[test]
fn filled_lines_break_and_spread_as_in_word() {
    let cases = cases(&folder().join("filled"));
    assert!(!cases.is_empty());
    let mut report = String::new();
    for case in cases {
        let found = lines(&laid_out(&package(&case)).unwrap());
        assert!(!case.word.is_empty(), "{} has no answer", case.name);
        let same = |word: &Line, line: &Line| {
            let mut clusters = line.pieces.iter();
            let text = |line: &Line| -> String {
                let text: String = line.pieces.iter().map(|p| p.text.as_str()).collect();
                text.trim_end().to_owned()
            };
            text(word) == text(line)
                && word.pieces.iter().all(|piece| {
                    let first = clusters.next().and_then(|cluster| cluster.x);
                    for _ in piece.text.chars().skip(1) {
                        clusters.next();
                    }
                    piece.text.starts_with(['（', '“'])
                        || (piece.x.zip(first)).is_some_and(|(a, b)| (a - b).abs() <= WITHIN + 0.25)
                })
        };
        if found.len() != case.word.len() {
            writeln!(report, "## {}: {} lines", case.name, found.len()).unwrap();
        }
        for (word, line) in case.word.iter().zip(&found) {
            if !same(word, line) {
                let (word, line) = (
                    show(std::slice::from_ref(word)),
                    show(std::slice::from_ref(line)),
                );
                write!(report, "## {}\nWord\n{word}found\n{line}", case.name).unwrap();
            }
        }
    }
    assert!(report.is_empty(), "\n{report}");
}

/// A style with a border is named when the body uses it, and not when it is only defined.
#[test]
fn a_border_of_a_used_style_is_named() {
    let border = r#"<w:pBdr><w:bottom w:val="dashDotStroked" w:sz="6"/></w:pBdr>"#;
    for (used, count) in [(true, 1), (false, 0)] {
        let mut case = read(&folder().join("contextual_spacing.txt"));
        for (name, body) in &mut case.parts {
            match name.as_str() {
                "word/styles.xml" => {
                    let at = body.find(r#"w:styleId="Item""#).unwrap();
                    let at = at + body[at..].find("<w:pPr>").unwrap() + "<w:pPr>".len();
                    body.insert_str(at, border);
                }
                "word/document.xml" if !used => {
                    *body = body.replace(r#"<w:pStyle w:val="Item"/>"#, "");
                }
                _ => {}
            }
        }
        let styles = case
            .parts
            .iter()
            .find(|(name, _)| name == "word/styles.xml");
        let styles = styles.unwrap().1.clone();
        let (_, _, snapshot, _) = open(&package(&case));
        let named = snapshot.model().diagnostics().filter(|issue| {
            matches!(&issue.location, eoc::model::Location::Source { part, bytes, .. }
                if part.as_ref() == "word/styles.xml" && styles[bytes.clone()] == *border)
        });
        assert_eq!(named.count(), count);
    }
}

/// Hebrew letters have no rule yet. Their labels must not vanish from the pages without a word.
#[test]
fn output_refuses_lists_whose_numbers_it_cannot_write() {
    let mut case = read(&folder().join("numbered_list_chinese.txt"));
    let numbering = case.parts.iter_mut();
    let (_, numbering) = numbering
        .into_iter()
        .find(|(name, _)| name == "word/numbering.xml")
        .unwrap();
    *numbering = numbering.replace("chineseCounting", "hebrew1");
    let (_, _, snapshot, mut fonts) = open(&package(&case));
    let output = DocumentOutput::new(&snapshot, &mut fonts, &PrintOptions::default()).unwrap();
    let Err(OutputError::Unread(items)) = output.select(&PageSelection::default()) else {
        panic!("printed without list numbers");
    };
    assert!(items.iter().all(|item| item.kind == UnreadKind::Text));
    let parts: Vec<_> = items.iter().map(|item| &*item.part).collect();
    assert_eq!(
        parts
            .iter()
            .filter(|part| **part == "word/document.xml")
            .count(),
        5
    );
    assert_eq!(
        parts
            .iter()
            .filter(|part| **part == "word/styles.xml")
            .count(),
        1
    );
}

/// Cells with paragraphs of their own were once left out. Word prints their text, and so must every output.
#[test]
fn output_prints_every_table_text_that_word_prints() {
    let mut count = 0;
    for case in cases(&folder()) {
        let name = &case.name;
        if !name.starts_with("table_cell_") {
            continue;
        }
        count += 1;
        let (_, _, snapshot, mut fonts) = open(&package(&case));
        assert!(snapshot.model().unread().is_empty(), "{name}");
        let output = DocumentOutput::new(&snapshot, &mut fonts, &PrintOptions::default()).unwrap();
        output
            .select(&PageSelection::default())
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));
        let printed = show(&lines(output.preview()));
        let word: Vec<_> = case.word.iter().flat_map(|line| &line.pieces).collect();
        assert!(!word.is_empty(), "{name} has no answer from Word");
        for piece in word {
            let shown = printed.contains(&format!(":{}\n", piece.text));
            assert!(shown, "{name}: {}", piece.text);
        }
    }
    assert_eq!(count, 5);
}

#[test]
fn edits_repaginate_like_a_fresh_layout_and_like_the_reopened_file() {
    let options = PrintOptions::default();
    let mut report = String::new();
    for case in cases(&folder()) {
        let (session, id, base, mut fonts) = open(&package(&case));
        let document = session.document(id).unwrap();
        let first = *base
            .model()
            .order()
            .iter()
            .find(|&&id| matches!(base.model().object(id), Ok(Object::Paragraph(_))))
            .unwrap();
        let Object::Paragraph(text) = base.model().object(first).unwrap() else {
            unreachable!()
        };
        let longer = format!("New words {text}");
        let mut incremental = Pagination::default();
        let original = incremental
            .finish(&base, &mut fonts, &options)
            .unwrap()
            .to_vec();
        let typed = document
            .edit(base.version(), |tx| {
                tx.replace(first, Object::Paragraph(longer))
            })
            .unwrap();
        let inserted = document
            .edit(typed.version(), |tx| {
                let id = tx.insert(Object::Paragraph("One more paragraph".into()))?;
                tx.move_to(id, 1)
            })
            .unwrap();
        for (step, snapshot) in [("typed", &typed), ("inserted", &inserted)] {
            let updated = incremental
                .finish(snapshot, &mut fonts, &options)
                .unwrap()
                .to_vec();
            let fresh = paginate(snapshot, &mut fonts, &options).unwrap();
            if updated != fresh {
                writeln!(report, "## {} {step}: incremental differs", case.name).unwrap();
            }
            let saved = session.encode(snapshot, SaveTarget::NewFile).unwrap();
            let (here, there) = (
                show(&lines(&fresh)),
                show(&lines(&laid_out(&saved).unwrap())),
            );
            if here != there {
                writeln!(
                    report,
                    "## {} {step}\nhere\n{here}reopened\n{there}",
                    case.name
                )
                .unwrap();
            }
        }
        let undone = document.undo(inserted.version()).unwrap();
        let undone = document.undo(undone.version()).unwrap();
        if incremental.finish(&undone, &mut fonts, &options).unwrap() != original {
            writeln!(report, "## {} undo: pages differ", case.name).unwrap();
        }
    }
    assert!(report.is_empty(), "\n{report}");
}

/// Word 16.0.20625 shows the saved file on three pages. With its own spacing it would need five.
#[test]
fn a_new_document_has_no_spacing_that_only_word_shows() {
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Docx(Conformance::Transitional))
        .unwrap();
    let doc = session.document(id).unwrap();
    let before = doc.snapshot().unwrap();
    let changed = doc
        .edit(before.version(), |tx| {
            tx.replace(
                before.model().order()[0],
                Object::Paragraph("Line 1".into()),
            )?;
            for line in 2..=110 {
                tx.insert(Object::Paragraph(format!("Line {line}")))?;
            }
            Ok(())
        })
        .unwrap();
    let bytes = session.encode(&changed, SaveTarget::NewFile).unwrap();
    let pages = |snapshot: &Snapshot| {
        let mut fonts = Fonts::default();
        fonts.add_embedded(FONTS[0].into()).unwrap();
        let options = PrintOptions::default();
        paginate(snapshot, &mut fonts, &options).unwrap().len()
    };
    assert_eq!(pages(&changed), 3);
    let mut copy = Session::default();
    let again = copy.open_bytes(&bytes).unwrap();
    assert_eq!(pages(&copy.document(again).unwrap().snapshot().unwrap()), 3);
}
