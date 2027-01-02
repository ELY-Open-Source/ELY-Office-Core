use super::*;
use super::{
    catalog::Catalog,
    encode::Writer,
    patch::Binding,
    styles::{Scope, Styles},
};
use eoc_model::{Drawing, Object, Shape, SlideId};

fn automatic(root: Node<'_, '_>, value: String, edits: &mut Edits) -> Result<()> {
    if value.is_empty() {
        return Ok(());
    }
    if let Some(styles) = root
        .children()
        .find(|n| n.has_tag_name((OFFICE, "automatic-styles")))
    {
        edits.append(styles, value)
    } else {
        let data = format!(
            r#"<office:automatic-styles xmlns:office="{OFFICE}">{value}</office:automatic-styles>"#
        );
        if let Some(next) = root
            .children()
            .find(|n| n.has_tag_name((OFFICE, "master-styles")) || n.has_tag_name((OFFICE, "body")))
        {
            let at = next.range().start;
            edits.replace(at..at, data);
            Ok(())
        } else {
            edits.append(root, data)
        }
    }
}

fn source(before: &Model, after: &Model, id: ObjectId) -> Option<ObjectId> {
    if before.object(id).is_ok() {
        Some(id)
    } else {
        after
            .copy_source(id)
            .filter(|&old| before.object(old).is_ok())
    }
}

fn previous<'a>(before: &'a Model, after: &Model, id: SlideId) -> Option<&'a PageDesign> {
    before
        .page_design(id)
        .ok()
        .or_else(|| before.page_design(after.slide_source(id)?).ok())
}

fn changed(before: &Model, after: &Model) -> Result<bool> {
    if before.slide_design() != after.slide_design() {
        return Ok(true);
    }
    for &slide in after.slides() {
        if previous(before, after, slide).cloned().unwrap_or_default()
            != *after.page_design(slide)?
        {
            return Ok(true);
        }
    }
    for &id in after.order() {
        let Some(old) = source(before, after, id) else {
            if after.box_design(id)?.is_some() || !after.text_formats(id)?.is_empty() {
                return Ok(true);
            }
            continue;
        };
        if before.box_design(old)? != after.box_design(id)?
            || before.text_formats(old)? != after.text_formats(id)?
        {
            return Ok(true);
        }
        if let Ok((_, value)) = crate::textbox(after, id)
            && let Ok((_, original)) = crate::textbox(before, old)
            && value != original
            && (before.box_design(old)?.is_some()
                || !before.text_formats(old)?.is_empty()
                || original.contains('\n')
                || value.contains('\n'))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

struct Changes<'a, 'i> {
    styles: Styles<'a, 'i>,
    catalog: Catalog<'a, 'i>,
    writer: Writer,
    content: Edits,
    sheet: Edits,
}

impl Changes<'_, '_> {
    fn background(
        &mut self,
        node: Node<'_, '_>,
        scope: Scope,
        old: &SlideLayer,
        new: &SlideLayer,
    ) -> Result<()> {
        check(
            old.show_master_placeholder_animations == new.show_master_placeholder_animations
                && old.color_map == new.color_map
                && old.theme_override == new.theme_override
                && old.theme_fonts == new.theme_fonts
                && old.placeholder_hidden == new.placeholder_hidden,
        )?;
        let prev = encode::background(old)?;
        let mut next = encode::background(new)?;
        if prev != next {
            if scope == Scope::Content && old.background != new.background {
                // PowerPoint shows the background of the master as long as that counts as visible.
                let visible = new.background.is_none();
                let attribute = format!(r#" presentation:background-visible="{visible}""#);
                next.insert_str(next.len() - "/>".len(), &attribute);
            }
            let source = self
                .styles
                .background(node, scope)
                .map_err(|_| Error::Unrepresentable)?;
            check(source == old.background)?;
            let edits = if scope == Scope::Sheet {
                &mut self.sheet
            } else {
                &mut self.content
            };
            Binding {
                scope,
                frame: node,
                old: prev,
                new: next,
                background: true,
            }
            .write(&self.styles, &mut self.writer, edits)?;
        }
        Ok(())
    }

    fn masters(
        &mut self,
        before: &SlideDesign,
        after: &SlideDesign,
        root: Node<'_, '_>,
    ) -> Result<()> {
        check(
            before.themes == after.themes
                && before.defaults == after.defaults
                && before
                    .masters
                    .keys()
                    .all(|key| after.masters.contains_key(key)),
        )?;
        paper::templates(root, &self.catalog, before, after, &mut self.sheet)?;
        for (name, layout) in &after.layouts {
            if !before.layouts.contains_key(name) {
                check(layout.master == *name && layout.layer == SlideLayer::default())?;
            }
        }
        let mut added = String::new();
        for (name, new) in &after.masters {
            let Some(old) = before.masters.get(name) else {
                check(
                    new.theme.is_none()
                        && new.layer
                            == SlideLayer {
                                background: new.layer.background.clone(),
                                show_date: new.layer.show_date,
                                show_header: new.layer.show_header,
                                show_footer: new.layer.show_footer,
                                show_slide_number: new.layer.show_slide_number,
                                show_master_shapes: new.layer.show_master_shapes,
                                ..SlideLayer::default()
                            },
                )?;
                let reference = self
                    .catalog
                    .masters
                    .values()
                    .find_map(|n| n.attribute((STYLE, "page-layout-name")))
                    .ok_or(Error::Unrepresentable)?;
                let mut attrs = String::new();
                if encode::background(&new.layer)? != encode::background(&SlideLayer::default())? {
                    let style = self.writer.name();
                    let body = encode::background(&new.layer)?;
                    self.writer.page_styles.push_str(&format!(
                        r#"<style:style xmlns:style="{STYLE}" style:name="{style}" style:family="drawing-page">{body}</style:style>"#
                    ));
                    attrs = format!(r#" draw:style-name="{style}""#);
                }
                added.push_str(&format!(
                    r#"<style:master-page xmlns:style="{STYLE}" xmlns:draw="{DRAW}" style:name="{}" style:page-layout-name="{}"{attrs}/>"#,
                    escape(name)?,escape(reference)?
                ));
                continue;
            };
            if old == new {
                continue;
            }
            let node = *self
                .catalog
                .masters
                .get(name.as_str())
                .ok_or(Error::Unrepresentable)?;
            check(
                old.theme == new.theme
                    && old.layer.text == new.layer.text
                    && old
                        .layer
                        .placeholders
                        .keys()
                        .eq(new.layer.placeholders.keys()),
            )?;
            paper::master_frames(&self.catalog, name, &old.layer, &new.layer, &mut self.sheet)?;
            self.background(node, Scope::Sheet, &old.layer, &new.layer)?;
            for (role, props) in &new.layer.placeholders {
                let source = &old.layer.placeholders[role];
                if source == props {
                    continue;
                }
                let frame = *self
                    .catalog
                    .frames
                    .get(&(name.as_str(), *role))
                    .ok_or(Error::Unrepresentable)?;
                let binding = styles::family(frame);
                if binding.2.is_some() {
                    check(
                        self.catalog
                            .frames
                            .values()
                            .filter(|f| styles::family(**f) == binding)
                            .count()
                            == 1,
                    )?;
                }
                check(
                    self.styles
                        .frame(frame, Scope::Sheet, None)
                        .is_ok_and(|v| v == *source),
                )?;
                Binding {
                    scope: Scope::Sheet,
                    frame,
                    old: encode::frame(source)?,
                    new: encode::frame(props)?,
                    background: false,
                }
                .write(&self.styles, &mut self.writer, &mut self.sheet)?;
            }
        }
        if !added.is_empty() {
            let target = root
                .children()
                .find(|n| n.has_tag_name((OFFICE, "master-styles")))
                .ok_or(Error::Unrepresentable)?;
            self.sheet.append(target, added)?;
        }
        Ok(())
    }

    fn page(
        &mut self,
        node: Node<'_, '_>,
        old: Option<&PageDesign>,
        new: &PageDesign,
        design: &SlideDesign,
    ) -> Result<()> {
        let default = PageDesign::default();
        let old = old.unwrap_or(&default);
        check(
            old.defaults == new.defaults
                && old.layer.placeholder_frames == new.layer.placeholder_frames
                && old.layer.placeholders == new.layer.placeholders
                && old.layer.text == new.layer.text,
        )?;
        if old.layout != new.layout {
            let id = new.layout.as_ref().ok_or(Error::Unrepresentable)?;
            let layout = design.layouts.get(id).ok_or(Error::Unrepresentable)?;
            let raw = self
                .catalog
                .layouts
                .get(id)
                .copied()
                .filter(|s| !s.is_empty());
            properties::attributes(
                node,
                DRAW,
                "draw",
                &[("master-page-name", Some(&layout.master))],
                &mut self.content,
            )?;
            properties::attributes(
                node,
                PRESENTATION,
                "presentation",
                &[("presentation-page-layout-name", raw)],
                &mut self.content,
            )?;
        }
        paper::write_fields(
            node,
            &old.layer,
            &new.layer,
            &mut self.writer,
            &mut self.content,
        )?;
        self.background(node, Scope::Content, &old.layer, &new.layer)
    }

    fn frame(
        &mut self,
        frame: Node<'_, '_>,
        before: &Model,
        after: &Model,
        id: ObjectId,
    ) -> Result<()> {
        let origin = source(before, after, id);
        let empty = BoxDesign::default();
        let old = origin
            .map(|k| before.box_design(k))
            .transpose()?
            .flatten()
            .unwrap_or(&empty);
        let new = after.box_design(id)?.unwrap_or(&empty);
        let prompt = matches!(
            frame.attribute((PRESENTATION, "placeholder")),
            Some("true" | "1")
        );
        if prompt != new.edit_prompt {
            check(new.placeholder.is_some() || !new.edit_prompt)?;
            let value = if new.edit_prompt { "true" } else { "false" };
            properties::attributes(
                frame,
                PRESENTATION,
                "eocprompt",
                &[("placeholder", Some(value))],
                &mut self.content,
            )?;
        }
        if old.inherit_frame != new.inherit_frame {
            check(new.placeholder.is_some() || !new.inherit_frame)?;
            let value = if new.inherit_frame { "false" } else { "true" };
            properties::attributes(
                frame,
                PRESENTATION,
                "eocbounds",
                &[("user-transformed", Some(value))],
                &mut self.content,
            )?;
        }
        if old.placeholder != new.placeholder {
            check(
                frame.attribute((PRESENTATION, "class")).is_none() || placeholder(frame).is_some(),
            )?;
            properties::attributes(
                frame,
                PRESENTATION,
                "presentation",
                &[("class", new.placeholder.map(encode::role_name).transpose()?)],
                &mut self.content,
            )?;
        }
        if old.properties != new.properties {
            Binding {
                scope: Scope::Content,
                frame,
                old: encode::frame(&old.properties)?,
                new: encode::frame(&new.properties)?,
                background: false,
            }
            .write(&self.styles, &mut self.writer, &mut self.content)?;
        }
        let runs = origin
            .map(|k| before.text_formats(k))
            .transpose()?
            .unwrap_or_default();
        let original = origin
            .map(|k| crate::textbox(before, k).map(|v| v.1))
            .transpose()?;
        let text = crate::textbox(after, id)?.1;
        let changed = old.paragraphs != new.paragraphs
            || old.soft_breaks != new.soft_breaks
            || old.theme_runs != new.theme_runs
            || runs != after.text_formats(id)?;
        if changed
            || original != Some(text)
                && (!new.paragraphs.is_empty()
                    || !runs.is_empty()
                    || text.contains('\n')
                    || original.is_some_and(|s| s.contains('\n')))
        {
            let container = text_box(frame).ok_or(Error::Unrepresentable)?;
            if self.styles.retained(container)? {
                // The existing single-run editor preserves the original style, font references and wrappers.
                let same_run = match (runs, after.text_formats(id)?) {
                    ([], []) => true,
                    ([a], [b]) => {
                        a.format == b.format
                            && a.bytes == (0..original.unwrap_or_default().len())
                            && b.bytes == (0..text.len())
                    }
                    _ => false,
                };
                let same_faces = match (old.theme_runs.as_slice(), new.theme_runs.as_slice()) {
                    ([a], [b])
                        if a.bytes == (0..original.unwrap_or_default().len())
                            && b.bytes == (0..text.len()) =>
                    {
                        a.font == b.font
                            && a.color == b.color
                            && a.east_asian == b.east_asian
                            && a.complex == b.complex
                    }
                    (a, b) => a == b,
                };
                check(
                    same_run
                        && old.paragraphs == new.paragraphs
                        && old.soft_breaks == new.soft_breaks
                        && new.soft_breaks.len() == text.matches('\n').count()
                        && same_faces,
                )?;
                return Ok(());
            }
            check(editable(container))?;
            let anchors = super::super::animation::anchored_paragraphs(container)?;
            self.content.set_inner(
                container,
                self.writer.body(after, id, new, anchors.as_deref())?,
            )?;
        }
        Ok(())
    }
}

fn check_overflow(model: &Model) -> Result<()> {
    let design = model.slide_design();
    let clips = |p: &BoxProperties| {
        p.vertical_overflow == Some(BoxOverflow::Clip) || p.clip_horizontal == Some(true)
    };
    let shows = |p: &BoxProperties| {
        p.vertical_overflow == Some(BoxOverflow::Visible) || p.clip_horizontal == Some(false)
    };
    let shared = [&design.defaults]
        .into_iter()
        .chain(design.masters.values().map(|m| &m.layer))
        .chain(design.layouts.values().map(|l| &l.layer))
        .flat_map(|layer| layer.placeholders.values().chain([&layer.text]))
        .collect::<Vec<_>>();
    if shared.iter().any(|p| clips(p)) {
        check(!shared.iter().any(|p| shows(p)))?;
        for &id in model.order() {
            check(!model.box_design(id)?.is_some_and(|d| shows(&d.properties)))?;
        }
    }
    Ok(())
}

fn render(out: &Parts, before: &Model, after: &Model) -> Result<(String, Option<String>)> {
    let source = out.text(CONTENT)?;
    let document = parse(source)?;
    let root = document.root_element();
    let body = odf::body(root, DocumentApp::Show)?;
    let sheet = out
        .contains(STYLES)
        .then(|| parse(out.text(STYLES)?))
        .transpose()?;
    let external = sheet.as_ref().map(|d| d.root_element());
    let styles = Styles::new(root, external);
    let catalog = Catalog::read(body, external, &styles)?;
    let mut changes = Changes {
        styles,
        catalog,
        writer: Writer::new(root, external),
        content: Edits::default(),
        sheet: Edits::default(),
    };
    if before.slide_design() != after.slide_design() {
        changes.masters(
            before.slide_design(),
            after.slide_design(),
            external.ok_or(Error::Unrepresentable)?,
        )?;
    }
    let mut reader = odf::picture::Reader::new(out, root, external)?;
    let mut remaining = MAX_EXPANDED_BYTES;
    let pages = after.page_objects()?;
    let mut nodes = units(body, DocumentApp::Show);
    for &slide in after.slides() {
        let node = nodes.next().ok_or(Error::Unrepresentable)?;
        changes.page(
            node,
            previous(before, after, slide),
            after.page_design(slide)?,
            after.slide_design(),
        )?;
        let Some(objects) = pages.get(&slide) else {
            continue;
        };
        let ids = objects::layer_ids(after, objects)?;
        let mut ids = ids.into_iter().filter(|&id| {
            matches!(
                after.object(id),
                Ok(Object::Drawing(Drawing {
                    shape: Shape::TextBox(_),
                    ..
                }))
            )
        });
        let items = objects::Items::collect(node, out, |f| reader.read(f, &mut remaining))?;
        for item in items
            .entries
            .into_iter()
            .filter(|i| i.kind == objects::Kind::Text)
        {
            changes.frame(
                item.frame,
                before,
                after,
                ids.next().ok_or(Error::Unrepresentable)?,
            )?;
        }
        check(ids.next().is_none())?;
    }
    check(nodes.next().is_none())?;
    automatic(root, changes.writer.automatic, &mut changes.content)?;
    let content = changes.content.apply(source)?;
    let modified = if let Some(sheet) = external {
        automatic(sheet, changes.writer.page_styles, &mut changes.sheet)?;
        Some(changes.sheet.apply(out.text(STYLES)?)?)
    } else {
        None
    };
    Ok((content, modified))
}

pub(crate) fn write(_parts: &Parts, out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    if !changed(before, after)? {
        return Ok(());
    }
    check_overflow(after)?;
    let (content, modified) = render(out, before, after)?;
    if let Some(xml) = modified
        && xml != out.text(STYLES)?
    {
        out.set(STYLES, xml)?;
    }
    if content != out.text(CONTENT)? {
        out.set(CONTENT, content)?;
    }
    Ok(())
}
