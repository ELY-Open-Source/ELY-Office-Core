use super::*;

const PATH: &str = "xl/worksheets/sheet1.xml";

fn alternate(bytes: &[u8], choice: bool, same: bool) -> Result<Vec<u8>> {
    let xml = part(bytes, PATH)?;
    let tree = roxmltree::Document::parse(&xml).map_err(|_| Error::InvalidXml)?;
    let cell = tree
        .descendants()
        .find(|n| n.has_tag_name("c"))
        .ok_or(Error::InvalidXml)?;
    assert_eq!(cell.attribute("t"), Some("inlineStr"));
    let ns = cell.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let active = &xml[cell.range()];
    let other = if same {
        active.to_owned()
    } else {
        active.replace(ORIGINAL, REVISED)
    };
    let (requires, first, second) = if choice {
        ("x", active, other.as_str())
    } else {
        ("u", other.as_str(), active)
    };
    let wrapper = format!(
        r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"
        xmlns:x="{ns}" xmlns:u="urn:test"><mc:Choice Requires="{requires}">{first}</mc:Choice>
        <mc:Fallback>{second}</mc:Fallback></mc:AlternateContent>"#
    );
    let mut modified = xml.clone();
    modified.replace_range(cell.range(), &wrapper);
    with_parts(bytes, &[(PATH, modified.as_bytes())])
}

#[test]
fn xlsx_updates_each_matching_representation_but_opens_one_cell() -> Result<()> {
    for class in [Strict, Transitional] {
        let format = Xlsx(class);
        let (_, first) = blank_and_first(format, ORIGINAL)?;
        for choice in [true, false] {
            let bytes = alternate(&first, choice, true)?;
            let mut session = Session::default();
            let id = session.open_bytes(&bytes)?;
            let doc = session.document(id)?;
            let initial = doc.snapshot()?;
            check_contents(&initial, Table, Some(ORIGINAL))?;
            let edit = object(Table, REVISED)?;
            let updated = doc.edit(initial.version(), |tx| {
                tx.replace(initial.model().order()[0], edit)
            })?;
            let output = session.encode(&updated, SaveTarget::NewFile)?;
            let xml = part(&output, PATH)?;
            assert_eq!(xml, part(&bytes, PATH)?.replace(ORIGINAL, REVISED));
            assert_eq!(xml.matches(REVISED).count(), 2);
            verify(&output, format, Some(REVISED))?;
        }
    }
    Ok(())
}

#[test]
fn xlsx_selects_the_supported_or_fallback_value_and_rejects_a_divergent_mirror() -> Result<()> {
    for class in [Strict, Transitional] {
        let format = Xlsx(class);
        let (_, first) = blank_and_first(format, ORIGINAL)?;
        for choice in [true, false] {
            let bytes = alternate(&first, choice, false)?;
            let mut session = Session::default();
            let id = session.open_bytes(&bytes)?;
            let doc = session.document(id)?;
            let initial = doc.snapshot()?;
            check_contents(&initial, Table, Some(ORIGINAL))?;
            assert_eq!(
                part(&session.encode(&initial, SaveTarget::NewFile)?, PATH)?,
                part(&bytes, PATH)?
            );
            let edit = object(Table, REVISED)?;
            let updated = doc.edit(initial.version(), |tx| {
                tx.replace(initial.model().order()[0], edit)
            })?;
            assert_eq!(
                session.encode(&updated, SaveTarget::NewFile),
                Err(Error::Unrepresentable)
            );
            let restored = doc.undo(updated.version())?;
            assert_eq!(
                part(&session.encode(&restored, SaveTarget::NewFile)?, PATH)?,
                part(&bytes, PATH)?
            );
        }
    }
    Ok(())
}
