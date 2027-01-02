use super::*;
use crate::odf::STYLE;
use crate::odf::slides::{cm, scaled_emu};
use crate::odf::text::FO;
use crate::xml::escape;
use eoc_model::CellLook;
use eoc_table::grid::DEFAULT_ROW_HEIGHT;
use std::cell::{Cell, OnceCell, RefCell};
use std::sync::Arc;

type Index<'a, 'i> = BTreeMap<(&'a str, &'a str), Declaration<'a, 'i>>;
pub(super) const DEFAULT_RUN: &str = "ecgDefaultSize_";

/// Cell looks met so far, numbered from one.
type Records = (BTreeMap<Arc<CellLook>, u32>, Vec<Arc<CellLook>>);

struct Declaration<'a, 'i> {
    node: Option<Node<'a, 'i>>,
    visual: OnceCell<Result<CellStyle>>,
    unread: Cell<bool>,
}

struct NumberStyle<'a, 'i> {
    node: Node<'a, 'i>,
    code: OnceCell<Option<String>>,
}

#[derive(Default)]
pub(in crate::odf::sheet) struct Catalog<'a, 'i> {
    automatic: Index<'a, 'i>,
    common: Index<'a, 'i>,
    modern: bool,
    pub(in crate::odf::sheet) has_maps: bool,
    since_13: bool,
    numbers: BTreeMap<&'a str, Option<NumberStyle<'a, 'i>>>,
    looks: RefCell<Records>,
    faces: BTreeMap<&'a str, &'a str>,
    /// The font of cells without a style.
    pub(super) plain: super::font::Face,
    /// Set when a requested cell style has a value that could not be read.
    pub(super) unread: Cell<bool>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct CellStyle {
    pub unlocked: bool,
    pub concealed: bool,
    pub wrap: bool,
    pub bold: bool,
    pub direction: Option<CellDirection>,
    /// One-based record of the catalog, or zero for a plain cell.
    pub look: u32,
}

impl<'a, 'i> Catalog<'a, 'i> {
    pub(in crate::odf::sheet) fn new(
        root: Node<'a, 'i>,
        styles: Option<Node<'a, 'i>>,
    ) -> Result<Self> {
        let mut result = Self {
            modern: root.attribute((OFFICE, "version")) == Some("1.4"),
            since_13: matches!(root.attribute((OFFICE, "version")), Some("1.3" | "1.4")),
            ..Self::default()
        };
        for (doc, container, index) in [
            (Some(root), "automatic-styles", &mut result.automatic),
            (styles, "styles", &mut result.common),
        ] {
            let Some(doc) = doc else { continue };
            for (step, node) in doc
                .children()
                .filter(|n| n.has_tag_name((OFFICE, container)))
                .flat_map(|n| n.children())
                .enumerate()
            {
                checkpoint(step)?;
                if node.tag_name().namespace() == Some(numbers::NS)
                    && node.tag_name().name().ends_with("-style")
                    && let Some(name) = node.attribute((STYLE, "name"))
                {
                    result
                        .numbers
                        .entry(name)
                        .and_modify(|code| *code = None)
                        .or_insert_with(|| {
                            Some(NumberStyle {
                                node,
                                code: OnceCell::new(),
                            })
                        });
                    continue;
                }
                let Some(family) = node.attribute((STYLE, "family")) else {
                    continue;
                };
                if !matches!(family, SHEET | ROW | COLUMN | CELL) {
                    continue;
                }
                let name = if node.has_tag_name((STYLE, "default-style")) {
                    ""
                } else if node.has_tag_name((STYLE, "style"))
                    && let Some(name) = node.attribute((STYLE, "name")).filter(|v| !v.is_empty())
                {
                    name
                } else {
                    continue;
                };
                result.has_maps |=
                    family == CELL && node.children().any(|n| n.has_tag_name((STYLE, "map")));
                index
                    .entry((family, name))
                    .and_modify(|style| style.node = None)
                    .or_insert_with(|| Declaration {
                        node: Some(node),
                        visual: OnceCell::new(),
                        unread: Cell::new(false),
                    });
            }
        }
        for doc in styles.into_iter().chain([root]) {
            for face in doc
                .children()
                .filter(|n| n.has_tag_name((OFFICE, "font-face-decls")))
                .flat_map(|n| n.children())
            {
                if let Some(name) = face.attribute((STYLE, "name"))
                    && let Some(family) = face
                        .attribute((crate::odf::SVG, "font-family"))
                        .and_then(crate::odf::text::family)
                {
                    result.faces.insert(name, family);
                }
            }
        }
        // Cells without a style have the one with this name, as in Excel. A damaged one matters to
        // the cells that use it.
        result.plain = font::read(&result, Some("Default"), &Cell::new(false))?;
        Ok(result)
    }

    pub(super) fn property(
        &self,
        family: &str,
        name: Option<&str>,
        ns: &str,
        key: &str,
    ) -> Result<Option<&'a str>> {
        self.lookup(family, name, |style| {
            Ok(properties(style, family)?.and_then(|n| n.attribute((ns, key))))
        })
    }

    /// The nearest style with either attribute decides. There the first one goes before the second.
    pub(super) fn either(
        &self,
        name: Option<&str>,
        ns: &str,
        first: &str,
        second: &str,
    ) -> Result<Option<&'a str>> {
        self.lookup(CELL, name, |style| {
            Ok(properties(style, CELL)?.and_then(|n| {
                n.attribute((ns, first))
                    .or_else(|| n.attribute((ns, second)))
            }))
        })
    }

    /// A text property of the nearest style that has it.
    pub(super) fn text<T>(
        &self,
        name: Option<&str>,
        property: impl Fn(Node<'a, 'i>) -> Option<T>,
    ) -> Result<Option<T>> {
        self.lookup(CELL, name, |style| {
            Ok(text_properties(style)?.and_then(&property))
        })
    }

    pub(super) fn face(&self, name: &str) -> Option<&'a str> {
        self.faces.get(name).copied()
    }

    pub(super) fn paragraph(&self, name: Option<&str>, key: &str) -> Result<Option<&'a str>> {
        self.lookup(CELL, name, |style| {
            Ok(property_node(style, PARAGRAPH)?.and_then(|n| n.attribute((FO, key))))
        })
    }

    pub(super) fn look(&self, id: u32) -> Option<Arc<CellLook>> {
        let index = id.checked_sub(1)?;
        self.looks.borrow().1.get(index as usize).cloned()
    }

    fn share(&self, look: CellLook) -> Result<u32> {
        if look == CellLook::default() {
            return Ok(0);
        }
        let (index, records) = &mut *self.looks.borrow_mut();
        if let Some(&id) = index.get(&look) {
            return Ok(id);
        }
        let look = Arc::new(look);
        records.push(look.clone());
        let id = u32::try_from(records.len()).map_err(|_| Error::Limit)?;
        index.insert(look, id);
        Ok(id)
    }

    pub(in crate::odf::sheet) fn mapped(&self, name: Option<&str>) -> Result<Option<Node<'a, 'i>>> {
        self.lookup(CELL, name, |style| {
            Ok(style
                .children()
                .any(|n| n.has_tag_name((STYLE, "map")))
                .then_some(style))
        })
    }

    pub(in crate::odf::sheet) fn common_cell(&self, name: &str) -> Result<Option<Node<'a, 'i>>> {
        self.common
            .get(&(CELL, name))
            .map(|entry| entry.node.ok_or(Error::InvalidPackage))
            .transpose()
    }

    pub(in crate::odf::sheet) fn taken(&self, name: &str) -> bool {
        self.automatic.contains_key(&(CELL, name)) || self.common.contains_key(&(CELL, name))
    }

    pub(super) fn has_numbers(&self) -> bool {
        !self.numbers.is_empty()
    }

    pub(super) fn number(&self, name: Option<&str>) -> Result<Option<&str>> {
        let data = self.lookup(CELL, name, |style| {
            Ok(style.attribute((STYLE, "data-style-name")))
        })?;
        match data {
            None => Ok(None),
            Some(name) => {
                let style = self
                    .numbers
                    .get(name)
                    .and_then(Option::as_ref)
                    .ok_or(Error::Unsupported)?;
                let code = style
                    .code
                    .get_or_init(|| numbers::decode(style.node))
                    .as_deref()
                    .ok_or(Error::Unsupported)?;
                Ok((!code.is_empty()).then_some(code))
            }
        }
    }

    pub(super) fn lookup<T>(
        &self,
        family: &str,
        name: Option<&str>,
        property: impl Fn(Node<'a, 'i>) -> Result<Option<T>>,
    ) -> Result<Option<T>> {
        let mut next = name;
        let mut depth = 0;
        while let Some(name) = next {
            let common = self.common.get(&(family, name));
            let named = if depth == 0 {
                self.automatic.get(&(family, name)).or(common)
            } else {
                common
            };
            let Some(named) = named else { break };
            let style = named.node.ok_or(Error::InvalidPackage)?;
            if let Some(value) = property(style)? {
                return Ok(Some(value));
            }
            next = style.attribute((STYLE, "parent-style-name"));
            depth += 1;
            if depth > 64 {
                return Err(Error::Limit);
            }
        }
        let Some(style) = self.common.get(&(family, "")) else {
            return Ok(None);
        };
        property(style.node.ok_or(Error::InvalidPackage)?)
    }

    pub(super) fn rtl(&self, node: Node<'_, '_>) -> Result<bool> {
        Ok(matches!(
            self.property(
                SHEET,
                node.attribute((TABLE, "style-name")),
                STYLE,
                "writing-mode"
            )?,
            Some("rl" | "rl-tb")
        ))
    }

    pub(super) fn size(&self, family: &str, style: Option<&str>) -> Result<Option<u64>> {
        let (key, _) = dimensions(family);
        let Some(value) = self.property(family, style, STYLE, key)? else {
            return Ok(None);
        };
        let size = scaled_emu(value.trim(), 1)?;
        if size < 0 || size > i128::from(i64::MAX) {
            return Err(Error::InvalidXml);
        }
        Ok((size > 0).then_some(size as u64))
    }

    pub(super) fn fitted(&self, style: &str) -> Result<bool> {
        let (_, optimal) = dimensions(ROW);
        let value = self.property(ROW, Some(style), STYLE, optimal)?;
        Ok(value.is_some_and(|v| v.trim() == "true"))
    }

    // ODF 1.4 Part 3 §20.253 hides the cached value only for hidden-and-protected.
    pub(in crate::odf::sheet) fn hidden(&self, name: Option<&str>) -> Result<bool> {
        match self
            .property(CELL, name, STYLE, "cell-protect")?
            .map(str::trim)
        {
            Some("hidden-and-protected") => Ok(true),
            None | Some("none") => Ok(false),
            Some(s)
                if !s.is_empty()
                    && s.split_ascii_whitespace()
                        .all(|v| matches!(v, "protected" | "formula-hidden")) =>
            {
                Ok(false)
            }
            _ => Err(Error::InvalidXml),
        }
    }

    pub(super) fn cell(&self, name: Option<&str>) -> Result<CellStyle> {
        let entry = name
            .and_then(|name| {
                self.automatic
                    .get(&(CELL, name))
                    .or_else(|| self.common.get(&(CELL, name)))
            })
            .or_else(|| self.common.get(&(CELL, "")));
        let Some(entry) = entry else {
            return Ok(CellStyle::default());
        };
        let style = *entry.visual.get_or_init(|| {
            let (style, unread) = self.resolve_cell(name)?;
            entry.unread.set(unread);
            Ok(style)
        });
        if entry.unread.get() {
            self.unread.set(true);
        }
        style
    }

    fn resolve_cell(&self, name: Option<&str>) -> Result<(CellStyle, bool)> {
        let wrap = self.property(CELL, name, FO, "wrap-option")? == Some("wrap");
        let protect = self.property(CELL, name, STYLE, "cell-protect")?;
        let unlocked = matches!(protect, Some("none" | "formula-hidden"));
        let concealed = protect.is_some_and(|value| value.contains("hidden"));
        let direction = if self.property(CELL, name, STYLE, "direction")? == Some("ttb") {
            Some(CellDirection::TopToBottom)
        } else {
            let turned = look::quarter(self.property(CELL, name, STYLE, "rotation-angle")?);
            match self.property(CELL, name, STYLE, "writing-mode")? {
                Some("rl" | "rl-tb") => Some(CellDirection::RightToLeft),
                Some("tb" | "tb-rl" | "tb-lr" | "sideways-rl") => Some(CellDirection::TopToBottom),
                Some("sideways-lr") => Some(CellDirection::BottomToTop),
                Some("lr" | "lr-tb") => turned.or(Some(CellDirection::LeftToRight)),
                _ => turned,
            }
        };
        let weight = self.lookup(CELL, name, |style| {
            Ok(text_properties(style)?.and_then(|p| p.attribute((FO, "font-weight"))))
        })?;
        let bold = matches!(
            weight.map(str::trim),
            Some("bold" | "600" | "700" | "800" | "900")
        );
        let (look, unread) = look::read(self, name)?;
        let style = CellStyle {
            bold,
            unlocked,
            concealed,
            wrap,
            direction,
            look: self.share(look)?,
        };
        Ok((style, unread))
    }
}

const PARAGRAPH: &str = "paragraph-properties";

fn dimensions(family: &str) -> (&'static str, &'static str) {
    if family == ROW {
        ("row-height", "use-optimal-row-height")
    } else {
        ("column-width", "use-optimal-column-width")
    }
}

/// Excel hides a row whose style has no height, and fits an optimal one whatever height is written.
fn unsized_row() -> [Change; 2] {
    let (height, optimal) = dimensions(ROW);
    [
        (STYLE, height, Some(cm(DEFAULT_ROW_HEIGHT.into()))),
        (STYLE, optimal, Some("true".into())),
    ]
}

fn tag(family: &str) -> &'static str {
    match family {
        ROW => "table-row-properties",
        COLUMN => "table-column-properties",
        CELL => "table-cell-properties",
        _ => "table-properties",
    }
}

fn properties<'a, 'i>(style: Node<'a, 'i>, family: &str) -> Result<Option<Node<'a, 'i>>> {
    property_node(style, tag(family))
}

fn text_properties<'a, 'i>(style: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    property_node(style, "text-properties")
}

fn property_node<'a, 'i>(style: Node<'a, 'i>, element: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut matches = style
        .children()
        .filter(|n| n.has_tag_name((STYLE, element)));
    let first = matches.next();
    if matches.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    Ok(first)
}

pub(super) fn attr(
    node: Node<'_, '_>,
    ns: &str,
    key: &str,
    value: Option<&str>,
    edits: &mut Edits,
) -> Result<()> {
    if let Some(raw) = node.attribute_node((ns, key)) {
        if let Some(value) = value {
            edits.replace(raw.range_value(), escape(value)?);
        } else {
            edits.replace(raw.range(), String::new());
        }
    } else if let Some(value) = value {
        let range = node.range();
        let at = range.start
            + node.document().input_text()[range]
                .find([' ', '\n', '\r', '\t', '>', '/'])
                .ok_or(Error::InvalidXml)?;
        let mut extra = String::new();
        let generated;
        let prefix = if let Some(prefix) = node.lookup_prefix(ns) {
            prefix
        } else {
            let prefix = match ns {
                FO => "eocfo",
                STYLE => "eocstyle",
                TABLE => "eoctable",
                _ => return Err(Error::Unrepresentable),
            };
            generated = format!("{prefix}-{key}");
            if node.lookup_namespace_uri(Some(&generated)).is_some() {
                return Err(Error::Unrepresentable);
            }
            extra = format!(r#" xmlns:{generated}="{ns}""#);
            &generated
        };
        edits.replace(
            at..at,
            format!(r#"{extra} {prefix}:{key}="{}""#, escape(value)?),
        );
    }
    Ok(())
}

pub(super) type Change = (&'static str, &'static str, Option<String>);
type Key = (
    &'static str,
    String,
    Vec<Change>,
    bool,
    Option<String>,
    Option<String>,
);

pub(super) struct Writer<'r, 'a, 'i> {
    catalog: &'r Catalog<'a, 'i>,
    created: BTreeMap<Key, String>,
    formats: BTreeMap<String, String>,
    next: usize,
    xml: String,
}

impl<'r, 'a, 'i> Writer<'r, 'a, 'i> {
    pub(super) fn new(catalog: &'r Catalog<'a, 'i>) -> Self {
        Self {
            catalog,
            created: BTreeMap::new(),
            formats: BTreeMap::new(),
            next: 0,
            xml: String::new(),
        }
    }

    pub(super) fn save(self, root: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
        if self.xml.is_empty() {
            return Ok(());
        }
        if let Some(auto) = root
            .children()
            .find(|n| n.has_tag_name((OFFICE, "automatic-styles")))
        {
            edits.append(auto, self.xml)
        } else {
            let body = root
                .children()
                .find(|n| n.has_tag_name((OFFICE, "body")))
                .ok_or(Error::InvalidPackage)?;
            let start = body.range().start;
            let xml = format!(
                r#"<office:automatic-styles xmlns:office="{OFFICE}">{}</office:automatic-styles>"#,
                self.xml
            );
            edits.replace(start..start, xml);
            Ok(())
        }
    }

    pub(super) fn sheet(
        &mut self,
        node: Node<'_, '_>,
        rtl: Option<bool>,
        visible: Option<bool>,
    ) -> Result<String> {
        let mut changes = Vec::new();
        if let Some(rtl) = rtl {
            let writing = if rtl { "rl-tb" } else { "lr-tb" };
            changes.push((STYLE, "writing-mode", Some(writing.into())));
        }
        if let Some(display) = visible {
            changes.push((TABLE, "display", Some(display.to_string())));
        }
        self.create(
            SHEET,
            node.attribute((TABLE, "style-name")),
            changes,
            false,
            None,
            None,
        )
    }

    pub(super) fn track(
        &mut self,
        family: &'static str,
        base: Option<&str>,
        size: Option<u64>,
        fitted: bool,
        standard: bool,
    ) -> Result<String> {
        let (key, optimal) = dimensions(family);
        if family == ROW && size.is_none() {
            return self.create(family, base, unsized_row().into(), true, None, None);
        }
        let mut changes = vec![(STYLE, key, size.map(|v| cm(i128::from(v))))];
        if fitted {
            changes.push((STYLE, optimal, Some("true".into())));
        } else if self
            .catalog
            .property(family, base, STYLE, optimal)?
            .is_some()
        {
            changes.push((STYLE, optimal, size.map(|_| "false".into())));
        }
        if family == COLUMN
            && self
                .catalog
                .property(family, base, STYLE, "rel-column-width")?
                .is_some()
        {
            return Err(Error::Unrepresentable);
        }
        let default_run = standard && size.is_some();
        self.create(family, base, changes, default_run, None, None)
    }

    pub(super) fn page_break(
        &mut self,
        family: &'static str,
        base: Option<&str>,
        before: Option<bool>,
        reset_after: bool,
    ) -> Result<String> {
        let mut changes = Vec::new();
        if let Some(page) = before {
            changes.push((
                FO,
                "break-before",
                Some(if page { "page" } else { "auto" }.to_owned()),
            ));
        }
        if reset_after {
            changes.push((FO, "break-after", Some("auto".to_owned())));
        }
        let (height, _) = dimensions(ROW);
        let bare = family == ROW && self.catalog.property(ROW, base, STYLE, height)?.is_none();
        if bare {
            changes.extend(unsized_row());
        }
        let inherited = base.is_some_and(|name| name.starts_with(DEFAULT_RUN));
        self.create(family, base, changes, bare || inherited, None, None)
    }

    pub(super) fn print_master(&mut self, base: Option<&str>, name: String) -> Result<String> {
        self.create(SHEET, base, Vec::new(), false, Some(name), None)
    }

    fn format(&mut self, code: &str) -> Result<String> {
        if let Some(name) = self.formats.get(code) {
            return Ok(name.clone());
        }
        let name = loop {
            self.next += 1;
            let name = format!("ecn{}", self.next);
            if !self.catalog.numbers.contains_key(name.as_str()) {
                break name;
            }
        };
        let xml = numbers::encode(code, &name, self.catalog.since_13)?;
        append(&mut self.xml, &xml)?;
        self.formats.insert(code.to_owned(), name.clone());
        Ok(name)
    }

    pub(super) fn cell(
        &mut self,
        base: Option<&str>,
        old: CellStyle,
        new: CellStyle,
        looks: [&CellLook; 2],
        code: Option<&str>,
        maps: Option<&str>,
    ) -> Result<String> {
        let mut changes = look::changes(&self.catalog.plain, looks[0], looks[1])?;
        if old.wrap != new.wrap {
            let value = if new.wrap { "wrap" } else { "no-wrap" };
            changes.push((FO, "wrap-option", Some(value.into())));
        }
        if (old.unlocked, old.concealed) != (new.unlocked, new.concealed) {
            match self.catalog.property(CELL, base, STYLE, "cell-protect")? {
                None
                | Some(
                    "none"
                    | "protected"
                    | "formula-hidden"
                    | "protected formula-hidden"
                    | "formula-hidden protected",
                ) => {}
                _ => return Err(Error::Unrepresentable),
            }
            let value = match (new.unlocked, new.concealed) {
                (true, true) => "formula-hidden",
                (false, true) => "protected formula-hidden",
                (true, false) => "none",
                (false, false) => "protected",
            };
            changes.push((STYLE, "cell-protect", Some(value.into())));
        }
        if old.direction != new.direction {
            if self.catalog.property(CELL, base, STYLE, "direction")? == Some("ttb") {
                changes.push((STYLE, "direction", Some("ltr".into())));
            }
            let value = match new.direction {
                None => "page",
                Some(CellDirection::LeftToRight) => "lr-tb",
                Some(CellDirection::RightToLeft) => "rl-tb",
                Some(CellDirection::TopToBottom) => "tb-rl",
                Some(CellDirection::BottomToTop) if self.catalog.modern => "sideways-lr",
                Some(CellDirection::BottomToTop) => return Err(Error::Unrepresentable),
            };
            changes.push((STYLE, "writing-mode", Some(value.into())));
            let angle = self.catalog.property(CELL, base, STYLE, "rotation-angle")?;
            if look::quarter(angle).is_some() && looks[0].alignment == looks[1].alignment {
                changes.push((STYLE, "rotation-angle", Some("0".into())));
            }
        }
        if old.bold != new.bold {
            let value = if new.bold { "bold" } else { "normal" };
            changes.push((FO, "font-weight", Some(value.into())));
        }
        let data = if let Some(code) = code {
            self.catalog
                .number(base)
                .map_err(|_| Error::Unrepresentable)?;
            Some(self.format(code)?)
        } else {
            None
        };
        self.create(CELL, base, changes, false, data, maps)
    }

    fn create(
        &mut self,
        family: &'static str,
        base: Option<&str>,
        changes: Vec<Change>,
        default_run: bool,
        data: Option<String>,
        maps: Option<&str>,
    ) -> Result<String> {
        let key = (
            family,
            base.unwrap_or_default().to_owned(),
            changes,
            default_run,
            data,
            maps.map(str::to_owned),
        );
        if let Some(name) = self.created.get(&key) {
            return Ok(name.clone());
        }
        let name = loop {
            self.next += 1;
            let prefix = if default_run { DEFAULT_RUN } else { "ecg" };
            let name = format!("{prefix}{}", self.next);
            if !self
                .catalog
                .automatic
                .contains_key(&(family, name.as_str()))
                && !self.catalog.common.contains_key(&(family, name.as_str()))
            {
                break name;
            }
        };
        let reference = if family == SHEET {
            "master-page-name"
        } else {
            "data-style-name"
        };
        // One property element per group, in the order of the schema.
        let mut groups = [
            (tag(family), Vec::new()),
            (PARAGRAPH, Vec::new()),
            ("text-properties", Vec::new()),
        ];
        for change in &key.2 {
            let group = match (family, change.1) {
                (CELL, "text-align" | "margin-left") => 1,
                (CELL, key) if font::is_text(key) => {
                    groups[2].1.extend(font::scripts(change));
                    2
                }
                _ => 0,
            };
            groups[group].1.push(change.clone());
        }
        let previous = base.and_then(|s| self.catalog.automatic.get(&(family, s)));
        let xml = if let Some(previous) = previous {
            let node = previous.node.ok_or(Error::Unrepresentable)?;
            if node
                .descendants()
                .any(|n| n.is_element() && n.attributes().any(|a| a.name() == "id"))
            {
                return Err(Error::Unrepresentable);
            }
            let mut patch = Edits::default();
            attr(node, STYLE, "name", Some(&name), &mut patch)?;
            if let Some(data) = &key.4 {
                attr(node, STYLE, reference, Some(data), &mut patch)?;
            }
            let mut tail = String::new();
            if maps.is_some() {
                for tag in node.children().filter(|n| n.has_tag_name((STYLE, "map"))) {
                    patch.replace(tag.range(), String::new());
                }
                if let Some(parent) = node.attribute((STYLE, "parent-style-name"))
                    && self.catalog.mapped(Some(parent))?.is_some()
                {
                    return Err(Error::Unrepresentable);
                }
            }
            for (index, (element, changes)) in groups.iter().enumerate() {
                if changes.is_empty() {
                    continue;
                }
                if let Some(props) = property_node(node, element)? {
                    for (ns, k, value) in changes {
                        attr(props, ns, k, value.as_deref(), &mut patch)?;
                    }
                    continue;
                }
                let xml = attributes(element, changes)?;
                let later = node.children().find(|n| {
                    n.is_element()
                        && (n.has_tag_name((STYLE, "map"))
                            || groups[index + 1..]
                                .iter()
                                .any(|(name, _)| n.has_tag_name((STYLE, *name))))
                });
                if let Some(next) = later {
                    let at = next.range().start;
                    patch.replace(at..at, xml);
                } else {
                    append(&mut tail, &xml)?;
                }
            }
            if let Some(maps) = maps {
                append(&mut tail, maps)?;
            }
            if !tail.is_empty() {
                patch.append(node, tail)?;
            }
            patch.apply_node(node)?
        } else {
            let parent = if let Some(base) = base {
                if !self.catalog.common.contains_key(&(family, base)) {
                    return Err(Error::Unrepresentable);
                }
                format!(r#" style:parent-style-name="{}""#, escape(base)?)
            } else {
                String::new()
            };
            if maps.is_some() && self.catalog.mapped(base)?.is_some() {
                return Err(Error::Unrepresentable);
            }
            let maps = maps.unwrap_or_default();
            let mut props = String::new();
            for (index, (element, changes)) in groups.iter().enumerate() {
                if index == 0 || !changes.is_empty() {
                    append(&mut props, &attributes(element, changes)?)?;
                }
            }
            let data = key
                .4
                .as_ref()
                .map(|s| format!(r#" style:{reference}="{s}""#))
                .unwrap_or_default();
            format!(
                r#"<style:style xmlns:style="{STYLE}" style:name="{name}" style:family="{family}"{parent}{data}>{props}{maps}</style:style>"#
            )
        };
        append(&mut self.xml, &xml)?;
        self.created.insert(key, name.clone());
        Ok(name)
    }
}

pub(super) fn attributes(element: &str, changes: &[Change]) -> Result<String> {
    let mut xml =
        format!(r#"<style:{element} xmlns:style="{STYLE}" xmlns:fo="{FO}" xmlns:table="{TABLE}""#);
    for (ns, key, value) in changes {
        if let Some(value) = value {
            let prefix = match *ns {
                FO => "fo",
                TABLE => "table",
                _ => "style",
            };
            append(
                &mut xml,
                &format!(r#" {prefix}:{key}="{}""#, escape(value)?),
            )?;
        }
    }
    append(&mut xml, "/>")?;
    Ok(xml)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_definitions_decode_only_on_first_use_and_cache_unsupported_results() -> Result<()> {
        let source = format!(
            r#"<o:document-content xmlns:o="{OFFICE}" xmlns:s="{STYLE}" xmlns:n="{}">
                <o:automatic-styles>
                    <n:number-style s:name="N1"><n:number n:decimal-places="2"/></n:number-style>
                    <n:number-style s:name="N2"><n:number n:decimal-places="3"/></n:number-style>
                    <n:number-style s:name="N3"><n:number/><s:map/></n:number-style>
                    <s:style s:name="C1" s:family="table-cell" s:data-style-name="N1">
                        <s:table-cell-properties s:cell-protect="none"/>
                    </s:style>
                    <s:style s:name="C3" s:family="table-cell" s:data-style-name="N3"/>
                </o:automatic-styles>
            </o:document-content>"#,
            numbers::NS
        );
        let doc = parse(&source)?;
        let catalog = Catalog::new(doc.root_element(), None)?;
        let cached = |name: &str| catalog.numbers[name].as_ref().unwrap().code.get();
        let visual = &catalog.automatic[&(CELL, "C1")].visual;
        assert!(visual.get().is_none());
        let cell = catalog.cell(Some("C1"))?;
        assert!(cell.unlocked);
        assert_eq!(visual.get(), Some(&Ok(cell)));
        assert_eq!(catalog.cell(Some("C1"))?, cell);
        assert!(catalog.automatic[&(CELL, "C3")].visual.get().is_none());
        assert!(cached("N1").is_none());
        assert_eq!(catalog.number(Some("C1"))?, Some("0.00"));
        assert_eq!(cached("N1").unwrap().as_deref(), Some("0.00"));
        assert!(cached("N3").is_none());
        assert_eq!(catalog.number(Some("C3")), Err(Error::Unsupported));
        assert_eq!(cached("N3"), Some(&None));
        assert!(cached("N2").is_none());
        Ok(())
    }
}
