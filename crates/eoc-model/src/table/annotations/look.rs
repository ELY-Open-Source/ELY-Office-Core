//! What a conditional format does to the look of a cell.
use super::SheetColor;
use crate::{BorderLine, CellFill, FillPattern, Format, Model};

type Rgb = [u8; 3];

/// The kind of a fill.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum RulePattern {
    Solid,
    /// Takes the fill of the cell away.
    Empty,
    Lines(FillPattern),
}

/// What a rule states of a fill. Each part that it leaves out comes from the next rule or the cell.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum RuleFill<C = SheetColor> {
    /// A plain color is the one behind a pattern.
    Plain {
        pattern: Option<RulePattern>,
        ink: Option<C>,
        paper: Option<C>,
    },
    Gradient(CellFill<C>),
}

impl From<Rgb> for RuleFill {
    fn from(rgb: Rgb) -> Self {
        Self::Plain {
            pattern: None,
            ink: None,
            paper: Some(rgb.into()),
        }
    }
}

impl<C: Copy> RuleFill<C> {
    fn map<D>(&self, color: impl Fn(C) -> D) -> RuleFill<D> {
        match self {
            Self::Plain {
                pattern,
                ink,
                paper,
            } => RuleFill::Plain {
                pattern: *pattern,
                ink: ink.map(&color),
                paper: paper.map(&color),
            },
            Self::Gradient(fill) => RuleFill::Gradient(fill.map(color)),
        }
    }

    /// The parts that this rule leaves out from a later one. A gradient leaves nothing out.
    fn before(self, later: Option<Self>) -> Self {
        match (self, later) {
            (
                Self::Plain {
                    pattern,
                    ink,
                    paper,
                },
                Some(Self::Plain {
                    pattern: kind,
                    ink: front,
                    paper: back,
                }),
            ) => Self::Plain {
                pattern: pattern.or(kind),
                ink: ink.or(front),
                paper: paper.or(back),
            },
            (first, _) => first,
        }
    }
}

impl RuleFill<Rgb> {
    /// The fill over that of the cell, whose pattern and colors stay where the rule states none.
    pub fn over(&self, own: Option<&CellFill>) -> Option<CellFill> {
        let (pattern, ink, paper) = match self {
            Self::Gradient(fill) => return Some(fill.clone()),
            Self::Plain {
                pattern,
                ink,
                paper,
            } => (*pattern, *ink, *paper),
        };
        let (kind, front, back) = match own {
            Some(CellFill::Solid(rgb)) => (RulePattern::Solid, None, Some(*rgb)),
            Some(CellFill::Pattern {
                pattern,
                ink,
                paper,
            }) => (RulePattern::Lines(*pattern), Some(*ink), Some(*paper)),
            _ => (RulePattern::Solid, None, None),
        };
        match pattern.unwrap_or(kind) {
            RulePattern::Empty => None,
            RulePattern::Solid => paper.or(ink).or(back).map(CellFill::Solid),
            RulePattern::Lines(pattern) => Some(CellFill::Pattern {
                pattern,
                ink: ink.or(front).unwrap_or([0; 3]),
                paper: paper.or(back).unwrap_or([255; 3]),
            }),
        }
    }
}

/// A line that a rule states for one side. An empty one takes the line of the cell away.
pub type RuleLine<C = SheetColor> = Option<Option<BorderLine<C>>>;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub struct RuleBorders<C = SheetColor> {
    pub left: RuleLine<C>,
    pub top: RuleLine<C>,
    pub right: RuleLine<C>,
    pub bottom: RuleLine<C>,
}

impl<C> RuleBorders<C> {
    fn map<D>(self, mut color: impl FnMut(C) -> D) -> RuleBorders<D> {
        let mut side = |line: RuleLine<C>| line.map(|line| line.map(|line| line.map(&mut color)));
        RuleBorders {
            left: side(self.left),
            top: side(self.top),
            right: side(self.right),
            bottom: side(self.bottom),
        }
    }

    fn before(self, later: Self) -> Self {
        Self {
            left: self.left.or(later.left),
            top: self.top.or(later.top),
            right: self.right.or(later.right),
            bottom: self.bottom.or(later.bottom),
        }
    }
}

/// The look that a rule states. It is the same wherever the rule applies.
#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub struct ConditionalStyle {
    pub fill: Option<RuleFill>,
    /// Its color is a fixed one.
    pub font: Format,
    /// A color of the font that stands for a place in the theme.
    pub font_theme: Option<SheetColor>,
    /// Few rules have any, so they do not make the others larger.
    pub borders: Box<RuleBorders>,
    pub number_format: Option<String>,
}

/// What the rules of a cell show together, with the colors of the workbook.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RuleLook {
    pub fill: Option<RuleFill<Rgb>>,
    pub font: Format,
    pub borders: RuleBorders<Rgb>,
    pub number_format: Option<String>,
}

impl RuleLook {
    /// The plain color that a cell without a fill of its own gets.
    pub fn fill_rgb(&self) -> Option<Rgb> {
        match self.fill.as_ref()?.over(None)? {
            CellFill::Solid(rgb) => Some(rgb),
            _ => None,
        }
    }

    /// This look over that of a later rule, which adds what this one does not state.
    pub fn before(self, later: Self) -> Self {
        let mut font = later.font;
        font.overlay(&self.font);
        Self {
            fill: match self.fill {
                Some(fill) => Some(fill.before(later.fill)),
                None => later.fill,
            },
            font,
            borders: self.borders.before(later.borders),
            number_format: self.number_format.or(later.number_format),
        }
    }
}

impl ConditionalStyle {
    /// The look in the colors of the workbook.
    pub fn shown(&self, model: &Model) -> RuleLook {
        let rgb = |color: SheetColor| color.rgb(model);
        let mut font = self.font.clone();
        font.color_rgb = self.font_theme.map(rgb).or(font.color_rgb);
        RuleLook {
            fill: self.fill.as_ref().map(|fill| fill.map(rgb)),
            font,
            borders: self.borders.map(rgb),
            number_format: self.number_format.clone(),
        }
    }

    /// The same look without the theme.
    pub(super) fn fix_colors(&mut self, model: &Model) {
        let fix = |color: SheetColor| SheetColor::from(color.rgb(model));
        if let Some(color) = self.font_theme.take() {
            self.font.color_rgb = Some(color.rgb(model));
        }
        *self.borders = self.borders.map(fix);
        self.fill = self.fill.as_ref().map(|fill| fill.map(fix));
    }
}
