//! ECMA-376-1 §17.11: note paragraphs take the same properties as body paragraphs.
use super::*;
use crate::word::sections::one;
use crate::word::{Paragraph, flow, properties};
use eoc_model::{
    Format, NoteParagraph, NoteRule, NoteRules, ParagraphFlow, TextFormat, UnreadKind, UnreadPlace,
};

const NOTE_KINDS: [notes::Kind; 2] = [notes::Kind::Foot, notes::Kind::End];

fn paragraph(p: Node<'_, '_>, w: &str, start: usize) -> Result<NoteParagraph> {
    let mut result = NoteParagraph {
        start,
        alignment: properties::paragraph(p, w).alignment,
        ..NoteParagraph::default()
    };
    if let Some(pr) = one(p, w, "pPr")? {
        result.flow = flow::read_style(pr, w, None)?;
        result.style = one(pr, w, "pStyle")?
            .and_then(|node| node.attribute((w, "val")))
            .filter(|key| !key.trim().is_empty())
            .map(str::to_owned);
    }
    Ok(result)
}

/// `at` is where the text starts in the body and how much of the paragraph it leaves out.
pub(super) fn read(
    p: Node<'_, '_>,
    w: &str,
    source: &Paragraph<'_, '_>,
    at: (usize, usize),
    format: &mut NoteFormat,
    remaining: &mut usize,
) -> Result<()> {
    charge(remaining, size_of::<NoteParagraph>())?;
    format.paragraphs.push(paragraph(p, w, at.0)?);
    for group in source
        .segments
        .chunk_by(|a, b| a.node.parent_element() == b.node.parent_element())
    {
        let start = group[0].bytes.start.max(at.1);
        let end = group[group.len() - 1].bytes.end;
        let Some(pr) = group[0]
            .node
            .parent_element()
            .map(|run| one(run, w, "rPr"))
            .transpose()?
            .flatten()
            .filter(|_| start < end)
        else {
            continue;
        };
        let value = properties::read_format(pr, w)?;
        if value != Format::default() {
            charge(
                remaining,
                size_of::<TextFormat>() + properties::format_bytes(&value),
            )?;
            format.runs.push(TextFormat {
                bytes: at.0 + start - at.1..at.0 + end - at.1,
                format: value,
            });
        }
    }
    Ok(())
}

fn plain(paragraph: &NoteParagraph) -> bool {
    paragraph.style.is_none()
        && paragraph.alignment.is_none()
        && paragraph.flow == ParagraphFlow::default()
}

/// Unformatted paragraphs, one per body line, need no description.
pub(super) fn simplify(format: &mut NoteFormat, body: &str) {
    if format.paragraphs.iter().all(plain) && format.paragraphs.len() == body.split('\n').count() {
        format.paragraphs.clear();
    }
}

#[derive(Default)]
pub(super) struct Output {
    pub properties: String,
    pub runs: String,
}

fn paragraph_xml(paragraph: &NoteParagraph, w: &str) -> Result<String> {
    if plain(paragraph) {
        return Ok(String::new());
    }
    let mut source = format!(r#"<w:p xmlns:w="{w}"><w:pPr>"#);
    if let Some(key) = &paragraph.style {
        source.push_str(&format!(r#"<w:pStyle w:val="{}"/>"#, attribute(key)?));
    }
    if let Some(alignment) = paragraph.alignment {
        let name = match alignment {
            eoc_model::Alignment::Start => "start",
            eoc_model::Alignment::Center => "center",
            eoc_model::Alignment::End => "end",
            eoc_model::Alignment::Justify => "both",
            eoc_model::Alignment::Distribute => "distribute",
        };
        source.push_str(&format!(r#"<w:jc w:val="{name}"/>"#));
    }
    source.push_str("</w:pPr></w:p>");
    let document = xml::parse(&source)?;
    let pr = document
        .root_element()
        .first_element_child()
        .ok_or(Error::InvalidXml)?;
    let mut edits = Edits::default();
    flow::write_style(
        pr,
        w,
        &ParagraphFlow::default(),
        &paragraph.flow,
        &mut edits,
    )?;
    let result = edits.apply(&source)?;
    let written = xml::parse(&result)?;
    if self::paragraph(written.root_element(), w, paragraph.start)? != *paragraph {
        return Err(Error::Unrepresentable);
    }
    let pr = written
        .root_element()
        .first_element_child()
        .ok_or(Error::InvalidXml)?;
    Ok(result[pr.range()].to_owned())
}

fn run_xml(text: &str, format: Option<&Format>, w: &str) -> Result<String> {
    let content = crate::word::content("w:", text)?;
    let Some(format) = format else {
        return Ok(format!("<w:r>{content}</w:r>"));
    };
    let source = format!(r#"<w:rPr xmlns:w="{w}"/>"#);
    let root = xml::parse(&source)?;
    let inner = properties::render_format(root.root_element(), w, format)?;
    let raw = format!(r#"<w:rPr xmlns:w="{w}">{inner}</w:rPr>"#);
    if properties::read_format(xml::parse(&raw)?.root_element(), w)? != *format {
        return Err(Error::Unrepresentable);
    }
    Ok(format!("<w:r>{raw}{content}</w:r>"))
}

pub(super) fn paragraphs(note: &Note, w: &str) -> Result<Vec<Output>> {
    let body = &note.body;
    let implied: Vec<_>;
    let sources = if note.format.paragraphs.is_empty() {
        implied = std::iter::once(0)
            .chain(body.match_indices('\n').map(|(at, _)| at + 1))
            .map(|start| NoteParagraph {
                start,
                ..NoteParagraph::default()
            })
            .collect();
        &implied
    } else {
        &note.format.paragraphs
    };
    let mut result = Vec::with_capacity(sources.len());
    let mut size = 0;
    let mut runs = note.format.runs.iter().peekable();
    for (index, source) in sources.iter().enumerate() {
        let end = sources
            .get(index + 1)
            .map_or(body.len(), |next| next.start - 1);
        let mut output = Output {
            properties: paragraph_xml(source, w)?,
            ..Output::default()
        };
        let mut at = source.start;
        while let Some(run) = runs.next_if(|run| run.bytes.start < end) {
            if run.bytes.end > end {
                return Err(Error::Unrepresentable);
            }
            if at < run.bytes.start {
                output
                    .runs
                    .push_str(&run_xml(&body[at..run.bytes.start], None, w)?);
            }
            output
                .runs
                .push_str(&run_xml(&body[run.bytes.clone()], Some(&run.format), w)?);
            at = run.bytes.end;
        }
        if at < end {
            output.runs.push_str(&run_xml(&body[at..end], None, w)?);
        }
        size += output.properties.len() + output.runs.len();
        if size > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        result.push(output);
    }
    Ok(result)
}

/// A paragraph of a separator, and the text in it that is not drawn.
fn separator(
    model: &Model,
    p: Node<'_, '_>,
    w: &str,
) -> Result<(NoteRule, Option<std::ops::Range<usize>>)> {
    let (alignment, flow, mut format) = model.resolved_note(&paragraph(p, w, 0)?)?;
    let shown = |n: &Node<'_, '_>| n.tag_name().namespace() == Some(w) && xml::selected(*n);
    let sign = p
        .descendants()
        .find(|n| shown(n) && matches!(n.tag_name().name(), "separator" | "continuationSeparator"));
    // The paragraph mark adds nothing beside a sign, not even a height of its own.
    if let Some(run) = sign.and_then(|n| n.parent_element())
        && let Some(pr) = one(run, w, "rPr")?
    {
        format.overlay(&properties::read_format(pr, w)?);
    }
    let text = p.descendants().any(|n| {
        shown(&n) && n.tag_name().name() == "t" && n.text().is_some_and(|t| !t.is_empty())
    });
    Ok((
        NoteRule {
            flow,
            format,
            alignment,
            blank: sign.is_none(),
        },
        text.then(|| p.range()),
    ))
}

impl<'a> Reader<'a> {
    /// Record the separators after the styles, since their height follows from both.
    pub(in crate::word) fn separators(
        &mut self,
        book: &Opc<'a>,
        model: &mut Model,
        remaining: &mut usize,
        opens: bool,
    ) -> Result<()> {
        let w = book.class.word();
        let named = notes::named(book)?;
        let mut rules = NoteRules::default();
        for kind in NOTE_KINDS {
            for (tag, continued) in [("separator", false), ("continuationSeparator", true)] {
                let target = match (kind, continued) {
                    (notes::Kind::Foot, false) => &mut rules.footnote,
                    (notes::Kind::Foot, true) => &mut rules.footnote_continuation,
                    (notes::Kind::End, false) => &mut rules.endnote,
                    (notes::Kind::End, true) => &mut rules.endnote_continuation,
                };
                let Some(note) = self.notes.special(book, kind, tag, &named[kind as usize])? else {
                    continue;
                };
                let Some(note) = note else {
                    target.push(model.own_separator()?);
                    continue;
                };
                let mut words = Vec::new();
                for p in xml::children(note).filter(|n| n.has_tag_name((w, "p"))) {
                    charge(remaining, size_of::<NoteRule>())?;
                    let (rule, text) = separator(model, p, w)?;
                    target.push(rule);
                    words.extend(text);
                }
                if opens && !words.is_empty() {
                    let part = self.notes.path(kind).ok_or(Error::InvalidPackage)?;
                    let recorder = crate::word::unread::Recorder::new(part);
                    for bytes in words {
                        let item = crate::word::unread::Found::unplaced(UnreadKind::Note, bytes);
                        recorder.add(model, UnreadPlace::After(None), item)?;
                    }
                }
            }
        }
        if rules != NoteRules::default() {
            let mut settings = model.word_settings().clone();
            settings.note_rules = rules;
            model.set_word_settings(settings)?;
        }
        Ok(())
    }
}
