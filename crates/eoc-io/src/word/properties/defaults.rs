//! Text defaults of a document that comes from another format, with one font for each script.
use eoc_model::ParagraphFlow;

use super::*;
use crate::odf::{DocumentFonts, ScriptFonts};
use crate::opc::{Opc, attach_word_xml};
use crate::word::{NEW_DEFAULTS, flow};
use crate::{MAX_EXPANDED_BYTES, Parts};

fn fonts(w: &str, [latin, asian, complex]: &ScriptFonts) -> Result<String> {
    let mut xml = format!(r#"<w:rFonts xmlns:w="{w}""#);
    for (key, family) in [
        ("ascii", latin),
        ("hAnsi", latin),
        ("eastAsia", asian),
        ("cs", complex),
    ] {
        if let Some(family) = family {
            xml.push_str(&format!(r#" w:{key}="{}""#, xml::escape(family)?));
        }
    }
    xml.push_str("/>");
    Ok(xml)
}

/// Writes the defaults into a new document, and the fonts into its paragraph styles.
pub(crate) fn write(parts: &mut Parts, defaults: &DocumentFonts) -> Result<()> {
    let before = parts.clone();
    let book = Opc::open(&before)?;
    let w = book.class.word();
    let path = book.single_related(book.main, "styles")?;
    let source = match &path {
        // The ones of every new document give way to these.
        Some(path) => before.text(path)?.replacen(NEW_DEFAULTS, "", 1),
        None => format!(r#"<w:styles xmlns:w="{w}"/>"#),
    };
    let tree = xml::parse(&source)?;
    let root = tree.root_element();
    if unique(root, w, "docDefaults")?.is_some() {
        return Err(Error::Unrepresentable);
    }
    let mut format = defaults.format.clone();
    format.font_family = None;
    let run = render_format(root, w, &format)?;
    let alignment = ParagraphFormat {
        alignment: defaults.alignment,
        ..ParagraphFormat::default()
    };
    let changes = paragraph_changes(ParagraphFormat::default(), alignment)?;
    let paragraph = render(root, None, w, "pPr", &changes, None)?;
    let family = fonts(w, &defaults.defaults)?;
    let text = format!(
        r#"<w:docDefaults xmlns:w="{w}"><w:rPrDefault><w:rPr>{family}{run}</w:rPr></w:rPrDefault><w:pPrDefault>{paragraph}</w:pPrDefault></w:docDefaults>"#
    );
    let mut edits = Edits::default();
    if let Some(first) = root.first_element_child() {
        let at = first.range().start;
        edits.replace(at..at, text);
    } else {
        edits.append(root, text)?;
    }
    for style in root.children().filter(|n| n.has_tag_name((w, "style"))) {
        let Some(own) = style
            .attribute((w, "styleId"))
            .and_then(|key| defaults.styles.get(key))
        else {
            continue;
        };
        let family = fonts(w, own)?;
        match unique(style, w, "rPr")? {
            None => edits.append(style, format!(r#"<w:rPr xmlns:w="{w}">{family}</w:rPr>"#))?,
            Some(run) => match (unique(run, w, "rFonts")?, run.first_element_child()) {
                (Some(old), _) => edits.replace(old.range(), family),
                (None, Some(first)) => {
                    let at = first.range().start;
                    edits.replace(at..at, family);
                }
                (None, None) => edits.append(run, family)?,
            },
        }
    }
    let source = edits.apply(&source)?;
    let tree = xml::parse(&source)?;
    let mut edits = Edits::default();
    let place = unique(tree.root_element(), w, "docDefaults")?
        .and_then(|n| n.children().find(|n| n.has_tag_name((w, "pPrDefault"))))
        .and_then(|n| n.first_element_child())
        .ok_or(Error::InvalidPackage)?;
    flow::write_style(
        place,
        w,
        &ParagraphFlow::default(),
        &defaults.flow,
        &mut edits,
    )?;
    let source = edits.apply(&source)?;
    let mut read = Model::default();
    styles::read(
        Some(xml::parse(&source)?.root_element()),
        w,
        &mut read,
        &mut MAX_EXPANDED_BYTES.clone(),
    )?;
    if read.word_settings().default_flow != defaults.flow {
        return Err(Error::Unrepresentable);
    }
    match path {
        Some(path) => parts.set(&path, source),
        None => attach_word_xml(&book, parts, "styles", source).map(|_| ()),
    }
}
