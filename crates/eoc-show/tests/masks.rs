//! Filters against the films of PowerPoint frozen in `powerpoint_masks.tsv`.
use eoc_model::AnimationDirection::{Down, DownLeft, DownRight, Left, Right, Up, UpLeft, UpRight};
use eoc_model::RevealPattern::{self, *};
use eoc_show::timeline::Mask;

const ANSWERS: &str = include_str!("powerpoint_masks.tsv");
const SIZE: [usize; 2] = [640, 320];

fn pattern(name: &str) -> RevealPattern {
    let (kind, rest) = name.split_once('(').unwrap_or((name, ""));
    let option = rest.trim_end_matches(')');
    let vertical = option.ends_with("ertical");
    let out = option.starts_with("out");
    let corner = match option {
        "up" => Up,
        "down" => Down,
        "left" => Left,
        "right" => Right,
        "upLeft" => UpLeft,
        "upRight" => UpRight,
        "downLeft" => DownLeft,
        _ => DownRight,
    };
    match kind {
        "wipe" => Wipe(corner),
        "barn" => Barn { vertical, out },
        "blinds" => Blinds { vertical },
        "box" => Box { out },
        "checkerboard" => Checkerboard {
            down: option == "down",
        },
        "circle" => Circle { out },
        "diamond" => Diamond { out },
        "dissolve" => Dissolve,
        "plus" => Plus { out },
        "randombar" => RandomBars { vertical },
        "strips" => Strips(corner),
        "wedge" => Wedge,
        "wheel" => Wheel {
            spokes: option.parse().unwrap(),
        },
        _ => panic!("{name}"),
    }
}

#[test]
fn every_filter_covers_an_object_as_powerpoint_does() {
    let mut rows = 0;
    for line in ANSWERS.lines().filter(|line| !line.starts_with('#')) {
        let cells: Vec<_> = line.split('\t').collect();
        let pattern = pattern(cells[1]);
        let mask = Mask {
            pattern,
            entering: cells[0] == "in",
            progress: cells[2].parse::<f64>().unwrap() / 1000.,
        };
        let share = |x: usize, y: usize| {
            let at = [x as f64 + 0.5, y as f64 + 0.5];
            mask.share([at[0] / SIZE[0] as f64, at[1] / SIZE[1] as f64])
        };
        let mut sum = 0.;
        for y in 0..SIZE[1] {
            sum += (0..SIZE[0]).map(|x| share(x, y)).sum::<f64>();
        }
        let mean = sum / (SIZE[0] * SIZE[1]) as f64;
        let chance = matches!(pattern, Dissolve | RandomBars { .. });
        // PowerPoint's noise is its own, so only the share of the whole can agree there.
        let limit = if chance { 0.04 } else { 0.015 };
        let expected: f64 = cells[3].parse().unwrap();
        assert!(
            (mean - expected).abs() <= limit,
            "{line}: {mean} {expected}"
        );
        rows += 1;
        if chance {
            continue;
        }
        for (index, pair) in cells[4].as_bytes().chunks(2).enumerate() {
            let expected = u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
            let found = share(37 + 80 * (index % 8), 29 + 80 * (index / 8)) * 255.;
            // PowerPoint keeps checkerboards in a coarse picture, and the film is compressed.
            assert!(
                (found - f64::from(expected)).abs() <= 21.,
                "{} {} {}: {index} {found} {expected}",
                cells[0],
                cells[1],
                cells[2]
            );
        }
    }
    assert_eq!(rows, 186);
}

/// Ink on the border of an object, or beyond it, belongs to the object as well.
#[test]
fn what_hangs_over_the_edge_shows_like_the_edge() {
    let mask = Mask {
        pattern: Wipe(Left),
        entering: true,
        progress: 0.5,
    };
    assert_eq!(mask.share([-0.1, 0.5]), 1.);
    assert_eq!(mask.share([1.1, 0.5]), 0.);
    assert_eq!(mask.share([0.1, 1.2]), mask.share([0.1, 0.5]));
}

#[test]
fn a_mask_hides_everything_before_it_enters_and_after_it_left() {
    for (entering, ends) in [(true, [0., 1.]), (false, [1., 0.])] {
        for pattern in [
            Wipe(Left),
            Box { out: false },
            Dissolve,
            Wheel { spokes: 3 },
        ] {
            let all = |progress: f64| {
                let mask = Mask {
                    pattern,
                    entering,
                    progress,
                };
                let at = |i: u32| mask.share([f64::from(i % 16) / 16. + 0.01, f64::from(i) / 256.]);
                (0..256).map(at).fold([1f64, 0f64], |[low, high], share| {
                    [low.min(share), high.max(share)]
                })
            };
            assert_eq!(all(ends[0])[1], 0., "{pattern:?}");
            assert_eq!(all(ends[1])[0], 1., "{pattern:?}");
        }
    }
}
