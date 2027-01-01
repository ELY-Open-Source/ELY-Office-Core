use std::collections::{BTreeMap, BTreeSet};

use super::*;

/// A fixed sequence, so that a failure repeats.
struct Sequence(u64);

impl Sequence {
    fn next(&mut self, below: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695);
        ((self.0 >> 33) % u64::from(below)) as u32
    }

    fn cell(&mut self) -> CellAddress {
        CellAddress {
            table: ObjectId(u64::from(self.next(2)) + 1),
            row: self.next(200),
            column: [0, 1, 63, 64, 65, 700][self.next(6) as usize],
        }
    }
}

fn check(map: &CellMap<u32>, expected: &BTreeMap<CellAddress, u32>) {
    assert_eq!(map.len(), expected.len());
    assert_eq!(map.is_empty(), expected.is_empty());
    assert!(map.iter().eq(expected.iter().map(|(&at, v)| (at, v))));
    let listed: usize = map.strips().map(|s| s.values.len()).sum();
    assert_eq!(listed, expected.len());
}

#[test]
fn blocks_behave_like_an_ordered_map_under_every_operation() {
    let mut random = Sequence(7);
    let mut map = CellMap::new();
    let mut expected = BTreeMap::new();
    for step in 0..6000 {
        let at = random.cell();
        if random.next(3) == 0 {
            assert_eq!(map.remove(&at), expected.remove(&at));
        } else {
            assert_eq!(map.insert(at, step), expected.insert(at, step));
        }
        assert_eq!(map.get(&at), expected.get(&at));
        if step % 500 == 0 {
            check(&map, &expected);
        }
    }
    let kept = map.clone();
    let area = CellRange {
        table: ObjectId(1),
        first_row: 30,
        first_column: 1,
        row_count: 101,
        column_count: 64,
    };
    let inside = |at: &CellAddress| {
        at.table == area.table
            && area.rows().contains(&at.row)
            && area.columns().contains(&at.column)
    };
    let found: Vec<_> = map.range(area).map(|(at, _)| at).collect();
    let wanted: Vec<_> = expected.keys().copied().filter(inside).collect();
    assert_eq!(found, wanted);

    let rows = 0b1011 | 1 << 63;
    map.put(ObjectId(1), 64, 1, rows, vec![1, 2, 3, 4]);
    for (row, value) in [(64, 1), (65, 2), (67, 3), (127, 4)] {
        let at = CellAddress {
            table: ObjectId(1),
            row,
            column: 1,
        };
        expected.insert(at, value);
    }
    check(&map, &expected);

    let other: CellMap<u32> = (0..900).map(|n| (random.cell(), n)).collect();
    let listed: BTreeMap<_, _> = other.iter().map(|(at, &v)| (at, v)).collect();
    let mut merged = map.clone();
    merged.merge(&other);
    let mut all = expected.clone();
    all.extend(listed.clone());
    check(&merged, &all);
    merged.subtract(&CellSet::from(&map));
    all.retain(|at, _| !expected.contains_key(at));
    check(&merged, &all);

    map.remove_table(ObjectId(1));
    expected.retain(|at, _| at.table != ObjectId(1));
    check(&map, &expected);
    assert_ne!(kept, map);
}

fn same(set: &CellSet, list: &BTreeSet<CellAddress>) -> bool {
    set.len() == list.len() && set.iter().eq(list.iter().copied())
}

#[test]
fn sets_combine_like_ordered_sets_and_share_untouched_blocks() {
    let mut random = Sequence(99);
    let cells = |random: &mut Sequence, n| (0..n).map(|_| random.cell()).collect::<Vec<_>>();
    let (a, b) = (cells(&mut random, 500), cells(&mut random, 40));
    let sets = [&a, &b].map(|list| list.iter().copied().collect::<CellSet>());
    let lists = [&a, &b].map(|list| list.iter().copied().collect::<BTreeSet<_>>());
    for (i, j) in [(0, 1), (1, 0), (0, 0)] {
        let common = lists[i]
            .intersection(&lists[j])
            .copied()
            .collect::<BTreeSet<_>>();
        assert!(same(&sets[i].common(&sets[j]), &common));
        let mut left = sets[i].clone();
        left.subtract(&sets[j]);
        let rest = lists[i].difference(&lists[j]).copied().collect();
        assert!(same(&left, &rest));
        let mut all = sets[i].clone();
        all.merge(&sets[j]);
        let union = lists[i].union(&lists[j]).copied().collect();
        assert!(same(&all, &union));
    }
    let mut set = sets[0].clone();
    let first = set.first().unwrap();
    assert_eq!(set.pop_first(), Some(first));
    assert!(!set.contains(&first) && set.insert(first) && !set.insert(first));
    assert_eq!(set, sets[0]);
    let before = set.rows(first.table, first.row, first.column);
    let added = set.insert_rows(first.table, first.row / 64 * 64, first.column, u64::MAX);
    assert_eq!(added, !before);
    set.remove_rows(first.table, first.row / 64 * 64, first.column, added);
    assert_eq!(set, sets[0]);
}

#[test]
fn the_last_block_of_rows_has_no_end_beyond_the_address_space() {
    let last = u32::MAX / BLOCK_ROWS;
    assert_eq!(window(last, &(0..u32::MAX)), u64::MAX >> 1);
    assert_eq!(window(last, &(u32::MAX - 1..u32::MAX)), 1 << 62);
    assert_eq!(window(0, &(u32::MAX - 1..u32::MAX)), 0);
    assert_eq!(window(1, &(0..65)), 1);
    assert_eq!(window(1, &(70..71)), 1 << 6);
    assert_eq!(window(1, &(70..70)), 0);
}
