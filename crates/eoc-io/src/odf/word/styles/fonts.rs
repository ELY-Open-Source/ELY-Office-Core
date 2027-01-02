//! Fonts of a new document in its default style and paragraph styles, one for each script.
use super::*;
use properties::{attributes, text_attributes};
use text::FO;

pub(crate) type ScriptFonts = [Option<String>; 3];

/// Fonts that differ between scripts, which no `Format` holds.
#[derive(Clone, Debug, Default)]
pub(crate) struct DocumentFonts {
    pub(crate) defaults: ScriptFonts,
    /// The other text defaults, for text without a style such as headers.
    pub(crate) format: Format,
    /// The paragraph settings of text without a style, where a conversion to Word needs them.
    pub(crate) flow: eoc_model::ParagraphFlow,
    pub(crate) alignment: Option<eoc_model::Alignment>,
    /// By the key of the paragraph style.
    pub(crate) styles: BTreeMap<String, ScriptFonts>,
}

/// Word reads the font of a script only by the name of a declared one.
const KEYS: [&str; 3] = ["font-name", "font-name-asian", "font-name-complex"];

fn names(fonts: &ScriptFonts) -> properties::TextAttributes {
    let named = KEYS.into_iter().zip(fonts);
    named
        .filter_map(|(key, family)| Some((format!("style:{key}"), family.clone()?)))
        .collect()
}

/// Declares the fonts under their own names.
fn faces(fonts: &DocumentFonts) -> Result<String> {
    let all = fonts.styles.values().chain([&fonts.defaults]);
    let families: BTreeSet<_> = all.flatten().flatten().collect();
    let mut result = format!(
        r#"<office:font-face-decls xmlns:office="{OFFICE}" xmlns:style="{STYLE}" xmlns:svg="{SVG}">"#
    );
    for family in families {
        result.push_str(&format!(
            r#"<style:font-face style:name="{}" svg:font-family="{}"/>"#,
            xml::escape(family)?,
            xml::escape(&properties::quoted_family(family)?)?
        ));
    }
    result.push_str("</office:font-face-decls>");
    Ok(result)
}

fn element(attrs: &properties::TextAttributes) -> Result<String> {
    Ok(format!(
        r#"<style:text-properties xmlns:style="{STYLE}" xmlns:fo="{FO}"{}/>"#,
        properties::text_xml_attributes(attrs)?
    ))
}

pub(crate) fn write(parts: &mut Parts, fonts: &DocumentFonts) -> Result<()> {
    let mut defaults = text_attributes(&fonts.format)?;
    defaults.extend(names(&fonts.defaults));
    if defaults.is_empty() && fonts.styles.is_empty() {
        return Ok(());
    }
    let content = xml::parse(parts.text(CONTENT)?)?;
    let version = content
        .root_element()
        .attribute((OFFICE, "version"))
        .ok_or(Error::InvalidPackage)?
        .to_owned();
    drop(content);
    let source = if parts.contains(STYLES) {
        parts.text(STYLES)?.to_owned()
    } else {
        format!(r#"<office:document-styles xmlns:office="{OFFICE}" office:version="{version}"/>"#)
    };
    let tree = xml::parse(&source)?;
    let root = tree.root_element();
    let mut edits = Edits::default();
    let default = format!(
        r#"<style:default-style xmlns:style="{STYLE}" style:family="paragraph">{}</style:default-style>"#,
        element(&defaults)?
    );
    let declared = faces(fonts)?;
    if let Some(styles) = child(root, OFFICE, "styles")? {
        if let Some(first) = styles.first_element_child() {
            let at = first.range().start;
            edits.replace(at..at, default);
        } else {
            edits.append(styles, default)?;
        }
        for node in styles.children() {
            if kind(node) != Some(StyleKind::Paragraph) {
                continue;
            }
            let Some(own) = node
                .attribute((STYLE, "name"))
                .and_then(|name| fonts.styles.get(name))
            else {
                continue;
            };
            let Some(props) = child(node, STYLE, "text-properties")? else {
                edits.append(node, element(&names(own))?)?;
                continue;
            };
            let values: Vec<_> = KEYS
                .into_iter()
                .zip(own.iter().map(Option::as_deref))
                .collect();
            attributes(props, STYLE, "style", &values, &mut edits)?;
        }
        let at = root.first_element_child().unwrap_or(styles).range().start;
        edits.replace(at..at, declared);
    } else {
        let styles = format!(
            r#"{declared}<office:styles xmlns:office="{OFFICE}">{default}</office:styles>"#
        );
        if let Some(first) = root.first_element_child() {
            let at = first.range().start;
            edits.replace(at..at, styles);
        } else {
            edits.append(root, styles)?;
        }
    }
    let result = edits.apply(&source)?;
    drop(tree);
    odf::add_styles(parts, result)
}

/// The text defaults of a document and the fonts of its paragraph styles. The flag says whether all
/// of its paragraph settings are known.
pub(crate) fn read(parts: &Parts) -> Result<(DocumentFonts, bool)> {
    let mut result = DocumentFonts::default();
    if !parts.contains(STYLES) {
        return Ok((result, true));
    }
    let content = xml::parse(parts.text(CONTENT)?)?;
    let sheet = xml::parse(parts.text(STYLES)?)?;
    let fonts = text::Fonts::new(content.root_element(), Some(sheet.root_element()));
    let mut known = true;
    let Some(styles) = child(sheet.root_element(), OFFICE, "styles")? else {
        return Ok((result, known));
    };
    let of = |node: Node<'_, '_>| -> Result<ScriptFonts> {
        Ok(child(node, STYLE, "text-properties")?
            .map(|props| fonts.named(props).map(|name| name.map(str::to_owned)))
            .unwrap_or_default())
    };
    let default = styles.children().find(|n| {
        n.has_tag_name((STYLE, "default-style"))
            && n.attribute((STYLE, "family")) == Some("paragraph")
    });
    if let Some(default) = default {
        result.defaults = of(default)?;
        if let Some(props) = child(default, STYLE, "paragraph-properties")? {
            result.alignment = properties::alignment(props);
            match flow::read_text(props) {
                Ok(flow) => result.flow = flow,
                Err(Error::Unsupported) => known = false,
                Err(error) => return Err(error),
            }
        }
    }
    let all: BTreeMap<_, _> = styles
        .children()
        .filter(|n| kind(*n) == Some(StyleKind::Paragraph))
        .filter_map(|n| Some((n.attribute((STYLE, "name"))?, n)))
        .collect();
    for (&name, &style) in &all {
        let mut own = of(style)?;
        if own.iter().all(Option::is_none) {
            continue;
        }
        // Each script looks for its font on its own, so the style states all of them.
        let mut next = style.attribute((STYLE, "parent-style-name"));
        for _ in 0..256 {
            let Some(parent) = next.and_then(|name| all.get(name)) else {
                break;
            };
            for (slot, family) in own.iter_mut().zip(of(*parent)?) {
                *slot = slot.take().or(family);
            }
            next = parent.attribute((STYLE, "parent-style-name"));
        }
        for (slot, family) in own.iter_mut().zip(&result.defaults) {
            *slot = slot.take().or_else(|| family.clone());
        }
        result.styles.insert(name.to_owned(), own);
    }
    Ok((result, known))
}
