use super::*;
use crate::odf::slides::cm;
use crate::xml::escape;
use eoc_model::SheetBanners;

#[derive(Default)]
pub(in crate::odf::sheet::grid::print) struct Writer {
    layouts: String,
    masters: String,
    next: u32,
}

type Attribute = (&'static str, &'static str, Option<String>);

fn attributes(
    old: Option<&SheetPrintSettings>,
    target: &SheetPrintSettings,
    source: Source<'_, '_>,
    margins: [u64; 4],
    version: &str,
) -> Result<Vec<Attribute>> {
    let mut attrs = Vec::new();
    if old.is_none_or(|s| s.paper != target.paper || s.orientation != target.orientation) {
        let (w, h) = target.page_size();
        let orientation = match target.orientation {
            Orientation::Portrait => "portrait",
            Orientation::Landscape => "landscape",
        };
        attrs.extend([
            (STYLE, "print-orientation", Some(orientation.into())),
            (FO, "page-width", Some(cm(w.into()))),
            (FO, "page-height", Some(cm(h.into()))),
        ]);
    }
    if old.is_none_or(|s| s.margins != target.margins || s.banners != target.banners) {
        attrs.push((FO, "margin", None));
        for (name, margin) in MARGINS.into_iter().zip(margins) {
            attrs.push((FO, name, Some(cm(margin.into()))));
        }
    }
    let printed = |s: &SheetPrintSettings| [s.gridlines, s.headings];
    if old.map_or([false; 2], printed) != printed(target) {
        // The list also names what is printed by default, so a new one must repeat that.
        let present = [source.properties, source.defaults]
            .into_iter()
            .flatten()
            .find_map(|props| props.attribute((STYLE, "print")))
            .unwrap_or("objects charts drawings zero-values");
        let mut list: Vec<_> = present
            .split_ascii_whitespace()
            .filter(|item| !matches!(*item, "grid" | "headers"))
            .collect();
        for (item, on) in ["grid", "headers"].into_iter().zip(printed(target)) {
            if on {
                list.push(item);
            }
        }
        attrs.push((STYLE, "print", Some(list.join(" "))));
    }
    if old.map_or([false; 2], |s| s.centered) != target.centered {
        let value = match target.centered {
            [false, false] => "none",
            [true, false] => "horizontal",
            [false, true] => "vertical",
            [true, true] => "both",
        };
        attrs.push((STYLE, "table-centering", Some(value.into())));
    }
    if old.and_then(|s| s.first_page) != target.first_page {
        let value = target
            .first_page
            .map_or_else(|| "continue".to_owned(), |number| number.to_string());
        attrs.push((STYLE, "first-page-number", Some(value)));
    }
    if old.is_none_or(|s| s.order != target.order) {
        let order = match target.order {
            PrintOrder::DownThenOver => "ttb",
            PrintOrder::OverThenDown => "ltr",
        };
        attrs.push((STYLE, "print-page-order", Some(order.into())));
    }
    if old.is_none_or(|s| scale(s.scale) != scale(target.scale)) {
        let mut values = [None, None, None, None];
        match target.scale {
            PrintScale::Percent(p) => values[0] = Some(format!("{p}%")),
            PrintScale::Pages(n) => values[1] = Some(n.to_string()),
            PrintScale::Fit {
                width: 1,
                height: 1,
            } if version == "1.2" => values[1] = Some("1".into()),
            PrintScale::Fit { width, height } => {
                if version == "1.2" || width == 0 && height == 0 {
                    return Err(Error::Unrepresentable);
                }
                if width != 0 {
                    values[2] = Some(width.to_string());
                }
                if height != 0 {
                    values[3] = Some(height.to_string());
                }
            }
        }
        attrs.extend(
            SCALE
                .into_iter()
                .zip(values)
                .map(|(key, value)| (STYLE, key, value)),
        );
    }
    Ok(attrs)
}

fn fresh(properties: &[Attribute]) -> Result<String> {
    let mut xml = format!(r#"<style:{PROPS} xmlns:style="{STYLE}" xmlns:fo="{FO}""#);
    for (ns, key, value) in properties {
        if let Some(value) = value {
            let prefix = if *ns == STYLE { "style" } else { "fo" };
            append(
                &mut xml,
                &format!(r#" {prefix}:{key}="{}""#, escape(value)?),
            )?;
        }
    }
    xml.push_str("/>");
    Ok(xml)
}

fn copy_style(node: Node<'_, '_>, name: &str) -> Result<Edits> {
    if node
        .descendants()
        .any(|child| child.is_element() && child.attributes().any(|a| a.name() == "id"))
    {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    styles::attr(node, STYLE, "name", Some(name), &mut edits)?;
    if node.has_attribute((STYLE, "display-name")) {
        styles::attr(node, STYLE, "display-name", Some(name), &mut edits)?;
    }
    Ok(edits)
}

fn layout(
    source: Source<'_, '_>,
    name: &str,
    attrs: &[Attribute],
    heights: [Option<u64>; 2],
) -> Result<String> {
    let mut edits = source
        .layout
        .map(|node| copy_style(node, name))
        .transpose()?
        .unwrap_or_default();
    let mut tail = String::new();
    for (footer, height) in [false, true].into_iter().zip(heights) {
        if let Some(height) = height {
            tail.push_str(&banner::resize(source.layout, footer, height, &mut edits)?);
        }
    }
    let Some(node) = source.layout else {
        return Ok(format!(
            r#"<style:{LAYOUT} xmlns:style="{STYLE}" style:name="{name}">{}{tail}</style:{LAYOUT}>"#,
            fresh(attrs)?
        ));
    };
    if let Some(props) = source.properties {
        for (ns, key, value) in attrs {
            styles::attr(props, ns, key, value.as_deref(), &mut edits)?;
        }
    } else if let Some(first) = node.first_element_child() {
        let at = first.range().start;
        edits.replace(at..at, fresh(attrs)?);
    } else {
        tail.insert_str(0, &fresh(attrs)?);
    }
    if !tail.is_empty() {
        edits.append(node, tail)?;
    }
    edits.apply_node(node)
}

/// `banners` replaces every header and footer of the source.
fn master(
    original: Option<Node<'_, '_>>,
    name: &str,
    layout: &str,
    banners: Option<&str>,
) -> Result<String> {
    let Some(node) = original else {
        return Ok(format!(
            r#"<style:{MASTER} xmlns:style="{STYLE}" style:name="{name}" style:page-layout-name="{layout}">{}</style:{MASTER}>"#,
            banners.unwrap_or_default()
        ));
    };
    let mut edits = copy_style(node, name)?;
    if let Some(banners) = banners {
        for old in node.children().filter(|n| {
            n.tag_name().namespace() == Some(STYLE)
                && (n.tag_name().name().starts_with("header")
                    || n.tag_name().name().starts_with("footer"))
        }) {
            edits.replace(old.range(), String::new());
        }
        if let Some(first) = node.first_element_child() {
            let at = first.range().start;
            edits.replace(at..at, banners.to_owned());
        } else {
            edits.append(node, banners.to_owned())?;
        }
    }
    if let Some(next) = node
        .attribute((STYLE, "next-style-name"))
        .filter(|s| !s.is_empty())
    {
        if Some(next) != node.attribute((STYLE, "name")) {
            return Err(Error::Unrepresentable);
        }
        styles::attr(node, STYLE, "next-style-name", Some(name), &mut edits)?;
    }
    styles::attr(node, STYLE, "page-layout-name", Some(layout), &mut edits)?;
    edits.apply_node(node)
}

impl Writer {
    fn names(&mut self, pages: &Pages<'_, '_>) -> Result<(String, String)> {
        loop {
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
            let layout = format!("ecpl{}", self.next);
            let master = format!("ecpm{}", self.next);
            if !pages.layouts.contains_key(layout.as_str())
                && !pages.masters.contains_key(master.as_str())
            {
                return Ok((layout, master));
            }
        }
    }

    pub(in crate::odf::sheet::grid::print) fn add(
        &mut self,
        pages: &Pages<'_, '_>,
        source: Source<'_, '_>,
        old: &SheetPrintSettings,
        target: &SheetPrintSettings,
        version: &str,
    ) -> Result<String> {
        // New assignments must not change the implicit first page style of unrelated tables.
        if pages.first.is_none() && self.masters.is_empty() {
            let (layout_name, master_name) = self.names(pages)?;
            append(
                &mut self.layouts,
                &format!(
                    r#"<style:{LAYOUT} xmlns:style="{STYLE}" style:name="{layout_name}"><style:{PROPS}/></style:{LAYOUT}>"#
                ),
            )?;
            append(
                &mut self.masters,
                &master(None, &master_name, &layout_name, None)?,
            )?;
        }
        let (layout_name, master_name) = self.names(pages)?;
        // The stored text stays unless the text itself changes.
        let text = |banners: &SheetBanners| SheetBanners {
            margins: [0; 2],
            ..banners.clone()
        };
        let changed = !(old.banners.is_empty() && target.banners.is_empty())
            && text(&old.banners) != text(&target.banners);
        let encoded = changed
            .then(|| banner::encode(target, &master_name, version))
            .transpose()?;
        let (margins, heights) = banner::split(source.master, changed, target)?;
        let old_settings = source.properties.map(|_| old);
        let attrs = attributes(old_settings, target, source, margins, version)?;
        append(
            &mut self.layouts,
            &layout(source, &layout_name, &attrs, heights)?,
        )?;
        if let Some(encoded) = &encoded {
            append(&mut self.layouts, &encoded.styles)?;
        }
        append(
            &mut self.masters,
            &master(
                source.master,
                &master_name,
                &layout_name,
                encoded.as_ref().map(|e| e.content.as_str()),
            )?,
        )?;
        Ok(master_name)
    }

    pub(in crate::odf::sheet::grid::print) fn finish(
        self,
        root: Option<Node<'_, '_>>,
        version: &str,
    ) -> Result<Option<String>> {
        if self.layouts.is_empty() {
            return Ok(None);
        }
        let wrap = |group: &str, data: &str| {
            format!(r#"<office:{group} xmlns:office="{OFFICE}">{data}</office:{group}>"#)
        };
        let xml = if let Some(root) = root {
            let mut edits = Edits::default();
            let mut tail = String::new();
            let masters = single(root, OFFICE, "master-styles")?;
            if let Some(group) = single(root, OFFICE, "automatic-styles")? {
                edits.append(group, self.layouts)?;
            } else {
                let auto = wrap("automatic-styles", &self.layouts);
                if let Some(next) = masters {
                    let at = next.range().start;
                    edits.replace(at..at, auto);
                } else {
                    append(&mut tail, &auto)?;
                }
            }
            if let Some(group) = masters {
                edits.append(group, self.masters)?;
            } else {
                append(&mut tail, &wrap("master-styles", &self.masters))?;
            }
            if !tail.is_empty() {
                edits.append(root, tail)?;
            }
            edits.apply(root.document().input_text())?
        } else {
            format!(
                r#"<office:document-styles xmlns:office="{OFFICE}" office:version="{version}">{}{}</office:document-styles>"#,
                wrap("automatic-styles", &self.layouts),
                wrap("master-styles", &self.masters)
            )
        };
        parse(&xml)?;
        Ok(Some(xml))
    }
}
