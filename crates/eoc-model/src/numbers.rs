//! Number formats of lists, pages and notes. tests/word/numbers/labels.txt holds what Word writes for them.

use crate::ModelError;

macro_rules! formats {
    ($($name:ident $word:literal,)*) => {
        /// The formats of ECMA-376-1 17.18.59 that have a rule here.
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
        pub enum NumberFormat {
            #[default]
            $($name,)*
        }

        impl NumberFormat {
            pub const ALL: &[Self] = &[$(Self::$name),*];

            /// Its name in WordprocessingML.
            pub fn word(self) -> &'static str {
                match self {
                    $(Self::$name => $word,)*
                }
            }

            pub fn from_word(name: &str) -> Option<Self> {
                match name {
                    $($word => Some(Self::$name),)*
                    _ => None,
                }
            }
        }
    };
}

formats! {
    Decimal "decimal",
    UpperRoman "upperRoman",
    LowerRoman "lowerRoman",
    UpperLetter "upperLetter",
    LowerLetter "lowerLetter",
    Ordinal "ordinal",
    CardinalText "cardinalText",
    OrdinalText "ordinalText",
    Hex "hex",
    DecimalZero "decimalZero",
    NumberInDash "numberInDash",
    FullWidth "decimalFullWidth",
    FullWidthOther "decimalFullWidth2",
    HalfWidth "decimalHalfWidth",
    Circled "decimalEnclosedCircle",
    CircledChinese "decimalEnclosedCircleChinese",
    FullStop "decimalEnclosedFullstop",
    Parenthesis "decimalEnclosedParen",
    IdeographParenthesis "ideographEnclosedCircle",
    ChineseCounting "chineseCounting",
    ChineseCountingThousand "chineseCountingThousand",
    ChineseLegal "chineseLegalSimplified",
    TaiwaneseCounting "taiwaneseCounting",
    TaiwaneseCountingThousand "taiwaneseCountingThousand",
    TaiwaneseDigital "taiwaneseDigital",
    TraditionalLegal "ideographLegalTraditional",
    IdeographDigital "ideographDigital",
    HeavenlyStem "ideographTraditional",
    EarthlyBranch "ideographZodiac",
    StemBranch "ideographZodiacTraditional",
    JapaneseCounting "japaneseCounting",
    JapaneseLegal "japaneseLegal",
    Aiueo "aiueo",
    AiueoFullWidth "aiueoFullWidth",
    Iroha "iroha",
    IrohaFullWidth "irohaFullWidth",
    KoreanDigital "koreanDigital",
    KoreanDigitalHanja "koreanDigital2",
    KoreanCounting "koreanCounting",
    KoreanLegal "koreanLegal",
    Ganada "ganada",
    Chosung "chosung",
    ThaiNumbers "thaiNumbers",
    HindiNumbers "hindiNumbers",
}

const AIUEO: &str =
    "アイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワヲン";
const AIUEO_HALF: &str = "ｱｲｳｴｵｶｷｸｹｺｻｼｽｾｿﾀﾁﾂﾃﾄﾅﾆﾇﾈﾉﾊﾋﾌﾍﾎﾏﾐﾑﾒﾓﾔﾕﾖﾗﾘﾙﾚﾛﾜｦﾝ";
const IROHA: &str = "イロハニホヘトチリヌルヲワカヨタレソツネナラムウヰノオクヤマケフコエテアサキユメミシヱヒモセスン";
const IROHA_HALF: &str = "ｲﾛﾊﾆﾎﾍﾄﾁﾘﾇﾙｦﾜｶﾖﾀﾚｿﾂﾈﾅﾗﾑｳヰﾉｵｸﾔﾏｹﾌｺｴﾃｱｻｷﾕﾒﾐｼヱﾋﾓｾｽﾝ";
const STEMS: &str = "甲乙丙丁戊己庚辛壬癸";
/// The eleventh is U+620D in Word, not the usual U+620C.
const BRANCHES: &str = "子丑寅卯辰巳午未申酉戍亥";

const ONES: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 10] = [
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];

/// Words from thousands to ones, as Word writes them for numbers below one million.
fn words(value: u32, ordinal: bool) -> String {
    let mut out = String::new();
    let mut add = |word: &str, join: char| {
        if !out.is_empty() {
            out.push(join);
        }
        out.push_str(word);
    };
    fn below(value: u32, add: &mut dyn FnMut(&str, char)) {
        if value >= 100 {
            add(ONES[(value / 100) as usize], ' ');
            add("hundred", ' ');
        }
        let rest = value % 100;
        if rest >= 20 {
            add(TENS[(rest / 10) as usize], ' ');
            if !rest.is_multiple_of(10) {
                add(ONES[(rest % 10) as usize], '-');
            }
        } else if rest > 0 {
            add(ONES[rest as usize], ' ');
        }
    }
    if value == 0 {
        add(ONES[0], ' ');
    }
    if value >= 1000 {
        below(value / 1000, &mut add);
        add("thousand", ' ');
    }
    below(value % 1000, &mut add);
    if ordinal {
        let at = out.rfind([' ', '-']).map_or(0, |i| i + 1);
        let last = match &out[at..] {
            "one" => "first".to_owned(),
            "two" => "second".to_owned(),
            "three" => "third".to_owned(),
            "five" => "fifth".to_owned(),
            "eight" => "eighth".to_owned(),
            "nine" => "ninth".to_owned(),
            "twelve" => "twelfth".to_owned(),
            word => match word.strip_suffix('y') {
                Some(stem) => format!("{stem}ieth"),
                None => format!("{word}th"),
            },
        };
        out.replace_range(at.., &last);
    }
    out[..1].make_ascii_uppercase();
    out
}

fn digits(value: u32, glyphs: &str) -> String {
    let glyphs: Vec<char> = glyphs.chars().collect();
    let digit = |b: u8| glyphs[usize::from(b - b'0')];
    value.to_string().bytes().map(digit).collect()
}

fn cycle(value: u32, glyphs: &str) -> String {
    let count = glyphs.chars().count();
    let at = (value as usize - 1) % count;
    glyphs.chars().skip(at).take(1).collect()
}

fn shifted(first: char, value: u32, last: u32) -> String {
    match char::from_u32(first as u32 + value - 1) {
        Some(c) if (1..=last).contains(&value) => c.into(),
        _ => value.to_string(),
    }
}

struct Counting {
    /// Zero to nine.
    digits: &'static str,
    /// Ten, hundred, thousand, ten thousand.
    units: &'static str,
    /// Stands for digits left out between others.
    gap: bool,
    one: One,
}

/// Where a one is written before its unit.
#[derive(PartialEq)]
enum One {
    Always,
    /// Not at the start of 10 to 19.
    Teens,
    /// Before ten thousand, and before a thousand that follows it.
    Myriad,
    /// Only before a thousand that follows ten thousand.
    Inner,
}

impl Counting {
    fn write(&self, value: u32) -> Option<String> {
        if value >= 100_000_000 {
            return None;
        }
        let digits: Vec<char> = self.digits.chars().collect();
        let units: Vec<char> = self.units.chars().collect();
        if value == 0 {
            return Some(digits[0].into());
        }
        let mut out = String::new();
        let mut skipped = false;
        for (group, high) in [(value / 10_000, true), (value % 10_000, false)] {
            if high && group == 1 && self.one == One::Inner {
                out.push(units[3]);
                continue;
            }
            for (place, size) in [(3, 1000), (2, 100), (1, 10), (0, 1)] {
                let digit = group / size % 10;
                if digit == 0 {
                    skipped |= !out.is_empty();
                    continue;
                }
                if skipped && self.gap {
                    out.push(digits[0]);
                }
                skipped = false;
                let bare = digit == 1
                    && place > 0
                    && match self.one {
                        One::Always => false,
                        One::Teens => value < 20,
                        One::Myriad | One::Inner => !(place == 3 && value >= 10_000 && !high),
                    };
                if !bare {
                    out.push(digits[digit as usize]);
                }
                if place > 0 {
                    out.push(units[place - 1]);
                }
            }
            if high && group > 0 {
                out.push(units[3]);
                skipped = false;
            }
        }
        Some(out)
    }
}

const CHINESE: Counting = Counting {
    digits: "〇一二三四五六七八九",
    units: "十百千万",
    gap: true,
    one: One::Teens,
};
const TAIWANESE: Counting = Counting {
    digits: "零一二三四五六七八九",
    units: "十百千萬",
    gap: true,
    one: One::Teens,
};
const CHINESE_LEGAL: Counting = Counting {
    digits: "零壹贰叁肆伍陆柒捌玖",
    units: "拾佰仟萬",
    gap: true,
    one: One::Always,
};
const TRADITIONAL_LEGAL: Counting = Counting {
    digits: "零壹貳參肆伍陸柒捌玖",
    units: "拾佰仟萬",
    gap: true,
    one: One::Always,
};
const JAPANESE: Counting = Counting {
    digits: "〇一二三四五六七八九",
    units: "十百千万",
    gap: false,
    one: One::Myriad,
};
const JAPANESE_LEGAL: Counting = Counting {
    digits: "〇壱弐参四伍六七八九",
    units: "拾百阡萬",
    gap: false,
    one: One::Always,
};
const KOREAN: Counting = Counting {
    digits: "영일이삼사오육칠팔구",
    units: "십백천만",
    gap: false,
    one: One::Inner,
};
const CIRCLE_DIGITS: &str = "○一二三四五六七八九";

fn letters(value: u32, first: u8) -> String {
    // Word starts again after thirty rounds of the alphabet.
    let value = (value - 1) % 780;
    let c = char::from(first + (value % 26) as u8);
    c.to_string().repeat((value / 26 + 1) as usize)
}

fn roman(mut left: u32) -> Option<String> {
    if left > 3_999_999 {
        return None;
    }
    let mut result = String::new();
    for (n, s) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while left >= n {
            result.push_str(s);
            left -= n;
        }
    }
    Some(result)
}

pub fn format_number(format: NumberFormat, value: u32) -> Result<String, ModelError> {
    use NumberFormat as F;
    let text = match format {
        F::ChineseCounting | F::TaiwaneseCounting if (1..100).contains(&value) => {
            CHINESE.write(value)
        }
        F::ChineseCounting | F::TaiwaneseCounting | F::TaiwaneseDigital => {
            Some(digits(value, CIRCLE_DIGITS))
        }
        F::ChineseCountingThousand => CHINESE.write(value),
        F::TaiwaneseCountingThousand => TAIWANESE.write(value),
        F::ChineseLegal => CHINESE_LEGAL.write(value),
        F::TraditionalLegal => TRADITIONAL_LEGAL.write(value),
        F::JapaneseCounting => JAPANESE.write(value),
        F::JapaneseLegal => JAPANESE_LEGAL.write(value),
        F::KoreanCounting => KOREAN.write(value),
        F::KoreanLegal if value >= 100 => KOREAN.write(value),
        F::IdeographDigital => Some(digits(value, CHINESE.digits)),
        F::KoreanDigital => Some(digits(value, KOREAN.digits)),
        // Word writes a zero on its own as a compatibility character.
        F::KoreanDigitalHanja if value == 0 => Some("\u{f9b2}".to_owned()),
        F::KoreanDigitalHanja => Some(digits(value, TAIWANESE.digits)),
        F::FullWidth | F::FullWidthOther => Some(digits(value, "０１２３４５６７８９")),
        F::ThaiNumbers => Some(digits(value, "๐๑๒๓๔๕๖๗๘๙")),
        F::HindiNumbers => Some(digits(value, "०१२३४५६७८९")),
        F::Hex => Some(format!("{value:X}")),
        F::DecimalZero => Some(format!("{value:02}")),
        F::NumberInDash => Some(format!("- {value} -")),
        F::CardinalText | F::OrdinalText if value < 1_000_000 => {
            Some(words(value, format == F::OrdinalText))
        }
        F::CardinalText | F::OrdinalText => None,
        F::Ordinal => {
            let end = match (value % 10, value % 100) {
                (_, 11..=13) => "th",
                (1, _) => "st",
                (2, _) => "nd",
                (3, _) => "rd",
                _ => "th",
            };
            Some(format!("{value}{end}"))
        }
        // The formats below have no zero of their own.
        _ if value == 0 => Some("0".to_owned()),
        F::Decimal | F::HalfWidth => Some(value.to_string()),
        F::UpperRoman => roman(value),
        F::LowerRoman => roman(value).map(|text| text.to_ascii_lowercase()),
        F::UpperLetter => Some(letters(value, b'A')),
        F::LowerLetter => Some(letters(value, b'a')),
        F::Circled => Some(shifted('①', value, 20)),
        F::CircledChinese => Some(shifted('①', value, 10)),
        F::FullStop => Some(shifted('⒈', value, 20)),
        F::Parenthesis => Some(shifted('⑴', value, 20)),
        F::IdeographParenthesis => Some(shifted('㈠', value, 10)),
        F::HeavenlyStem if value <= 10 => Some(cycle(value, STEMS)),
        F::EarthlyBranch if value <= 12 => Some(cycle(value, BRANCHES)),
        F::HeavenlyStem | F::EarthlyBranch => Some(value.to_string()),
        F::StemBranch => Some(cycle(value, STEMS) + &cycle(value, BRANCHES)),
        F::Aiueo => Some(cycle(value, AIUEO_HALF)),
        F::AiueoFullWidth => Some(cycle(value, AIUEO)),
        F::Iroha => Some(cycle(value, IROHA_HALF)),
        F::IrohaFullWidth => Some(cycle(value, IROHA)),
        F::Ganada => Some(cycle(value, "가나다라마바사아자차카타파하")),
        F::Chosung => Some(cycle(value, "ㄱㄴㄷㄹㅁㅂㅅㅇㅈㅊㅋㅌㅍㅎ")),
        F::KoreanLegal => {
            let tens = [
                "", "열", "스물", "서른", "마흔", "쉰", "예순", "일흔", "여든", "아흔",
            ];
            let ones = [
                "", "하나", "둘", "셋", "넷", "다섯", "여섯", "일곱", "여덟", "아홉",
            ];
            Some(tens[(value / 10) as usize].to_owned() + ones[(value % 10) as usize])
        }
    };
    text.ok_or(ModelError::ResourceLimit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_those_that_word_writes() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/word/numbers/labels.txt"
        );
        let text = std::fs::read_to_string(path).unwrap();
        let mut report = String::new();
        let mut seen = 0;
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            let (name, labels) = line.split_once(" | ").unwrap();
            let Some(format) = NumberFormat::from_word(name) else {
                continue;
            };
            seen += 1;
            for label in labels.split(" | ") {
                let (value, word) = label.split_once('=').unwrap();
                let found = format_number(format, value.parse().unwrap()).unwrap();
                // Word shows a blank for a zero in letters and Roman numerals.
                if found != word && !(value == "0" && word.trim().is_empty()) {
                    report += &format!("{name} {value}: Word {word:?}, found {found:?}\n");
                }
            }
        }
        assert_eq!(seen, NumberFormat::ALL.len());
        assert!(report.is_empty(), "\n{report}");
    }
}
