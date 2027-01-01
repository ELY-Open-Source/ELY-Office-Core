//! Formulas of property animations: MS-PPT §2.8.32 and ODF 1.4 Part 3 §19.6.
use super::Result;
use crate::ModelError;

const MAX_DEPTH: usize = 64;
const MAX_STEPS: usize = 4096;

/// Position of the center and size as fractions of the page, and the angle in degrees.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AnimatedBox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub angle: f64,
}

/// What a formula can refer to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FormulaInput {
    /// The interpolated value, written `$`.
    pub value: f64,
    /// The object as the page lays it out, written `#ppt_x`.
    pub resting: AnimatedBox,
    /// The object as earlier animations left it, written `ppt_x`.
    pub current: AnimatedBox,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Field {
    X,
    Y,
    Width,
    Height,
    Angle,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Number(f64),
    Value,
    Resting(Field),
    Current(Field),
    Negate,
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    Power,
    One(fn(f64) -> f64),
    Two(fn(f64, f64) -> f64),
}

/// A checked formula in the order in which it is calculated.
#[derive(Clone, Debug)]
pub struct AnimationFormula {
    steps: Vec<Step>,
}

fn field(name: &str) -> Option<Field> {
    Some(match name {
        "ppt_x" => Field::X,
        "ppt_y" => Field::Y,
        "ppt_w" => Field::Width,
        "ppt_h" => Field::Height,
        "ppt_r" | "r" | "style.rotation" => Field::Angle,
        _ => return None,
    })
}

fn one(name: &str) -> Option<fn(f64) -> f64> {
    Some(match name {
        "abs" => f64::abs,
        "acos" => f64::acos,
        "asin" => f64::asin,
        "atan" => f64::atan,
        "ceil" => f64::ceil,
        "cos" => f64::cos,
        "cosh" => f64::cosh,
        "deg" => f64::to_degrees,
        "exp" => f64::exp,
        "floor" => f64::floor,
        "ln" => f64::ln,
        "rad" => f64::to_radians,
        "sin" => f64::sin,
        "sinh" => f64::sinh,
        "sqrt" => f64::sqrt,
        "tan" => f64::tan,
        "tanh" => f64::tanh,
        _ => return None,
    })
}

fn two(name: &str) -> Option<fn(f64, f64) -> f64> {
    match name {
        "max" => Some(f64::max),
        "min" => Some(f64::min),
        _ => None,
    }
}

impl AnimatedBox {
    fn get(&self, field: Field) -> f64 {
        match field {
            Field::X => self.x,
            Field::Y => self.y,
            Field::Width => self.width,
            Field::Height => self.height,
            Field::Angle => self.angle,
        }
    }
}

struct Parser<'a> {
    rest: &'a str,
    steps: Vec<Step>,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn eat(&mut self, symbol: char) -> bool {
        self.rest = self.rest.trim_start();
        match self.rest.strip_prefix(symbol) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn expect(&mut self, symbol: char) -> Result<()> {
        if self.eat(symbol) {
            Ok(())
        } else {
            Err(ModelError::InvalidAnimation)
        }
    }

    fn push(&mut self, step: Step) -> Result<()> {
        if self.steps.len() == MAX_STEPS {
            return Err(ModelError::ResourceLimit);
        }
        self.steps.push(step);
        Ok(())
    }

    fn formula(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(ModelError::ResourceLimit);
        }
        self.term()?;
        loop {
            let step = if self.eat('+') {
                Step::Add
            } else if self.eat('-') {
                Step::Subtract
            } else {
                break;
            };
            self.term()?;
            self.push(step)?;
        }
        self.depth -= 1;
        Ok(())
    }

    fn term(&mut self) -> Result<()> {
        self.power()?;
        loop {
            let step = if self.eat('*') {
                Step::Multiply
            } else if self.eat('/') {
                Step::Divide
            } else if self.eat('%') {
                Step::Remainder
            } else {
                return Ok(());
            };
            self.power()?;
            self.push(step)?;
        }
    }

    // The sign binds closer than the power, so -2^2 is 4.
    fn power(&mut self) -> Result<()> {
        self.unary()?;
        while self.eat('^') {
            self.unary()?;
            self.push(Step::Power)?;
        }
        Ok(())
    }

    fn unary(&mut self) -> Result<()> {
        if self.eat('-') {
            self.factor()?;
            return self.push(Step::Negate);
        }
        self.eat('+');
        self.factor()
    }

    fn factor(&mut self) -> Result<()> {
        if self.eat('(') {
            self.formula()?;
            return self.expect(')');
        }
        if self.eat('$') {
            return self.push(Step::Value);
        }
        if self.eat('#') {
            let name = self.name();
            let field = field(name).ok_or(ModelError::InvalidAnimation)?;
            return self.push(Step::Resting(field));
        }
        // PowerPoint writes `.1`, which its own grammar leaves out.
        if self
            .rest
            .starts_with(|c: char| c.is_ascii_digit() || c == '.')
        {
            return self.number();
        }
        let name = self.name();
        if let Some(field) = field(name) {
            return self.push(Step::Current(field));
        }
        match name {
            "pi" => return self.push(Step::Number(std::f64::consts::PI)),
            "e" => return self.push(Step::Number(std::f64::consts::E)),
            _ => {}
        }
        // `rand` is left out, as one moment of a show must always look the same.
        if let Some(function) = one(name) {
            self.expect('(')?;
            self.formula()?;
            self.expect(')')?;
            return self.push(Step::One(function));
        }
        let function = two(name).ok_or(ModelError::InvalidAnimation)?;
        self.expect('(')?;
        self.formula()?;
        self.expect(',')?;
        self.formula()?;
        self.expect(')')?;
        self.push(Step::Two(function))
    }

    fn name(&mut self) -> &'a str {
        let end = self
            .rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.')))
            .unwrap_or(self.rest.len());
        let (name, rest) = self.rest.split_at(end);
        self.rest = rest;
        name
    }

    fn number(&mut self) -> Result<()> {
        let bytes = self.rest.as_bytes();
        let digits = |mut at: usize| {
            while bytes.get(at).is_some_and(u8::is_ascii_digit) {
                at += 1;
            }
            at
        };
        let mut end = digits(0);
        if bytes.get(end) == Some(&b'.') {
            end = digits(end + 1);
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
            let last = digits(end + 1 + sign);
            if last > end + 1 + sign {
                end = last;
            }
        }
        let (number, rest) = self.rest.split_at(end);
        let value = number.parse().map_err(|_| ModelError::InvalidAnimation)?;
        self.rest = rest;
        self.push(Step::Number(value))
    }
}

impl AnimationFormula {
    pub fn parse(text: &str) -> Result<Self> {
        let mut parser = Parser {
            rest: text,
            steps: Vec::new(),
            depth: 0,
        };
        parser.formula()?;
        if !parser.rest.trim().is_empty() {
            return Err(ModelError::InvalidAnimation);
        }
        Ok(Self {
            steps: parser.steps,
        })
    }

    /// None where the formula has no value, such as a division by zero.
    pub fn evaluate(&self, input: &FormulaInput) -> Option<f64> {
        let mut stack: Vec<f64> = Vec::with_capacity(8);
        for step in &self.steps {
            let value = match *step {
                Step::Number(value) => value,
                Step::Value => input.value,
                Step::Resting(field) => input.resting.get(field),
                Step::Current(field) => input.current.get(field),
                Step::Negate => -stack.pop()?,
                Step::One(function) => function(stack.pop()?),
                _ => {
                    let (b, a) = (stack.pop()?, stack.pop()?);
                    match *step {
                        Step::Add => a + b,
                        Step::Subtract => a - b,
                        Step::Multiply => a * b,
                        Step::Divide => a / b,
                        Step::Remainder => a % b,
                        Step::Power => a.powf(b),
                        Step::Two(function) => function(a, b),
                        _ => return None,
                    }
                }
            };
            stack.push(value);
        }
        stack.pop().filter(|value| value.is_finite())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INPUT: FormulaInput = FormulaInput {
        value: 0.25,
        resting: AnimatedBox {
            x: 0.5,
            y: 0.4,
            width: 0.2,
            height: 0.1,
            angle: 30.,
        },
        current: AnimatedBox {
            x: 0.7,
            y: 0.6,
            width: 0.3,
            height: 0.15,
            angle: 45.,
        },
    };

    fn value(text: &str) -> f64 {
        AnimationFormula::parse(text)
            .unwrap_or_else(|error| panic!("{text}: {error:?}"))
            .evaluate(&INPUT)
            .unwrap_or_else(|| panic!("{text} has no value"))
    }

    #[test]
    fn the_formulas_powerpoint_writes_have_their_published_meaning() {
        use std::f64::consts::PI;
        for (text, expected) in [
            ("#ppt_x", 0.5),
            ("ppt_x", 0.7),
            ("1+#ppt_h/2", 1.05),
            ("0-#ppt_w/2", -0.1),
            ("#ppt_y+.1", 0.5),
            ("-0.38*ppt_w", -0.114),
            ("#ppt_y-sin(pi*$)/3", 0.4 - (PI * 0.25).sin() / 3.),
            ("#ppt_w*sin(2.5*pi*$)", 0.2 * (2.5 * PI * 0.25).sin()),
            (
                "ppt_x+-0.0500*(ppt_x*0.9511+(1-ppt_y)*0.3090)",
                0.7 - 0.05 * (0.7 * 0.9511 + 0.4 * 0.309),
            ),
            (
                "#ppt_y+(sin(-2*pi*(1-$))*-#ppt_x+cos(-2*pi*(1-$))*(1-#ppt_y))*(1-$)",
                0.4 + ((-1.5 * PI).sin() * -0.5 + (-1.5 * PI).cos() * 0.6) * 0.75,
            ),
            (" ( style.rotation ) ", 45.),
        ] {
            assert!((value(text) - expected).abs() < 1e-12, "{text}");
        }
    }

    #[test]
    fn operators_follow_the_published_order() {
        for (text, expected) in [
            ("2+3*4", 14.),
            ("8/4/2", 1.),
            ("7%4*2", 6.),
            ("-2^2", 4.),
            ("2^3^2", 64.),
            ("1.5e2+1E-1", 150.1),
            ("max(1,min(5,3))", 3.),
            ("deg(pi)", 180.),
            ("e", std::f64::consts::E),
        ] {
            assert!((value(text) - expected).abs() < 1e-9, "{text}");
        }
    }

    #[test]
    fn anything_else_is_refused_and_no_value_is_made_up() {
        for text in [
            "", "1+", "(1", "1)", "1 2", "foo", "fill.on", "rand(1)", "sin 1", "min(1)", "1..2",
            "#", "$$", "log(2)",
        ] {
            assert_eq!(
                AnimationFormula::parse(text).err(),
                Some(ModelError::InvalidAnimation),
                "{text}"
            );
        }
        let deep = format!("{}1{}", "(".repeat(100), ")".repeat(100));
        assert_eq!(
            AnimationFormula::parse(&deep).err(),
            Some(ModelError::ResourceLimit)
        );
        for text in ["1/0", "sqrt(-1)", "ln(0)"] {
            let formula = AnimationFormula::parse(text).unwrap();
            assert_eq!(formula.evaluate(&INPUT), None, "{text}");
        }
    }
}
