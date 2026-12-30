use std::collections::BTreeSet;

use super::words::{Word, apostrophe, hyphen};

const RADIUS: usize = 2;
const CENTER: usize = RADIUS + 1;
const EMPTY: [usize; 2 * RADIUS + 3] = [RADIUS + 1; 2 * RADIUS + 3];

// Restricted Damerau-Levenshtein. Each row stores just the diagonals within two edits.
fn distance(input: &[char], candidate: &str) -> Option<usize> {
    let mut older = EMPTY;
    let mut previous = EMPTY;
    for j in 0..=RADIUS.min(input.len()) {
        previous[CENTER + j] = j;
    }
    let mut length = 0;
    let mut last = None;
    for c in candidate.chars() {
        length += 1;
        if length > input.len() + RADIUS {
            return None;
        }
        let mut current = EMPTY;
        for j in length.saturating_sub(RADIUS)..=(length + RADIUS).min(input.len()) {
            let k = CENTER + j - length;
            if j == 0 {
                current[k] = length;
                continue;
            }
            let replace = previous[k] + usize::from(c != input[j - 1]);
            let insert_delete = 1 + previous[k + 1].min(current[k - 1]);
            current[k] = replace.min(insert_delete);
            if j > 1 && last == Some(input[j - 1]) && c == input[j - 2] {
                current[k] = current[k].min(older[k] + 1);
            }
        }
        if current.iter().all(|&cost| cost > RADIUS) {
            return None;
        }
        last = Some(c);
        older = previous;
        previous = current;
    }
    if input.len().abs_diff(length) > RADIUS {
        return None;
    }
    let cost = previous[CENTER + input.len() - length];
    (cost <= RADIUS).then_some(cost)
}

fn styled(original: &str, input: &Word, candidate: &Word) -> String {
    let mut value = if input.capitals() {
        candidate.spelling.to_uppercase()
    } else if input.spelling.starts_with(char::is_uppercase)
        && candidate.spelling == candidate.folded
    {
        let mut chars = candidate.spelling.chars();
        let capital = chars.next().into_iter().flat_map(char::to_uppercase);
        capital.chain(chars).collect()
    } else {
        candidate.spelling.clone()
    };
    for (plain, mark) in [
        ('\'', original.chars().find(|&c| apostrophe(c))),
        ('-', original.chars().find(|&c| hyphen(c))),
    ] {
        if let Some(mark) = mark
            && mark != plain
        {
            value = value.replace(plain, mark.encode_utf8(&mut [0; 4]));
        }
    }
    value
}

pub(super) fn rank<'a>(
    original: &str,
    entries: impl Iterator<Item = &'a Word>,
    limit: usize,
) -> Vec<String> {
    if limit == 0 || original.is_empty() {
        return Vec::new();
    }
    let input = Word::new(original);
    let letters: Vec<_> = input.folded.chars().collect();
    let mut best = BTreeSet::new();
    for entry in entries {
        let Some(cost) = distance(&letters, &entry.folded) else {
            continue;
        };
        let difference = letters.len().abs_diff(entry.folded.chars().count());
        let swap = cost == 1
            && difference == 0
            && letters
                .iter()
                .copied()
                .zip(entry.folded.chars())
                .filter(|(a, b)| a != b)
                .nth(1)
                .is_some();
        let value = styled(original, &input, entry);
        if value == original {
            continue;
        }
        best.insert((cost, !swap, difference, value));
        if best.len() > limit {
            best.pop_last();
        }
    }
    best.into_iter().map(|(_, _, _, word)| word).collect()
}
