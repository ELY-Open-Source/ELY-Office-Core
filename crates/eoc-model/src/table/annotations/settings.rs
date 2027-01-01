use super::{RuleKind, SheetRule};
use crate::Format;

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

#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub struct ConditionalStyle {
    pub fill_rgb: Option<[u8; 3]>,
    pub font: Format,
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
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScaleStop {
    pub value: ScaleValue,
    pub rgb: [u8; 3],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Condition {
    Expression,
    CellIs(RuleOperator),
    ColorScale(Vec<ScaleStop>),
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
    Preserved(ConditionKind),
    Validation(ValidationRule),
    Conditional(ConditionalRule),
}

impl Default for RuleSettings {
    fn default() -> Self {
        Self::Preserved(ConditionKind::Unknown)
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
            && matches!((&self.settings,&other.settings),
                (RuleSettings::Conditional(a),RuleSettings::Conditional(b)) if a==b)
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
            RuleSettings::Preserved(kind) => *kind,
            RuleSettings::Validation(_) => ConditionKind::Unknown,
            RuleSettings::Conditional(rule) => match rule.condition {
                Condition::Expression => ConditionKind::Expression,
                Condition::CellIs(_) => ConditionKind::CellIs,
                Condition::ColorScale(_) => ConditionKind::ColorScale,
            },
        }
    }

    pub fn valid_settings(&self) -> bool {
        let count = self.formulas.len();
        match &self.settings {
            RuleSettings::Preserved(_) => true,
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
                    Condition::Expression => count == 1,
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
                            })
                    }
                }
            }
        }
    }
}
