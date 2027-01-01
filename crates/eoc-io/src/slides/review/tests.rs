use super::*;
use crate::{FileFormat, Package};
use eoc_model::DiagnosticKind;

const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];
const FIRST: &str = "初版往返校验文本";
const NOTES: &str = "初版往返校验文本\n\n形势\t<&>";
const STAMP: i64 = 1_703_951_123_987;

fn comment(slide: SlideId) -> Comment {
    Comment {
        target: CommentTarget::Slide {
            slide,
            x_emu: 6350,
            y_emu: 78123,
        },
        text: FIRST.into(),
        author: "EOC".into(),
        created_unix_ms: STAMP,
    }
}

fn reply(parent: Option<usize>) -> CommentReply {
    CommentReply {
        author: "形式".into(),
        text: "形势".into(),
        created_unix_ms: STAMP + 125,
        parent,
    }
}

fn make(class: Conformance) -> Result<Vec<u8>> {
    let (pkg, doc) = Package::create(FileFormat::Pptx(class))?;
    let state = doc.snapshot()?;
    let page = state.model().slides()[0];
    let next = doc.edit(state.version(), |tx| {
        tx.set_slide_notes(page, NOTES.into())?;
        let id = tx.insert_comment(comment(page))?;
        tx.reply_to_comment(id, reply(None))?;
        tx.reply_to_comment(id, reply(Some(0)))?;
        tx.set_comment_resolved(id, true)
    })?;
    pkg.encode(&next)
        .inspect_err(|code| eprintln!("stage=review_create class={class:?} code={code:?}"))
}

#[test]
fn native_notes_and_author_indexed_threads_do_not_become_slide_content() -> Result<()> {
    for class in CLASSES {
        let bytes = make(class)?;
        let parts = Parts::read(&bytes)?;
        let book = Opc::open(&parts)?;
        let slide = &paths(&book)?[0];
        assert!(!book.xml(slide)?.contains(FIRST));
        let name = book
            .single_related(slide, "notesSlide")?
            .ok_or(Error::InvalidPackage)?;
        assert_eq!(book.single_related(&name, "slide")?.as_ref(), Some(slide));
        let master = book
            .single_related(&name, "notesMaster")?
            .ok_or(Error::InvalidPackage)?;
        assert_eq!(
            book.single_related(book.main, "notesMaster")?,
            Some(master.clone())
        );
        let theme = |owner: &str| -> Result<String> {
            book.single_related(owner, "theme")?
                .ok_or(Error::InvalidPackage)
        };
        let main = book
            .single_related(book.main, "slideMaster")?
            .ok_or(Error::InvalidPackage)?;
        // PowerPoint 16.0.20625.20254 calls a file with one theme for both masters corrupt.
        assert_ne!(theme(&master)?, theme(&main)?);
        assert_eq!(book.xml(&theme(&master)?)?, book.xml(&theme(&main)?)?);
        let cm = book
            .single_related(slide, "comments")?
            .ok_or(Error::InvalidPackage)?;
        let xml = parse(book.xml(&cm)?)?;
        assert_eq!(
            xml.descendants()
                .filter(|n| n.has_tag_name((class.presentation(), "cm")))
                .count(),
            3
        );
        let catalog = book
            .single_related(book.main, "commentAuthors")?
            .ok_or(Error::InvalidPackage)?;
        assert!(book.xml(&catalog)?.contains(r#"lastIdx="2""#));
        let opened = Package::open(&bytes)?.1.snapshot()?;
        let model = opened.model();
        assert!(model.order().is_empty());
        let page = model.slides()[0];
        assert_eq!(model.slide_notes(page)?, NOTES);
        let entries = by_page(model)?;
        assert_eq!(entries[&page].len(), 1);
        let (_, root, thread) = entries[&page][0];
        assert_eq!(root, &comment(page));
        assert_eq!(
            thread,
            &CommentThread {
                resolved: true,
                replies: vec![reply(None), reply(Some(0))]
            }
        );
    }
    Ok(())
}

fn root_id(model: &Model, page: SlideId) -> std::result::Result<CommentId, eoc_model::ModelError> {
    model
        .comments()
        .find_map(|(id, c)| {
            matches!(c.target,CommentTarget::Slide{slide,..} if slide==page).then_some(id)
        })
        .ok_or(eoc_model::ModelError::InvalidLocation)
}

fn private_paths(book: &Opc<'_>, path: &str) -> Result<(String, String)> {
    let notes = book
        .single_related(path, "notesSlide")?
        .ok_or(Error::InvalidPackage)?;
    let comments = book
        .single_related(path, "comments")?
        .ok_or(Error::InvalidPackage)?;
    Ok((notes, comments))
}

#[test]
fn independent_notes_and_comment_keys_on_duplicate_move_and_remove() -> Result<()> {
    for class in CLASSES {
        let original = make(class)?;
        let (pkg, doc) = Package::open(&original)?;
        let state = doc.snapshot()?;
        let page = state.model().slides()[0];
        let id = root_id(state.model(), page)?;
        let changed = doc.edit(state.version(), |tx| {
            let copy = tx.duplicate_slide(page)?;
            let new = root_id(tx.model(), copy)?;
            assert_eq!(tx.model().comment_source(new)?, Some(id));
            tx.edit_comment(new, "形势".into())?;
            tx.set_comment_resolved(new, false)?;
            tx.reply_to_comment(new, reply(Some(1)))?;
            tx.set_slide_notes(copy, "形式".into())?;
            tx.move_slide(copy, 0)
        })?;
        let bytes = pkg
            .encode(&changed)
            .inspect_err(|code| eprintln!("stage=review_copy class={class:?} code={code:?}"))?;
        let parts = Parts::read(&bytes)?;
        let book = Opc::open(&parts)?;
        let pages = paths(&book)?;
        let (cn, cc) = private_paths(&book, &pages[0])?;
        let (on, oc) = private_paths(&book, &pages[1])?;
        assert_ne!(cn, on);
        assert_ne!(cc, oc);
        assert_eq!(book.single_related(&cn, "slide")?.as_ref(), Some(&pages[0]));
        assert_eq!(book.single_related(&on, "slide")?.as_ref(), Some(&pages[1]));
        let source = Parts::read(&original)?;
        assert_eq!(parts.bytes(&on)?, source.bytes(&on)?);
        assert_eq!(parts.bytes(&oc)?, source.bytes(&oc)?);
        let mut keys = BTreeSet::new();
        for path in [&cc, &oc] {
            let xml = parse(parts.text(path)?)?;
            for cm in children(xml.root_element())
                .filter(|n| n.has_tag_name((class.presentation(), "cm")))
            {
                assert!(keys.insert((get(cm, "authorId")?.to_owned(), get(cm, "idx")?.to_owned())));
            }
        }
        assert_eq!(keys.len(), 7);
        let undo = doc.undo(changed.version())?;
        let reverted = Parts::read(&pkg.encode(&undo)?)?;
        assert!(source.names().eq(reverted.names()));
        for path in source.names() {
            assert_eq!(source.bytes(path)?, reverted.bytes(path)?);
        }
        let (pkg, doc) = Package::open(&bytes)?;
        let next = doc.snapshot()?;
        let model = next.model();
        let &[copy, first] = model.slides() else {
            return Err(Error::InvalidSlideIndex);
        };
        assert_eq!(model.slide_notes(copy)?, "形式");
        assert_eq!(model.slide_notes(first)?, NOTES);
        let new = root_id(model, copy)?;
        assert_eq!(model.comment(new)?.text, "形势");
        let thread = model.comment_thread(new)?;
        assert!(!thread.resolved);
        assert_eq!(
            thread.replies,
            vec![reply(None), reply(Some(0)), reply(Some(1))]
        );
        assert_eq!(model.comment(root_id(model, first)?)?, &comment(first));
        let removed = doc.edit(next.version(), |tx| {
            tx.remove_comment(new)?;
            tx.remove_slide(copy)
        })?;
        let encoded = pkg
            .encode(&removed)
            .inspect_err(|code| eprintln!("stage=review_remove class={class:?} code={code:?}"))?;
        let clean = Parts::read(&encoded)?;
        for path in [&cn, &cc] {
            assert!(!clean.contains(path));
            assert!(!clean.contains(&relationship::path(path)));
            assert!(!clean.text(TYPES)?.contains(path));
        }
        let checked = Package::open(&encoded)?.1.snapshot()?;
        assert_eq!(checked.model().slides().len(), 1);
        assert_eq!(checked.model().comments().count(), 1);
        assert_eq!(
            checked.model().slide_notes(checked.model().slides()[0])?,
            NOTES
        );
    }
    Ok(())
}

#[test]
fn late_review_is_loaded_once_and_uses_its_actual_owner_in_show_copies() -> Result<()> {
    for class in CLASSES {
        let (pkg, doc) = Package::create(FileFormat::Pptx(class))?;
        let state = doc.snapshot()?;
        let next = doc.edit(state.version(), |tx| {
            let page = tx.insert_slide(1)?;
            tx.set_slide_notes(page, NOTES.into())?;
            let root = tx.insert_comment(comment(page))?;
            tx.reply_to_comment(root, reply(None))?;
            Ok(())
        })?;
        let bytes = pkg.encode(&next)?;
        let parts = Parts::read(&bytes)?;
        let book = Opc::open(&parts)?;
        let (notes, comments) = private_paths(&book, &paths(&book)?[1])?;
        let (mut pkg, opening) = Package::open_first_bytes(&bytes, 1)?;
        let first = opening.snapshot()?;
        assert_eq!(first.model().comments().count(), 0);
        assert_eq!(first.model().slide_notes(first.model().slides()[0])?, "");
        assert!(!pkg.parts.loaded(&notes));
        assert!(!pkg.parts.loaded(&comments));
        let batch = pkg.prepare_load(1)?.ok_or(Error::Incomplete)?;
        pkg.publish_load(&opening, batch)?;
        let all = opening.snapshot()?;
        let owner = all.model().slides()[1];
        assert_eq!(all.model().comments().count(), 1);
        assert_eq!(all.model().slide_notes(owner)?, NOTES);
        let id = root_id(all.model(), owner)?;
        assert_eq!(all.model().comment_thread(id)?.replies, vec![reply(None)]);
        let moved = opening.edit(all.version(), |tx| tx.move_slide(owner, 0))?;
        let mut show = Parts::read(&pkg.encode(&moved)?)?;
        show.set(
            TYPES,
            show.text(TYPES)?.replace(
                ".presentationml.presentation.main+xml",
                ".presentationml.slideshow.main+xml",
            ),
        )?;
        let (show, reader) = Package::open(&show.encode()?)?;
        assert_eq!(show.input(), crate::Input::Slideshow(class));
        assert!(reader.is_read_only());
        let source = reader.snapshot()?;
        assert_eq!(
            source.model().slide_notes(source.model().slides()[0])?,
            NOTES
        );
        let (copy, editor) = show.edit_slideshow()?;
        let initial = editor.snapshot()?;
        let front = initial.model().slides()[0];
        let saved = editor.edit(initial.version(), |tx| {
            tx.set_slide_notes(front, String::new())?;
            tx.remove_comment(root_id(initial.model(), front)?)?;
            Ok(())
        })?;
        let opened = Package::open(&copy.encode(&saved)?)?.1.snapshot()?;
        assert_eq!(opened.model().comments().count(), 0);
        assert_eq!(opened.model().slide_notes(opened.model().slides()[0])?, "");
        assert_eq!(source.model().comments().count(), 1);
    }
    Ok(())
}

const MAIN: &str = "ppt/presentation.xml";
const SLIDE: &str = "ppt/slides/slide1.xml";
const COMMENTS: &str = "ppt/comments/1.xml";
const AUTHORS: &str = "ppt/authors.xml";
const EXTENSION: &str = r#"<p:ext uri="urn:1"><x:value xmlns:x="urn:2" v="42"/></p:ext>"#;

#[test]
fn native_forward_parent_keys_resolve_without_overwriting_vendor_extensions() -> Result<()> {
    for class in CLASSES {
        let p = class.presentation();
        let parts = crate::opc::build(crate::DocumentApp::Show, class, |b| {
            crate::slides::blank(b)?;
            b.part(AUTHORS,"application/vnd.openxmlformats-officedocument.presentationml.commentAuthors+xml",format!(
                r#"<p:cmAuthorLst xmlns:p="{p}"><p:cmAuthor id="8" name="EOC" initials="E" lastIdx="1" clrIdx="1"/></p:cmAuthorLst>"#
            ))?;
            b.rel(MAIN, "rA", "commentAuthors", AUTHORS)?;
            b.part(COMMENTS,classic::MIME,format!(
                r#"<p:cmLst xmlns:p="{p}" xmlns:p15="http://schemas.microsoft.com/office/powerpoint/2012/main"><p:cm authorId="8" idx="15" dt="2024-01-01T01:00:00"><p:pos x="2" y="4"/><p:text>形势</p:text><p:extLst><p:ext uri="{{C676402C-5697-4E1C-873F-D02D1690AC5C}}"><p15:threadingInfo timeZoneBias="-60"><p15:parentCm authorId="8" idx="7"/></p15:threadingInfo></p:ext></p:extLst></p:cm><p:cm authorId="8" idx="7" dt="2024-01-01T00:00:00Z"><p:pos x="1" y="2"/><p:text>形式</p:text><p:extLst>{EXTENSION}</p:extLst></p:cm></p:cmLst>"#
            ))?;
            b.rel(SLIDE, "rC", "comments", COMMENTS)
        })?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let page = state.model().slides()[0];
        let id = root_id(state.model(), page)?;
        let c = state.model().comment(id)?;
        assert_eq!(
            c.target,
            CommentTarget::Slide {
                slide: page,
                x_emu: 1588,
                y_emu: 3175
            }
        );
        assert_eq!(c.created_unix_ms, 1_704_067_200_000);
        assert_eq!(
            state.model().comment_thread(id)?.replies[0].created_unix_ms,
            c.created_unix_ms
        );
        let edited = doc.edit(state.version(), |tx| {
            tx.edit_comment(id, FIRST.into())?;
            tx.set_comment_resolved(id, true)?;
            tx.reply_to_comment(
                id,
                CommentReply {
                    author: "EOC".into(),
                    ..reply(Some(0))
                },
            )?;
            Ok(())
        })?;
        let saved = pkg.encode(&edited)?;
        let parts = Parts::read(&saved)?;
        assert!(parts.text(AUTHORS)?.contains(r#"lastIdx="16""#));
        let source = parts.text(COMMENTS)?;
        assert!(source.contains(EXTENSION));
        assert!(source.contains(r#"dt="2024-01-01T01:00:00""#));
        assert!(source.contains(r#"idx="16""#));
        let loaded = Package::open(&saved)?.1.snapshot()?;
        let root = root_id(loaded.model(), loaded.model().slides()[0])?;
        assert_eq!(loaded.model().comment(root)?.text, FIRST);
        let thread = loaded.model().comment_thread(root)?;
        assert!(thread.resolved);
        assert_eq!(thread.replies.len(), 2);
        assert_eq!(thread.replies[1].parent, Some(0));
    }
    Ok(())
}

#[test]
fn notes_only_replace_body_placeholder_preserving_footer_and_siblings() -> Result<()> {
    for class in CLASSES {
        let mut parts = Parts::read(&make(class)?)?;
        let name = Opc::open(&parts)?
            .single_related(SLIDE, "notesSlide")?
            .ok_or(Error::InvalidPackage)?;
        let a = class.drawing();
        let extra = format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="9" name=""/><p:cNvSpPr/><p:nvPr><p:ph type="ftr" idx="7"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody xmlns:a="{a}"><a:bodyPr/><a:p><a:r><a:t>EOC</a:t></a:r></a:p></p:txBody></p:sp>"#
        );
        let source = parts
            .text(&name)?
            .replace("</p:spTree>", &format!("{extra}</p:spTree>"));
        parts.set(&name, source)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let page = state.model().slides()[0];
        assert_eq!(state.model().slide_notes(page)?, NOTES);
        let next = doc.edit(state.version(), |tx| {
            tx.set_slide_notes(page, "形势\n形式".into())
        })?;
        let encoded = pkg.encode(&next)?;
        let saved = Parts::read(&encoded)?;
        assert!(saved.text(&name)?.contains(&extra));
        assert_eq!(saved.text(SLIDE)?, parts.text(SLIDE)?);
        let opened = Package::open(&encoded)?.1.snapshot()?;
        assert_eq!(
            opened.model().slide_notes(opened.model().slides()[0])?,
            "形势\n形式"
        );
        let raw = parts
            .text(&name)?
            .replace(r#"type="body""#, r#"type="ftr""#);
        parts.set(&name, raw)?;
        let no_body = Package::open(&parts.encode()?)?.1.snapshot()?;
        assert_eq!(
            no_body.model().slide_notes(no_body.model().slides()[0])?,
            ""
        );
    }
    Ok(())
}

fn modern_part(class: Conformance) -> Result<Parts> {
    let p = class.presentation();
    let r = class.rel();
    let ns = "http://schemas.microsoft.com/office/powerpoint/2018/8/main";
    let broad = "http://schemas.openxmlformats.org/presentationml/2006/main";
    let author = "{11111111-1111-1111-1111-111111111111}";
    let mut parts = crate::opc::build(crate::DocumentApp::Show, class, |b| {
        crate::slides::blank(b)?;
        b.part(AUTHORS,"application/vnd.ms-powerpoint.authors+xml",format!(
            r#"<p188:authorLst xmlns:p188="{ns}"><p188:author id="{author}" name="EOC" userId="1" providerId="EOC"/></p188:authorLst>"#
        ))?;
        b.rel(MAIN, "rA", "authors", AUTHORS)?;
        let a = Conformance::Transitional.drawing();
        let body = r#"<p188:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr b="1"/><a:t>形式</a:t></a:r></a:p></p188:txBody>"#;
        b.part(COMMENTS,modern::MIME,format!(
            r#"<p188:cmLst xmlns:p188="{ns}" xmlns:a="{a}" xmlns:p="{broad}" xmlns:pc="http://schemas.microsoft.com/office/powerpoint/2013/main/command"><p188:cm authorId="{author}" id="{{22222222-2222-2222-2222-222222222222}}" status="closed" created="2024-01-01T00:00:00.1234500Z"><pc:sldMkLst><pc:docMk/><pc:sldMk sldId="256" cId="3"/></pc:sldMkLst><p188:pos x="234" y="567"/><p188:replyLst><p188:reply id="{{33333333-3333-3333-3333-333333333333}}" authorId="{author}" created="2024-01-01T00:00:01Z">{body}</p188:reply></p188:replyLst>{body}<p188:extLst>{EXTENSION}</p188:extLst></p188:cm></p188:cmLst>"#
        ))?;
        b.rel(SLIDE, "rC", "comments", COMMENTS)
    })?;
    for (owner, kind) in [(MAIN, "authors"), (SLIDE, "comments")] {
        let path = relationship::path(owner);
        parts.set(
            &path,
            parts.text(&path)?.replace(
                &format!("{r}/{kind}"),
                &format!("http://schemas.microsoft.com/office/2018/10/relationships/{kind}"),
            ),
        )?;
    }
    let link = format!(
        r#"<p:extLst xmlns:p="{p}"><p:ext uri="{{6950BFC3-D8DA-4A85-94F7-54DA5524770B}}"><p188:commentRel xmlns:p188="{ns}" xmlns:r="{r}" r:id="rC"/></p:ext></p:extLst></p:sld>"#
    );
    parts.set(SLIDE, parts.text(SLIDE)?.replace("</p:sld>", &link))?;
    Ok(parts)
}

#[test]
fn strict_modern_comment_rel_uses_the_extension_namespace_and_rejects_conflicting_ids() -> Result<()>
{
    let mut raw = modern_part(Conformance::Strict)?;
    let strict = Conformance::Strict.rel();
    let transitional = Conformance::Transitional.rel();
    let local = format!(r#"xmlns:r="{transitional}" r:id="rC""#);
    let slide = raw
        .text(SLIDE)?
        .replace(&format!(r#"xmlns:r="{strict}" r:id="rC""#), &local);
    assert!(slide.contains(&local));
    raw.set(SLIDE, slide.clone())?;
    let (pkg, doc) = Package::open(&raw.encode()?)?;
    let state = doc.snapshot()?;
    let id = root_id(state.model(), state.model().slides()[0])?;
    assert_eq!(state.model().comment_thread(id)?.replies.len(), 1);
    let next = doc.edit(state.version(), |tx| tx.edit_comment(id, FIRST.into()))?;
    let saved = pkg.encode(&next)?;
    assert_eq!(Parts::read(&saved)?.text(SLIDE)?, slide);
    let reopened = Package::open(&saved)?.1.snapshot()?;
    let model = reopened.model();
    assert_eq!(
        model.comment(root_id(model, model.slides()[0])?)?.text,
        FIRST
    );
    let conflict = slide.replace(&local, &format!(r#"{local} xmlns:s="{strict}" s:id="rA""#));
    raw.set(SLIDE, conflict)?;
    assert!(matches!(
        modern::part(&Opc::open(&raw)?, SLIDE),
        Err(Error::InvalidPackage)
    ));
    assert!(Package::open(&raw.encode()?).is_err());
    Ok(())
}

#[test]
fn modern_thread_retains_its_anchors_replies_and_unknown_metadata_across_edits() -> Result<()> {
    for class in CLASSES {
        let raw = modern_part(class)?;
        let (pkg, doc) = Package::open(&raw.encode()?)?;
        let state = doc.snapshot()?;
        let page = state.model().slides()[0];
        let id = root_id(state.model(), page)?;
        let comment = state.model().comment(id)?;
        assert_eq!(comment.created_unix_ms, 1_704_067_200_123);
        assert_eq!(
            comment.target,
            CommentTarget::Slide {
                slide: page,
                x_emu: 234,
                y_emu: 567
            }
        );
        assert!(state.model().comment_thread(id)?.resolved);
        let next = doc.edit(state.version(), |tx| {
            tx.edit_comment(id, FIRST.into())?;
            tx.set_comment_resolved(id, false)?;
            tx.reply_to_comment(id, reply(Some(0)))?;
            Ok(())
        })?;
        let bytes = pkg
            .encode(&next)
            .inspect_err(|code| eprintln!("stage=modern_edit class={class:?} code={code:?}"))?;
        let source = Parts::read(&bytes)?;
        let xml = source.text(COMMENTS)?;
        assert!(xml.contains(EXTENSION));
        assert!(xml.contains(r#"status="active""#));
        assert!(xml.contains(r#"<a:rPr b="1"/>"#));
        assert!(xml.contains("2024-01-01T00:00:00.1234500Z"));
        assert_eq!(source.text(SLIDE)?, raw.text(SLIDE)?);
        let (pkg, doc) = Package::open(&bytes)?;
        let loaded = doc.snapshot()?;
        let page = loaded.model().slides()[0];
        let id = root_id(loaded.model(), page)?;
        assert_eq!(loaded.model().comment(id)?.text, FIRST);
        let thread = loaded.model().comment_thread(id)?;
        assert!(!thread.resolved);
        assert_eq!(thread.replies.len(), 2);
        assert_eq!(thread.replies[1], reply(Some(0)));
        let duplicated = doc.edit(loaded.version(), |tx| tx.duplicate_slide(page).map(drop))?;
        let duplicated = pkg
            .encode(&duplicated)
            .inspect_err(|code| eprintln!("stage=modern_copy class={class:?} code={code:?}"))?;
        let parts = Parts::read(&duplicated)?;
        assert_eq!(parts.text(COMMENTS)?, xml);
        let book = Opc::open(&parts)?;
        let (copy, sld) = &pages(&book)?[1];
        let part = modern::part(&book, copy)?.ok_or(Error::InvalidPackage)?;
        let source = parts.text(&part)?;
        assert!(source.contains(&format!(r#"sldId="{sld}""#)));
        assert!(!source.contains("22222222-2222-2222-2222-222222222222"));
        assert!(source.contains(EXTENSION));
        let opened = Package::open(&duplicated)?.1.snapshot()?;
        for &s in opened.model().slides() {
            let key = root_id(opened.model(), s)?;
            assert_eq!(opened.model().comment_thread(key)?, thread);
        }
    }
    Ok(())
}

#[test]
fn notes_edit_one_styled_run_without_losing_neighbors_or_flattening_fields() -> Result<()> {
    for class in CLASSES {
        let mut parts = Parts::read(&make(class)?)?;
        let path = Opc::open(&parts)?
            .single_related(SLIDE, "notesSlide")?
            .ok_or(Error::InvalidPackage)?;
        let needle = format!("<a:r><a:t>{FIRST}</a:t></a:r>");
        let head = r#"<a:r><a:rPr b="1"/><a:t>形式</a:t></a:r>"#;
        let changed = r#"<a:r><a:rPr i="1"/><a:t>形势</a:t></a:r>"#;
        let rich = parts
            .text(&path)?
            .replace(&needle, &format!("{head}{changed}"));
        assert!(rich.contains(head));
        parts.set(&path, rich.clone())?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let page = state.model().slides()[0];
        let value = NOTES.replace(FIRST, "形式EOC");
        let next = doc.edit(state.version(), |tx| {
            tx.set_slide_notes(page, value.clone())
        })?;
        let encoded = pkg.encode(&next)?;
        let saved = Parts::read(&encoded)?;
        assert!(saved.text(&path)?.contains(head));
        assert!(saved.text(&path)?.contains(&changed.replace("形势", "EOC")));
        let reopened = Package::open(&encoded)?.1.snapshot()?;
        assert_eq!(
            reopened.model().slide_notes(reopened.model().slides()[0])?,
            value
        );
        let field = r#"<a:fld id="{11111111-1111-1111-1111-111111111111}" type="slidenum"><a:t>1</a:t></a:fld>"#;
        let xml = rich.replace(changed, field);
        parts.set(&path, xml.clone())?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let page = state.model().slides()[0];
        let invalid = doc.edit(state.version(), |tx| {
            tx.set_slide_notes(page, value.clone())
        })?;
        assert_eq!(pkg.encode(&invalid), Err(Error::Unrepresentable));
        let undo = doc.undo(invalid.version())?;
        let restored = Parts::read(&pkg.encode(&undo)?)?;
        assert_eq!(restored.text(&path)?, xml);
    }
    Ok(())
}

#[test]
fn cyclic_parent_identifier_does_not_create_phantom_comments_or_allow_replacement() -> Result<()> {
    for class in CLASSES {
        let mut parts = Parts::read(&make(class)?)?;
        let (_, path) = private_paths(&Opc::open(&parts)?, SLIDE)?;
        let old = r#"<p15:parentCm authorId="0" idx="1"/>"#;
        let new = r#"<p15:parentCm authorId="1" idx="2"/>"#;
        let xml = parts.text(&path)?.replace(old, new);
        assert!(xml.contains(new));
        parts.set(&path, xml.clone())?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let model = initial.model();
        assert_eq!(model.comments().count(), 0);
        assert!(
            model
                .diagnostics()
                .any(|d| d.kind == DiagnosticKind::UnsupportedObject)
        );
        let page = model.slides()[0];
        assert_eq!(model.slide_notes(page)?, NOTES);
        assert_eq!(Parts::read(&pkg.encode(&initial)?)?.text(&path)?, xml);
        let mut out = parts.clone();
        let mut replacement = Model::default();
        let slide = replacement.begin_slide()?;
        replacement.record_comment(comment(slide), CommentThread::default())?;
        assert!(write(&mut out, model, &replacement).is_err());
        assert_eq!(out.text(&path)?, xml);
    }
    Ok(())
}
