//! All changes of a file accepted or rejected, compared with the copies that Word saved.
use super::*;
use eoc_model::{ParagraphFlow, ParagraphFormat};

#[derive(Debug, PartialEq)]
struct Line {
    text: String,
    style: Option<String>,
    format: ParagraphFormat,
    flow: ParagraphFlow,
    list: Option<(u8, Vec<String>)>,
    runs: Vec<(Range<usize>, Format)>,
}

fn lines(model: &Model) -> Result<Vec<Line>> {
    let mut lines = Vec::new();
    for &id in model.order() {
        assert!(model.revisions(id)?.is_empty());
        assert_eq!(model.capability(id)?, Capability::Editable);
        let mut flow = model.paragraph_properties(id)?.flow.clone();
        let list = flow.numbering.take();
        let style = match model.object_style(id)? {
            Some(style) => model.named_style(style)?.map(|s| s.key.clone()),
            None => None,
        };
        let mut runs: Vec<(Range<usize>, Format)> = Vec::new();
        for run in model.text_formats(id)? {
            match runs.last_mut() {
                Some((bytes, format)) if bytes.end == run.bytes.start && *format == run.format => {
                    bytes.end = run.bytes.end;
                }
                _ => runs.push((run.bytes.clone(), run.format.clone())),
            }
        }
        lines.push(Line {
            text: model_text(model, id)?.to_owned(),
            style,
            format: model.paragraph_format(id)?,
            flow,
            list: list.map(|n| {
                (
                    n.level,
                    n.levels.iter().map(|l| l.pattern.clone()).collect(),
                )
            }),
            runs,
        });
    }
    Ok(lines)
}

macro_rules! case {
    ($name:literal) => {
        (
            $name,
            include_bytes!(concat!(
                "../../../../../../tests/fixtures/review/",
                $name,
                ".docx"
            ))
            .as_slice(),
            include_bytes!(concat!(
                "../../../../../../tests/fixtures/review/",
                $name,
                "-accept.docx"
            ))
            .as_slice(),
            include_bytes!(concat!(
                "../../../../../../tests/fixtures/review/",
                $name,
                "-reject.docx"
            ))
            .as_slice(),
        )
    };
}

#[test]
fn accepting_and_rejecting_everything_gives_what_word_gives() -> Result<()> {
    for (name, source, accepted, rejected) in [
        case!("empty-first"),
        case!("format-and-text"),
        case!("last"),
        case!("mark"),
        case!("mark-and-head"),
        case!("mark-and-tail"),
        case!("new-paragraph"),
        case!("paragraph-format"),
        case!("split"),
        case!("two-marks"),
        case!("whole-first"),
        case!("whole-second"),
    ] {
        for (decision, answer) in [
            (ReviewDecision::Accept, accepted),
            (ReviewDecision::Reject, rejected),
        ] {
            let (book, doc) = Package::open(source)?;
            let start = doc.snapshot()?;
            let decided = doc.review(start.version(), None, decision)?;
            let saved = book.encode(&decided)?;
            let (copy, again) = Package::open(&saved)?;
            let (_, word) = Package::open(answer)?;
            assert_eq!(
                lines(again.snapshot()?.model())?,
                lines(word.snapshot()?.model())?,
                "{name} {decision:?}"
            );
            let xml = part(&copy, MAIN)?;
            assert!(!xml.contains("Change") && !xml.contains("<w:ins") && !xml.contains("<w:del"));
        }
    }
    Ok(())
}
