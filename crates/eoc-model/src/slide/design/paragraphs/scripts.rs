use super::{
    BoxDesign, BoxFont, BoxParagraph, Format, Range, SlideFonts, TextFormat, ThemeFont, append,
};
use unicode_script::{Script, ScriptExtension, UnicodeScript};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy)]
pub(super) struct Faces<'a> {
    fonts: &'a SlideFonts,
    pub slot: Option<ThemeFont>,
    /// The fonts of the theme for the other scripts, which a named Latin font leaves as they are.
    others: Option<ThemeFont>,
    east_asian: Option<&'a BoxFont>,
    complex: Option<&'a BoxFont>,
}

/// The scripts that PowerPoint 16.0.20625 looks up in the font lists of the theme for a run. Its languages
/// decide, not its letters. An East Asian one can stand in `altLang` as well.
#[derive(Clone, Copy, Default)]
struct Keys {
    east_asian: Option<&'static str>,
    complex: Option<&'static str>,
}

impl Keys {
    fn new(format: &Format) -> Self {
        let language = format.language.as_deref().unwrap_or_default();
        let other = format.alt_language.as_deref().unwrap_or_default();
        Self {
            east_asian: east_asian(language).or_else(|| east_asian(other)),
            complex: complex(language),
        }
    }
}

fn east_asian(language: &str) -> Option<&'static str> {
    let tag = language.to_ascii_lowercase();
    let mut parts = tag.split('-');
    match parts.next()? {
        "ja" => Some("Jpan"),
        "ko" => Some("Hang"),
        "zh" => {
            let traditional = |part: &str| matches!(part, "hant" | "tw" | "hk" | "mo");
            let written = parts.find(|part| *part == "hans" || traditional(part));
            Some(if written.is_some_and(traditional) {
                "Hant"
            } else {
                "Hans"
            })
        }
        _ => None,
    }
}

fn complex(language: &str) -> Option<&'static str> {
    let tag = language.to_ascii_lowercase();
    Some(match tag.split('-').next()? {
        "ar" | "fa" | "ps" | "sd" | "ur" => "Arab",
        "ug" => "Uigh",
        "he" | "yi" => "Hebr",
        "th" => "Thai",
        "hi" | "mr" | "ne" | "sa" | "kok" => "Deva",
        "bn" | "as" => "Beng",
        "pa" => "Guru",
        "gu" => "Gujr",
        "or" => "Orya",
        "ta" => "Taml",
        "te" => "Telu",
        "kn" => "Knda",
        "ml" => "Mlym",
        "si" => "Sinh",
        "lo" => "Laoo",
        "bo" => "Tibt",
        "my" => "Mymr",
        "km" => "Khmr",
        "am" | "ti" => "Ethi",
        "syr" => "Syrc",
        "dv" => "Thaa",
        _ => return None,
    })
}

/// The font of a run, beside the Latin one, that the letters of a script take.
#[derive(Clone, Copy, PartialEq)]
enum Slot {
    EastAsian,
    Complex,
}

fn slot(script: Script) -> Option<Slot> {
    match &script.as_iso15924_tag().to_be_bytes() {
        b"Hani" | b"Hira" | b"Kana" | b"Bopo" | b"Hang" | b"Yiii" => Some(Slot::EastAsian),
        b"Arab" | b"Hebr" | b"Syrc" | b"Thaa" | b"Nkoo" | b"Adlm" | b"Mong" | b"Deva" | b"Beng"
        | b"Guru" | b"Gujr" | b"Orya" | b"Taml" | b"Telu" | b"Knda" | b"Mlym" | b"Sinh"
        | b"Thai" | b"Laoo" | b"Tibt" | b"Mymr" | b"Khmr" | b"Ethi" => Some(Slot::Complex),
        _ => None,
    }
}

/// The scripts of the clusters of a run with their offsets.
fn scripts(text: &str, keys: Keys) -> impl Iterator<Item = (usize, Script)> {
    let mut previous = Script::Common;
    text.grapheme_indices(true).map(move |(offset, cluster)| {
        previous = match cluster.as_bytes() {
            // Digits of a run in such a language belong to its complex font, all others to the Latin one.
            [b'0'..=b'9'] if keys.complex.is_some() => Script::Arabic,
            [b'0'..=b'9'] => Script::Latin,
            _ => script(cluster, previous),
        };
        (offset, previous)
    })
}

/// Names the font of each run for its East Asian and complex letters as well, so that they keep the one they
/// are shown in. `kinds` says for which of the two.
pub(in crate::slide) fn keep_shown(
    design: &mut BoxDesign,
    text: &str,
    runs: &[TextFormat],
    kinds: [bool; 2],
) {
    for run in runs {
        let (Some(family), Some(part)) = (&run.format.font_family, text.get(run.bytes.clone()))
        else {
            continue;
        };
        let mut found = [false; 2];
        for (_, script) in scripts(part, Keys::new(&run.format)) {
            if let Some(slot) = slot(script) {
                found[usize::from(slot == Slot::Complex)] = true;
            }
        }
        found = [found[0] && kinds[0], found[1] && kinds[1]];
        if found.contains(&true) {
            let named = found.map(|found| found.then(|| BoxFont::Named(family.clone())));
            design.name_fonts(&run.bytes, &named);
        }
    }
}

fn script(cluster: &str, previous: Script) -> Script {
    let specific = cluster
        .chars()
        .map(|c| c.script())
        .find(|s| !matches!(s, Script::Common | Script::Unknown | Script::Inherited));
    if let Some(script) = specific {
        return script;
    }
    // PowerPoint draws blanks, digits and ASCII punctuation between ideographs in the Latin face.
    if cluster.is_ascii()
        && matches!(
            previous,
            Script::Han
                | Script::Hiragana
                | Script::Katakana
                | Script::Bopomofo
                | Script::Hangul
                | Script::Yi
        )
    {
        return Script::Latin;
    }
    let scripts = ScriptExtension::for_str(cluster);
    if previous != Script::Common && scripts.contains_script(previous) {
        return previous;
    }
    if !cluster.is_ascii()
        && scripts.contains_script(Script::Han)
        && !scripts.contains_script(Script::Latin)
    {
        return Script::Han;
    }
    Script::Common
}

impl<'a> Faces<'a> {
    pub fn new(fonts: &'a SlideFonts, slot: Option<ThemeFont>) -> Self {
        Self {
            fonts,
            slot,
            others: slot,
            east_asian: None,
            complex: None,
        }
    }

    pub fn explicit(&mut self) {
        self.slot = None;
    }

    pub fn inherit(&mut self, p: &'a BoxParagraph) {
        if let Some(slot) = p.theme_font {
            (self.slot, self.others) = (Some(slot), Some(slot));
        } else if p.format.font_family.is_some() {
            self.slot = None;
        }
        self.overlay(&p.east_asian, &p.complex);
    }

    pub fn overlay(&mut self, asian: &'a Option<BoxFont>, complex: &'a Option<BoxFont>) {
        self.east_asian = asian.as_ref().or(self.east_asian);
        self.complex = complex.as_ref().or(self.complex);
    }

    fn face(&self, script: Script, keys: Keys) -> Option<&'a str> {
        let (key, family, binding) = match slot(script) {
            Some(Slot::EastAsian) => (keys.east_asian, "ea", self.east_asian),
            Some(Slot::Complex) => (keys.complex, "cs", self.complex),
            None => {
                let tag = script.as_iso15924_tag().to_be_bytes();
                let listed = !matches!(&tag, b"Latn" | b"Zyyy" | b"Zinh" | b"Zzzz");
                let tag = std::str::from_utf8(&tag).ok().filter(|_| listed)?;
                return self.fonts.get(self.slot?, tag);
            }
        };
        let slot = match binding {
            Some(BoxFont::Named(name)) => return Some(name.as_str()),
            Some(BoxFont::Theme(slot)) => *slot,
            None => self.others?,
        };
        let listed = |key| self.fonts.get(slot, key);
        listed(family)
            .or_else(|| listed(key?))
            .or_else(|| (key == Some("Hang")).then(|| listed("Kore")).flatten())
            // PowerPoint takes this font where the theme has none for the language, beside any Latin font.
            .or((family == "cs").then_some("Arial"))
    }

    pub fn append(
        self,
        result: &mut Vec<TextFormat>,
        range: Range<usize>,
        text: &str,
        base: &Format,
    ) {
        if self.east_asian.is_none()
            && self.complex.is_none()
            && (self.others.is_none() || self.fonts.major.is_empty() && self.fonts.minor.is_empty())
        {
            append(result, range, base);
            return;
        }
        let mut start = range.start;
        let mut previous = Script::Common;
        let mut active = None;
        let keys = Keys::new(base);
        let mut emit = |bytes: Range<usize>, name: Option<&str>| {
            if let Some(name) = name {
                let mut effective = base.clone();
                effective.font_family = Some(name.to_owned());
                append(result, bytes, &effective);
            } else {
                append(result, bytes, base);
            }
        };
        for (offset, current) in scripts(text, keys) {
            if previous == current {
                continue;
            }
            previous = current;
            let next = self.face(current, keys);
            if next != active {
                let at = range.start + offset;
                if start != at {
                    emit(start..at, active);
                }
                start = at;
                active = next;
            }
        }
        emit(start..range.end, active);
    }
}
