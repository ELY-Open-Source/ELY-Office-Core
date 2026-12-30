use super::*;
use std::collections::btree_map::Entry;

fn visibility(value: &str) -> Result<bool> {
    match value {
        "visible" => Ok(false),
        "hidden" => Ok(true),
        _ => Err(Error::InvalidPackage),
    }
}

fn push(xml: &mut String, value: &str) -> Result<()> {
    if value.len() > crate::MAX_EXPANDED_BYTES.saturating_sub(xml.len()) {
        return Err(Error::Limit);
    }
    xml.push_str(value);
    Ok(())
}

pub(super) struct Visibility<'a, 'i> {
    styles: BTreeMap<&'a str, Node<'a, 'i>>,
    written: BTreeMap<(String, bool), String>,
    extra: String,
}

impl<'a, 'i> Visibility<'a, 'i> {
    pub(super) fn new(root: Node<'a, 'i>, styles: Node<'a, 'i>) -> Result<Self> {
        let mut result = Self {
            styles: BTreeMap::new(),
            written: BTreeMap::new(),
            extra: String::new(),
        };
        for (source, container) in [(styles, "styles"), (root, "automatic-styles")] {
            for node in unique(source, OFFICE, container)?
                .into_iter()
                .flat_map(|n| n.children())
            {
                if node.attribute((STYLE, "family")) != Some("drawing-page") {
                    continue;
                }
                let key = if node.has_tag_name((STYLE, "default-style")) {
                    ""
                } else if node.has_tag_name((STYLE, "style")) {
                    node.attribute((STYLE, "name"))
                        .ok_or(Error::InvalidPackage)?
                } else {
                    continue;
                };
                if result.styles.insert(key, node).is_some() {
                    return Err(Error::InvalidPackage);
                }
            }
        }
        Ok(result)
    }

    pub(super) fn hidden(&self, page: Node<'_, '_>) -> Result<bool> {
        if let Some(value) = page.attribute((PRESENTATION, "visibility")) {
            return visibility(value);
        }
        let mut key = page.attribute((DRAW, "style-name")).unwrap_or("");
        let mut seen = BTreeSet::new();
        while let Some(&style) = self.styles.get(key) {
            if !seen.insert(key) {
                return Err(Error::InvalidPackage);
            }
            if let Some(value) = unique(style, STYLE, "drawing-page-properties")?
                .and_then(|p| p.attribute((PRESENTATION, "visibility")))
            {
                return visibility(value);
            }
            if key.is_empty() {
                break;
            }
            key = style.attribute((STYLE, "parent-style-name")).unwrap_or("");
        }
        Ok(false)
    }

    pub(super) fn write(
        &mut self,
        page: Node<'_, '_>,
        hidden: bool,
        names: &mut Names,
        edits: &mut Edits,
    ) -> Result<()> {
        if let Some(old) = page.attribute_node((PRESENTATION, "visibility")) {
            edits.replace(old.range(), String::new());
        }
        let original = page.attribute((DRAW, "style-name")).unwrap_or("");
        let key = (original.to_owned(), hidden);
        if !self.written.contains_key(&key) {
            let name = names.fresh("dp")?;
            let value = if hidden { "hidden" } else { "visible" };
            let property = format!(
                r#"<s:drawing-page-properties xmlns:s="{STYLE}" xmlns:p="{PRESENTATION}" p:visibility="{value}"/>"#
            );
            let node = self.styles.get(original).copied();
            require(original.is_empty() || node.is_some())?;
            let fragment = if let Some(style) = node.filter(|style| {
                style
                    .parent_element()
                    .is_some_and(|n| n.has_tag_name((OFFICE, "automatic-styles")))
            }) {
                copyable(style)?;
                let mut patch = Edits::default();
                attribute(style, STYLE, "name", &name, &mut patch)?;
                if let Some(props) = unique(style, STYLE, "drawing-page-properties")? {
                    attribute(props, PRESENTATION, "visibility", value, &mut patch)?;
                } else if let Some(first) = style.first_element_child() {
                    let at = first.range().start;
                    patch.replace(at..at, property);
                } else {
                    patch.append(style, property)?;
                }
                patch.apply_node(style)?
            } else {
                let parent = if original.is_empty() {
                    String::new()
                } else {
                    format!(r#" s:parent-style-name="{}""#, escape(original)?)
                };
                format!(
                    r#"<s:style xmlns:s="{STYLE}" s:name="{name}" s:family="drawing-page"{parent}>{property}</s:style>"#
                )
            };
            push(&mut self.extra, &fragment)?;
            self.written.insert(key.clone(), name);
        }
        attribute(page, DRAW, "style-name", &self.written[&key], edits)
    }

    pub(super) fn finish(self, root: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
        if self.extra.is_empty() {
            return Ok(());
        }
        if let Some(styles) = unique(root, OFFICE, "automatic-styles")? {
            return edits.append(styles, self.extra);
        }
        let at = unique(root, OFFICE, "body")?
            .ok_or(Error::InvalidPackage)?
            .range()
            .start;
        edits.replace(
            at..at,
            format!(
                r#"<o:automatic-styles xmlns:o="{OFFICE}">{}</o:automatic-styles>"#,
                self.extra
            ),
        );
        Ok(())
    }
}

fn copyable(node: Node<'_, '_>) -> Result<()> {
    require(!node.descendants().filter(Node::is_element).any(|n| {
        n.attributes()
            .any(|a| matches!(a.name(), "id" | "display-name"))
    }))
}

fn length(raw: &str) -> Result<u64> {
    let value = slides::scaled_emu(raw, 1)?;
    if value <= 0 || value > i128::from(i64::MAX) {
        return Err(Error::InvalidPackage);
    }
    Ok(value as u64)
}

fn active_layouts<'a, 'i>(
    pages: &[Node<'_, '_>],
    root: Node<'a, 'i>,
) -> Result<BTreeMap<&'a str, Vec<Node<'a, 'i>>>> {
    let used: BTreeSet<_> = pages
        .iter()
        .filter_map(|p| p.attribute((DRAW, "master-page-name")))
        .collect();
    let mut layouts: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for master in unique(root, OFFICE, "master-styles")?
        .into_iter()
        .flat_map(|n| n.children())
        .filter(|m| m.has_tag_name((STYLE, "master-page")))
    {
        if master
            .attribute((STYLE, "name"))
            .is_some_and(|name| used.contains(name))
        {
            let layout = master
                .attribute((STYLE, "page-layout-name"))
                .ok_or(Error::InvalidPackage)?;
            layouts.entry(layout).or_default().push(master);
        }
    }
    Ok(layouts)
}

pub(super) fn size(pages: &[Node<'_, '_>], root: Node<'_, '_>) -> Result<Option<SlideSize>> {
    let needed = active_layouts(pages, root)?;
    let mut size = None;
    for layout in unique(root, OFFICE, "automatic-styles")?
        .into_iter()
        .flat_map(|n| n.children())
        .filter(|n| n.has_tag_name((STYLE, "page-layout")))
    {
        if !layout
            .attribute((STYLE, "name"))
            .is_some_and(|name| needed.contains_key(name))
        {
            continue;
        }
        let Some(props) = unique(layout, STYLE, "page-layout-properties")? else {
            return Ok(None);
        };
        let (Some(width), Some(height)) = (
            props.attribute((FO, "page-width")),
            props.attribute((FO, "page-height")),
        ) else {
            return Ok(None);
        };
        let current = SlideSize {
            width_emu: length(width)?,
            height_emu: length(height)?,
        };
        if size.is_some_and(|old| old != current) {
            return Ok(None);
        }
        size = Some(current);
    }
    Ok(size)
}

pub(super) fn first_number(pages: &[Node<'_, '_>], root: Node<'_, '_>) -> Result<i32> {
    let Some(first) = pages.first() else {
        return Ok(1);
    };
    let names = active_layouts(std::slice::from_ref(first), root)?;
    for layout in unique(root, OFFICE, "automatic-styles")?
        .into_iter()
        .flat_map(|n| n.children())
        .filter(|n| n.has_tag_name((STYLE, "page-layout")))
    {
        if layout
            .attribute((STYLE, "name"))
            .is_some_and(|k| names.contains_key(k))
            && let Some(value) = unique(layout, STYLE, "page-layout-properties")?
                .and_then(|p| p.attribute((STYLE, "first-page-number")))
            && value != "continue"
        {
            return value.parse().map_err(|_| Error::InvalidPackage);
        }
    }
    Ok(1)
}

fn geometry(size: SlideSize) -> (String, String, &'static str) {
    (
        slides::cm(i128::from(size.width_emu)),
        slides::cm(i128::from(size.height_emu)),
        if size.width_emu > size.height_emu {
            "landscape"
        } else {
            "portrait"
        },
    )
}

fn duplicate(
    layout: Node<'_, '_>,
    name: &str,
    size: Option<SlideSize>,
    number: Option<i32>,
) -> Result<String> {
    copyable(layout)?;
    let mut patch = Edits::default();
    attribute(layout, STYLE, "name", name, &mut patch)?;
    if let Some(props) = unique(layout, STYLE, "page-layout-properties")? {
        if let Some(size) = size {
            let (width, height, orientation) = geometry(size);
            attribute(props, FO, "page-width", &width, &mut patch)?;
            attribute(props, FO, "page-height", &height, &mut patch)?;
            attribute(props, STYLE, "print-orientation", orientation, &mut patch)?;
        }
        if let Some(number) = number {
            attribute(
                props,
                STYLE,
                "first-page-number",
                &number.to_string(),
                &mut patch,
            )?;
        }
    } else {
        let dimensions=size.map_or_else(String::new,|s|{
            let (width,height,orientation)=geometry(s);
            format!(r#" fo:page-width="{width}" fo:page-height="{height}" s:print-orientation="{orientation}""#)
        });
        let start = number.map_or_else(String::new, |n| format!(r#" s:first-page-number="{n}""#));
        let props = format!(
            r#"<s:page-layout-properties xmlns:s="{STYLE}" xmlns:fo="{FO}"{dimensions}{start}/>"#
        );
        if let Some(child) = layout.first_element_child() {
            let at = child.range().start;
            patch.replace(at..at, props);
        } else {
            patch.append(layout, props)?;
        }
    }
    patch.apply_node(layout)
}

struct NoteLayouts<'a, 'i> {
    previous: BTreeMap<&'a str, Node<'a, 'i>>,
    names: Names,
    written: BTreeMap<String, String>,
    extra: String,
}

impl NoteLayouts<'_, '_> {
    fn apply(
        &mut self,
        owner: Node<'_, '_>,
        size: Option<SlideSize>,
        local: bool,
        changes: &mut Edits,
    ) -> Result<()> {
        let node = unique(owner, PRESENTATION, "notes")?;
        let reference = node.and_then(|n| n.attribute_node((STYLE, "page-layout-name")));
        if local && reference.is_none() {
            return Ok(());
        }
        let Some(size) = size else {
            if let Some(previous) = reference {
                changes.replace(previous.range(), String::new());
            }
            return Ok(());
        };
        let old = reference.map(|n| n.value()).unwrap_or("");
        if !self.written.contains_key(old) {
            let name = self.names.fresh("notes")?;
            if old.is_empty() {
                let (width, height, orientation) = geometry(size);
                push(
                    &mut self.extra,
                    &format!(
                        r#"<s:page-layout xmlns:s="{STYLE}" s:name="{name}"><s:page-layout-properties xmlns:fo="{FO}" fo:page-width="{width}" fo:page-height="{height}" s:print-orientation="{orientation}"/></s:page-layout>"#
                    ),
                )?;
            } else {
                let layout = *self.previous.get(old).ok_or(Error::Unrepresentable)?;
                push(
                    &mut self.extra,
                    &duplicate(layout, &name, Some(size), None)?,
                )?;
            }
            self.written.insert(old.to_owned(), name);
        }
        let name = &self.written[old];
        if let Some(notes) = node {
            attribute(notes, STYLE, "page-layout-name", name, changes)?;
        } else {
            changes.append(owner,format!(r#"<p:notes xmlns:p="{PRESENTATION}" xmlns:s="{STYLE}" s:page-layout-name="{name}"/>"#))?;
        }
        Ok(())
    }
}

pub(crate) fn write_layout(parts: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    let was = before.slide_setup();
    let now = after.slide_setup();
    let changed = before.slide_size() != after.slide_size() || was != now;
    if !changed
        && let Some(&first) = after.slides().first()
        && before.slides().first() == Some(&first)
        && before.page_design(first)?.layout == after.page_design(first)?.layout
    {
        return Ok(());
    }
    let content = parse(parts.text(CONTENT)?)?;
    let pages = units(
        body(content.root_element(), DocumentApp::Show)?,
        DocumentApp::Show,
    )
    .collect::<Vec<_>>();
    let styles = parse(parts.text(STYLES)?)?;
    let root = styles.root_element();
    // Reordering can change the starting number inherited from the first page's master.
    let renumber = was.first_number != now.first_number;
    let mut restore = if !renumber && first_number(&pages, root)? != now.first_number {
        Some(
            pages
                .first()
                .and_then(|p| p.attribute((DRAW, "master-page-name")))
                .ok_or(Error::Unrepresentable)?,
        )
    } else {
        None
    };
    if !changed && restore.is_none() {
        return Ok(());
    }
    let automatic = unique(root, OFFICE, "automatic-styles")?.ok_or(Error::Unrepresentable)?;
    let needed = active_layouts(&pages, root)?;
    require(!needed.is_empty())?;
    let mut names = Names::default();
    names.reserve(root);
    let mut layouts = BTreeMap::new();
    for layout in automatic
        .children()
        .filter(|n| n.has_tag_name((STYLE, "page-layout")))
    {
        if let Some(name) = layout.attribute((STYLE, "name")) {
            require(layouts.insert(name, layout).is_none())?;
        }
    }
    let mut notes = NoteLayouts {
        previous: layouts,
        names,
        written: BTreeMap::new(),
        extra: String::new(),
    };
    let mut edits = Edits::default();
    let mut local = Edits::default();
    let size = if before.slide_size() != after.slide_size() {
        Some(after.slide_size().ok_or(Error::Unrepresentable)?)
    } else {
        None
    };
    for (key, masters) in needed {
        let mut copies = BTreeMap::new();
        for master in masters {
            let first = restore.is_some() && master.attribute((STYLE, "name")) == restore;
            if first {
                restore = None;
            }
            let number = (renumber || first).then_some(now.first_number);
            if size.is_some() || number.is_some() {
                let name = match copies.entry(number) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => {
                        let layout = *notes.previous.get(key).ok_or(Error::Unrepresentable)?;
                        let name = notes.names.fresh("pm")?;
                        push(&mut notes.extra, &duplicate(layout, &name, size, number)?)?;
                        entry.insert(name)
                    }
                };
                attribute(master, STYLE, "page-layout-name", name, &mut edits)?;
            }
            if was.notes_size != now.notes_size {
                notes.apply(master, now.notes_size, false, &mut edits)?;
            }
        }
    }
    require(restore.is_none())?;
    if was.notes_size != now.notes_size {
        for page in pages {
            notes.apply(page, now.notes_size, true, &mut local)?;
        }
    }
    if !notes.extra.is_empty() {
        edits.append(automatic, notes.extra)?;
    }
    let out = edits.apply(parts.text(STYLES)?)?;
    let content = local.apply(parts.text(CONTENT)?)?;
    parts.set(STYLES, out)?;
    parts.set(CONTENT, content)
}
