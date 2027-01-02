use std::collections::BTreeMap;

use eoc_model::{Document, EditTarget, Object, ObjectId, Snapshot};

use crate::{Conformance, DocumentApp, Package, Result, xml};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const MAIN: &str = "word/document.xml";

/// Every run has another format as well, so that text and formats have to agree.
fn run(mark: &str, content: &str) -> String {
    let size = 20 + mark.bytes().map(u32::from).sum::<u32>() % 40;
    format!(
        r#"<w:r><w:rPr><w:b/><w:sz w:val="{size}"/><w:effect w:val="{mark}"/></w:rPr>{content}</w:r>"#
    )
}

fn text(mark: &str, text: &str) -> String {
    run(mark, &format!(r#"<w:t xml:space="preserve">{text}</w:t>"#))
}

fn open(body: &str) -> Result<(Package, Document)> {
    let class = Conformance::Transitional;
    let mut parts = crate::opc::blank(DocumentApp::Doc, class)?;
    parts.set(
        MAIN,
        format!(r#"<w:document xmlns:w="{W}" xmlns:x="urn:x" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="x"><w:body>{body}<w:sectPr/></w:body></w:document>"#),
    )?;
    Package::open(&parts.encode()?)
}

fn main_part(package: &Package, snapshot: &Snapshot) -> Result<String> {
    let bytes = package.encode(snapshot)?;
    let (copy, _) = Package::open(&bytes)?;
    Ok(copy.parts.text(MAIN)?.to_owned())
}

/// Each letter with the properties of its run and the elements around that, and the text of every
/// paragraph with what its properties hold.
fn letters(source: &str) -> Result<(BTreeMap<char, String>, Vec<String>)> {
    let doc = xml::parse(source)?;
    let (mut letters, mut paragraphs) = (BTreeMap::new(), Vec::new());
    for p in doc.descendants().filter(|n| n.has_tag_name((W, "p"))) {
        let mut all = String::new();
        for node in p.descendants() {
            if node.has_tag_name((W, "tab"))
                && node
                    .parent_element()
                    .is_some_and(|n| n.has_tag_name((W, "r")))
            {
                all.push('\t');
            }
            if !node.has_tag_name((W, "t")) {
                continue;
            }
            let value = node.text().unwrap_or_default();
            all.push_str(value);
            let run = node.parent_element().ok_or(crate::Error::InvalidXml)?;
            let pr = run.children().find(|n| n.has_tag_name((W, "rPr")));
            let pr = pr.map_or("", |pr| &source[pr.range()]);
            let around = run.ancestors().skip(1).take_while(|n| *n != p);
            let around: Vec<_> = around.map(|n| n.tag_name().name()).collect();
            for letter in value.chars() {
                letters.insert(letter, format!("{pr} in {around:?}"));
            }
        }
        let divided = p.descendants().any(|n| n.has_tag_name((W, "divId")));
        paragraphs.push(format!("{all}{}", if divided { " divId" } else { "" }));
    }
    Ok((letters, paragraphs))
}

/// Two runs with markup we do not know, a link, a tab and a run with one letter.
fn paragraph() -> String {
    let link = format!(
        r#"<w:hyperlink w:anchor="here">{}</w:hyperlink>"#,
        text("link", "ghi")
    );
    let tabbed = run("tab", r#"<w:t>j</w:t><w:tab/><w:t>kl</w:t>"#);
    format!(
        r#"<w:p><w:pPr><w:divId w:val="7"/></w:pPr>{}{}{link}{tabbed}{}</w:p>"#,
        text("one", "abc"),
        text("two", "def"),
        text("last", "m")
    )
}

const TEXT: &str = "abcdefghij\tklm";

fn bodies() -> [String; 2] {
    let end = format!("<w:p>{}</w:p>", text("end", "z"));
    let cell = format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="3000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>{}</w:tc></w:tr></w:tbl>"#,
        paragraph()
    );
    [paragraph() + &end, cell + &end]
}

fn first(snapshot: &Snapshot) -> ObjectId {
    let model = snapshot.model();
    let mut all = model.walk();
    all.find(|&id| matches!(model.object(id), Ok(Object::Paragraph(_))))
        .expect("the body has a paragraph")
}

/// The saved file reads like the model, and every letter that was there has the markup it had.
fn check(
    package: &Package,
    edited: &Snapshot,
    known: &BTreeMap<char, String>,
    expected: &[&str],
) -> Result<()> {
    let saved = main_part(package, edited)?;
    let (found, paragraphs) = letters(&saved)?;
    let expected: Vec<_> = expected
        .iter()
        .map(|text| format!("{text} divId"))
        .collect();
    assert_eq!(paragraphs[..expected.len()], expected, "{saved}");
    for (letter, markup) in found {
        if let Some(known) = known.get(&letter) {
            assert_eq!(&markup, known, "{letter} in {expected:?}");
        }
    }
    Ok(())
}

#[test]
fn both_halves_keep_markup_that_we_do_not_know_wherever_enter_cuts() -> Result<()> {
    for body in bodies() {
        let (package, doc) = open(&body)?;
        let start = doc.snapshot()?;
        let source = main_part(&package, &start)?;
        let known = letters(&source)?.0;
        let id = first(&start);
        for at in 1..TEXT.len() {
            let (front, rear) = TEXT.split_at(at);
            for tracked in [false, true] {
                let now = doc.snapshot()?;
                let split = doc.edit(now.version(), |tx| {
                    if tracked {
                        tx.track_split(id, at, "A", Some(10_000)).map(drop)
                    } else {
                        tx.split_paragraph(id, at).map(drop)
                    }
                })?;
                check(&package, &split, &known, &[front, rear])?;
                // Undo gives the file back as it was.
                let undone = doc.undo(split.version())?;
                assert_eq!(main_part(&package, &undone)?, source);
            }
        }
    }
    Ok(())
}

#[test]
fn text_is_typed_and_removed_in_both_halves_and_cut_again() -> Result<()> {
    for body in bodies() {
        let (package, doc) = open(&body)?;
        let start = doc.snapshot()?;
        let known = letters(&main_part(&package, &start)?)?.0;
        let id = first(&start);
        let mut rear = id;
        let split = doc.edit(start.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(1..1, "1")])?;
            rear = tx.split_paragraph(id, 6)?;
            tx.replace_utf8(EditTarget::Object(rear), &[(1..1, "2"), (2..3, "")])?;
            tx.replace_utf8(EditTarget::Object(id), &[(6..6, "3")])
        })?;
        check(&package, &split, &known, &["a1bcde3", "f2gij\tklm"])?;
        let (mut last, mut second) = (id, id);
        let again = doc.edit(split.version(), |tx| {
            last = tx.split_paragraph(rear, 4)?;
            second = tx.split_paragraph(id, 3)?;
            Ok(())
        })?;
        check(&package, &again, &known, &["a1b", "cde3", "f2gi", "j\tklm"])?;
        // A half that goes takes only its own text with it.
        let less = doc.edit(again.version(), |tx| tx.remove(rear).map(drop))?;
        check(&package, &less, &known, &["a1b", "cde3", "j\tklm"])?;
        let front = doc.edit(less.version(), |tx| {
            tx.remove(second)?;
            tx.remove(last).map(drop)
        })?;
        check(&package, &front, &known, &["a1b"])?;
    }
    Ok(())
}

#[test]
fn a_rejected_enter_gives_the_runs_their_text_back() -> Result<()> {
    for body in bodies() {
        let (package, doc) = open(&body)?;
        let start = doc.snapshot()?;
        let source = main_part(&package, &start)?;
        let id = first(&start);
        for at in 1..TEXT.len() {
            let now = doc.snapshot()?;
            let split = doc.edit(now.version(), |tx| {
                tx.track_split(id, at, "A", Some(10_000)).map(drop)
            })?;
            let joined = doc.review(split.version(), None, eoc_model::ReviewDecision::Reject)?;
            let (found, paragraphs) = letters(&main_part(&package, &joined)?)?;
            let (known, before) = letters(&source)?;
            assert_eq!((found, paragraphs), (known, before), "{at}");
            let now = doc.undo(joined.version())?;
            doc.undo(now.version())?;
        }
    }
    Ok(())
}

#[test]
fn bookmarks_and_comments_stand_in_one_half() -> Result<()> {
    let mark = |kind: &str, id: u32, rest: &str| format!(r#"<w:{kind} w:id="{id}"{rest}/>"#);
    let body = [
        "<w:p>",
        &mark("bookmarkStart", 1, r#" w:name="front""#),
        &text("one", "abc"),
        &mark("bookmarkStart", 2, r#" w:name="rear""#),
        &text("two", "def"),
        &mark("bookmarkEnd", 1, ""),
        &mark("bookmarkEnd", 2, ""),
        "</w:p><w:p/>",
    ]
    .concat();
    let (package, doc) = open(&body)?;
    let start = doc.snapshot()?;
    let id = first(&start);
    for at in 1..6 {
        let now = doc.snapshot()?;
        let split = doc.edit(now.version(), |tx| tx.split_paragraph(id, at).map(drop))?;
        let bytes = package.encode(&split)?;
        let (_, again) = Package::open(&bytes)?;
        let again = again.snapshot()?;
        let references = |snapshot: &Snapshot| -> Result<Vec<_>> {
            let model = snapshot.model();
            let mut all = Vec::new();
            for &id in model.order() {
                all.push(model.paragraph_properties(id)?.references.clone());
            }
            Ok(all)
        };
        assert_eq!(references(&again)?, references(&split)?, "{at}");
        doc.undo(split.version())?;
    }
    Ok(())
}

#[test]
fn a_paragraph_with_a_link_can_be_removed_from_a_cell() -> Result<()> {
    let [_, body] = bodies();
    let more = format!("{}<w:p>{}</w:p></w:tc>", paragraph(), text("two", "xy"));
    let (package, doc) = open(&body.replace("</w:tc>", &more))?;
    let start = doc.snapshot()?;
    let known = letters(&main_part(&package, &start)?)?;
    let id = first(&start);
    let less = doc.edit(start.version(), |tx| tx.remove(id).map(drop))?;
    let found = letters(&main_part(&package, &less)?)?;
    assert_eq!(found.0, known.0);
    assert_eq!(found.1, known.1[1..]);
    Ok(())
}

#[test]
fn a_half_that_would_lose_its_markup_is_refused_and_the_file_stays() -> Result<()> {
    let plain = |text: &str| format!("<w:r><w:rPr><w:b/></w:rPr><w:t>{text}</w:t></w:r>");
    for (runs, refused) in [
        ([text("one", "abc"), text("two", "def")].concat(), true),
        ([plain("abc"), plain("def")].concat(), false),
    ] {
        let (package, doc) = open(&format!("<w:p>{runs}</w:p><w:p/>"))?;
        let start = doc.snapshot()?;
        let source = main_part(&package, &start)?;
        let id = first(&start);
        // With the whole text replaced nobody knows the runs of the file that the rear half had.
        let split = doc.edit(start.version(), |tx| {
            tx.replace(id, Object::Paragraph("abcdxf".into()))?;
            tx.split_paragraph(id, 3).map(drop)
        })?;
        let saved = package.encode(&split);
        if refused {
            assert_eq!(saved, Err(crate::Error::Unrepresentable));
        } else {
            let (copy, _) = Package::open(&saved?)?;
            let (_, paragraphs) = letters(copy.parts.text(MAIN)?)?;
            assert_eq!(paragraphs[..2], ["abc", "dxf"]);
        }
        let undone = doc.undo(split.version())?;
        assert_eq!(main_part(&package, &undone)?, source);
    }
    Ok(())
}

#[test]
fn a_cut_at_a_content_control_leaves_it_whole() -> Result<()> {
    let control = format!(
        r#"<w:sdt><w:sdtPr><w:id w:val="9"/><w:text/></w:sdtPr><w:sdtContent>{}</w:sdtContent></w:sdt>"#,
        text("two", "def")
    );
    let body = format!(
        "<w:p>{}{control}{}</w:p><w:p/>",
        text("one", "abc"),
        text("last", "ghi")
    );
    let (package, doc) = open(&body)?;
    let start = doc.snapshot()?;
    let id = first(&start);
    assert_eq!(
        start.model().capability(id)?,
        eoc_model::Capability::Editable
    );
    let known = letters(&main_part(&package, &start)?)?.0;
    for (at, expected) in [
        (2, ["ab", "cdefghi"]),
        (3, ["abc", "defghi"]),
        (6, ["abcdef", "ghi"]),
    ] {
        let now = doc.snapshot()?;
        let split = doc.edit(now.version(), |tx| tx.split_paragraph(id, at).map(drop))?;
        let saved = main_part(&package, &split)?;
        let (found, paragraphs) = letters(&saved)?;
        assert_eq!(
            (&found, &paragraphs[..2]),
            (&known, &expected.map(String::from)[..])
        );
        assert_eq!(saved.matches("<w:sdt>").count(), 1);
        doc.undo(split.version())?;
    }
    Ok(())
}
