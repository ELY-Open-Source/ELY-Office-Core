//! ODF 1.4 Part 3 §§17.6–17.8, 20.204, 20.207, 20.225 and 20.317.
use std::collections::BTreeMap;

use eoc_model::{EMU_PER_TWIP, LineSpacing, ParagraphFlow, TabAlignment, TabLeader, TabStop};
use roxmltree::Node;

use super::properties::attributes;
use crate::odf::{OFFICE, STYLE, slides::scaled_emu, text::FO};
use crate::xml::Edits;
use crate::{Error, OdfVersion, Result};

pub(in crate::odf) mod levels;
pub(in crate::odf) mod lists;

/// Distances in twips.
const AUTOMATIC: u32 = 280;
const LINE: u32 = 240;

pub(super) fn twips(value: &str) -> Result<i64> {
    let emu = scaled_emu(value.trim_ascii(), 1).map_err(|e| match e {
        Error::Limit => Error::Limit,
        _ => Error::Unsupported,
    })?;
    let scale = i128::from(EMU_PER_TWIP);
    i64::try_from((emu + emu.signum() * (scale / 2)) / scale).map_err(|_| Error::Limit)
}

fn signed(value: &str) -> Result<i32> {
    i32::try_from(twips(value)?).map_err(|_| Error::Unsupported)
}

fn unsigned(value: &str) -> Result<u32> {
    u32::try_from(twips(value)?).map_err(|_| Error::Unsupported)
}

pub(super) fn points(twips: impl Into<i64>) -> String {
    let value = twips.into();
    let sign = if value < 0 { "-" } else { "" };
    let n = value.unsigned_abs();
    format!("{sign}{}.{:02}pt", n / 20, (n % 20) * 5)
}

fn keep(value: &str) -> Result<bool> {
    match value {
        "always" => Ok(true),
        "auto" => Ok(false),
        _ => Err(Error::Unsupported),
    }
}

pub(super) fn line(props: Node<'_, '_>) -> Result<Option<LineSpacing>> {
    let minimum = props.attribute((STYLE, "line-height-at-least"));
    let height = props.attribute((FO, "line-height"));
    Ok(Some(match (height, minimum) {
        (None, None) => return Ok(None),
        (None, Some(raw)) => LineSpacing::AtLeast(unsigned(raw)?),
        (Some("normal"), None) => LineSpacing::Auto(240),
        (Some(raw), None) => match raw.strip_suffix('%') {
            Some(percent) => {
                if !percent.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
                    return Err(Error::Unsupported);
                }
                let value = percent.parse::<f64>().map_err(|_| Error::Unsupported)?;
                let units = (value * 2.4).round();
                if !(1.0..=f64::from(u32::MAX)).contains(&units) {
                    return Err(Error::Unsupported);
                }
                LineSpacing::Auto(units as u32)
            }
            None => LineSpacing::Exact(unsigned(raw)?),
        },
        _ => return Err(Error::Unsupported),
    }))
}

pub(super) fn line_attribute(height: LineSpacing) -> ((&'static str, &'static str), String) {
    match height {
        LineSpacing::AtLeast(n) => ((STYLE, "line-height-at-least"), points(n)),
        LineSpacing::Exact(n) => ((FO, "line-height"), points(n)),
        LineSpacing::Auto(n) => {
            let scaled = (u64::from(n) * 10_000 + 120) / 240;
            let value = if scaled % 100 == 0 {
                format!("{}%", scaled / 100)
            } else {
                format!("{}.{:02}%", scaled / 100, scaled % 100)
            };
            ((FO, "line-height"), value)
        }
    }
}

fn tab(node: Node<'_, '_>) -> Result<TabStop> {
    if !node.has_tag_name((STYLE, "tab-stop"))
        || node.has_children()
        || node.attributes().any(|a| {
            a.namespace() != Some(STYLE)
                || !matches!(
                    a.name(),
                    "position"
                        | "type"
                        | "char"
                        | "leader-type"
                        | "leader-style"
                        | "leader-text"
                        | "leader-width"
                )
        })
    {
        return Err(Error::Unsupported);
    }
    let attr = |name| node.attribute((STYLE, name));
    let position = signed(attr("position").ok_or(Error::Unsupported)?)?;
    let alignment = match attr("type").unwrap_or("left") {
        "left" => TabAlignment::Start,
        "center" => TabAlignment::Center,
        "right" => TabAlignment::End,
        "char" if matches!(attr("char"), None | Some(".")) => TabAlignment::Decimal,
        _ => return Err(Error::Unsupported),
    };
    let leader = match (
        attr("leader-text"),
        attr("leader-style"),
        attr("leader-width"),
    ) {
        (Some("."), _, _) | (None, Some("dotted"), None) => TabLeader::Dots,
        (Some("-"), _, _) | (None, Some("dash"), None) => TabLeader::Dashes,
        (Some("·"), _, _) => TabLeader::MiddleDot,
        (Some("_"), _, _) | (None, Some("solid"), None | Some("normal" | "auto")) => {
            TabLeader::Line
        }
        (None, Some("solid"), Some("bold" | "thick")) => TabLeader::Heavy,
        (None, None | Some("none"), None) => TabLeader::None,
        _ => return Err(Error::Unsupported),
    };
    if matches!(attr("leader-type"), Some("double"))
        || (attr("leader-type") == Some("none") && leader != TabLeader::None)
    {
        return Err(Error::Unsupported);
    }
    Ok(TabStop {
        position,
        alignment,
        leader,
    })
}

fn tabs(props: Node<'_, '_>) -> Result<Vec<TabStop>> {
    let mut containers = props
        .children()
        .filter(|n| n.has_tag_name((STYLE, "tab-stops")));
    let Some(container) = containers.next() else {
        return Ok(Vec::new());
    };
    if containers.next().is_some() || container.attributes().len() != 0 {
        return Err(Error::Unsupported);
    }
    let mut stops = Vec::new();
    for node in container.children().filter(Node::is_element) {
        stops.try_reserve(1).map_err(|_| Error::Limit)?;
        stops.push(tab(node)?);
    }
    stops.sort_unstable_by_key(|s| s.position);
    Ok(stops)
}

pub(in crate::odf) fn read(props: Node<'_, '_>) -> Result<ParagraphFlow> {
    let attr = |key| props.attribute((FO, key));
    let (page, column) = match attr("break-before") {
        None => (None, None),
        Some("auto") => (Some(false), None),
        Some("page") => (Some(true), None),
        Some("column") => (None, Some(true)),
        // The section that begins here takes the side of the page.
        Some("odd-page" | "even-page") => {
            let master = props
                .parent_element()
                .and_then(|style| style.attribute((STYLE, "master-page-name")));
            (master.is_none_or(str::is_empty).then_some(true), None)
        }
        _ => return Err(Error::Unsupported),
    };
    let widow_control = match (attr("widows"), attr("orphans")) {
        (None, None) => None,
        (Some("2"), Some("2")) => Some(true),
        (Some("0" | "1"), Some("0" | "1")) => Some(false),
        _ => return Err(Error::Unsupported),
    };
    let result = ParagraphFlow {
        start: attr("margin-left").map(signed).transpose()?,
        end: attr("margin-right").map(signed).transpose()?,
        first_line: attr("text-indent").map(signed).transpose()?,
        before: attr("margin-top").map(unsigned).transpose()?,
        after: attr("margin-bottom").map(unsigned).transpose()?,
        line: line(props)?,
        tabs: tabs(props)?,
        page_break_before: page,
        column_break_before: column,
        keep_next: attr("keep-with-next").map(keep).transpose()?,
        keep_lines: attr("keep-together").map(keep).transpose()?,
        widow_control,
        ..ParagraphFlow::default()
    };
    result.validate().map_err(|_| Error::Unsupported)?;
    Ok(result)
}

/// Settings of East Asian and right-to-left text.
const SWITCHES: [(&str, [&str; 2]); 5] = [
    ("snap-to-layout-grid", ["false", "true"]),
    ("line-break", ["normal", "strict"]),
    ("punctuation-wrap", ["simple", "hanging"]),
    ("text-autospace", ["none", "ideograph-alpha"]),
    ("contextual-spacing", ["false", "true"]),
];

fn switches(flow: &mut ParagraphFlow) -> [&mut Option<bool>; 5] {
    [
        &mut flow.snap_to_grid,
        &mut flow.kinsoku,
        &mut flow.overflow_punct,
        &mut flow.auto_space_de,
        &mut flow.contextual_spacing,
    ]
}

/// Like `read`, with the settings that tables do not have. An unknown value stays in the file.
pub(in crate::odf) fn read_text(props: Node<'_, '_>) -> Result<ParagraphFlow> {
    let mut flow = read(props)?;
    for ((name, values), field) in SWITCHES.into_iter().zip(switches(&mut flow)) {
        let value = props.attribute((STYLE, name));
        *field = value.and_then(|value| values.iter().position(|v| *v == value).map(|n| n == 1));
    }
    flow.auto_space_dn = flow.auto_space_de;
    flow.bidi = match props.attribute((STYLE, "writing-mode")) {
        Some("rl-tb" | "rl") => Some(true),
        Some("lr-tb" | "lr") => Some(false),
        _ => None,
    };
    Ok(flow)
}

/// Refuses contextual spacing in a file of a version without it, unless the file has it already.
pub(super) fn check_version(
    root: Node<'_, '_>,
    old: &ParagraphFlow,
    new: &ParagraphFlow,
) -> Result<()> {
    let added =
        new.contextual_spacing.is_some() && new.contextual_spacing != old.contextual_spacing;
    if added && root.attribute((OFFICE, "version")) == Some("1.2") {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

/// Leaves what ODT holds and returns the names of the other settings. Word measures automatic
/// spacing as 14 points and counts lines of 12 points where the paragraph states no distance.
pub(crate) fn hold(flow: &mut ParagraphFlow, version: OdfVersion) -> Vec<&'static str> {
    let mut lost = Vec::new();
    for (automatic, lines, distance, names) in [
        (
            flow.before_auto.take(),
            flow.before_lines.take(),
            &mut flow.before,
            ["automatic-spacing", "line-spacing-unit"],
        ),
        (
            flow.after_auto.take(),
            flow.after_lines.take(),
            &mut flow.after,
            ["automatic-spacing", "line-spacing-unit"],
        ),
    ] {
        if automatic == Some(true) {
            *distance = Some(AUTOMATIC);
            lost.push(names[0]);
        } else if let Some(count) = lines.filter(|n| *n != 0) {
            let height = i64::from(count.max(0)) * i64::from(LINE) / 100;
            *distance = distance.or(u32::try_from(height).ok());
            lost.push(names[1]);
        }
    }
    // Each with the value that ODT means when it says nothing.
    for (field, plain, name) in [
        (&mut flow.word_wrap, true, "word-wrap"),
        (&mut flow.top_line_punct, false, "compressed-punctuation"),
        (&mut flow.adjust_right_indent, true, "document-grid"),
        (&mut flow.suppress_auto_hyphens, false, "hyphenation"),
    ] {
        if field.take().is_some_and(|value| value != plain) {
            lost.push(name);
        }
    }
    if version == OdfVersion::V1_2 && flow.contextual_spacing.take() == Some(true) {
        lost.push("contextual-spacing");
    }
    if flow.auto_space_de != flow.auto_space_dn {
        // ODF has one switch for letters and digits.
        flow.auto_space_dn = flow.auto_space_de.or(flow.auto_space_dn);
        flow.auto_space_de = flow.auto_space_dn;
        lost.push("east-asian-spacing");
    }
    if flow.column_break_before == Some(true) {
        flow.page_break_before = None;
    } else {
        flow.column_break_before = None;
    }
    let count = flow.tabs.len();
    flow.tabs.retain(|stop| stop.alignment != TabAlignment::Bar);
    if flow.tabs.len() < count {
        lost.push("tab-kind");
    }
    let count = flow.tabs.len();
    flow.tabs
        .retain(|stop| stop.alignment != TabAlignment::Clear);
    if flow.tabs.is_empty() && count > 0 {
        // A list without stops would show the stops of the parent again.
        lost.push("tab-kind");
    }
    lost
}

fn tab_xml(stops: &[TabStop]) -> Result<String> {
    if stops.is_empty() {
        return Ok(String::new());
    }
    let mut xml = format!(r#"<style:tab-stops xmlns:style="{STYLE}">"#);
    for stop in stops {
        let alignment = match stop.alignment {
            TabAlignment::Start => "left",
            TabAlignment::Center => "center",
            TabAlignment::End => "right",
            TabAlignment::Decimal => "char",
            TabAlignment::Bar | TabAlignment::Clear => return Err(Error::Unrepresentable),
        };
        let decimal = if stop.alignment == TabAlignment::Decimal {
            r#" style:char=".""#
        } else {
            ""
        };
        let leader = match stop.leader {
            TabLeader::None => "",
            TabLeader::Dots => r#" style:leader-text=".""#,
            TabLeader::Dashes => r#" style:leader-text="-""#,
            TabLeader::MiddleDot => r#" style:leader-text="·""#,
            TabLeader::Line => r#" style:leader-style="solid""#,
            TabLeader::Heavy => r#" style:leader-style="solid" style:leader-width="bold""#,
        };
        xml.push_str(&format!(
            r#"<style:tab-stop style:position="{}" style:type="{alignment}"{decimal}{leader}/>"#,
            points(stop.position)
        ));
        if xml.len() > crate::MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    xml.push_str("</style:tab-stops>");
    Ok(xml)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::odf) struct Value {
    attrs: BTreeMap<(&'static str, &'static str), String>,
    tabs: String,
}

impl Value {
    /// Like `new`, with the settings that tables do not have.
    pub(in crate::odf) fn text(flow: &ParagraphFlow, alignment: Option<&str>) -> Result<Self> {
        let mut rest = flow.clone();
        if rest.auto_space_de != rest.auto_space_dn.take() {
            return Err(Error::Unrepresentable);
        }
        let mut attrs = BTreeMap::new();
        for ((name, values), field) in SWITCHES.into_iter().zip(switches(&mut rest)) {
            if let Some(on) = field.take() {
                attrs.insert((STYLE, name), values[usize::from(on)].to_owned());
            }
        }
        if let Some(right) = rest.bidi.take() {
            let mode = if right { "rl-tb" } else { "lr-tb" };
            attrs.insert((STYLE, "writing-mode"), mode.to_owned());
        }
        let mut value = Self::new(&rest, alignment)?;
        value.attrs.extend(attrs);
        Ok(value)
    }

    pub(in crate::odf) fn with_direction(mut self, mode: &str) -> Self {
        self.attrs.insert((STYLE, "writing-mode"), mode.to_owned());
        self
    }

    pub(in crate::odf) fn new(flow: &ParagraphFlow, alignment: Option<&str>) -> Result<Self> {
        if flow.suppress_numbering
            || flow.before_lines.is_some()
            || flow.after_lines.is_some()
            || flow.before_auto.is_some()
            || flow.after_auto.is_some()
            || flow.contextual_spacing.is_some()
            || flow.snap_to_grid.is_some()
            || flow.kinsoku.is_some()
            || flow.word_wrap.is_some()
            || flow.overflow_punct.is_some()
            || flow.top_line_punct.is_some()
            || flow.auto_space_de.is_some()
            || flow.auto_space_dn.is_some()
            || flow.bidi.is_some()
            || flow.adjust_right_indent.is_some()
            || flow.suppress_auto_hyphens.is_some()
            || flow.borders.is_some()
            || flow.shading.is_some()
            || flow.frame.is_some()
        {
            return Err(Error::Unrepresentable);
        }
        let mut attrs = BTreeMap::new();
        for (name, value) in [
            ("text-align", alignment.map(str::to_owned)),
            ("margin-left", flow.start.map(points)),
            ("margin-right", flow.end.map(points)),
            ("text-indent", flow.first_line.map(points)),
            ("margin-top", flow.before.map(points)),
            ("margin-bottom", flow.after.map(points)),
        ] {
            if let Some(value) = value {
                attrs.insert((FO, name), value);
            }
        }
        if let Some((name, value)) = flow.line.map(line_attribute) {
            attrs.insert(name, value);
        }
        let hard_break = match (flow.page_break_before, flow.column_break_before) {
            (None, None) => None,
            (Some(false), None) => Some("auto"),
            (Some(true), None) => Some("page"),
            (None, Some(true)) => Some("column"),
            _ => return Err(Error::Unrepresentable),
        };
        if let Some(kind) = hard_break {
            attrs.insert((FO, "break-before"), kind.into());
        }
        for (key, value) in [
            ("keep-together", flow.keep_lines),
            ("keep-with-next", flow.keep_next),
        ] {
            if let Some(flag) = value {
                attrs.insert((FO, key), if flag { "always" } else { "auto" }.into());
            }
        }
        if let Some(flag) = flow.widow_control {
            for name in ["orphans", "widows"] {
                attrs.insert((FO, name), if flag { "2" } else { "0" }.into());
            }
        }
        Ok(Self {
            attrs,
            tabs: tab_xml(&flow.tabs)?,
        })
    }

    pub(in crate::odf) fn xml(&self) -> String {
        let mut result =
            format!(r#"<style:paragraph-properties xmlns:style="{STYLE}" xmlns:fo="{FO}""#);
        for (&(ns, key), value) in &self.attrs {
            let prefix = if ns == STYLE { "style" } else { "fo" };
            result.push_str(&format!(r#" {prefix}:{key}="{value}""#));
        }
        if self.tabs.is_empty() {
            result.push_str("/>");
        } else {
            result.push('>');
            result.push_str(&self.tabs);
            result.push_str("</style:paragraph-properties>");
        }
        result
    }

    pub(super) fn patch(
        &self,
        original: &Self,
        props: Node<'_, '_>,
        edits: &mut Edits,
    ) -> Result<()> {
        for (ns, prefix) in [(FO, "fo"), (STYLE, "style")] {
            let mut delta = Vec::new();
            for &(namespace, name) in original.attrs.keys().chain(
                self.attrs
                    .keys()
                    .filter(|key| !original.attrs.contains_key(*key)),
            ) {
                let key = (namespace, name);
                if namespace == ns && self.attrs.get(&key) != original.attrs.get(&key) {
                    delta.push((name, self.attrs.get(&key).map(String::as_str)));
                }
            }
            attributes(props, ns, prefix, &delta, edits)?;
        }
        if self.tabs != original.tabs {
            if let Some(container) = props
                .children()
                .find(|n| n.has_tag_name((STYLE, "tab-stops")))
            {
                if container.descendants().any(|n| n.is_comment() || n.is_pi()) {
                    return Err(Error::Unrepresentable);
                }
                edits.replace(container.range(), self.tabs.clone());
            } else if let Some(first) = props.first_element_child() {
                let at = first.range().start;
                edits.replace(at..at, self.tabs.clone());
            } else {
                edits.append(props, self.tabs.clone())?;
            }
        }
        Ok(())
    }
}
