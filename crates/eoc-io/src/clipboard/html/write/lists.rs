//! The lists of a fragment as Word states them. Word ignores the counter styles of CSS and needs these to count alike.

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Arc;

use eoc_model::{ListLevel, ListSuffix, Marker, Numbering};

use super::super::super::lists::word_name;
use super::points;

#[derive(Default)]
pub(super) struct WordLists {
    /// The latest list of each instance, by its number.
    known: HashMap<String, (usize, Arc<[ListLevel]>)>,
    count: usize,
    rules: String,
}

impl WordLists {
    /// What the style of an item says about its list. An item that restarts begins a list of its own.
    pub(super) fn item(&mut self, numbering: &Numbering) -> String {
        let known = self.known.get(&numbering.instance);
        let known =
            known.filter(|(_, levels)| numbering.restart.is_none() && *levels == numbering.levels);
        let number = match known {
            Some((number, _)) => *number,
            None => self.define(numbering),
        };
        let level = numbering.level + 1;
        format!("mso-list:l{number} level{level} lfo{};", number + 1)
    }

    fn define(&mut self, numbering: &Numbering) -> usize {
        let number = self.count;
        self.count += 1;
        let _ = write!(
            self.rules,
            "@list l{number}\n\t{{mso-list-id:{};}}\n",
            number + 1
        );
        for (depth, level) in numbering.levels.iter().enumerate() {
            let restart = numbering.restart;
            let start = restart.filter(|_| depth == usize::from(numbering.level));
            let start = start.unwrap_or(level.start);
            self.level(number, depth + 1, level, start);
        }
        let levels = Arc::clone(&numbering.levels);
        self.known
            .insert(numbering.instance.clone(), (number, levels));
        number
    }

    fn level(&mut self, list: usize, level: usize, rule: &ListLevel, start: u32) {
        let out = &mut self.rules;
        let _ = write!(out, "@list l{list}:level{level}\n\t{{");
        let name = match rule.marker {
            Marker::Bullet => Some("bullet"),
            Marker::Number(format) => word_name(format),
        };
        if let Some(name) = name {
            let _ = write!(out, "mso-level-number-format:{name};");
        }
        if start != 1 {
            let _ = write!(out, "mso-level-start-at:{start};");
        }
        match rule.suffix {
            ListSuffix::Tab => {}
            ListSuffix::Space => out.push_str("mso-level-suffix:space;"),
            ListSuffix::Nothing => out.push_str("mso-level-suffix:none;"),
        }
        out.push_str("mso-level-text:\"");
        pattern(&rule.pattern, out);
        let [indent, first] =
            [rule.indent, rule.first_line].map(|value| points(value.unwrap_or_default().into()));
        let _ = writeln!(out, "\";margin-left:{indent};text-indent:{first};}}");
    }

    /// The style sheet, or nothing without lists.
    pub(super) fn sheet(&self) -> String {
        if self.rules.is_empty() {
            return String::new();
        }
        format!("<style>\n<!--\n{}-->\n</style>", self.rules)
    }
}

/// A mark as Word writes it, with four digits for what could end the string or the style sheet.
fn pattern(text: &str, out: &mut String) {
    for c in text.chars() {
        let _ = match c {
            '%' | ' ' => write!(out, "{c}"),
            c if c.is_ascii_alphanumeric() => write!(out, "{c}"),
            '<' | '>' | '"' | '&' | '\\' | '\u{80}'..='\u{ffff}' => {
                write!(out, "\\{:04X}", u32::from(c))
            }
            c if c.is_control() => Ok(()),
            c if c.is_ascii() => write!(out, "\\{c}"),
            c => write!(out, "{c}"),
        };
    }
}
