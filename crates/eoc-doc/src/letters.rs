//! Upper and lower case of a selection, as Word 16.0.20625 changes it.
use std::ops::Range;

use eoc_model::{BatchEdit, Document, EditTarget, ModelError, Snapshot};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LetterCase {
    Upper,
    Lower,
    /// A capital at the start of every word.
    Words,
    /// A capital at the start of every sentence.
    Sentences,
    /// Every letter becomes the other one.
    Toggled,
}

/// The languages with letters of their own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tongue {
    German,
    Turkish,
    Other,
}

impl Tongue {
    fn of(language: Option<&str>) -> Self {
        let main = language.and_then(|tag| tag.split(['-', '_']).next());
        match main.map(str::to_ascii_lowercase).as_deref() {
            Some("de") => Self::German,
            Some("tr" | "az") => Self::Turkish,
            _ => Self::Other,
        }
    }
}

/// Word leaves the micro sign and letters that stand for numbers as they are.
fn fixed(c: char) -> bool {
    matches!(c, '\u{b5}' | '\u{2160}'..='\u{2188}' | '\u{24b6}'..='\u{24e9}')
}

/// Only one letter takes the place of another one, except for the German sharp s.
fn upper(c: char, tongue: Tongue) -> String {
    match (c, tongue) {
        ('i', Tongue::Turkish) => return "\u{130}".to_owned(),
        ('\u{df}', Tongue::German) => return "SS".to_owned(),
        _ if fixed(c) => return c.to_string(),
        _ => {}
    }
    let mut all = c.to_uppercase();
    match (all.next(), all.next()) {
        (Some(one), None) => one.to_string(),
        _ => c.to_string(),
    }
}

fn lower(c: char, tongue: Tongue) -> char {
    match (c, tongue) {
        ('I', Tongue::Turkish) => return '\u{131}',
        ('\u{130}', _) => return 'i',
        _ if fixed(c) => return c,
        _ => {}
    }
    let mut all = c.to_lowercase();
    match (all.next(), all.next()) {
        (Some(one), None) => one,
        _ => c,
    }
}

/// The first letter of a word. The letters for two sounds have a form of their own there.
fn title(c: char, tongue: Tongue) -> String {
    let own = match lower(c, tongue) {
        '\u{1c6}' => '\u{1c5}',
        '\u{1c9}' => '\u{1c8}',
        '\u{1cc}' => '\u{1cb}',
        '\u{1f3}' => '\u{1f2}',
        '\u{df}' => '\u{df}',
        _ => return upper(c, tongue),
    };
    own.to_string()
}

fn is_apostrophe(c: char) -> bool {
    matches!(c, '\'' | '\u{2019}')
}

fn ends_sentence(c: char) -> bool {
    matches!(
        c,
        '.' | '!' | '?' | '\u{2026}' | '\u{3002}' | '\u{ff01}' | '\u{ff0e}' | '\u{ff1f}'
    )
}

/// What a letter is part of, by its place in the paragraph.
struct Word {
    bytes: Range<usize>,
    /// The sentence starts with this word.
    opens: bool,
    sentence: usize,
}

/// The words of a paragraph. Digits and inner apostrophes belong to them.
fn words(text: &str) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    let mut sentence = 0;
    let mut opens = true;
    let mut inside = false;
    let all: Vec<_> = text.char_indices().collect();
    for (at, &(start, c)) in all.iter().enumerate() {
        let end = start + c.len_utf8();
        let next = all.get(at + 1).map(|(_, c)| *c);
        let mark = inside && is_apostrophe(c) && next.is_some_and(char::is_alphanumeric);
        // Accents that follow their letter stay with it.
        let accent = inside && matches!(c, '\u{300}'..='\u{36f}');
        if c.is_alphanumeric() || mark || accent {
            match words.last_mut() {
                Some(word) if inside => word.bytes.end = end,
                _ => {
                    words.push(Word {
                        bytes: start..end,
                        opens,
                        sentence,
                    });
                    opens = false;
                }
            }
            inside = true;
            continue;
        }
        inside = false;
        if !ends_sentence(c) {
            continue;
        }
        // A single capital letter with a point is an initial.
        let initial = c == '.'
            && words.last().is_some_and(|word| {
                let mut letters = text[word.bytes.clone()].chars();
                word.bytes.end == start
                    && letters.next().is_some_and(char::is_uppercase)
                    && letters.next().is_none()
            });
        let closed = |c: &char| matches!(c, ')' | ']' | '}' | '\u{201d}');
        let mut rest = all[at + 1..].iter().map(|(_, c)| *c);
        let after = rest.find(|c| !closed(c));
        let gap = after.is_some_and(char::is_whitespace);
        let follows = rest.find(|c| !c.is_whitespace());
        if !initial && gap && follows.is_some_and(|c| c.is_alphanumeric() || c == '\'') {
            opens = true;
            sentence += 1;
        }
    }
    words
}

/// How the letters of a word are written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Form {
    /// Only capitals.
    Loud,
    /// A capital first, also in every part between apostrophes.
    Capital,
    Mixed,
}

/// None for a word without letters that have two sizes.
fn form(word: &str) -> Option<Form> {
    let pieces: Vec<Vec<char>> = word
        .split(is_apostrophe)
        .map(|piece| piece.chars().filter(|c| c.is_alphabetic()).collect())
        .filter(|piece: &Vec<char>| !piece.is_empty())
        .collect();
    let all = || pieces.iter().flatten();
    if !all().any(|c| c.is_uppercase() || c.is_lowercase()) {
        return None;
    }
    if !all().any(|c| c.is_lowercase()) {
        return Some(Form::Loud);
    }
    let capital = pieces[0][0].is_uppercase()
        && pieces.iter().all(|piece| {
            let loud = !piece.iter().any(|c| c.is_lowercase());
            loud || !piece[0].is_lowercase() && !piece[1..].iter().any(|c| c.is_uppercase())
        });
    Some(if capital { Form::Capital } else { Form::Mixed })
}

struct Paragraph<'a> {
    start: usize,
    text: &'a str,
    words: Vec<(Word, Option<Form>)>,
}

/// The changed letters of a selection inside one text. Line feeds separate its paragraphs.
fn changes(
    text: &str,
    selection: Range<usize>,
    case: LetterCase,
    tongue: impl Fn(usize) -> Tongue,
) -> Vec<(Range<usize>, String)> {
    let mut start = 0;
    let mut paragraphs = Vec::new();
    for text in text.split_inclusive('\n') {
        let own = start..start + text.len();
        start = own.end;
        if own.start < selection.end && own.end > selection.start {
            let words = words(text).into_iter().map(|word| {
                let form = form(&text[word.bytes.clone()]);
                (word, form)
            });
            paragraphs.push(Paragraph {
                start: own.start,
                text,
                words: words.collect(),
            });
        }
    }
    // A text that writes every word with a capital says nothing about names and short forms, unless
    // only the first word of a sentence is no short form.
    let chosen = || {
        paragraphs.iter().flat_map(|paragraph| {
            let (from, to) = (selection.start, selection.end);
            let all = paragraph.words.iter().filter(move |(word, _)| {
                paragraph.start + word.bytes.start < to && paragraph.start + word.bytes.end > from
            });
            all.filter_map(|(word, form)| Some((word.opens, (*form)?)))
        })
    };
    let titled = chosen().all(|(_, form)| form != Form::Mixed)
        && chosen().any(|(opens, form)| form == Form::Capital && !opens);
    let mut changes = Vec::new();
    for Paragraph { start, text, words } in &paragraphs {
        let from = selection.start.saturating_sub(*start);
        let to = (selection.end - start).min(text.len());
        // Words in capitals are short forms, unless nothing else is chosen of their sentence.
        let sentences = words.last().map_or(0, |(word, _)| word.sentence + 1);
        let mut loud = vec![true; sentences];
        for (word, _) in words {
            let bytes = word.bytes.start.max(from)..word.bytes.end.min(to);
            if !bytes.is_empty() && text[bytes].contains(char::is_lowercase) {
                loud[word.sentence] = false;
            }
        }
        let mut current = 0;
        for (at, cluster) in text.grapheme_indices(true) {
            if at < from || at + cluster.len() > to {
                continue;
            }
            while words
                .get(current)
                .is_some_and(|(word, _)| word.bytes.end <= at)
            {
                current += 1;
            }
            let word = words
                .get(current)
                .filter(|(word, _)| word.bytes.start <= at);
            let mut letters = cluster.chars();
            let Some(letter) = letters.next() else {
                continue;
            };
            let tongue = tongue(start + at);
            let small = || lower(letter, tongue).to_string();
            let sized = |capital: bool| match word {
                Some((_, Some(Form::Capital))) if !titled => letter.to_string(),
                Some((word, Some(Form::Loud))) if !titled && !loud[word.sentence] => {
                    letter.to_string()
                }
                Some((word, _)) if capital && word.bytes.start == at => title(letter, tongue),
                _ => small(),
            };
            let new = match case {
                LetterCase::Upper => upper(letter, tongue),
                LetterCase::Lower => small(),
                LetterCase::Toggled if letter.is_uppercase() => small(),
                LetterCase::Toggled => upper(letter, tongue),
                LetterCase::Words => sized(true),
                LetterCase::Sentences => sized(word.is_some_and(|(word, _)| word.opens)),
            };
            if !new.starts_with(letter) || new.chars().nth(1).is_some() {
                let bytes = start + at..start + at + cluster.len();
                changes.push((bytes, new + letters.as_str()));
            }
        }
    }
    changes
}

/// Changes the letters of every selected part in one step. Formats, links and notes stay where they
/// are. Nothing is committed when no letter changes.
pub fn change_case(
    doc: &Document,
    source: &Snapshot,
    selection: &[(EditTarget, Range<usize>)],
    case: LetterCase,
) -> Result<Snapshot, ModelError> {
    let model = source.model();
    let mut found = Vec::new();
    for (target, bytes) in selection {
        let text = target.text(model)?;
        if text.get(bytes.clone()).is_none() {
            return Err(ModelError::InvalidLocation);
        }
        let default = model.document_language().map(str::to_owned);
        let (mut own, mut runs) = (default.or(model.default_format().language.clone()), &[][..]);
        if let EditTarget::Object(id) = target {
            runs = model.text_formats(*id)?;
            if let Some(style) = model.object_style(*id)? {
                own = model.resolve_style(style)?.language.or(own);
            }
        }
        let tongue = |at: usize| {
            let next = runs.partition_point(|run| run.bytes.end <= at);
            let run = runs.get(next).filter(|run| run.bytes.start <= at);
            let language = run.and_then(|run| run.format.language.as_deref());
            Tongue::of(language.or(own.as_deref()))
        };
        let parts = changes(text, bytes.clone(), case, tongue);
        found.extend(
            parts
                .into_iter()
                .map(|(bytes, text)| (*target, bytes, text)),
        );
    }
    if found.is_empty() {
        return doc.checked_snapshot(source.version());
    }
    let edits: Vec<_> = found
        .iter()
        .map(|(target, bytes, value)| BatchEdit::Text {
            target: *target,
            bytes: bytes.clone(),
            value,
        })
        .collect();
    doc.edit_batch(source.version(), &edits)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWERS: &str = include_str!("letters/case.tsv");

    #[test]
    fn every_text_changes_as_in_word() {
        let kinds = [
            LetterCase::Upper,
            LetterCase::Lower,
            LetterCase::Words,
            LetterCase::Sentences,
            LetterCase::Toggled,
        ];
        let plain = |text: &str| {
            let text = text.replace("\\n", "\n").replace("\\v", "\u{b}");
            text.replace("\\t", "\t")
        };
        let (mut count, mut failures) = (0, Vec::new());
        for line in ANSWERS.lines().filter(|line| !line.starts_with("# ")) {
            let fields: Vec<_> = line.split('\t').collect();
            let (tongue, marked) = (fields[0], plain(fields[1]));
            let tongue = Tongue::of(Some(match tongue {
                "1031" => "de-DE",
                "1055" => "tr-TR",
                _ => "en-US",
            }));
            let (start, end) = (marked.find('{').unwrap(), marked.rfind('}').unwrap() - 1);
            let mut text = marked;
            text.remove(end + 1);
            text.remove(start);
            for (kind, expected) in kinds.into_iter().zip(&fields[2..]) {
                let mut own = text.clone();
                for (bytes, new) in changes(&text, start..end, kind, |_| tongue)
                    .into_iter()
                    .rev()
                {
                    own.replace_range(bytes, &new);
                }
                if own != plain(expected) {
                    failures.push(format!(
                        "{} {kind:?}: {own:?}, Word: {expected:?}",
                        fields[1]
                    ));
                }
                count += 1;
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        assert_eq!(count, 1_245);
    }
}
