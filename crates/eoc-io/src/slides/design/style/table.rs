//! Look of the tables on a slide: the table style, then what each cell states itself.
//! Measured in PowerPoint 16.0.20625 with the 74 built-in styles and with one color for each part.
use std::sync::LazyLock;

use eoc_model::{
    BorderStyle, CellBorder, CellDirection, CellLayout, CellText, Table, ThemeColor, VerticalAlign,
};

use super::{Outline, Recipe, Styles, THIN, area, change, fill_node, recipe, solid};
use crate::slides::design::{decode::Decoder, *};
use eoc_model::{ChartColor, ColorSource};

mod built_in;

/// Each part covers what the parts before it state.
const PARTS: [&str; 13] = [
    "wholeTbl", "band1H", "band2H", "band1V", "band2V", "lastCol", "firstCol", "lastRow", "seCell",
    "swCell", "firstRow", "neCell", "nwCell",
];
/// Left, right, top and bottom of a part, then between its rows and between its columns.
const SIDES: [&str; 6] = ["left", "right", "top", "bottom", "insideH", "insideV"];
/// The style without lines and fills that tables written by this program have.
const PLAIN: &str = "2D5ABB26-0587-4C30-8999-92F81FD0307C";

/// What PowerPoint draws for a table without a style or with one that it does not know: black lines
/// of one point, whatever the theme. Its own style with such a grid follows the theme.
static GRID: LazyLock<TableStyle> = LazyLock::new(|| {
    let line = Edge {
        paint: Paint::Own(ChartColor {
            source: ColorSource::Rgb([0; 3]),
            changes: Vec::new(),
        }),
        width: Some(12_700),
        style: BorderStyle::Single,
    };
    let mut style = TableStyle::default();
    style.parts[0].edges = std::array::from_fn(|_| Some(line.clone()));
    style
});

#[derive(Clone, Debug, PartialEq)]
enum Paint {
    None,
    Own(ChartColor),
    /// An entry of the theme's list with the color that it takes.
    Listed(u32, ChartColor),
}

#[derive(Clone, Debug, PartialEq)]
struct Edge {
    paint: Paint,
    width: Option<u64>,
    style: BorderStyle,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Part {
    fill: Option<Paint>,
    edges: [Option<Edge>; 6],
    bold: Option<bool>,
    italic: Option<bool>,
    color: Option<ChartColor>,
    major: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct TableStyle {
    parts: [Part; 13],
    /// The fill behind the whole table.
    ground: Option<Paint>,
    /// The entry in the theme's list of effects that the table casts.
    effect: u32,
    /// Something is stated that is not drawn.
    unread: bool,
}

/// The styles of a presentation by their ids in capitals, without braces.
#[derive(Default)]
pub(in crate::slides::design) struct TableStyles(BTreeMap<String, TableStyle>);

impl TableStyle {
    fn read(node: Node<'_, '_>, class: Conformance) -> Result<Self> {
        let a = class.drawing();
        let mut style = Self::default();
        let ground = child(node, a, "tblBg")?;
        for item in ground.into_iter().flat_map(xml::children) {
            match item.tag_name().name() {
                "fill" => {
                    let fill = fill_node(item, a).map(|node| own(node, class));
                    style.ground = fill.transpose()?.flatten();
                    style.unread |= style.ground.is_none();
                }
                "fillRef" => {
                    style.ground = listed(item, class)?;
                    style.unread |= style.ground.is_none();
                }
                "effectRef" => style.effect = numeric(item, "idx")?.unwrap_or(0),
                "effect" => style.unread = true,
                _ => {}
            }
        }
        for (part, name) in style.parts.iter_mut().zip(PARTS) {
            let Some(node) = child(node, a, name)? else {
                continue;
            };
            if let Some(text) = child(node, a, "tcTxStyle")? {
                let switch = |name| match plain(text, name) {
                    Some("on") => Some(true),
                    Some("off") => Some(false),
                    _ => None,
                };
                part.bold = switch("b");
                part.italic = switch("i");
                for item in xml::children(text).filter(Node::is_element) {
                    if item.has_tag_name((a, "fontRef")) {
                        part.major = plain(item, "idx") == Some("major");
                    } else if !item.has_tag_name((a, "extLst")) {
                        part.color = color_of(item, class)?;
                        style.unread |= part.color.is_none();
                    }
                }
            }
            let Some(look) = child(node, a, "tcStyle")? else {
                continue;
            };
            for item in xml::children(look).filter(Node::is_element) {
                match item.tag_name().name() {
                    "fill" => {
                        let fill = fill_node(item, a)
                            .map(|node| own(node, class))
                            .transpose()?;
                        part.fill = fill.flatten();
                        style.unread |= part.fill.is_none();
                    }
                    "fillRef" => {
                        part.fill = listed(item, class)?;
                        style.unread |= part.fill.is_none();
                    }
                    "tcBdr" => {
                        for (edge, name) in part.edges.iter_mut().zip(SIDES) {
                            let Some(side) = child(item, a, name)? else {
                                continue;
                            };
                            *edge = match (child(side, a, "ln")?, child(side, a, "lnRef")?) {
                                (Some(line), _) => stated(line, class, &mut style.unread)?,
                                (None, Some(line)) => listed(line, class)?.map(|paint| Edge {
                                    paint,
                                    width: None,
                                    style: BorderStyle::Single,
                                }),
                                _ => None,
                            };
                        }
                        style.unread |= ["tl2br", "tr2bl"]
                            .iter()
                            .any(|name| item.children().any(|n| n.has_tag_name((a, *name))));
                    }
                    "cell3D" => style.unread = true,
                    _ => {}
                }
            }
        }
        Ok(style)
    }
}

/// `recipe` takes the color out of its parent.
fn color_of(color: Node<'_, '_>, class: Conformance) -> Result<Option<ChartColor>> {
    let source = if color.has_tag_name((class.drawing(), "schemeClr")) {
        color_slot(value(color)?).map(ColorSource::Theme)
    } else {
        crate::word::theme::explicit(color, class)?.map(ColorSource::Rgb)
    };
    let mut changes = Vec::new();
    for item in xml::children(color).filter(Node::is_element) {
        let Some(step) = change(item)? else {
            return Ok(None);
        };
        changes.push(step);
    }
    Ok(source.map(|source| ChartColor { source, changes }))
}

fn own(fill: Node<'_, '_>, class: Conformance) -> Result<Option<Paint>> {
    Ok(match solid(fill, class)? {
        Some(Recipe::None) => Some(Paint::None),
        Some(Recipe::Own(color)) => Some(Paint::Own(color)),
        _ => None,
    })
}

fn listed(reference: Node<'_, '_>, class: Conformance) -> Result<Option<Paint>> {
    let index = numeric(reference, "idx")?.ok_or(Error::InvalidXml)?;
    Ok(match recipe(reference, class)? {
        _ if index == 0 => Some(Paint::None),
        Some(Recipe::Own(color)) => Some(Paint::Listed(index, color)),
        _ => None,
    })
}

/// A line that states no paint leaves the one below it.
fn stated(line: Node<'_, '_>, class: Conformance, unread: &mut bool) -> Result<Option<Edge>> {
    let a = class.drawing();
    let Some(fill) = fill_node(line, a) else {
        return Ok(None);
    };
    let Some(paint) = own(fill, class)? else {
        *unread = true;
        return Ok(None);
    };
    let dash = child(line, a, "prstDash")?.and_then(|n| plain(n, "val"));
    let style = match (plain(line, "cmpd"), dash) {
        (Some("dbl"), _) => BorderStyle::Double,
        (_, Some("dot" | "sysDot")) => BorderStyle::Dotted,
        (_, Some(name)) if name != "solid" => BorderStyle::Dashed,
        _ => BorderStyle::Single,
    };
    *unread |= paint != Paint::None
        && (matches!(plain(line, "cmpd"), Some("thickThin" | "thinThick" | "tri"))
            || !matches!(dash, None | Some("solid"))
            || child(line, a, "custDash")?.is_some());
    Ok(Some(Edge {
        paint,
        width: numeric(line, "w")?,
        style,
    }))
}

impl TableStyles {
    pub fn load(book: &Opc<'_>) -> Result<Self> {
        let mut styles = BTreeMap::new();
        if let Some(path) = book.single_related(book.main, "tableStyles")? {
            let doc = parse(book.xml(&path)?)?;
            for node in xml::children(doc.root_element()).filter(Node::is_element) {
                if let Some(id) = plain(node, "styleId") {
                    styles.insert(key(id), TableStyle::read(node, book.class)?);
                }
            }
        }
        Ok(Self(styles))
    }

    /// What the presentation defines comes first. None for a style without any look.
    fn get(&self, id: Option<&str>) -> Option<&TableStyle> {
        let id = id.map(key).unwrap_or_default();
        match self.0.get(&id).or_else(|| built_in::find(&id)) {
            None if id == PLAIN => None,
            found => found.or(Some(&GRID)),
        }
    }
}

fn key(id: &str) -> String {
    id.trim().trim_matches(['{', '}']).to_ascii_uppercase()
}

/// Which parts a table shows, and its rows and columns.
struct Shown {
    first_row: bool,
    last_row: bool,
    first_column: bool,
    last_column: bool,
    row_bands: bool,
    column_bands: bool,
    rows: u32,
    columns: u32,
}

impl Shown {
    fn read(props: Option<Node<'_, '_>>, table: &Table) -> Result<Self> {
        let flag = |name| -> Result<bool> {
            let found = props.map(|node| boolean(node, name)).transpose()?;
            Ok(found.flatten().unwrap_or(false))
        };
        Ok(Self {
            first_row: flag("firstRow")?,
            last_row: flag("lastRow")?,
            first_column: flag("firstCol")?,
            last_column: flag("lastCol")?,
            row_bands: flag("bandRow")?,
            column_bands: flag("bandCol")?,
            rows: table.rows(),
            columns: table.columns(),
        })
    }

    /// The areas of a part: rows, then columns. Bands count from the first row or column that has
    /// no part of its own.
    fn areas(&self, part: usize) -> Vec<[std::ops::Range<u32>; 2]> {
        let (rows, columns) = (self.rows, self.columns);
        let bands = |shown: bool, first: bool, last: bool, count: u32, odd: bool| {
            let range = u32::from(first) + u32::from(odd)..count - u32::from(last && count > 0);
            range.step_by(2).filter(move |_| shown)
        };
        let one = |shown: bool, rows, columns| {
            if shown {
                vec![[rows, columns]]
            } else {
                Vec::new()
            }
        };
        let (top, bottom) = (0..1, rows - 1..rows);
        let (left, right) = (0..1, columns - 1..columns);
        match part {
            0 => one(true, 0..rows, 0..columns),
            1 | 2 => bands(
                self.row_bands,
                self.first_row,
                self.last_row,
                rows,
                part == 2,
            )
            .map(|row| [row..row + 1, 0..columns])
            .collect(),
            3 | 4 => {
                let (first, last) = (self.first_column, self.last_column);
                bands(self.column_bands, first, last, columns, part == 4)
                    .map(|column| [0..rows, column..column + 1])
                    .collect()
            }
            5 => one(self.last_column, 0..rows, right),
            6 => one(self.first_column, 0..rows, left),
            7 => one(self.last_row, bottom, 0..columns),
            8 => one(self.last_row && self.last_column, bottom, right),
            9 => one(self.last_row && self.first_column, bottom, left),
            10 => one(self.first_row, top, 0..columns),
            11 => one(self.first_row && self.last_column, top, right),
            _ => one(self.first_row && self.first_column, top, left),
        }
    }
}

/// The lines of a table, from its top and from its first column on.
struct Lines {
    columns: usize,
    across: Vec<Option<CellBorder>>,
    down: Vec<Option<CellBorder>>,
}

impl Lines {
    fn new(rows: u32, columns: u32) -> Self {
        let (rows, columns) = (rows as usize, columns as usize);
        Self {
            columns,
            across: vec![None; (rows + 1) * columns],
            down: vec![None; rows * (columns + 1)],
        }
    }

    /// The line above this cell.
    fn above(&mut self, row: u32, column: u32) -> &mut Option<CellBorder> {
        &mut self.across[row as usize * self.columns + column as usize]
    }

    /// The line before this cell.
    fn before(&mut self, row: u32, column: u32) -> &mut Option<CellBorder> {
        &mut self.down[row as usize * (self.columns + 1) + column as usize]
    }
}

#[derive(Clone, Default)]
struct Look {
    fill: Option<[u8; 4]>,
    bold: Option<bool>,
    italic: Option<bool>,
    color: Option<[u8; 3]>,
    major: bool,
}

/// Resolves paint with the theme of one slide.
struct Brush<'a> {
    theme: Option<Theme>,
    styles: &'a Styles,
    unread: bool,
}

impl Brush<'_> {
    fn color(&mut self, color: &ChartColor) -> Option<[u8; 4]> {
        let found = color.resolve(self.theme.as_ref());
        // A deck without a theme still has black text and lines on white.
        let found = found.or(match color.source {
            _ if self.theme.is_some() => None,
            ColorSource::Theme(ThemeColor::Text1 | ThemeColor::Dark1) => Some([0, 0, 0, 255]),
            ColorSource::Theme(ThemeColor::Background1 | ThemeColor::Light1) => Some([255; 4]),
            _ => None,
        });
        self.unread |= found.is_none();
        found
    }

    fn fill(&mut self, paint: &Paint) -> Option<[u8; 4]> {
        match paint {
            Paint::None => None,
            Paint::Own(color) => self.color(color),
            Paint::Listed(index, color) => {
                let recipe = self.styles.fills.get(index);
                let found = recipe.and_then(|r| r.color(self.theme.as_ref(), Some(color)));
                // The color alone stands for a gradient of the theme.
                self.unread |= found.is_none();
                found.or_else(|| self.color(color))
            }
        }
    }

    /// A fill for an area of this size.
    fn ground(
        &mut self,
        recipe: &Recipe,
        supplied: Option<&ChartColor>,
        size: [u64; 2],
    ) -> Option<Fill> {
        let fill = recipe.fill(self.theme.as_ref(), supplied, size, Outline::Rectangle);
        // How PowerPoint lays a pattern or picture behind a whole table is not measured.
        let known = !matches!(
            fill,
            None | Some(Some(Fill::Pattern { .. } | Fill::Picture(_)))
        );
        self.unread |= !known;
        fill.flatten().filter(|_| known)
    }

    fn line(&mut self, edge: &Edge) -> Option<CellBorder> {
        let (width, rgba) = match &edge.paint {
            Paint::None => return None,
            Paint::Own(color) => (edge.width, self.color(color)?),
            Paint::Listed(index, color) => {
                let Some((width, recipe, _)) = self.styles.lines.get(index) else {
                    self.unread = true;
                    return None;
                };
                let found = recipe.color(self.theme.as_ref(), Some(color));
                self.unread |= found.is_none();
                (Some(*width), found?)
            }
        };
        let eighths = (width.unwrap_or(THIN) * 8 + 6_350) / 12_700;
        let [r, g, b, alpha] = rgba;
        self.unread |= alpha != 255;
        Some(CellBorder {
            width_eighth_pt: u16::try_from(eighths.max(1)).unwrap_or(u16::MAX),
            style: edge.style,
            color: [r, g, b],
        })
    }
}

/// Paints the parts of a style one over the other.
fn paint(style: &TableStyle, shown: &Shown, brush: &mut Brush<'_>) -> (Vec<Look>, Lines) {
    let mut lines = Lines::new(shown.rows, shown.columns);
    let mut looks = vec![Look::default(); shown.rows as usize * shown.columns as usize];
    for (index, part) in style.parts.iter().enumerate() {
        let areas = shown.areas(index);
        if areas.is_empty() || *part == Part::default() {
            continue;
        }
        let fill = part.fill.as_ref().map(|paint| brush.fill(paint));
        let color = part.color.as_ref().and_then(|color| brush.color(color));
        let [left, right, top, bottom, between, aside] = part
            .edges
            .each_ref()
            .map(|edge| edge.as_ref().map(|edge| brush.line(edge)));
        for [rows, columns] in areas {
            for row in rows.clone() {
                for column in columns.clone() {
                    let look = &mut looks[(row * shown.columns + column) as usize];
                    look.fill = fill.unwrap_or(look.fill);
                    look.bold = part.bold.or(look.bold);
                    look.italic = part.italic.or(look.italic);
                    look.color = color.map(|[r, g, b, _]| [r, g, b]).or(look.color);
                    look.major |= part.major;
                    if let Some(line) = if row == rows.start { top } else { between } {
                        *lines.above(row, column) = line;
                    }
                    if let Some(line) = if column == columns.start { left } else { aside } {
                        *lines.before(row, column) = line;
                    }
                    if let Some(line) = bottom.filter(|_| row + 1 == rows.end) {
                        *lines.above(row + 1, column) = line;
                    }
                    if let Some(line) = right.filter(|_| column + 1 == columns.end) {
                        *lines.before(row, column + 1) = line;
                    }
                }
            }
        }
    }
    (looks, lines)
}

/// The line along one side of a cell. Where it changes, the neighbors of the cell state it.
fn side(lines: impl Iterator<Item = Option<CellBorder>>, outer: bool) -> Option<CellBorder> {
    let mut lines = lines.peekable();
    let first = *lines.peek()?;
    let mut found = first;
    for line in lines {
        if line != first {
            if !outer {
                return None;
            }
            found = found.or(line);
        }
    }
    found
}

/// The text settings of a cell. Where its parts differ it keeps them like a text box.
fn words(decoder: &mut Decoder, body: Node<'_, '_>, out: &mut CellLayout) -> Result<()> {
    let a = decoder.class.drawing();
    let mut runs: Vec<BoxParagraph> = Vec::new();
    let mut paragraphs: Vec<BoxParagraph> = Vec::new();
    let mut ending = None;
    for node in xml::children(body).filter(|n| n.has_tag_name((a, "p"))) {
        let props = child(node, a, "pPr")?;
        let props = props.map(|n| decoder.paragraph(n, 0)).transpose()?;
        paragraphs.push(props.unwrap_or_default());
        for run in xml::children(node).filter(|n| n.tag_name().namespace() == Some(a)) {
            let text = child(run, a, "t")?.and_then(|t| t.text()).unwrap_or("");
            if text.is_empty() {
                continue;
            }
            let props = child(run, a, "rPr")?;
            let props = props.map(|n| decoder.format(n)).transpose()?;
            runs.push(props.unwrap_or_default());
        }
        if ending.is_none() {
            ending = child(node, a, "endParaRPr")?;
        }
    }
    if let Some(ending) = ending.filter(|_| runs.is_empty()) {
        runs.push(decoder.format(ending)?);
    }
    let differs = |list: &[BoxParagraph]| list.windows(2).any(|pair| pair[0] != pair[1]);
    let special = |run: &BoxParagraph| run.east_asian.is_some() || run.complex.is_some();
    if differs(&runs)
        || differs(&paragraphs)
        || runs.iter().any(special)
        || paragraphs
            .iter()
            .any(|p| p.level.is_some_and(|level| level > 0))
    {
        let (mut design, formats) = decoder.body(body)?;
        // A cell states its margins and the place of its text elsewhere.
        design.properties = BoxProperties::default();
        out.runs = Some(Arc::new(CellText {
            text: text(body, a)?,
            design,
            formats,
        }));
        return Ok(());
    }
    if let Some(run) = runs.into_iter().next() {
        let theme = decoder.mapped_theme();
        let mut format = run.format;
        if let (Some(font), Some(theme)) = (run.theme_font, &theme) {
            format.font_family = Some(theme.font(font).to_owned()).filter(|name| !name.is_empty());
        }
        if let (Some(slot), Some(theme)) = (run.theme_color, &theme) {
            format.color_rgb = theme.colors.get(&slot).copied();
        }
        out.format.overlay(&format);
    }
    if let Some(mut paragraph) = paragraphs.into_iter().next() {
        out.horizontal = paragraph.alignment;
        out.line = paragraph.flow.line.take();
        if paragraph.flow != Default::default() {
            out.flow = Some(Box::new(paragraph.flow));
        }
    }
    Ok(())
}

/// What the properties of a cell state besides its lines.
fn properties(
    props: Node<'_, '_>,
    class: Conformance,
    brush: &mut Brush<'_>,
    out: &mut CellLayout,
) -> Result<Option<Option<[u8; 4]>>> {
    let a = class.drawing();
    out.vertical = match plain(props, "anchor") {
        Some("ctr") => VerticalAlign::Center,
        Some("b") => VerticalAlign::Bottom,
        _ => VerticalAlign::Top,
    };
    out.direction = match plain(props, "vert") {
        Some("vert" | "eaVert") => CellDirection::TopToBottom,
        Some("vert270") => CellDirection::BottomToTop,
        _ => CellDirection::LeftToRight,
    };
    brush.unread |= !matches!(
        plain(props, "vert"),
        None | Some("horz" | "vert" | "vert270")
    ) || boolean(props, "anchorCtr")? == Some(true)
        || ["lnTlToBr", "lnBlToTr"].iter().any(|name| {
            props
                .children()
                .filter(|n| n.has_tag_name((a, *name)))
                .any(|n| fill_node(n, a).is_some_and(|f| !f.has_tag_name((a, "noFill"))))
        });
    for (margin, name) in out.margins.iter_mut().zip(["marT", "marR", "marB", "marL"]) {
        if let Some(emu) = numeric::<i64>(props, name)? {
            *margin = Some(u32::try_from((emu.max(0) + 317) / 635).map_err(|_| Error::Limit)?);
        }
    }
    let Some(node) = fill_node(props, a) else {
        return Ok(None);
    };
    let Some(paint) = own(node, class)? else {
        brush.unread = true;
        return Ok(None);
    };
    Ok(Some(brush.fill(&paint)))
}

/// The table with its whole look, and whether some of it is not drawn.
fn dress(
    table: &Table,
    node: Node<'_, '_>,
    decoder: &mut Decoder,
    styles: &TableStyles,
) -> Result<(Table, bool)> {
    let class = decoder.class;
    let a = class.drawing();
    let props = child(node, a, "tblPr")?;
    let id = props.map(|n| child(n, a, "tableStyleId")).transpose()?;
    let id = id.flatten().and_then(|n| n.text());
    let shown = Shown::read(props, table)?;
    let held = Arc::clone(&decoder.styles);
    let mut brush = Brush {
        theme: decoder.mapped_theme(),
        styles: &held,
        unread: props.is_some_and(|n| {
            ["tableStyle", "effectLst", "effectDag"]
                .iter()
                .any(|tag| n.children().any(|n| n.has_tag_name((a, *tag))))
        }),
    };
    let empty = TableStyle::default();
    let style = styles.get(id).unwrap_or(&empty);
    brush.unread |= style.unread;
    // Effects of tables are not drawn.
    brush.unread |= style.effect != 0
        && (held.effects.get(&style.effect))
            .is_some_and(|cast| cast.as_ref().is_none_or(|cast| !cast.is_empty()));
    let size = crate::slides::structured::extent(table).unwrap_or(decoder.page);
    let ground = match props.and_then(|n| fill_node(n, a)) {
        Some(node) => match area(node, class, &decoder.media)? {
            Some(recipe) => brush.ground(&recipe, None, size),
            None => {
                brush.unread = true;
                None
            }
        },
        None => match &style.ground {
            Some(Paint::Listed(index, color)) => match held.fills.get(index) {
                Some(recipe) => brush.ground(recipe, Some(color), size),
                None => {
                    brush.unread = true;
                    None
                }
            },
            Some(paint) => brush.fill(paint).map(Fill::Solid),
            None => None,
        },
    };
    let (looks, mut lines) = paint(style, &shown, &mut brush);
    // Text in this color needs no color of its own.
    let usual = brush.theme.as_ref().map_or(Some([0; 3]), |theme| {
        theme.colors.get(&ThemeColor::Text1).copied()
    });
    let major = brush.theme.as_ref().map(|theme| theme.major.clone());

    let mut nodes = Vec::new();
    for line in xml::children(node).filter(|n| n.has_tag_name((a, "tr"))) {
        nodes.extend(xml::children(line).filter(|n| n.has_tag_name((a, "tc"))));
    }
    if nodes.len() != looks.len() {
        return Err(Error::InvalidXml);
    }
    // The cell whose place each place of the grid belongs to, with the end of its area.
    let mut owners = BTreeMap::new();
    for ((row, column), cell) in table.merged_cells() {
        let end = [row + cell.row_span, column + cell.column_span];
        for r in row..end[0] {
            for c in column..end[1] {
                owners.insert((r, c), ([row, column], end));
            }
        }
    }
    let owner = |row: u32, column: u32| {
        let alone = ([row, column], [row + 1, column + 1]);
        owners.get(&(row, column)).copied().unwrap_or(alone)
    };
    let mut layout = table.document_layout().cloned().unwrap_or_default();
    layout.cells.clear();
    layout.ground = ground;
    for (index, node) in nodes.into_iter().enumerate() {
        let (row, column) = (index as u32 / shown.columns, index as u32 % shown.columns);
        let (start, end) = owner(row, column);
        let first = start == [row, column];
        let look = &looks[index];
        let mut cell = CellLayout::default();
        cell.format.bold = look.bold;
        cell.format.italic = look.italic;
        cell.format.color_rgb = look.color.filter(|color| Some(*color) != usual);
        cell.format.font_family = major.clone().filter(|_| look.major);
        let mut fill = look.fill;
        if let Some(props) = child(node, a, "tcPr")? {
            fill = properties(props, class, &mut brush, &mut cell)?.unwrap_or(fill);
            let mut own = |name| -> Result<Option<Option<CellBorder>>> {
                let Some(line) = child(props, a, name)? else {
                    return Ok(None);
                };
                let edge = stated(line, class, &mut brush.unread)?;
                Ok(edge.map(|edge| brush.line(&edge)))
            };
            // A line between two cells is that of the cell before it. PowerPoint does not look at
            // what the cell after it states.
            if let Some(line) = own("lnR")? {
                let rows = if first {
                    start[0]..end[0]
                } else {
                    row..row + 1
                };
                for row in rows.filter(|_| first || column + 1 == end[1]) {
                    *lines.before(row, end[1]) = line;
                }
            }
            if let Some(line) = own("lnB")? {
                let columns = if first {
                    start[1]..end[1]
                } else {
                    column..column + 1
                };
                for column in columns.filter(|_| first || row + 1 == end[0]) {
                    *lines.above(end[0], column) = line;
                }
            }
            if let Some(line) = own("lnL")?.filter(|_| column == 0) {
                *lines.before(row, 0) = line;
            }
            if let Some(line) = own("lnT")?.filter(|_| row == 0) {
                *lines.above(0, column) = line;
            }
        }
        if !first {
            continue;
        }
        if let Some([r, g, b, alpha]) = fill.filter(|fill| fill[3] != 0) {
            cell.fill = Some([r, g, b]);
            cell.transparency = 255 - alpha;
        }
        if let Some(body) = child(node, a, "txBody")? {
            decoder.complete = true;
            words(decoder, body, &mut cell)?;
            brush.unread |= !decoder.complete;
        }
        layout.cells.insert((row, column), cell);
    }
    let rtl = table.grid().is_some_and(|grid| grid.rtl);
    for (&(row, column), cell) in &mut layout.cells {
        let (_, [below, after]) = owner(row, column);
        let top = side((column..after).map(|c| *lines.above(row, c)), row == 0);
        let last = below == shown.rows;
        let bottom = side((column..after).map(|c| *lines.above(below, c)), last);
        let mut ends = [
            side((row..below).map(|r| *lines.before(r, column)), column == 0),
            side(
                (row..below).map(|r| *lines.before(r, after)),
                after == shown.columns,
            ),
        ];
        if rtl {
            ends.reverse();
        }
        let [left, right] = ends;
        cell.borders = [top, right, bottom, left];
    }
    layout
        .cells
        .retain(|_, cell| *cell != CellLayout::default());
    let mut table = table.clone();
    table.set_document_layout(layout)?;
    Ok((table, brush.unread))
}

/// Gives the tables of one slide their look.
pub(in crate::slides::design) fn apply(
    model: &mut Model,
    decoder: &mut Decoder,
    styles: &TableStyles,
    path: &str,
    slide: Node<'_, '_>,
    members: &BTreeMap<usize, ObjectId>,
) -> Result<()> {
    let class = decoder.class;
    for frame in crate::slides::art::order(slide, class.presentation())? {
        let Some(&id) = members.get(&frame.range().start) else {
            continue;
        };
        let Object::Table(table) = model.object(id)? else {
            continue;
        };
        let a = class.drawing();
        let Some(node) = frame.descendants().find(|n| n.has_tag_name((a, "tbl"))) else {
            continue;
        };
        let (table, unread) = dress(table, node, decoder, styles)?;
        model.replace(id, Object::Table(table))?;
        if unread {
            model.report_paint(Location::Source {
                part: Arc::from(path),
                bytes: node.range(),
                object: Some(id),
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
