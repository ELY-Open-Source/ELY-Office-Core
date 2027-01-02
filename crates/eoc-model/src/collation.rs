//! Text order of Excel for en-US. collation.txt lists it as measured in build 16.0.20625: the first line holds
//! characters that only break ties, then each line holds one primary weight, with '=' before an equal character.
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::OnceLock;

use crate::halves;

const ORDER: &str = include_str!("collation.txt");
/// Letters that compare as two letters.
const PAIRS: [(char, &str); 22] = [
    ('Æ', "ae"),
    ('æ', "ae"),
    ('Œ', "oe"),
    ('œ', "oe"),
    ('ß', "ss"),
    ('Þ', "th"),
    ('þ', "th"),
    ('Ĳ', "ij"),
    ('ĳ', "ij"),
    ('Ǆ', "dž"),
    ('ǅ', "dž"),
    ('ǆ', "dž"),
    ('Ǉ', "lj"),
    ('ǈ', "lj"),
    ('ǉ', "lj"),
    ('Ǌ', "nj"),
    ('ǋ', "nj"),
    ('ǌ', "nj"),
    ('ﬀ', "ff"),
    ('ﬁ', "fi"),
    ('ﬂ', "fl"),
    ('ﬆ', "st"),
];

#[derive(Clone, Copy)]
enum Weight {
    Tie(u32),
    Main(u32, u32),
}

struct Order {
    ascii: [Weight; 128],
    others: HashMap<char, Weight>,
    end: u32,
}

fn unescape(line: &str) -> impl Iterator<Item = (bool, char)> {
    let mut rest = line.chars();
    std::iter::from_fn(move || {
        let mut next = rest.next()?;
        let equal = next == '=';
        if equal {
            next = rest.next()?;
        }
        if next == '\\' {
            let code = rest.by_ref().take(4).fold(0, |n, c| {
                n * 16 + c.to_digit(16).expect("hexadecimal order data")
            });
            next = char::from_u32(code).expect("scalar order data");
        }
        Some((equal, next))
    })
}

fn order() -> &'static Order {
    static CELL: OnceLock<Order> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut lines = ORDER.lines();
        let mut others = HashMap::new();
        for (index, (_, c)) in unescape(lines.next().unwrap_or_default()).enumerate() {
            others.insert(c, Weight::Tie(index as u32 + 1));
        }
        let mut end = 1;
        for line in lines {
            let mut second = 0;
            for (equal, c) in unescape(line) {
                second += u32::from(!equal);
                others.insert(c, Weight::Main(end, second));
            }
            end += 1;
        }
        let ascii = std::array::from_fn(|i| {
            others
                .get(&char::from(i as u8))
                .copied()
                .unwrap_or(Weight::Tie(0))
        });
        Order { ascii, others, end }
    })
}

impl Order {
    fn weight(&self, c: char) -> Weight {
        if c.is_ascii() {
            return self.ascii[c as usize];
        }
        if let Some(&weight) = self.others.get(&c) {
            return weight;
        }
        // Scripts outside the table follow it by code point, Hangul before Han.
        let code = c as u32;
        let place = match (halves::place(c), code) {
            // Halves of characters come after U+FFFD and before the characters of two units.
            (Some(half), _) => 0x1_3000 + u32::from(half),
            (None, 0xac00..=0xd7a3) => code - 0xac00,
            (None, 0x1_0000..) => code + 0x3040,
            (None, _) => code + 0x3000,
        };
        Weight::Main(self.end + place, 1)
    }
}

// Every number becomes one scalar value, so that keys compare as strings.
fn push(key: &mut String, number: u32) {
    let code = number + 1;
    let code = if code >= 0xd800 { code + 0x800 } else { code };
    key.push(char::from_u32(code).unwrap_or(char::MAX));
}

/// Two texts are equal for Excel when their keys are equal, and keys order as the texts do.
pub fn key(text: &str) -> String {
    let order = order();
    let mut main = String::with_capacity(text.len() + 2);
    let mut second = Vec::new();
    let mut ties = Vec::new();
    let mut add = |c: char| match order.weight(c) {
        Weight::Tie(weight) => ties.push((second.len() as u32, weight)),
        Weight::Main(first, accent) => {
            push(&mut main, first);
            second.push(accent);
        }
    };
    for c in text.chars() {
        match PAIRS.iter().find(|p| !c.is_ascii() && p.0 == c) {
            Some((_, pair)) => pair.chars().for_each(&mut add),
            None => add(c),
        }
    }
    while second.last() == Some(&1) {
        second.pop();
    }
    if !second.is_empty() || !ties.is_empty() {
        main.push('\0');
        second
            .into_iter()
            .for_each(|accent| push(&mut main, accent));
    }
    if !ties.is_empty() {
        main.push('\0');
        for (place, weight) in ties {
            push(&mut main, 0xf_0000_u32.saturating_sub(place));
            push(&mut main, weight);
        }
    }
    main
}

/// Compare as the operators, sorting and approximate lookups of Excel do.
pub fn compare(left: &str, right: &str) -> Ordering {
    if left.eq_ignore_ascii_case(right) {
        return Ordering::Equal;
    }
    key(left).cmp(&key(right))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_equality_accents_and_ignored_hyphens_match_excel() {
        for (left, right) in [
            ("~", "-2-"),
            ("1", "-2-"),
            ("-2-", "3"),
            ("coop", "co-op"),
            ("co-op", "cop"),
            ("co-op", "c-oop"),
            ("it's", "it-s"),
            ("", "-"),
            ("-", "a"),
            ("'", "-"),
            ("-", "--"),
            ("a", "-a"),
            ("a", "-b"),
            ("a-", "a "),
            ("it’s", "its"),
            ("resumé", "résume"),
            ("coté", "côte"),
            ("côte", "côté"),
            ("æb", "af"),
            ("ae", "aé"),
            ("a b", "a_b"),
            ("a_b", "ab"),
            ("é", "z"),
            ("ab", "AＢ"),
            ("あ", "中"),
            ("가", "中"),
            ("z", "中"),
            ("一", "丁"),
            ("z", "😀"),
            ("😀", "😁"),
        ] {
            assert_eq!(compare(left, right), Ordering::Less, "{left} {right}");
            assert_eq!(compare(right, left), Ordering::Greater, "{right} {left}");
        }
        for (left, right) in [
            ("Æ", "ae"),
            ("Straße", "STRASSE"),
            ("É", "é"),
            ("ǆ", "DŽ"),
            ("ﬁ", "FI"),
        ] {
            assert_eq!(compare(left, right), Ordering::Equal, "{left} {right}");
            assert_eq!(key(left), key(right));
        }
        for (left, right) in [("I", "ı"), ("a", "ａ"), ("e", "é"), ("ア", "あ")] {
            assert_ne!(compare(left, right), Ordering::Equal, "{left} {right}");
        }
    }
}
