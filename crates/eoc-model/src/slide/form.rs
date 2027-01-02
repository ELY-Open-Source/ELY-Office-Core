//! The outline of a shape as DrawingML describes it: formulas that give the points for any size.
//! ECMA-376 Part 1, 20.1.9 and 20.1.10.56.
use crate::{ColorStop, Fill, Segment, VectorPath};

const DEGREE: f64 = 60_000.;
const QUARTER: f64 = 90. * DEGREE;
const MAX_GUIDES: usize = 4_096;
const MAX_STEPS: usize = 65_536;

/// Names that every shape knows. `value` has to give them in this order.
const KNOWN: [&str; 43] = [
    "l", "t", "r", "b", "w", "h", "hc", "vc", "ls", "ss", "wd2", "wd3", "wd4", "wd5", "wd6", "wd8",
    "wd10", "wd12", "wd32", "hd2", "hd3", "hd4", "hd5", "hd6", "hd8", "hd10", "hd12", "ssd2",
    "ssd4", "ssd6", "ssd8", "ssd16", "ssd32", "cd2", "cd4", "cd8", "3cd4", "3cd8", "5cd8", "7cd8",
    "hd32", "ssd12", "cd3",
];

fn known(w: f64, h: f64) -> [f64; KNOWN.len()] {
    let (long, short) = (w.max(h), w.min(h));
    let turn = 4. * QUARTER;
    [
        0.,
        0.,
        w,
        h,
        w,
        h,
        w / 2.,
        h / 2.,
        long,
        short,
        w / 2.,
        w / 3.,
        w / 4.,
        w / 5.,
        w / 6.,
        w / 8.,
        w / 10.,
        w / 12.,
        w / 32.,
        h / 2.,
        h / 3.,
        h / 4.,
        h / 5.,
        h / 6.,
        h / 8.,
        h / 10.,
        h / 12.,
        short / 2.,
        short / 4.,
        short / 6.,
        short / 8.,
        short / 16.,
        short / 32.,
        turn / 2.,
        turn / 4.,
        turn / 8.,
        turn * 3. / 4.,
        turn * 3. / 8.,
        turn * 5. / 8.,
        turn * 7. / 8.,
        h / 32.,
        short / 12.,
        turn / 3.,
    ]
}

/// A number, or the place of a named value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operand {
    Number(i64),
    Named(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operator {
    MultiplyDivide,
    AddSubtract,
    AddDivide,
    Choose,
    Absolute,
    ArcTangent,
    CosineOfArcTangent,
    Cosine,
    Maximum,
    Minimum,
    Length,
    Pin,
    SineOfArcTangent,
    Sine,
    SquareRoot,
    Tangent,
    Value,
}

impl Operator {
    fn parse(name: &str) -> Option<(Self, usize)> {
        use Operator::*;
        Some(match name {
            "*/" => (MultiplyDivide, 3),
            "+-" => (AddSubtract, 3),
            "+/" => (AddDivide, 3),
            "?:" => (Choose, 3),
            "abs" => (Absolute, 1),
            "at2" => (ArcTangent, 2),
            "cat2" => (CosineOfArcTangent, 3),
            "cos" => (Cosine, 2),
            "max" => (Maximum, 2),
            "min" => (Minimum, 2),
            "mod" => (Length, 3),
            "pin" => (Pin, 3),
            "sat2" => (SineOfArcTangent, 3),
            "sin" => (Sine, 2),
            "sqrt" => (SquareRoot, 1),
            "tan" => (Tangent, 2),
            "val" => (Value, 1),
            _ => return None,
        })
    }

    fn name(self) -> (&'static str, usize) {
        use Operator::*;
        match self {
            MultiplyDivide => ("*/", 3),
            AddSubtract => ("+-", 3),
            AddDivide => ("+/", 3),
            Choose => ("?:", 3),
            Absolute => ("abs", 1),
            ArcTangent => ("at2", 2),
            CosineOfArcTangent => ("cat2", 3),
            Cosine => ("cos", 2),
            Maximum => ("max", 2),
            Minimum => ("min", 2),
            Length => ("mod", 3),
            Pin => ("pin", 3),
            SineOfArcTangent => ("sat2", 3),
            Sine => ("sin", 2),
            SquareRoot => ("sqrt", 1),
            Tangent => ("tan", 2),
            Value => ("val", 1),
        }
    }

    fn apply(self, [x, y, z]: [f64; 3]) -> f64 {
        use Operator::*;
        let angle = |v: f64| (v / DEGREE).to_radians();
        match self {
            MultiplyDivide => x * y / z,
            AddSubtract => x + y - z,
            AddDivide => (x + y) / z,
            Choose if x > 0. => y,
            Choose => z,
            Absolute => x.abs(),
            ArcTangent => y.atan2(x).to_degrees() * DEGREE,
            CosineOfArcTangent => x * z.atan2(y).cos(),
            Cosine => x * angle(y).cos(),
            Maximum => x.max(y),
            Minimum => x.min(y),
            Length => (x * x + y * y + z * z).sqrt(),
            Pin => y.min(z).max(x),
            SineOfArcTangent => x * z.atan2(y).sin(),
            Sine => x * angle(y).sin(),
            SquareRoot => x.sqrt(),
            Tangent => x * angle(y).tan(),
            Value => x,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormStep {
    Move([Operand; 2]),
    Line([Operand; 2]),
    /// Radii along x and y, the angle where the arc starts and how far it turns.
    Arc {
        radii: [Operand; 2],
        start: Operand,
        sweep: Operand,
    },
    Quadratic([[Operand; 2]; 2]),
    Cubic([[Operand; 2]; 3]),
    Close,
}

/// How a part of a shape changes the fill of the whole.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FormShade {
    None,
    #[default]
    Normal,
    Lighten,
    LightenLess,
    Darken,
    DarkenLess,
}

impl FormShade {
    /// The fill of this part. The shares are those of PowerPoint, which mixes the written colors.
    pub fn apply(self, fill: &Fill) -> Option<Fill> {
        let (goal, percent) = match self {
            Self::None => return None,
            Self::Normal => return Some(fill.clone()),
            Self::Lighten => (255, 40),
            Self::LightenLess => (255, 20),
            Self::Darken => (0, 40),
            Self::DarkenLess => (0, 20),
        };
        let mix = |[r, g, b, a]: [u8; 4]| {
            let [r, g, b] = [r, g, b]
                .map(|v| ((u32::from(v) * (100 - percent) + goal * percent + 50) / 100) as u8);
            [r, g, b, a]
        };
        let mut fill = fill.clone();
        match &mut fill {
            Fill::Solid(rgba) => *rgba = mix(*rgba),
            Fill::Linear { stops, .. }
            | Fill::Radial { stops, .. }
            | Fill::Center { stops, .. } => {
                for ColorStop { rgba, .. } in stops {
                    *rgba = mix(*rgba);
                }
            }
            Fill::Pattern {
                foreground,
                background,
                ..
            } => [*foreground, *background] = [mix(*foreground), mix(*background)],
            // How PowerPoint shades a picture is not measured.
            Fill::Picture(_) => {}
        }
        Some(fill)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FormPath {
    /// The width and height that the steps count in. Zero stands for that of the shape.
    pub size: [u64; 2],
    pub shade: FormShade,
    pub stroked: bool,
    pub steps: Vec<FormStep>,
}

/// One part of a shape at its size, measured from the top left corner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormPart {
    pub path: VectorPath,
    pub shade: FormShade,
    pub stroked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormLayout {
    pub parts: Vec<FormPart>,
    /// Left, top, right and bottom of the area for text.
    pub text: [i64; 4],
    pub sites: Vec<[i64; 2]>,
}

impl FormLayout {
    /// All parts as one path.
    pub fn outline(&self) -> VectorPath {
        let segments = self.parts.iter().flat_map(|part| &part.path.segments);
        VectorPath {
            segments: segments.copied().collect(),
            even_odd: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Form {
    names: Vec<Box<str>>,
    guides: Vec<(Operator, [Operand; 3])>,
    pub paths: Vec<FormPath>,
    /// None and an empty area stand for the whole shape.
    pub text: Option<[Operand; 4]>,
    pub sites: Vec<[Operand; 2]>,
}

/// Works in the units of the path. Only what it writes down is stretched to the shape, so an arc
/// keeps the angles that the file states, as in PowerPoint.
struct Pen {
    scale: [f64; 2],
    at: [f64; 2],
    start: [f64; 2],
    open: bool,
    segments: Vec<Segment>,
}

fn emu(v: f64) -> Option<i64> {
    (v.abs() <= i32::MAX as f64 * 64.).then(|| v.round() as i64)
}

fn whole([x, y]: [f64; 2]) -> Option<[i64; 2]> {
    Some([emu(x)?, emu(y)?])
}

fn zero(operand: Operand) -> bool {
    operand == Operand::Number(0)
}

impl Pen {
    fn place(&self, [x, y]: [f64; 2]) -> Option<[i64; 2]> {
        whole([x * self.scale[0], y * self.scale[1]])
    }

    fn begin(&mut self) -> Option<()> {
        if !self.open {
            // A step after a closed figure goes on from where that began.
            self.segments.push(Segment::Move(self.place(self.at)?));
            self.start = self.at;
            self.open = true;
        }
        Some(())
    }

    fn cubic(&mut self, [a, b, c]: [[f64; 2]; 3]) -> Option<()> {
        let step = Segment::Cubic(self.place(a)?, self.place(b)?, self.place(c)?);
        self.segments.push(step);
        self.at = c;
        Some(())
    }

    /// The angles are those seen from the center, so they are first brought to the circle that
    /// the ellipse is a stretched picture of.
    fn arc(&mut self, [rx, ry]: [f64; 2], start: f64, sweep: f64) -> Option<()> {
        let round = |angle: f64, [rx, ry]: [f64; 2]| {
            let turns = (angle / (4. * QUARTER)).round();
            let seen = (angle / DEGREE).to_radians() - turns * std::f64::consts::TAU;
            (rx * seen.sin()).atan2(ry * seen.cos()) + turns * std::f64::consts::TAU
        };
        if rx == 0. && ry == 0. || sweep == 0. {
            return Some(());
        }
        let (from, to) = if rx == 0. || ry == 0. {
            let plain = |angle: f64| (angle / DEGREE).to_radians();
            (plain(start), plain(start + sweep))
        } else {
            // A negative radius puts the start on the other side, and PowerPoint turns as usual.
            let size = [rx.abs(), ry.abs()];
            let turn = round(start + sweep, size) - round(start, size);
            let from = round(start, [rx, ry]);
            (from, from + turn)
        };
        let center = [self.at[0] - rx * from.cos(), self.at[1] - ry * from.sin()];
        let count = ((to - from).abs() / std::f64::consts::FRAC_PI_2)
            .ceil()
            .clamp(1., 64.);
        let step = (to - from) / count;
        let reach = 4. / 3. * (step / 4.).tan();
        let point = |angle: f64, along: f64| {
            let (sin, cos) = angle.sin_cos();
            [
                center[0] + rx * (cos - along * sin),
                center[1] + ry * (sin + along * cos),
            ]
        };
        for i in 0..count as u32 {
            let a = from + step * f64::from(i);
            let b = a + step;
            self.cubic([point(a, reach), point(b, -reach), point(b, 0.)])?;
        }
        Some(())
    }
}

impl Form {
    /// The number or named value that a file writes at this place.
    pub fn operand(&self, text: &str) -> Option<Operand> {
        let text = text.trim();
        if let Some(index) = self.names.iter().rposition(|name| **name == *text) {
            return u16::try_from(KNOWN.len() + index).ok().map(Operand::Named);
        }
        if let Some(index) = KNOWN.iter().position(|name| *name == text) {
            return Some(Operand::Named(index as u16));
        }
        text.parse().ok().map(Operand::Number)
    }

    /// Adds a named formula. It can use the names before it. None when it is not understood.
    pub fn guide(&mut self, name: &str, formula: &str) -> Option<()> {
        let mut words = formula.split_ascii_whitespace();
        let (operator, count) = Operator::parse(words.next()?)?;
        let mut operands = [Operand::Number(0); 3];
        for operand in operands.iter_mut().take(count) {
            *operand = self.operand(words.next()?)?;
        }
        if words.next().is_some() || self.guides.len() == MAX_GUIDES {
            return None;
        }
        self.guides.push((operator, operands));
        self.names.push(name.into());
        Some(())
    }

    /// How a file writes the operand.
    pub fn text(&self, operand: Operand) -> String {
        match operand {
            Operand::Number(n) => n.to_string(),
            Operand::Named(at) => {
                let at = usize::from(at);
                match at.checked_sub(KNOWN.len()) {
                    None => KNOWN[at].into(),
                    Some(own) => self.names.get(own).map_or("0", |name| name).into(),
                }
            }
        }
    }

    /// Names and formulas in the order in which they build on each other.
    pub fn formulas(&self) -> impl Iterator<Item = (&str, String)> {
        self.names
            .iter()
            .zip(&self.guides)
            .map(|(name, (operator, operands))| {
                let (mut text, count) = {
                    let (word, count) = operator.name();
                    (word.to_owned(), count)
                };
                for &operand in &operands[..count] {
                    text.push(' ');
                    text.push_str(&self.text(operand));
                }
                (&**name, text)
            })
    }

    /// The shape at this size. None when a formula has no result.
    pub fn layout(&self, [width, height]: [u64; 2]) -> Option<FormLayout> {
        let mut values = known(width as f64, height as f64).to_vec();
        fn value(values: &[f64], operand: Operand) -> Option<f64> {
            match operand {
                Operand::Number(n) => Some(n as f64),
                Operand::Named(at) => values.get(usize::from(at)).copied(),
            }
        }
        for &(operator, operands) in &self.guides {
            let mut read = [0.; 3];
            for (number, operand) in read.iter_mut().zip(operands) {
                *number = value(&values, operand)?;
            }
            let result = operator.apply(read);
            // Dividing by nothing happens in flat shapes, whose points then lie on the edge.
            values.push(if result.is_finite() { result } else { 0. });
        }
        let value = |operand| value(&values, operand);
        let steps = self
            .paths
            .iter()
            .map(|path| path.steps.len())
            .sum::<usize>();
        if steps > MAX_STEPS {
            return None;
        }
        let mut parts = Vec::with_capacity(self.paths.len());
        for path in &self.paths {
            let scale = |own: u64, full: u64| match own {
                0 => 1.,
                own => full as f64 / own as f64,
            };
            let mut pen = Pen {
                scale: [scale(path.size[0], width), scale(path.size[1], height)],
                at: [0.; 2],
                start: [0.; 2],
                open: false,
                segments: Vec::with_capacity(path.steps.len()),
            };
            let pair = |[x, y]: [Operand; 2]| Some([value(x)?, value(y)?]);
            for &step in &path.steps {
                match step {
                    FormStep::Move(to) => {
                        pen.at = pair(to)?;
                        pen.open = false;
                        pen.begin()?;
                    }
                    FormStep::Close => {
                        if pen.open {
                            pen.segments.push(Segment::Close);
                            pen.open = false;
                            pen.at = pen.start;
                        }
                    }
                    FormStep::Line(to) => {
                        pen.begin()?;
                        pen.at = pair(to)?;
                        pen.segments.push(Segment::Line(pen.place(pen.at)?));
                    }
                    FormStep::Quadratic([a, b]) => {
                        pen.begin()?;
                        let [a, b] = [pair(a)?, pair(b)?];
                        let step = Segment::Quadratic(pen.place(a)?, pen.place(b)?);
                        pen.segments.push(step);
                        pen.at = b;
                    }
                    FormStep::Cubic([a, b, c]) => {
                        pen.begin()?;
                        pen.cubic([pair(a)?, pair(b)?, pair(c)?])?;
                    }
                    FormStep::Arc {
                        radii,
                        start,
                        sweep,
                    } => {
                        pen.begin()?;
                        pen.arc(pair(radii)?, value(start)?, value(sweep)?)?;
                    }
                }
            }
            let drawn = pen
                .segments
                .iter()
                .any(|segment| !matches!(segment, Segment::Move(_) | Segment::Close));
            if drawn {
                parts.push(FormPart {
                    path: VectorPath {
                        segments: pen.segments,
                        even_odd: false,
                    },
                    shade: path.shade,
                    stroked: path.stroked,
                });
            }
        }
        let text = match self.text {
            None => [0, 0, width as i64, height as i64],
            // PowerPoint takes an empty area for the whole shape.
            Some(area) if area.into_iter().all(zero) => [0, 0, width as i64, height as i64],
            Some([l, t, r, b]) => [
                emu(value(l)?)?,
                emu(value(t)?)?,
                emu(value(r)?)?,
                emu(value(b)?)?,
            ],
        };
        let sites = self
            .sites
            .iter()
            .map(|&[x, y]| whole([value(x)?, value(y)?]))
            .collect::<Option<_>>()?;
        Some(FormLayout { parts, text, sites })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(guides: &[(&str, &str)]) -> Form {
        let mut form = Form::default();
        for (name, formula) in guides {
            form.guide(name, formula).unwrap();
        }
        form
    }

    fn result(formula: &str, size: [u64; 2]) -> i64 {
        let mut form = form(&[("x", formula)]);
        let x = form.operand("x").unwrap();
        form.sites = vec![[x, x]];
        form.layout(size).unwrap().sites[0][0]
    }

    #[test]
    fn every_operator_gives_the_result_of_the_standard() {
        for (formula, expected) in [
            ("*/ w 1 4", 1_000),
            ("+- w 10 h", 1_010),
            ("+/ w h 7", 1_000),
            ("?: 1 2 3", 2),
            ("?: 0 2 3", 3),
            ("abs -5", 5),
            ("at2 1 1", 45 * 60_000),
            ("at2 0 -7", -90 * 60_000),
            ("cat2 1000 3 4", 600),
            ("sat2 1000 3 4", 800),
            ("cos 1000 3600000", 500),
            ("sin 1000 1800000", 500),
            ("tan 1000 2700000", 1_000),
            ("max w h", 4_000),
            ("min w h", 3_000),
            ("mod 2 3 6", 7),
            ("pin 1 9 5", 5),
            ("pin 1 0 5", 1),
            ("sqrt 81", 9),
            ("val ss", 3_000),
            ("val ls", 4_000),
            ("val 3cd4", 270 * 60_000),
            ("val ssd16", 188),
            ("*/ 1 1 0", 0),
        ] {
            assert_eq!(result(formula, [4_000, 3_000]), expected, "{formula}");
            let form = form(&[("x", formula)]);
            assert_eq!(
                form.formulas().collect::<Vec<_>>(),
                [("x", formula.to_owned())]
            );
        }
    }

    #[test]
    fn known_names_and_values_stay_in_step() {
        let size = [3_840, 960];
        for name in KNOWN {
            let digits = name.rsplit_once('d').map(|(_, n)| n.parse::<u64>());
            let Some(Ok(part)) = digits else { continue };
            let whole = match name.trim_end_matches(|c: char| c.is_ascii_digit()) {
                "wd" => size[0],
                "hd" | "ssd" => size[1],
                cd => 21_600_000 * cd.trim_end_matches("cd").parse().unwrap_or(1),
            };
            assert_eq!(
                result(&format!("val {name}"), size),
                (whole / part) as i64,
                "{name}"
            );
        }
    }

    #[test]
    fn shaded_parts_get_the_colors_of_powerpoint() {
        // Read from a picture of 16.0.20625.
        use FormShade::*;
        for (shade, expected) in [
            (Normal, [0x15, 0x60, 0x82]),
            (Lighten, [0x73, 0xA0, 0xB4]),
            (LightenLess, [0x43, 0x7F, 0x9B]),
            (Darken, [0x0D, 0x3A, 0x4E]),
            (DarkenLess, [0x11, 0x4D, 0x69]),
        ] {
            let Some(Fill::Solid(rgba)) = shade.apply(&Fill::Solid([0x15, 0x60, 0x82, 77])) else {
                panic!()
            };
            assert_eq!(rgba[3], 77);
            for (a, b) in rgba.iter().zip(expected) {
                assert!(a.abs_diff(b) <= 1, "{shade:?} {rgba:?}");
            }
        }
        assert_eq!(FormShade::None.apply(&Fill::Solid([1; 4])), Option::None);
    }

    #[test]
    fn what_is_not_understood_is_refused() {
        let mut form = Form::default();
        for formula in ["", "val", "val later", "+- 1 2", "val 1 2", "log 3"] {
            assert_eq!(form.guide("x", formula), None, "{formula}");
        }
        assert_eq!(form.operand("x"), None);
    }

    #[test]
    fn a_later_guide_of_the_same_name_replaces_the_earlier_one() {
        let mut form = form(&[("a", "val 5"), ("a", "+- a 2 0")]);
        let a = form.operand("a").unwrap();
        form.sites = vec![[a, a]];
        assert_eq!(form.layout([1, 1]).unwrap().sites, [[7, 7]]);
    }

    #[test]
    fn rounded_corners_follow_the_shorter_side_at_every_size() {
        let mut form = form(&[("r1", "*/ ss 1 4"), ("x2", "+- r 0 r1")]);
        let [r1, x2, top, left, half, quarter] =
            ["r1", "x2", "t", "l", "cd2", "cd4"].map(|name| form.operand(name).unwrap());
        form.paths = vec![FormPath {
            stroked: true,
            steps: vec![
                FormStep::Move([left, r1]),
                FormStep::Arc {
                    radii: [r1, r1],
                    start: half,
                    sweep: quarter,
                },
                FormStep::Line([x2, top]),
                FormStep::Close,
                FormStep::Line([x2, r1]),
            ],
            ..Default::default()
        }];
        form.text = Some([r1, top, x2, r1]);
        for (size, r) in [([8_000, 4_000], 1_000), ([2_000, 9_000], 500)] {
            let layout = form.layout(size).unwrap();
            let end = size[0] as i64 - r;
            let k = (r as f64 * (1. - 0.552_284_75)).round() as i64;
            assert_eq!(
                layout.parts[0].path.segments,
                [
                    Segment::Move([0, r]),
                    Segment::Cubic([0, k], [k, 0], [r, 0]),
                    Segment::Line([end, 0]),
                    Segment::Close,
                    Segment::Move([0, r]),
                    Segment::Line([end, r]),
                ]
            );
            assert_eq!(layout.text, [r, 0, end, r]);
        }
    }

    #[test]
    fn angles_count_in_the_units_of_the_path_and_are_seen_from_the_center() {
        let number = Operand::Number;
        let form = Form {
            paths: vec![FormPath {
                size: [100, 100],
                steps: vec![
                    FormStep::Move([number(100), number(50)]),
                    FormStep::Arc {
                        radii: [number(50), number(50)],
                        start: number(0),
                        sweep: number(45 * 60_000),
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        };
        let layout = form.layout([40_000, 20_000]).unwrap();
        let Some(Segment::Cubic(.., [x, y])) = layout.parts[0].path.segments.last() else {
            panic!()
        };
        // 45 degrees of the circle, then stretched, as in PowerPoint's picture of this path.
        let d = std::f64::consts::FRAC_1_SQRT_2;
        let expected = [20_000. * (1. + d), 10_000. * (1. + d)].map(|v| v.round() as i64);
        assert_eq!([*x, *y], expected);
        let mut own = form.clone();
        own.paths[0].size = [0; 2];
        let [hc, vc, r] = ["hc", "vc", "r"].map(|name| own.operand(name).unwrap());
        own.paths[0].steps = vec![
            FormStep::Move([r, vc]),
            FormStep::Arc {
                radii: [hc, vc],
                start: number(0),
                sweep: number(45 * 60_000),
            },
        ];
        let layout = own.layout([40_000, 20_000]).unwrap();
        let Some(Segment::Cubic(.., [x, y])) = layout.parts[0].path.segments.last() else {
            panic!()
        };
        // Without a size of its own, the angle is the one seen on the ellipse.
        assert!((x - 20_000).abs_diff(y - 10_000) <= 1, "{x} {y}");
        let along = |v: i64, r: f64| (v as f64 / r).powi(2);
        let sum = along(x - 20_000, 20_000.) + along(y - 10_000, 10_000.);
        assert!((sum - 1.).abs() < 1e-3);
    }
}
