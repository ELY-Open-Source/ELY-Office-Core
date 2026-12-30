//! In-memory English spelling for one final-text paragraph at a time.
mod suggest;
mod words;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;

use eoc_model::{DocumentId, ModelError, Object, ObjectId, Snapshot, Version};
use unicode_segmentation::UnicodeSegmentation;

use words::{Word, Words};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SpellingLanguage {
    EnUs,
    EnGb,
    EnCa,
    EnAu,
    EnZa,
}

impl SpellingLanguage {
    pub fn tag(self) -> &'static str {
        match self {
            Self::EnUs => "en-US",
            Self::EnGb => "en-GB",
            Self::EnCa => "en-CA",
            Self::EnAu => "en-AU",
            Self::EnZa => "en-ZA",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        [Self::EnUs, Self::EnGb, Self::EnCa, Self::EnAu, Self::EnZa]
            .into_iter()
            .find(|language| language.tag().eq_ignore_ascii_case(tag))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpellingError {
    Model(ModelError),
    EmptyDictionary,
    InvalidEntry { line: usize },
    InvalidSpan { index: usize },
}

impl From<ModelError> for SpellingError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpellingSpan {
    /// Increasing, disjoint UTF-8 ranges aligned to complete graphemes.
    pub bytes: Range<usize>,
    pub language: SpellingLanguage,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SpellingIssue {
    pub version: Version,
    pub paragraph: ObjectId,
    pub bytes: Range<usize>,
    pub word: String,
    pub language: SpellingLanguage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpellingReport {
    pub issues: Vec<SpellingIssue>,
    pub missing: Vec<SpellingLanguage>,
    pub available: Vec<SpellingLanguage>,
}

#[derive(Default)]
pub struct Spelling {
    dictionaries: BTreeMap<SpellingLanguage, Words>,
    user: BTreeMap<SpellingLanguage, Words>,
    once: HashSet<SpellingIssue>,
    ignored: HashMap<(DocumentId, SpellingLanguage), BTreeSet<String>>,
}

impl Spelling {
    /// Replace one complete, caller-supplied UTF-8 list. Inflected forms are explicit entries.
    pub fn load(&mut self, language: SpellingLanguage, text: &str) -> Result<(), SpellingError> {
        let entries = Words::parse(text)?;
        self.dictionaries.insert(language, entries);
        Ok(())
    }

    pub fn available(&self) -> Vec<SpellingLanguage> {
        self.dictionaries.keys().copied().collect()
    }

    pub fn add_user_word(
        &mut self,
        language: SpellingLanguage,
        word: &str,
    ) -> Result<bool, SpellingError> {
        let word = Word::entry(word, 1)?;
        Ok(self.user.entry(language).or_default().insert(word))
    }

    pub fn remove_user_word(&mut self, language: SpellingLanguage, word: &str) -> bool {
        self.user
            .get_mut(&language)
            .is_some_and(|words| words.remove(word))
    }

    /// Export normalized single-word entries independently of the installed list.
    pub fn user_words(&self, language: SpellingLanguage) -> impl Iterator<Item = &str> {
        self.user
            .get(&language)
            .into_iter()
            .flat_map(Words::entries)
            .map(|word| word.spelling.as_str())
    }

    /// Ignore this exact token only in the checked snapshot.
    pub fn ignore_once(&mut self, issue: &SpellingIssue) {
        self.once.insert(issue.clone());
    }

    /// Ignore this spelling in the same document and language across edits.
    pub fn ignore_all(&mut self, issue: &SpellingIssue) {
        self.ignored
            .entry((issue.version.document, issue.language))
            .or_default()
            .insert(Word::new(&issue.word).folded);
    }

    pub fn clear_ignored(&mut self) {
        self.once.clear();
        self.ignored.clear();
    }

    /// Rank corrections only when requested for a particular selection.
    pub fn suggest(&self, issue: &SpellingIssue, limit: usize) -> Vec<String> {
        let Some(base) = self.dictionaries.get(&issue.language) else {
            return Vec::new();
        };
        let extra = self
            .user
            .get(&issue.language)
            .into_iter()
            .flat_map(Words::entries);
        suggest::rank(&issue.word, base.entries().chain(extra), limit)
    }

    /// The host supplies the paragraph's effective default. A word follows its first letter.
    pub fn check(
        &self,
        snapshot: &Snapshot,
        paragraph: ObjectId,
        default: SpellingLanguage,
        spans: &[SpellingSpan],
    ) -> Result<SpellingReport, SpellingError> {
        let Object::Paragraph(text) = snapshot.model().object(paragraph)? else {
            return Err(ModelError::InvalidLocation.into());
        };
        let missing = languages(text, default, spans)?
            .into_iter()
            .filter(|language| !self.dictionaries.contains_key(language))
            .collect();
        let version = snapshot.version();
        let mut issues = Vec::new();
        let mut spans = spans.iter().peekable();
        let mut language_at = |at| {
            while spans.next_if(|s| s.bytes.end <= at).is_some() {}
            spans
                .peek()
                .filter(|s| s.bytes.start <= at)
                .map_or(default, |s| s.language)
        };
        let known = |language, word: &str| {
            let Some(base) = self.dictionaries.get(&language) else {
                return false;
            };
            let token = Word::new(word);
            base.contains(&token)
                || self
                    .user
                    .get(&language)
                    .is_some_and(|list| list.contains(&token))
                || self
                    .ignored
                    .get(&(version.document, language))
                    .is_some_and(|list| list.contains(&token.folded))
        };
        for bytes in words::ranges(text) {
            let word = &text[bytes.clone()];
            if known(language_at(bytes.start), word) {
                continue;
            }
            for part in words::parts(word) {
                let language = language_at(bytes.start + part.start);
                let token = &word[part.clone()];
                if !self.dictionaries.contains_key(&language)
                    || token.len() != word.len() && known(language, token)
                {
                    continue;
                }
                let issue = SpellingIssue {
                    version,
                    paragraph,
                    bytes: bytes.start + part.start..bytes.start + part.end,
                    word: token.to_owned(),
                    language,
                };
                if !self.once.contains(&issue) {
                    issues.push(issue);
                }
            }
        }
        Ok(SpellingReport {
            issues,
            missing,
            available: self.available(),
        })
    }
}

fn languages(
    text: &str,
    default: SpellingLanguage,
    spans: &[SpellingSpan],
) -> Result<BTreeSet<SpellingLanguage>, SpellingError> {
    let mut selected = BTreeSet::new();
    let mut edges = text
        .grapheme_indices(true)
        .map(|(at, _)| at)
        .chain(std::iter::once(text.len()))
        .peekable();
    let mut previous = 0;
    for (index, span) in spans.iter().enumerate() {
        let bytes = &span.bytes;
        if bytes.is_empty() || bytes.start < previous {
            return Err(SpellingError::InvalidSpan { index });
        }
        for at in [bytes.start, bytes.end] {
            while edges.next_if(|&edge| edge < at).is_some() {}
            if edges.peek() != Some(&at) {
                return Err(SpellingError::InvalidSpan { index });
            }
        }
        if previous < bytes.start {
            selected.insert(default);
        }
        selected.insert(span.language);
        previous = bytes.end;
    }
    if spans.is_empty() || previous < text.len() {
        selected.insert(default);
    }
    Ok(selected)
}
