//! Moved text that is edited and decided. Word 16.0.20625 gave the expected results.
use super::ends::{by, open, run};
use super::*;
use eoc_model::{EditTarget, Snapshot};

fn range(tag: &str, name: &str, body: &str) -> String {
    let data = by("First").replace(r#"w:id="1""#, r#"w:id="7""#);
    format!(r#"<w:{tag}RangeStart {data} w:name="{name}"/>{body}<w:{tag}RangeEnd w:id="7"/>"#)
}

fn moved(tag: &str, text: &str) -> String {
    format!("<w:{tag} {}>{}</w:{tag}>", by("First"), run(text))
}

/// "twotwo " goes from the first to the second paragraph, and "Whole" goes behind "Six".
fn body() -> String {
    let p = |inner: &str| format!("<w:p>{inner}</w:p>");
    let whole = |tag: &str| {
        let data = by("First").replace(r#"w:id="1""#, r#"w:id="8""#);
        let end = format!("<w:pPr><w:rPr><w:{tag} {}/></w:rPr></w:pPr>", by("First"));
        let start = format!(r#"<w:{tag}RangeStart {data} w:name="b"/>"#);
        let text = moved(tag, "Whole");
        format!(r#"<w:p>{end}{start}{text}</w:p><w:{tag}RangeEnd w:id="8"/>"#)
    };
    let away = range("moveFrom", "a", &moved("moveFrom", "twotwo "));
    let here = range("moveTo", "a", &moved("moveTo", "twotwo "));
    [
        p(&[run("One "), away, run("three")].concat()),
        p(&[run("Four "), here, run("five")].concat()),
        whole("moveFrom"),
        p(&run("Six")),
        whole("moveTo"),
        p(&run("Seven")),
    ]
    .concat()
}

/// The final text and the entries by kind, author and text.
fn state(snapshot: &Snapshot) -> Result<(String, Vec<String>)> {
    let model = snapshot.model();
    let (mut lines, mut list) = (Vec::new(), BTreeMap::<(RevisionId, u8), String>::new());
    let mut order = Vec::new();
    for &id in model.order() {
        let text = model_text(model, id)?;
        lines.push(text.to_owned());
        let revisions = model.revisions(id)?;
        let mut add = |mark: &ReviewMark, kind: u8, text: &str| {
            let key = (mark.id, kind);
            let entry = list.entry(key).or_insert_with(|| {
                order.push(key);
                format!("{kind} {} ", mark.author)
            });
            entry.push_str(text);
        };
        for part in review_parts(text, model.text_formats(id)?, revisions) {
            if let Some(mark) = part.arrived() {
                add(mark, 15, &part.text);
            }
            if let Some(mark) = part.inserted.as_ref().filter(|mark| !mark.moved) {
                add(mark, 1, &part.text);
            }
            if let Some(mark) = &part.removed {
                add(mark, if mark.moved { 14 } else { 2 }, &part.text);
            }
        }
        let end = review_end(revisions);
        for (mark, kinds) in [(&end.inserted, [1, 15]), (&end.removed, [2, 14])] {
            if let Some(mark) = mark {
                add(mark, kinds[usize::from(mark.moved)], "|");
            }
        }
    }
    let list = order.iter().filter_map(|key| list.get(key).cloned());
    Ok((lines.join("|"), list.collect()))
}

enum Edit {
    Plain(Range<usize>, &'static str),
    Tracked(Range<usize>, &'static str),
}
use Edit::{Plain, Tracked};

#[test]
fn moved_text_is_edited_decided_and_saved() -> Result<()> {
    const ALL: &str = "One three|Four twotwo five|Six|Whole|Seven";
    const BACK: &str = "One twotwo three|Four five|Whole|Six|Seven";
    for (edit, list, accepted, rejected) in [
        (
            Plain(0..0, ""),
            "14 First twotwo , 15 First twotwo ",
            ALL,
            BACK,
        ),
        (
            Plain(8..8, "x"),
            "14 First twotwo , 15 First twoxtwo ",
            "One three|Four twoxtwo five|Six|Whole|Seven",
            "One twoxtwo three|Four five|Whole|Six|Seven",
        ),
        (
            Plain(6..8, ""),
            "14 First twotwo , 15 First ttwo ",
            "One three|Four ttwo five|Six|Whole|Seven",
            "One ttwo three|Four five|Whole|Six|Seven",
        ),
        (
            Plain(5..12, ""),
            "2 First twotwo ",
            "One three|Four five|Six|Whole|Seven",
            BACK,
        ),
        (
            Plain(5..5, "x"),
            "14 First twotwo , 15 First twotwo ",
            "One three|Four xtwotwo five|Six|Whole|Seven",
            "One twotwo three|Four xfive|Whole|Six|Seven",
        ),
        (
            Plain(12..12, "x"),
            "14 First twotwo , 15 First twotwo ",
            "One three|Four twotwo xfive|Six|Whole|Seven",
            "One twotwo three|Four xfive|Whole|Six|Seven",
        ),
        (
            Tracked(8..8, "x"),
            "14 First twotwo , 15 First twoxtwo , 1 me x",
            "One three|Four twoxtwo five|Six|Whole|Seven",
            BACK,
        ),
        (
            Tracked(6..8, ""),
            "14 First twotwo , 15 First twotwo , 2 me wo",
            "One three|Four ttwo five|Six|Whole|Seven",
            BACK,
        ),
        (
            Tracked(2..14, ""),
            "14 First twotwo , 2 me ur twotwo fi, 15 First twotwo ",
            "One three|Fove|Six|Whole|Seven",
            BACK,
        ),
    ] {
        let (book, doc) = open(&body())?;
        let start = doc.snapshot()?;
        let ids = start.model().order().to_vec();
        for &id in &ids {
            assert_eq!(start.model().capability(id)?, Capability::Editable);
        }
        let target = EditTarget::Object(ids[1]);
        let edited = doc.edit(start.version(), |tx| match &edit {
            Plain(bytes, text) => tx.replace_utf8(target, &[(bytes.clone(), text)]),
            Tracked(bytes, text) => tx
                .track_text(ids[1], bytes.clone(), text, "me", Some(10_000))
                .map(drop),
        })?;
        let (text, entries) = state(&edited)?;
        let whole = ", 14 First Whole|, 15 First Whole|";
        assert_eq!(entries.join(", "), [list, whole].concat(), "{text}");
        let (again, copy) = Package::open(&book.encode(&edited)?)?;
        assert_eq!(state(&copy.snapshot()?)?, (text.clone(), entries));
        for (book, doc) in [(&book, &doc), (&again, &copy)] {
            for (decision, expected) in [
                (ReviewDecision::Accept, accepted),
                (ReviewDecision::Reject, rejected),
            ] {
                let now = doc.snapshot()?;
                let decided = doc.review(now.version(), None, decision)?;
                let expected = (expected.to_owned(), Vec::new());
                assert_eq!(state(&decided)?, expected, "{text} {decision:?}");
                let saved = book.encode(&decided);
                let saved = saved.unwrap_or_else(|error| panic!("{text} {decision:?}: {error:?}"));
                let (last, found) = Package::open(&saved)?;
                assert_eq!(state(&found.snapshot()?)?, expected, "{text} {decision:?}");
                let xml = part(&last, MAIN)?;
                assert!(
                    !xml.contains("<w:move") && !xml.contains("w:author"),
                    "{xml}"
                );
                doc.undo(decided.version())?;
            }
        }
    }
    Ok(())
}
