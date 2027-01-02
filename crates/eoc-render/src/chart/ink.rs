use super::{Builder, Point, Rect, Result, Shape};
use crate::{EMU_PER_LOGICAL_PX, text_style};
use eoc_model::format::{DateSystem, Locale, NumberFormat};
use eoc_model::{
    CalculatedValue, ChartColor, ChartFill, ChartLine, ChartShape, ChartText, ColorStop, Format,
    LineDash, Theme, ThemeFont,
};
use eoc_text::TextStyle;

pub(super) const PX_PER_PT: f64 = 96. / 72.;

/// A linear gradient between two points of the output image.
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    pub start: Point,
    pub end: Point,
    pub stops: Vec<ColorStop>,
}

#[derive(Clone, Debug)]
pub(super) enum Ink {
    None,
    Solid([u8; 4]),
    Linear { angle: i32, stops: Vec<ColorStop> },
}

impl Ink {
    /// The one color that stands for the fill in small marks and labels.
    pub fn plain(&self) -> Option<[u8; 4]> {
        match self {
            Self::None => None,
            Self::Solid(rgba) => Some(*rgba),
            Self::Linear { stops, .. } => stops.first().map(|stop| stop.rgba),
        }
    }

    pub fn gradient(&self, area: Rect) -> Option<Gradient> {
        let Self::Linear { angle, stops } = self else {
            return None;
        };
        let (dy, dx) = (f64::from(*angle) / 60_000.).to_radians().sin_cos();
        let (w, h) = (area.right - area.left, area.bottom - area.top);
        let half = (dx.abs() * w + dy.abs() * h) / 2.;
        let center = area.center();
        let at = |sign: f64| Point {
            x: center.x + sign * dx * half,
            y: center.y + sign * dy * half,
        };
        Some(Gradient {
            start: at(-1.),
            end: at(1.),
            stops: stops.clone(),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Pen {
    pub width: f64,
    pub rgba: [u8; 4],
    pub dash: Vec<f64>,
}

#[derive(Clone)]
pub(super) struct Font {
    pub style: TextStyle,
    pub em: f64,
    pub rgba: [u8; 4],
    /// Clockwise degrees.
    pub angle: Option<f64>,
}

// Lengths in line widths, ECMA-376 Part 1 §20.1.10.49.
fn dashes(value: LineDash) -> &'static [f64] {
    match value {
        LineDash::Solid => &[],
        LineDash::Dot => &[1., 3.],
        LineDash::Dash => &[4., 3.],
        LineDash::LongDash => &[8., 3.],
        LineDash::DashDot => &[4., 3., 1., 3.],
        LineDash::LongDashDot => &[8., 3., 1., 3.],
        LineDash::LongDashDotDot => &[8., 3., 1., 3., 1., 3.],
        LineDash::ShortDash => &[3., 1.],
        LineDash::ShortDot => &[1., 1.],
        LineDash::ShortDashDot => &[3., 1., 1., 1.],
        LineDash::ShortDashDotDot => &[3., 1., 1., 1., 1., 1.],
    }
}

/// Text of a number, or None when the format cannot show it.
pub(super) fn formatted(
    value: f64,
    code: &str,
    locale: Locale,
    system: DateSystem,
) -> Option<String> {
    let format = NumberFormat::parse(code).ok()?;
    let value = CalculatedValue::Number(value);
    Some(format.render(&value, locale, system).ok()?.text)
}

/// The name of a font, where the theme stands for its own Latin ones.
fn named<'a>(face: &'a Option<String>, theme: Option<&'a Theme>) -> Option<&'a str> {
    match face.as_deref()? {
        "+mn-lt" => theme.map(|t| t.minor.as_str()),
        "+mj-lt" => theme.map(|t| t.major.as_str()),
        name if name.starts_with('+') => None,
        name => Some(name),
    }
}

/// The script of Han characters in a chart of this language, as themes name it.
fn script(language: Option<&str>) -> &'static str {
    match language.map(str::to_ascii_lowercase).as_deref() {
        Some("zh-tw" | "zh-hk" | "zh-mo") => "Hant",
        Some(tag) if tag.starts_with("ja") => "Jpan",
        Some(tag) if tag.starts_with("ko") => "Hang",
        _ => "Hans",
    }
}

impl Builder<'_> {
    /// The color of a series or a slice that states none.
    pub(super) fn automatic(&self, index: usize) -> [u8; 4] {
        ChartColor::automatic(index)
            .resolve(self.theme)
            .unwrap_or_else(|| super::palette(index))
    }

    pub(super) fn ink(&self, fill: Option<&ChartFill>, otherwise: Ink) -> Ink {
        match fill {
            None => otherwise,
            Some(ChartFill::None) => Ink::None,
            Some(ChartFill::Solid(color)) => {
                color.resolve(self.theme).map_or(otherwise, Ink::Solid)
            }
            Some(ChartFill::Linear { angle, stops }) => {
                let stops: Option<Vec<_>> = stops
                    .iter()
                    .map(|(offset, color)| {
                        Some(ColorStop {
                            offset: *offset,
                            rgba: color.resolve(self.theme)?,
                        })
                    })
                    .collect();
                stops.map_or(otherwise, |stops| Ink::Linear {
                    angle: *angle,
                    stops,
                })
            }
        }
    }

    /// A line without a color takes `rgba`, and nothing is drawn when there is none.
    pub(super) fn pen(
        &self,
        line: Option<&ChartLine>,
        width: f64,
        rgba: Option<[u8; 4]>,
    ) -> Option<Pen> {
        let otherwise = rgba.map_or(Ink::None, Ink::Solid);
        let Some(line) = line else {
            return rgba.map(|rgba| Pen {
                width,
                rgba,
                dash: Vec::new(),
            });
        };
        let rgba = self.ink(line.fill.as_ref(), otherwise).plain()?;
        let width = line.width_emu.map_or(width, |w| {
            (f64::from(w) / EMU_PER_LOGICAL_PX as f64).max(0.5)
        });
        let dash = line.dash.map_or(&[][..], dashes);
        Some(Pen {
            width,
            rgba,
            dash: dash.iter().map(|n| n * width).collect(),
        })
    }

    /// `em` is the size in pixels when neither the element nor the chart states one.
    pub(super) fn font(&self, look: &ChartText, em: f64) -> Font {
        let merged = look.within(&self.chart.look.text);
        let mut style = self.style.clone();
        style.drawing = true;
        // A font for the script stands right behind the Latin one, which has no such characters.
        let heading = merged.latin.as_deref() == Some("+mj-lt");
        let script = || {
            let slot = if heading {
                ThemeFont::Major
            } else {
                ThemeFont::Minor
            };
            let fonts = self.scripts?;
            let own = script(self.chart.look.language.as_deref());
            fonts.get(slot, "ea").or_else(|| fonts.get(slot, own))
        };
        let faces = [
            (named(&merged.latin, self.theme), 0),
            (named(&merged.east_asian, self.theme).or_else(script), 1),
        ];
        for (name, place) in faces {
            if let Some(name) = name.filter(|name| !name.is_empty()) {
                style.families.retain(|family| family != name);
                let place = place.min(style.families.len());
                style.families.insert(place, name.to_owned());
            }
        }
        let format = Format {
            bold: merged.bold,
            italic: merged.italic,
            ..Format::default()
        };
        style = text_style(&style, &format);
        let ink = self.ink(merged.color.as_ref(), Ink::Solid(self.color));
        Font {
            style,
            em: merged
                .size_hundredths_pt
                .map_or(em, |size| f64::from(size) / 100. * PX_PER_PT),
            rgba: ink.plain().unwrap_or([0; 4]),
            angle: look.angle.map(|angle| f64::from(angle) / 60_000.),
        }
    }

    /// A filled and framed rectangle that belongs to the frame of the chart.
    pub(super) fn panel(&mut self, area: Rect, look: &ChartShape, radius: f64) -> Result<()> {
        let outline = || -> Vec<Point> {
            if radius <= 0. {
                return corners(area).to_vec();
            }
            let mut points = Vec::new();
            for (x, y, turn) in [
                (area.right - radius, area.top + radius, 0.),
                (area.right - radius, area.bottom - radius, 90.),
                (area.left + radius, area.bottom - radius, 180.),
                (area.left + radius, area.top + radius, 270.),
            ] {
                points.extend((0..=8).map(|i| {
                    super::paint::polar(
                        Point { x, y },
                        radius,
                        (turn + f64::from(i) * 11.25_f64).to_radians(),
                    )
                }));
            }
            points
        };
        let ink = self.ink(look.fill.as_ref(), Ink::None);
        if let Some(rgba) = ink.plain() {
            self.filled(
                Shape::Polygon(outline()),
                rgba,
                ink.gradient(area),
                None,
                None,
            )?;
        }
        if let Some(pen) = self.pen(look.line.as_ref(), 1., None) {
            self.stroke(outline(), true, &pen, None, None)?;
        }
        Ok(())
    }
}

pub(super) fn corners(area: Rect) -> [Point; 4] {
    [
        (area.left, area.top),
        (area.right, area.top),
        (area.right, area.bottom),
        (area.left, area.bottom),
    ]
    .map(|(x, y)| Point { x, y })
}
