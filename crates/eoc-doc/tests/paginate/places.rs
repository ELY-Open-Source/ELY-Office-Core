//! Places of tables and their lines as Word 16 prints them, in twips from the start of the text area.
use super::*;
use eoc_doc::{OverflowCause, PrintedLine, PrintedRect, Turn};
use eoc_model::{
    CellAddress, CellDirection, FloatingTable, PreferredWidth, RowLayout, VerticalAlign,
};

const LEAST: i64 = 4;

fn line(width: u16) -> Option<CellBorder> {
    Some(CellBorder {
        width_eighth_pt: width,
        style: BorderStyle::Single,
        color: [0; 3],
    })
}

struct Case {
    mode: u32,
    lines: [Option<CellBorder>; 4],
    layout: TableLayout,
    rows: u32,
    texts: [&'static str; 2],
}

impl Case {
    fn new(mode: u32, width: u16, margins: [u32; 2], widths: [u32; 2]) -> Self {
        let layout = TableLayout {
            fixed: true,
            margins: [None, Some(margins[1]), None, Some(margins[0])],
            widths: widths.to_vec(),
            ..TableLayout::default()
        };
        Self {
            mode,
            lines: [if width == 0 { None } else { line(width) }; 4],
            layout,
            rows: 1,
            texts: ["a", "b"],
        }
    }

    fn page(mut self) -> Result<OutputPage> {
        let mut model = Model::default();
        model.set_word_settings(WordSettings {
            compatibility_mode: Some(self.mode),
            ..WordSettings::default()
        })?;
        let mut table = Table::new(self.rows, 2)?;
        for row in 0..self.rows {
            for (column, text) in (0..).zip(self.texts) {
                let text = text.to_owned();
                table.set(
                    row,
                    column,
                    Cell {
                        text,
                        ..Cell::default()
                    },
                )?;
                let cell = self.layout.cells.entry((row, column)).or_default();
                for (own, all) in cell.borders.iter_mut().zip(self.lines) {
                    *own = own.or(all);
                }
            }
        }
        table.set_document_layout(self.layout)?;
        model.insert(Object::Table(table))?;
        paragraph(&mut model, "X", section(20, 6000))?;
        let snapshot = Document::new(model)?.snapshot()?;
        let mut pages = paginate(&snapshot, &mut fonts(), &options())?;
        assert_eq!(pages.len(), 1);
        Ok(pages.remove(0))
    }
}

fn twips(emu: i64) -> i64 {
    (emu - MARGIN).div_euclid(EMU_PER_TWIP)
}

fn close(found: &[i64], word: &[i64], case: &str) {
    let near = found.iter().zip(word).all(|(a, b)| (a - b).abs() <= LEAST);
    assert!(
        near && found.len() == word.len(),
        "{case}: {found:?}, Word {word:?}"
    );
}

/// Left edges of the vertical lines.
fn uprights(page: &OutputPage) -> Vec<i64> {
    let upright = |r: &&PrintedRect| r.height > r.width;
    let mut found: Vec<_> = page
        .rects
        .iter()
        .filter(upright)
        .map(|r| twips(r.x))
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

#[test]
fn alignment_and_indent_place_a_table_as_word_does_in_each_mode() -> Result<()> {
    use Alignment::{Center, End, Start};
    let (narrow, wide) = ([1000, 2000], [1000, 5500]);
    let (uneven, normal) = ([200, 100], [108, 108]);
    for (alignment, indent, margins, widths, older, newer) in [
        (None, None, uneven, narrow, -4, 1),
        (None, Some(0), uneven, narrow, -203, 1),
        (None, Some(500), uneven, narrow, 296, 500),
        (None, Some(-300), uneven, narrow, -503, -299),
        (Some(Center), None, uneven, narrow, 1497, 1497),
        (Some(Center), Some(500), uneven, narrow, 1497, 1497),
        (Some(End), None, uneven, narrow, 3197, 2993),
        (Some(Start), Some(0), normal, narrow, -112, 1),
        (None, Some(0), normal, wide, -112, 1),
        (Some(Center), Some(0), normal, wide, -253, -256),
        (Some(End), Some(0), normal, wide, -395, -510),
    ] {
        for (mode, word) in [(12, older), (14, older), (15, newer)] {
            let mut case = Case::new(mode, 4, margins, widths);
            case.layout.alignment = alignment;
            case.layout.indent = indent;
            let page = case.page()?;
            let edges = [0, widths[0], widths[0] + widths[1]].map(|x| word + i64::from(x));
            let name = format!("{alignment:?} {indent:?} {widths:?} in mode {mode}");
            close(&uprights(&page), &edges, &name);
            assert!(page.overflow.is_empty(), "{name}");
        }
    }
    Ok(())
}

#[test]
fn a_table_from_right_to_left_is_mirrored_except_for_its_cell_margins() -> Result<()> {
    use Alignment::{Center, End, Start};
    for (alignment, indent, mode, word) in [
        (None, None, 12, [1497, 4997, 5998]),
        (None, None, 15, [1487, 4988, 5989]),
        (Some(Start), None, 15, [1487, 4988, 5989]),
        (None, Some(300), 12, [1396, 4899, 5898]),
        (None, Some(300), 15, [1187, 4688, 5689]),
        (Some(Center), None, 12, [748, 4248, 5249]),
        (Some(End), None, 12, [-203, 3297, 4299]),
        (Some(End), None, 15, [-4, 3497, 4498]),
    ] {
        let mut case = Case::new(mode, 4, [200, 100], [1000, 3500]);
        case.layout.right_to_left = true;
        case.layout.alignment = alignment;
        case.layout.indent = indent;
        let page = case.page()?;
        let name = format!("{alignment:?} {indent:?} in mode {mode}");
        close(&uprights(&page), &word, &name);
        let text = page.lines.iter().find(|l| &*l.text == "a").unwrap();
        close(&[twips(text.x)], &[word[1] + 204], &name);
    }
    for (mode, word) in [(12, [496, 3996, 4997]), (15, [488, 3989, 4990])] {
        let mut case = Case::new(mode, 4, [200, 100], [1000, 3500]);
        case.layout.right_to_left = true;
        case.layout.floating = Some(FloatingTable {
            horizontal: HorizontalOrigin::Margin,
            x: 500,
            y: 100,
            ..FloatingTable::default()
        });
        let name = format!("floating in mode {mode}");
        close(&uprights(&case.page()?), &word, &name);
    }
    let mut case = Case::new(15, 0, [200, 100], [1000, 3500]);
    case.layout.right_to_left = true;
    let first = case.layout.cells.entry((0, 0)).or_default();
    first.borders[3] = line(24);
    close(
        &uprights(&case.page()?),
        &[5943],
        "the start of the first cell",
    );
    Ok(())
}

#[test]
fn percentages_and_narrow_columns_follow_word() -> Result<()> {
    for (mode, word) in [(12, [-112, 1960, 6106]), (15, [1, 1999, 5994])] {
        let mut case = Case::new(mode, 4, [108; 2], [1000, 2000]);
        case.layout.indent = Some(0);
        case.layout.preferred_width = Some(PreferredWidth::Percent(5000));
        close(&uprights(&case.page()?), &word, "a whole width");
    }
    for (mode, widths, text, word) in [
        (12, [100, 2000], "", [-112, 124, 1989]),
        (15, [100, 2000], "", [1, 236, 2102]),
        (15, [100, 2000], "abc", [1, 236, 2102]),
        (15, [216, 2000], "abc", [1, 236, 2217]),
        (15, [250, 2000], "abc", [1, 251, 2253]),
    ] {
        let mut case = Case::new(mode, 4, [108; 2], widths);
        case.layout.indent = Some(0);
        case.texts = [text, "b"];
        let page = case.page()?;
        close(
            &uprights(&page),
            &word,
            &format!("{widths:?} in mode {mode}"),
        );
        let first = |line: &&PrintedLine| line.cell.is_some_and(|cell| cell.column == 0);
        let printed = page
            .lines
            .iter()
            .filter(first)
            .map(|l| &l.text[l.line.bytes.clone()]);
        assert_eq!(printed.collect::<Vec<_>>().concat(), text);
        assert_eq!(page.lines.iter().filter(first).count(), text.len().max(1));
        assert!(page.overflow.is_empty());
    }
    Ok(())
}

#[test]
fn an_automatic_width_follows_the_cells_up_to_the_end_of_the_text_area_as_in_word() -> Result<()> {
    for (widths, indent, older, newer) in [
        ([1000, 1500], 0, [-112, 889, 2390], [1, 1002, 2503]),
        ([3000, 3000], 0, [-112, 2889, 5890], [1, 2997, 5994]),
        ([4000, 4000], 0, [-112, 2997, 6106], [1, 2997, 5994]),
        ([3000, 3000], 500, [388, 3247, 6106], [500, 3247, 5994]),
        ([3500, 3500], -500, [-611, 2748, 6106], [-498, 2748, 5994]),
    ] {
        for (mode, word) in [(12, older), (15, newer)] {
            let mut case = Case::new(mode, 4, [108; 2], widths);
            case.layout.fixed = false;
            case.layout.indent = Some(indent);
            case.layout.preferred_width = Some(PreferredWidth::Auto);
            for (column, width) in (0..).zip(widths) {
                let cell = case.layout.cells.entry((0, column)).or_default();
                cell.preferred_width = Some(PreferredWidth::Twips(width));
            }
            let name = format!("{widths:?} at {indent} in mode {mode}");
            close(&uprights(&case.page()?), &word, &name);
        }
    }
    Ok(())
}

#[test]
fn the_lines_of_a_table_take_their_room_from_rows_and_text_as_in_word() -> Result<()> {
    // Start of the text in both columns, with the line at their left.
    for (mode, width, margin, word) in [
        (15, 24, 108, [138, 1639]),
        (15, 48, 108, [169, 1670]),
        (15, 24, 0, [61, 1562]),
        (15, 24, 20, [61, 1562]),
        (15, 24, 50, [80, 1581]),
        (15, 48, 0, [121, 1622]),
        (12, 24, 108, [1, 1502]),
        (12, 24, 0, [1, 1502]),
        (12, 48, 0, [1, 1502]),
    ] {
        let mut case = Case::new(mode, width, [margin; 2], [1500, 1500]);
        case.layout.indent = Some(0);
        let page = case.page()?;
        let found: Vec<_> = page.lines[..2].iter().map(|line| twips(line.x)).collect();
        close(
            &found,
            &word,
            &format!("margin {margin}, line {width}, mode {mode}"),
        );
    }
    // How much lower than without lines the text of each row and the paragraph below stand.
    let baselines = |sides: [u16; 4], height: Option<RowLayout>| -> Result<Vec<i64>> {
        let mut case = Case::new(15, 0, [108; 2], [1500, 1500]);
        case.rows = 3;
        for row in 0..3 {
            for column in 0..2 {
                let [top, bottom, inside, upright] = sides.map(|n| line(n).filter(|_| n > 0));
                let cell = case.layout.cells.entry((row, column)).or_default();
                cell.borders = [
                    if row == 0 { top } else { inside },
                    upright,
                    if row == 2 { bottom } else { inside },
                    upright,
                ];
            }
            case.layout.rows.extend(height.map(|height| (row, height)));
        }
        let page = case.page()?;
        let mut found: Vec<_> = page.lines.iter().map(|line| twips(line.baseline)).collect();
        found.dedup();
        Ok(found)
    };
    let height = |exact| RowLayout {
        height: Some(600),
        exact,
        ..RowLayout::default()
    };
    let (least, exact) = (Some(height(false)), Some(height(true)));
    for (sides, rows, word) in [
        ([4, 4, 4, 4], None, [12, 19, 28, 41]),
        ([24, 24, 24, 24], None, [60, 120, 180, 240]),
        ([48, 48, 48, 48], None, [120, 241, 360, 480]),
        ([24, 0, 0, 0], None, [60, 60, 60, 60]),
        ([0, 24, 0, 0], None, [0, 0, 0, 60]),
        ([0, 0, 24, 0], None, [0, 60, 120, 120]),
        ([0, 0, 0, 24], None, [0, 0, 0, 0]),
        ([24, 24, 24, 24], least, [60, 120, 180, 240]),
        ([24, 24, 24, 24], exact, [60, 60, 60, 60]),
    ] {
        let plain = baselines([0; 4], rows)?;
        let found = baselines(sides, rows)?;
        let lower: Vec<_> = found.iter().zip(&plain).map(|(a, b)| a - b).collect();
        close(&lower, &word, &format!("{sides:?} {rows:?}"));
    }
    Ok(())
}

#[test]
fn a_table_beyond_the_paper_is_cut_off_there_and_its_text_is_named() -> Result<()> {
    let mut case = Case::new(15, 4, [108; 2], [6000, 2000]);
    for column in 0..2 {
        let cell = case.layout.cells.entry((0, column)).or_default();
        cell.fill = Some([9, 9, 9]);
    }
    let page = case.page()?;
    assert!(
        page.rects
            .iter()
            .all(|r| r.x >= 0 && r.x + r.width <= page.width)
    );
    let filled = page.rects.iter().filter(|r| r.color == [9, 9, 9]);
    assert_eq!(filled.map(|r| r.x + r.width).max(), Some(page.width));
    assert!(page.overflow.is_empty());

    let case = Case::new(15, 4, [108; 2], [6700, 2000]);
    let page = case.page()?;
    let [hidden] = page.overflow.as_slice() else {
        panic!("{:?}", page.overflow);
    };
    assert_eq!(
        (hidden.cause, hidden.bytes.clone()),
        (OverflowCause::BesidePage, 0..1)
    );
    assert_eq!(
        hidden.cell.map(|cell| (cell.row, cell.column)),
        Some((0, 1))
    );
    Ok(())
}

/// A cell whose text runs in this direction, over all rows, beside level cells.
fn turned(
    (direction, vertical): (CellDirection, VerticalAlign),
    texts: [(&str, Alignment); 2],
    (rows, height): (u32, Option<u32>),
) -> Result<Vec<OutputPage>> {
    let mut model = Model::default();
    model.set_word_settings(WordSettings {
        compatibility_mode: Some(15),
        ..WordSettings::default()
    })?;
    let mut table = Table::new(rows, 2)?;
    let mut layout = TableLayout {
        fixed: true,
        margins: [None, Some(108), None, Some(108)],
        widths: vec![1500, 2000],
        ..TableLayout::default()
    };
    for row in 0..rows {
        let text = "x".into();
        table.set(
            row,
            1,
            Cell {
                text,
                ..Cell::default()
            },
        )?;
        layout.cells.entry((row, 1)).or_default().borders = [line(4); 4];
        if height.is_some() {
            let exact = RowLayout {
                height,
                exact: true,
                ..RowLayout::default()
            };
            layout.rows.insert(row, exact);
        }
    }
    let text = texts.map(|(text, _)| text).join("\n");
    table.set(
        0,
        0,
        Cell {
            text,
            row_span: rows,
            ..Cell::default()
        },
    )?;
    let cell = layout.cells.entry((0, 0)).or_default();
    (cell.direction, cell.vertical) = (direction, vertical);
    cell.borders = [line(4); 4];
    table.set_document_layout(layout)?;
    let id = model.insert(Object::Table(table))?;
    model.adopt_cells(id)?;
    let (row, column) = (0, 0);
    let at = CellAddress {
        table: id,
        row,
        column,
    };
    for (&id, (_, alignment)) in model.story(at)?.to_vec().iter().zip(texts) {
        let format = ParagraphFormat {
            alignment: Some(alignment),
            ..ParagraphFormat::default()
        };
        model.set_paragraph_format(id, format)?;
    }
    // Three rows of 1500 twips do not fit on a page.
    let mut paper = section(1, 6000);
    paper.page.height = 1440 + 4000;
    paragraph(&mut model, "X", paper)?;
    let snapshot = Document::new(model)?.snapshot()?;
    paginate(&snapshot, &mut fonts(), &options())
}

fn upright(page: &OutputPage) -> Vec<&PrintedLine> {
    let turned = page.lines.iter().filter(|line| line.turn != Turn::None);
    turned.collect()
}

#[test]
fn turned_text_starts_at_the_side_and_end_that_word_gives_it() -> Result<()> {
    use Alignment::{Center, End, Start};
    use CellDirection::{BottomToTop, TopToBottom};
    let row = ROW / EMU_PER_TWIP;
    let spare = 1500 - 216 - 2 * row;
    for (vertical, lower) in [
        (VerticalAlign::Top, 0),
        (VerticalAlign::Center, spare / 2),
        (VerticalAlign::Bottom, spare),
    ] {
        let texts = [("AB", Start), ("CD", Start)];
        let one = (1, Some(2000));
        let pages = turned((TopToBottom, vertical), texts, one)?;
        let [first, second] = upright(&pages[0])[..] else {
            panic!("{:?}", pages[0].lines);
        };
        // Word's first baseline lies one ascent left of 1397, its lines start at 11.
        let (a, b) = (first.bounds(), second.bounds());
        close(
            &[twips(a.right), twips(b.right)],
            &[1397 - lower, 1397 - lower - row],
            "down",
        );
        close(&[twips(a.top), twips(b.top)], &[11, 11], "down");
        assert_eq!((first.x, first.turn), (a.right - ASCENT, Turn::Clockwise));

        let pages = turned((BottomToTop, vertical), texts, one)?;
        let [first, second] = upright(&pages[0])[..] else {
            panic!("{:?}", pages[0].lines);
        };
        let (a, b) = (first.bounds(), second.bounds());
        close(
            &[twips(a.left), twips(b.left)],
            &[113 + lower, 113 + lower + row],
            "up",
        );
        close(&[twips(a.bottom), twips(b.bottom)], &[2001, 2001], "up");
        assert_eq!(
            (first.x, first.turn),
            (a.left + ASCENT, Turn::Counterclockwise)
        );
    }
    let texts = [("AB", Center), ("CD", End)];
    let pages = turned((TopToBottom, VerticalAlign::Top), texts, (1, Some(2000)))?;
    let [first, second] = upright(&pages[0])[..] else {
        panic!("{:?}", pages[0].lines);
    };
    let middle = (first.bounds().top + first.bounds().bottom) / 2;
    close(
        &[twips(middle), twips(second.bounds().bottom)],
        &[1006, 2001],
        "aligned",
    );
    Ok(())
}

#[test]
fn turned_text_takes_the_height_of_its_cell_on_the_first_page() -> Result<()> {
    let texts = [("AB", Alignment::Center), ("C", Alignment::Start)];
    let style = (CellDirection::BottomToTop, VerticalAlign::Center);
    let pages = turned(style, texts, (4, Some(1500)))?;
    assert_eq!(pages.len(), 2);
    let bounds = upright(&pages[0])[0].bounds();
    close(
        &[twips((bounds.top + bounds.bottom) / 2)],
        &[1506],
        "two of four rows",
    );
    assert!(upright(&pages[1]).is_empty());

    // Without any height the row keeps the first line, and longer text is cut off at the side.
    let long = "ABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let pages = turned(style, [(long, Alignment::Start); 2], (1, None))?;
    let cell = pages[0].fragments.iter().find(|f| f.address.column == 0);
    let bounds = cell
        .map(|f| f.bounds)
        .ok_or(PaginationError::InvalidGeometry)?;
    let height = (bounds.bottom - bounds.top) / EMU_PER_TWIP;
    close(
        &[height],
        &[ROW / EMU_PER_TWIP + 20],
        "a row without a height",
    );
    let hidden = pages[0].overflow.iter();
    assert!(hidden.clone().count() > 0);
    assert!(
        hidden
            .into_iter()
            .all(|o| o.cause == OverflowCause::FixedRow)
    );
    let inside = |line: &&PrintedLine| {
        let b = line.bounds();
        b.left >= bounds.left && b.right <= bounds.right
    };
    assert!(upright(&pages[0]).iter().all(inside));
    Ok(())
}

/// Heights of the lines across the table on each page, and the baselines of its first column.
type Cut = (Vec<(i64, i64)>, Vec<i64>);

/// A table of two columns with lines in eighths of a point at the top, the bottom and between
/// rows, and text of so many lines in its first cell. Every line of text is 400 twips high.
fn cut(
    sides: [u16; 3],
    (rows, lines): (u32, usize),
    edit: impl FnOnce(&mut TableLayout),
) -> Result<Vec<Cut>> {
    let mut model = Model::default();
    model.set_word_settings(WordSettings {
        compatibility_mode: Some(15),
        ..WordSettings::default()
    })?;
    let [top, bottom, inside] = sides.map(|n| line(n).filter(|_| n > 0));
    let mut table = Table::new(rows, 2)?;
    let mut layout = TableLayout {
        fixed: true,
        widths: vec![1500, 1500],
        lines: [top, bottom, inside],
        ..TableLayout::default()
    };
    for row in 0..rows {
        for column in 0..2 {
            let first = (row, column) == (0, 0);
            let text = vec!["a"; if first { lines } else { 1 }].join("\n");
            table.set(
                row,
                column,
                Cell {
                    text,
                    ..Cell::default()
                },
            )?;
            let cell = layout.cells.entry((row, column)).or_default();
            cell.line = Some(LineSpacing::Exact(400));
            cell.borders[0] = if row == 0 { top } else { inside };
            cell.borders[2] = if row + 1 == rows { bottom } else { inside };
        }
    }
    edit(&mut layout);
    table.set_document_layout(layout)?;
    model.insert(Object::Table(table))?;
    let mut paper = section(1, 6000);
    paper.page.height = 1440 + 4000;
    paragraph(&mut model, "X", paper)?;
    let snapshot = Document::new(model)?.snapshot()?;
    let pages = paginate(&snapshot, &mut fonts(), &options())?;
    let cut = |page: &OutputPage| {
        let across = page.rects.iter().filter(|r| r.width > r.height);
        let mut across: Vec<_> = across
            .map(|r| (twips(r.y), twips(r.y + r.height)))
            .collect();
        across.sort_unstable();
        across.dedup();
        let first = page.lines.iter().filter(|line| {
            line.cell.is_none_or(|cell| cell.column == 0) && !line.line.bytes.is_empty()
        });
        (across, first.map(|l| twips(l.bounds().top)).collect())
    };
    Ok(pages.iter().map(cut).collect())
}

#[test]
fn a_page_break_closes_and_opens_a_table_with_its_outer_lines_as_in_word() -> Result<()> {
    let nothing = |_: &mut TableLayout| {};
    let own = |row: u32, side: usize, width: u16| {
        move |layout: &mut TableLayout| {
            for column in 0..2 {
                let cell = layout.cells.entry((row, column)).or_default();
                cell.borders[side] = line(width);
            }
        }
    };
    let least = |height| {
        move |layout: &mut TableLayout| {
            let row = RowLayout {
                height: Some(height),
                ..RowLayout::default()
            };
            layout.rows.insert(0, row);
        }
    };
    // For each page the first and the last line, and the number of lines of text in the first column.
    let check = |name: &str, found: Vec<Cut>, word: &[([(i64, i64); 2], usize)]| {
        assert_eq!(found.len(), word.len(), "{name}: {found:?}");
        for ((across, texts), (ends, count)) in found.iter().zip(word) {
            let [Some(first), Some(last)] = [across.first(), across.last()] else {
                panic!("{name}: {found:?}");
            };
            let found = [first.0, first.1, last.0, last.1];
            let [a, b] = *ends;
            close(&found, &[a.0, a.1, b.0, b.1], name);
            assert_eq!(texts.len(), *count, "{name}");
        }
    };
    // The paragraph below the table counts as one more line on the last page.
    let whole = cut([48, 48, 4], (12, 1), nothing)?;
    let pages = [([(1, 121), (3802, 3922)], 9), ([(1, 121), (1341, 1461)], 4)];
    check("whole rows", whole, &pages);
    let bare = cut([48, 48, 0], (12, 1), nothing)?;
    let pages = [([(1, 121), (3723, 3843)], 9), ([(1, 121), (1322, 1442)], 4)];
    check("no line between rows", bare, &pages);
    let split = cut([48, 48, 4], (2, 14), nothing)?;
    let pages = [([(1, 121), (3723, 3843)], 9), ([(1, 121), (2532, 2652)], 7)];
    check("a split row", split, &pages);
    let inside = cut([4, 4, 48], (3, 14), nothing)?;
    let pages = [([(1, 11), (3612, 3622)], 9), ([(1, 11), (3053, 3063)], 8)];
    check("thick lines between rows", inside, &pages);
    let last = cut([24, 48, 4], (1, 14), nothing)?;
    let pages = [([(1, 61), (3663, 3783)], 9), ([(1, 61), (2061, 2181)], 6)];
    check("the last row", last, &pages);
    let below = cut([4; 3], (12, 1), own(8, 2, 48))?;
    let pages = [([(1, 11), (3692, 3812)], 9), ([(1, 11), (1231, 1241)], 4)];
    check("a line of the cell below", below, &pages);
    let above = cut([4; 3], (12, 1), own(9, 0, 48))?;
    let pages = [([(1, 11), (3692, 3702)], 9), ([(1, 121), (1341, 1351)], 4)];
    check("a line of the cell above", above, &pages);
    // Nothing of a minimum height goes on when the text has ended.
    let minimum = cut([24; 3], (1, 1), least(6000))?;
    assert_eq!(minimum.len(), 2);
    close(
        &[minimum[0].0[1].0, minimum[0].0[1].1],
        &[3941, 4001],
        "a minimum height",
    );
    assert_eq!((minimum[1].0.len(), minimum[1].1.len()), (0, 1));
    // The line that closes the table needs room as well.
    for (height, rows) in [(492, 8), (496, 7), (500, 7)] {
        let edit = |layout: &mut TableLayout| {
            for row in 0..8 {
                let exact = RowLayout {
                    height: Some(height),
                    exact: true,
                    ..RowLayout::default()
                };
                layout.rows.insert(row, exact);
            }
        };
        let pages = cut([24; 3], (8, 1), edit)?;
        assert_eq!(pages[0].1.len(), rows, "rows of {height}");
    }
    Ok(())
}

#[test]
fn the_largest_margins_of_a_row_count_for_all_its_cells_as_in_word() -> Result<()> {
    type Margins = [Option<u32>; 4];
    const NONE: Margins = [None; 4];
    let both = |top, bottom| [Some(top), None, Some(bottom), None];
    let (least, exact) = (Some((1000, false)), Some((1000, true)));
    // Margins of the table and of both cells in the second row, the height of all rows, the lines of
    // text in the first cell, and the upper edges of the text in the first column and below.
    for (name, table, cells, height, word) in [
        ("none", NONE, [NONE; 2], least, [0, 1002, 2003, 3001]),
        (
            "minimum",
            both(100, 60),
            [NONE; 2],
            least,
            [101, 1261, 2423, 3482],
        ),
        (
            "low minimum",
            both(100, 60),
            [NONE; 2],
            Some((450, false)),
            [101, 711, 1321, 1832],
        ),
        (
            "no minimum",
            both(100, 60),
            [NONE; 2],
            None,
            [101, 661, 1223, 1681],
        ),
        (
            "exact",
            both(100, 60),
            [NONE; 2],
            exact,
            [101, 1163, 2221, 3182],
        ),
        (
            "top",
            NONE,
            [both(200, 0), NONE],
            least,
            [0, 1201, 2202, 3204],
        ),
        (
            "top beside",
            NONE,
            [NONE, both(200, 0)],
            least,
            [0, 1201, 2202, 3204],
        ),
        (
            "bottom beside",
            NONE,
            [NONE, both(0, 200)],
            least,
            [0, 1002, 2202, 3204],
        ),
        (
            "one each",
            NONE,
            [both(200, 0), both(0, 120)],
            least,
            [0, 1201, 2322, 3324],
        ),
        (
            "overridden",
            both(100, 60),
            [both(0, 0); 2],
            least,
            [101, 1163, 2262, 3324],
        ),
        (
            "exact, bottom",
            NONE,
            [NONE, both(0, 200)],
            exact,
            [0, 1002, 2202, 3204],
        ),
        (
            "exact, top",
            NONE,
            [NONE, both(200, 0)],
            exact,
            [0, 1201, 2003, 3001],
        ),
    ] {
        let found = cut([0; 3], (3, 1), |layout| {
            layout.margins = table;
            for (column, margins) in (0..).zip(cells) {
                layout.cells.entry((1, column)).or_default().margins = margins;
            }
            for row in 0..3 {
                let rule = height.map(|(height, exact)| RowLayout {
                    height: Some(height),
                    exact,
                    ..RowLayout::default()
                });
                layout.rows.extend(rule.map(|rule| (row, rule)));
            }
        })?;
        assert_eq!(found.len(), 1, "{name}");
        close(&found[0].1, &word, name);
    }
    Ok(())
}
