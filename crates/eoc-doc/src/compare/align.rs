use std::collections::HashMap;
use std::hash::Hash;
use std::mem::{Discriminant, discriminant};

use eoc_model::{Model, ModelError, Object, Shape, Table};

use super::blocks::{Block, List};

/// The index on the other side, and whether the block changed its place in the list.
pub(super) type Pair = Option<(usize, bool)>;

// Longest increasing chain of matching positions. Cap the candidate count for frequent tokens.
pub(super) fn matches<T: Eq + Hash>(left: &[T], right: &[T]) -> Vec<(usize, usize)> {
    let prefix = left.iter().zip(right).take_while(|(a, b)| a == b).count();
    let tail = left[prefix..]
        .iter()
        .rev()
        .zip(right[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut result: Vec<_> = (0..prefix).map(|i| (i, i)).collect();
    let end = left.len() - tail;
    let stop = right.len() - tail;
    if prefix < end && prefix < stop {
        let mut positions: HashMap<&T, (Vec<usize>, usize)> = HashMap::new();
        for (j, token) in right[prefix..stop].iter().enumerate() {
            positions.entry(token).or_default().0.push(prefix + j);
        }
        let mut paths: Vec<(usize, usize, Option<usize>)> = Vec::new();
        let mut tails: Vec<usize> = Vec::new();
        for (i, token) in left[prefix..end].iter().enumerate() {
            let Some((at, seen)) = positions.get_mut(token) else {
                continue;
            };
            let i = i + prefix;
            let next = tails.last().map_or(prefix, |&index| paths[index].1 + 1);
            let mut consider = |j| {
                let rank = tails.partition_point(|&index| paths[index].1 < j);
                if tails.get(rank).is_some_and(|&index| paths[index].1 == j) {
                    return;
                }
                let previous = rank.checked_sub(1).map(|r| tails[r]);
                let index = paths.len();
                paths.push((i, j, previous));
                if rank == tails.len() {
                    tails.push(index);
                } else {
                    tails[rank] = index;
                }
            };
            if at.len() <= 4 {
                for &j in at.iter().rev() {
                    consider(j);
                }
            } else {
                let mut candidates = [
                    (*seen).min(at.len() - 1),
                    at.partition_point(|&j| j < next).min(at.len() - 1),
                    at.partition_point(|&j| j < i).min(at.len() - 1),
                ];
                candidates.sort_unstable();
                for k in candidates.into_iter().rev() {
                    consider(at[k]);
                }
            }
            *seen += 1;
        }
        let mut cursor = tails.last().copied();
        while let Some(index) = cursor {
            let (i, j, previous) = paths[index];
            result.push((i, j));
            cursor = previous;
        }
        result[prefix..].reverse();
    }
    result.extend((end..left.len()).zip(stop..right.len()));
    result
}

#[derive(Eq, Hash, PartialEq)]
enum Key<'a> {
    Paragraph(&'a str),
    TextBox(&'a str),
    Table(u32, u32, Option<&'a str>),
    Drawing(Discriminant<Shape>),
    Equation,
    Chart(&'a str),
}

/// The first line with text, the same for a plain table and one with blocks.
fn table<'a>(model: &'a Model, table: &'a Table) -> Result<Key<'a>, ModelError> {
    let mut first = table
        .cells()
        .flat_map(|(_, cell)| cell.text.split('\n'))
        .find(|line| !line.is_empty());
    for &id in table.stories().flat_map(|(_, story)| story) {
        if first.is_some() {
            break;
        }
        if let Object::Paragraph(text) = model.object(id)? {
            first = Some(text.as_str()).filter(|text| !text.is_empty());
        }
    }
    Ok(Key::Table(table.rows(), table.columns(), first))
}

fn keys<'a>(list: &List<'a>) -> Result<Vec<Key<'a>>, ModelError> {
    let model = list.source.model();
    list.blocks
        .iter()
        .map(|block| {
            let id = match block {
                Block::Object(id) => *id,
                Block::Line { text, .. } => return Ok(Key::Paragraph(text)),
                Block::Nested { table: nested, .. } => return table(model, nested),
            };
            Ok(match model.object(id)? {
                Object::Paragraph(text) => Key::Paragraph(text),
                Object::Drawing(drawing) => match &drawing.shape {
                    Shape::TextBox(text) => Key::TextBox(text),
                    shape => Key::Drawing(discriminant(shape)),
                },
                Object::Equation(_) => Key::Equation,
                Object::Chart(chart) => Key::Chart(&chart.title),
                Object::Table(value) => table(model, value)?,
            })
        })
        .collect()
}

fn align<T: Eq + Hash>(
    left: &[T],
    right: &[T],
    classes: Option<(&[Key<'_>], &[Key<'_>])>,
) -> Vec<Pair> {
    let mut pairs = vec![None; left.len()];
    let mut used = vec![false; right.len()];
    let chain = matches(left, right);
    for &(i, j) in &chain {
        pairs[i] = Some((j, false));
        used[j] = true;
    }
    let mut moved: HashMap<&T, Vec<usize>> = HashMap::new();
    for (j, token) in right.iter().enumerate().rev() {
        if !used[j] {
            moved.entry(token).or_default().push(j);
        }
    }
    for (i, token) in left.iter().enumerate() {
        if pairs[i].is_none()
            && let Some(j) = moved.get_mut(token).and_then(Vec::pop)
        {
            pairs[i] = Some((j, true));
            used[j] = true;
        }
    }
    if let Some((a, b)) = classes {
        // Across documents, changed paragraphs have no shared IDs. Pair like objects between stable matches.
        let mut start = 0;
        let mut other = 0;
        for (end, stop) in chain.into_iter().chain([(left.len(), right.len())]) {
            if start < end && other < stop {
                let old: Vec<_> = (start..end).filter(|&i| pairs[i].is_none()).collect();
                let new: Vec<_> = (other..stop).filter(|&j| !used[j]).collect();
                let old_keys: Vec<_> = old.iter().map(|&i| discriminant(&a[i])).collect();
                let new_keys: Vec<_> = new.iter().map(|&j| discriminant(&b[j])).collect();
                for (i, j) in matches(&old_keys, &new_keys) {
                    pairs[old[i]] = Some((new[j], false));
                }
            }
            start = end + 1;
            other = stop + 1;
        }
    }
    pairs
}

pub(super) fn blocks(before: &List<'_>, after: &List<'_>) -> Result<Vec<Pair>, ModelError> {
    let ids = |list: &List<'_>| {
        let ids = list.blocks.iter().map(Block::id);
        ids.collect::<Option<Vec<_>>>()
    };
    if before.shares(after)
        && let (Some(old), Some(new)) = (ids(before), ids(after))
    {
        return Ok(align(&old, &new, None));
    }
    let old = keys(before)?;
    let new = keys(after)?;
    Ok(align(&old, &new, Some((&old, &new))))
}
