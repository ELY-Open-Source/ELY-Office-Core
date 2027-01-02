use super::*;

/// Records of one style list. New records follow the source records, which never change.
struct List<'a, 'i, K> {
    name: &'static str,
    after: &'static [&'static str],
    container: Option<Node<'a, 'i>>,
    count: usize,
    added: BTreeMap<K, u32>,
    first: String,
    extra: String,
}

impl<'a, 'i, K: Ord> List<'a, 'i, K> {
    fn read(
        root: Node<'a, 'i>,
        name: &'static str,
        item: &'static str,
        after: &'static [&'static str],
        defaults: &[String],
    ) -> Result<Self> {
        let container = child(root, name)?;
        let source = container.map_or(0, |list| children(list, item).count());
        let missing = source == 0;
        Ok(Self {
            name,
            after,
            container,
            count: if missing { defaults.len() } else { source },
            added: BTreeMap::new(),
            first: if missing {
                defaults.concat()
            } else {
                String::new()
            },
            extra: String::new(),
        })
    }

    fn insert(&mut self, key: K, xml: &str) -> Result<u32> {
        let index = self.count + self.added.len();
        if index >= u16::MAX as usize || xml.len() > MAX_EXPANDED_BYTES - self.extra.len() {
            return Err(Error::Limit);
        }
        self.extra.push_str(xml);
        self.added.insert(key, index as u32);
        Ok(index as u32)
    }

    fn append(&self, root: Node<'_, '_>, ns: &str, edits: &mut Edits) -> Result<()> {
        if self.added.is_empty() {
            return Ok(());
        }
        let count = self.count + self.added.len();
        let records = format!("{}{}", self.first, self.extra);
        if let Some(list) = self.container {
            if list.parent() != Some(root) {
                return Err(Error::Unrepresentable);
            }
            set_attribute(list, "count", &count.to_string(), edits)?;
            return edits.append(list, records);
        }
        let at = root
            .children()
            .find(|n| {
                n.is_element()
                    && !(n.tag_name().namespace() == Some(ns)
                        && self.after.contains(&n.tag_name().name()))
            })
            .ok_or(Error::InvalidXml)?
            .range()
            .start;
        let name = self.name;
        edits.replace(
            at..at,
            format!(r#"<{name} xmlns="{ns}" count="{count}">{records}</{name}>"#),
        );
        Ok(())
    }
}

pub(in crate::sheet::styles) fn color(name: &str, [r, g, b]: Rgb) -> String {
    format!(r#"<{name} rgb="FF{r:02X}{g:02X}{b:02X}"/>"#)
}

/// An element with a color of the file or a place in the theme.
pub(in crate::sheet) fn stated_color(name: &str, own: SheetColor) -> String {
    match own {
        SheetColor::Rgb(rgb) => color(name, rgb),
        SheetColor::Theme { slot, tint } if tint.get() == 0. => {
            format!(r#"<{name} theme="{slot}"/>"#)
        }
        SheetColor::Theme { slot, tint } => {
            format!(r#"<{name} theme="{slot}" tint="{}"/>"#, tint.get())
        }
    }
}

fn decimal(value: u32) -> String {
    (f64::from(value) / SCALE).to_string()
}

fn pattern_name(pattern: FillPattern) -> Result<&'static str> {
    let known = PATTERNS.iter().find(|(_, kind)| *kind == pattern);
    known.map(|(name, _)| *name).ok_or(Error::Unrepresentable)
}

fn gradient_xml<C: Copy>(fill: &CellFill<C>, write: impl Fn(&str, C) -> String) -> Result<String> {
    let stops = |stops: &[GradientStop<C>]| {
        let stops = stops.iter().map(|stop| {
            let color = write("color", stop.rgb);
            format!(
                r#"<stop position="{}">{color}</stop>"#,
                decimal(stop.offset)
            )
        });
        stops.collect::<String>()
    };
    match fill {
        CellFill::Linear { angle, stops: list } => {
            let angle = angle.rem_euclid(21_600_000);
            Ok(format!(
                r#"<gradientFill degree="{}">{}</gradientFill>"#,
                f64::from(angle) / 60_000.,
                stops(list)
            ))
        }
        CellFill::Path { inner, stops: list } => {
            let [left, top, right, bottom] = inner.map(decimal);
            Ok(format!(
                r#"<gradientFill type="path" left="{left}" right="{right}" top="{top}" bottom="{bottom}">{}</gradientFill>"#,
                stops(list)
            ))
        }
        CellFill::Solid(_) | CellFill::Pattern { .. } => Err(Error::Unrepresentable),
    }
}

fn encode_fill(fill: Option<&CellFill>, ns: &str) -> Result<String> {
    let body = match fill {
        None => r#"<patternFill patternType="none"/>"#.to_owned(),
        Some(CellFill::Solid(rgb)) => format!(
            r#"<patternFill patternType="solid">{}<bgColor indexed="64"/></patternFill>"#,
            color("fgColor", *rgb)
        ),
        Some(CellFill::Pattern {
            pattern,
            ink,
            paper,
        }) => {
            let name = pattern_name(*pattern)?;
            format!(
                r#"<patternFill patternType="{name}">{}{}</patternFill>"#,
                color("fgColor", *ink),
                color("bgColor", *paper)
            )
        }
        Some(fill) => gradient_xml(fill, color)?,
    };
    Ok(format!(r#"<fill xmlns="{ns}">{body}</fill>"#))
}

/// The fill of a differential format, in the namespace of its parent.
pub(in crate::sheet) fn rule_fill_xml(fill: &RuleFill) -> Result<String> {
    let body = match fill {
        RuleFill::Gradient(fill) => gradient_xml(fill, stated_color)?,
        RuleFill::Plain {
            pattern,
            ink,
            paper,
        } => {
            let kind = match pattern {
                None => String::new(),
                Some(RulePattern::Solid) => r#" patternType="solid""#.to_owned(),
                Some(RulePattern::Empty) => r#" patternType="none""#.to_owned(),
                Some(RulePattern::Lines(pattern)) => {
                    format!(r#" patternType="{}""#, pattern_name(*pattern)?)
                }
            };
            let colors = [("fgColor", ink), ("bgColor", paper)].map(|(name, color)| {
                let color = color.map(|color| stated_color(name, color));
                color.unwrap_or_default()
            });
            format!("<patternFill{kind}>{}</patternFill>", colors.concat())
        }
    };
    Ok(format!("<fill>{body}</fill>"))
}

pub(in crate::sheet) fn rule_borders_xml(borders: &RuleBorders) -> Result<String> {
    let sides = [
        ("left", borders.left),
        ("right", borders.right),
        ("top", borders.top),
        ("bottom", borders.bottom),
    ];
    let mut xml = String::new();
    for (name, line) in sides {
        match line {
            None => {}
            Some(None) => xml.push_str(&format!("<{name}/>")),
            Some(Some(line)) => {
                let style = line_name(line.style, line.width_emu)?;
                let color = stated_color("color", line.rgb);
                xml.push_str(&format!(r#"<{name} style="{style}">{color}</{name}>"#));
            }
        }
    }
    Ok(format!("<border>{xml}</border>"))
}

fn line_name(style: LineStyle, width: u32) -> Result<&'static str> {
    let known = LINES
        .iter()
        .find(|(_, kind, pixels)| *kind == style && pixels * PIXEL == width);
    known.map(|(name, ..)| *name).ok_or(Error::Unrepresentable)
}

fn encode_line(name: &str, line: Option<BorderLine>, ns: &str) -> Result<String> {
    let Some(line) = line else {
        return Ok(format!(r#"<{name} xmlns="{ns}"/>"#));
    };
    let style = line_name(line.style, line.width_emu)?;
    Ok(format!(
        r#"<{name} xmlns="{ns}" style="{style}">{}</{name}>"#,
        color("color", line.rgb)
    ))
}

// Only the changed sides are rewritten. Other sides keep their theme colors and extensions.
fn encode_borders(
    source: Option<Node<'_, '_>>,
    old: &CellBorders,
    new: &CellBorders,
    ns: &str,
    strict: bool,
) -> Result<String> {
    const ORDER: [&[&str]; 7] = [
        &["start", "left"],
        &["end", "right"],
        &["top"],
        &["bottom"],
        &["diagonal"],
        &["vertical"],
        &["horizontal"],
    ];
    let diagonal = |b: &CellBorders| -> Result<Option<BorderLine>> {
        match (b.down, b.up) {
            (Some(a), Some(b)) if a != b => Err(Error::Unrepresentable),
            (a, b) => Ok(a.or(b)),
        }
    };
    let mut changes = Vec::new();
    for (index, before, after) in [
        (0, old.left, new.left),
        (1, old.right, new.right),
        (2, old.top, new.top),
        (3, old.bottom, new.bottom),
        (4, diagonal(old)?, diagonal(new)?),
    ] {
        if before != after {
            changes.push((index, after));
        }
    }
    let blank = format!(r#"<border xmlns="{ns}"/>"#);
    let doc;
    let node = match source {
        Some(node) => node,
        None => {
            doc = parse(&blank)?;
            doc.root_element()
        }
    };
    let mut edits = Edits::default();
    for (key, before, after) in [
        ("diagonalUp", old.up, new.up),
        ("diagonalDown", old.down, new.down),
    ] {
        if before.is_some() != after.is_some() {
            set_attribute(
                node,
                key,
                if after.is_some() { "1" } else { "0" },
                &mut edits,
            )?;
        }
    }
    let mut tail = String::new();
    for (index, line) in changes {
        let present = crate::xml::children(node).find(|n| {
            n.tag_name().namespace() == Some(ns) && ORDER[index].contains(&n.tag_name().name())
        });
        if let Some(present) = present {
            if present.parent() != Some(node) {
                return Err(Error::Unrepresentable);
            }
            let xml = encode_line(present.tag_name().name(), line, ns)?;
            edits.replace(present.range(), xml);
            continue;
        }
        let name = if strict {
            ORDER[index][0]
        } else {
            ORDER[index][ORDER[index].len() - 1]
        };
        let xml = encode_line(name, line, ns)?;
        let next = crate::xml::children(node).find(|n| {
            n.tag_name().namespace() == Some(ns)
                && ORDER[index + 1..]
                    .iter()
                    .any(|names| names.contains(&n.tag_name().name()))
        });
        if let Some(next) = next {
            if next.parent() != Some(node) {
                return Err(Error::Unrepresentable);
            }
            let at = next.range().start;
            edits.replace(at..at, xml);
        } else {
            tail.push_str(&xml);
        }
    }
    if !tail.is_empty() {
        edits.append(node, tail)?;
    }
    edits.apply_node(node)
}

pub(in crate::sheet::styles) struct Lists<'a, 'i> {
    fills: List<'a, 'i, Option<CellFill>>,
    borders: List<'a, 'i, (u32, CellBorders)>,
    known: Option<BTreeMap<Option<CellFill>, u32>>,
    strict: bool,
}

impl<'a, 'i> Lists<'a, 'i> {
    pub(in crate::sheet::styles) fn read(
        root: Node<'a, 'i>,
        ns: &str,
        strict: bool,
    ) -> Result<Self> {
        let fills = ["none", "gray125"].map(|name| {
            format!(r#"<fill xmlns="{ns}"><patternFill patternType="{name}"/></fill>"#)
        });
        let borders = [format!(r#"<border xmlns="{ns}"/>"#)];
        Ok(Self {
            fills: List::read(root, "fills", "fill", &["numFmts", "fonts"], &fills)?,
            borders: List::read(
                root,
                "borders",
                "border",
                &["numFmts", "fonts", "fills"],
                &borders,
            )?,
            known: None,
            strict,
        })
    }

    pub(in crate::sheet::styles) fn fill(
        &mut self,
        looks: &Looks<'_>,
        value: Option<&CellFill>,
        ns: &str,
    ) -> Result<u32> {
        let value = value.cloned();
        if let Some(&id) = self.fills.added.get(&value) {
            return Ok(id);
        }
        if self.known.is_none() {
            let mut known = BTreeMap::new();
            for (id, &node) in looks.fills.iter().enumerate() {
                // An unreadable record stays where it is and is never offered for reuse.
                if let Ok(value) = super::fill(node, &looks.colors) {
                    known.entry(value).or_insert(id as u32);
                }
            }
            if looks.fills.is_empty() {
                known.insert(None, 0);
            }
            self.known = Some(known);
        }
        if let Some(&id) = self.known.as_ref().and_then(|known| known.get(&value)) {
            return Ok(id);
        }
        let xml = encode_fill(value.as_ref(), ns)?;
        self.fills.insert(value, &xml)
    }

    pub(in crate::sheet::styles) fn borders(
        &mut self,
        looks: &Looks<'_>,
        source: u32,
        old: &CellBorders,
        new: &CellBorders,
        ns: &str,
    ) -> Result<u32> {
        if let Some(&id) = self.borders.added.get(&(source, *new)) {
            return Ok(id);
        }
        let node = looks.borders.get(source as usize).copied();
        if node.is_none() && (source != 0 || !looks.borders.is_empty()) {
            return Err(Error::Unrepresentable);
        }
        let xml = encode_borders(node, old, new, ns, self.strict)?;
        self.borders.insert((source, *new), &xml)
    }

    pub(in crate::sheet::styles) fn append(
        &self,
        root: Node<'_, '_>,
        ns: &str,
        edits: &mut Edits,
    ) -> Result<()> {
        self.fills.append(root, ns, edits)?;
        self.borders.append(root, ns, edits)
    }
}

/// Attributes of `alignment` that differ, apart from the rotation.
pub(in crate::sheet::styles) fn attributes(
    old: &CellAlignment,
    new: &CellAlignment,
) -> Result<Vec<(&'static str, String)>> {
    let mut changes = Vec::new();
    if old.horizontal != new.horizontal {
        let (name, _) = HORIZONTAL
            .iter()
            .find(|(_, value)| *value == new.horizontal)
            .ok_or(Error::Unrepresentable)?;
        changes.push(("horizontal", (*name).to_owned()));
    }
    if old.vertical != new.vertical {
        let (name, _) = VERTICAL
            .iter()
            .find(|(_, value)| *value == new.vertical)
            .ok_or(Error::Unrepresentable)?;
        changes.push(("vertical", (*name).to_owned()));
    }
    if old.indent_emu != new.indent_emu {
        if !new.indent_emu.is_multiple_of(INDENT) || new.indent_emu / INDENT > 250 {
            return Err(Error::Unrepresentable);
        }
        changes.push(("indent", (new.indent_emu / INDENT).to_string()));
    }
    if old.shrink != new.shrink {
        changes.push(("shrinkToFit", u8::from(new.shrink).to_string()));
    }
    Ok(changes)
}

/// The stored `textRotation`, from the quarter turn of the direction or the free angle.
pub(in crate::sheet::styles) fn rotation(quarter: u8, value: &CellAlignment) -> Result<u8> {
    match (quarter, value.stacked, value.rotation) {
        (n, false, 0) => Ok(n),
        (0, true, 0) => Ok(255),
        (0, false, n @ 1..=89) => Ok(n as u8),
        (0, false, n @ -89..=-1) => Ok((90 - n) as u8),
        _ => Err(Error::Unrepresentable),
    }
}
