use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Arc;

use eoc_model::{ListLevel, ListSuffix, Marker, NumberFormat, Numbering};

use super::escape;
use crate::Result;

const LEVELS: usize = 9;

/// A list of the document, or a part of it that starts again.
struct List {
    levels: Arc<[ListLevel]>,
    /// The first number of one level when an item restarts there.
    restart: Option<(u8, u32)>,
}

#[derive(Default)]
pub(super) struct Listing {
    lists: Vec<List>,
    /// The latest list of each instance, and how far it has counted.
    current: HashMap<String, (usize, [Option<u32>; LEVELS])>,
}

impl Listing {
    /// The number of the list behind a paragraph, and the mark that the paragraph shows.
    pub(super) fn item(&mut self, numbering: &Numbering) -> Result<(usize, String)> {
        let known = self.current.get(&numbering.instance);
        let fits = known.is_some_and(|(index, _)| {
            numbering.restart.is_none() && self.lists[*index].levels == numbering.levels
        });
        let (index, mut counts) = match known.filter(|_| fits) {
            Some(known) => *known,
            None => {
                // Another definition counts for itself. A restart goes on with the other levels.
                let counts = known
                    .filter(|(index, _)| self.lists[*index].levels == numbering.levels)
                    .map_or([None; LEVELS], |(_, counts)| *counts);
                self.lists.push(List {
                    levels: Arc::clone(&numbering.levels),
                    restart: numbering.restart.map(|value| (numbering.level, value)),
                });
                (self.lists.len() - 1, counts)
            }
        };
        let mark = numbering.next_label(&mut counts, &mut 4096)?;
        self.current
            .insert(numbering.instance.clone(), (index, counts));
        Ok((index + 1, mark))
    }

    pub(super) fn write(&self, out: &mut String) {
        if self.lists.is_empty() {
            return;
        }
        out.push_str("{\\*\\listtable\n");
        for (index, list) in self.lists.iter().enumerate() {
            let _ = write!(out, "{{\\list\\listtemplateid{}", index + 1);
            for depth in 0..LEVELS {
                match list.levels.get(depth) {
                    Some(rule) => level(rule, list.start(depth, rule), out),
                    // Word expects nine levels.
                    None => out.push_str(
                        "{\\listlevel\\levelnfc255\\levelnfcn255\\levelstartat1\\levelfollow2{\\leveltext\\'00;}{\\levelnumbers;}}",
                    ),
                }
            }
            let _ = writeln!(out, "{{\\listname ;}}\\listid{}}}", index + 1);
        }
        out.push_str("}{\\*\\listoverridetable");
        for number in 1..=self.lists.len() {
            let _ = write!(
                out,
                "{{\\listoverride\\listid{number}\\listoverridecount0\\ls{number}}}"
            );
        }
        out.push_str("}\n");
    }
}

impl List {
    fn start(&self, depth: usize, rule: &ListLevel) -> u32 {
        self.restart
            .filter(|(level, _)| usize::from(*level) == depth)
            .map_or(rule.start, |(_, value)| value)
    }
}

fn level(rule: &ListLevel, start: u32, out: &mut String) {
    let code = match rule.marker {
        Marker::Bullet => 23,
        Marker::Number(NumberFormat::Decimal) => 0,
        Marker::Number(NumberFormat::UpperRoman) => 1,
        Marker::Number(NumberFormat::LowerRoman) => 2,
        Marker::Number(NumberFormat::UpperLetter) => 3,
        Marker::Number(NumberFormat::LowerLetter) => 4,
    };
    let follow = match rule.suffix {
        ListSuffix::Tab => 0,
        ListSuffix::Space => 1,
        ListSuffix::Nothing => 2,
    };
    let _ = write!(
        out,
        "{{\\listlevel\\levelnfc{code}\\levelnfcn{code}\\levelstartat{start}\\levelfollow{follow}{{\\leveltext"
    );
    let (mut text, mut places, mut length) = (String::new(), String::new(), 0u8);
    let mut chars = rule.pattern.chars().peekable();
    while let Some(c) = chars.next() {
        if length == u8::MAX {
            break;
        }
        let number = chars.peek().and_then(|c| c.to_digit(10));
        if c == '%'
            && let Some(number @ 1..=9) = number
        {
            chars.next();
            length += 1;
            let _ = write!(text, "\\'{:02x}", number - 1);
            let _ = write!(places, "\\'{length:02x}");
        } else if !c.is_control() {
            length = length.saturating_add(c.len_utf16() as u8);
            escape(c.encode_utf8(&mut [0; 4]), &mut text);
        }
    }
    let _ = write!(
        out,
        "\\'{length:02x}{text};}}{{\\levelnumbers{places};}}\\fi{}\\li{}}}",
        rule.first_line, rule.indent
    );
}
