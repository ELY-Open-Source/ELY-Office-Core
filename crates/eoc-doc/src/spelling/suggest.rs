use std::collections::BTreeSet;

use super::words::{Word, apostrophe, hyphen};

const RADIUS: usize = 2;
const CENTER: usize = RADIUS + 1;
const EMPTY: [usize; 2 * RADIUS + 3] = [RADIUS + 1; 2 * RADIUS + 3];

// Restricted Damerau-Levenshtein. Each row stores just the diagonals within two edits.
fn distance(input: &[char], candidate: &str, radius: usize) -> Option<usize> {
    let mut older = EMPTY;
    let mut previous = EMPTY;
    for j in 0..=radius.min(input.len()) {
        previous[CENTER + j] = j;
    }
    let mut length = 0;
    let mut last = None;
    for c in candidate.chars() {
        length += 1;
        if length > input.len() + radius {
            return None;
        }
        let mut current = EMPTY;
        for j in length.saturating_sub(radius)..=(length + radius).min(input.len()) {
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
        if current.iter().all(|&cost| cost > radius) {
            return None;
        }
        last = Some(c);
        older = previous;
        previous = current;
    }
    if input.len().abs_diff(length) > radius {
        return None;
    }
    let cost = previous[CENTER + input.len() - length];
    (cost <= radius).then_some(cost)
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
    let mut radius = RADIUS;
    for entry in entries {
        let Some(difference) = entry.candidate_difference(&input, letters.len(), radius) else {
            continue;
        };
        let Some(cost) = distance(&letters, &entry.folded, radius) else {
            continue;
        };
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
        if best.len() == limit
            && let Some(&(worst, ..)) = best.last()
        {
            radius = worst;
        }
    }
    best.into_iter().map(|(_, _, _, word)| word).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_distance(a: &[char], b: &[char]) -> usize {
        let mut rows = vec![vec![0; b.len() + 1]; a.len() + 1];
        for (j, cell) in rows[0].iter_mut().enumerate() {
            *cell = j;
        }
        for (i, &left) in a.iter().enumerate() {
            rows[i + 1][0] = i + 1;
            for (j, &right) in b.iter().enumerate() {
                let mut cost = (rows[i][j] + usize::from(left != right))
                    .min(rows[i][j + 1] + 1)
                    .min(rows[i + 1][j] + 1);
                if i > 0 && j > 0 && left == b[j - 1] && right == a[i - 1] {
                    cost = cost.min(rows[i - 1][j - 1] + 1);
                }
                rows[i + 1][j + 1] = cost;
            }
        }
        rows[a.len()][b.len()]
    }

    #[test]
    fn filtering_and_tighter_bands_match_the_full_matrix_even_for_collisions_and_repetitions() {
        let mut samples = vec![Word::new("")];
        let mut first = 0;
        for _ in 0..4 {
            let end = samples.len();
            for i in first..end {
                for letter in ['a', 'j', 'é'] {
                    let mut value = samples[i].spelling.clone();
                    value.push(letter);
                    samples.push(Word::new(&value));
                }
            }
            first = end;
        }
        samples.extend(["j’a", "é‑a", "aaʼj", "a\u{ad}j"].map(Word::new));
        for input in &samples {
            let letters: Vec<_> = input.folded.chars().collect();
            for entry in &samples {
                let target: Vec<_> = entry.folded.chars().collect();
                let cost = full_distance(&letters, &target);
                for radius in 0..=RADIUS {
                    let actual = entry
                        .candidate_difference(input, letters.len(), radius)
                        .and_then(|_| distance(&letters, &entry.folded, radius));
                    assert_eq!(actual, (cost <= radius).then_some(cost));
                }
            }
        }
    }

    #[test]
    fn saturated_signature_lengths_do_not_change_distances_or_ranking() {
        let prefix = "é".repeat(256);
        let short = Word::new(&prefix);
        let near = Word::new(&format!("{prefix}a"));
        let far = Word::new(&format!("{prefix}aaa"));
        let input = format!("{prefix}b");
        assert_eq!(
            rank(&input, [&far, &short, &near].into_iter(), 1),
            [near.spelling]
        );
        assert_eq!(
            rank(&input, [&short, &far].into_iter(), 3),
            [short.spelling]
        );
    }
}
