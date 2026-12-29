use super::*;

const MAIN: &str = "entry/body.xml";

fn branches(class: Conformance, requires: &str, values: &[&str]) -> Result<Vec<u8>> {
    let base = doc_with_tail(class, "", "")?;
    let plain = format!("<d:r><d:t>{ORIGINAL}</d:t></d:r>");
    let fallback = values
        .iter()
        .map(|value| format!("<d:t x:k='2'>{value}</d:t>"))
        .collect::<String>();
    let wrapped = format!(
        r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:x="urn:x">
        <mc:Choice Requires="{requires}"><d:r x:k='1'><d:t>{ORIGINAL}</d:t></d:r></mc:Choice>
        <mc:Fallback><d:r>{fallback}</d:r></mc:Fallback>
        </mc:AlternateContent>"#
    );
    let xml = part(&base, MAIN)?.replace(&plain, &wrapped);
    with_parts(&base, &[(MAIN, xml.as_bytes())])
}

#[test]
fn docx_saves_one_logical_run_and_updates_both_representations() -> Result<()> {
    for class in [Strict, Transitional] {
        for requires in ["d", "x"] {
            let bytes = branches(class, requires, &[ORIGINAL])?;
            let mut session = Session::default();
            let id = session.open_bytes(&bytes)?;
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            check_contents(&before, Doc, Some(ORIGINAL))?;
            let after = doc.edit(before.version(), |tx| {
                tx.replace(before.model().order()[0], Object::Paragraph(REVISED.into()))
            })?;
            let saved = session.encode(&after, SaveTarget::NewFile)?;
            let original = part(&bytes, MAIN)?;
            assert_eq!(original.matches(ORIGINAL).count(), 2);
            assert_eq!(part(&saved, MAIN)?, original.replace(ORIGINAL, REVISED));
            verify(&saved, Docx(class), Some(REVISED))?;
        }
    }
    Ok(())
}

#[test]
fn docx_selects_one_branch_and_refuses_divergent_text_or_structure() -> Result<()> {
    for class in [Strict, Transitional] {
        for (requires, fallback, expected) in [
            ("d", &["0"][..], ORIGINAL),
            ("x", &["0"][..], "0"),
            ("d", &[ORIGINAL, ""][..], ORIGINAL),
            ("x", &[ORIGINAL, ""][..], ORIGINAL),
        ] {
            let bytes = branches(class, requires, fallback)?;
            let mut session = Session::default();
            let id = session.open_bytes(&bytes)?;
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            check_contents(&before, Doc, Some(expected))?;
            let after = doc.edit(before.version(), |tx| {
                tx.replace(before.model().order()[0], Object::Paragraph(REVISED.into()))
            })?;
            assert_eq!(
                session.encode(&after, SaveTarget::NewFile),
                Err(Error::Unrepresentable)
            );
            let restored = doc.undo(after.version())?;
            let saved = session.encode(&restored, SaveTarget::NewFile)?;
            assert_eq!(part(&saved, MAIN)?, part(&bytes, MAIN)?);
            verify(&saved, Docx(class), Some(expected))?;
        }
    }
    Ok(())
}
