use super::*;

const PATH: &str = "ppt/slides/slide1.xml";

fn choice(slide: &str, requires: &str, alternate: &str) -> Result<String> {
    let xml = roxmltree::Document::parse(slide).map_err(|_| Error::InvalidXml)?;
    let shape = xml
        .descendants()
        .find(|n| n.has_tag_name("sp"))
        .ok_or(Error::InvalidXml)?;
    let original = &slide[shape.range()];
    let other = original.replace(&format!("<a:t>{ORIGINAL}</a:t>"), alternate);
    let (first, fallback) = if requires == "p" {
        (original, other.as_str())
    } else {
        (other.as_str(), original)
    };
    let wrapper = format!(
        r#"<m:AlternateContent xmlns:m="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:u="urn:1">
<m:Choice Requires="{requires}">{first}</m:Choice><m:Fallback>{fallback}</m:Fallback></m:AlternateContent>"#
    );
    Ok(slide.replace(original, &wrapper))
}

#[test]
fn save_updates_equivalent_slide_choices_and_reopens_one_shape() -> Result<()> {
    for class in [Strict, Transitional] {
        let format = Pptx(class);
        let (_, bytes) = blank_and_first(format, ORIGINAL)?;
        let source = part(&bytes, PATH)?;
        for requires in ["p", "u"] {
            let slide = choice(&source, requires, &format!("<a:t>{ORIGINAL}</a:t>"))?;
            let input = with_parts(&bytes, &[(PATH, slide.as_bytes())])?;
            let mut session = Session::default();
            let id = session.open_bytes(&input)?;
            let doc = session.document(id)?;
            let start = doc.snapshot()?;
            let (shape, value) = revision(&start, Show)?;
            let changed = doc.edit(start.version(), |tx| tx.replace(shape, value))?;
            let saved = session.encode(&changed, SaveTarget::NewFile)?;
            assert_eq!(part(&saved, PATH)?, slide.replace(ORIGINAL, REVISED));
            verify(&saved, format, Some(REVISED))?;
        }
    }
    Ok(())
}

#[test]
fn inactive_slide_text_or_structure_cannot_be_overwritten_when_different() -> Result<()> {
    let (_, bytes) = blank_and_first(Pptx(Strict), ORIGINAL)?;
    let source = part(&bytes, PATH)?;
    for requires in ["p", "u"] {
        for alternate in ["<a:t>2</a:t>", &format!("<a:rPr/><a:t>{ORIGINAL}</a:t>")] {
            let slide = choice(&source, requires, alternate)?;
            let input = with_parts(&bytes, &[(PATH, slide.as_bytes())])?;
            let mut session = Session::default();
            let id = session.open_bytes(&input)?;
            let doc = session.document(id)?;
            let start = doc.snapshot()?;
            let (shape, value) = revision(&start, Show)?;
            let changed = doc.edit(start.version(), |tx| tx.replace(shape, value))?;
            assert_eq!(
                session.encode(&changed, SaveTarget::NewFile),
                Err(Error::Unrepresentable)
            );
            assert_eq!(session.part(id, PATH)?, slide.as_bytes());
            let undo = doc.undo(changed.version())?;
            assert_eq!(
                part(&session.encode(&undo, SaveTarget::NewFile)?, PATH)?,
                slide
            );
        }
    }
    Ok(())
}
