//! Looks that the chart itself does not state. Excel takes them from the style part of the chart.
use super::super::{ChartColor, ChartFill, ChartLine, ChartShape, ChartText, ColorChange};
use crate::ThemeColor;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct StyledPart {
    pub shape: ChartShape,
    pub font: ChartText,
}

/// Bars and lines of a series. Fills that are missing in `shape` take the color of the series.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct StyledMark {
    pub shape: ChartShape,
    /// Changes of the series color for the fill and for the line.
    pub changes: [Vec<ColorChange>; 2],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtendedStyle {
    pub title: StyledPart,
    pub axis_title: StyledPart,
    pub category_axis: StyledPart,
    pub value_axis: StyledPart,
    pub labels: StyledPart,
    pub legend: StyledPart,
    pub area: StyledPart,
    pub plot: StyledPart,
    pub major_grid: StyledPart,
    pub minor_grid: StyledPart,
    /// Lines that join neighbouring bars.
    pub connector: StyledPart,
    pub point: StyledMark,
    pub point_line: StyledMark,
    /// The colors that series take in turn.
    pub colors: Vec<ChartColor>,
}

fn grey(part: i32) -> ChartFill {
    let change = [
        ColorChange::LuminanceModulate(part),
        ColorChange::LuminanceOffset(100_000 - part),
    ];
    ChartFill::Solid(ChartColor::theme(ThemeColor::Text1).with(&change))
}

/// The looks that Excel gives a new chart.
impl Default for ExtendedStyle {
    fn default() -> Self {
        let text = |size: u32| StyledPart {
            shape: ChartShape::default(),
            font: ChartText {
                size_hundredths_pt: Some(size),
                color: Some(grey(65_000)),
                latin: Some("+mn-lt".into()),
                ..ChartText::default()
            },
        };
        let thin = ChartShape {
            fill: None,
            line: Some(ChartLine {
                width_emu: Some(9525),
                fill: Some(grey(15_000)),
                dash: None,
            }),
        };
        let line = StyledPart {
            shape: thin.clone(),
            font: ChartText::default(),
        };
        let paper = ChartFill::Solid(ChartColor::theme(ThemeColor::Background1));
        Self {
            title: text(1400),
            axis_title: text(900),
            category_axis: StyledPart {
                shape: thin.clone(),
                ..text(900)
            },
            value_axis: text(900),
            labels: text(900),
            legend: text(900),
            area: StyledPart {
                shape: ChartShape {
                    fill: Some(paper),
                    ..thin
                },
                font: ChartText::default(),
            },
            plot: StyledPart::default(),
            major_grid: line.clone(),
            minor_grid: line.clone(),
            connector: line,
            point: StyledMark::default(),
            point_line: StyledMark {
                shape: ChartShape {
                    fill: None,
                    line: Some(ChartLine {
                        width_emu: Some(28_575),
                        ..ChartLine::default()
                    }),
                },
                changes: Default::default(),
            },
            colors: (0..54).map(ChartColor::automatic).collect(),
        }
    }
}
