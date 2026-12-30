use super::*;
use properties::{Selected, Styles, attributes};

type AliasKey = (StyleKind, Option<usize>, Option<String>);

struct Aliases<'a, 'i, 'm> {
    catalog: &'m Catalog<'a, 'i>,
    before: &'m Model,
    after: &'m Model,
    styles: Styles<'a, 'i>,
    aliases: BTreeMap<AliasKey, String>,
    remaining: usize,
}

impl Aliases<'_, '_, '_> {
    fn alias(
        &mut self,
        kind: StyleKind,
        node: Option<Node<'_, '_>>,
        style: Option<StyleId>,
    ) -> Result<Option<String>> {
        let desired = style
            .map(|id| raw_name(self.catalog, self.after, id, kind))
            .transpose()?;
        let local = self.catalog.automatic.get(&kind);
        let source = node.and_then(|n| n.attribute((TEXT, "style-name")));
        let base = source
            .and_then(|s| local.and_then(|m| m.get(s)))
            .map(|n| n.ok_or(Error::Unrepresentable))
            .transpose()?;
        if let Some(source) = source
            && base.is_none()
            && self.catalog.key(kind, source).is_none()
        {
            return Err(Error::Unrepresentable);
        }
        if base.is_none()
            && !desired.is_some_and(|name| local.is_some_and(|m| m.contains_key(name)))
        {
            return Ok(desired.map(str::to_owned));
        }
        let key = (
            kind,
            base.map(|n| n.range().start),
            desired.map(str::to_owned),
        );
        if let Some(name) = self.aliases.get(&key) {
            return Ok(Some(name.clone()));
        }
        let name = loop {
            let candidate = self.styles.name();
            if self.after.style_by_key(&candidate).is_none() {
                break candidate;
            }
        };
        let definition = if let Some(base) = base {
            if base.descendants().filter(Node::is_element).any(|n| {
                n.tag_name().namespace() != Some(STYLE)
                    || n.attributes()
                        .any(|a| matches!(a.name(), "id" | "href" | "display-name"))
            }) {
                return Err(Error::Unrepresentable);
            }
            let mut edits = Edits::default();
            attributes(
                base,
                STYLE,
                "style",
                &[("name", Some(&name)), ("parent-style-name", desired)],
                &mut edits,
            )?;
            edits.apply_node(base)?
        } else {
            let parent = xml::escape(desired.ok_or(Error::Unrepresentable)?)?;
            format!(
                r#"<style:style xmlns:style="{STYLE}" style:name="{name}" style:family="{}" style:parent-style-name="{parent}"/>"#,
                family(kind)
            )
        };
        self.styles.add(&definition)?;
        self.aliases.insert(key, name.clone());
        Ok(Some(name))
    }

    fn assign(
        &mut self,
        node: Node<'_, '_>,
        kind: StyleKind,
        desired: Option<StyleId>,
        edits: &mut Edits,
    ) -> Result<()> {
        if node.has_attribute((TEXT, "class-names"))
            || node.has_attribute((TEXT, "cond-style-name"))
        {
            return Err(Error::Unrepresentable);
        }
        let alias = self.alias(kind, Some(node), desired)?;
        attributes(
            node,
            TEXT,
            "text",
            &[("style-name", alias.as_deref())],
            edits,
        )
    }

    fn characters(
        &mut self,
        p: Node<'_, '_>,
        text: &str,
        current: &[CharacterStyle],
        desired: &[CharacterStyle],
        edits: &mut Edits,
    ) -> Result<()> {
        let mut clear = BTreeMap::new();
        let mut retained = Vec::new();
        text::decode(p, text.len(), |node, _, _, bytes| {
            let start = bytes.start;
            let end = bytes.end.min(text.len());
            if start >= end {
                return Ok(());
            }
            let index = current.partition_point(|span| span.bytes.end <= start);
            let Some(old) = current.get(index).filter(|span| span.bytes.start <= start) else {
                return Ok(());
            };
            let index = desired.partition_point(|span| span.bytes.end <= start);
            if desired.get(index).is_some_and(|span| {
                span.style == old.style && span.bytes.start <= start && span.bytes.end >= end
            }) {
                return Ok(());
            }
            for ancestor in node.ancestors().skip(1).take_while(|n| *n != p) {
                if self
                    .catalog
                    .reference(ancestor, StyleKind::Character)
                    .is_some()
                {
                    if !ancestor.has_tag_name((TEXT, "span")) {
                        return Err(Error::Unrepresentable);
                    }
                    clear.insert(ancestor.range().start, ancestor);
                }
            }
            Ok(())
        })?;
        for &node in clear.values() {
            self.assign(node, StyleKind::Character, None, edits)?;
        }
        text::decode(p, text.len(), |node, _, _, bytes| {
            let range = bytes.start..bytes.end.min(text.len());
            if range.is_empty() {
                return Ok(());
            }
            let first = desired.partition_point(|span| span.bytes.end <= range.start);
            let last = desired.partition_point(|span| span.bytes.start < range.end);
            let existing = node
                .ancestors()
                .skip(1)
                .take_while(|n| *n != p)
                .filter(|n| !clear.contains_key(&n.range().start))
                .find_map(|n| self.catalog.reference(n, StyleKind::Character))
                .and_then(|s| self.before.style_by_key(s));
            for span in &desired[first..last] {
                if existing != Some(span.style) {
                    let name = self
                        .alias(StyleKind::Character, None, Some(span.style))?
                        .ok_or(Error::Unrepresentable)?;
                    let bytes = range.start.max(span.bytes.start)..range.end.min(span.bytes.end);
                    self.remaining = self
                        .remaining
                        .checked_sub(size_of::<Selected>() + name.len())
                        .ok_or(Error::Limit)?;
                    retained.try_reserve(1).map_err(|_| Error::Limit)?;
                    retained.push(Selected { bytes, name });
                }
            }
            Ok(())
        })?;
        properties::wrap(p, text, &retained, &mut self.remaining, edits)
    }
}

pub(super) fn patch<'a, 'i>(
    root: Node<'a, 'i>,
    sheet: Node<'a, 'i>,
    catalog: &Catalog<'a, 'i>,
    before: &Model,
    after: &Model,
    ids: &[(usize, ObjectId)],
) -> Result<String> {
    let body = odf::body(root, DocumentApp::Doc)?;
    let restricted = runs::restricted(body);
    let mut targets = ids.iter().copied().peekable();
    let mut aliases = Aliases {
        before,
        after,
        catalog,
        styles: Styles::new(root, Some(sheet))?,
        aliases: BTreeMap::new(),
        remaining: MAX_EXPANDED_BYTES,
    };
    let mut edits = Edits::default();
    for (index, p) in units(body).enumerate() {
        let Some((_, id)) = targets.next_if(|(i, _)| *i == index) else {
            continue;
        };
        let style = catalog
            .reference(p, StyleKind::Paragraph)
            .and_then(|key| before.style_by_key(key));
        let desired = after.object_style(id)?;
        let value = paragraph(after, id)?;
        let current = catalog.characters(p, value, before, &mut aliases.remaining)?;
        let spans = &after.paragraph_properties(id)?.characters;
        if style == desired && &current == spans {
            continue;
        }
        if protected(p)? || runs::intersects(&restricted, p) {
            return Err(Error::Unrepresentable);
        }
        if style != desired {
            aliases.assign(p, StyleKind::Paragraph, desired, &mut edits)?;
        }
        if &current != spans {
            aliases.characters(p, value, &current, spans, &mut edits)?;
        }
    }
    if targets.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    aliases.styles.finish(&mut edits)?;
    edits.apply(root.document().input_text())
}
