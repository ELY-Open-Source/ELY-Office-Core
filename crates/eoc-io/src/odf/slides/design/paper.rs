use super::{
    styles::{Scope, Styles},
    *,
};
use crate::odf::SVG;
use eoc_model::{SlidePaper, SlideRect, SlideSize};
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub(super) fn frame(node: Node<'_, '_>) -> Result<Option<SlideRect>> {
    let (Some(w), Some(h)) = (
        node.attribute((SVG, "width")),
        node.attribute((SVG, "height")),
    ) else {
        return Ok(None);
    };
    if node.has_attribute((DRAW, "transform")) || [w, h].iter().any(|v| v.ends_with('%')) {
        return Ok(None);
    }
    let coordinate = |name| -> Result<i64> {
        node.attribute((SVG, name))
            .map(emu)
            .transpose()?
            .unwrap_or(0)
            .try_into()
            .map_err(|_| Error::InvalidXml)
    };
    let width_emu = styles::dimension(w)?;
    let height_emu = styles::dimension(h)?;
    if width_emu == 0 || height_emu == 0 {
        return Ok(None);
    }
    Ok(Some(SlideRect {
        left_emu: coordinate("x")?,
        top_emu: coordinate("y")?,
        width_emu,
        height_emu,
    }))
}

impl Styles<'_, '_> {
    pub(super) fn display(
        &self,
        node: Node<'_, '_>,
        scope: Scope,
        layer: &mut SlideLayer,
    ) -> Result<()> {
        let Some(name) = node.attribute((DRAW, "style-name")) else {
            return Ok(());
        };
        for style in catalog::fallback(self.chain(scope, "drawing-page", name, None))? {
            let Some(p) = style
                .children()
                .find(|n| n.has_tag_name((STYLE, "drawing-page-properties")))
            else {
                continue;
            };
            for (flag, target) in [
                ("display-page-number", &mut layer.show_slide_number),
                ("display-header", &mut layer.show_header),
                ("display-footer", &mut layer.show_footer),
                ("display-date-time", &mut layer.show_date),
                ("background-objects-visible", &mut layer.show_master_shapes),
            ] {
                if let Some(raw) = p.attribute((PRESENTATION, flag)) {
                    *target = Some(styles::flag(raw)?);
                }
            }
        }
        Ok(())
    }
}

const VALUES: [(PlaceholderKind, &str, &str); 3] = [
    (
        PlaceholderKind::Date,
        "date-time-decl",
        "use-date-time-name",
    ),
    (PlaceholderKind::Header, "header-decl", "use-header-name"),
    (PlaceholderKind::Footer, "footer-decl", "use-footer-name"),
];

#[derive(Default)]
struct Sources<'a> {
    sizes: BTreeMap<&'a str, SlideSize>,
    values: BTreeMap<(PlaceholderKind, &'a str), String>,
}

impl<'a> Sources<'a> {
    fn new(body: Node<'a, '_>, sheet: Option<Node<'a, '_>>) -> Result<Self> {
        let mut out = Self::default();
        for node in body.children().filter(Node::is_element) {
            if let Some(&(kind, _, _)) = VALUES
                .iter()
                .find(|(_, tag, _)| node.has_tag_name((PRESENTATION, *tag)))
            {
                let name = node
                    .attribute((PRESENTATION, "name"))
                    .ok_or(Error::InvalidXml)?;
                let text: String = node
                    .descendants()
                    .filter(Node::is_text)
                    .filter_map(|n| n.text())
                    .collect();
                if out.values.insert((kind, name), text).is_some() {
                    return Err(Error::InvalidPackage);
                }
            }
        }
        for style in sheet
            .into_iter()
            .flat_map(|n| n.children())
            .filter(|n| n.has_tag_name((OFFICE, "automatic-styles")))
            .flat_map(|n| n.children())
            .filter(|n| n.has_tag_name((STYLE, "page-layout")))
        {
            let Some(key) = style.attribute((STYLE, "name")) else {
                continue;
            };
            let Some(props) = style
                .children()
                .find(|n| n.has_tag_name((STYLE, "page-layout-properties")))
            else {
                continue;
            };
            if let (Some(w), Some(h)) = (
                props.attribute((FO, "page-width")),
                props.attribute((FO, "page-height")),
            ) {
                let size = SlideSize {
                    width_emu: styles::dimension(w)?,
                    height_emu: styles::dimension(h)?,
                };
                if out.sizes.insert(key, size).is_some() {
                    return Err(Error::InvalidPackage);
                }
            }
        }
        Ok(out)
    }

    fn fields(
        &self,
        node: Node<'_, '_>,
        mut assign: impl FnMut(PlaceholderKind, &str),
    ) -> Result<()> {
        for (kind, _, attr) in VALUES {
            if let Some(name) = node.attribute((PRESENTATION, attr)) {
                let value = self
                    .values
                    .get(&(kind, name))
                    .ok_or(Error::InvalidPackage)?;
                assign(kind, value);
            }
        }
        Ok(())
    }

    fn apply(
        &self,
        layout: &mut SlidePaper,
        styles: &Styles<'_, '_>,
        node: Node<'_, '_>,
        scope: Scope,
    ) -> Result<()> {
        use PlaceholderKind::*;
        if let Some(name) = node.attribute((STYLE, "page-layout-name")) {
            layout.size = Some(*self.sizes.get(name).ok_or(Error::InvalidPackage)?);
        }
        match catalog::fallback(styles.background(node, scope))? {
            Some(SlidePaint::Fill(Fill::Solid([r, g, b, 255]))) => {
                layout.background = Some([r, g, b])
            }
            Some(SlidePaint::None) => layout.background = None,
            _ => {}
        }
        let mut display = SlideLayer::default();
        styles.display(node, scope, &mut display)?;
        for (kind, visibility) in [
            (Header, display.show_header),
            (Footer, display.show_footer),
            (Date, display.show_date),
            (SlideNumber, display.show_slide_number),
        ] {
            if let Some(show) = visibility {
                layout.fields.entry(kind).or_default().visibility = Some(show);
            }
        }
        self.fields(node, |kind, text| {
            layout.fields.entry(kind).or_default().text = Some(text.to_owned())
        })?;
        let handout = node.has_tag_name((STYLE, "handout-master"));
        let mut thumbnails = BTreeMap::new();
        let mut unnumbered = Vec::new();
        for child in node.children().filter(Node::is_element) {
            let kind = if child.has_tag_name((DRAW, "page-thumbnail")) {
                SlideImage
            } else if child.has_tag_name((DRAW, "frame")) {
                match child.attribute((PRESENTATION, "class")) {
                    Some("notes") => Body,
                    Some(role_name) => match role(role_name) {
                        Some(k) if k.kind.is_slide_field() || k.kind == SlideImage => k.kind,
                        _ => continue,
                    },
                    None => continue,
                }
            } else {
                continue;
            };
            let bounds = frame(child)?;
            if handout && kind == SlideImage {
                if let Some(bounds) = bounds {
                    let position = match child.attribute((DRAW, "page-number")) {
                        Some(raw) => raw
                            .trim()
                            .parse::<std::num::NonZeroUsize>()
                            .map_err(|_| Error::InvalidXml)?
                            .get(),
                        None => {
                            unnumbered.push(bounds);
                            continue;
                        }
                    };
                    if thumbnails.insert(position, bounds).is_some() {
                        return Err(Error::InvalidPackage);
                    }
                }
                continue;
            }
            let field = layout.fields.entry(kind).or_default();
            if let Some(bounds) = bounds {
                field.frame = Some(bounds);
            }
            let value = catalog::fallback(styles.frame(child, scope, None))?;
            field.format.overlay(&value.paragraph.format);
        }
        let mut next = 1;
        for bounds in unnumbered {
            while thumbnails.contains_key(&next) {
                next += 1;
            }
            thumbnails.insert(next, bounds);
            next += 1;
        }
        layout.thumbnails.extend(thumbnails.into_values());
        Ok(())
    }
}

pub(super) fn read(
    body: Node<'_, '_>,
    sheet: Option<Node<'_, '_>>,
    styles: &Styles<'_, '_>,
    catalog: &catalog::Catalog<'_, '_>,
    model: &mut Model,
    start: usize,
) -> Result<()> {
    let source = Sources::new(body, sheet)?;
    let mut notes = BTreeMap::new();
    for (&name, master) in &catalog.masters {
        if let Some(node) = master
            .children()
            .find(|n| n.has_tag_name((PRESENTATION, "notes")))
        {
            let mut paper = SlidePaper::default();
            source.apply(&mut paper, styles, node, Scope::Sheet)?;
            notes.insert(name, Arc::new(paper));
        }
    }
    let mut handout = SlidePaper::default();
    if let Some(node) = sheet
        .into_iter()
        .flat_map(|s| s.children())
        .find(|n| n.has_tag_name((OFFICE, "master-styles")))
        .and_then(|n| {
            n.children()
                .find(|s| s.has_tag_name((STYLE, "handout-master")))
        })
    {
        source.apply(&mut handout, styles, node, Scope::Sheet)?;
    }
    let master = |node: Node<'_, '_>| {
        node.attribute((DRAW, "master-page-name"))
            .and_then(|k| notes.get(k))
    };
    let default = units(body, DocumentApp::Show)
        .next()
        .and_then(master)
        .cloned()
        .unwrap_or_default();
    if !model.slides().is_empty() {
        model.set_slide_setup(eoc_model::SlideSetup {
            notes_size: default.size,
            ..model.slide_setup()
        })?;
    }
    model.record_paper_masters((*default).clone(), handout)?;
    for (page, id) in units(body, DocumentApp::Show)
        .skip(start)
        .zip(model.slides().to_vec())
    {
        let mut design = model.page_design(id)?.clone();
        source.fields(page, |kind, text| {
            design
                .layer
                .placeholder_text
                .insert(Placeholder { kind, index: None }, text.to_owned());
        })?;
        if !design.layer.placeholder_text.is_empty() {
            model.set_page_design(id, design)?;
        }
        let mut paper = master(page).cloned().unwrap_or_default();
        if let Some(node) = page
            .children()
            .find(|n| n.has_tag_name((PRESENTATION, "notes")))
        {
            source.apply(Arc::make_mut(&mut paper), styles, node, Scope::Content)?;
        }
        model.record_notes_layout(id, paper)?;
    }
    Ok(())
}

pub(super) fn write_fields(
    page: Node<'_, '_>,
    old: &SlideLayer,
    new: &SlideLayer,
    writer: &mut encode::Writer,
    edits: &mut Edits,
) -> Result<()> {
    if old.placeholder_text == new.placeholder_text {
        return Ok(());
    }
    for key in old
        .placeholder_text
        .keys()
        .chain(new.placeholder_text.keys())
    {
        check(key.index.is_none() && VALUES.iter().any(|(kind, _, _)| *kind == key.kind))?;
    }
    let mut declarations = String::new();
    let mut replacements = Vec::new();
    for (kind, decl, reference) in VALUES {
        let field = Placeholder { kind, index: None };
        let was = old.placeholder_text.get(&field);
        let now = new.placeholder_text.get(&field);
        if was == now {
            continue;
        }
        if let Some(value) = now {
            let fresh = writer.name();
            let source = if kind == PlaceholderKind::Date {
                r#" p:source="fixed""#
            } else {
                ""
            };
            declarations.push_str(&format!(
                r#"<p:{decl} xmlns:p="{PRESENTATION}" p:name="{fresh}"{source}>{}</p:{decl}>"#,
                escape(value)?
            ));
            replacements.push((reference, Some(fresh)));
        } else {
            replacements.push((reference, None));
        }
    }
    if !declarations.is_empty() {
        let parent = page.parent_element().ok_or(Error::Unrepresentable)?;
        let at = units(parent, DocumentApp::Show)
            .next()
            .ok_or(Error::Unrepresentable)?
            .range()
            .start;
        edits.replace(at..at, declarations);
    }
    let changes: Vec<_> = replacements
        .iter()
        .map(|(key, value)| (*key, value.as_deref()))
        .collect();
    properties::attributes(page, PRESENTATION, "eocfield", &changes, edits)
}

fn resize(node: Node<'_, '_>, old: SlideRect, new: SlideRect, edits: &mut Edits) -> Result<()> {
    check(frame(node)? == Some(old))?;
    let x = cm(new.left_emu.into());
    let y = cm(new.top_emu.into());
    let width = cm(new.width_emu.into());
    let height = cm(new.height_emu.into());
    properties::attributes(
        node,
        SVG,
        "eocframe",
        &[
            ("x", Some(&x)),
            ("y", Some(&y)),
            ("width", Some(&width)),
            ("height", Some(&height)),
        ],
        edits,
    )
}

pub(super) fn master_frames(
    catalog: &catalog::Catalog<'_, '_>,
    name: &str,
    old: &SlideLayer,
    new: &SlideLayer,
    edits: &mut Edits,
) -> Result<()> {
    check(
        old.placeholder_text == new.placeholder_text
            && old
                .placeholder_frames
                .keys()
                .eq(new.placeholder_frames.keys()),
    )?;
    for (&key, &before) in &old.placeholder_frames {
        let after = new.placeholder_frames[&key];
        if before != after {
            let node = *catalog
                .frames
                .get(&(name, key))
                .ok_or(Error::Unrepresentable)?;
            resize(node, before, after, edits)?;
        }
    }
    Ok(())
}

pub(super) fn templates(
    root: Node<'_, '_>,
    catalog: &catalog::Catalog<'_, '_>,
    before: &SlideDesign,
    after: &SlideDesign,
    edits: &mut Edits,
) -> Result<()> {
    let mut updates = BTreeMap::new();
    for (key, old) in &before.layouts {
        let new = after.layouts.get(key).ok_or(Error::Unrepresentable)?;
        if old == new {
            continue;
        }
        let mut expected = old.clone();
        expected
            .layer
            .placeholder_frames
            .clone_from(&new.layer.placeholder_frames);
        check(
            &expected == new
                && old
                    .layer
                    .placeholder_frames
                    .keys()
                    .eq(new.layer.placeholder_frames.keys()),
        )?;
        let name = *catalog
            .layouts
            .get(key)
            .filter(|n| !n.is_empty())
            .ok_or(Error::Unrepresentable)?;
        updates.insert(
            name,
            (&old.layer.placeholder_frames, &new.layer.placeholder_frames),
        );
    }
    if updates.is_empty() {
        return Ok(());
    }
    for (key, name) in &catalog.layouts {
        if let Some((_, expected)) = updates.get(name) {
            check(
                after
                    .layouts
                    .get(key)
                    .is_some_and(|l| l.layer.placeholder_frames == **expected),
            )?;
        }
    }
    for node in root
        .children()
        .filter(|n| n.has_tag_name((OFFICE, "styles")))
        .flat_map(|n| n.children())
        .filter(|n| n.has_tag_name((STYLE, "presentation-page-layout")))
    {
        let Some((before, after)) = node
            .attribute((STYLE, "name"))
            .and_then(|n| updates.remove(n))
        else {
            continue;
        };
        for (&key, &old) in before {
            let new = after[&key];
            if old == new {
                continue;
            }
            let mut options = node.children().filter(|n| {
                n.has_tag_name((PRESENTATION, "placeholder"))
                    && n.attribute((PRESENTATION, "object")).and_then(role) == Some(key)
            });
            let slot = options.next().ok_or(Error::Unrepresentable)?;
            check(options.next().is_none())?;
            resize(slot, old, new, edits)?;
        }
    }
    check(updates.is_empty())
}
