// Microsoft CONVERT and OpenFormula 1.4 §6.16.18, tables 24–26. SI factors use NIST SP 811. Atomic units and mmHg keep the values of Excel (CODATA 2006).
use super::{Scalar, Value, error, number};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dimension {
    Mass,
    Length,
    Time,
    Pressure,
    Force,
    Energy,
    Power,
    Magnetism,
    Temperature,
    Volume,
    Area,
    Information,
    Speed,
}

use Dimension::*;

struct Unit {
    kind: Dimension,
    scale: f64,
    zero: f64,
    prefix_power: i32,
    /// The prefix of a kelvin.
    factor: f64,
}

fn base(kind: Dimension, scale: f64) -> Unit {
    Unit {
        kind,
        scale,
        zero: 0.0,
        prefix_power: 0,
        factor: 1.0,
    }
}

fn metric(kind: Dimension, scale: f64) -> Unit {
    Unit {
        prefix_power: 1,
        ..base(kind, scale)
    }
}

fn temperature(scale: f64, zero: f64) -> Unit {
    Unit {
        zero,
        ..base(Temperature, scale)
    }
}

const POUND: f64 = 0.453_592_37;
const GRAVITY: f64 = 9.806_65;
const LBF: f64 = POUND * GRAVITY;
const INCH: f64 = 0.0254;
const FOOT: f64 = 12.0 * INCH;
const SURVEY_FOOT: f64 = 1200.0 / 3937.0;
const MILE: f64 = 5280.0 * FOOT;
const DAY: f64 = 86_400.0;
const YEAR: f64 = 365.25 * DAY;
const LIGHT_YEAR: f64 = 299_792_458.0 * YEAR;
const HP: f64 = 550.0 * FOOT * LBF;
const US_GALLON: f64 = 231.0 * INCH * INCH * INCH;
const UK_GALLON: f64 = 0.004_546_09;
const RANKINE: f64 = 491.67;
const REAUMUR: f64 = 1.25;

fn power_unit(name: &str) -> Option<Unit> {
    let (kind, exponent, root) = if let Some(s) = name.strip_suffix('2') {
        (Area, 2, s)
    } else {
        (Volume, 3, name.strip_suffix('3')?)
    };
    let root = root.strip_suffix('^').unwrap_or(root);
    let scale = match root {
        "ang" => 1e-10,
        "ft" => FOOT,
        "in" => INCH,
        "ly" => LIGHT_YEAR,
        "m" => 1.0,
        "mi" => MILE,
        "Nmi" => 1852.0,
        "Pica" | "Picapt" | "picapt" => INCH / 72.0,
        "pica" => INCH / 6.0,
        "yd" => 3.0 * FOOT,
        _ => return None,
    };
    let mut unit = base(kind, scale.powi(exponent));
    if matches!(root, "m" | "ang") {
        unit.prefix_power = exponent;
    }
    Some(unit)
}

fn exact(name: &str) -> Option<Unit> {
    Some(match name {
        "g" => metric(Mass, 0.001),
        "sg" => base(Mass, LBF / FOOT),
        "lbm" => base(Mass, POUND),
        "u" => metric(Mass, 1.660_538_782e-27),
        "ozm" => base(Mass, POUND / 16.0),
        "grain" => base(Mass, POUND / 7000.0),
        "cwt" | "shweight" => base(Mass, POUND * 100.0),
        "uk_cwt" | "lcwt" | "hweight" => base(Mass, POUND * 112.0),
        "stone" => base(Mass, POUND * 14.0),
        "ton" => base(Mass, POUND * 2000.0),
        "uk_ton" | "LTON" | "brton" => base(Mass, POUND * 2240.0),

        "m" => metric(Length, 1.0),
        "mi" => base(Length, MILE),
        "Nmi" => base(Length, 1852.0),
        "in" => base(Length, INCH),
        "ft" => base(Length, FOOT),
        "yd" => base(Length, 3.0 * FOOT),
        "ang" => metric(Length, 1e-10),
        "ell" => base(Length, 45.0 * INCH),
        "ly" => metric(Length, LIGHT_YEAR),
        "parsec" | "pc" => metric(
            Length,
            149_597_870_691.0 / (std::f64::consts::PI / 648_000.0).tan(),
        ),
        "Picapt" | "Pica" | "picapt" => base(Length, INCH / 72.0),
        "pica" => base(Length, INCH / 6.0),
        "survey_mi" => base(Length, 5280.0 * SURVEY_FOOT),

        "yr" => base(Time, YEAR),
        "d" | "day" => base(Time, DAY),
        "hr" => base(Time, 3600.0),
        "mn" | "min" => base(Time, 60.0),
        "s" | "sec" => metric(Time, 1.0),

        "Pa" | "p" => metric(Pressure, 1.0),
        "atm" | "at" => metric(Pressure, 101_325.0),
        "SI_at" => metric(Pressure, 98_066.5),
        "mmHg" => metric(Pressure, 133.322),
        "psi" => base(Pressure, LBF / (INCH * INCH)),
        "Torr" => base(Pressure, 101_325.0 / 760.0),

        "N" => metric(Force, 1.0),
        "dyn" | "dy" => metric(Force, 1e-5),
        "lbf" => base(Force, LBF),
        "pond" => metric(Force, GRAVITY / 1000.0),

        "J" => metric(Energy, 1.0),
        "e" => metric(Energy, 1e-7),
        "c" => metric(Energy, 4.184),
        "cal" => metric(Energy, 4.1868),
        "eV" | "ev" => metric(Energy, 1.602_176_487e-19),
        "HPh" | "hh" => base(Energy, HP * 3600.0),
        "Wh" | "wh" => metric(Energy, 3600.0),
        "flb" => base(Energy, FOOT * LBF),
        "BTU" | "btu" => base(Energy, 1_055.055_852_62),

        "HP" | "h" => base(Power, HP),
        "PS" => base(Power, 75.0 * GRAVITY),
        "W" | "w" => metric(Power, 1.0),

        "T" => metric(Magnetism, 1.0),
        "ga" => metric(Magnetism, 1e-4),

        "C" | "cel" => temperature(1.0, 0.0),
        "F" | "fah" => temperature(5.0 / 9.0, 32.0),
        "K" | "kel" => Unit {
            prefix_power: 1,
            ..temperature(1.0, 273.15)
        },
        "Rank" => temperature(5.0 / 9.0, RANKINE),
        "Reau" => temperature(REAUMUR, 0.0),

        "tsp" => base(Volume, US_GALLON / 768.0),
        "tspm" => base(Volume, 5e-6),
        "tbs" => base(Volume, US_GALLON / 256.0),
        "oz" => base(Volume, US_GALLON / 128.0),
        "cup" => base(Volume, US_GALLON / 16.0),
        "pt" | "us_pt" => base(Volume, US_GALLON / 8.0),
        "uk_pt" => base(Volume, UK_GALLON / 8.0),
        "qt" => base(Volume, US_GALLON / 4.0),
        "uk_qt" => base(Volume, UK_GALLON / 4.0),
        "gal" => base(Volume, US_GALLON),
        "uk_gal" => base(Volume, UK_GALLON),
        "l" | "L" | "lt" => metric(Volume, 0.001),
        "barrel" => base(Volume, 42.0 * US_GALLON),
        "bushel" => base(Volume, 2150.42 * INCH.powi(3)),
        "GRT" | "regton" => base(Volume, 100.0 * FOOT.powi(3)),
        "MTON" => base(Volume, 40.0 * FOOT.powi(3)),

        "uk_acre" => base(Area, 43_560.0 * FOOT.powi(2)),
        "us_acre" => base(Area, 43_560.0 * SURVEY_FOOT.powi(2)),
        "ar" => metric(Area, 100.0),
        "ha" => base(Area, 10_000.0),
        "Morgen" => base(Area, 2500.0),

        "bit" => metric(Information, 1.0),
        "byte" => metric(Information, 8.0),

        "admkn" => base(Speed, 6080.0 * FOOT / 3600.0),
        "kn" => base(Speed, 1852.0 / 3600.0),
        "m/h" | "m/hr" => metric(Speed, 1.0 / 3600.0),
        "m/s" | "m/sec" => metric(Speed, 1.0),
        "mph" => base(Speed, MILE / 3600.0),
        _ => return power_unit(name),
    })
}

fn prefix(name: &str) -> Option<(&str, f64)> {
    let (first, rest) = name.split_at_checked(1)?;
    if let Some(unit) = rest.strip_prefix('i')
        && matches!(unit, "bit" | "byte")
        && let Some(n) = "kMGTPEZY".find(if first == "K" { "k" } else { first })
    {
        return Some((unit, 1024.0_f64.powi(n as i32 + 1)));
    }
    if let Some(rest) = name.strip_prefix("da") {
        return Some((rest, 10.0));
    }
    let scale = match first {
        "Y" => 1e24,
        "Z" => 1e21,
        "E" => 1e18,
        "P" => 1e15,
        "T" => 1e12,
        "G" => 1e9,
        "M" => 1e6,
        "k" => 1e3,
        "h" => 1e2,
        "e" => 1e1,
        "d" => 1e-1,
        "c" => 1e-2,
        "m" => 1e-3,
        "u" => 1e-6,
        "n" => 1e-9,
        "p" => 1e-12,
        "f" => 1e-15,
        "a" => 1e-18,
        "z" => 1e-21,
        "y" => 1e-24,
        _ => return None,
    };
    Some((rest, scale))
}

/// The unit of the exact name, then the one of a prefix and a shorter name.
fn lookup(arg: &Value) -> Scalar<[Option<Unit>; 2]> {
    let name = match arg {
        Value::Text(name) => name,
        Value::Boolean(_) => return Err(error("#VALUE!")),
        Value::Error(_) => return Err(arg.clone()),
        _ => return Err(error("#N/A")),
    };
    let prefixed = |(root, multiplier): (&str, f64)| {
        let mut unit = exact(root).filter(|unit| unit.prefix_power != 0)?;
        if unit.kind == Temperature {
            unit.factor = multiplier;
        } else {
            unit.scale *= multiplier.powi(unit.prefix_power);
        }
        Some(unit)
    };
    let deci = name.strip_prefix('d').map(|rest| (rest, 0.1));
    Ok([
        exact(name),
        prefix(name)
            .and_then(prefixed)
            .or_else(|| deci.and_then(prefixed)),
    ])
}

pub(super) fn convert(args: &[Value], culture: super::Culture) -> Scalar<Value> {
    let value = super::plain(&args[0], culture)?;
    let sources = lookup(&args[1])?;
    let targets = lookup(&args[2])?;
    let pair = sources.iter().flatten().find_map(|from| {
        let to = targets.iter().flatten().find(|to| to.kind == from.kind)?;
        Some((from, to))
    });
    let (from, to) = pair.ok_or_else(|| error("#N/A"))?;
    // Excel forgets the prefix of a kelvin beside Rankine and Réaumur degrees, except from Rankine to kelvin.
    let forgets = from.kind == Temperature
        && (to.zero == RANKINE || to.scale == REAUMUR || from.scale == REAUMUR);
    let prefix = |unit: &Unit| if forgets { 1.0 } else { unit.factor };
    // Scales that share their zero need no detour through another one.
    if (from.zero * from.scale - to.zero * to.scale).abs() < 1e-9 {
        let (from, to) = (from.scale * prefix(from), to.scale * prefix(to));
        return Ok(number(if from == to {
            value
        } else {
            value * (from / to)
        }));
    }
    Ok(number(
        ((value * prefix(from) - from.zero) * (from.scale / to.scale) + to.zero) / prefix(to),
    ))
}
