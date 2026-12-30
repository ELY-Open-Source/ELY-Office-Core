use std::collections::BTreeMap;
use std::sync::LazyLock;

use super::{Spelling, SpellingError, SpellingLanguage, Words};
use SpellingLanguage::*;

const REGIONS: [(SpellingLanguage, &[&str]); 5] = [
    (EnUs, &["en-US", "en-IL", "en-PH"]),
    (
        EnGb,
        &[
            "en-GB", "en-BS", "en-BZ", "en-GH", "en-IE", "en-IN", "en-JM", "en-NZ", "en-TT",
        ],
    ),
    (EnCa, &["en-CA"]),
    (EnAu, &["en-AU"]),
    (EnZa, &["en-ZA", "en-MW", "en-NA", "en-ZW"]),
];

impl SpellingLanguage {
    pub fn tag(self) -> &'static str {
        self.regions()[0]
    }

    pub fn regions(self) -> &'static [&'static str] {
        REGIONS[self as usize].1
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        let region = match tag.as_bytes() {
            [_, _, b'-', _, _] if tag[..2].eq_ignore_ascii_case("en") => &tag[3..],
            [_, _, b'-', _, _, _, _, b'-', _, _] if tag[..8].eq_ignore_ascii_case("en-Latn-") => {
                &tag[8..]
            }
            _ => return None,
        };
        REGIONS.into_iter().find_map(|(language, tags)| {
            tags.iter()
                .any(|t| t[3..].eq_ignore_ascii_case(region))
                .then_some(language)
        })
    }
}

pub(super) struct Bundle {
    common: Words,
    regional: BTreeMap<SpellingLanguage, Words>,
}

static ENGLISH: LazyLock<Result<Bundle, SpellingError>> = LazyLock::new(|| {
    Ok(Bundle {
        common: Words::packed(include_str!("../../resources/spelling/common.txt"))?,
        regional: BTreeMap::from([
            (
                EnUs,
                Words::packed(include_str!("../../resources/spelling/en-US.txt"))?,
            ),
            (
                EnGb,
                Words::packed(include_str!("../../resources/spelling/en-GB.txt"))?,
            ),
            (
                EnCa,
                Words::packed(include_str!("../../resources/spelling/en-CA.txt"))?,
            ),
            (
                EnAu,
                Words::packed(include_str!("../../resources/spelling/en-AU.txt"))?,
            ),
            (
                EnZa,
                Words::packed(include_str!("../../resources/spelling/en-ZA.txt"))?,
            ),
        ]),
    })
});

impl Spelling {
    pub fn bundled() -> Result<Self, SpellingError> {
        Ok(Self {
            bundled: Some(ENGLISH.as_ref().map_err(Clone::clone)?),
            ..Self::default()
        })
    }

    pub fn available(&self) -> Vec<SpellingLanguage> {
        REGIONS
            .into_iter()
            .map(|(lang, _)| lang)
            .filter(|&lang| self.lists(lang).is_some())
            .collect()
    }

    pub(super) fn lists(&self, language: SpellingLanguage) -> Option<(&Words, Option<&Words>)> {
        if let Some((_, entries)) = self.dictionaries.get(&language) {
            return Some((entries, None));
        }
        let bundle = self.bundled?;
        Some((&bundle.common, Some(bundle.regional.get(&language)?)))
    }

    /// Remove a local override without altering the bundled list or the user's words.
    pub fn unload(&mut self, language: SpellingLanguage) -> bool {
        self.dictionaries.remove(&language).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_only_qualifies_a_known_latin_region() {
        for (language, tags) in REGIONS {
            for tag in tags {
                let qualified = format!("en-Latn-{}", &tag[3..]);
                assert_eq!(SpellingLanguage::from_tag(&qualified), Some(language));
            }
        }
        for unsupported in [
            "en",
            "en-USX",
            "en-Arab-IN",
            "en-GB-oxendict",
            "fr-CA",
            "en-DE",
            "en-中",
        ] {
            assert_eq!(SpellingLanguage::from_tag(unsupported), None);
        }
    }
}
