//! Tracked typing beside links, fields and bookmarks goes to the same place as plain typing.
use super::ends::open;
use super::*;

fn styled(text: &str, format: &str) -> String {
    format!("<w:r><w:rPr><w:{format}/></w:rPr><w:t>{text}</w:t></w:r>")
}

fn link(inner: &str) -> String {
    format!(r#"<w:hyperlink w:anchor="K">{inner}</w:hyperlink>"#)
}

const OPEN: &str = r#"<w:bookmarkStart w:id="5" w:name="K"/>"#;
const CLOSE: &str = r#"<w:bookmarkEnd w:id="5"/>"#;

#[test]
fn tracked_text_at_the_end_of_a_link_field_or_bookmark_stands_behind_it() -> Result<()> {
    let w = Transitional.word();
    let (a, b, c) = (styled("A", "b"), styled("B", "i"), styled("C", "strike"));
    let linked = link(&b);
    let marked = format!("{OPEN}{b}{CLOSE}");
    let simple = format!(r#"<w:fldSimple w:instr=" PAGE ">{b}</w:fldSimple>"#);
    // Word gives every part of a field the same format.
    let field = |inner: &str| format!("<w:r><w:rPr><w:i/></w:rPr>{inner}</w:r>");
    let mark = |kind: &str| field(&format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#));
    let code = field(r#"<w:instrText xml:space="preserve"> PAGE </w:instrText>"#);
    let complex = [
        mark("begin"),
        code,
        mark("separate"),
        b.clone(),
        mark("end"),
    ]
    .concat();
    // The markup in front of the new text and behind it, where it is typed, and its format.
    for (left, right, at, format) in [
        (format!("{a}{linked}"), String::new(), 2, None),
        (format!("{a}{linked}"), c.clone(), 2, None),
        (String::new(), format!("{linked}{c}"), 0, None),
        (format!("{a}{marked}"), String::new(), 2, Some("i")),
        (format!("{a}{marked}"), c.clone(), 2, Some("i")),
        (format!("{a}{}", link(&marked)), c.clone(), 2, None),
        (format!("{a}{OPEN}{linked}{CLOSE}"), c.clone(), 2, None),
        (link(&a), format!("{linked}{c}"), 1, None),
        (format!("{a}{simple}"), c.clone(), 2, Some("i")),
        (format!("{a}{complex}"), c.clone(), 2, Some("i")),
    ] {
        let name = format!("{left} + {right}");
        let (book, doc) = open(&format!("<w:p>{left}{right}</w:p>"))?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let typed = doc.track_text(start.version(), id, at..at, "1", AUTHOR, Some(TIME))?;
        let saved = book.encode(&typed);
        let saved = saved.unwrap_or_else(|error| panic!("{name}: {error:?}"));
        let (copy, again) = Package::open(&saved)?;
        let xml = part(&copy, MAIN)?;
        let tree = xml::parse(xml)?;
        let found = tree.descendants().find(|n| n.has_tag_name((w, "ins")));
        let found = found.ok_or(Error::InvalidPackage)?;
        let holder = found.parent_element().ok_or(Error::InvalidPackage)?;
        assert!(holder.has_tag_name((w, "p")), "{name}: {xml}");
        let given = found.descendants().find(|n| n.has_tag_name((w, "rPr")));
        let given = given.and_then(|pr| pr.first_element_child());
        assert_eq!(given.map(|n| n.tag_name().name()), format, "{name}: {xml}");
        let now = again.snapshot()?;
        let new = now.model().order()[0];
        let marks = |model: &Model, id| -> Result<_> {
            Ok(model.paragraph_properties(id)?.references.clone())
        };
        assert_eq!(
            model_text(now.model(), new)?,
            model_text(typed.model(), id)?
        );
        assert_eq!(
            marks(now.model(), new)?,
            marks(typed.model(), id)?,
            "{name}"
        );
        let rejected = again.review(now.version(), None, ReviewDecision::Reject)?;
        let saved = copy.encode(&rejected);
        let saved = saved.unwrap_or_else(|error| panic!("{name} rejected: {error:?}"));
        let (_, last) = Package::open(&saved)?;
        let last = last.snapshot()?;
        let old = last.model().order()[0];
        assert_eq!(
            model_text(last.model(), old)?,
            model_text(start.model(), id)?
        );
        assert_eq!(
            marks(last.model(), old)?,
            marks(start.model(), id)?,
            "{name}"
        );
    }
    Ok(())
}
