mod beside;
mod edges;
mod edits;
mod ends;
mod foreign;
mod moves;
mod office;
mod remarks;
mod rows;

use super::*;
use crate::Conformance::{Strict, Transitional};
use crate::{Conformance, DocumentApp, FileFormat, Package};
use eoc_model::{Capability, ReviewDecision};

const MAIN: &str = "word/document.xml";
const RELS: &str = "word/_rels/document.xml.rels";
const AUTHOR: &str = "EOC";
const OLD: &str = "初版往返校验文本";
const NEW: &str = "修订后往返校验文本";
const TIME: i64 = 1_700_000_000_123;

fn part<'a>(book: &'a Package, name: &str) -> Result<&'a str> {
    std::str::from_utf8(book.part(name)?).map_err(|_| Error::InvalidXml)
}

fn fixture(class: Conformance, body: &str) -> Result<Parts> {
    let mut parts = crate::opc::blank(DocumentApp::Doc, class)?;
    let source = parts.text(MAIN)?.to_owned();
    let (head, mut tail) = source.split_once("<w:p/>").ok_or(Error::InvalidPackage)?;
    if body.ends_with("</w:sectPr>") {
        tail = "</w:body></w:document>";
    }
    let source = [head, body, tail].concat();
    parts.set(MAIN, source)?;
    Ok(parts)
}

#[test]
fn replacements_preserve_deleted_format_and_restore_the_original_text_on_rejection() -> Result<()> {
    for class in [Strict, Transitional] {
        let (book, doc) = Package::create(FileFormat::Docx(class))?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let bold = Format {
            bold: Some(true),
            ..Format::default()
        };
        let original = doc.edit(start.version(), |tx| {
            tx.replace(id, Object::Paragraph(OLD.into()))?;
            tx.set_text_format(id, 0..OLD.len(), bold.clone())
        })?;
        let edited = doc.track_text(
            original.version(),
            id,
            0..OLD.len(),
            NEW,
            AUTHOR,
            Some(TIME),
        )?;
        let (copy, opened) = Package::open(&book.encode(&edited)?)?;
        let xml = part(&copy, MAIN)?;
        assert!(xml.contains("<w:del ") && xml.contains("<w:delText ") && xml.contains("<w:ins "));
        let check = opened.snapshot()?;
        let id = check.model().order()[0];
        assert_eq!(model_text(check.model(), id)?, NEW);
        assert_eq!(check.model().capability(id)?, Capability::Editable);
        let revisions = check.model().revisions(id)?;
        assert_eq!(revisions.len(), 2);
        assert_eq!(revisions[0].bytes, 0..0);
        assert_eq!(
            revisions[0].kind,
            RevisionKind::Deletion {
                text: OLD.into(),
                formats: vec![TextFormat {
                    bytes: 0..OLD.len(),
                    format: bold.clone()
                }]
            }
        );
        assert_eq!(revisions[1].kind, RevisionKind::Insertion);
        assert_eq!(revisions[1].bytes, 0..NEW.len());
        for item in revisions {
            assert_eq!(item.author, AUTHOR);
            assert_eq!(item.created_unix_ms, Some(TIME));
        }
        let accepted = opened.review(
            check.version(),
            Some(revisions[0].id),
            ReviewDecision::Accept,
        )?;
        assert_eq!(accepted.model().revisions(id)?.len(), 1);
        let (one, _) = Package::open(&copy.encode(&accepted)?)?;
        assert!(!part(&one, MAIN)?.contains("<w:del "));
        let undo = opened.undo(accepted.version())?;
        let rejected = opened.review(undo.version(), None, ReviewDecision::Reject)?;
        let (plain, again) = Package::open(&copy.encode(&rejected)?)?;
        let current = again.snapshot()?;
        let id = current.model().order()[0];
        assert_eq!(model_text(current.model(), id)?, OLD);
        assert_eq!(
            current.model().text_formats(id)?,
            [TextFormat {
                bytes: 0..OLD.len(),
                format: bold
            }]
        );
        assert!(current.model().revisions(id)?.is_empty());
        assert!(!part(&plain, MAIN)?.contains("<w:ins "));
    }
    Ok(())
}

#[test]
fn one_format_edit_over_different_runs_is_one_change_beside_another_one() -> Result<()> {
    for class in [Strict, Transitional] {
        let text = "123456";
        let bold = Format {
            bold: Some(true),
            ..Format::default()
        };
        let italic = Format {
            italic: Some(true),
            ..Format::default()
        };
        let red = Format {
            color_rgb: Some([255, 0, 0]),
            ..Format::default()
        };
        let (book, doc) = Package::create(FileFormat::Docx(class))?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let original = doc.edit(start.version(), |tx| {
            tx.replace(id, Object::Paragraph(text.into()))?;
            tx.set_text_format(id, 0..2, bold.clone())?;
            tx.set_text_format(id, 2..4, italic.clone())
        })?;
        let coloured = doc.track_format(
            original.version(),
            id,
            0..4,
            red.clone(),
            AUTHOR,
            Some(TIME),
        )?;
        let tracked = doc.track_format(
            coloured.version(),
            id,
            4..6,
            bold.clone(),
            AUTHOR,
            Some(TIME),
        )?;
        let (copy, opened) = Package::open(&book.encode(&tracked)?)?;
        let document = xml::parse(part(&copy, MAIN)?)?;
        let markers: Vec<_> = document
            .descendants()
            .filter(|n| n.has_tag_name((class.word(), "rPrChange")))
            .collect();
        assert_eq!(markers.len(), 3);
        assert_ne!(
            number(markers[0], class.word())?,
            number(markers[1], class.word())?
        );
        let check = opened.snapshot()?;
        let id = check.model().order()[0];
        let entries = check.model().revisions(id)?;
        assert_eq!(entries.len(), 2);
        // Word shows one entry here, although the runs had different formats before.
        let previous = [(0..2, &bold), (2..4, &italic)].map(|(bytes, format)| TextFormat {
            bytes,
            format: format.clone(),
        });
        for (entry, bytes, previous) in [
            (&entries[0], 0..4, previous.to_vec()),
            (&entries[1], 4..6, Vec::new()),
        ] {
            assert_eq!(entry.bytes, bytes);
            assert_eq!(entry.created_unix_ms, Some(TIME));
            assert_eq!(entry.author, AUTHOR);
            assert_eq!(entry.kind, RevisionKind::formatting(previous));
        }
        let accepted =
            opened.review(check.version(), Some(entries[0].id), ReviewDecision::Accept)?;
        let decided = opened.review(
            accepted.version(),
            Some(entries[1].id),
            ReviewDecision::Reject,
        )?;
        let (out, reopened) = Package::open(&copy.encode(&decided)?)?;
        assert!(!part(&out, MAIN)?.contains("rPrChange"));
        let final_state = reopened.snapshot()?;
        let key = final_state.model().order()[0];
        assert_eq!(
            final_state.model().text_formats(key)?,
            [
                TextFormat {
                    bytes: 0..2,
                    format: Format {
                        color_rgb: red.color_rgb,
                        ..bold
                    }
                },
                TextFormat {
                    bytes: 2..4,
                    format: Format {
                        color_rgb: red.color_rgb,
                        ..italic
                    }
                }
            ]
        );
        let undo = opened.undo(decided.version())?;
        let undo = opened.undo(undo.version())?;
        let rejected = opened.review(undo.version(), None, ReviewDecision::Reject)?;
        assert_eq!(
            rejected.model().text_formats(id)?,
            original.model().text_formats(original.model().order()[0])?
        );
    }
    Ok(())
}

#[test]
fn source_and_destination_of_a_move_keep_one_identity_across_body_batches() -> Result<()> {
    for class in [Strict, Transitional] {
        let (book, doc) = Package::create(FileFormat::Docx(class))?;
        let base = doc.snapshot()?;
        let first = base.model().order()[0];
        let old = doc.edit(base.version(), |tx| {
            tx.replace(first, Object::Paragraph(OLD.into()))?;
            tx.insert(Object::Paragraph("9".into()))?;
            Ok(())
        })?;
        let second = old.model().order()[1];
        let moved = doc.track_move(
            old.version(),
            first,
            0..OLD.len(),
            (second, 1),
            AUTHOR,
            Some(TIME),
        )?;
        let (mut copy, opened) = Package::open_first_bytes(&book.encode(&moved)?, 1)?;
        let partial = opened.snapshot()?;
        assert_eq!(partial.model().order().len(), 1);
        let from = partial.model().order()[0];
        let key = partial.model().revisions(from)?[0].id;
        let batch = copy.prepare_load(1)?.ok_or(Error::InvalidPackage)?;
        copy.publish_load(&opened, batch)?;
        let state = opened.snapshot()?;
        state.model().validate_revisions()?;
        let to = state.model().order()[1];
        assert_eq!(state.model().revisions(to)?[0].id, key);
        assert_eq!(state.model().revisions(to)?[0].kind, RevisionKind::MoveTo);
        assert_eq!(model_text(state.model(), from)?, "");
        assert_eq!(model_text(state.model(), to)?, format!("9{OLD}"));
        let xml = part(&copy, MAIN)?;
        for tag in [
            "moveFromRangeStart",
            "moveFrom",
            "moveFromRangeEnd",
            "moveToRangeStart",
            "moveTo",
            "moveToRangeEnd",
        ] {
            assert!(xml.contains(&format!("<w:{tag} ")));
        }
        let rejected = opened.review(state.version(), Some(key), ReviewDecision::Reject)?;
        let (restored, again) = Package::open(&copy.encode(&rejected)?)?;
        let read = again.snapshot()?;
        assert_eq!(model_text(read.model(), read.model().order()[0])?, OLD);
        assert_eq!(model_text(read.model(), read.model().order()[1])?, "9");
        assert!(!part(&restored, MAIN)?.contains("moveFrom"));
        let undo = opened.undo(rejected.version())?;
        let accepted = opened.review(undo.version(), Some(key), ReviewDecision::Accept)?;
        assert_eq!(model_text(accepted.model(), from)?, "");
        assert_eq!(model_text(accepted.model(), to)?, format!("9{OLD}"));
        assert!(
            accepted.model().revisions(from)?.is_empty()
                && accepted.model().revisions(to)?.is_empty()
        );
    }
    Ok(())
}

#[test]
fn replies_preserve_parent_indices_and_resolving_a_thread_does_not_rewrite_the_body() -> Result<()>
{
    for class in [Strict, Transitional] {
        let (book, doc) = Package::create(FileFormat::Docx(class))?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let author = AUTHOR.to_owned();
        let text = format!("1{OLD}2");
        let draft = doc.edit(start.version(), |tx| {
            tx.replace(id, Object::Paragraph(text.clone()))?;
            let root = tx.insert_comment(Comment {
                target: CommentTarget::Text {
                    paragraph: id,
                    bytes: 1..1 + OLD.len(),
                },
                author: author.clone(),
                created_unix_ms: TIME,
                text: format!("{OLD}\n{NEW}"),
            })?;
            let first = tx.reply_to_comment(
                root,
                CommentReply {
                    author: author.clone(),
                    created_unix_ms: TIME + 1,
                    text: "1".into(),
                    parent: None,
                },
            )?;
            tx.reply_to_comment(
                root,
                CommentReply {
                    author: author.clone(),
                    created_unix_ms: TIME + 2,
                    text: "2".into(),
                    parent: Some(first),
                },
            )?;
            tx.set_comment_resolved(root, true)
        })?;
        let (copy, opened) = Package::open(&book.encode(&draft)?)?;
        let state = opened.snapshot()?;
        let id = state.model().order()[0];
        assert_eq!(model_text(state.model(), id)?, text);
        let (cid, original) = state
            .model()
            .comments()
            .next()
            .ok_or(Error::InvalidPackage)?;
        assert_eq!(state.model().comments().count(), 1);
        assert_eq!(
            original.target,
            CommentTarget::Text {
                paragraph: id,
                bytes: 1..1 + OLD.len()
            }
        );
        assert_eq!(original.created_unix_ms, TIME);
        assert_eq!(original.text, format!("{OLD}\n{NEW}"));
        let thread = state.model().comment_thread(cid)?;
        assert!(thread.resolved);
        assert_eq!(thread.replies.len(), 2);
        assert_eq!(thread.replies[0].parent, None);
        assert_eq!(thread.replies[1].parent, Some(0));
        let comments = "word/comments1.xml";
        let extended = "word/commentsExtended1.xml";
        let main = part(&copy, MAIN)?;
        assert!(main.contains("<w:commentRangeStart ") && main.contains("<w:commentRangeEnd "));
        assert!(main.contains("<w:commentReference "));
        let ext = part(&copy, extended)?;
        assert_eq!(ext.matches("w15:paraIdParent=").count(), 2);
        assert_eq!(ext.matches(r#"w15:done="1""#).count(), 1);
        let second = opened.edit(state.version(), |tx| tx.set_comment_resolved(cid, false))?;
        let (updated, reopened) = Package::open(&copy.encode(&second)?)?;
        assert_eq!(copy.part(MAIN)?, updated.part(MAIN)?);
        assert_eq!(copy.part(RELS)?, updated.part(RELS)?);
        assert_eq!(copy.part(comments)?, updated.part(comments)?);
        assert_eq!(
            part(&updated, extended)?,
            ext.replace(r#"w15:done="1""#, r#"w15:done="0""#)
        );
        let before = reopened.snapshot()?;
        let cid = before
            .model()
            .comments()
            .next()
            .ok_or(Error::InvalidPackage)?
            .0;
        assert!(!before.model().comment_thread(cid)?.resolved);
        let deleted = reopened.edit(before.version(), |tx| tx.remove_comment(cid).map(drop))?;
        let (plain, after) = Package::open(&updated.encode(&deleted)?)?;
        assert_eq!(after.snapshot()?.model().comments().count(), 0);
        assert!(!part(&plain, MAIN)?.contains("commentReference"));
        assert!(!part(&plain, comments)?.contains(OLD));
        let undo = reopened.undo(deleted.version())?;
        let (restored, _) = Package::open(&updated.encode(&undo)?)?;
        assert_eq!(restored.part(MAIN)?, updated.part(MAIN)?);
        assert_eq!(restored.part(extended)?, updated.part(extended)?);
    }
    Ok(())
}

#[test]
fn reply_to_a_classic_comment_binds_the_last_paragraph_and_leaves_unknown_metadata_intact()
-> Result<()> {
    let body = r#"<w:p><w:commentRangeStart w:id="7"/><w:r><w:t>1</w:t></w:r><w:commentRangeEnd w:id="7"/><w:r><w:commentReference w:id="7"/></w:r></w:p>"#;
    let unrelated = r#"<w:comment w:id="8" w:author="EOC" w:date="2024-01-01T00:00:00Z"><w:p><w:r><w:t>X</w:t></w:r></w:p></w:comment>"#;
    for class in [Strict, Transitional] {
        let mut parts = fixture(class, body)?;
        let original = parts.clone();
        let markup = format!(
            r#"<w:comments xmlns:w="{}" xmlns:x="urn:test"><w:comment w:id="7" w:author="EOC" w:date="2024-01-01T00:00:00Z" x:k="4"><w:p><w:r><w:annotationRef/><w:t>1</w:t></w:r></w:p><w:p><w:r><w:t>2</w:t></w:r></w:p></w:comment>{unrelated}</w:comments>"#,
            class.word()
        );
        crate::opc::attach_word_xml(&Opc::open(&original)?, &mut parts, "comments", markup)?;
        let (book, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let (id, root) = base
            .model()
            .comments()
            .next()
            .ok_or(Error::InvalidPackage)?;
        assert_eq!(root.text, "1\n2");
        let changed = doc.edit(base.version(), |tx| {
            tx.reply_to_comment(
                id,
                CommentReply {
                    author: AUTHOR.into(),
                    text: NEW.into(),
                    created_unix_ms: TIME,
                    parent: None,
                },
            )?;
            Ok(())
        })?;
        let (copy, opened) = Package::open(&book.encode(&changed)?)?;
        // Word shows an answer only when the text has a mark for it.
        let marked = |key: i64| {
            [
                format!(r#"<w:commentRangeStart w:id="{key}"/>"#),
                format!(r#"<w:commentRangeEnd w:id="{key}"/>"#),
                format!(r#"<w:r><w:commentReference w:id="{key}"/></w:r>"#),
            ]
        };
        let mut text = part(&copy, MAIN)?.replace(r#" xml:space="preserve""#, "");
        for mark in marked(0) {
            assert_eq!(text.matches(&mark).count(), 1, "{text}");
            text = text.replace(&mark, "");
        }
        assert_eq!(text, part(&book, MAIN)?);
        let xml = part(&copy, "word/comments1.xml")?;
        assert!(xml.contains(unrelated) && xml.contains(r#"x:k="4""#));
        let tree = xml::parse(xml)?;
        let first = tree.root_element().first_element_child().unwrap();
        let w14 = "http://schemas.microsoft.com/office/word/2010/wordml";
        assert!(
            !first
                .first_element_child()
                .unwrap()
                .has_attribute((w14, "paraId"))
        );
        let tag = first
            .last_element_child()
            .unwrap()
            .attribute((w14, "paraId"))
            .unwrap();
        assert!(
            part(&copy, "word/commentsExtended1.xml")?
                .contains(&format!(r#"w15:paraIdParent="{tag}""#))
        );
        let state = opened.snapshot()?;
        let id = state
            .model()
            .comments()
            .next()
            .ok_or(Error::InvalidPackage)?
            .0;
        let replies = &state.model().comment_thread(id)?.replies;
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].text, NEW);
        let deleted = opened.edit(state.version(), |tx| tx.remove_comment(id).map(drop))?;
        // A deleted comment takes along what only its file knows about it. The others stay.
        let (last, _) = Package::open(&copy.encode(&deleted)?)?;
        let notes = part(&last, "word/comments1.xml")?;
        assert!(
            notes.contains(unrelated) && !notes.contains("x:k="),
            "{notes}"
        );
        assert!(!part(&last, "word/commentsExtended1.xml")?.contains("<w15:commentEx "));
        assert!(!part(&last, MAIN)?.contains("w:comment"));
    }
    Ok(())
}

#[test]
fn unpaired_move_unknown_revision_payloads_and_dangling_comment_marks_remain_protected()
-> Result<()> {
    for class in [Strict, Transitional] {
        for fragment in [
            r#"<w:moveFromRangeStart w:id="0" w:name="A" w:author="EOC" w:date="2024-01-01T00:00:00Z"/><w:moveFrom w:id="1" w:author="EOC"><w:r><w:t>A</w:t></w:r></w:moveFrom><w:moveFromRangeEnd w:id="0"/>"#,
            r#"<w:ins w:id="3" w:author="EOC"><w:r><w:t>1</w:t><w:drawing/></w:r></w:ins>"#,
            r#"<w:del w:id="4" w:author="EOC"><w:r><w:delText>1</w:delText><w:drawing/></w:r></w:del>"#,
            r#"<w:commentRangeStart w:id="7"/><w:r><w:t>1</w:t></w:r><w:commentRangeEnd w:id="7"/><w:r><w:commentReference w:id="7"/></w:r>"#,
        ] {
            let parts = fixture(class, &format!("<w:p>{fragment}</w:p><w:p/>"))?;
            let (book, doc) = Package::open(&parts.encode()?)?;
            let original = doc.snapshot()?;
            let ids = original.model().order();
            assert_eq!(original.model().capability(ids[0])?, Capability::Preserve);
            assert!(original.model().revisions(ids[0])?.is_empty());
            let next = doc.edit(original.version(), |tx| {
                tx.replace(ids[1], Object::Paragraph("7".into()))
            })?;
            let (copy, _) = Package::open(&book.encode(&next)?)?;
            assert!(part(&copy, MAIN)?.contains(fragment));
        }
    }
    Ok(())
}

#[test]
fn a_comment_inside_inserted_content_preserves_one_insertion_and_can_be_resolved_independently()
-> Result<()> {
    for class in [Strict, Transitional] {
        let (book, doc) = Package::create(FileFormat::Docx(class))?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let text = format!("1{OLD}2");
        let tracked = doc.track_text(base.version(), id, 0..0, &text, AUTHOR, Some(TIME))?;
        let commented = doc.edit(tracked.version(), |tx| {
            tx.insert_comment(Comment {
                target: CommentTarget::Text {
                    paragraph: id,
                    bytes: 1..1 + OLD.len(),
                },
                author: AUTHOR.into(),
                created_unix_ms: TIME + 1,
                text: NEW.into(),
            })
            .map(drop)
        })?;
        let (copy, opened) = Package::open(&book.encode(&commented)?)?;
        let state = opened.snapshot()?;
        let id = state.model().order()[0];
        assert_eq!(state.model().revisions(id)?.len(), 1);
        assert_eq!(state.model().revisions(id)?[0].bytes, 0..text.len());
        let (cid, comment) = state
            .model()
            .comments()
            .next()
            .ok_or(Error::InvalidPackage)?;
        assert_eq!(
            comment.target,
            CommentTarget::Text {
                paragraph: id,
                bytes: 1..1 + OLD.len()
            }
        );
        let accepted = opened.review(state.version(), None, ReviewDecision::Accept)?;
        let resolved = opened.edit(accepted.version(), |tx| tx.set_comment_resolved(cid, true))?;
        let (saved, reopened) = Package::open(&copy.encode(&resolved)?)?;
        assert!(!part(&saved, MAIN)?.contains("<w:ins "));
        let current = reopened.snapshot()?;
        let (cid, comment) = current
            .model()
            .comments()
            .next()
            .ok_or(Error::InvalidPackage)?;
        assert!(current.model().comment_thread(cid)?.resolved);
        assert_eq!(comment.text, NEW);
        assert_eq!(
            model_text(current.model(), current.model().order()[0])?,
            text
        );
    }
    Ok(())
}

const ORIGINAL_COMMENT: &str = r#"<w:comment w:id="7" w:author="EOC" w:date="2024-01-01T00:00:00Z" x:k="5"><w:p><w:r><w:annotationRef/><w:t>7</w:t></w:r></w:p></w:comment>"#;
const OTHER_PARAGRAPH: &str = r#"<w:p><w:r><w:t>&#54;</w:t></w:r></w:p>"#;
const COMMENTS: &str = "word/comments1.xml";

fn annotated(class: Conformance, left: &str, right: &str) -> Result<Vec<u8>> {
    let run = |s: &str| {
        if s.is_empty() {
            String::new()
        } else {
            format!("<w:r><w:t>{s}</w:t></w:r>")
        }
    };
    let body = format!(
        r#"<w:p>{}<w:commentRangeStart w:id="7"/>{}<w:commentRangeEnd w:id="7"/><w:r><w:commentReference w:id="7"/></w:r>{}</w:p>{OTHER_PARAGRAPH}"#,
        run(left),
        run(OLD),
        run(right)
    );
    let mut parts = fixture(class, &body)?;
    let original = parts.clone();
    let markup = format!(
        r#"<w:comments xmlns:w="{}" xmlns:x="urn:test">{ORIGINAL_COMMENT}</w:comments>"#,
        class.word()
    );
    crate::opc::attach_word_xml(&Opc::open(&original)?, &mut parts, "comments", markup)?;
    parts.encode()
}

fn check_original(book: &Package, model: &Model, left: &str, right: &str) -> Result<()> {
    let id = model.order()[0];
    let text = model_text(model, id)?;
    assert_eq!(text, format!("{left}{OLD}{right}"));
    let (_, comment) = model
        .comments()
        .find(|(_, item)| item.text == "7")
        .ok_or(Error::InvalidPackage)?;
    assert_eq!(comment.author, AUTHOR);
    assert_eq!(comment.created_unix_ms, 1_704_067_200_000);
    assert_eq!(
        comment.target,
        CommentTarget::Text {
            paragraph: id,
            bytes: left.len()..left.len() + OLD.len(),
        }
    );
    let body = part(book, MAIN)?;
    assert!(body.contains(OTHER_PARAGRAPH));
    for tag in ["commentRangeStart", "commentRangeEnd", "commentReference"] {
        assert_eq!(body.matches(&format!(r#"<w:{tag} w:id="7"/>"#)).count(), 1);
    }
    assert!(part(book, COMMENTS)?.contains(ORIGINAL_COMMENT));
    Ok(())
}

#[test]
fn insertions_at_either_or_both_boundaries_stay_outside_the_existing_selection() -> Result<()> {
    for class in [Strict, Transitional] {
        for (left, right) in [("12", "34"), ("", "")] {
            let source = annotated(class, left, right)?;
            let start = left.len();
            let end = start + OLD.len();
            for (prefix, suffix) in [("", NEW), (NEW, ""), ("8", NEW)] {
                let (book, doc) = Package::open(&source)?;
                let base = doc.snapshot()?;
                let id = base.model().order()[0];
                let mut edits = Vec::new();
                if !prefix.is_empty() {
                    edits.push((start..start, prefix));
                }
                if !suffix.is_empty() {
                    edits.push((end..end, suffix));
                }
                let changed = doc.edit(base.version(), |tx| {
                    tx.replace_utf8(eoc_model::EditTarget::Object(id), &edits)
                })?;
                let (copy, reopened) = Package::open(&book.encode(&changed)?)?;
                let state = reopened.snapshot()?;
                check_original(
                    &copy,
                    state.model(),
                    &format!("{left}{prefix}"),
                    &format!("{suffix}{right}"),
                )?;
                assert_eq!(state.model().comments().count(), 1);
                assert_eq!(copy.part(COMMENTS)?, book.part(COMMENTS)?);
                assert_eq!(copy.part(RELS)?, book.part(RELS)?);
            }
        }
    }
    Ok(())
}

#[test]
fn editing_outside_a_comment_and_formatting_its_paragraph_preserve_the_original_note() -> Result<()>
{
    for class in [Strict, Transitional] {
        let (book, doc) = Package::open(&annotated(class, "12", "34")?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let right = 2 + OLD.len();
        let changed = doc.edit(base.version(), |tx| {
            tx.replace_utf8(
                eoc_model::EditTarget::Object(id),
                &[(0..2, NEW), (right..right + 2, "8")],
            )
        })?;
        let (copy, reopened) = Package::open(&book.encode(&changed)?)?;
        let next = reopened.snapshot()?;
        check_original(&copy, next.model(), NEW, "8")?;
        assert_eq!(copy.part(COMMENTS)?, book.part(COMMENTS)?);
        let id = next.model().order()[0];
        let bold = Format {
            bold: Some(true),
            ..Format::default()
        };
        let bytes = 0..NEW.len() + OLD.len();
        let formatted = reopened.edit(next.version(), |tx| {
            tx.set_text_format(id, bytes.clone(), bold.clone())
        })?;
        let (saved, again) = Package::open(&copy.encode(&formatted)?)?;
        let state = again.snapshot()?;
        check_original(&saved, state.model(), NEW, "8")?;
        assert_eq!(
            state.model().text_formats(state.model().order()[0])?,
            [TextFormat {
                bytes,
                format: bold
            }]
        );
        assert_eq!(saved.part(COMMENTS)?, book.part(COMMENTS)?);
    }
    Ok(())
}

#[test]
fn adding_and_removing_other_ranges_in_the_same_paragraph_keeps_the_original_binding() -> Result<()>
{
    for class in [Strict, Transitional] {
        let (book, doc) = Package::open(&annotated(class, "12", "34")?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let right = 2 + OLD.len();
        let additions = [(0..2, "1"), (1..right + 1, "2"), (right..right + 2, "3")];
        let changed = doc.edit(base.version(), |tx| {
            for (bytes, text) in additions.clone() {
                tx.insert_comment(Comment {
                    target: CommentTarget::Text {
                        paragraph: id,
                        bytes,
                    },
                    author: AUTHOR.into(),
                    created_unix_ms: TIME,
                    text: text.into(),
                })?;
            }
            Ok(())
        })?;
        let (copy, reopened) = Package::open(&book.encode(&changed)?)?;
        let next = reopened.snapshot()?;
        check_original(&copy, next.model(), "12", "34")?;
        assert_eq!(next.model().comments().count(), 4);
        for (bytes, text) in additions {
            let (_, item) = next
                .model()
                .comments()
                .find(|(_, item)| item.text == text)
                .ok_or(Error::InvalidPackage)?;
            assert_eq!(
                item.target,
                CommentTarget::Text {
                    paragraph: next.model().order()[0],
                    bytes
                }
            );
        }
        let removed = reopened.edit(next.version(), |tx| {
            for (key, item) in next.model().comments() {
                if item.text != "7" {
                    tx.remove_comment(key)?;
                }
            }
            Ok(())
        })?;
        let (saved, again) = Package::open(&copy.encode(&removed)?)?;
        let state = again.snapshot()?;
        check_original(&saved, state.model(), "12", "34")?;
        assert_eq!(state.model().comments().count(), 1);
        assert_eq!(saved.part(COMMENTS)?, book.part(COMMENTS)?);
    }
    Ok(())
}

fn comment(paragraph: ObjectId, bytes: Range<usize>) -> Comment {
    Comment {
        target: CommentTarget::Text { paragraph, bytes },
        author: AUTHOR.into(),
        created_unix_ms: TIME,
        text: NEW.into(),
    }
}

fn targets(model: &Model) -> Vec<Range<usize>> {
    model
        .comments()
        .filter_map(|(_, comment)| match &comment.target {
            CommentTarget::Text { bytes, .. } => Some(bytes.clone()),
            _ => None,
        })
        .collect()
}

fn noted(at: usize) -> eoc_model::TextReference {
    eoc_model::TextReference {
        bytes: at..at,
        kind: eoc_model::ReferenceKind::Footnote(eoc_model::Note {
            body: OLD.into(),
            ..Default::default()
        }),
    }
}

#[test]
fn a_comment_and_a_note_share_a_paragraph_whichever_comes_first() -> Result<()> {
    for class in [Strict, Transitional] {
        for order in [[true, true], [true, false], [false, true]] {
            let (mut book, mut doc) = Package::create(FileFormat::Docx(class))?;
            let text = "ABCDEF";
            let start = doc.snapshot()?;
            let id = start.model().order()[0];
            doc.edit(start.version(), |tx| {
                tx.replace(id, Object::Paragraph(text.into()))
            })?;
            // Both edits are saved together or one after the other.
            for [note, remark] in match order {
                [true, true] => vec![[true, true]],
                [first, _] => vec![[first, !first], [!first, first]],
            } {
                let now = doc.snapshot()?;
                let id = now.model().order()[0];
                let edited = doc.edit(now.version(), |tx| {
                    if note {
                        let mut properties = tx.model().paragraph_properties(id)?.clone();
                        properties.references = vec![noted(3)];
                        tx.set_paragraph_properties(id, properties)?;
                    }
                    if remark {
                        tx.insert_comment(comment(id, 1..5))?;
                    }
                    Ok(())
                })?;
                (book, doc) = Package::open(&book.encode(&edited)?)?;
            }
            let saved = doc.snapshot()?;
            let model = saved.model();
            let id = model.order()[0];
            assert_eq!(model_text(model, id)?, text);
            assert_eq!(model.paragraph_properties(id)?.references, [noted(3)]);
            assert_eq!(targets(model), std::slice::from_ref(&(1..5)));
            assert_eq!(model.capability(id)?, Capability::Editable);
            let (key, _) = model.comments().next().unwrap();
            let bare = doc.edit(saved.version(), |tx| tx.remove_comment(key).map(drop))?;
            let (plain, _) = Package::open(&book.encode(&bare)?)?;
            let xml = part(&plain, MAIN)?;
            assert!(!xml.contains("comment"));
            assert_eq!(xml.matches("<w:footnoteReference ").count(), 1);
        }
    }
    Ok(())
}

#[test]
fn comment_marks_split_formatted_runs_and_enter_links_without_rebuilding_them() -> Result<()> {
    let body = r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>A &amp; B</w:t></w:r><w:hyperlink w:anchor="Q" w:history="1"><w:r><w:t>CDE</w:t></w:r></w:hyperlink><w:bookmarkStart w:id="4" w:name="Q"/><w:bookmarkEnd w:id="4"/></w:p>"#;
    for class in [Strict, Transitional] {
        let parts = fixture(class, body)?;
        let (book, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let edited = doc.edit(start.version(), |tx| {
            tx.insert_comment(comment(id, 2..6))?;
            tx.insert_comment(comment(id, 0..5)).map(drop)
        })?;
        let (copy, opened) = Package::open(&book.encode(&edited)?)?;
        let saved = opened.snapshot()?;
        let mut found = targets(saved.model());
        found.sort_by_key(|bytes| bytes.start);
        assert_eq!(found, [0..5, 2..6]);
        let id = saved.model().order()[0];
        assert_eq!(model_text(saved.model(), id)?, "A & BCDE");
        assert_eq!(
            saved.model().text_formats(id)?,
            start.model().text_formats(start.model().order()[0])?
        );
        let xml = part(&copy, MAIN)?;
        assert!(xml.contains(r#"<w:hyperlink w:anchor="Q" w:history="1">"#));
        assert!(xml.contains(r#"<w:t xml:space="preserve">&amp; B</w:t>"#));
    }
    Ok(())
}
