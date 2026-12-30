use super::*;
use eoc_model::{EditTarget, Object};

fn source(version: OdfVersion, frames: &str) -> Result<Parts> {
    let mut parts = sample(version)?;
    let xml = parts
        .text(CONTENT)?
        .replacen("<p:notes ", &format!("{frames}<p:notes "), 1);
    parts.set(CONTENT, xml)?;
    Ok(parts)
}

fn check_box(
    model: &Model,
    kind: PlaceholderKind,
    rect: SlideRect,
    inherits: bool,
) -> Result<ObjectId> {
    let mut found = None;
    for item in model.slide_layers(model.slides()[0])? {
        let Some(design) = model.box_design(item.id)? else {
            continue;
        };
        if design.placeholder != Some(slot(kind)) {
            continue;
        }
        assert!(found.replace(item.id).is_none());
        assert_eq!(design.inherit_frame, inherits);
        let Object::Drawing(drawing) = model.object(item.id)? else {
            panic!()
        };
        assert_eq!(SlideRect::from(drawing), rect);
    }
    Ok(found.unwrap())
}

fn frame<'a, 'i>(root: Node<'a, 'i>, role: &str) -> Node<'a, 'i> {
    let mut frames = root.descendants().filter(|n| {
        n.has_tag_name((DRAW, "frame")) && n.attribute((PRESENTATION, "class")) == Some(role)
    });
    let node = frames.next().unwrap();
    assert!(frames.next().is_none());
    node
}

#[test]
fn moving_a_frame_without_coordinates_detaches_only_that_role_until_layout_is_reapplied()
-> Result<()> {
    let frames = r#"<draw:frame p:class="outline"><draw:text-box><text:p>EOC</text:p></draw:text-box></draw:frame>
<draw:frame p:class="title" p:user-transformed="false" svg:x="1mm" svg:y="2mm" svg:width="50mm" svg:height="10mm"><draw:text-box><text:p>形式</text:p></draw:text-box></draw:frame>"#;
    let local = bounds(15, 68, 200, 90);
    let new_title = bounds(15, 22, 180, 30);
    let new_body = bounds(18, 66, 195, 85);
    for profile in PROFILES {
        let original = source(profile, frames)?;
        let (pkg, doc) = Package::open(&original.encode()?)?;
        let start = doc.snapshot()?;
        let page = start.model().slides()[0];
        let body = check_box(start.model(), Body, bounds(12, 70, 200, 90), true)?;
        check_box(start.model(), Title, bounds(20, 20, 160, 40), true)?;
        let selected = start.model().select_objects(page, &[body])?;
        let moved = doc.edit(start.version(), |tx| {
            tx.move_objects(&selected, [108_000, -72_000])
        })?;
        check_box(moved.model(), Body, local, false)?;
        let bytes = pkg.encode(&moved)?;
        let parts = Parts::read(&bytes)?;
        let content = parse(parts.text(CONTENT)?)?;
        let node = frame(content.root(), "outline");
        assert_eq!(
            node.attribute((PRESENTATION, "user-transformed")),
            Some("true")
        );
        assert_eq!(super::super::frame(node)?, Some(local));
        assert_eq!(parts.text(STYLES)?, original.text(STYLES)?);
        let (pkg, doc) = Package::open(&bytes)?;
        let start = doc.snapshot()?;
        check_box(start.model(), Body, local, false)?;
        let page = start.model().slides()[0];
        let layout = start.model().page_design(page)?.layout.clone().unwrap();
        let changed = doc.edit(start.version(), |tx| {
            let mut design = tx.model().slide_design().clone();
            let layer = &mut design.layouts.get_mut(&layout).unwrap().layer;
            layer.placeholder_frames.insert(slot(Title), new_title);
            layer.placeholder_frames.insert(slot(Body), new_body);
            tx.set_slide_design(design)
        })?;
        let (pkg, doc) = Package::open(&pkg.encode(&changed)?)?;
        let reloaded = doc.snapshot()?;
        for snapshot in [&changed, &reloaded] {
            let model = snapshot.model();
            check_box(model, Title, new_title, true)?;
            check_box(model, Body, local, false)?;
            assert_eq!(
                model.placeholder_frame(model.slides()[0], slot(Body))?,
                Some(new_body)
            );
        }
        let page = reloaded.model().slides()[0];
        let layout = reloaded
            .model()
            .page_design(page)?
            .layout
            .as_deref()
            .unwrap();
        let applied = doc.edit(reloaded.version(), |tx| tx.reapply_layout(page, layout))?;
        let bytes = pkg.encode(&applied)?;
        let parts = Parts::read(&bytes)?;
        let xml = parse(parts.text(CONTENT)?)?;
        let outline = frame(xml.root(), "outline");
        assert_eq!(
            outline.attribute((PRESENTATION, "user-transformed")),
            Some("false")
        );
        let reopened = Package::open(&bytes)?.1.snapshot()?;
        for snapshot in [&applied, &reopened] {
            let model = snapshot.model();
            let body = check_box(model, Body, new_body, true)?;
            let title = check_box(model, Title, new_title, true)?;
            assert_eq!(model.presented_box(body)?.text(), "EOC");
            assert_eq!(model.presented_box(title)?.text(), "形式");
        }
        let undone = doc.undo(applied.version())?;
        check_box(undone.model(), Body, local, false)?;
    }
    Ok(())
}

#[test]
fn a_local_frame_coincident_with_its_template_retains_format_when_rebound() -> Result<()> {
    let frames = r#"<draw:frame p:class="title" p:user-transformed="true" svg:x="20mm" svg:y="20mm" svg:width="160mm" svg:height="40mm"><draw:text-box><text:p>EOC</text:p></draw:text-box></draw:frame>"#;
    let rect = bounds(20, 20, 160, 40);
    for profile in PROFILES {
        let (pkg, doc) = Package::open(&source(profile, frames)?.encode()?)?;
        let start = doc.snapshot()?;
        let id = check_box(start.model(), Title, rect, false)?;
        let updated = doc.edit(start.version(), |tx| {
            tx.set_text_format(
                id,
                0..3,
                Format {
                    bold: Some(true),
                    ..Default::default()
                },
            )
        })?;
        let (pkg, doc) = Package::open(&pkg.encode(&updated)?)?;
        let start = doc.snapshot()?;
        let page = start.model().slides()[0];
        let id = check_box(start.model(), Title, rect, false)?;
        let name = start.model().page_design(page)?.layout.as_deref().unwrap();
        let applied = doc.edit(start.version(), |tx| tx.reapply_layout(page, name))?;
        assert_eq!(applied.model().object(id)?, start.model().object(id)?);
        let (pkg, doc) = Package::open(&pkg.encode(&applied)?)?;
        let start = doc.snapshot()?;
        let id = check_box(start.model(), Title, rect, true)?;
        let format = start.model().text_formats(id)?;
        assert_eq!(format.len(), 1);
        assert_eq!(format[0].bytes, 0..3);
        assert_eq!(format[0].format.bold, Some(true));
        let reset = doc.edit(start.version(), |tx| tx.reset_box_format(id))?;
        let reopened = Package::open(&pkg.encode(&reset)?)?.1.snapshot()?;
        let id = check_box(reopened.model(), Title, rect, true)?;
        assert_eq!(reopened.model().presented_box(id)?.text(), "EOC");
        assert!(reopened.model().text_formats(id)?.is_empty());
    }
    Ok(())
}

const PROMPT: &str = r#"<draw:frame p:class="title" p:user-transformed="false" p:placeholder="true"><draw:text-box><text:p>形势</text:p></draw:text-box></draw:frame>"#;

#[test]
fn editing_a_prompt_clears_the_placeholder_flag_and_keeps_the_frame_bound() -> Result<()> {
    let rect = bounds(20, 20, 160, 40);
    for profile in PROFILES {
        let original = source(profile, PROMPT)?;
        let (pkg, doc) = Package::open(&original.encode()?)?;
        let start = doc.snapshot()?;
        let id = check_box(start.model(), Title, rect, true)?;
        assert!(start.model().box_design(id)?.unwrap().edit_prompt);
        assert_eq!(start.model().effective_box(id)?.text(), "形势");
        assert_eq!(start.model().presented_box(id)?.text(), "");
        assert!(!start.model().slide_object_visible(id)?);
        let updated = doc.edit(start.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0.."形势".len(), "EOC")])
        })?;
        let bytes = pkg.encode(&updated)?;
        let parts = Parts::read(&bytes)?;
        let xml = parse(parts.text(CONTENT)?)?;
        let title = frame(xml.root(), "title");
        assert_eq!(
            title.attribute((PRESENTATION, "placeholder")),
            Some("false")
        );
        assert!(!parts.text(CONTENT)?.contains("形势"));
        let reopened = Package::open(&bytes)?.1.snapshot()?;
        for snapshot in [&updated, &reopened] {
            let model = snapshot.model();
            let id = check_box(model, Title, rect, true)?;
            assert!(!model.box_design(id)?.unwrap().edit_prompt);
            assert!(model.slide_object_visible(id)?);
            assert_eq!(model.presented_box(id)?.text(), "EOC");
        }
        let undone = doc.undo(updated.version())?;
        assert!(undone.model().box_design(id)?.unwrap().edit_prompt);
        assert!(!undone.model().slide_object_visible(id)?);
        let reverted = Parts::read(&pkg.encode(&undone)?)?;
        assert_eq!(reverted.text(CONTENT)?, original.text(CONTENT)?);
    }
    Ok(())
}

#[test]
fn user_text_equal_to_the_original_prompt_remains_visible_after_reopening() -> Result<()> {
    let rect = bounds(20, 20, 160, 40);
    for profile in PROFILES {
        let (pkg, doc) = Package::open(&source(profile, PROMPT)?.encode()?)?;
        let start = doc.snapshot()?;
        let id = check_box(start.model(), Title, rect, true)?;
        let first = doc.edit(start.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0.."形势".len(), "EOC")])
        })?;
        let next = doc.edit(first.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0..3, "形势")])
        })?;
        assert_eq!(start.model().object(id)?, next.model().object(id)?);
        assert!(!start.model().slide_object_visible(id)?);
        assert!(next.model().slide_object_visible(id)?);
        let saved = pkg.encode(&next)?;
        let reread = Package::open(&saved)?.1.snapshot()?;
        let title = check_box(reread.model(), Title, rect, true)?;
        assert!(!reread.model().box_design(title)?.unwrap().edit_prompt);
        assert!(reread.model().slide_object_visible(title)?);
        assert_eq!(reread.model().presented_box(title)?.text(), "形势");
    }
    Ok(())
}
