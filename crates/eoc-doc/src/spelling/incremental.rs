use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;

use eoc_model::{ModelError, Object, ObjectId, Snapshot, Version, tasks};

use super::{
    Spelling, SpellingError, SpellingIssue, SpellingLanguage, SpellingReport, SpellingSpan,
    languages, words,
};

/// Issues and rechecked paragraph IDs follow document order at this exact version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpellingRefresh {
    pub version: Version,
    pub report: SpellingReport,
    pub rechecked: Vec<ObjectId>,
}

#[derive(Default)]
pub struct SpellingCache {
    last: Option<Checked>,
}

struct Checked {
    snapshot: Snapshot,
    default: SpellingLanguage,
    spans: BTreeMap<ObjectId, Vec<SpellingSpan>>,
    paragraphs: BTreeMap<ObjectId, Paragraph>,
    stamps: BTreeMap<SpellingLanguage, (u64, u64, u64)>,
    once: HashSet<SpellingIssue>,
    output: SpellingRefresh,
}

struct Paragraph {
    selected: Vec<SpellingLanguage>,
    starts: Vec<(usize, SpellingLanguage)>,
    issues: Range<usize>,
}

// A dictionary can accept a whole compound or check its parts at their own first letters.
fn starts(
    text: &str,
    default: SpellingLanguage,
    spans: &[SpellingSpan],
) -> Vec<(usize, SpellingLanguage)> {
    let mut result = Vec::new();
    let mut spans = spans.iter().peekable();
    for bytes in words::ranges(text) {
        for part in words::parts(&text[bytes.clone()]) {
            let at = bytes.start + part.start;
            while spans.next_if(|s| s.bytes.end <= at).is_some() {}
            let language = spans
                .peek()
                .filter(|s| s.bytes.start <= at)
                .map_or(default, |s| s.language);
            if result
                .last()
                .is_none_or(|&(_, previous)| previous != language)
            {
                result.push((at, language));
            }
            if spans.peek().is_none() {
                return result;
            }
        }
    }
    result
}

fn ranges(spans: &BTreeMap<ObjectId, Vec<SpellingSpan>>, id: ObjectId) -> &[SpellingSpan] {
    spans.get(&id).map_or(&[], Vec::as_slice)
}

impl SpellingCache {
    /// Last successful refresh. On error the report and all reusable inputs remain intact.
    pub fn current(&self) -> Option<&SpellingRefresh> {
        self.last.as_ref().map(|checked| &checked.output)
    }

    /// Check all final-text paragraphs of the body and its cells and reject overrides that no longer address a paragraph.
    pub fn refresh(
        &mut self,
        engine: &Spelling,
        snapshot: &Snapshot,
        default: SpellingLanguage,
        spans: &BTreeMap<ObjectId, Vec<SpellingSpan>>,
    ) -> Result<&SpellingRefresh, SpellingError> {
        let model = snapshot.model();
        model.check_complete()?;
        let version = snapshot.version();
        let available = engine.available();
        let once: HashSet<_> = engine
            .once
            .iter()
            .filter(|issue| issue.version == version)
            .cloned()
            .collect();
        if let Some(old) = &mut self.last
            && old.output.version == version
            && old.default == default
            && old.spans == *spans
            && old.output.report.available == available
            && old.once == once
            && old
                .stamps
                .iter()
                .all(|(&language, &stamp)| engine.stamp(language, version.document) == stamp)
        {
            old.output.rechecked.clear();
            return Ok(self.current().unwrap());
        }

        for &id in spans.keys() {
            if !matches!(model.object(id)?, Object::Paragraph(_)) {
                return Err(ModelError::InvalidLocation.into());
            }
        }
        let previous = self
            .last
            .as_ref()
            .filter(|old| old.output.version.document == version.document);
        let mut once_changed = BTreeSet::new();
        if let Some(old) = previous {
            once_changed.extend(
                old.once
                    .symmetric_difference(&once)
                    .map(|issue| issue.paragraph),
            );
        }
        let mut stamps = BTreeMap::new();
        let mut paragraphs = BTreeMap::new();
        let mut issues = Vec::new();
        let mut missing = BTreeSet::new();
        let mut rechecked = Vec::new();
        for id in model.walk_text() {
            tasks::checkpoint()?;
            let Object::Paragraph(text) = model.object(id)? else {
                continue;
            };
            let old = if let Some(last) = previous
                && let Some(prior) = last.paragraphs.get(&id)
                && let Object::Paragraph(before) = last.snapshot.model().object(id)?
                && (std::ptr::eq(before, text) || before == text)
            {
                Some((last, prior))
            } else {
                None
            };
            let overrides = ranges(spans, id);
            let unchanged = old.filter(|(last, _)| ranges(&last.spans, id) == overrides);
            let (selected, starts) = if let Some((last, prior)) = unchanged
                && (last.default == default
                    || !overrides.is_empty()
                        && overrides.iter().map(|span| span.bytes.len()).sum::<usize>()
                            == text.len())
            {
                (prior.selected.clone(), prior.starts.clone())
            } else if let Some((_, prior)) = unchanged
                && overrides.is_empty()
            {
                let first = prior.starts.first().map(|&(at, _)| (at, default));
                (vec![default], first.into_iter().collect())
            } else {
                let selected = languages(text, default, overrides)?;
                (
                    selected.into_iter().collect(),
                    starts(text, default, overrides),
                )
            };
            missing.extend(
                selected
                    .iter()
                    .copied()
                    .filter(|language| !available.contains(language)),
            );
            let mut changed = false;
            for &(_, language) in &starts {
                let stamp = *stamps
                    .entry(language)
                    .or_insert_with(|| engine.stamp(language, version.document));
                if previous
                    .and_then(|last| last.stamps.get(&language))
                    .copied()
                    != Some(stamp)
                {
                    changed = true;
                }
            }
            let start = issues.len();
            if let Some((last, prior)) = old
                && prior.starts == starts
                && !changed
                && !once_changed.contains(&id)
            {
                for cached in &last.output.report.issues[prior.issues.clone()] {
                    issues.push(SpellingIssue {
                        version,
                        ..cached.clone()
                    });
                }
            } else {
                let report = engine.check(snapshot, id, default, overrides)?;
                issues.extend(report.issues);
                rechecked.push(id);
            }
            paragraphs.insert(
                id,
                Paragraph {
                    selected,
                    starts,
                    issues: start..issues.len(),
                },
            );
        }
        let report = SpellingReport {
            issues,
            missing: missing.into_iter().collect(),
            available,
        };
        let checked = self.last.insert(Checked {
            snapshot: snapshot.clone(),
            default,
            spans: spans.clone(),
            paragraphs,
            stamps,
            once,
            output: SpellingRefresh {
                version,
                report,
                rechecked,
            },
        });
        Ok(&checked.output)
    }
}
