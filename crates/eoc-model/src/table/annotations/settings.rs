use super::{ConditionalStyle, DrawnRule, RuleDrawing, RuleKind, SheetColor, SheetRule};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ValidationKind {
    #[default]
    Any,
    Whole,
    Decimal,
    List,
    Date,
    Time,
    TextLength,
    Custom,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RuleOperator {
    #[default]
    Between,
    NotBetween,
    Equal,
    NotEqual,
    GreaterThan,
    LessThan,
    GreaterThanOrEqual,
    LessThanOrEqual,
}

impl RuleOperator {
    pub fn arguments(self) -> usize {
        if matches!(self, Self::Between | Self::NotBetween) {
            2
        } else {
            1
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ValidationSeverity {
    #[default]
    Stop,
    Warning,
    Information,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RulePrompt {
    pub title: String,
    pub text: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidationRule {
    pub kind: ValidationKind,
    pub operator: RuleOperator,
    pub allow_blank: bool,
    pub show_dropdown: bool,
    pub show_input: bool,
    pub show_error: bool,
    pub input: RulePrompt,
    pub error: RulePrompt,
    pub severity: ValidationSeverity,
}

impl Default for ValidationRule {
    fn default() -> Self {
        Self {
            kind: ValidationKind::Any,
            operator: RuleOperator::Between,
            allow_blank: true,
            show_dropdown: true,
            show_input: true,
            show_error: true,
            input: RulePrompt::default(),
            error: RulePrompt::default(),
            severity: ValidationSeverity::Stop,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScaleValue {
    Minimum,
    Maximum,
    /// Decimal text avoids changing the serialized precision of a fixed threshold.
    Number(String),
    Percent(u8),
    Percentile(u8),
    /// Uses the next formula in the owning rule, in stop order.
    Formula,
    /// For data bars: zero, or the lowest or highest value beyond it.
    Automatic,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScaleStop {
    pub value: ScaleValue,
    pub color: SheetColor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextTest {
    Contains,
    NotContains,
    BeginsWith,
    EndsWith,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimePeriod {
    Today,
    Yesterday,
    Tomorrow,
    Last7Days,
    LastWeek,
    ThisWeek,
    NextWeek,
    LastMonth,
    ThisMonth,
    NextMonth,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Condition {
    Expression,
    CellIs(RuleOperator),
    ColorScale(Vec<ScaleStop>),
    /// Like the next three this only names what the formula of the rule asks.
    Text(TextTest, String),
    /// Empty cells, or all others.
    Blanks(bool),
    /// Cells with an error, or all others.
    Errors(bool),
    TimePeriod(TimePeriod),
    /// Against the average of the range, moved by a number of standard deviations.
    Average {
        above: bool,
        equal: bool,
        deviations: u8,
    },
    /// The first or last numbers of the range, as a count or a percentage of them.
    Top {
        rank: u32,
        percent: bool,
        bottom: bool,
    },
    /// Values that occur more than once in the range, or only once.
    Duplicates {
        unique: bool,
    },
}

impl Condition {
    /// The formula of the rule decides by itself.
    pub fn is_formula(&self) -> bool {
        matches!(
            self,
            Self::Expression
                | Self::Text(..)
                | Self::Blanks(_)
                | Self::Errors(_)
                | Self::TimePeriod(_)
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConditionalRule {
    pub priority: u32,
    pub stop_if_true: bool,
    pub condition: Condition,
    pub style: ConditionalStyle,
}

/// What a conditional format looks at. Files name more kinds than the model can evaluate.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub enum ConditionKind {
    #[default]
    Unknown,
    Expression,
    CellIs,
    ColorScale,
    DataBar,
    IconSet,
    TopBottom,
    Average,
    Duplicates,
    Text,
    Blanks,
    Errors,
    TimePeriod,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuleSettings {
    /// The source can follow remapped ranges, but its other semantics are not editable.
    Preserved {
        kind: ConditionKind,
        priority: Option<u32>,
        /// What it shows, where that is understood. The layout of a pivot table owns such a rule.
        shown: Option<Box<Self>>,
    },
    Drawn(DrawnRule),
    Validation(ValidationRule),
    Conditional(ConditionalRule),
}

impl Default for RuleSettings {
    fn default() -> Self {
        Self::Preserved {
            kind: ConditionKind::Unknown,
            priority: None,
            shown: None,
        }
    }
}

impl RuleSettings {
    /// The settings that a cell is shown with.
    pub fn shown(&self) -> &Self {
        match self {
            Self::Preserved {
                shown: Some(shown), ..
            } => shown,
            other => other,
        }
    }

    /// Whether only the source of the rule states all of it, so that it cannot be edited.
    pub fn is_fixed(&self) -> bool {
        matches!(self, Self::Preserved { .. } | Self::Drawn(_))
    }

    /// Whether the rule has no form outside its source: it is not understood, or completes another.
    pub fn is_bound(&self) -> bool {
        matches!(self, Self::Preserved { .. }) || self.is_extension()
    }

    /// Whether it only completes another rule of the file, which has the place for both.
    pub fn is_extension(&self) -> bool {
        matches!(self, Self::Drawn(rule) if rule.drawing == RuleDrawing::Extension)
    }

    /// The colors of a conditional format without the theme they refer to.
    pub fn fix_colors(&mut self, model: &crate::Model) {
        let fix = |color: &mut SheetColor| *color = color.rgb(model).into();
        if let Self::Conditional(rule) = self {
            rule.style.fix_colors(model);
        }
        match self {
            Self::Conditional(ConditionalRule {
                condition: Condition::ColorScale(stops),
                ..
            }) => stops.iter_mut().for_each(|stop| fix(&mut stop.color)),
            Self::Drawn(DrawnRule {
                drawing: RuleDrawing::Bar(bar),
                ..
            }) => {
                let others = [&mut bar.border, &mut bar.negative, &mut bar.negative_border];
                others.into_iter().flatten().for_each(fix);
                fix(&mut bar.color);
                fix(&mut bar.axis_color);
            }
            _ => {}
        }
    }

    /// The place of a conditional format in its sheet, if the file gives one.
    pub fn priority(&self) -> Option<u32> {
        match self {
            Self::Preserved { priority, .. } => *priority,
            Self::Validation(_) => None,
            Self::Drawn(rule) => (!self.is_extension()).then_some(rule.priority),
            Self::Conditional(rule) => Some(rule.priority),
        }
    }

    /// Gives another place to a rule that has one.
    pub fn set_priority(&mut self, new: u32) {
        if self.is_extension() {
            return;
        }
        if let Self::Preserved {
            shown: Some(shown), ..
        } = self
        {
            shown.set_priority(new);
        }
        match self {
            Self::Preserved {
                priority: Some(priority),
                ..
            }
            | Self::Drawn(DrawnRule { priority, .. })
            | Self::Conditional(ConditionalRule { priority, .. }) => *priority = new,
            Self::Preserved { .. } | Self::Validation(_) => {}
        }
    }
}

fn fits(text: &str, max: usize) -> bool {
    text.encode_utf16().take(max + 1).count() <= max && !text.contains('\0')
}

impl SheetRule {
    /// Non-contiguous areas in one conditional rule share a priority and a color scale.
    pub fn shares_condition(&self, other: &Self) -> bool {
        self.range.table == other.range.table
            && self.origin == other.origin
            && matches!((self.settings.shown(), other.settings.shown()),
                (RuleSettings::Conditional(a),RuleSettings::Conditional(b)) if a==b)
            || self.range.table == other.range.table
                && self.origin == other.origin
                && matches!((self.settings.shown(), other.settings.shown()),
                    (RuleSettings::Drawn(a), RuleSettings::Drawn(b)) if a == b)
    }

    pub fn validation(
        range: crate::CellRange,
        rule: ValidationRule,
        formulas: Vec<String>,
    ) -> Self {
        Self {
            origin: None,
            kind: RuleKind::Validation,
            range,
            formulas,
            settings: RuleSettings::Validation(rule),
        }
    }

    pub fn conditional(
        range: crate::CellRange,
        rule: ConditionalRule,
        formulas: Vec<String>,
    ) -> Self {
        Self {
            origin: None,
            kind: RuleKind::ConditionalFormat,
            range,
            formulas,
            settings: RuleSettings::Conditional(rule),
        }
    }

    pub fn condition_kind(&self) -> ConditionKind {
        match &self.settings {
            RuleSettings::Preserved { kind, .. } => *kind,
            RuleSettings::Validation(_) => ConditionKind::Unknown,
            RuleSettings::Drawn(rule) => match rule.drawing {
                RuleDrawing::Icons(_) => ConditionKind::IconSet,
                RuleDrawing::Bar(_) | RuleDrawing::Extension => ConditionKind::DataBar,
            },
            RuleSettings::Conditional(rule) => match rule.condition {
                Condition::Expression => ConditionKind::Expression,
                Condition::CellIs(_) => ConditionKind::CellIs,
                Condition::ColorScale(_) => ConditionKind::ColorScale,
                Condition::Text(..) => ConditionKind::Text,
                Condition::Blanks(_) => ConditionKind::Blanks,
                Condition::Errors(_) => ConditionKind::Errors,
                Condition::TimePeriod(_) => ConditionKind::TimePeriod,
                Condition::Average { .. } => ConditionKind::Average,
                Condition::Top { .. } => ConditionKind::TopBottom,
                Condition::Duplicates { .. } => ConditionKind::Duplicates,
            },
        }
    }

    pub fn valid_settings(&self) -> bool {
        let count = self.formulas.len();
        match &self.settings {
            RuleSettings::Preserved { .. } => true,
            RuleSettings::Drawn(rule) => {
                let formulas = |limits: &[&ScaleValue]| {
                    let formula = |limit: &&&ScaleValue| ***limit == ScaleValue::Formula;
                    limits.iter().filter(formula).count()
                };
                self.kind == RuleKind::ConditionalFormat
                    && match &rule.drawing {
                        RuleDrawing::Extension => true,
                        RuleDrawing::Bar(bar) => {
                            count == formulas(&[&bar.low, &bar.high])
                                && bar.lengths[0] <= bar.lengths[1]
                                && bar.lengths[1] <= 100
                        }
                        RuleDrawing::Icons(icons) => {
                            let limits: Vec<_> = icons.limits.iter().map(|(v, _)| v).collect();
                            (3..=5).contains(&limits.len())
                                && icons.icons.len() == limits.len()
                                && count == formulas(&limits)
                        }
                    }
            }
            RuleSettings::Validation(v) => {
                self.kind == RuleKind::Validation
                    && fits(&v.input.title, 32)
                    && fits(&v.error.title, 32)
                    && fits(&v.input.text, 255)
                    && fits(&v.error.text, 225)
                    && count
                        == match v.kind {
                            ValidationKind::Any => 0,
                            ValidationKind::List | ValidationKind::Custom => 1,
                            _ => v.operator.arguments(),
                        }
            }
            RuleSettings::Conditional(rule) => {
                if self.kind != RuleKind::ConditionalFormat
                    || !(1..=i32::MAX as u32).contains(&rule.priority)
                {
                    return false;
                }
                match &rule.condition {
                    Condition::Text(_, text) => count == 1 && fits(text, 255),
                    Condition::Expression
                    | Condition::Blanks(_)
                    | Condition::Errors(_)
                    | Condition::TimePeriod(_) => count == 1,
                    Condition::Average { .. } | Condition::Duplicates { .. } => count == 0,
                    Condition::Top { rank, percent, .. } => {
                        let most = if *percent { 100 } else { 1000 };
                        count == 0 && (1..=most).contains(rank)
                    }
                    Condition::CellIs(op) => count == op.arguments(),
                    Condition::ColorScale(stops) => {
                        (2..=3).contains(&stops.len())
                            && rule.style == ConditionalStyle::default()
                            && count
                                == stops
                                    .iter()
                                    .filter(|s| s.value == ScaleValue::Formula)
                                    .count()
                            && stops.iter().enumerate().all(|(i, stop)| match &stop.value {
                                ScaleValue::Minimum => i == 0,
                                ScaleValue::Maximum => i + 1 == stops.len(),
                                ScaleValue::Number(value) => {
                                    value.parse::<f64>().is_ok_and(f64::is_finite)
                                }
                                ScaleValue::Percent(n) | ScaleValue::Percentile(n) => *n <= 100,
                                ScaleValue::Formula => true,
                                ScaleValue::Automatic => false,
                            })
                    }
                }
            }
        }
    }
}
