use crate::odf::write_rgb as rgb;
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use eoc_model::{
    Alignment, BorderStyle, BoxDesign, CellDirection, CellLayout, Format, RowLayout, TextFormat,
    VerticalAlign,
};

use super::super::flow::{line_attribute, points};
use super::*;
use crate::xml::{Edits, escape};
use text::FO;

pub(in crate::odf) struct Writer {
    modern: bool,
    /// Writes equal columns and empty cells one by one, as PowerPoint sees only the first of a
    /// group, and the format of the text with the cell.
    pub(in crate::odf) slides: bool,
    used: BTreeSet<String>,
    styles: BTreeMap<String, String>,
    next: usize,
    pub(in crate::odf) additions: String,
    budget: usize,
    /// Cells with blocks are left open for them.
    open: bool,
    /// The page style that the next table begins.
    master: Option<String>,
}

/// Marks the place of the blocks of a cell. XML cannot hold this character.
const OPENING: char = '\u{1}';

fn push(target: &mut String, fragment: &str) -> Result<()> {
    if fragment.len() > MAX_EXPANDED_BYTES - target.len() {
        return Err(Error::Limit);
    }
    target
        .try_reserve(fragment.len())
        .map_err(|_| Error::Limit)?;
    target.push_str(fragment);
    Ok(())
}

fn style_xml(family: &str, name: &str, master: &str, properties: &str, text: &str) -> String {
    let mut children = String::new();
    if !properties.is_empty() {
        children = format!("<style:{family}-properties {properties}/>");
    }
    if !text.is_empty() {
        children.push_str(&format!("<style:text-properties{text}/>"));
    }
    format!(
        r#"<style:style xmlns:style="{STYLE}" xmlns:fo="{FO}" xmlns:table="{TABLE}" style:family="{family}" style:name="{name}"{master}>{children}</style:style>"#
    )
}

/// Attributes for the text of a cell. Programs use them in tables on slides only.
fn cell_text(format: &Format, slides: bool) -> Result<String> {
    if *format == Format::default() {
        return Ok(String::new());
    }
    if !slides {
        return Err(Error::Unrepresentable);
    }
    super::super::properties::text_xml_attributes(&super::super::properties::slide_attributes(
        format,
    )?)
}

fn cell_properties(layout: &CellLayout, modern: bool) -> Result<String> {
    let mut attributes = String::new();
    let mode = match layout.direction {
        CellDirection::LeftToRight => None,
        CellDirection::RightToLeft => Some("rl-tb"),
        CellDirection::TopToBottom => Some("tb-rl"),
        CellDirection::BottomToTop if modern => Some("sideways-lr"),
        CellDirection::BottomToTop => return Err(Error::Unrepresentable),
    };
    if let Some(mode) = mode {
        attributes.push_str(&format!(r#" style:writing-mode="{mode}""#));
    }
    match layout.vertical {
        VerticalAlign::Top => {}
        VerticalAlign::Center => attributes.push_str(r#" style:vertical-align="middle""#),
        VerticalAlign::Bottom => attributes.push_str(r#" style:vertical-align="bottom""#),
    }
    if let Some(fill) = layout.fill {
        attributes.push_str(&format!(r#" fo:background-color="{}""#, rgb(fill)));
    }
    for (side, margin) in PADDING.iter().zip(layout.margins) {
        if let Some(margin) = margin {
            attributes.push_str(&format!(r#" fo:{side}="{}""#, points(margin)));
        }
    }
    for (side, border) in SIDES.iter().zip(layout.borders) {
        let Some(border) = border else {
            continue;
        };
        let style = match border.style {
            BorderStyle::Single => "solid",
            BorderStyle::Double => "double",
            BorderStyle::Dotted => "dotted",
            BorderStyle::Dashed => "dashed",
        };
        let n = border.width_eighth_pt;
        let color = rgb(border.color);
        attributes.push_str(&format!(
            r#" fo:{side}="{}.{:03}pt {style} {color}""#,
            n / 8,
            n % 8 * 125
        ));
    }
    Ok(attributes)
}

fn row_properties(layout: RowLayout) -> String {
    let mut attrs = String::new();
    if let Some(height) = layout.height {
        let key = if layout.exact {
            "row-height"
        } else {
            "min-row-height"
        };
        attrs.push_str(&format!(r#" style:{key}="{}""#, points(height)));
    }
    if layout.keep_together {
        attrs.push_str(r#" fo:keep-together="always""#);
    }
    attrs
}

fn repeat(n: u32) -> String {
    if n > 1 {
        format!(r#" table:number-columns-repeated="{n}""#)
    } else {
        String::new()
    }
}

impl Writer {
    pub(in crate::odf) fn new(root: Node<'_, '_>) -> Result<Self> {
        let mut used = BTreeSet::new();
        let mut styles = BTreeMap::new();
        let mut available = MAX_EXPANDED_BYTES;
        for node in root.descendants().filter(Node::is_element) {
            for a in node.attributes().filter(|a| {
                a.name() == "style-name"
                    || a.name().ends_with("-style-name")
                    || a.namespace() == Some(STYLE) && a.name() == "name"
            }) {
                if a.value().starts_with("EOC") && !used.contains(a.value()) {
                    charge(&mut available, a.value().len() + size_of::<String>(), 1)?;
                    used.insert(a.value().to_owned());
                }
            }
            if !node.has_tag_name((STYLE, "style"))
                || !node
                    .parent_element()
                    .is_some_and(|p| p.has_tag_name((OFFICE, "automatic-styles")))
            {
                continue;
            }
            let Some(name) = node.attribute_node((STYLE, "name")) else {
                continue;
            };
            if !name
                .value()
                .strip_prefix("EOC")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            {
                continue;
            }
            let xml = node.document().input_text();
            let span = node.range();
            let value = name.range_value();
            charge(
                &mut available,
                span.len() + size_of::<(String, String)>(),
                1,
            )?;
            let key = [&xml[span.start..value.start], &xml[value.end..span.end]].concat();
            styles.insert(key, name.value().to_owned());
        }
        Ok(Self {
            modern: version(root)?,
            slides: false,
            used,
            styles,
            next: 0,
            additions: String::new(),
            budget: MAX_EXPANDED_BYTES,
            open: false,
            master: None,
        })
    }

    fn style(&mut self, family: &str, properties: &str) -> Result<String> {
        self.style_with(family, properties, "")
    }

    fn style_with(&mut self, family: &str, properties: &str, text: &str) -> Result<String> {
        let properties = properties.trim_ascii();
        if properties.is_empty() && text.is_empty() {
            return Ok(String::new());
        }
        let master = match &self.master {
            Some(name) if family == "table" => {
                format!(r#" style:master-page-name="{}""#, escape(name)?)
            }
            _ => String::new(),
        };
        if family == "table" {
            self.master = None;
        }
        let template = style_xml(family, "", &master, properties, text);
        let name = match self.styles.entry(template) {
            Entry::Occupied(existing) => existing.into_mut(),
            Entry::Vacant(slot) => {
                let name = loop {
                    let current = format!("EOC{}", self.next);
                    self.next += 1;
                    if !self.used.contains(&current) {
                        break current;
                    }
                };
                push(
                    &mut self.additions,
                    &style_xml(family, &name, &master, properties, text),
                )?;
                slot.insert(name)
            }
        };
        let prefix = if matches!(family, "paragraph" | "text") {
            "text"
        } else {
            "table"
        };
        Ok(format!(r#" {prefix}:style-name="{name}""#))
    }

    fn columns(&mut self, count: u32, layout: &TableLayout, xml: &mut String) -> Result<()> {
        let mut column = 0;
        while column < count {
            let width = layout.widths.get(column as usize);
            let mut next = column + 1;
            while !self.slides && next < count && layout.widths.get(next as usize) == width {
                next += 1;
            }
            let mut props = format!(r#"style:use-optimal-column-width="{}""#, !layout.fixed);
            if let Some(&n) = width {
                props.push_str(&format!(r#" style:column-width="{}""#, points(n)));
            }
            let style = self.style("table-column", &props)?;
            push(
                xml,
                &format!(r#"<table:table-column{style}{}/>"#, repeat(next - column)),
            )?;
            column = next;
        }
        Ok(())
    }

    /// A line from `start` in the text of the cell. PowerPoint takes the format of a text from spans
    /// only, so each states all of it.
    fn spans(
        &mut self,
        line: &str,
        start: usize,
        format: &Format,
        runs: &[TextFormat],
    ) -> Result<String> {
        let mut xml = String::new();
        let mut at = 0;
        loop {
            let run = runs.iter().find(|run| run.bytes.end > start + at);
            let begin = run.map_or(line.len(), |run| run.bytes.start.saturating_sub(start));
            let (end, format) = match run {
                Some(run) if begin <= at => {
                    let mut own = format.clone();
                    own.overlay(&run.format);
                    (run.bytes.end - start, own)
                }
                _ => (begin, format.clone()),
            };
            let end = end.min(line.len());
            let piece = line.get(at..end).ok_or(Error::Unrepresentable)?;
            let value = text::content(piece, false)?;
            let attributes = cell_text(&format, self.slides)?;
            if attributes.is_empty() {
                xml.push_str(&value);
            } else {
                let style = self.style_with("text", "", &attributes)?;
                xml.push_str(&format!("<text:span{style}>{value}</text:span>"));
            }
            at = end;
            if at >= line.len() {
                return Ok(xml);
            }
        }
    }

    fn cell(
        &mut self,
        cell: &Cell,
        format: &CellLayout,
        xml: &mut String,
        depth: usize,
    ) -> Result<()> {
        let blocks = !format.story.is_empty();
        if cell.style.is_some() || cell.text.contains('\r') || blocks && !self.open {
            return Err(Error::Unrepresentable);
        }
        charge(&mut self.budget, cell.text.len(), 1)?;
        if format != &CellLayout::default() {
            charge(&mut self.budget, size_of::<CellLayout>(), 1)?;
        }
        let attrs = cell_properties(format, self.modern)?;
        let text = cell_text(&format.format, self.slides)?;
        let mut style = self.style_with("table-cell", &attrs, &text)?;
        for (span, key) in [(cell.row_span, ROW_SPAN), (cell.column_span, COL_SPAN)] {
            if span > 1 {
                style.push_str(&format!(r#" table:{key}="{span}""#));
            }
        }
        if blocks {
            if format.horizontal.is_some() || format.line.is_some() || format.flow.is_some() {
                return Err(Error::Unrepresentable);
            }
            let cell = format!("<table:table-cell{style}>{OPENING}</table:table-cell>");
            return push(xml, &cell);
        }
        if cell.text.is_empty()
            && text.is_empty()
            && format.nested.is_empty()
            && format.horizontal.is_none()
            && format.line.is_none()
        {
            return push(xml, &format!("<table:table-cell{style}/>"));
        }
        if !cell.text.is_empty() && format.nested.is_empty() {
            style.push_str(r#" office:value-type="string""#);
        }
        push(xml, &format!("<table:table-cell{style}>"))?;
        let mut properties = Vec::new();
        if let Some(a) = format.horizontal {
            let align = match a {
                Alignment::Start => "start",
                Alignment::End => "end",
                Alignment::Center => "center",
                Alignment::Justify => "justify",
                Alignment::Distribute => return Err(Error::Unrepresentable),
            };
            properties.push(format!(r#"fo:text-align="{align}""#));
        }
        if let Some(((space, name), value)) = format.line.map(line_attribute) {
            let prefix = if space == STYLE { "style" } else { "fo" };
            properties.push(format!(r#"{prefix}:{name}="{value}""#));
        }
        let paragraph = if properties.is_empty() {
            String::new()
        } else {
            self.style("paragraph", &properties.join(" "))?
        };
        let mut nested = format.nested.iter().peekable();
        let mut count = 0;
        let runs = format.runs.as_deref().map(|runs| runs.moved(&cell.text));
        if runs
            .as_ref()
            .is_some_and(|runs| !self.slides || runs.design != BoxDesign::default())
        {
            return Err(Error::Unrepresentable);
        }
        let runs = runs.as_ref().map_or(&[][..], |runs| &runs.formats);
        let mut start = 0;
        for line in cell.text.split('\n') {
            while nested.peek().is_some_and(|(at, _)| *at == count) {
                let (_, child) = nested.next().ok_or(Error::Unrepresentable)?;
                self.table(child, None, xml, depth - 1)?;
            }
            if !cell.text.is_empty()
                || !text.is_empty()
                || !paragraph.is_empty()
                || nested.peek().is_some()
            {
                let value = self.spans(line, start, &format.format, runs)?;
                push(xml, &format!("<text:p{paragraph}>{value}</text:p>"))?;
            }
            count += 1;
            start += line.len() + 1;
        }
        for (at, child) in nested {
            if *at != count {
                return Err(Error::Unrepresentable);
            }
            self.table(child, None, xml, depth - 1)?;
        }
        push(xml, "</table:table-cell>")
    }

    fn table(
        &mut self,
        table: &Table,
        name: Option<&str>,
        xml: &mut String,
        depth: usize,
    ) -> Result<()> {
        if depth == 0 {
            return Err(Error::Limit);
        }
        grid(table.rows(), table.columns(), &mut self.budget)?;
        if depth != LEVELS {
            charge(&mut self.budget, size_of::<(u32, Table)>(), 1)?;
        }
        let empty = TableLayout::default();
        let layout = table.document_layout().unwrap_or(&empty);
        if layout.preferred_width.is_some()
            || layout.floating.is_some()
            || layout.margins.iter().any(Option::is_some)
            || layout.widths.contains(&0)
            || layout
                .cells
                .values()
                .any(|cell| cell.preferred_width.is_some())
            || layout.rows.values().any(|row| row.before + row.after > 0)
        {
            return Err(Error::Unrepresentable);
        }
        let mut props =
            r#"table:border-model="collapsing" style:may-break-between-rows="true""#.to_owned();
        if !layout.widths.is_empty() {
            let width: i64 = layout.widths.iter().copied().map(i64::from).sum();
            if width > i64::from(u32::MAX) {
                return Err(Error::Unrepresentable);
            }
            props.push_str(&format!(r#" style:width="{}""#, points(width)));
        }
        let align = match layout.alignment {
            None | Some(Alignment::Start) if layout.widths.is_empty() => None,
            None | Some(Alignment::Start) => Some("left"),
            Some(Alignment::Center) => Some("center"),
            Some(Alignment::End) => Some("right"),
            Some(Alignment::Justify | Alignment::Distribute) => return Err(Error::Unrepresentable),
        };
        if let Some(align) = align {
            props.push_str(&format!(r#" table:align="{align}""#));
        }
        if layout.right_to_left {
            props.push_str(r#" style:writing-mode="rl-tb""#);
        }
        if let Some(indent) = layout.indent.filter(|&n| n != 0) {
            props.push_str(&format!(r#" fo:margin-left="{}""#, points(indent)));
        }
        let style = self.style("table", &props)?;
        push(
            xml,
            &format!(
                r#"<table:table xmlns:table="{TABLE}" xmlns:text="{TEXT}" xmlns:office="{OFFICE}"{style}"#
            ),
        )?;
        if let Some(name) = name {
            let name = escape(name)?.replace('\n', "&#10;").replace('\t', "&#9;");
            push(xml, &format!(r#" table:name="{name}""#))?;
        }
        push(xml, ">")?;
        self.columns(table.columns(), layout, xml)?;
        let mut occupied = vec![0; table.columns() as usize];
        let empty_cell = Cell::default();
        let blank = CellLayout::default();
        for row in 0..table.rows() {
            if row == 0 && layout.header_rows > 0 {
                push(xml, "<table:table-header-rows>")?;
            }
            let row_style = if let Some(&layout) = layout.rows.get(&row) {
                charge(&mut self.budget, size_of::<RowLayout>(), 1)?;
                self.style("table-row", &row_properties(layout))?
            } else {
                String::new()
            };
            push(xml, &format!("<table:table-row{row_style}>"))?;
            let mut col = 0;
            while col < table.columns() {
                let covered = occupied[col as usize] > row;
                let cell = table.cell(row, col);
                let format = layout.cells.get(&(row, col));
                if covered {
                    if cell.is_some() || format.is_some() {
                        return Err(Error::Unrepresentable);
                    }
                    push(xml, "<table:covered-table-cell/>")?;
                    col += 1;
                    continue;
                }
                if cell.is_none() && format.is_none() {
                    let mut next = col + 1;
                    while !self.slides
                        && next < table.columns()
                        && occupied[next as usize] <= row
                        && table.cell(row, next).is_none()
                        && !layout.cells.contains_key(&(row, next))
                    {
                        next += 1;
                    }
                    push(xml, &format!("<table:table-cell{}/>", repeat(next - col)))?;
                    col = next;
                    continue;
                }
                let cell = cell.unwrap_or(&empty_cell);
                let right = col + cell.column_span;
                occupied[col as usize..right as usize].fill(row + cell.row_span);
                self.cell(cell, format.unwrap_or(&blank), xml, depth)?;
                col += 1;
            }
            push(xml, "</table:table-row>")?;
            if row + 1 == layout.header_rows {
                push(xml, "</table:table-header-rows>")?;
            }
        }
        push(xml, "</table:table>")
    }

    /// The markup of a table around the blocks of its cells, one piece more than cells with blocks.
    pub(super) fn pieces(&mut self, table: &Table, master: Option<String>) -> Result<Vec<String>> {
        self.master = master;
        let mut xml = String::new();
        charge(&mut self.budget, size_of::<Object>(), 1)?;
        self.open = true;
        let written = self.table(table, None, &mut xml, LEVELS);
        self.open = false;
        written?;
        Ok(xml.split(OPENING).map(str::to_owned).collect())
    }

    pub(in crate::odf) fn write(
        &mut self,
        table: &Table,
        original: Option<Node<'_, '_>>,
    ) -> Result<String> {
        if original.is_some_and(|n| !n.has_tag_name((TABLE, "table"))) {
            return Err(Error::Unrepresentable);
        }
        let name = original.and_then(|n| n.attribute((TABLE, "name")));
        let mut xml = String::new();
        charge(&mut self.budget, size_of::<Object>(), 1)?;
        self.table(table, name, &mut xml, LEVELS)?;
        Ok(xml)
    }

    pub(in crate::odf::word) fn finish(self, root: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
        if self.additions.is_empty() {
            return Ok(());
        }
        let mut styles = root
            .children()
            .filter(|n| n.has_tag_name((OFFICE, "automatic-styles")));
        if let Some(existing) = styles.next() {
            if styles.next().is_some() {
                return Err(Error::InvalidPackage);
            }
            return edits.append(existing, self.additions);
        }
        let body = root
            .children()
            .find(|n| n.has_tag_name((OFFICE, "body")))
            .ok_or(Error::InvalidXml)?;
        let at = body.range().start;
        edits.replace(
            at..at,
            format!(
                r#"<office:automatic-styles xmlns:office="{OFFICE}">{}</office:automatic-styles>"#,
                self.additions
            ),
        );
        Ok(())
    }
}
