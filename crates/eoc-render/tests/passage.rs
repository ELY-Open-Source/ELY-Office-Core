//! Transitions against the films of PowerPoint frozen in `powerpoint_transitions.tsv`.
use eoc_model::AnimationDirection::{Down, DownLeft, DownRight, Left, Right, Up, UpLeft, UpRight};
use eoc_model::RevealPattern::{self, *};
use eoc_model::TransitionEffect::{self, CutThroughBlack, FadeSmoothly, FadeThroughBlack, Move};
use eoc_model::{AnimationDirection, PageMove};
use eoc_render::Passage;

const ANSWERS: &str = include_str!("powerpoint_transitions.tsv");
const SIZE: [usize; 2] = [320, 180];
const DURATION: u32 = 1000;

fn way(name: &str) -> AnimationDirection {
    match name {
        "l" => Left,
        "u" => Up,
        "r" => Right,
        "d" => Down,
        "lu" => UpLeft,
        "ru" => UpRight,
        "ld" => DownLeft,
        "rd" => DownRight,
        _ => panic!("{name}"),
    }
}

fn effect(name: &str) -> TransitionEffect {
    let words: Vec<_> = name.split(' ').collect();
    let out = words.contains(&"out");
    let vertical = words.contains(&"vert");
    let reveal = |pattern: RevealPattern| TransitionEffect::Reveal(pattern);
    match words[0] {
        "fade" if words.len() == 1 => FadeSmoothly,
        "fade" => FadeThroughBlack,
        "cut" => CutThroughBlack,
        "push" => Move(PageMove::Push, way(words[1])),
        "cover" => Move(PageMove::Cover, way(words[1])),
        "pull" => Move(PageMove::Uncover, way(words[1])),
        // A wipe is named after the way it runs, and the pattern after the edge where it begins.
        "wipe" => reveal(Wipe(match way(words[1]) {
            Left => Right,
            Right => Left,
            Up => Down,
            _ => Up,
        })),
        "split" => reveal(Barn { vertical, out }),
        "strips" => reveal(Strips(way(words[1]))),
        "circle" => reveal(Circle { out: true }),
        "diamond" => reveal(Diamond { out: true }),
        "plus" => reveal(Plus { out: true }),
        "wedge" => reveal(Wedge),
        "wheel" => reveal(Wheel {
            spokes: words[1].parse().unwrap(),
        }),
        "randomBar" => reveal(RandomBars { vertical }),
        "dissolve" => TransitionEffect::Dissolve,
        "zoom" => reveal(Box { out }),
        _ => panic!("{name}"),
    }
}

/// The page of the film: columns in red, rows in green and the page in blue.
fn page(blue: u8) -> Vec<[u8; 4]> {
    let share = |at: usize, size: usize| ((2 * at + 1) * 255 / (2 * size)) as u8;
    let pixel = |i: usize| {
        let (x, y) = (i % SIZE[0], i / SIZE[0]);
        [share(x, SIZE[0]), share(y, SIZE[1]), blue, 255]
    };
    (0..SIZE[0] * SIZE[1]).map(pixel).collect()
}

fn hex(text: &str) -> Vec<[i32; 3]> {
    let bytes: Vec<_> = (0..text.len() / 2)
        .map(|i| i32::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    bytes.as_chunks::<3>().0.to_vec()
}

/// The samples that differ, and how far the share of the new page is off.
fn compare(shown: &[[u8; 4]], expected: &[[i32; 3]], mean: f64) -> (Vec<usize>, f64) {
    let share = shown.iter().map(|p| f64::from(p[2])).sum::<f64>() / shown.len() as f64 / 255.;
    let wrong = (0..expected.len()).filter(|index| {
        let x = (60 + 120 * (index % 8)) / 3;
        let y = (67 + 135 * (index / 8)) / 3;
        let found = shown[y * SIZE[0] + x].map(i32::from);
        // The film stores colours coarsely, and green more so than the others.
        let limits = [14, 36, 20];
        (0..3).any(|i| (found[i] - expected[*index][i]).abs() > limits[i])
    });
    (wrong.collect(), (share - mean).abs())
}

#[test]
fn every_transition_shows_what_powerpoint_shows() {
    let (old, new) = (page(0), page(255));
    let mut rows = 0;
    for line in ANSWERS.lines().filter(|line| !line.starts_with('#')) {
        let cells: Vec<_> = line.split('\t').collect();
        let effect = effect(cells[0]);
        let at: u32 = cells[1].parse().unwrap();
        let mean = cells[2].parse().unwrap();
        let expected = hex(cells[3]);
        assert_eq!(expected.len(), 32);
        // A frame of the film shows a moment up to half a frame earlier or later.
        let (wrong, off) = [at, at - 5, at + 5]
            .into_iter()
            .map(|at| {
                let passage = Passage::new(effect, at, DURATION).unwrap();
                let mut shown = Vec::new();
                assert!(passage.paint(&old, &new, SIZE[0], &mut shown, &mut || false));
                compare(&shown, &expected, mean)
            })
            .min_by(|a, b| (a.0.len(), a.1).partial_cmp(&(b.0.len(), b.1)).unwrap())
            .unwrap();
        rows += 1;
        // PowerPoint's noise is its own, so only the share of the whole can agree there.
        let noise = cells[0].starts_with("randomBar") || cells[0] == "dissolve";
        // One sample may lie on the edge of a moving page.
        assert!(noise || wrong.len() <= 1, "{} {at}: {wrong:?}", cells[0]);
        assert!(off < 0.04, "{} {at}: {off}", cells[0]);
    }
    assert_eq!(rows, 147);
}
