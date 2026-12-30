use super::*;
use crate::{FileFormat, Package};
use eoc_model::{Drawing, Shape};

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn root(slide: SlideId) -> Comment {
    Comment {
        target: CommentTarget::Slide {
            slide,
            x_emu: 1_234_567,
            y_emu: 37,
        },
        author: "EOC".into(),
        created_unix_ms: 1_700_000_000_125,
        text: "形式\n形势".into(),
    }
}

fn reply(parent: Option<usize>) -> CommentReply {
    CommentReply {
        author: "EOC".into(),
        created_unix_ms: 1_700_000_001_250,
        text: "形势".into(),
        parent,
    }
}

fn ids(model: &Model, page: SlideId) -> Vec<CommentId> {
    model
        .comments()
        .filter_map(|(id, value)| {
            matches!(value.target,CommentTarget::Slide{slide,..} if page==slide).then_some(id)
        })
        .collect()
}

fn source(version: OdfVersion, tail: &str) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Show, version)?;
    let page = format!(
        r#"<draw:page draw:name="1" draw:master-page-name="Default" xmlns:p="{PRESENTATION}" xmlns:t="{TEXT}" xmlns:d="{DRAW}" xmlns:o="{OFFICE}" xmlns:s="{SVG}" xmlns:dc="{}" xmlns:u="urn:1">{tail}</draw:page>"#,
        odf::sheet::notes::DC
    );
    let xml = parts.text(CONTENT)?.replace(super::super::blank(), &page);
    parts.set(CONTENT, xml)?;
    Ok(parts)
}

#[test]
fn notes_follow_portions_copies_edits_and_removal_without_becoming_slide_objects() -> Result<()> {
    for version in VERSIONS {
        let (pkg, doc) = Package::create(FileFormat::Odp(version))?;
        let snapshot = doc.snapshot()?;
        let first = snapshot.model().slides()[0];
        let notes = "形式\n\n  形势\tEOC & 12  ";
        let written = doc.edit(snapshot.version(), |tx| {
            tx.insert_on_slide(
                first,
                Drawing {
                    left_emu: 0,
                    top_emu: 0,
                    width_emu: 900_000,
                    height_emu: 360_000,
                    shape: Shape::TextBox("EOC".into()),
                },
            )?;
            let second = tx.insert_slide(1)?;
            tx.set_slide_notes(second, notes.into())
        })?;
        let bytes = pkg.encode(&written)?;
        let parts = Parts::read(&bytes)?;
        let data = parse(parts.text(CONTENT)?)?;
        let p = data
            .descendants()
            .find(|n| n.attribute((PRESENTATION, "class")) == Some("notes"))
            .unwrap();
        assert!(
            p.parent_element()
                .unwrap()
                .has_tag_name((PRESENTATION, "notes"))
        );
        let (mut pkg, doc) = Package::open_first_bytes(&bytes, 1)?;
        let first = doc.snapshot()?;
        let m = first.model();
        assert_eq!(m.order().len(), 1);
        assert_eq!(m.effective_box(m.order()[0])?.text(), "EOC");
        assert_eq!(m.slide_notes(m.slides()[0])?, "");
        while let Some(batch) = pkg.prepare_load(1)? {
            pkg.publish_load(&doc, batch)?;
        }
        let loaded = doc.snapshot()?;
        let m = loaded.model();
        assert_eq!(m.order().len(), 1);
        let second = m.slides()[1];
        assert_eq!(m.slide_notes(second)?, notes);
        let edited = doc.edit(loaded.version(), |tx| {
            let copy = tx.duplicate_slide(second)?;
            tx.move_slide(copy, 0)?;
            tx.set_slide_notes(copy, "初版往返校验文本".into())?;
            tx.set_slide_notes(second, String::new())
        })?;
        let (_, result) = Package::open(&pkg.encode(&edited)?)?;
        let state = result.snapshot()?;
        let m = state.model();
        assert_eq!(m.slides().len(), 3);
        assert_eq!(m.slide_notes(m.slides()[0])?, "初版往返校验文本");
        assert_eq!(m.slide_notes(m.slides()[1])?, "");
        assert_eq!(m.slide_notes(m.slides()[2])?, "");
        assert_eq!(m.order().len(), 1);
        assert_eq!(m.effective_box(m.order()[0])?.text(), "EOC");
        let undo = doc.undo(edited.version())?;
        assert_eq!(
            Parts::read(&pkg.encode(&undo)?)?.text(CONTENT)?,
            parts.text(CONTENT)?
        );
    }
    Ok(())
}

#[test]
fn notes_leave_thumbnail_footer_and_rich_text_bound_to_their_original_nodes() -> Result<()> {
    let fixed = r#"<d:page-thumbnail d:page-number="1"/><d:frame p:class="footer"><d:text-box><t:p>123</t:p></d:text-box></d:frame>"#;
    let rich =
        r#"<t:p><t:span t:style-name="1">EOC</t:span><t:span t:style-name="2">12</t:span></t:p>"#;
    let opaque = r#"<u:v u:id="123"/>"#;
    for version in VERSIONS {
        let parts = source(
            version,
            &format!(
                r#"<p:notes>{fixed}<d:frame p:class="notes"><d:text-box><t:p t:style-name="3">形式<t:line-break/>7</t:p>{rich}</d:text-box></d:frame>{opaque}</p:notes>"#
            ),
        )?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let loaded = doc.snapshot()?;
        let slide = loaded.model().slides()[0];
        assert_eq!(loaded.model().slide_notes(slide)?, "形式\n7\nEOC12");
        assert!(loaded.model().order().is_empty());
        let same = doc.edit(loaded.version(), |tx| {
            tx.set_slide_notes(slide, "形势\n8\nEOC12".into())
        })?;
        let bytes = pkg.encode(&same)?;
        let after = Parts::read(&bytes)?;
        for raw in [fixed, rich, opaque] {
            assert!(after.text(CONTENT)?.contains(raw));
        }
        let tree = parse(after.text(CONTENT)?)?;
        let line = tree
            .descendants()
            .find(|n| n.has_tag_name((TEXT, "line-break")))
            .unwrap();
        let p = line.parent_element().unwrap();
        assert_eq!(p.attribute((TEXT, "style-name")), Some("3"));
        assert_eq!(text::read(p, 64)?, "形势\n8");
        let (_, opened) = Package::open(&bytes)?;
        let state = opened.snapshot()?;
        assert_eq!(
            state.model().slide_notes(state.model().slides()[0])?,
            "形势\n8\nEOC12"
        );
        let edit = doc.edit(same.version(), |tx| {
            tx.set_slide_notes(slide, "形势\n8\n123".into())
        })?;
        assert!(matches!(pkg.encode(&edit), Err(Error::Unrepresentable)));
        assert_eq!(
            Parts::read(&pkg.encode(&loaded)?)?.text(CONTENT)?,
            parts.text(CONTENT)?
        );
    }
    Ok(())
}

fn check_thumbnails(bytes: &[u8], expected: &[&str]) -> Result<()> {
    let (_, doc) = Package::open(bytes)?;
    let snapshot = doc.snapshot()?;
    let model = snapshot.model();
    let parts = Parts::read(bytes)?;
    let tree = parse(parts.text(CONTENT)?)?;
    let pages = units(
        odf::body(tree.root_element(), DocumentApp::Show)?,
        DocumentApp::Show,
    )
    .collect::<Vec<_>>();
    assert_eq!(pages.len(), expected.len());
    assert_eq!(model.slides().len(), pages.len());
    assert!(model.order().is_empty());
    for (index, (&page, &note)) in pages.iter().zip(expected).enumerate() {
        assert_eq!(model.slide_notes(model.slides()[index])?, note);
        let mut thumbnails = page
            .descendants()
            .filter(|n| n.has_tag_name((DRAW, "page-thumbnail")));
        if !note.is_empty() {
            let thumbnail = thumbnails.next().unwrap();
            assert_eq!(
                thumbnail.attribute((DRAW, "page-number")),
                Some((index + 1).to_string().as_str())
            );
            assert_eq!(thumbnail.attribute(("urn:1", "id")), Some("7"));
        }
        assert!(thumbnails.next().is_none());
    }
    Ok(())
}

#[test]
fn notes_thumbnails_track_their_own_pages_without_guessing_cross_page_references() -> Result<()> {
    let note = r#"<p:notes><d:page-thumbnail d:page-number="1" u:id="7"/><d:frame p:class="notes"><d:text-box><t:p>EOC</t:p></d:text-box></d:frame></p:notes>"#;
    for version in VERSIONS {
        let parts = source(version, note)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let page = state.model().slides()[0];
        let inserted = doc.edit(state.version(), |tx| tx.insert_slide(0).map(|_| ()))?;
        check_thumbnails(&pkg.encode(&inserted)?, &["", "EOC"])?;
        let copied = doc.edit(inserted.version(), |tx| {
            let copy = tx.duplicate_slide(page)?;
            tx.set_slide_notes(copy, "形势".into())
        })?;
        let bytes = pkg.encode(&copied)?;
        check_thumbnails(&bytes, &["", "EOC", "形势"])?;
        let (pkg, doc) = Package::open(&bytes)?;
        let state = doc.snapshot()?;
        let pages = state.model().slides();
        let moved = doc.edit(state.version(), |tx| tx.move_slide(pages[2], 0))?;
        check_thumbnails(&pkg.encode(&moved)?, &["形势", "", "EOC"])?;
        let removed = doc.edit(moved.version(), |tx| tx.remove_slide(pages[0]))?;
        check_thumbnails(&pkg.encode(&removed)?, &["形势", "EOC"])?;

        let mut parts = source(version, &note.replace("number=\"1\"", "number=\"2\""))?;
        let xml = parts.text(CONTENT)?.replace(
            "</draw:page>",
            r#"</draw:page><draw:page draw:name="2" draw:master-page-name="Default"/>"#,
        );
        parts.set(CONTENT, xml)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let second = state.model().slides()[1];
        let changed = doc.edit(state.version(), |tx| tx.move_slide(second, 0))?;
        assert!(matches!(pkg.encode(&changed), Err(Error::Unrepresentable)));
        assert_eq!(
            Parts::read(&pkg.encode(&state)?)?.text(CONTENT)?,
            parts.text(CONTENT)?
        );
    }
    Ok(())
}

#[test]
fn page_annotations_use_the_supported_profile_and_reply_names_are_rebound_on_copy() -> Result<()> {
    for version in VERSIONS {
        let (pkg, doc) = Package::create(FileFormat::Odp(version))?;
        let state = doc.snapshot()?;
        let recorded = doc.edit(state.version(), |tx| {
            let page = tx.insert_slide(1)?;
            tx.set_slide_notes(page, "EOC".into())?;
            tx.insert_comment(root(page))?;
            Ok(())
        })?;
        if matches!(version, OdfVersion::V1_2 | OdfVersion::V1_3) {
            assert!(matches!(pkg.encode(&recorded), Err(Error::Unrepresentable)));
            let old = doc.undo(recorded.version())?;
            let (_, unchanged) = Package::open(&pkg.encode(&old)?)?;
            assert_eq!(unchanged.snapshot()?.model().comments().count(), 0);
            continue;
        }
        let bytes = pkg.encode(&recorded)?;
        let parts = Parts::read(&bytes)?;
        let content = parts.text(CONTENT)?;
        assert!(
            content.find("</presentation:notes>").unwrap()
                < content.find("<office:annotation").unwrap()
        );
        let (mut pkg, doc) = Package::open_first_bytes(&bytes, 1)?;
        assert_eq!(doc.snapshot()?.model().comments().count(), 0);
        while let Some(batch) = pkg.prepare_load(1)? {
            pkg.publish_load(&doc, batch)?;
        }
        let current = doc.snapshot()?;
        let m = current.model();
        let page = m.slides()[1];
        let key = ids(m, page)[0];
        assert_eq!(m.comment(key)?, &root(page));
        assert!(m.order().is_empty());
        assert_eq!(m.slide_notes(page)?, "EOC");
        let threaded = doc.edit(current.version(), |tx| {
            let parent = tx.reply_to_comment(key, reply(None))?;
            tx.reply_to_comment(key, reply(Some(parent)))?;
            tx.set_comment_resolved(key, true)
        })?;
        let bytes = if version == OdfVersion::V1_4Extended {
            pkg.encode(&threaded)?
        } else {
            assert!(matches!(pkg.encode(&threaded), Err(Error::Unrepresentable)));
            pkg.encode(&doc.undo(threaded.version())?)?
        };
        let (pkg, doc) = Package::open(&bytes)?;
        let first = doc.snapshot()?;
        let m = first.model();
        let source = m.slides()[1];
        let id = ids(m, source)[0];
        let thread = m.comment_thread(id)?.clone();
        if version == OdfVersion::V1_4Extended {
            assert_eq!(
                thread,
                CommentThread {
                    resolved: true,
                    replies: vec![reply(None), reply(Some(0))]
                }
            );
        } else {
            assert_eq!(thread, CommentThread::default());
        }
        let changed = doc.edit(first.version(), |tx| {
            let duplicate = tx.duplicate_slide(source)?;
            tx.move_slide(duplicate, 0)?;
            let target = ids(tx.model(), duplicate)[0];
            assert_eq!(tx.model().comment_source(target)?, Some(id));
            tx.edit_comment(target, "初版往返校验文本".into())?;
            tx.set_comment_resolved(target, false)?;
            tx.set_slide_notes(duplicate, "形势".into())
        })?;
        let bytes = pkg.encode(&changed)?;
        let (pkg, doc) = Package::open(&bytes)?;
        let saved = doc.snapshot()?;
        let m = saved.model();
        let duplicate = m.slides()[0];
        let original = m.slides()[2];
        let left = ids(m, duplicate)[0];
        let right = ids(m, original)[0];
        assert_ne!(left, right);
        assert_eq!(m.comments().count(), 2);
        assert!(m.order().is_empty());
        assert_eq!(m.comment(right)?, &root(original));
        assert_eq!(m.comment_thread(right)?, &thread);
        assert_eq!(m.comment(left)?.text, "初版往返校验文本");
        assert!(!m.comment_thread(left)?.resolved);
        assert_eq!(m.comment_thread(left)?.replies, thread.replies);
        assert_eq!(m.slide_notes(duplicate)?, "形势");
        assert_eq!(m.slide_notes(original)?, "EOC");
        let cleared = doc.edit(saved.version(), |tx| tx.remove_comment(right).map(|_| ()))?;
        let (_, opened) = Package::open(&pkg.encode(&cleared)?)?;
        let result = opened.snapshot()?;
        let m = result.model();
        assert!(ids(m, m.slides()[2]).is_empty());
        assert_eq!(m.comments().count(), 1);
        assert_eq!(
            m.comment_thread(ids(m, m.slides()[0])[0])?.replies,
            thread.replies
        );
    }
    Ok(())
}

#[test]
fn native_positions_offsets_and_extensions_survive_and_dangling_links_block_deletion() -> Result<()>
{
    let metadata =
        r#"<dc:creator>EOC</dc:creator><dc:date>2024-01-01T01:00:00.123+01:00</dc:date>"#;
    let fixed =
        r#"<o:annotation o:name="1" s:x="72pt" s:y="25.4mm" d:style-name="1" o:display="true">"#;
    let unsupported = r#"<o:annotation o:name="2" u:ref="7"><dc:creator>1</dc:creator><t:p>初版往返校验文本</t:p></o:annotation>"#;
    for version in VERSIONS {
        let raw = format!(
            "{fixed}{metadata}<t:p><t:span t:style-name=\"1\">形式</t:span></t:p></o:annotation>"
        );
        let tail = format!(
            r##"<u:v xmlns:x="{}" x:href="#1"/>{raw}{unsupported}"##,
            odf::XLINK
        );
        let parts = source(version, &tail)?;
        let original = parts.text(CONTENT)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let m = state.model();
        let slide = m.slides()[0];
        assert!(m.order().is_empty());
        assert!(m.diagnostics().any(|d|d.source_slide==Some(slide) && matches!(&d.location,
            Location::Source{part,bytes,object:None} if part.as_ref()==CONTENT && &original[bytes.clone()]==unsupported)));
        let key = ids(m, slide).first().copied();
        if matches!(version, OdfVersion::V1_2 | OdfVersion::V1_3) {
            assert!(key.is_none());
        } else {
            let comment = m.comment(key.unwrap())?;
            assert_eq!(
                comment.created_unix_ms,
                timestamp::parse("2024-01-01T00:00:00.123Z")?
            );
            assert_eq!(
                comment.target,
                CommentTarget::Slide {
                    slide,
                    x_emu: 914400,
                    y_emu: 914400
                }
            );
            assert_eq!(comment.text, "形式");
        }
        let edited = doc.edit(state.version(), |tx| {
            tx.set_slide_notes(slide, "形势".into())?;
            if let Some(id) = key {
                tx.edit_comment(id, "EOC".into())?;
            }
            Ok(())
        })?;
        let bytes = pkg.encode(&edited)?;
        let saved = Parts::read(&bytes)?;
        let xml = saved.text(CONTENT)?;
        assert!(xml.contains(unsupported));
        assert!(xml.contains(metadata));
        assert!(xml.contains(fixed));
        if let Some(key) = key {
            assert!(xml.contains(r#"<t:span t:style-name="1">EOC</t:span>"#));
            let deleted = doc.edit(edited.version(), |tx| tx.remove_comment(key).map(|_| ()))?;
            assert!(matches!(pkg.encode(&deleted), Err(Error::Unrepresentable)));
        } else {
            assert!(xml.contains(&raw));
        }
        let (_, doc) = Package::open(&bytes)?;
        let result = doc.snapshot()?;
        let after = result.model();
        assert_eq!(after.slide_notes(after.slides()[0])?, "形势");
        assert!(after.order().is_empty());
        assert_eq!(after.comments().count(), usize::from(key.is_some()));
    }
    Ok(())
}

#[test]
fn repeated_comments_on_the_same_pin_keep_independent_identity_and_local_thread_names() -> Result<()>
{
    let entry = |style: u8| {
        format!(
            r#"<o:annotation s:x="1cm" s:y="2cm"><dc:creator>EOC</dc:creator><dc:date>2025-01-02T00:00:00Z</dc:date><t:p><t:span t:style-name="{style}">形式</t:span></t:p></o:annotation>"#
        )
    };
    let first = entry(1);
    let second = entry(2);
    let mut parts = source(OdfVersion::V1_4, &format!("{first}{second}"))?;
    let styles = parts.text(odf::STYLES)?.replace(
        "<office:document-styles ",
        &format!(r#"<office:document-styles xmlns:loext="{LOEXT}" "#),
    );
    parts.set(odf::STYLES, styles)?;
    let (pkg, doc) = Package::open(&parts.encode()?)?;
    let current = doc.snapshot()?;
    let page = current.model().slides()[0];
    let keys = ids(current.model(), page);
    assert_eq!(keys.len(), 2);
    assert_eq!(
        current.model().comment(keys[0])?,
        current.model().comment(keys[1])?
    );
    let next = doc.edit(current.version(), |tx| {
        let copy = tx.duplicate_slide(page)?;
        let copied = ids(tx.model(), copy);
        let &[one, two] = copied.as_slice() else {
            panic!()
        };
        tx.remove_comment(one)?;
        tx.edit_comment(two, "形势".into())?;
        tx.reply_to_comment(two, reply(None))?;
        tx.set_comment_resolved(two, true)
    })?;
    let bytes = pkg.encode(&next)?;
    let saved = Parts::read(&bytes)?;
    let xml = saved.text(CONTENT)?;
    assert_eq!(xml.matches(&first).count(), 1);
    assert_eq!(xml.matches(&second).count(), 1);
    assert!(xml.contains(r#"<t:span t:style-name="2">形势</t:span>"#));
    let tree = parse(xml)?;
    let copied = tree
        .descendants()
        .filter(|n| n.has_tag_name((DRAW, "page")))
        .nth(1)
        .unwrap();
    let comments = copied
        .children()
        .filter(|n| n.has_tag_name((OFFICE, "annotation")))
        .collect::<Vec<_>>();
    assert_eq!(comments.len(), 2);
    let root = comments[0].attribute((OFFICE, "name")).unwrap();
    assert_eq!(comments[1].attribute((LOEXT, "parent-name")), Some(root));
    let (_, doc) = Package::open(&bytes)?;
    let state = doc.snapshot()?;
    let model = state.model();
    assert_eq!(ids(model, model.slides()[0]).len(), 2);
    let copy = ids(model, model.slides()[1]);
    assert_eq!(copy.len(), 1);
    assert_eq!(model.comment(copy[0])?.text, "形势");
    assert_eq!(
        model.comment_thread(copy[0])?,
        &CommentThread {
            resolved: true,
            replies: vec![reply(None)]
        }
    );
    Ok(())
}

#[test]
fn ambiguous_notes_and_unbound_targets_cannot_be_silently_claimed() -> Result<()> {
    let frame = r#"<d:frame p:class="notes"><d:text-box><t:p>形势</t:p></d:text-box></d:frame>"#;
    for raw in [
        format!("<p:notes>{frame}{frame}</p:notes>"),
        format!("<p:notes><d:g>{frame}</d:g></p:notes>"),
        r#"<p:notes><d:frame p:class="notes"><d:text-box><t:list><t:list-item><u:v><t:p>EOC</t:p></u:v></t:list-item></t:list></d:text-box></d:frame></p:notes>"#.into(),
    ] {
        let parts = source(OdfVersion::V1_4, &raw)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let m = state.model();
        let page = m.slides()[0];
        assert!(m.slide_notes(page)?.is_empty());
        assert!(m.order().is_empty());
        assert!(m.diagnostics().any(|d| d.source_slide == Some(page)
            && d.kind == DiagnosticKind::UnsupportedObject));
        let changed = doc.edit(state.version(), |tx| tx.set_slide_notes(page, "EOC".into()))?;
        assert!(matches!(pkg.encode(&changed), Err(Error::Unrepresentable)));
        let comment = doc.edit(changed.version(), |tx| {
            tx.set_slide_notes(page, String::new())?;
            tx.insert_comment(root(page))?;
            Ok(())
        })?;
        let saved = Parts::read(&pkg.encode(&comment)?)?;
        assert!(saved.text(CONTENT)?.contains(&raw));
    }
    let link = format!(r##"<u:v xmlns:x="{}" x:href="#eocComment1"/>"##, odf::XLINK);
    let parts = source(OdfVersion::V1_4, &link)?;
    let (pkg, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    let page = state.model().slides()[0];
    let changed = doc.edit(state.version(), |tx| {
        tx.insert_comment(root(page)).map(|_| ())
    })?;
    assert!(matches!(pkg.encode(&changed), Err(Error::Unrepresentable)));
    assert_eq!(
        Parts::read(&pkg.encode(&state)?)?.text(CONTENT)?,
        parts.text(CONTENT)?
    );
    Ok(())
}
