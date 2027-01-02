use super::*;

fn raw<'a>(node: Node<'a, '_>) -> &'a str {
    &node.document().input_text()[node.range()]
}

fn child<'a, 'i>(parent: Node<'a, 'i>, name: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut found = parent.children().filter(|n| n.has_tag_name((STYLE, name)));
    let item = found.next();
    check(found.next().is_none())?;
    Ok(item)
}

fn properties(
    original: Node<'_, '_>,
    old: Node<'_, '_>,
    new: Node<'_, '_>,
    edits: &mut Edits,
) -> Result<()> {
    for (ns, prefix) in [
        (STYLE, "style"),
        (FO, "fo"),
        (DRAW, "draw"),
        (TEXT, "text"),
        (PRESENTATION, "presentation"),
    ] {
        let names = old
            .attributes()
            .chain(new.attributes())
            .filter(|a| a.namespace() == Some(ns))
            .map(|a| a.name())
            .collect::<BTreeSet<_>>();
        let mut changes = Vec::new();
        for name in names {
            let before = old.attribute((ns, name));
            let after = new.attribute((ns, name));
            if before != after {
                let reference = match (ns, name) {
                    (FO, "font-family") => Some("font-name"),
                    (STYLE, "font-family-asian") => Some("font-name-asian"),
                    (STYLE, "font-family-complex") => Some("font-name-complex"),
                    _ => None,
                }
                .and_then(|key| original.attribute_node((STYLE, key)));
                if let Some(attr) = reference {
                    edits.replace(attr.range(), String::new());
                }
                if after.is_none()
                    && before.is_some()
                    && reference.is_none()
                    && !original.has_attribute((ns, name))
                {
                    let optional = ns == STYLE
                        && (name.ends_with("-asian")
                            || name.ends_with("-complex")
                            || name == "use-window-font-color"
                            || name == "writing-mode"
                                && original.has_tag_name((STYLE, "paragraph-properties")))
                        || ns == DRAW && name == "textarea-horizontal-align";
                    check(optional)?;
                }
                changes.push((name, after));
            }
        }
        properties::attributes(original, ns, prefix, &changes, edits)?;
    }
    for key in ["columns", "tab-stops"] {
        let previous = child(old, key)?;
        let current = child(new, key)?;
        if previous.map(raw) == current.map(raw) {
            continue;
        }
        let value = child(original, key)?;
        match (value, current) {
            (Some(target), Some(source)) if key == "columns" => {
                properties(
                    target,
                    previous.ok_or(Error::Unrepresentable)?,
                    source,
                    edits,
                )?;
            }
            (Some(target), replacement) => {
                check(target.descendants().filter(Node::is_element).all(|n| {
                    n.tag_name().namespace() == Some(STYLE)
                        && n.attributes()
                            .all(|a| matches!(a.namespace(), Some(FO | STYLE)))
                }))?;
                let xml=replacement.map(|n|format!(r#"<style:tab-stops xmlns:style="{STYLE}" xmlns:fo="{FO}">{}</style:tab-stops>"#,
                    n.children().filter(Node::is_element).map(raw).collect::<String>())).unwrap_or_default();
                edits.replace(target.range(), xml);
            }
            (None, Some(target)) => {
                let xml = if key == "columns" {
                    raw(target).to_owned()
                } else {
                    format!(
                        r#"<style:tab-stops xmlns:style="{STYLE}" xmlns:fo="{FO}">{}</style:tab-stops>"#,
                        target
                            .children()
                            .filter(Node::is_element)
                            .map(raw)
                            .collect::<String>()
                    )
                };
                edits.append(original, xml)?;
            }
            (None, None) => return Err(Error::Unrepresentable),
        }
    }
    Ok(())
}

fn patch(style: Node<'_, '_>, old: &str, new: &str, edits: &mut Edits) -> Result<()> {
    let before = format!("<s>{old}</s>");
    let after = format!("<s>{new}</s>");
    let previous = parse(&before)?;
    let current = parse(&after)?;
    let mut tail = String::new();
    for next in current.root_element().children().filter(Node::is_element) {
        let key = next.tag_name().name();
        let before = child(previous.root_element(), key)?.ok_or(Error::Unrepresentable)?;
        let source = child(style, key)?;
        if let Some(node) = source {
            if !tail.is_empty() {
                let at = node.range().start;
                edits.replace(at..at, std::mem::take(&mut tail));
            }
            if raw(before) != raw(next) {
                properties(node, before, next, edits)?;
            }
        } else if raw(before) != raw(next) {
            check(next.attributes().len() != 0 || next.first_element_child().is_some())?;
            tail.push_str(raw(next));
        }
    }
    if !tail.is_empty() {
        edits.append(style, tail)?;
    }
    Ok(())
}

pub(super) struct Binding<'a, 'i> {
    pub(super) scope: styles::Scope,
    pub(super) frame: Node<'a, 'i>,
    pub(super) old: String,
    pub(super) new: String,
    pub(super) background: bool,
}

impl Binding<'_, '_> {
    pub(super) fn write(
        &self,
        styles: &styles::Styles<'_, '_>,
        writer: &mut encode::Writer,
        edits: &mut Edits,
    ) -> Result<()> {
        use styles::Scope;
        let (kind, ns, value) = if self.background {
            (
                "drawing-page",
                DRAW,
                self.frame.attribute((DRAW, "style-name")),
            )
        } else {
            styles::family(self.frame)
        };
        let source = value
            .map(|name| styles.find(self.scope, kind, name))
            .transpose()
            .map_err(|_| Error::Unrepresentable)?;
        if self.scope == Scope::Sheet
            && !self.background
            && let Some(style) = source
        {
            check(
                style.document().input_text().as_ptr()
                    == self.frame.document().input_text().as_ptr(),
            )?;
            return patch(style, &self.old, &self.new, edits);
        }
        let name = writer.name();
        let xml = if let Some(style) = source.filter(|n| {
            n.parent_element()
                .is_some_and(|p| p.has_tag_name((OFFICE, "automatic-styles")))
        }) {
            check(!style.descendants().filter(Node::is_element).any(|n| {
                n.attributes()
                    .any(|a| matches!(a.name(), "id" | "display-name"))
            }))?;
            let mut local = Edits::default();
            properties::attributes(style, STYLE, "style", &[("name", Some(&name))], &mut local)?;
            patch(style, &self.old, &self.new, &mut local)?;
            local.apply_node(style)?
        } else {
            let mut xml = format!(
                r#"<style:style xmlns:style="{STYLE}" style:name="{name}" style:family="{kind}""#
            );
            if let Some(raw) = value {
                xml.push_str(&format!(r#" style:parent-style-name="{}""#, escape(raw)?));
            }
            xml.push_str("/>");
            let empty = parse(&xml)?;
            let mut local = Edits::default();
            patch(empty.root_element(), &self.old, &self.new, &mut local)?;
            local.apply(&xml)?
        };
        properties::attributes(
            self.frame,
            ns,
            "eocdesign",
            &[("style-name", Some(&name))],
            edits,
        )?;
        match self.scope {
            Scope::Content => writer.automatic.push_str(&xml),
            Scope::Sheet => writer.page_styles.push_str(&xml),
            Scope::Common => return Err(Error::Unrepresentable),
        }
        Ok(())
    }
}
