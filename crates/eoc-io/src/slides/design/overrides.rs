//! ECMA-376-1 §§14.2.8 and 20.1.6. Replacement schemes are independent of clrMapOvr.
use super::*;
use crate::opc::{attach_part, relationship};
use crate::word::theme;

pub(super) struct Local {
    pub path: String,
    pub complete: bool,
    theme: Theme,
    scripts: SlideFonts,
    formats: bool,
}

impl Local {
    pub fn apply(self, layer: &mut SlideLayer) {
        layer.theme_override = Some(self.theme);
        layer.theme_fonts = self.scripts;
    }
}

fn decode(path: String, source: &str, class: Conformance) -> Result<Local> {
    let doc = parse(source)?;
    let root = doc.root_element();
    let a = class.drawing();
    if !root.has_tag_name((a, "themeOverride")) {
        return Err(Error::InvalidPackage);
    }
    let palette = child(root, a, "clrScheme")?;
    let colors = palette
        .map(|node| theme::palette(node, class, &identity()))
        .transpose()?
        .unwrap_or_default();
    let formats = child(root, a, "fmtScheme")?.is_some();
    let complete = !formats && (palette.is_none() || colors.len() == SLOTS.len());
    let (major, minor, scripts) = if let Some(fonts) = child(root, a, "fontScheme")? {
        let [major, minor] = theme::latin(fonts, class)?;
        let face = |node: Node<'_, '_>| {
            node.attribute("typeface")
                .map(str::to_owned)
                .ok_or(Error::InvalidPackage)
        };
        (face(major)?, face(minor)?, colors::read_fonts(root, class)?)
    } else {
        (String::new(), String::new(), SlideFonts::default())
    };
    Ok(Local {
        path,
        theme: Theme {
            major,
            minor,
            colors,
        },
        scripts,
        complete,
        formats,
    })
}

pub(super) fn read(
    book: &Opc<'_>,
    owner: &str,
    reader: &mut decode::Decoder,
) -> Result<Option<Local>> {
    let Some(path) = book.single_related(owner, "themeOverride")? else {
        return Ok(None);
    };
    let xml = book.xml(&path)?;
    let value = decode(path, xml, book.class)?;
    let Some(base) = reader.theme.as_mut() else {
        return Err(Error::InvalidPackage);
    };
    if !value.theme.colors.is_empty() {
        base.colors.clone_from(&value.theme.colors);
    }
    if !value.theme.major.is_empty() {
        base.major.clone_from(&value.theme.major);
    }
    if !value.theme.minor.is_empty() {
        base.minor.clone_from(&value.theme.minor);
    }
    if value.formats {
        reader.fills = Arc::default();
        reader.styles = Arc::default();
    }
    Ok(Some(value))
}

fn render(
    source: &str,
    class: Conformance,
    prior: &Local,
    desired: &Theme,
    scripts: &SlideFonts,
) -> Result<String> {
    let doc = parse(source)?;
    let root = doc.root_element();
    let a = class.drawing();
    let mut edits = Edits::default();
    if prior.theme.colors != desired.colors {
        let scheme = child(root, a, "clrScheme")?.ok_or(Error::Unrepresentable)?;
        theme::update_palette(
            scheme,
            class,
            &prior.theme.colors,
            &desired.colors,
            &mut edits,
        )?;
    }
    if prior.theme.major != desired.major || prior.theme.minor != desired.minor {
        let scheme = child(root, a, "fontScheme")?.ok_or(Error::Unrepresentable)?;
        let [major, minor] = theme::latin(scheme, class)?;
        if prior.theme.major != desired.major {
            set_attribute(major, "typeface", &desired.major, &mut edits)?;
        }
        if prior.theme.minor != desired.minor {
            set_attribute(minor, "typeface", &desired.minor, &mut edits)?;
        }
    }
    let mut result = edits.apply(source)?;
    if &prior.scripts != scripts {
        if child(root, a, "fontScheme")?.is_none() {
            return Err(Error::Unrepresentable);
        }
        result = colors::update_fonts(&result, class, scripts)?;
    }
    let checked = decode(String::new(), &result, class)?;
    if &checked.theme != desired || &checked.scripts != scripts {
        return Err(Error::Unrepresentable);
    }
    Ok(result)
}

fn generate(
    source: &str,
    class: Conformance,
    desired: &Theme,
    scripts: &SlideFonts,
) -> Result<String> {
    let doc = parse(source)?;
    let root = doc.root_element();
    let a = class.drawing();
    let palette = child(root, a, "clrScheme")?.is_none() && !desired.colors.is_empty();
    let fonts = child(root, a, "fontScheme")?;
    let faces = fonts.is_none()
        && (!desired.major.is_empty()
            || !desired.minor.is_empty()
            || scripts != &SlideFonts::default());
    let mut edits = Edits::default();
    if palette || faces {
        let blank = super::super::theme(a);
        let sample = parse(&blank)?;
        let elements = required(sample.root_element(), a, "themeElements")?;
        let mut xml = String::new();
        for (needed, name) in [(palette, "clrScheme"), (faces, "fontScheme")] {
            if needed {
                let section = required(elements, a, name)?;
                xml.push_str(&patch::fragment(class, &blank[section.range()])?);
            }
        }
        if let Some(next) = fonts.or(child(root, a, "fmtScheme")?) {
            let at = next.range().start;
            edits.replace(at..at, xml);
        } else {
            edits.append(root, xml)?;
        }
    }
    let prepared = edits.apply(source)?;
    let prior = decode(String::new(), &prepared, class)?;
    render(&prepared, class, &prior, desired, scripts)
}

pub(super) struct Addition {
    owner: String,
    original: Option<String>,
    xml: String,
}

struct Request<'a> {
    owner: String,
    theme: &'a Theme,
    scripts: &'a SlideFonts,
}

#[derive(Default)]
pub(super) struct Updates<'a> {
    desired: BTreeMap<String, Vec<Request<'a>>>,
    additions: Vec<Addition>,
}

impl<'a> Updates<'a> {
    pub fn record(&mut self, book: &Opc<'_>, owner: &str, layer: &'a SlideLayer) -> Result<()> {
        let path = book.single_related(owner, "themeOverride")?;
        let requested = layer.theme_override.as_ref();
        match (path, requested) {
            (None, None) if layer.theme_fonts == SlideFonts::default() => Ok(()),
            (Some(path), Some(wanted)) => {
                self.desired.entry(path).or_default().push(Request {
                    owner: owner.to_owned(),
                    theme: wanted,
                    scripts: &layer.theme_fonts,
                });
                Ok(())
            }
            (None, Some(wanted)) => {
                let empty = format!(r#"<a:themeOverride xmlns:a="{}"/>"#, book.class.drawing());
                let xml = generate(&empty, book.class, wanted, &layer.theme_fonts)?;
                self.additions.push(Addition {
                    owner: owner.to_owned(),
                    original: None,
                    xml,
                });
                Ok(())
            }
            _ => Err(Error::Unrepresentable),
        }
    }

    pub fn write(
        mut self,
        book: &Opc<'_>,
        changes: &mut BTreeMap<String, String>,
    ) -> Result<Vec<Addition>> {
        if self.desired.is_empty() {
            return Ok(self.additions);
        }
        let mut references = BTreeMap::new();
        for (owner, links) in &book.links {
            for link in links.values().filter(|l| !l.external) {
                let target = link
                    .target
                    .split_once('#')
                    .map_or(link.target.as_str(), |(part, _)| part);
                if let Ok(target) = relationship::resolve(owner, target)
                    && self.desired.contains_key(&target)
                {
                    *references.entry(target).or_insert(0usize) += 1;
                }
            }
        }
        for (path, owners) in self.desired {
            let source = book.xml(&path)?;
            let local = decode(path.clone(), source, book.class)?;
            let unchanged =
                |r: &Request<'_>| r.theme == &local.theme && r.scripts == &local.scripts;
            let replace =
                references.get(&path) == Some(&owners.len()) && !owners.iter().any(unchanged);
            let mut primary = None;
            for request in &owners {
                if unchanged(request) {
                    continue;
                }
                let desired = (request.theme, request.scripts);
                if primary == Some(desired) {
                    continue;
                }
                let xml = generate(source, book.class, request.theme, request.scripts)?;
                if replace && primary.is_none() {
                    changes.insert(path.clone(), xml);
                    primary = Some(desired);
                } else {
                    if book.links.get(&path).is_some_and(|links| !links.is_empty()) {
                        return Err(Error::Unrepresentable);
                    }
                    self.additions.push(Addition {
                        owner: request.owner.clone(),
                        original: Some(path.clone()),
                        xml,
                    });
                }
            }
        }
        Ok(self.additions)
    }
}

pub(super) fn attach(out: &mut Parts, additions: Vec<Addition>) -> Result<()> {
    if additions.is_empty() {
        return Ok(());
    }
    let original = out.clone();
    let book = Opc::open(&original)?;
    for change in additions {
        let name = &change.owner;
        let id = attach_part(
            &book,
            out,
            name,
            "themeOverride",
            "xml",
            "application/vnd.openxmlformats-officedocument.themeOverride+xml",
            change.xml.into_bytes(),
        )?;
        if let Some(previous) = change.original {
            let path = relationship::path(name);
            let doc = parse(out.text(&path)?)?;
            let target = |node: Node<'_, '_>| {
                node.attribute("Target")
                    .map(str::to_owned)
                    .ok_or(Error::InvalidPackage)
            };
            let kind = format!("{}/themeOverride", book.class.rel());
            let (old, new) = {
                let mut matching = xml::children(doc.root_element()).filter(|n| {
                    n.has_tag_name((relationship::NS, "Relationship"))
                        && n.attribute("Type") == Some(kind.as_str())
                });
                let first = matching.next().ok_or(Error::Unrepresentable)?;
                let second = matching.next().ok_or(Error::Unrepresentable)?;
                if matching.next().is_some() {
                    return Err(Error::Unrepresentable);
                }
                if first.attribute("Id") == Some(id.as_str()) {
                    (second, first)
                } else {
                    (first, second)
                }
            };
            if new.attribute("Id") != Some(id.as_str())
                || relationship::resolve(name, &target(old)?)? != previous
            {
                return Err(Error::Unrepresentable);
            }
            let mut edits = Edits::default();
            set_attribute(old, "Target", &target(new)?, &mut edits)?;
            edits.replace(new.range(), String::new());
            let data = edits.apply(doc.input_text())?;
            out.set(&path, data)?;
        }
    }
    Ok(())
}
