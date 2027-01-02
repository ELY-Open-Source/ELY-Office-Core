//! The shape of a timeline, one layout for painting and for clicks. Sizes were measured in the PDF
//! output of Excel 16.0.20625.
use eoc_model::{Model, ModelError, Theme, Timeline, TimelineLevel};
use eoc_text::{Fonts, TextStyle};

use super::{MONTHS, Period, caption, chosen, date, periods};
use crate::look::{
    Area, BLACK, Look, PT, Result, Writer, accent, advance, inside, lit, opaque, tinted,
};

const LEFT: f64 = 5.94 * PT;
/// The line under the caption, and how far everything moves up without a caption.
const HEADER: f64 = 18.15 * PT;
const LABEL: f64 = 31.4 * PT;
const HEADING: f64 = 48.9 * PT;
const NAMES: f64 = 64.5 * PT;
const BARS: [f64; 2] = [69.7 * PT, 81.8 * PT];
const SCROLL: [f64; 2] = [87.84 * PT, 99.12 * PT];
const ARROW: f64 = 10.56 * PT;
const GAP: f64 = 2. * PT;

const WHITE: [u8; 4] = [255; 4];
const LINE: [u8; 4] = [0xc4, 0xc4, 0xc4, 255];
const SIGN: [u8; 4] = [0x78, 0x77, 0x75, 255];
const TEXT: [u8; 4] = [0x80, 0x80, 0x80, 255];
/// The button beside the caption, from the right edge. Only the screen has it.
const BUTTON: [f64; 2] = [24. * PT, 3. * PT];
const FUNNEL: [u8; 4] = [0x6d, 0x6d, 0x6d, 255];
const CROSS: [u8; 4] = [0xe0, 0x54, 0x2e, 255];
const OFF: [u8; 4] = [0xb2, 0xb2, 0xb2, 255];

/// Whether the button that brings back all time lies at a place inside the timeline.
pub(crate) fn clear_at(timeline: &Timeline, [width, _]: [f64; 2], [x, y]: [f64; 2]) -> bool {
    let [left, right] = BUTTON.map(|place| width - place);
    let bottom = HEADER + grown(timeline)[0];
    timeline.header && (0. ..bottom).contains(&y) && (left..right).contains(&x)
}

/// Places are points from the right edge and from the top.
fn button(look: &mut Look, width: f64, down: f64, narrowed: bool) {
    let place = |[x, y]: [f64; 2]| [width - x * PT, y * PT + down];
    let (funnel, cross) = if narrowed {
        (FUNNEL, CROSS)
    } else {
        (OFF, OFF)
    };
    let corners = [
        [18.1, 4.3],
        [9.5, 4.3],
        [9.5, 5.],
        [12.9, 8.],
        [12.9, 12.2],
        [14.8, 12.2],
        [14.8, 8.],
        [18.1, 5.],
    ];
    look.polygon(&corners.map(place), funnel);
    for line in [[[12.4, 10.2], [7., 15.4]], [[7., 10.2], [12.4, 15.4]]] {
        look.stroke(&line.map(place), 1.3, cross);
    }
}

struct Colors {
    accent: [u8; 3],
    /// A chosen bar at its top and at its bottom.
    chosen: [[u8; 3]; 2],
    bar: [u8; 4],
}

/// The colors of a built-in style as Excel 16.0.20625 prints them. None for a style of the workbook.
fn colors(style: &str, theme: Option<&Theme>) -> Option<Colors> {
    let kind = style.strip_prefix("TimeSlicerStyle")?;
    if let Some(digit) = kind.strip_prefix("Light") {
        let accent = accent(theme, digit)?;
        return Some(Colors {
            accent,
            chosen: [tinted(accent, 60), accent],
            bar: [0xd9, 0xd9, 0xd9, 255],
        });
    }
    let accent = accent(theme, kind.strip_prefix("Dark")?)?;
    Some(Colors {
        accent,
        chosen: [accent, tinted(accent, -50)],
        bar: [0xbf, 0xbf, 0xbf, 255],
    })
}

/// Whether this is a built-in style. Timelines in a style of the workbook are drawn like new ones.
pub fn draws_style(style: &str) -> bool {
    colors(style, None).is_some()
}

/// The color at a part of the way down a bar. Excel eases in and out and mixes light, not numbers.
fn eased(a: [u8; 3], b: [u8; 3], share: f64) -> [u8; 3] {
    let share = share * share * 2f64.mul_add(-share, 3.);
    let linear = |v: u8| {
        let v = f64::from(v) / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    [0, 1, 2].map(|i| {
        let (a, b) = (linear(a[i]), linear(b[i]));
        let light = (b - a).mul_add(share, a);
        let v = if light <= 0.003_130_8 {
            light * 12.92
        } else {
            1.055f64.mul_add(light.powf(1. / 2.4), -0.055)
        };
        (v * 255.).round() as u8
    })
}

/// The width of one day.
fn day_width(level: TimelineLevel) -> f64 {
    let points = match level {
        TimelineLevel::Years => 0.1115,
        TimelineLevel::Quarters => 0.2825,
        TimelineLevel::Months => 1.2,
        TimelineLevel::Days => 22.5,
    };
    points * PT
}

fn level_name(level: TimelineLevel) -> &'static str {
    match level {
        TimelineLevel::Years => "YEARS",
        TimelineLevel::Quarters => "QUARTERS",
        TimelineLevel::Months => "MONTHS",
        TimelineLevel::Days => "DAYS",
    }
}

/// How far the line below the caption, the caption and the button move down. Excel makes room for the
/// taller fonts of East Asian characters, whatever font the workbook has.
fn grown(timeline: &Timeline) -> [f64; 3] {
    let any = |ranges: &[std::ops::RangeInclusive<char>]| {
        let mut all = timeline.caption.chars();
        all.any(|c| ranges.iter().any(|range| range.contains(&c)))
    };
    let points = if timeline.caption.is_empty() {
        [-0.7, 0., -1.]
    } else if any(&[
        '\u{3040}'..='\u{30ff}',
        '\u{3400}'..='\u{4dbf}',
        '\u{4e00}'..='\u{9fff}',
        '\u{f900}'..='\u{faff}',
        '\u{20000}'..='\u{3ffff}',
    ]) {
        [8.6, 5.4, 4.8]
    } else if any(&[
        '\u{1100}'..='\u{11ff}',
        '\u{3130}'..='\u{318f}',
        '\u{ac00}'..='\u{d7af}',
    ]) {
        [6.2, 3.8, 3.3]
    } else {
        [0.; 3]
    };
    points.map(|v| v * PT)
}

/// How far everything below the caption moves up when it is hidden, or down when it is tall.
fn lift(timeline: &Timeline) -> f64 {
    if timeline.header {
        -grown(timeline)[0]
    } else {
        HEADER
    }
}

/// The part of a bar that lies between the margins.
fn bar(timeline: &Timeline, start: i32, period: &Period, width: f64) -> Option<Area> {
    let day = day_width(timeline.level);
    let x = LEFT + f64::from(period.first - start) * day;
    let end = LEFT + f64::from(period.last + 1 - start) * day - GAP;
    let [top, bottom] = BARS.map(|y| y - lift(timeline));
    let area = [x.max(LEFT), top, end.min(width - LEFT), bottom];
    (area[0] < area[2]).then_some(area)
}

fn start(timeline: &Timeline, periods: &[Period]) -> i32 {
    let first = periods.first().map_or(0, |period| period.first);
    let last = periods.last().map_or(first, |period| period.last);
    timeline.first.unwrap_or(first).clamp(first, last)
}

/// The days of the period at a place inside the timeline.
pub(crate) fn period_at(
    timeline: &Timeline,
    periods: &[Period],
    [width, _]: [f64; 2],
    at: [f64; 2],
) -> Option<[i32; 2]> {
    let start = start(timeline, periods);
    let found = periods
        .iter()
        .find(|period| bar(timeline, start, period, width).is_some_and(|area| inside(area, at)))?;
    Some([found.first, found.last])
}

fn scrollbar(look: &mut Look, timeline: &Timeline, periods: &[Period], width: f64, track: [u8; 4]) {
    let [top, bottom] = SCROLL.map(|y| y - lift(timeline));
    let right = width - LEFT;
    let (from, to) = (LEFT + ARROW + 1.44 * PT, right - ARROW - 1.44 * PT);
    if from >= to {
        return;
    }
    let (Some(first), Some(last)) = (periods.first(), periods.last()) else {
        return;
    };
    let days = f64::from(last.last + 1 - first.first);
    let view = ((right - LEFT) / day_width(timeline.level)).min(days);
    let scrolled = f64::from(start(timeline, periods) - first.first).min(days - view);
    look.face([from, top + 2.94 * PT, to, bottom - 3.06 * PT], track);
    let thumb = from + (to - from) * scrolled / days;
    let size = (to - from) * view / days;
    look.frame([thumb, top, thumb + size, bottom], WHITE, 0.75, LINE);
    let middle = (top + bottom) / 2.;
    for (x, forward) in [(LEFT, false), (right - ARROW, true)] {
        look.frame([x, top, x + ARROW, bottom], WHITE, 0.75, LINE);
        let (near, far) = (x + 3.78 * PT, x + 7.5 * PT);
        let (tip, back) = if forward { (far, near) } else { (near, far) };
        let corners = [
            [tip, middle],
            [back, middle - 3. * PT],
            [back, middle + 3. * PT],
        ];
        look.polygon(&corners, SIGN);
    }
}

pub(crate) fn look(
    model: &Model,
    (timeline, theme): (&Timeline, Option<&Theme>),
    [width, height]: [f64; 2],
    fonts: &mut Fonts,
    style: &TextStyle,
    screen: bool,
) -> Result<Look> {
    let periods = periods(model, timeline)?;
    let chosen = chosen(model, timeline)?;
    let system = model.calculation_settings().date_system;
    let colors = colors(&timeline.style, theme)
        .or_else(|| colors(Timeline::STYLE, theme))
        .ok_or(ModelError::InvalidLocation)?;
    let (accent, lift) = (opaque(colors.accent), lift(timeline));
    let mut look = Look::default();
    let half = 0.375 * PT;
    look.frame(
        [half, half, width - half, height - half],
        WHITE,
        0.75,
        accent,
    );
    let inner = [LEFT, 0., width - LEFT, height];
    let mut writer = Writer {
        fonts,
        style: style.clone(),
    };
    if timeline.header {
        let [line, text, button_down] = grown(timeline);
        let line = HEADER + line;
        look.face([LEFT, line - half, width - LEFT, line + half], accent);
        if !timeline.caption.is_empty() {
            writer.style.style.weight = 700;
            writer.style.size_emu = (11. * PT) as i64;
            let label = if screen {
                let area = [LEFT, 0., (width - BUTTON[0]).max(LEFT), height];
                writer.short_label(&timeline.caption, LEFT, 0., BLACK, area)?
            } else {
                writer.label(&timeline.caption, LEFT, 0., BLACK, inner)?
            };
            look.labels.push(label.on(12.7 * PT + text));
            writer.style = style.clone();
        }
        if screen {
            button(&mut look, width, button_down, chosen.is_some());
        }
    }
    let dark = opaque(tinted(colors.accent, -25));
    writer.style.size_emu = (10. * PT) as i64;
    if timeline.label {
        let label = writer.label(&caption(system, chosen)?, LEFT, 0., dark, inner)?;
        look.labels.push(label.on(LABEL - lift));
    }
    writer.style.size_emu = (9. * PT) as i64;
    if timeline.scale {
        let mut label = writer.label(level_name(timeline.level), 0., 0., TEXT, inner)?;
        label.at[0] = width - 16.5 * PT - advance(&label);
        look.labels.push(label.on(LABEL - lift));
        let (x, y) = (width - 14.34 * PT, LABEL - lift - 4.3 * PT);
        let corners = [[x, y], [x + 5.28 * PT, y], [x + 2.64 * PT, y + 3. * PT]];
        look.polygon(&corners, [0xb2, 0xb2, 0xb2, 255]);
    }
    let start = start(timeline, &periods);
    let mut headed = false;
    for period in &periods {
        let Some(area) = bar(timeline, start, period, width) else {
            continue;
        };
        // All time is a choice of every period, on the screen and in print.
        let inside =
            chosen.is_none_or(|[first, last]| first <= period.first && period.last <= last);
        if inside {
            // Chosen periods also fill the gap behind them.
            let [x0, top, x1, bottom] = area;
            let end = (x1 + GAP).min(width - LEFT);
            look.face([x0, top, end, bottom], opaque(tinted(colors.accent, 40)));
            let [light, dark] = colors.chosen;
            look.gradient(area, |share| eased(light, dark, share));
        } else {
            look.face(area, colors.bar);
        }
        // A scrolled period keeps its text at its own start, where the margin cuts it off.
        let x = LEFT + f64::from(period.first - start) * day_width(timeline.level) + 0.75 * PT;
        let label = writer.label(&period.label, x, 0., TEXT, inner)?;
        look.labels.push(label.on(NAMES - lift));
        let heading = match &period.heading {
            Some(heading) => Some(heading.clone()),
            // The first period that is not cut off repeats the heading of those scrolled out.
            None if !headed && period.first >= start && timeline.level != TimelineLevel::Years => {
                let (year, month, _) = date(system, period.first)?;
                Some(if timeline.level == TimelineLevel::Days {
                    let name = MONTHS[usize::from(month) - 1].to_uppercase();
                    format!("{name} {year}")
                } else {
                    year.to_string()
                })
            }
            None => None,
        };
        if let Some(heading) = heading {
            let label = writer.label(&heading, x, 0., TEXT, inner)?;
            look.labels.push(label.on(HEADING - lift));
        }
        headed |= period.first >= start;
    }
    if timeline.scrollbar {
        let track = opaque(lit(colors.accent, 90));
        scrollbar(&mut look, timeline, &periods, width, track);
    }
    Ok(look)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines, chosen time, track, gap and the bar at six heights, from the PDF output of Excel.
    const MEASURED: [(&str, [u32; 10]); 12] = [
        (
            "Light1",
            [
                0x15_6082, 0x10_4861, 0xd3_edf8, 0x44_b3e1, 0x80_c8e7, 0x79_c0df, 0x62_a3c1,
                0x38_7696, 0x24_6889, 0x19_6183,
            ],
        ),
        (
            "Light2",
            [
                0xe9_7132, 0xbe_5014, 0xfa_dfd1, 0xf1_a983, 0xf6_c3a8, 0xf5_bda0, 0xf0_a483,
                0xeb_8151, 0xea_763e, 0xe9_7235,
            ],
        ),
        (
            "Light3",
            [
                0x19_6b24, 0x12_501a, 0xd6_f5da, 0x47_d359, 0x80_de8b, 0x79_d584, 0x62_b46b,
                0x38_8341, 0x27_732f, 0x1c_6c27,
            ],
        ),
        (
            "Light4",
            [
                0x0f_9ed5, 0x0c_769e, 0xcf_effc, 0x61_cbf3, 0x90_d9f6, 0x89_d4f3, 0x6e_c1e8,
                0x3d_a8da, 0x25_a1d7, 0x15_9fd5,
            ],
        ),
        (
            "Light5",
            [
                0xa0_2b93, 0x78_2170, 0xf4_d7f1, 0xd8_6dcd, 0xe1_9ada, 0xdb_93d4, 0xc7_78be,
                0xab_499f, 0xa4_3797, 0xa1_2d94,
            ],
        ),
        (
            "Light6",
            [
                0x4e_a72e, 0x3c_7d22, 0xdf_f4d7, 0x8e_d973, 0xb1_e39e, 0xaa_de97, 0x8f_ca7b,
                0x64_b14c, 0x56_aa3a, 0x50_a830,
            ],
        ),
        (
            "Dark1",
            [
                0x15_6082, 0x10_4861, 0xd3_edf8, 0x44_b3e1, 0x15_5e80, 0x15_5b7b, 0x12_4d69,
                0x0b_3a4d, 0x0b_3345, 0x0b_3141,
            ],
        ),
        (
            "Dark2",
            [
                0xe9_7132, 0xbe_5014, 0xfa_dfd1, 0xf1_a983, 0xe5_6f31, 0xdc_6a2e, 0xbe_5a25,
                0x92_4117, 0x85_3912, 0x7f_360f,
            ],
        ),
        (
            "Dark3",
            [
                0x19_6b24, 0x12_501a, 0xd7_f4db, 0x47_d359, 0x19_6923, 0x17_6522, 0x15_561e,
                0x0f_3f15, 0x0f_3812, 0x0f_3612,
            ],
        ),
        (
            "Dark4",
            [
                0x0f_9ed5, 0x0c_769e, 0xcf_effc, 0x61_cbf3, 0x0f_9bd1, 0x0f_95c9, 0x0b_7fab,
                0x0b_5f7f, 0x00_5470, 0x00_506b,
            ],
        ),
        (
            "Dark5",
            [
                0xa0_2b93, 0x78_2170, 0xf4_d7f1, 0xd8_6dcd, 0x9d_2b90, 0x97_298b, 0x81_2377,
                0x61_1958, 0x56_174f, 0x52_154b,
            ],
        ),
        (
            "Dark6",
            [
                0x4e_a72e, 0x3c_7d22, 0xdf_f4d7, 0x8e_d973, 0x4c_a42d, 0x49_9d2c, 0x3f_8625,
                0x2e_631c, 0x2a_5919, 0x28_5417,
            ],
        ),
    ];

    #[test]
    fn every_built_in_style_has_the_colors_of_excel() {
        for (name, measured) in MEASURED {
            let colors = colors(&format!("TimeSlicerStyle{name}"), None).unwrap();
            let [top, bottom] = colors.chosen;
            let down = [0.14, 0.26, 0.5, 0.76, 0.88, 0.975];
            let own = [
                colors.accent,
                tinted(colors.accent, -25),
                lit(colors.accent, 90),
                tinted(colors.accent, 40),
            ];
            let bars = down.map(|share| eased(top, bottom, share));
            for (at, (own, seen)) in own.iter().chain(&bars).zip(measured).enumerate() {
                let [_, seen @ ..] = seen.to_be_bytes();
                let limit = match (name, at) {
                    (_, 0..4) => 2,
                    // Excel cuts the red of this one off at zero.
                    ("Dark4", _) => 8,
                    _ => 5,
                };
                let near = own.iter().zip(seen).all(|(a, b)| a.abs_diff(b) <= limit);
                assert!(near, "{name} {at}: {own:02x?} instead of {seen:02x?}");
            }
        }
        assert!(!draws_style("TimeSlicerStyleLight7"));
        assert!(!draws_style("My style"));
    }
}
