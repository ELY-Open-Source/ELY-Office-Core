//! Gives the paragraphs of the notes in a new document their styles.
use super::*;

/// The key of the style for each paragraph of one note.
pub(crate) type NoteStyles = Vec<Option<String>>;

pub(crate) fn write(parts: &mut Parts, notes: &[NoteStyles]) -> Result<()> {
    if notes.is_empty() {
        return Ok(());
    }
    let source = parts.text(CONTENT)?;
    let tree = parse(source)?;
    let body = odf::body(tree.root_element(), DocumentApp::Doc)?;
    let found: Vec<_> = body
        .descendants()
        .filter(|n| n.has_tag_name((TEXT, "note")))
        .collect();
    if found.len() != notes.len() {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    for (note, styles) in found.into_iter().zip(notes) {
        let paragraphs = note
            .children()
            .filter(|n| n.has_tag_name((TEXT, "note-body")))
            .flat_map(|n| n.children())
            .filter(|n| n.has_tag_name((TEXT, "p")));
        for (p, style) in paragraphs.zip(styles) {
            let change = [("style-name", style.as_deref())];
            super::super::properties::attributes(p, TEXT, "text", &change, &mut edits)?;
        }
    }
    let content = edits.apply(source)?;
    parts.set(CONTENT, content)
}
