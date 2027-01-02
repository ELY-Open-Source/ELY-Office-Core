use super::*;
use eoc_model::NumberFormat;

const OF: &str = "urn:oasis:names:tc:opendocument:xmlns:of:1.2";
const WRITER: &str = "http://openoffice.org/2004/writer";

const NUMBERS: [(NumberFormat, &str, &str); 5] = [
    (NumberFormat::Decimal, "1", "Arabic"),
    (NumberFormat::UpperRoman, "I", "ROMAN"),
    (NumberFormat::LowerRoman, "i", "roman"),
    (NumberFormat::UpperLetter, "A", "ALPHABETIC"),
    (NumberFormat::LowerLetter, "a", "alphabetic"),
];

// Repeated letters (AA, BB) use false in ODF 1.2 §19.501 and 1.3 §19.505, true in 1.4 §19.505.
pub(in crate::odf::word) fn synchronized(version: &str) -> bool {
    version == "1.4"
}

pub(super) fn number(field: &BodyField) -> Option<NumberFormat> {
    field.number_format().or_else(|| {
        matches!(field.code(), Some(FieldCode::Sequence { .. })).then_some(NumberFormat::Decimal)
    })
}

pub(in crate::odf::word) fn read_number(
    node: Node<'_, '_>,
    instruction: &mut String,
) -> Result<()> {
    let format = node.attribute((STYLE, "num-format"));
    if let Some(sync) = node.attribute((STYLE, "num-letter-sync")) {
        let value = match sync {
            "1" | "true" => true,
            "0" | "false" => false,
            _ => return Err(Error::Unsupported),
        };
        let version = node
            .document()
            .root_element()
            .attribute((OFFICE, "version"))
            .ok_or(Error::Unsupported)?;
        if !matches!(format, Some("a" | "A")) || value != synchronized(version) {
            return Err(Error::Unsupported);
        }
    }
    let Some(format) = format else { return Ok(()) };
    let (_, _, name) = NUMBERS
        .iter()
        .find(|(_, odf, _)| *odf == format)
        .ok_or(Error::Unsupported)?;
    if format != "1" || !node.has_tag_name((TEXT, "sequence")) {
        instruction.push_str(r" \* ");
        instruction.push_str(name);
    }
    Ok(())
}

fn encoding(field: &BodyField, node: Node<'_, '_>) -> Result<Option<(&'static str, Option<bool>)>> {
    let version = node
        .document()
        .root_element()
        .attribute((OFFICE, "version"))
        .ok_or(Error::Unrepresentable)?;
    encoding_for_version(field, version)
}

pub(in crate::odf::word) fn encoding_for_version(
    field: &BodyField,
    version: &str,
) -> Result<Option<(&'static str, Option<bool>)>> {
    let Some(number) = number(field) else {
        return Ok(None);
    };
    if !matches!(
        field.code(),
        Some(FieldCode::Page | FieldCode::NumPages | FieldCode::Sequence { .. })
    ) {
        return Err(Error::Unrepresentable);
    }
    let (_, format, _) = NUMBERS
        .into_iter()
        .find(|(v, _, _)| *v == number)
        .ok_or(Error::Unrepresentable)?;
    Ok(Some((
        format,
        matches!(format, "a" | "A").then(|| synchronized(version)),
    )))
}

/// Whether ODT has a field for this one and its displayed text.
pub(crate) fn holds(field: &BodyField, text: &str, version: &str) -> bool {
    let known = match field.code() {
        Some(
            FieldCode::Page
            | FieldCode::NumPages
            | FieldCode::Reference(_)
            | FieldCode::PageReference(_),
        ) => true,
        Some(FieldCode::Sequence { action, .. }) => !matches!(action, SequenceAction::RestartAt(_)),
        _ => false,
    };
    known
        && !field.locked
        && !field.dirty
        && !text.contains(['\t', '\n', '\r'])
        && encoding_for_version(field, version).is_ok()
}

pub(super) fn patch(
    node: Node<'_, '_>,
    before: &BodyField,
    after: &BodyField,
    old: Option<&str>,
    value: &str,
    edits: &mut Edits,
) -> Result<()> {
    if after.dirty || after.locked {
        return Err(Error::Unrepresentable);
    }
    if number(before) != number(after) {
        let (format, sync) = match encoding(after, node)? {
            Some((format, sync)) => (Some(format), sync.map(|v| if v { "true" } else { "false" })),
            None => (None, None),
        };
        crate::odf::word::properties::attributes(
            node,
            STYLE,
            "style",
            &[("num-format", format), ("num-letter-sync", sync)],
            edits,
        )?;
    }
    if old != Some(value) {
        if value.contains(['\n', '\r', '\t']) {
            return Err(Error::Unrepresentable);
        }
        edits.set_inner(node, escape(value)?)?;
    }
    Ok(())
}

fn sequence(node: Node<'_, '_>) -> Result<String> {
    attributes(
        node,
        &[
            (TEXT, "name"),
            (TEXT, "formula"),
            (TEXT, "ref-name"),
            (STYLE, "num-format"),
            (STYLE, "num-letter-sync"),
        ],
    )?;
    let name = key(node, (TEXT, "name"))?;
    if name.chars().count() > 40 {
        return Err(Error::Unsupported);
    }
    let formula = key(node, (TEXT, "formula"))?.trim();
    let expr = if let Some((prefix, rest)) = formula.split_once(':') {
        let ns = node.lookup_namespace_uri(Some(prefix));
        if !matches!(ns, Some(OF | WRITER)) {
            return Err(Error::Unsupported);
        }
        rest.trim()
    } else {
        formula
    };
    let expr = expr.strip_prefix('=').unwrap_or(expr).trim();
    let next = expr
        .strip_prefix(name)
        .and_then(|s| s.trim_start().strip_prefix('+'))
        .is_some_and(|n| n.trim() == "1");
    let instruction = if next {
        format!("SEQ {name}")
    } else if expr == name {
        format!(r"SEQ {name} \c")
    } else if let Ok(n) = expr.parse::<u32>() {
        format!(r"SEQ {name} \r {n}")
    } else {
        return Err(Error::Unsupported);
    };
    let body = node
        .ancestors()
        .find(|n| n.has_tag_name((OFFICE, "text")))
        .ok_or(Error::Unsupported)?;
    let group = body
        .children()
        .take_while(|n| !n.has_tag_name((TEXT, "p")) && !n.has_tag_name((TEXT, "h")))
        .find(|n| n.has_tag_name((TEXT, "sequence-decls")));
    let mut declarations = group.into_iter().flat_map(|n| n.children()).filter(|n| {
        n.has_tag_name((TEXT, "sequence-decl")) && n.attribute((TEXT, "name")) == Some(name)
    });
    if let Some(decl) = declarations.next()
        && (decl.attribute((TEXT, "display-outline-level")) != Some("0")
            || decl.has_attribute((TEXT, "separation-character"))
            || declarations.next().is_some())
    {
        return Err(Error::Unsupported);
    }
    Ok(instruction)
}

pub(super) fn read(node: Node<'_, '_>) -> Result<BodyField> {
    let mut instruction = match node.tag_name().name() {
        "page-number" => {
            attributes(
                node,
                &[
                    (TEXT, "select-page"),
                    (TEXT, "page-adjust"),
                    (STYLE, "num-format"),
                    (STYLE, "num-letter-sync"),
                ],
            )?;
            if !matches!(
                node.attribute((TEXT, "select-page")),
                None | Some("current")
            ) || !matches!(node.attribute((TEXT, "page-adjust")), None | Some("0"))
            {
                return Err(Error::Unsupported);
            }
            "PAGE".to_owned()
        }
        "page-count" => {
            attributes(node, &[(STYLE, "num-format"), (STYLE, "num-letter-sync")])?;
            "NUMPAGES".to_owned()
        }
        "bookmark-ref" | "reference-ref" | "sequence-ref" => {
            attributes(node, &[(TEXT, "ref-name"), (TEXT, "reference-format")])?;
            let name = key(node, (TEXT, "ref-name"))?;
            if name.contains('"') {
                return Err(Error::Unsupported);
            }
            let sequence = node.has_tag_name((TEXT, "sequence-ref"));
            let command = match node.attribute((TEXT, "reference-format")).unwrap_or("page") {
                "text" if !sequence => "REF",
                "value" if sequence => "REF",
                "page" => "PAGEREF",
                _ => return Err(Error::Unsupported),
            };
            if name.contains(char::is_whitespace) {
                format!(r#"{command} "{name}""#)
            } else {
                format!("{command} {name}")
            }
        }
        "sequence" => sequence(node)?,
        _ => return Err(Error::Unsupported),
    };
    read_number(node, &mut instruction)?;
    let field = BodyField {
        instruction,
        locked: false,
        dirty: false,
    };
    if field.code().is_none() {
        return Err(Error::Unsupported);
    }
    Ok(field)
}

pub(super) struct Catalog<'a, 'i> {
    body: Node<'a, 'i>,
    group: Option<Node<'a, 'i>>,
    declarations: BTreeMap<&'a str, bool>,
    targets: BTreeMap<&'a str, &'static str>,
    extra: BTreeSet<String>,
}

impl<'a, 'i> Catalog<'a, 'i> {
    pub(super) fn new(body: Node<'a, 'i>) -> Result<Self> {
        let mut groups = body
            .children()
            .filter(|n| n.has_tag_name((TEXT, "sequence-decls")));
        let group = groups.next();
        if groups.next().is_some() {
            return Err(Error::Unrepresentable);
        }
        let mut declarations = BTreeMap::new();
        for n in group
            .into_iter()
            .flat_map(|n| n.children())
            .filter(|n| n.has_tag_name((TEXT, "sequence-decl")))
        {
            if let Some(name) = n.attribute((TEXT, "name")) {
                let simple = n.attribute((TEXT, "display-outline-level")) == Some("0")
                    && !n.has_attribute((TEXT, "separation-character"));
                if declarations.insert(name, simple).is_some() {
                    declarations.insert(name, false);
                }
            }
        }
        let mut targets = BTreeMap::new();
        for node in body
            .descendants()
            .filter(|n| n.tag_name().namespace() == Some(TEXT))
        {
            let (attr, tag) = match node.tag_name().name() {
                "bookmark" | "bookmark-start" => ("name", "bookmark-ref"),
                "reference-mark" | "reference-mark-start" => ("name", "reference-ref"),
                "sequence" => ("ref-name", "sequence-ref"),
                _ => continue,
            };
            if let Some(name) = node.attribute((TEXT, attr))
                && targets.insert(name, tag).is_some()
            {
                targets.insert(name, "");
            }
        }
        Ok(Self {
            body,
            group,
            declarations,
            targets,
            extra: BTreeSet::new(),
        })
    }

    pub(super) fn render(
        &mut self,
        field: &BodyField,
        text: &str,
        sequence_ref: Option<&str>,
    ) -> Result<String> {
        if field.locked || field.dirty || text.contains(['\t', '\n', '\r']) {
            return Err(Error::Unrepresentable);
        }
        let code = field.code().ok_or(Error::Unrepresentable)?;
        let (tag, mut attrs) = match code {
            FieldCode::Page => ("page-number", r#" text:select-page="current""#.to_owned()),
            FieldCode::NumPages => ("page-count", String::new()),
            FieldCode::Reference(name) | FieldCode::PageReference(name) => {
                let tag = self.targets.get(name).copied().unwrap_or("bookmark-ref");
                if tag.is_empty() {
                    return Err(Error::Unrepresentable);
                }
                let format = if matches!(code, FieldCode::PageReference(_)) {
                    "page"
                } else if tag == "sequence-ref" {
                    "value"
                } else {
                    "text"
                };
                (
                    tag,
                    format!(
                        r#" text:ref-name="{}" text:reference-format="{format}""#,
                        escape(name)?
                    ),
                )
            }
            FieldCode::Sequence { name, action } => {
                match self.declarations.get(name) {
                    Some(false) => return Err(Error::Unrepresentable),
                    Some(true) => {}
                    None => {
                        self.extra.insert(name.to_owned());
                    }
                }
                let expr = match action {
                    SequenceAction::Next => format!("{name}+1"),
                    SequenceAction::Current => name.to_owned(),
                    SequenceAction::Reset(n) => n.to_string(),
                    SequenceAction::RestartAt(_) => return Err(Error::Unrepresentable),
                };
                let mut attrs = format!(
                    r#" xmlns:of="{OF}" text:name="{}" text:formula="of:={}""#,
                    escape(name)?,
                    escape(&expr)?
                );
                if let Some(id) = sequence_ref {
                    attrs.push_str(&format!(r#" text:ref-name="{}""#, escape(id)?));
                }
                ("sequence", attrs)
            }
            FieldCode::Merge(_)
            | FieldCode::SectionPages
            | FieldCode::TableOfContents { .. }
            | FieldCode::Index => {
                return Err(Error::Unrepresentable);
            }
        };
        if let Some((format, sync)) = encoding(field, self.body)? {
            attrs.push_str(&format!(
                r#" xmlns:style="{STYLE}" style:num-format="{format}""#
            ));
            if let Some(sync) = sync {
                attrs.push_str(&format!(r#" style:num-letter-sync="{sync}""#));
            }
        }
        Ok(format!(
            r#"<text:{tag} xmlns:text="{TEXT}"{attrs}>{}</text:{tag}>"#,
            escape(text)?
        ))
    }

    pub(super) fn finish(self, edits: &mut Edits) -> Result<()> {
        if self.extra.is_empty() {
            return Ok(());
        }
        let mut xml = String::new();
        for name in self.extra {
            xml.push_str(&format!(r#"<text:sequence-decl xmlns:text="{TEXT}" text:display-outline-level="0" text:name="{}"/>"#,escape(&name)?));
            if xml.len() > MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
        }
        if let Some(group) = self.group {
            return edits.append(group, xml);
        }
        let group =
            format!(r#"<text:sequence-decls xmlns:text="{TEXT}">{xml}</text:sequence-decls>"#);
        if let Some(variables) = self
            .body
            .children()
            .find(|n| n.has_tag_name((TEXT, "variable-decls")))
        {
            let at = variables.range().end;
            edits.replace(at..at, group);
        } else if let Some(first) = self.body.children().find(|n| {
            n.is_element()
                && !n.has_tag_name((OFFICE, "forms"))
                && !n.has_tag_name((TEXT, "tracked-changes"))
        }) {
            let at = first.range().start;
            edits.replace(at..at, group);
        } else {
            edits.append(self.body, group)?;
        }
        Ok(())
    }
}
