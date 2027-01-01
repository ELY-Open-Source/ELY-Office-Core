//! Edits over open changes, saved with the elements that Word 16.0.20625 writes for them.
//! <+F A> is text that F inserted, <-m B> text that I removed and <~F C> text that F formatted.
use super::*;
use eoc_model::{Document, EditTarget, Snapshot};

const F: &str = r#"w:author="F" w:date="2026-12-31T21:21:00Z" w:rsidR="00A1""#;

fn run(text: &str) -> String {
    format!(r#"<w:r w:rsidRPr="00B2"><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

fn inserted(text: &str) -> String {
    format!(r#"<w:ins w:id="70" {F}>{}</w:ins>"#, run(text))
}

fn deleted(text: &str) -> String {
    format!(
        r#"<w:del w:id="71" {F}><w:r><w:delText xml:space="preserve">{text}</w:delText></w:r></w:del>"#
    )
}

fn red(text: &str) -> String {
    format!(
        r#"<w:r><w:rPr><w:color w:val="FF0000"/><w:rPrChange w:id="72" {F}><w:rPr/></w:rPrChange></w:rPr><w:t>{text}</w:t></w:r>"#
    )
}

/// The structure of a paragraph. Neighbouring runs with the same change of format are one.
fn outline(node: Node<'_, '_>, w: &str) -> String {
    let (mut out, mut last) = (String::new(), None);
    for child in node.children().filter(Node::is_element) {
        let change = child
            .descendants()
            .find(|n| child.has_tag_name((w, "r")) && n.has_tag_name((w, "rPrChange")));
        let author = change.and_then(|n| n.attribute((w, "author")));
        if author != last {
            if last.is_some() {
                out.push('>');
            }
            if let Some(author) = author {
                out.push_str(&format!("<~{author} "));
            }
            last = author;
        }
        let by = child.attribute((w, "author")).unwrap_or_default();
        match child.tag_name().name() {
            "ins" => out.push_str(&format!("<+{by} {}>", outline(child, w))),
            "del" => out.push_str(&format!("<-{by} {}>", outline(child, w))),
            "r" => out.extend(
                child
                    .descendants()
                    .filter(Node::is_text)
                    .filter_map(|n| n.text()),
            ),
            _ => out.push_str(&outline(child, w)),
        }
    }
    if last.is_some() {
        out.push('>');
    }
    out
}

enum Edit {
    Plain(Range<usize>, &'static str),
    Track(Range<usize>, &'static str),
    Bold(Range<usize>),
}
use Edit::{Bold, Plain, Track};

fn apply(doc: &Document, now: &Snapshot, id: ObjectId, edit: &Edit) -> Result<Snapshot> {
    let version = now.version();
    Ok(match edit {
        Plain(bytes, text) => doc.edit(version, |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(bytes.clone(), text)])
        })?,
        Track(bytes, text) => doc.track_text(version, id, bytes.clone(), text, "m", Some(TIME))?,
        Bold(bytes) => {
            let bold = Format {
                bold: Some(true),
                ..Format::default()
            };
            doc.track_format(version, id, bytes.clone(), bold, "m", Some(TIME))?
        }
    })
}

#[test]
fn edits_over_open_changes_are_saved_with_the_elements_that_word_writes() -> Result<()> {
    let (one, two) = (run("1"), run("2"));
    let other = format!("{one}{}{two}", inserted("ABCD"));
    let gone = format!("{one}{}{two}", deleted("ABCD"));
    let red = format!("{one}{}{two}", red("ABCD"));
    let mixed = format!("{}{}{}", run("1AB"), inserted("CD"), run("EF2"));
    for (body, edits, expected) in [
        (&other, vec![Track(3..3, "x")], "1<+F AB><+m x><+F CD>2"),
        (&other, vec![Track(1..1, "x")], "1<+m x><+F ABCD>2"),
        (&other, vec![Track(5..5, "x")], "1<+F ABCD><+m x>2"),
        (&other, vec![Plain(3..3, "x")], "1<+F AB>x<+F CD>2"),
        (&other, vec![Plain(2..4, "")], "1<+F AD>2"),
        (&other, vec![Plain(2..6, "")], "1<+F A>"),
        (&other, vec![Track(2..4, "")], "1<+F A<-m BC>D>2"),
        (&other, vec![Track(0..6, "")], "<-m 1><+F <-m ABCD>><-m 2>"),
        (
            &other,
            vec![Track(2..4, "xy")],
            "1<+F A<-m BC>><+m xy><+F D>2",
        ),
        (&other, vec![Bold(2..4)], "1<+F A<~m BC>D>2"),
        (&gone, vec![Track(0..2, "")], "<-m 1ABCD2>"),
        (&gone, vec![Plain(0..2, "")], ""),
        (&gone, vec![Track(1..1, "x")], "1<-F ABCD><+m x>2"),
        (&red, vec![Plain(3..3, "x")], "1<~F AB>x<~F CD>2"),
        (&red, vec![Track(3..3, "x")], "1<~F AB><+m x><~F CD>2"),
        (&red, vec![Plain(2..4, "")], "1<~F AD>2"),
        (&red, vec![Track(2..4, "")], "1<~F A><-m <~F BC>><~F D>2"),
        (&red, vec![Bold(1..5)], "1<~m ABCD>2"),
        (&one, vec![Track(1..1, "x"), Track(2..2, "y")], "1<+m xy>"),
        (
            &mixed,
            vec![Track(2..6, "")],
            "1A<-m B><+F <-m CD>><-m E>F2",
        ),
        (
            &mixed,
            vec![Track(4..6, "xyz")],
            "1AB<+F C<-m D>><-m E><+m xyz>F2",
        ),
    ] {
        for class in [Strict, Transitional] {
            let parts = fixture(class, &format!("<w:p>{body}</w:p>"))?;
            let (book, doc) = Package::open(&parts.encode()?)?;
            let mut now = doc.snapshot()?;
            let id = now.model().order()[0];
            for edit in &edits {
                now = apply(&doc, &now, id, edit)?;
            }
            let saved = book.encode(&now);
            let saved = saved.unwrap_or_else(|error| panic!("{expected}: {error:?}"));
            let (copy, again) = Package::open(&saved)?;
            let xml = part(&copy, MAIN)?;
            let tree = xml::parse(xml)?;
            let w = class.word();
            let p = tree.descendants().find(|n| n.has_tag_name((w, "p")));
            assert_eq!(outline(p.unwrap(), w), expected, "{xml}");
            // What F did keeps the attributes that are not in the model.
            if expected.contains("<+F") {
                assert!(xml.contains(&format!(r#"<w:ins w:id="70" {F}>"#)), "{xml}");
            }
            // The saved file goes on from there: undoing everything gives the first text.
            let found = again.snapshot()?;
            let key = found.model().order()[0];
            assert_eq!(found.model().capability(key)?, Capability::Editable);
            if !found.model().revisions(key)?.is_empty() {
                let plain = again.review(found.version(), None, ReviewDecision::Reject)?;
                let saved = copy.encode(&plain);
                let saved = saved.unwrap_or_else(|error| panic!("{expected} back: {error:?}"));
                let (_, last) = Package::open(&saved)?;
                let last = last.snapshot()?;
                assert!(last.model().revisions(last.model().order()[0])?.is_empty());
            }
        }
    }
    Ok(())
}

#[test]
fn touching_elements_of_one_author_are_one_entry_and_keep_their_attributes() -> Result<()> {
    let element = |id: u8, author: &str, minute: u8, text: &str| {
        format!(
            r#"<w:ins w:id="{id}" w:author="{author}" w:date="2026-12-31T21:{minute}:00Z" w:rsidR="00A{id}">{}</w:ins>"#,
            run(text)
        )
    };
    let (first, second, third) = (
        element(1, "F", 21, "AB"),
        element(2, "F", 22, "CD"),
        element(3, "G", 22, "EF"),
    );
    let body = format!("<w:p>{}{first}{second}{third}</w:p>", run("1"));
    let parts = fixture(Transitional, &body)?;
    let (book, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let ranges: Vec<_> = (start.model().revisions(id)?.iter())
        .map(|r| r.bytes.clone())
        .collect();
    assert_eq!(ranges, [1..5, 5..7]);
    let typed = doc.track_text(start.version(), id, 1..1, "x", "m", Some(TIME))?;
    let (copy, _) = Package::open(&book.encode(&typed)?)?;
    let xml = part(&copy, MAIN)?;
    for element in [&first, &second, &third] {
        assert!(xml.contains(element.as_str()), "{xml}");
    }
    let change = start.model().revisions(id)?[0].id;
    let undone = doc.undo(typed.version())?;
    let accepted = doc.review(undone.version(), Some(change), ReviewDecision::Accept)?;
    let (copy, _) = Package::open(&book.encode(&accepted)?)?;
    let xml = part(&copy, MAIN)?;
    assert_eq!(xml.matches("<w:ins ").count(), 1);
    assert!(xml.contains(&third) && xml.contains(&run("AB")) && xml.contains(&run("CD")));
    Ok(())
}
