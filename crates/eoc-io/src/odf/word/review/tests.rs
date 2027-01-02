use eoc_model::{Capability, Format, FormatLoss, Object, ReviewDecision};

use super::*;
use crate::{FileFormat, OdfVersion, Package};

const PROFILES: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn sample(version: OdfVersion, body: &str) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Doc, version)?;
    let xml = parts.text(CONTENT)?.replace("<text:p/>", body);
    parts.set(CONTENT, xml)?;
    Ok(parts)
}

fn comment(id: ObjectId, bytes: Range<usize>) -> Comment {
    Comment {
        target: CommentTarget::Text {
            paragraph: id,
            bytes,
        },
        author: "EOC".into(),
        created_unix_ms: -1,
        text: "形式\n1\t2".into(),
    }
}

fn bold() -> Format {
    Format {
        bold: Some(true),
        ..Format::default()
    }
}

#[test]
fn four_profiles_track_a_replacement_and_decide_each_original_change() -> Result<()> {
    for profile in PROFILES {
        let parts = sample(profile, "<text:p>1形式2</text:p><text:p>3</text:p>")?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let styled = doc.edit(before.version(), |tx| tx.set_text_format(id, 1..7, bold()))?;
        let tracked = doc.track_text(styled.version(), id, 1..7, "形势", "EOC", Some(1234))?;
        let (copy, reopened) = Package::open_first_bytes(&package.encode(&tracked)?, 1)?;
        let first = reopened.snapshot()?;
        let p = first.model().order()[0];
        assert_eq!(paragraph(first.model(), p)?, "1形势2");
        let changes = first.model().revisions(p)?;
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].bytes, 1..1);
        assert_eq!(
            changes[0].kind,
            RevisionKind::Deletion {
                text: "形式".into(),
                formats: vec![TextFormat {
                    bytes: 0..6,
                    format: bold()
                }]
            }
        );
        assert_eq!(changes[1].bytes, 1..7);
        assert_eq!(changes[1].kind, RevisionKind::Insertion);
        assert_ne!(changes[0].id, changes[1].id);
        assert!(
            changes
                .iter()
                .all(|r| r.created_unix_ms == Some(1234) && r.author == "EOC")
        );
        let mut copy = copy;
        let next = copy.prepare_load(1)?.ok_or(Error::Incomplete)?;
        copy.publish_load(&reopened, next)?;
        let full = reopened.snapshot()?;
        assert_eq!(full.model().revisions(p)?, changes);
        let xml = parse(copy.parts.text(CONTENT)?)?;
        assert_eq!(
            xml.descendants()
                .filter(|n| n.has_tag_name((TEXT, "changed-region")))
                .count(),
            2
        );
        assert!(
            xml.descendants()
                .any(|n| n.has_tag_name((DC, "date"))
                    && n.text() == Some("1970-01-01T00:00:01.234Z"))
        );
        let partial =
            reopened.review(full.version(), Some(changes[0].id), ReviewDecision::Accept)?;
        let (accepted, saved) = Package::open(&copy.encode(&partial)?)?;
        let saved = saved.snapshot()?;
        assert_eq!(saved.model().revisions(saved.model().order()[0])?.len(), 1);
        assert!(!accepted.parts.text(CONTENT)?.contains("text:deletion"));
        assert!(accepted.parts.text(CONTENT)?.contains("<text:p>3</text:p>"));
        let restored = reopened.undo(partial.version())?;
        let (unchanged, _) = Package::open(&copy.encode(&restored)?)?;
        assert_eq!(unchanged.part(CONTENT)?, copy.part(CONTENT)?);
        let denied = reopened.review(restored.version(), None, ReviewDecision::Reject)?;
        let (saved, final_doc) = Package::open(&copy.encode(&denied)?)?;
        let final_snapshot = final_doc.snapshot()?;
        let final_id = final_snapshot.model().order()[0];
        assert_eq!(paragraph(final_snapshot.model(), final_id)?, "1形式2");
        assert_eq!(
            final_snapshot.model().text_formats(final_id)?,
            styled.model().text_formats(id)?
        );
        assert!(final_snapshot.model().revisions(final_id)?.is_empty());
        assert!(!saved.parts.text(CONTENT)?.contains("text:changed-region"));
        assert_eq!(saved.part(odf::INDEX)?, parts.bytes(odf::INDEX)?);
    }
    Ok(())
}

#[test]
fn deleted_text_leaves_its_comment_on_the_rest_or_takes_it_out_of_the_file() -> Result<()> {
    for profile in PROFILES {
        let (package, doc) = Package::create(FileFormat::Odt(profile))?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let initial = doc.edit(start.version(), |tx| {
            tx.replace(id, Object::Paragraph("1形式2".into()))?;
            tx.insert(Object::Paragraph("3".into()))?;
            tx.insert_comment(comment(id, 1..7)).map(drop)
        })?;
        let (copy, doc) = Package::open(&package.encode(&initial)?)?;
        let start = doc.snapshot()?;
        let p = start.model().order()[0];
        // The deleted bytes, or the whole paragraph, and the range that is left.
        for (bytes, left) in [
            (Some(1..7), None),
            (Some(0..8), None),
            (Some(1..4), Some(1..4)),
            (Some(4..7), Some(1..4)),
            (None, None),
        ] {
            let now = doc.snapshot()?;
            let edited = doc.edit(now.version(), |tx| match &bytes {
                Some(bytes) => {
                    tx.replace_utf8(eoc_model::EditTarget::Object(p), &[(bytes.clone(), "")])
                }
                None => tx.remove(p).map(drop),
            })?;
            let saved = copy.encode(&edited);
            let saved = saved.unwrap_or_else(|error| panic!("{profile:?} {bytes:?}: {error:?}"));
            let (_, again) = Package::open(&saved)?;
            let found = again.snapshot()?;
            let model = found.model();
            let first = model.order()[0];
            let comments: Vec<_> = model.comments().map(|(_, found)| found.clone()).collect();
            let expected: Vec<_> = left
                .map(|bytes| comment(first, bytes))
                .into_iter()
                .collect();
            assert_eq!(comments, expected, "{profile:?} {bytes:?}");
            let back = doc.undo(edited.version())?;
            let (_, again) = Package::open(&copy.encode(&back)?)?;
            assert_eq!(again.snapshot()?.model().comments().count(), 1);
        }
    }
    Ok(())
}

#[test]
fn a_removed_paragraph_takes_its_changes_out_of_the_list() -> Result<()> {
    for profile in PROFILES {
        let parts = sample(profile, "<text:p>1形式2</text:p><text:p>34</text:p>")?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let [first, other] = [0, 1].map(|index| start.model().order()[index]);
        let open = doc.edit(start.version(), |tx| {
            tx.insert_comment(comment(first, 0..1)).map(drop)
        })?;
        let open = doc.track_text(open.version(), first, 1..7, "new", "1", Some(0))?;
        let open = doc.track_text(open.version(), other, 1..2, "5", "2", Some(0))?;
        let (copy, doc) = Package::open(&package.encode(&open)?)?;
        let base = doc.snapshot()?;
        let regions = |parts: &Parts| -> Result<usize> {
            Ok(parts.text(CONTENT)?.matches("<text:changed-region").count())
        };
        assert_eq!(regions(&copy.parts)?, 4);
        let [first, other] = [0, 1].map(|index| base.model().order()[index]);
        let gone = doc.edit(base.version(), |tx| tx.remove(first).map(drop))?;
        let saved = copy.encode(&gone);
        let saved = saved.unwrap_or_else(|error| panic!("{profile:?}: {error:?}"));
        let (last, again) = Package::open(&saved)?;
        let found = again.snapshot()?;
        let id = found.model().order()[0];
        assert_eq!(paragraph(found.model(), id)?, "35");
        assert_eq!(found.model().comments().count(), 0);
        assert_eq!(regions(&last.parts)?, 2, "{profile:?}");
        let kinds = |model: &Model, id| -> Result<Vec<_>> {
            Ok(model
                .revisions(id)?
                .iter()
                .map(|r| r.kind.clone())
                .collect())
        };
        assert_eq!(kinds(found.model(), id)?, kinds(base.model(), other)?);
        let back = doc.undo(gone.version())?;
        let (last, _) = Package::open(&copy.encode(&back)?)?;
        assert_eq!(regions(&last.parts)?, 4);
    }
    Ok(())
}

#[test]
fn named_range_comments_follow_text_and_extended_replies_keep_parent_order() -> Result<()> {
    for profile in PROFILES {
        let (package, doc) = Package::create(FileFormat::Odt(profile))?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let initial = doc.edit(start.version(), |tx| {
            tx.replace(id, Object::Paragraph("1形式2".into()))?;
            tx.insert_comment(comment(id, 1..7)).map(drop)
        })?;
        let (copy, reopened) = Package::open(&package.encode(&initial)?)?;
        let saved = reopened.snapshot()?;
        let p = saved.model().order()[0];
        let (key, root) = saved.model().comments().next().ok_or(Error::InvalidXml)?;
        assert_eq!(root, &comment(p, 1..7));
        let replace = reopened.edit(saved.version(), |tx| {
            tx.replace(p, Object::Paragraph("01形式2".into()))
        });
        assert!(matches!(replace,Err(ModelError::CommentInUse(blocked)) if blocked==key));
        let shifted = reopened.edit(saved.version(), |tx| {
            tx.replace_utf8(eoc_model::EditTarget::Object(p), &[(0..0, "0")])
        })?;
        let (_, again) = Package::open(&copy.encode(&shifted)?)?;
        let shifted_snapshot = again.snapshot()?;
        assert_eq!(
            shifted_snapshot
                .model()
                .comments()
                .next()
                .ok_or(Error::InvalidXml)?
                .1,
            &comment(shifted_snapshot.model().order()[0], 2..8)
        );
        let thread = reopened.edit(shifted.version(), |tx| {
            let first = tx.reply_to_comment(
                key,
                CommentReply {
                    author: "1".into(),
                    created_unix_ms: 1,
                    text: "2".into(),
                    parent: None,
                },
            )?;
            tx.reply_to_comment(
                key,
                CommentReply {
                    author: "2".into(),
                    created_unix_ms: 2,
                    text: "3".into(),
                    parent: Some(first),
                },
            )?;
            tx.set_comment_resolved(key, true)
        });
        let last = if profile == OdfVersion::V1_4Extended {
            let thread = thread?;
            let (with_replies, doc) = Package::open(&copy.encode(&thread)?)?;
            let snapshot = doc.snapshot()?;
            let (incoming, root) = snapshot
                .model()
                .comments()
                .next()
                .ok_or(Error::InvalidXml)?;
            assert_eq!(root, &comment(snapshot.model().order()[0], 2..8));
            assert_eq!(
                snapshot.model().comment_thread(incoming)?,
                thread.model().comment_thread(key)?
            );
            let tree = parse(with_replies.parts.text(CONTENT)?)?;
            assert_eq!(
                tree.descendants()
                    .filter(|n| n.has_attribute((LOEXT, "parent-name")))
                    .count(),
                2
            );
            let open = doc.edit(snapshot.version(), |tx| {
                tx.set_comment_resolved(incoming, false)
            })?;
            let (_, restored) = Package::open(&with_replies.encode(&open)?)?;
            let state = restored.snapshot()?;
            let key = state.model().comments().next().ok_or(Error::InvalidXml)?.0;
            let replies = state.model().comment_thread(key)?;
            assert!(!replies.resolved);
            assert_eq!(replies.replies[1].parent, Some(0));
            thread.version()
        } else {
            assert_eq!(thread.err(), Some(FormatLoss::Reply.into()));
            shifted.version()
        };
        let removed = reopened.edit(last, |tx| tx.remove_comment(key).map(drop))?;
        let (clean, doc) = Package::open(&copy.encode(&removed)?)?;
        assert_eq!(doc.snapshot()?.model().comments().count(), 0);
        assert!(!clean.parts.text(CONTENT)?.contains("office:annotation"));
        assert_eq!(clean.input(), copy.input());
    }
    Ok(())
}

#[test]
fn imported_deletion_and_named_comment_keep_metadata_when_an_independent_change_is_decided()
-> Result<()> {
    let region = format!(
        r#"<text:changed-region xml:id="A"><text:deletion><office:change-info xmlns:d="{DC}"><d:creator>1</d:creator><d:date>1970-01-01T01:00:00.002+01:00</d:date><text:p>3</text:p></office:change-info><text:p>形式</text:p></text:deletion></text:changed-region>"#
    );
    let other = format!(
        r#"<text:changed-region xml:id="B"><text:insertion><office:change-info xmlns:d="{DC}"><d:creator>2</d:creator><d:date>1970-01-01T00:00:03Z</d:date></office:change-info></text:insertion></text:changed-region>"#
    );
    let note = format!(
        r#"<office:annotation office:name="C" xmlns:d="{DC}" xmlns:m="{META}"><d:creator>EOC</d:creator><d:date>1970-01-01T00:00:00Z</d:date><m:creator-initials>1</m:creator-initials><text:p><text:span>形势</text:span></text:p></office:annotation>"#
    );
    let body = format!(
        r#"<text:tracked-changes text:track-changes="true">{region}{other}</text:tracked-changes><text:p><text:change text:change-id="A"/>{note}1<office:annotation-end office:name="C"/>2<text:change-start text:change-id="B"/>3<text:change-end text:change-id="B"/></text:p><text:p>4</text:p>"#
    );
    let input = sample(OdfVersion::V1_4, &body)?;
    let (package, doc) = Package::open(&input.encode()?)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    assert_eq!(paragraph(start.model(), id)?, "123");
    let changes = start.model().revisions(id)?;
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0].created_unix_ms, Some(2));
    assert_eq!(changes[1].created_unix_ms, Some(3000));
    let (_, comment) = start.model().comments().next().ok_or(Error::InvalidXml)?;
    assert_eq!(
        comment.target,
        CommentTarget::Text {
            paragraph: id,
            bytes: 0..1
        }
    );
    assert_eq!(comment.created_unix_ms, 0);
    assert_eq!(comment.text, "形势");
    let rejected = doc.review(start.version(), Some(changes[1].id), ReviewDecision::Reject)?;
    let (copy, reopened) = Package::open(&package.encode(&rejected)?)?;
    let snapshot = reopened.snapshot()?;
    let id = snapshot.model().order()[0];
    assert_eq!(paragraph(snapshot.model(), id)?, "12");
    assert_eq!(snapshot.model().revisions(id)?.len(), 1);
    assert!(copy.parts.text(CONTENT)?.contains(&region));
    assert!(copy.parts.text(CONTENT)?.contains(&note));
    assert!(copy.parts.text(CONTENT)?.contains("<text:p>4</text:p>"));
    assert!(!copy.parts.text(CONTENT)?.contains(&other));
    let accepted = reopened.review(snapshot.version(), None, ReviewDecision::Accept)?;
    let (_, next) = Package::open(&copy.encode(&accepted)?)?;
    let final_state = next.snapshot()?;
    assert_eq!(final_state.model().comments().count(), 1);
    assert_eq!(
        paragraph(final_state.model(), final_state.model().order()[0])?,
        "12"
    );
    Ok(())
}

#[test]
fn unsupported_and_dangling_review_markers_protect_only_their_source_paragraphs() -> Result<()> {
    let src = format!(
        r#"<text:tracked-changes><text:changed-region xml:id="A"><text:format-change><office:change-info xmlns:d="{DC}"><d:creator>EOC</d:creator><d:date>1970-01-01T00:00:00Z</d:date></office:change-info></text:format-change></text:changed-region></text:tracked-changes><text:p><text:change-start text:change-id="A"/>1<text:change-end text:change-id="A"/></text:p><text:p><text:change text:change-id="B"/>2</text:p><text:p><office:annotation office:name="C"><text:p>3</text:p></office:annotation>3</text:p><text:p>4</text:p>"#
    );
    let parts = sample(OdfVersion::V1_2, &src)?;
    let (pkg, doc) = Package::open(&parts.encode()?)?;
    let snapshot = doc.snapshot()?;
    let order = snapshot.model().order();
    assert_eq!(order.len(), 4);
    for &id in &order[..3] {
        assert_eq!(snapshot.model().capability(id)?, Capability::Preserve);
        assert!(snapshot.model().revisions(id)?.is_empty());
    }
    assert_eq!(snapshot.model().comments().count(), 0);
    let edited = doc.edit(snapshot.version(), |tx| {
        tx.replace(order[3], Object::Paragraph("5".into()))
    })?;
    let (copy, _) = Package::open(&pkg.encode(&edited)?)?;
    assert_eq!(
        copy.parts.text(CONTENT)?,
        parts.text(CONTENT)?.replace(">4<", ">5<")
    );
    Ok(())
}

#[test]
fn paired_moves_missing_dates_and_saved_prior_format_cannot_be_silently_flattened() -> Result<()> {
    for profile in PROFILES {
        let src = sample(profile, "<text:p>12</text:p><text:p>34</text:p>")?;
        let (package, doc) = Package::open(&src.encode()?)?;
        let first = doc.snapshot()?;
        let ids = first.model().order();
        let moved = doc.track_move(first.version(), ids[0], 0..1, (ids[1], 1), "EOC", Some(1))?;
        assert_eq!(package.encode(&moved), Err(Error::Unrepresentable));
        let undo = doc.undo(moved.version())?;
        let changed = doc.track_format(undo.version(), ids[0], 1..2, bold(), "EOC", Some(1))?;
        assert_eq!(package.encode(&changed), Err(Error::Unrepresentable));
        let undo = doc.undo(changed.version())?;
        let changed = doc.track_text(undo.version(), ids[0], 0..0, "3", "EOC", None)?;
        assert_eq!(package.encode(&changed), Err(Error::Unrepresentable));
        assert_eq!(package.part(CONTENT)?, src.bytes(CONTENT)?);
    }
    Ok(())
}

#[test]
fn a_whole_paragraph_deletion_round_trips_at_the_only_remaining_text_stop() -> Result<()> {
    let input = sample(OdfVersion::V1_3, "<text:p>形式</text:p>")?;
    let (package, doc) = Package::open(&input.encode()?)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let deleted = doc.track_text(start.version(), id, 0..6, "", "EOC", Some(0))?;
    let (copy, reopened) = Package::open(&package.encode(&deleted)?)?;
    let saved = reopened.snapshot()?;
    assert_eq!(paragraph(saved.model(), saved.model().order()[0])?, "");
    let undo = reopened.review(saved.version(), None, ReviewDecision::Reject)?;
    let (_, restored) = Package::open(&copy.encode(&undo)?)?;
    let final_state = restored.snapshot()?;
    assert_eq!(
        paragraph(final_state.model(), final_state.model().order()[0])?,
        "形式"
    );
    Ok(())
}

#[test]
fn earlier_insertions_and_deletions_rebase_the_same_range_through_both_decisions() -> Result<()> {
    let root = format!(
        r#"<office:annotation office:name="C" xml:id="D" xmlns:d="{DC}"><d:creator>EOC</d:creator><d:date>1970-01-01T00:00:00Z</d:date><text:p>形势</text:p></office:annotation>"#
    );
    let original =
        format!(r#"<text:p>12{root}形式<office:annotation-end office:name="C"/>3</text:p>"#);
    let parts = sample(OdfVersion::V1_3, &original)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let changed = doc.track_text(start.version(), id, 0..1, "00", "EOC", Some(123))?;
    let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
    let after = reopened.snapshot()?;
    let p = after.model().order()[0];
    let revisions = after.model().revisions(p)?;
    assert_eq!(revisions.len(), 2);
    assert_eq!(
        after
            .model()
            .comments()
            .next()
            .ok_or(Error::InvalidXml)?
            .1
            .target,
        CommentTarget::Text {
            paragraph: p,
            bytes: 3..9
        }
    );
    let mut version = after.version();
    for (decision, value, bytes) in [
        (ReviewDecision::Reject, "12形式3", 2..8),
        (ReviewDecision::Accept, "002形式3", 3..9),
    ] {
        let reviewed = reopened.review(version, None, decision)?;
        let (reviewed_copy, reopened_again) = Package::open(&copy.encode(&reviewed)?)?;
        let state = reopened_again.snapshot()?;
        let id = state.model().order()[0];
        assert_eq!(paragraph(state.model(), id)?, value);
        assert!(state.model().revisions(id)?.is_empty());
        let comment = state.model().comments().next().ok_or(Error::InvalidXml)?.1;
        assert_eq!(
            comment.target,
            CommentTarget::Text {
                paragraph: id,
                bytes: bytes.clone()
            }
        );
        assert_eq!(value.get(bytes), Some("形式"));
        let xml = reviewed_copy.parts.text(CONTENT)?;
        assert!(xml.contains(&root));
        assert_eq!(xml.matches("office:annotation-end").count(), 1);
        assert!(!xml.contains("text:change-id"));
        assert!(!xml.contains("text:changed-region"));
        let restored = reopened.undo(reviewed.version())?;
        assert_eq!(restored.model().revisions(p)?, revisions);
        version = restored.version();
    }
    Ok(())
}

#[test]
fn deleting_the_last_local_extension_preserves_the_profile_and_checks_rdf_targets() -> Result<()> {
    let root = format!(
        r#"<office:annotation office:name="C" xml:id="D" xmlns:d="{DC}" xmlns:l="{LOEXT}" l:resolved="true"><d:creator>EOC</d:creator><d:date>1970-01-01T00:00:00Z</d:date><text:p>形势</text:p></office:annotation>"#
    );
    let original =
        format!(r#"<text:p>1{root}形式<office:annotation-end office:name="C"/>2</text:p>"#);
    for linked in [false, true] {
        let mut parts = sample(OdfVersion::V1_4, &original)?;
        if linked {
            let index=parts.text(odf::INDEX)?.replace("</manifest:manifest>",r#"<manifest:file-entry manifest:full-path="meta.rdf" manifest:media-type="application/rdf+xml"/></manifest:manifest>"#);
            parts.set(odf::INDEX, index)?;
            parts.add("meta.rdf",r#"<r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><r:Description r:about="./content.xml#%44"/></r:RDF>"#.into())?;
        }
        let (package, doc) = Package::open(&parts.encode()?)?;
        assert_eq!(
            package.input(),
            crate::Input::Document(FileFormat::Odt(OdfVersion::V1_4Extended))
        );
        let start = doc.snapshot()?;
        let (id, _) = start.model().comments().next().ok_or(Error::InvalidXml)?;
        assert!(start.model().comment_thread(id)?.resolved);
        let deleted = doc.edit(start.version(), |tx| tx.remove_comment(id).map(drop))?;
        if linked {
            assert_eq!(package.encode(&deleted), Err(Error::Unrepresentable));
        } else {
            let (clean, opened) = Package::open(&package.encode(&deleted)?)?;
            assert_eq!(package.input(), clean.input());
            assert_eq!(opened.snapshot()?.model().comments().count(), 0);
        }
        assert_eq!(package.part(CONTENT)?, parts.bytes(CONTENT)?);
    }
    Ok(())
}

fn existing_annotation(name: &str) -> String {
    format!(
        r#"<office:annotation office:name="{name}" xmlns:d="{DC}"><d:creator>EOC</d:creator><d:date>1970-01-01T00:00:01Z</d:date><text:p>形势</text:p></office:annotation>"#
    )
}

fn selected_text(package: &Package, name: &str) -> Result<String> {
    let xml = parse(package.parts.text(CONTENT)?)?;
    let find = |tag| {
        xml.descendants()
            .find(|n| n.has_tag_name((OFFICE, tag)) && n.attribute((OFFICE, "name")) == Some(name))
            .ok_or(Error::InvalidXml)
    };
    let start = find("annotation")?.range().end;
    let end = find("annotation-end")?.range().start;
    Ok(xml
        .descendants()
        .filter(|n| {
            n.is_text()
                && n.range().start >= start
                && n.range().end <= end
                && !n
                    .ancestors()
                    .any(|a| a.has_tag_name((OFFICE, "annotation")))
        })
        .filter_map(|n| n.text())
        .collect())
}

#[test]
fn inserting_identical_text_at_both_boundaries_keeps_the_original_comment_on_the_formatted_middle_copy()
-> Result<()> {
    let root = existing_annotation("C");
    for profile in PROFILES {
        for (left, marked, right, start) in [
            ("", "形式", "", 0),
            (
                "<text:span>1</text:span>",
                "<text:span>形式</text:span>",
                "<text:span>2</text:span>",
                1,
            ),
        ] {
            let body = format!(
                r#"<text:p>{left}{root}{marked}<office:annotation-end office:name="C"/>{right}</text:p><text:p>4</text:p>"#
            );
            let parts = sample(profile, &body)?;
            let (package, doc) = Package::open(&parts.encode()?)?;
            let first = doc.snapshot()?;
            let id = first.model().order()[0];
            let (key, original) = first.model().comments().next().ok_or(Error::InvalidXml)?;
            let end = start + "形式".len();
            assert_eq!(
                original.target,
                CommentTarget::Text {
                    paragraph: id,
                    bytes: start..end
                }
            );
            let middle = end..end + "形式".len();
            let edited = doc.edit(first.version(), |tx| {
                tx.replace_utf8(
                    eoc_model::EditTarget::Object(id),
                    &[(start..start, "形式"), (end..end, "形式")],
                )?;
                tx.set_text_format(id, middle.clone(), bold())?;
                if profile == OdfVersion::V1_4Extended {
                    tx.reply_to_comment(
                        key,
                        CommentReply {
                            author: "2".into(),
                            created_unix_ms: 7,
                            text: "形势".into(),
                            parent: None,
                        },
                    )?;
                }
                Ok(())
            })?;
            assert_eq!(
                edited.model().comment(key)?.target,
                CommentTarget::Text {
                    paragraph: id,
                    bytes: middle.clone()
                }
            );
            let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
            let saved = reopened.snapshot()?;
            let p = saved.model().order()[0];
            let (thread, comment) = saved.model().comments().next().ok_or(Error::InvalidXml)?;
            assert_eq!(
                comment.target,
                CommentTarget::Text {
                    paragraph: p,
                    bytes: middle.clone()
                }
            );
            assert_eq!(
                saved.model().comment_thread(thread)?,
                edited.model().comment_thread(key)?
            );
            let value = paragraph(saved.model(), p)?;
            assert_eq!(
                value,
                if start == 0 {
                    "形式形式形式"
                } else {
                    "1形式形式形式2"
                }
            );
            assert_eq!(value.get(middle.clone()), Some("形式"));
            assert_eq!(
                saved.model().text_formats(p)?,
                &[TextFormat {
                    bytes: middle.clone(),
                    format: bold()
                }]
            );
            assert_eq!(selected_text(&copy, "C")?, "形式");
            assert!(copy.parts.text(CONTENT)?.contains(&root));
            if start != 0 {
                let xml = parse(copy.parts.text(CONTENT)?)?;
                let body = odf::body(xml.root_element(), DocumentApp::Doc)?;
                let first_span = units(body)
                    .next()
                    .and_then(|n| n.first_element_child())
                    .ok_or(Error::InvalidXml)?;
                assert!(first_span.has_tag_name((TEXT, "span")));
                assert_eq!(text::read(first_span, MAX_EXPANDED_BYTES)?, "1形式");
            }
            let appended = reopened.edit(saved.version(), |tx| {
                tx.replace_utf8(
                    eoc_model::EditTarget::Object(p),
                    &[(middle.end..middle.end, "3")],
                )?;
                if profile == OdfVersion::V1_4Extended {
                    tx.reply_to_comment(
                        thread,
                        CommentReply {
                            author: "3".into(),
                            created_unix_ms: 8,
                            text: "1".into(),
                            parent: Some(0),
                        },
                    )?;
                }
                Ok(())
            })?;
            let (again, next) = Package::open(&copy.encode(&appended)?)?;
            let after = next.snapshot()?;
            let final_id = after.model().order()[0];
            let (final_key, comment) = after.model().comments().next().ok_or(Error::InvalidXml)?;
            assert_eq!(
                comment.target,
                CommentTarget::Text {
                    paragraph: final_id,
                    bytes: middle.clone()
                }
            );
            assert_eq!(
                after.model().comment_thread(final_key)?,
                appended.model().comment_thread(thread)?
            );
            assert_eq!(
                paragraph(after.model(), final_id)?.get(middle.end..middle.end + 1),
                Some("3")
            );
            assert_eq!(selected_text(&again, "C")?, "形式");
            assert_eq!(
                after.model().text_formats(final_id)?,
                appended.model().text_formats(p)?
            );
            let undo = doc.undo(edited.version())?;
            let (unmodified, _) = Package::open(&package.encode(&undo)?)?;
            assert_eq!(unmodified.part(CONTENT)?, parts.bytes(CONTENT)?);
        }
    }
    Ok(())
}

#[test]
fn a_local_comment_cannot_unlock_an_opaque_or_cross_paragraph_change() -> Result<()> {
    let root = existing_annotation("C");
    let local = format!(r#"1{root}形式<office:annotation-end office:name="C"/>2"#);
    let other = existing_annotation("D");
    let region = format!(
        r#"<text:tracked-changes><text:changed-region xml:id="A"><text:insertion><office:change-info xmlns:d="{DC}"><d:creator>1</d:creator><d:date>1970-01-01T00:00:00Z</d:date></office:change-info></text:insertion></text:changed-region></text:tracked-changes>"#
    );
    for (protected, index) in [
        (
            format!(r#"<text:p>{local}<x:k xmlns:x="urn:x"/></text:p>"#),
            0,
        ),
        (
            format!(
                r#"{region}<text:p><text:change-start text:change-id="A"/>0</text:p><text:p>{local}</text:p><text:p>3<text:change-end text:change-id="A"/></text:p>"#
            ),
            1,
        ),
        (
            format!(
                r#"<text:p>{other}0</text:p><text:p>{local}</text:p><text:p>3<office:annotation-end office:name="D"/></text:p>"#
            ),
            1,
        ),
    ] {
        let parts = sample(
            OdfVersion::V1_4Extended,
            &format!("{protected}<text:p>4</text:p>"),
        )?;
        let (mut package, doc) = Package::open_first_bytes(&parts.encode()?, 1)?;
        while let Some(batch) = package.prepare_load(1)? {
            package.publish_load(&doc, batch)?;
        }
        let loaded = doc.snapshot()?;
        let order = loaded.model().order();
        let id = order[index];
        assert_eq!(paragraph(loaded.model(), id)?, "1形式2");
        assert_eq!(loaded.model().capability(id)?, Capability::Preserve);
        assert_eq!(loaded.model().comments().count(), 0);
        let blocked = doc.edit(loaded.version(), |tx| {
            tx.replace_utf8(eoc_model::EditTarget::Object(id), &[(1..1, "3")])
        });
        assert!(matches!(blocked, Err(ModelError::Restricted { .. })));
        let blocked = doc.edit(loaded.version(), |tx| tx.set_text_format(id, 1..7, bold()));
        assert!(matches!(blocked, Err(ModelError::Restricted { .. })));
        assert_eq!(doc.snapshot()?.version(), loaded.version());
        let final_id = *order.last().ok_or(Error::InvalidPackage)?;
        let fixed = doc.edit(loaded.version(), |tx| {
            tx.replace(final_id, Object::Paragraph("5".into()))
        })?;
        let (copy, reopened) = Package::open(&package.encode(&fixed)?)?;
        assert_eq!(
            copy.parts.text(CONTENT)?,
            parts.text(CONTENT)?.replace(">4<", ">5<")
        );
        let saved = reopened.snapshot()?;
        assert_eq!(
            saved.model().capability(saved.model().order()[index])?,
            Capability::Preserve
        );
    }
    Ok(())
}
