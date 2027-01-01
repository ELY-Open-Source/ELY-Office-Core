use std::mem::discriminant;
use std::ops::Range;

use eoc_model::{EditTarget, ModelError, Snapshot, TextFormat};
use unicode_segmentation::UnicodeSegmentation;

use super::{Difference, DifferenceKind, DifferenceSite, align};

type Gap = (Range<usize>, Range<usize>);

// Locate a shared grapheme boundary near the middle before tokenizing a large changed span.
fn split(left: &str, right: &str) -> Option<(usize, usize)> {
    if right.len() > left.len() {
        return split(right, left).map(|(a, b)| (b, a));
    }
    for quarter in [2, 1, 3] {
        let Some((a, _)) = left
            .grapheme_indices(true)
            .find(|(i, _)| *i >= left.len() / 4 * quarter)
        else {
            continue;
        };
        let sample = &left[a..left.floor_char_boundary((a + 48).min(left.len()))];
        if sample.len() < 16 {
            continue;
        }
        let expected = right.len() / 4 * quarter;
        if let Some((b, _)) = right
            .grapheme_indices(true)
            .filter(|(i, _)| *i > 0 && right[*i..].starts_with(sample))
            .min_by_key(|(i, _)| i.abs_diff(expected))
        {
            return Some((a, b));
        }
    }
    None
}

fn gap(result: &mut Vec<Gap>, old: Range<usize>, new: Range<usize>) {
    if old.is_empty() && new.is_empty() {
        return;
    }
    if let Some((a, b)) = result.last_mut()
        && a.end == old.start
        && b.end == new.start
    {
        a.end = old.end;
        b.end = new.end;
    } else {
        result.push((old, new));
    }
}

fn changes(left: &str, right: &str, a: usize, b: usize, result: &mut Vec<Gap>) {
    if left == right {
        return;
    }
    let prefix: usize = left
        .graphemes(true)
        .zip(right.graphemes(true))
        .take_while(|(x, y)| x == y)
        .map(|(x, _)| x.len())
        .sum();
    let suffix: usize = left[prefix..]
        .graphemes(true)
        .rev()
        .zip(right[prefix..].graphemes(true).rev())
        .take_while(|(x, y)| x == y)
        .map(|(x, _)| x.len())
        .sum();
    let left = &left[prefix..left.len() - suffix];
    let right = &right[prefix..right.len() - suffix];
    let a = a + prefix;
    let b = b + prefix;
    if left.is_empty() || right.is_empty() {
        gap(result, a..a + left.len(), b..b + right.len());
        return;
    }
    // Bound scratch memory even for a multi-megabyte paragraph with no common clusters.
    if left.len() + right.len() > 128 * 1024 {
        if let Some((i, j)) = split(left, right) {
            changes(&left[..i], &right[..j], a, b, result);
            changes(&left[i..], &right[j..], a + i, b + j, result);
        } else {
            gap(result, a..a + left.len(), b..b + right.len());
        }
        return;
    }
    let x: Vec<_> = left.graphemes(true).collect();
    let y: Vec<_> = right.graphemes(true).collect();
    let mut i = 0;
    let mut j = 0;
    let mut old = a;
    let mut new = b;
    for (p, q) in align::matches(&x, &y) {
        let end = old + x[i..p].iter().map(|g| g.len()).sum::<usize>();
        let stop = new + y[j..q].iter().map(|g| g.len()).sum::<usize>();
        gap(result, old..end, new..stop);
        old = end + x[p].len();
        new = stop + y[q].len();
        i = p + 1;
        j = q + 1;
    }
    gap(result, old..a + left.len(), new..b + right.len());
}

fn runs(
    formats: &[TextFormat],
    start: usize,
    length: usize,
) -> impl Iterator<Item = (usize, usize, &eoc_model::Format)> {
    let first = formats.partition_point(|run| run.bytes.end <= start);
    formats[first..]
        .iter()
        .take_while(move |run| run.bytes.start < start + length)
        .map(move |run| {
            (
                run.bytes.start.saturating_sub(start),
                run.bytes.end.min(start + length) - start,
                &run.format,
            )
        })
}

fn own_formats<'a>(
    source: &'a Snapshot,
    site: &DifferenceSite,
) -> Result<&'a [TextFormat], ModelError> {
    match site.target {
        EditTarget::Object(id) => source.model().text_formats(id),
        EditTarget::Cell(_) => Ok(&[]),
    }
}

pub(super) fn compare(
    before: &Snapshot,
    after: &Snapshot,
    old: &DifferenceSite,
    new: &DifferenceSite,
    result: &mut Vec<Difference>,
) -> Result<(), ModelError> {
    let left = 0..old.content(before)?.len();
    let right = 0..new.content(after)?.len();
    part(before, after, (old, left), (new, right), result)
}

/// Compares a part of each text. Between a cell and a paragraph only direct formats count.
pub(super) fn part(
    before: &Snapshot,
    after: &Snapshot,
    (old, x): (&DifferenceSite, Range<usize>),
    (new, y): (&DifferenceSite, Range<usize>),
    result: &mut Vec<Difference>,
) -> Result<(), ModelError> {
    let (from, to) = (x.start, y.start);
    let left = &old.content(before)?[x];
    let right = &new.content(after)?[y];
    let mixed = discriminant(&old.target) != discriminant(&new.target);
    let mut gaps = Vec::new();
    changes(left, right, 0, 0, &mut gaps);
    let layout = |source: &Snapshot, site: &DifferenceSite| {
        if site.nested.is_empty() && !mixed {
            source.model().layout_formats(site.target)
        } else {
            Ok(Vec::new())
        }
    };
    let old_layout = layout(before, old)?;
    let new_layout = layout(after, new)?;
    let (direct, updated) = (own_formats(before, old)?, own_formats(after, new)?);
    let same = |a: usize, b: usize, length| {
        let (a, b) = (from + a, to + b);
        runs(&old_layout, a, length).eq(runs(&new_layout, b, length))
            && runs(direct, a, length).eq(runs(updated, b, length))
    };
    let mut emit = |kind, a: Range<usize>, b: Range<usize>| {
        let a = from + a.start..from + a.end;
        let b = to + b.start..to + b.end;
        result.push(Difference::both(kind, old.at(a), new.at(b)));
    };
    let mut a = 0;
    let mut b = 0;
    for (x, y) in gaps
        .into_iter()
        .chain([(left.len()..left.len(), right.len()..right.len())])
    {
        let length = x.start - a;
        if length > 0 && !same(a, b, length) {
            let mut start = None;
            for (offset, cluster) in left[a..x.start].grapheme_indices(true) {
                if same(a + offset, b + offset, cluster.len()) {
                    if let Some(i) = start.take() {
                        emit(
                            DifferenceKind::Formatting,
                            a + i..a + offset,
                            b + i..b + offset,
                        );
                    }
                } else {
                    start.get_or_insert(offset);
                }
            }
            if let Some(i) = start {
                emit(DifferenceKind::Formatting, a + i..x.start, b + i..y.start);
            }
        }
        if !x.is_empty() {
            emit(DifferenceKind::Deletion, x.clone(), y.start..y.start);
        }
        if !y.is_empty() {
            emit(DifferenceKind::Insertion, x.start..x.start, y.clone());
        }
        a = x.end;
        b = y.end;
    }
    Ok(())
}
