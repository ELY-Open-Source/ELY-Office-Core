use std::collections::BTreeMap;

use super::{BoxDesign, ModelError, ResolvedBox, ResolvedParagraph};
use crate::ListLevel;

/// What a paragraph of a list shows before its text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListMark {
    /// The next number of its list.
    #[default]
    Next,
    Number(u32),
    Nothing,
}

/// Counts as Microsoft PowerPoint 16.0.20625 does. A paragraph goes on with the last one of its level
/// if both have the same kind of number and the same start. Deeper paragraphs in between do not matter,
/// and an empty one shows nothing and does not count.
pub(super) fn count(
    paragraphs: &mut [ResolvedParagraph],
    design: Option<&BoxDesign>,
) -> Result<(), ModelError> {
    // The lines after a break belong to the paragraph before them.
    let continues = |key: u32| design.is_some_and(|design| design.soft_breaks.contains(&key));
    type Run = (ListLevel, u32, u32);
    let mut runs: [Option<Run>; 9] = Default::default();
    for (key, paragraph) in (0..).zip(paragraphs) {
        if continues(key) {
            continue;
        }
        let level = usize::from(paragraph.level).min(runs.len() - 1);
        let list = paragraph.flow.numbering.as_ref();
        if list.is_some() && paragraph.bytes.is_empty() && !continues(key + 1) {
            paragraph.mark = ListMark::Nothing;
            continue;
        }
        runs[level + 1..].fill(None);
        let Some(rule) = list.and_then(|list| list.levels.get(usize::from(list.level))) else {
            runs[level] = None;
            continue;
        };
        let start = list.and_then(|list| list.restart).unwrap_or(rule.start);
        let number = match &runs[level] {
            Some((last, first, number))
                if (last.marker, &last.pattern, *first) == (rule.marker, &rule.pattern, start) =>
            {
                number.checked_add(1).ok_or(ModelError::ResourceLimit)?
            }
            _ => start,
        };
        paragraph.mark = ListMark::Number(number);
        runs[level] = Some((rule.clone(), start, number));
    }
    Ok(())
}

impl ResolvedParagraph {
    /// The color of the number or bullet: that of its list, or that of the first run.
    pub fn mark_color(&self) -> Option<[u8; 3]> {
        let list = self.flow.numbering.as_ref();
        let level = list.and_then(|list| list.levels.get(usize::from(list.level)));
        level
            .and_then(|level| level.format.color_rgb)
            .or(self.lead.as_ref().and_then(|first| first.color_rgb))
            .or(self.format.color_rgb)
    }
}

impl ResolvedBox {
    /// The number or bullet of each paragraph.
    pub fn list_labels(&self, budget: &mut usize) -> Result<Vec<String>, ModelError> {
        let mut counters = BTreeMap::new();
        let labels = self.paragraphs.iter().map(|paragraph| {
            let Some(list) = &paragraph.flow.numbering else {
                return Ok(String::new());
            };
            let counts = counters.entry((&list.instance, &list.levels)).or_default();
            match paragraph.mark {
                ListMark::Nothing => Ok(String::new()),
                ListMark::Next => list.next_label(counts, budget),
                ListMark::Number(number) => {
                    let mut list = list.clone();
                    list.restart = Some(number);
                    list.next_label(counts, budget)
                }
            }
        });
        labels.collect()
    }
}
