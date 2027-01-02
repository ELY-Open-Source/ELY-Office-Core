use super::*;

const ANSWERS: &str = include_str!("../../../../../tests/fixtures/charts/axes.tsv");
/// Line spacing and the widths of a digit, a point and a minus sign in Calibri, in ems.
const SPACING: f64 = 1.220703;
const DIGIT: f64 = 0.506836;
const DOT: f64 = 0.252441;
const MINUS: f64 = 0.306;

fn width(text: &str) -> f64 {
    text.chars()
        .map(|c| match c {
            '.' => DOT,
            '-' => MINUS,
            _ => DIGIT,
        })
        .sum()
}

#[test]
fn automatic_axes_end_and_step_as_in_excel() {
    let mut count = 0;
    let mut wrong = Vec::new();
    for line in ANSWERS.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<_> = line.split('\t').collect();
        let [
            kind,
            direction,
            low,
            high,
            settings,
            room,
            font,
            from,
            to,
            step,
        ] = fields[..]
        else {
            panic!("{line}")
        };
        let [low, high, room, font, from, to, step] =
            [low, high, room, font, from, to, step].map(|v| v.parse::<f64>().unwrap());
        let padding = match kind {
            "percent" => Padding::None,
            "scatter" => Padding::Scatter,
            _ => Padding::Plain,
        };
        let mut stored = AxisScale::default();
        for setting in settings.split_whitespace() {
            let (name, value) = setting.split_once('=').unwrap();
            let value = eoc_model::Scalar::new(value.parse().unwrap()).ok();
            match name {
                "min" => stored.minimum = value,
                "max" => stored.maximum = value,
                _ => stored.major = value,
            }
        }
        let room = Room {
            length: room,
            em: font,
            point: 1.,
            spacing: SPACING,
            digit: DIGIT,
            across: direction == "across",
            slanted: false,
        };
        let found = scale(low, high, padding, &stored, &mut |size, ends| {
            let places = (-size.log10().floor()).max(0.) as usize;
            let [first, last] = ends.map(|v| width(&format!("{v:.places$}")));
            Ok(room.steps([first, last]))
        })
        .unwrap();
        let distance = found.major[1] - found.major[0];
        let near = |a: f64, b: f64| (a - b).abs() <= step * 1e-6;
        // An axis with one tick shows no step.
        if !(near(found.low, from) && near(found.high, to) && near(distance, step)) {
            wrong.push(format!(
                "{line}: {}..{} by {distance}",
                found.low, found.high
            ));
        }
        count += 1;
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
    assert!(count > 500, "{count}");
}

#[test]
fn steps_below_one_have_no_rounding_noise() {
    let found = scale(
        0.,
        0.3,
        Padding::Plain,
        &AxisScale::default(),
        &mut |_, _| Ok(20.),
    )
    .unwrap();
    assert_eq!(
        found.major,
        [0., 0.05, 0.1, 0.15, 0.2, 0.25, 0.3, 0.35],
        "{}..{}",
        found.low,
        found.high
    );
}
