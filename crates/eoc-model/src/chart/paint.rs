use crate::{Theme, ThemeColor};

/// One step of a DrawingML color, in thousandths of a percent. ECMA-376 Part 1 §20.1.2.3.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ColorChange {
    Alpha(i32),
    AlphaModulate(i32),
    LuminanceModulate(i32),
    LuminanceOffset(i32),
    SaturationModulate(i32),
    SaturationOffset(i32),
    Shade(i32),
    Tint(i32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ColorSource {
    Rgb([u8; 3]),
    Theme(ThemeColor),
}

/// A color that keeps its link to the theme.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChartColor {
    pub source: ColorSource,
    pub changes: Vec<ColorChange>,
}

fn linear(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn encoded(v: f64) -> f64 {
    let v = v.clamp(0., 1.);
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    }
}

fn hsl([r, g, b]: [f64; 3]) -> [f64; 3] {
    let (high, low) = (r.max(g).max(b), r.min(g).min(b));
    let (light, delta) = ((high + low) / 2., high - low);
    if delta <= f64::EPSILON {
        return [0., 0., light];
    }
    let hue = if high == r {
        (g - b) / delta
    } else if high == g {
        (b - r) / delta + 2.
    } else {
        (r - g) / delta + 4.
    };
    [
        hue.rem_euclid(6.) / 6.,
        delta / (1. - (2. * light - 1.).abs()),
        light,
    ]
}

fn rgb([hue, saturation, light]: [f64; 3]) -> [f64; 3] {
    let light = light.clamp(0., 1.);
    let scale = saturation.clamp(0., 1.) * light.min(1. - light);
    [0., 8., 4.].map(|channel| {
        let phase = (channel + 12. * hue).rem_euclid(12.);
        light - scale * (phase - 3.).min(9. - phase).clamp(-1., 1.)
    })
}

impl ChartColor {
    pub fn rgb(value: [u8; 3]) -> Self {
        Self {
            source: ColorSource::Rgb(value),
            changes: Vec::new(),
        }
    }

    pub fn theme(slot: ThemeColor) -> Self {
        Self {
            source: ColorSource::Theme(slot),
            changes: Vec::new(),
        }
    }

    /// The color that Office gives the series or slice at this place.
    pub fn automatic(index: usize) -> Self {
        use ColorChange::{LuminanceModulate as Modulate, LuminanceOffset as Offset};
        // Office repeats the six accents in these variations.
        const CYCLE: [&[ColorChange]; 9] = [
            &[],
            &[Modulate(60_000)],
            &[Modulate(80_000), Offset(20_000)],
            &[Modulate(80_000)],
            &[Modulate(60_000), Offset(40_000)],
            &[Modulate(50_000)],
            &[Modulate(70_000), Offset(30_000)],
            &[Modulate(70_000)],
            &[Modulate(50_000), Offset(50_000)],
        ];
        const SLOTS: [ThemeColor; 6] = [
            ThemeColor::Accent1,
            ThemeColor::Accent2,
            ThemeColor::Accent3,
            ThemeColor::Accent4,
            ThemeColor::Accent5,
            ThemeColor::Accent6,
        ];
        Self::theme(SLOTS[index % 6]).with(CYCLE[index / 6 % 9])
    }

    pub fn with(mut self, changes: &[ColorChange]) -> Self {
        self.changes.extend_from_slice(changes);
        self
    }

    /// Straight sRGB with alpha. None when the theme does not define the slot.
    pub fn resolve(&self, theme: Option<&Theme>) -> Option<[u8; 4]> {
        use ColorChange::*;
        let base = match self.source {
            ColorSource::Rgb(value) => value,
            ColorSource::Theme(slot) => {
                let colors = &theme?.colors;
                let plain = match slot {
                    ThemeColor::Text1 => ThemeColor::Dark1,
                    ThemeColor::Text2 => ThemeColor::Dark2,
                    ThemeColor::Background1 => ThemeColor::Light1,
                    ThemeColor::Background2 => ThemeColor::Light2,
                    other => other,
                };
                *colors.get(&slot).or_else(|| colors.get(&plain))?
            }
        };
        let mut color = base.map(|v| f64::from(v) / 255.);
        let mut alpha = 1.;
        for &change in &self.changes {
            let part = |n: i32| f64::from(n) / 100_000.;
            let mut shift = |channel: usize, by: f64, add: f64| {
                let mut value = hsl(color);
                value[channel] = (value[channel] * by + add).clamp(0., 1.);
                color = rgb(value);
            };
            match change {
                Alpha(n) => alpha = part(n),
                AlphaModulate(n) => alpha *= part(n),
                LuminanceModulate(n) => shift(2, part(n), 0.),
                LuminanceOffset(n) => shift(2, 1., part(n)),
                SaturationModulate(n) => shift(1, part(n), 0.),
                SaturationOffset(n) => shift(1, 1., part(n)),
                Shade(n) => color = color.map(|v| encoded(linear(v) * part(n))),
                Tint(n) => color = color.map(|v| encoded(1. - (1. - linear(v)) * part(n))),
            }
        }
        let [r, g, b] = color.map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
        Some([r, g, b, (alpha.clamp(0., 1.) * 255.).round() as u8])
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ChartFill {
    None,
    Solid(ChartColor),
    /// Clockwise angle in 1/60000 of a degree and stops in thousandths of a percent.
    Linear {
        angle: i32,
        stops: Vec<(u32, ChartColor)>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineDash {
    Solid,
    Dot,
    Dash,
    LongDash,
    DashDot,
    LongDashDot,
    LongDashDotDot,
    ShortDash,
    ShortDot,
    ShortDashDot,
    ShortDashDotDot,
}

/// Every None leaves the choice to the application.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChartLine {
    pub width_emu: Option<u32>,
    pub fill: Option<ChartFill>,
    pub dash: Option<LineDash>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChartShape {
    pub fill: Option<ChartFill>,
    pub line: Option<ChartLine>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChartText {
    pub size_hundredths_pt: Option<u32>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub color: Option<ChartFill>,
    /// A family name, or a theme slot such as `+mn-lt`.
    pub latin: Option<String>,
    pub east_asian: Option<String>,
    /// Clockwise angle in 1/60000 of a degree.
    pub angle: Option<i32>,
}

impl ChartText {
    /// The values of `self` with gaps filled from the enclosing level.
    pub fn within(&self, outer: &Self) -> Self {
        Self {
            size_hundredths_pt: self.size_hundredths_pt.or(outer.size_hundredths_pt),
            bold: self.bold.or(outer.bold),
            italic: self.italic.or(outer.italic),
            color: self.color.clone().or_else(|| outer.color.clone()),
            latin: self.latin.clone().or_else(|| outer.latin.clone()),
            east_asian: self.east_asian.clone().or_else(|| outer.east_asian.clone()),
            angle: self.angle,
        }
    }
}
