use super::{BoxFont, BoxParagraph, Format, Range, SlideFonts, TextFormat, ThemeFont, append};
use unicode_script::{Script, ScriptExtension, UnicodeScript};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy)]
pub(super) struct Faces<'a> {
    fonts: &'a SlideFonts,
    pub slot: Option<ThemeFont>,
    east_asian: Option<&'a BoxFont>,
    complex: Option<&'a BoxFont>,
}

fn ideographs(language: Option<&str>) -> &'static str {
    let Some(tag) = language else { return "Hani" };
    let mut parts = tag.split('-');
    let primary = parts.next().unwrap_or_default();
    if primary.eq_ignore_ascii_case("ja") {
        return "Jpan";
    }
    if primary.eq_ignore_ascii_case("ko") {
        return "Hang";
    }
    for part in parts {
        if part.eq_ignore_ascii_case("Hans") {
            return "Hans";
        }
        if part.eq_ignore_ascii_case("Hant")
            || part.eq_ignore_ascii_case("HK")
            || part.eq_ignore_ascii_case("TW")
            || part.eq_ignore_ascii_case("MO")
        {
            return "Hant";
        }
    }
    if primary.eq_ignore_ascii_case("zh") {
        "Hans"
    } else {
        "Hani"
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
            east_asian: None,
            complex: None,
        }
    }

    pub fn explicit(&mut self) {
        *self = Self::new(self.fonts, None);
    }

    pub fn inherit(&mut self, p: &'a BoxParagraph) {
        if let Some(slot) = p.theme_font {
            self.slot = Some(slot);
        } else if p.format.font_family.is_some() {
            self.slot = None;
        }
        self.overlay(&p.east_asian, &p.complex);
    }

    pub fn overlay(&mut self, asian: &'a Option<BoxFont>, complex: &'a Option<BoxFont>) {
        self.east_asian = asian.as_ref().or(self.east_asian);
        self.complex = complex.as_ref().or(self.complex);
    }

    fn face(&self, script: Script, han: &str) -> Option<&'a str> {
        let tag = script.as_iso15924_tag().to_be_bytes();
        let tag = std::str::from_utf8(&tag).ok()?;
        let (key, family, binding) = match tag {
            "Hani" => (han, "ea", self.east_asian),
            "Hira" | "Kana" => ("Jpan", "ea", self.east_asian),
            "Bopo" => ("Hant", "ea", self.east_asian),
            "Hang" | "Yiii" => (tag, "ea", self.east_asian),
            "Arab" | "Hebr" | "Syrc" | "Thaa" | "Nkoo" | "Adlm" | "Mong" | "Deva" | "Beng"
            | "Guru" | "Gujr" | "Orya" | "Taml" | "Telu" | "Knda" | "Mlym" | "Sinh" | "Thai"
            | "Laoo" | "Tibt" | "Mymr" | "Khmr" | "Ethi" => (tag, "cs", self.complex),
            "Latn" | "Zyyy" | "Zinh" | "Zzzz" => return None,
            _ => return self.fonts.get(self.slot?, tag),
        };
        let slot = match binding {
            Some(BoxFont::Named(name)) => return Some(name.as_str()),
            Some(BoxFont::Theme(slot)) => *slot,
            None => self.slot?,
        };
        self.fonts
            .get(slot, family)
            .or_else(|| self.fonts.get(slot, key))
            .or_else(|| {
                (key == "Hang")
                    .then(|| self.fonts.get(slot, "Kore"))
                    .flatten()
            })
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
            && (self.slot.is_none() || self.fonts.major.is_empty() && self.fonts.minor.is_empty())
        {
            append(result, range, base);
            return;
        }
        let mut start = range.start;
        let mut previous = Script::Common;
        let mut active = None;
        let han = ideographs(base.language.as_deref());
        let mut emit = |bytes: Range<usize>, name: Option<&str>| {
            if let Some(name) = name {
                let mut effective = base.clone();
                effective.font_family = Some(name.to_owned());
                append(result, bytes, &effective);
            } else {
                append(result, bytes, base);
            }
        };
        for (offset, cluster) in text.grapheme_indices(true) {
            let current = script(cluster, previous);
            if previous == current {
                continue;
            }
            previous = current;
            let next = self.face(current, han);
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
