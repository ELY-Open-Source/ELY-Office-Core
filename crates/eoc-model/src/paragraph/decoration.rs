//! Borders and shading of a paragraph, ECMA-376-1 §§17.3.1.7, 17.3.1.24, 17.3.1.31 and 17.18.2.

/// Names follow ST_Border. The widths of compound lines apply to their widest part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RuleStyle {
    /// Hides the border of the style below.
    #[default]
    None,
    Single,
    Thick,
    Double,
    Triple,
    Dotted,
    Dashed,
    DashSmallGap,
    DotDash,
    DotDotDash,
    DashDotStroked,
    ThinThickSmallGap,
    ThickThinSmallGap,
    ThinThickThinSmallGap,
    ThinThickMediumGap,
    ThickThinMediumGap,
    ThinThickThinMediumGap,
    ThinThickLargeGap,
    ThickThinLargeGap,
    ThinThickThinLargeGap,
    Wave,
    DoubleWave,
    Emboss,
    Engrave,
    Outset,
    Inset,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ParagraphBorder {
    pub style: RuleStyle,
    pub width_eighth_pt: u16,
    /// Distance from the text in points.
    pub space_pt: u8,
    /// Without one the line takes the automatic text color.
    pub color: Option<[u8; 3]>,
    pub shadow: bool,
}

/// An absent side takes the one of the style. Left and right are sides of the page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ParagraphBorders {
    pub top: Option<ParagraphBorder>,
    pub left: Option<ParagraphBorder>,
    pub bottom: Option<ParagraphBorder>,
    pub right: Option<ParagraphBorder>,
    /// Between two paragraphs that share one box.
    pub between: Option<ParagraphBorder>,
    pub bar: Option<ParagraphBorder>,
}

impl ParagraphBorders {
    pub fn inherit(&mut self, parent: &Self) {
        self.top = self.top.or(parent.top);
        self.left = self.left.or(parent.left);
        self.bottom = self.bottom.or(parent.bottom);
        self.right = self.right.or(parent.right);
        self.between = self.between.or(parent.between);
        self.bar = self.bar.or(parent.bar);
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Whether any line shows.
    pub fn shows(&self) -> bool {
        [
            self.top,
            self.left,
            self.bottom,
            self.right,
            self.between,
            self.bar,
        ]
        .iter()
        .flatten()
        .any(|line| line.style != RuleStyle::None)
    }
}

/// The pages of a section that show its border.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BorderPages {
    #[default]
    All,
    First,
    NotFirst,
}

/// Borders around the pages of a section, ECMA-376-1 §17.6.10. Only the four sides are used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PageBorders {
    pub lines: ParagraphBorders,
    /// Distances count from the text and not from the edge of the paper.
    pub from_text: bool,
    pub pages: BorderPages,
    pub behind_text: bool,
    /// The lower and the right side run from outside to inside like the other two.
    pub mirrored: bool,
}

/// Where the count of lines begins again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LineRestart {
    #[default]
    Page,
    Section,
    Never,
}

/// Numbers beside the lines of a section, ECMA-376-1 §17.6.8.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LineNumbers {
    /// Each line whose number is a multiple of this one shows it.
    pub every: u16,
    /// The number before the first line.
    pub start: u32,
    /// From the text in twips. Without it Word chooses the distance.
    pub distance: Option<u32>,
    pub restart: LineRestart,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ShadePattern {
    #[default]
    Clear,
    Solid,
    /// The share of the foreground color in tenths of a percent.
    Percent(u16),
    HorizontalStripe,
    VerticalStripe,
    ReverseDiagonalStripe,
    DiagonalStripe,
    HorizontalCross,
    DiagonalCross,
    ThinHorizontalStripe,
    ThinVerticalStripe,
    ThinReverseDiagonalStripe,
    ThinDiagonalStripe,
    ThinHorizontalCross,
    ThinDiagonalCross,
}

/// A clear pattern without a fill hides the shading of the style below.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Shading {
    pub pattern: ShadePattern,
    /// The pattern on top. Automatic is black.
    pub color: Option<[u8; 3]>,
    /// The ground below. Automatic is white, and a clear pattern then shows nothing.
    pub fill: Option<[u8; 3]>,
}

impl Shading {
    /// Whether it paints anything.
    pub fn shows(&self) -> bool {
        self.pattern != ShadePattern::Clear || self.fill.is_some()
    }
}
