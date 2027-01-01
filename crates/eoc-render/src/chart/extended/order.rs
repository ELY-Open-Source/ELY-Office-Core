//! The order of tiles and rings. Excel 16.0.20625 keeps equal sizes in place only in lists of up
//! to 32, so the steps of its sort decide which equal tile comes first in a longer one.

const SHORT: usize = 32;

pub(super) type Measured<T> = (T, f64);

/// The largest first.
pub(super) fn falling<T: Copy>(list: &mut [Measured<T>]) {
    sort(list, &|a, b| a > b);
}

/// The largest first, sorted upwards and read from the end.
pub(super) fn rising_reversed<T: Copy>(list: &mut [Measured<T>]) {
    sort(list, &|a, b| a < b);
    list.reverse();
}

fn sort<T: Copy>(mut list: &mut [Measured<T>], before: &impl Fn(f64, f64) -> bool) {
    let mut budget = list.len();
    while list.len() > SHORT && budget > 0 {
        budget = budget / 2 + budget / 4;
        let (from, to) = partition(list, before);
        let (low, rest) = list.split_at_mut(from);
        let high = &mut rest[to - from..];
        list = if low.len() < high.len() {
            sort(low, before);
            high
        } else {
            sort(high, before);
            low
        };
    }
    list.sort_by(|a, b| before(b.1, a.1).cmp(&before(a.1, b.1)));
}

/// Moves the middle one of three places to `b`.
fn middle<T>(list: &mut [Measured<T>], [a, b, c]: [usize; 3], before: &impl Fn(f64, f64) -> bool) {
    if before(list[b].1, list[a].1) {
        list.swap(a, b);
    }
    if before(list[c].1, list[b].1) {
        list.swap(b, c);
        if before(list[b].1, list[a].1) {
            list.swap(a, b);
        }
    }
}

/// Puts the sizes equal to a guessed median into the returned range, between the other ones.
fn partition<T>(list: &mut [Measured<T>], before: &impl Fn(f64, f64) -> bool) -> (usize, usize) {
    let (mid, last) = (list.len() / 2, list.len() - 1);
    if last > 40 {
        let step = (last + 1) / 8;
        middle(list, [0, step, 2 * step], before);
        middle(list, [mid - step, mid, mid + step], before);
        middle(list, [last - 2 * step, last - step, last], before);
        middle(list, [step, mid, last - step], before);
    } else {
        middle(list, [0, mid, last], before);
    }
    let (mut from, mut to) = (mid, mid + 1);
    while from > 0 && list[from - 1].1 == list[from].1 {
        from -= 1;
    }
    while to < list.len() && list[to].1 == list[from].1 {
        to += 1;
    }
    let (mut right, mut left) = (to, from);
    loop {
        while right < list.len() && !before(list[right].1, list[from].1) {
            if !before(list[from].1, list[right].1) {
                list.swap(to, right);
                to += 1;
            }
            right += 1;
        }
        while left > 0 && !before(list[from].1, list[left - 1].1) {
            if !before(list[left - 1].1, list[from].1) {
                from -= 1;
                list.swap(from, left - 1);
            }
            left -= 1;
        }
        match (left == 0, right == list.len()) {
            (true, true) => return (from, to),
            (true, false) => {
                // Without equal sizes in between, the second swap alone does it.
                if to != right {
                    list.swap(from, to);
                }
                to += 1;
                list.swap(from, right);
                from += 1;
                right += 1;
            }
            (false, true) => {
                left -= 1;
                from -= 1;
                list.swap(left, from);
                to -= 1;
                list.swap(from, to);
            }
            (false, false) => {
                left -= 1;
                list.swap(right, left);
                right += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(sizes: &[u32]) -> Vec<Measured<usize>> {
        let sizes = sizes.iter().map(|&size| f64::from(size));
        sizes.enumerate().collect()
    }

    fn names(list: &[Measured<usize>]) -> Vec<usize> {
        list.iter().map(|(index, _)| *index).collect()
    }

    #[test]
    fn equal_tiles_of_a_long_list_stand_where_excel_puts_them() {
        let sizes: Vec<u32> = (0..45).map(|index| 50 - index % 7).collect();
        let mut list = places(&sizes);
        falling(&mut list);
        assert_eq!(
            names(&list),
            [
                0, 42, 21, 7, 35, 14, 28, 1, 8, 36, 15, 22, 29, 43, 2, 23, 37, 9, 44, 30, 16, 10,
                17, 24, 31, 38, 3, 18, 32, 11, 25, 39, 4, 19, 33, 12, 5, 40, 26, 27, 13, 20, 6, 41,
                34
            ]
        );
    }

    #[test]
    fn equal_slices_of_a_long_list_stand_where_excel_puts_them() {
        let mut list = places(&[
            8, 80, 27, 64, 88, 69, 55, 100, 41, 60, 75, 59, 47, 39, 32, 24, 90, 100, 32, 11, 74,
            39, 68, 64, 44, 94, 58, 37, 78, 10, 16, 66, 54, 22, 97, 44, 20, 63, 54, 6,
        ]);
        rising_reversed(&mut list);
        let order = names(&list);
        let place = |index| order.iter().position(|&at| at == index).unwrap();
        for [first, second] in [[17, 7], [23, 3], [38, 32], [35, 24], [13, 21], [18, 14]] {
            assert_eq!(place(first) + 1, place(second), "{first} {second}");
        }
    }

    #[test]
    fn short_lists_keep_equal_sizes_in_place_and_long_ones_stay_complete() {
        let mut list = places(&[2, 3, 2, 3]);
        falling(&mut list);
        assert_eq!(names(&list), [1, 3, 0, 2]);
        let mut list = places(&[2, 3, 2, 3]);
        rising_reversed(&mut list);
        assert_eq!(names(&list), [3, 1, 2, 0]);
        for length in [33, 41, 42, 100, 5000] {
            for spread in [1, 2, 7, 1000, 9973] {
                let sizes: Vec<u32> = (0..length).map(|i| i * 7919 % spread).collect();
                let mut list = places(&sizes);
                falling(&mut list);
                assert!(list.is_sorted_by(|a, b| a.1 >= b.1), "{length} {spread}");
                let mut all = names(&list);
                all.sort_unstable();
                assert!(all.into_iter().eq(0..sizes.len()), "{length} {spread}");
            }
        }
    }
}
