use eoc_model::{
    CharacterIndents, LineSpacing, ParagraphFlow, TabAlignment, TabLeader, TabStop, Theme,
};
use roxmltree::Node;

use super::decoration::{self, BORDER_KEYS, SHADING_KEYS};
use super::frame;
use super::numbering::Key;
use crate::word::sections::{decimal, measure, on, one};
use crate::word::{whitespace, xml_space};
use crate::xml::{self, Edits};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Result};

fn twips<T: TryFrom<i64> + Default>(value: Option<&str>) -> Result<Option<T>> {
    value.map(|s| measure(Some(s), T::default())).transpose()
}

pub(super) fn indentation(node: Node<'_, '_>, w: &str, flow: &mut ParagraphFlow) -> Result<()> {
    let attr = |key: &str| node.attribute((w, key));
    let side = |logical: &str, physical: &str| {
        attr(logical).or_else(|| {
            (w == Conformance::Transitional.word())
                .then(|| attr(physical))
                .flatten()
        })
    };
    flow.start = twips(side("start", "left"))?;
    flow.end = twips(side("end", "right"))?;
    let count = |value: Option<&str>| decimal(value);
    let hanging = count(attr("hangingChars"))?.map(i32::saturating_neg);
    flow.character_indents = CharacterIndents {
        start: count(side("startChars", "leftChars"))?,
        end: count(side("endChars", "rightChars"))?,
        first_line: match count(attr("firstLineChars"))? {
            Some(first) if hanging.is_none_or(|hanging| hanging == 0) => Some(first),
            _ => hanging,
        },
    };
    flow.first_line = if let Some(value) = twips::<u32>(attr("hanging"))? {
        Some(i32::try_from(-i64::from(value)).map_err(|_| Error::InvalidPackage)?)
    } else if let Some(value) = twips::<u32>(attr("firstLine"))? {
        Some(i32::try_from(value).map_err(|_| Error::InvalidPackage)?)
    } else {
        None
    };
    Ok(())
}

fn spacing(node: Node<'_, '_>, w: &str, flow: &mut ParagraphFlow) -> Result<()> {
    let attr = |key: &str| node.attribute((w, key));
    // MS-OI29500 §17.3.1.33 applies line-unit precedence after style inheritance.
    flow.before = twips(attr("before"))?;
    flow.after = twips(attr("after"))?;
    flow.before_lines = decimal(attr("beforeLines"))?;
    flow.after_lines = decimal(attr("afterLines"))?;
    flow.before_auto = attr("beforeAutospacing")
        .map(|v| on(Some(v), false))
        .transpose()?;
    flow.after_auto = attr("afterAutospacing")
        .map(|v| on(Some(v), false))
        .transpose()?;
    if let Some(value) = twips::<u32>(attr("line"))? {
        flow.line = match attr("lineRule") {
            None | Some("auto") if value != 0 => Some(LineSpacing::Auto(value)),
            Some("exact") if value != 0 => Some(LineSpacing::Exact(value)),
            Some("atLeast") => Some(LineSpacing::AtLeast(value)),
            None | Some("auto" | "exact") => None,
            _ => return Err(Error::InvalidPackage),
        };
    }
    Ok(())
}

fn tab(node: Node<'_, '_>, w: &str) -> Result<Option<TabStop>> {
    let attr = |key: &str| node.attribute((w, key));
    let alignment = match attr("val") {
        Some("start") => TabAlignment::Start,
        Some("end") => TabAlignment::End,
        Some("left") if w == Conformance::Transitional.word() => TabAlignment::Start,
        Some("right") if w == Conformance::Transitional.word() => TabAlignment::End,
        Some("center") => TabAlignment::Center,
        Some("decimal") => TabAlignment::Decimal,
        Some("bar") => TabAlignment::Bar,
        Some("clear") => TabAlignment::Clear,
        Some("num") => return Ok(None),
        _ => return Err(Error::InvalidPackage),
    };
    let leader = match attr("leader") {
        None | Some("none") => TabLeader::None,
        Some("dot") => TabLeader::Dots,
        Some("hyphen") => TabLeader::Dashes,
        Some("underscore") => TabLeader::Line,
        Some("heavy") => TabLeader::Heavy,
        Some("middleDot") => TabLeader::MiddleDot,
        _ => return Err(Error::InvalidPackage),
    };
    let position = twips(attr("pos"))?.ok_or(Error::InvalidPackage)?;
    Ok(Some(TabStop {
        position,
        alignment,
        leader,
    }))
}

pub(in crate::word) fn read_style(
    ppr: Node<'_, '_>,
    w: &str,
    theme: Option<&Theme>,
) -> Result<ParagraphFlow> {
    let flag = |key| {
        one(ppr, w, key)?
            .map(|n| on(n.attribute((w, "val")), true))
            .transpose()
    };
    let mut flow = ParagraphFlow {
        keep_next: flag("keepNext")?,
        keep_lines: flag("keepLines")?,
        page_break_before: flag("pageBreakBefore")?,
        widow_control: flag("widowControl")?,
        suppress_numbering: super::numbering::suppressed(ppr, w)?,
        suppress_auto_hyphens: flag("suppressAutoHyphens")?,
        suppress_line_numbers: flag("suppressLineNumbers")?,
        kinsoku: flag("kinsoku")?,
        word_wrap: flag("wordWrap")?,
        overflow_punct: flag("overflowPunct")?,
        top_line_punct: flag("topLinePunct")?,
        auto_space_de: flag("autoSpaceDE")?,
        auto_space_dn: flag("autoSpaceDN")?,
        bidi: flag("bidi")?,
        adjust_right_indent: flag("adjustRightInd")?,
        snap_to_grid: flag("snapToGrid")?,
        contextual_spacing: flag("contextualSpacing")?,
        borders: one(ppr, w, "pBdr")?.and_then(|node| decoration::borders(node, w, theme).0),
        shading: one(ppr, w, "shd")?.and_then(|node| decoration::shading(node, w, theme)),
        frame: one(ppr, w, "framePr")?
            .and_then(|node| frame::read(node, w).ok())
            .map(Into::into),
        ..ParagraphFlow::default()
    };
    if let Some(node) = one(ppr, w, "ind")? {
        indentation(node, w, &mut flow)?;
    }
    if let Some(node) = one(ppr, w, "spacing")? {
        spacing(node, w, &mut flow)?;
    }
    if let Some(tabs) = one(ppr, w, "tabs")? {
        for node in xml::children(tabs).filter(|n| n.has_tag_name((w, "tab"))) {
            if let Some(stop) = tab(node, w)? {
                flow.tabs.push(stop);
            }
        }
        flow.tabs.sort_unstable_by_key(|t| t.position);
    }
    flow.validate().map_err(|_| Error::InvalidPackage)?;
    Ok(flow)
}

const INDENT: &[&str] = &[
    "start",
    "left",
    "end",
    "right",
    "hanging",
    "firstLine",
    "startChars",
    "leftChars",
    "endChars",
    "rightChars",
    "hangingChars",
    "firstLineChars",
];
const SPACING: &[&str] = &[
    "before",
    "beforeLines",
    "beforeAutospacing",
    "after",
    "afterLines",
    "afterAutospacing",
    "line",
    "lineRule",
];

fn simple(node: Node<'_, '_>, w: &str, keys: &[&str]) -> bool {
    node.children().all(whitespace)
        && node
            .attributes()
            .all(|a| a.namespace() == Some(w) && keys.contains(&a.name()))
}

pub(in crate::word) fn repeatable(node: Node<'_, '_>, w: &str) -> bool {
    if node.tag_name().namespace() != Some(w) {
        return false;
    }
    match node.tag_name().name() {
        "keepNext"
        | "keepLines"
        | "pageBreakBefore"
        | "widowControl"
        | "suppressAutoHyphens"
        | "suppressLineNumbers"
        | "kinsoku"
        | "wordWrap"
        | "overflowPunct"
        | "topLinePunct"
        | "autoSpaceDE"
        | "autoSpaceDN"
        | "bidi"
        | "adjustRightInd"
        | "snapToGrid"
        | "contextualSpacing" => simple(node, w, &["val"]),
        "ind" => simple(node, w, INDENT),
        "framePr" => simple(node, w, frame::KEYS),
        "shd" => simple(node, w, SHADING_KEYS),
        "pBdr" => {
            node.attributes().len() == 0
                && node.children().all(|n| {
                    whitespace(n)
                        || n.tag_name().namespace() == Some(w) && simple(n, w, BORDER_KEYS)
                })
        }
        "spacing" => simple(node, w, SPACING),
        "tabs" => {
            node.attributes().len() == 0
                && node.children().all(|n| {
                    whitespace(n)
                        || n.has_tag_name((w, "tab"))
                            && simple(n, w, &["val", "leader", "pos"])
                            && n.attribute((w, "val")) != Some("num")
                })
        }
        "numPr" => {
            node.attributes().len() == 0
                && node.children().all(|n| {
                    whitespace(n)
                        || (n.has_tag_name((w, "ilvl")) || n.has_tag_name((w, "numId")))
                            && simple(n, w, &["val"])
                })
        }
        _ => false,
    }
}

// CT_PPrBase precedes paragraph mark properties, section properties and tracked changes.
const ORDER: &[&str] = &[
    "pStyle",
    "keepNext",
    "keepLines",
    "pageBreakBefore",
    "framePr",
    "widowControl",
    "numPr",
    "suppressLineNumbers",
    "pBdr",
    "shd",
    "tabs",
    "suppressAutoHyphens",
    "kinsoku",
    "wordWrap",
    "overflowPunct",
    "topLinePunct",
    "autoSpaceDE",
    "autoSpaceDN",
    "bidi",
    "adjustRightInd",
    "snapToGrid",
    "spacing",
    "ind",
    "contextualSpacing",
    "mirrorIndents",
    "suppressOverlap",
    "jc",
    "textDirection",
    "textAlignment",
    "textboxTightWrap",
    "outlineLvl",
    "divId",
    "cnfStyle",
    "rPr",
    "sectPr",
    "pPrChange",
];

pub(super) fn namespace(parent: Node<'_, '_>, w: &str) -> String {
    if parent.lookup_namespace_uri(Some("w")) == Some(w) {
        String::new()
    } else {
        format!(r#" xmlns:w="{w}""#)
    }
}

#[derive(Default)]
struct Attributes(Vec<(&'static str, Option<String>)>);

impl Attributes {
    fn set(&mut self, key: &'static str, value: Option<impl ToString>) {
        self.0.push((key, value.map(|v| v.to_string())));
    }

    fn clear(&mut self, keys: &[&'static str]) {
        self.0.extend(keys.iter().map(|key| (*key, None)));
    }

    fn fragment(&self, name: &str, namespace: &str) -> Option<String> {
        let mut out = String::new();
        for (key, value) in &self.0 {
            if let Some(value) = value {
                out.push_str(&format!(r#" w:{key}="{value}""#));
            }
        }
        (!out.is_empty()).then(|| format!("<w:{name}{namespace}{out}/>"))
    }

    fn patch(&self, node: Node<'_, '_>, w: &str, edits: &mut Edits) -> Result<()> {
        let mut add = String::new();
        let mut removed = 0;
        let mut prefix = node
            .namespaces()
            .find(|ns| ns.uri() == w && ns.name().is_some())
            .and_then(|ns| ns.name())
            .map(str::to_owned);
        for (key, value) in &self.0 {
            if let Some(attr) = node.attribute_node((w, *key)) {
                if let Some(value) = value {
                    if attr.value() != value {
                        edits.replace(attr.range_value(), value.clone());
                    }
                } else {
                    edits.replace(attr.range(), String::new());
                    removed += 1;
                }
            } else if let Some(value) = value {
                let name = prefix.get_or_insert_with(|| {
                    let mut name = String::from("w");
                    let mut index = 0;
                    while node.lookup_namespace_uri(Some(&name)).is_some() {
                        index += 1;
                        name = format!("w{index}");
                    }
                    add.push_str(&format!(r#" xmlns:{name}="{w}""#));
                    name
                });
                add.push_str(&format!(r#" {name}:{key}="{value}""#));
            }
        }
        if !add.is_empty() {
            let raw = &node.document().input_text()[node.range()];
            let end = raw
                .find(|c| xml_space(c) || c == '/' || c == '>')
                .ok_or(Error::InvalidXml)?;
            let at = node.range().start + end;
            edits.replace(at..at, add);
        } else if removed == node.attributes().len() && !node.children().all(whitespace) {
            return Err(Error::Unrepresentable);
        }
        Ok(())
    }
}

pub(super) fn break_type(
    node: Node<'_, '_>,
    w: &str,
    kind: Option<&str>,
    edits: &mut Edits,
) -> Result<()> {
    let mut attrs = Attributes::default();
    attrs.set("type", kind);
    attrs.patch(node, w, edits)
}

enum Value {
    Attributes(Attributes),
    Block(Option<String>),
}

struct Patch<'a, 'i, 'e> {
    parent: Node<'a, 'i>,
    ppr: Option<Node<'a, 'i>>,
    w: &'e str,
    declaration: String,
    tail: String,
    edits: &'e mut Edits,
}

impl Patch<'_, '_, '_> {
    fn change(&mut self, key: &str, value: Value) -> Result<()> {
        let element = self
            .ppr
            .map(|pr| one(pr, self.w, key))
            .transpose()?
            .flatten();
        let replacement = match value {
            Value::Attributes(attrs) => {
                if attrs.0.is_empty() {
                    return Ok(());
                }
                if let Some(node) = element {
                    let deleting = attrs.0.iter().all(|(_, v)| v.is_none());
                    if deleting && attrs.0[0].0 == "val" {
                        if !repeatable(node, self.w) {
                            return Err(Error::Unrepresentable);
                        }
                        self.edits.replace(node.range(), String::new());
                    } else if deleting
                        && node.children().all(whitespace)
                        && node.attributes().all(|a| {
                            a.namespace() == Some(self.w)
                                && attrs.0.iter().any(|(k, _)| *k == a.name())
                        })
                    {
                        self.edits.replace(node.range(), String::new());
                    } else {
                        attrs.patch(node, self.w, self.edits)?;
                    }
                    return Ok(());
                }
                attrs.fragment(key, &self.declaration)
            }
            Value::Block(block) => {
                if let Some(node) = element {
                    if !repeatable(node, self.w) {
                        return Err(Error::Unrepresentable);
                    }
                    self.edits.replace(node.range(), block.unwrap_or_default());
                    return Ok(());
                }
                block
            }
        };
        let Some(fragment) = replacement else {
            return Ok(());
        };
        if let Some(pr) = self.ppr {
            let index = ORDER
                .iter()
                .position(|&name| name == key)
                .ok_or(Error::Unrepresentable)?;
            if pr.children().any(crate::word::wrapper) {
                return Err(Error::Unrepresentable);
            }
            if let Some(next) = pr.children().find(|n| {
                n.tag_name().namespace() == Some(self.w)
                    && ORDER[index + 1..].contains(&n.tag_name().name())
            }) {
                let at = next.range().start;
                self.edits.replace(at..at, fragment);
                return Ok(());
            }
        }
        self.tail.push_str(&fragment);
        Ok(())
    }

    fn flag(&mut self, name: &str, old: Option<bool>, new: Option<bool>) -> Result<()> {
        if old != new {
            let mut attrs = Attributes::default();
            attrs.set("val", new.map(u8::from));
            self.change(name, Value::Attributes(attrs))?;
        }
        Ok(())
    }

    fn tabs(&mut self, stops: &[TabStop]) -> Result<()> {
        if stops.is_empty() {
            return self.change("tabs", Value::Block(None));
        }
        let mut block = format!("<w:tabs{}>", self.declaration);
        for stop in stops {
            let align = match stop.alignment {
                TabAlignment::Start => "start",
                TabAlignment::Center => "center",
                TabAlignment::End => "end",
                TabAlignment::Decimal => "decimal",
                TabAlignment::Bar => "bar",
                TabAlignment::Clear => "clear",
            };
            let leader = match stop.leader {
                TabLeader::None => "none",
                TabLeader::Dots => "dot",
                TabLeader::Dashes => "hyphen",
                TabLeader::Line => "underscore",
                TabLeader::Heavy => "heavy",
                TabLeader::MiddleDot => "middleDot",
            };
            block.push_str(&format!(
                r#"<w:tab w:val="{align}" w:leader="{leader}" w:pos="{}"/>"#,
                stop.position
            ));
            if block.len() > MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
        }
        block.push_str("</w:tabs>");
        self.change("tabs", Value::Block(Some(block)))
    }

    fn apply(
        mut self,
        old: &ParagraphFlow,
        new: &ParagraphFlow,
        numbering: (Option<Key>, Option<Key>),
    ) -> Result<()> {
        if new.column_break_before.is_some() {
            return Err(Error::Unrepresentable);
        }
        self.flag("keepNext", old.keep_next, new.keep_next)?;
        self.flag("keepLines", old.keep_lines, new.keep_lines)?;
        self.flag(
            "pageBreakBefore",
            old.page_break_before,
            new.page_break_before,
        )?;
        if old.frame != new.frame {
            let mut attrs = Attributes::default();
            match &new.frame {
                Some(value) => attrs.0 = frame::values(value),
                None => attrs.clear(frame::KEYS),
            }
            self.change("framePr", Value::Attributes(attrs))?;
        }
        self.flag("widowControl", old.widow_control, new.widow_control)?;
        if numbering.0 != numbering.1 || old.suppress_numbering != new.suppress_numbering {
            let block = if new.suppress_numbering {
                Some(format!(
                    r#"<w:numPr{}><w:numId w:val="0"/></w:numPr>"#,
                    self.declaration
                ))
            } else {
                numbering.1.map(|number| {
                    format!(
                        r#"<w:numPr{}><w:ilvl w:val="{}"/><w:numId w:val="{}"/></w:numPr>"#,
                        self.declaration, number.level, number.id
                    )
                })
            };
            self.change("numPr", Value::Block(block))?;
        }
        self.flag(
            "suppressLineNumbers",
            old.suppress_line_numbers,
            new.suppress_line_numbers,
        )?;
        if old.borders != new.borders {
            let source = self.ppr.map(|pr| one(pr, self.w, "pBdr")).transpose()?;
            let block = decoration::border_block(
                old.borders.as_deref(),
                new.borders.as_deref(),
                source.flatten(),
                self.w,
                &self.declaration,
            )?;
            self.change("pBdr", Value::Block(block))?;
        }
        if old.shading != new.shading {
            let mut attrs = Attributes::default();
            let values = new.shading.map(decoration::shading_values);
            for (index, key) in ["fill", "val", "color"].into_iter().enumerate() {
                attrs.set(key, values.as_ref().map(|v| &v[index]));
            }
            attrs.clear(&SHADING_KEYS[3..]);
            self.change("shd", Value::Attributes(attrs))?;
        }
        if old.tabs != new.tabs {
            self.tabs(&new.tabs)?;
        }
        self.flag(
            "suppressAutoHyphens",
            old.suppress_auto_hyphens,
            new.suppress_auto_hyphens,
        )?;
        self.flag("kinsoku", old.kinsoku, new.kinsoku)?;
        self.flag("wordWrap", old.word_wrap, new.word_wrap)?;
        self.flag("overflowPunct", old.overflow_punct, new.overflow_punct)?;
        self.flag("topLinePunct", old.top_line_punct, new.top_line_punct)?;
        self.flag("autoSpaceDE", old.auto_space_de, new.auto_space_de)?;
        self.flag("autoSpaceDN", old.auto_space_dn, new.auto_space_dn)?;
        self.flag("bidi", old.bidi, new.bidi)?;
        self.flag(
            "adjustRightInd",
            old.adjust_right_indent,
            new.adjust_right_indent,
        )?;
        self.flag("snapToGrid", old.snap_to_grid, new.snap_to_grid)?;
        let mut space = Attributes::default();
        if old.before != new.before {
            space.set("before", new.before);
        }
        if old.before_lines != new.before_lines {
            space.set("beforeLines", new.before_lines);
        }
        if old.before_auto != new.before_auto {
            space.set("beforeAutospacing", new.before_auto.map(u8::from));
        }
        if old.after != new.after {
            space.set("after", new.after);
        }
        if old.after_lines != new.after_lines {
            space.set("afterLines", new.after_lines);
        }
        if old.after_auto != new.after_auto {
            space.set("afterAutospacing", new.after_auto.map(u8::from));
        }
        if old.line != new.line {
            let (line, rule) = match new.line {
                Some(LineSpacing::Auto(n)) => (Some(n), Some("auto")),
                Some(LineSpacing::AtLeast(n)) => (Some(n), Some("atLeast")),
                Some(LineSpacing::Exact(n)) => (Some(n), Some("exact")),
                None => (None, None),
            };
            space.set("line", line);
            space.set("lineRule", rule);
        }
        self.change("spacing", Value::Attributes(space))?;
        let mut ind = Attributes::default();
        let (before, now) = (&old.character_indents, &new.character_indents);
        if (old.start, before.start) != (new.start, now.start) {
            ind.set("start", new.start);
            ind.set("startChars", now.start);
            ind.clear(&["left", "leftChars"]);
        }
        if (old.end, before.end) != (new.end, now.end) {
            ind.set("end", new.end);
            ind.set("endChars", now.end);
            ind.clear(&["right", "rightChars"]);
        }
        if (old.first_line, before.first_line) != (new.first_line, now.first_line) {
            ind.set("firstLine", new.first_line.filter(|&n| n >= 0));
            ind.set(
                "hanging",
                new.first_line.filter(|&n| n < 0).map(i32::unsigned_abs),
            );
            ind.set("firstLineChars", now.first_line.filter(|&n| n >= 0));
            ind.set(
                "hangingChars",
                now.first_line.filter(|&n| n < 0).map(i32::unsigned_abs),
            );
        }
        self.change("ind", Value::Attributes(ind))?;
        self.flag(
            "contextualSpacing",
            old.contextual_spacing,
            new.contextual_spacing,
        )?;
        if !self.tail.is_empty() {
            if let Some(pr) = self.ppr {
                self.edits.append(pr, self.tail)?;
            } else {
                let block = format!(
                    "<w:pPr{}>{}</w:pPr>",
                    namespace(self.parent, self.w),
                    self.tail
                );
                if let Some(first) = self.parent.first_child() {
                    let at = first.range().start;
                    self.edits.replace(at..at, block);
                } else {
                    self.edits.append(self.parent, block)?;
                }
            }
        }
        Ok(())
    }
}

pub(super) fn write<'a, 'i>(
    parent: Node<'a, 'i>,
    ppr: Option<Node<'a, 'i>>,
    w: &str,
    old: &ParagraphFlow,
    new: &ParagraphFlow,
    numbering: (Option<Key>, Option<Key>),
    edits: &mut Edits,
) -> Result<()> {
    let declaration = ppr.map(|pr| namespace(pr, w)).unwrap_or_default();
    Patch {
        parent,
        ppr,
        w,
        declaration,
        edits,
        tail: String::new(),
    }
    .apply(old, new, numbering)
}

pub(in crate::word) fn write_style(
    ppr: Node<'_, '_>,
    w: &str,
    before: &ParagraphFlow,
    after: &ParagraphFlow,
    edits: &mut Edits,
) -> Result<()> {
    // The shared numbering writer resolves style references together with the paragraph keys.
    let mut local = after.clone();
    local.suppress_numbering = before.suppress_numbering;
    write(ppr, Some(ppr), w, before, &local, (None, None), edits)
}

pub(super) fn style_number(
    ppr: Node<'_, '_>,
    w: &str,
    id: Option<u32>,
    edits: &mut Edits,
) -> Result<()> {
    let declaration = namespace(ppr, w);
    let block = id.map(|n| format!(r#"<w:numPr{declaration}><w:numId w:val="{n}"/></w:numPr>"#));
    let mut patch = Patch {
        parent: ppr,
        ppr: Some(ppr),
        w,
        declaration,
        edits,
        tail: String::new(),
    };
    patch.change("numPr", Value::Block(block))?;
    if !patch.tail.is_empty() {
        patch.edits.append(ppr, patch.tail)?;
    }
    Ok(())
}
