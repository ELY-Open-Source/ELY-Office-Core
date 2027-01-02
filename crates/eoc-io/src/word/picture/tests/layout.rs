use eoc_model::{AnchorAlign, HorizontalOrigin, VerticalOrigin, WrapSide};

use super::*;

mod layers;
mod transforms;

const PATH: &[(i32, i32)] = &[
    (0, 0),
    (0, 21600),
    (8000, 15000),
    (21600, 21600),
    (21600, 0),
];
const SQUARE: &str = r#"<wp:wrapSquare distT="34" distR="35" wrapText="right" x:q="4"/>"#;

fn anchor(class: Conformance, key: u32, z: u32, wrap: &str) -> String {
    frame(class, key)
        .replace(r#"<wp:inline distT="0">"#, &format!(r#"<wp:anchor distT="10" distR="11" distB="12" distL="13" relativeHeight="{z}" simplePos="false" behindDoc="0" allowOverlap="0" locked="0" layoutInCell="true" x:a="7">
<wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>-712</wp:posOffset></wp:positionH>
<wp:positionV relativeFrom="paragraph"><wp:align>bottom</wp:align></wp:positionV>"#))
        .replace("<wp:docPr", &format!("{wrap}<wp:docPr"))
        .replace("</wp:inline>", "</wp:anchor>")
}

fn at(model: &Model, index: usize) -> Result<&PictureLayout> {
    model
        .picture_layout(model.order()[index])?
        .ok_or(Error::InvalidPackage)
}

fn body(package: &Package) -> Result<&str> {
    std::str::from_utf8(package.part(MAIN)?).map_err(|_| Error::InvalidXml)
}

#[test]
fn insert_all_seven_wrap_modes_and_read_back_their_origins_distances_and_contours() -> Result<()> {
    let layouts = [
        PictureLayout {
            distances: [7, 8, 9, 10],
            ..PictureLayout::default()
        },
        PictureLayout {
            wrap: WrapMode::Square,
            side: WrapSide::Left,
            horizontal: HorizontalOrigin::Character,
            vertical: VerticalOrigin::Line,
            align_x: Some(AnchorAlign::Start),
            align_y: Some(AnchorAlign::End),
            locked: true,
            distances: [10, 20, 30, 40],
            ..PictureLayout::default()
        },
        PictureLayout {
            wrap: WrapMode::Tight,
            side: WrapSide::Right,
            horizontal: HorizontalOrigin::Column,
            vertical: VerticalOrigin::Paragraph,
            contour: PATH.to_vec(),
            allow_overlap: false,
            distances: [40, 30, 20, 10],
            ..PictureLayout::default()
        },
        PictureLayout {
            wrap: WrapMode::Through,
            side: WrapSide::Largest,
            horizontal: HorizontalOrigin::Margin,
            vertical: VerticalOrigin::Margin,
            align_x: Some(AnchorAlign::Inside),
            align_y: Some(AnchorAlign::Outside),
            contour: vec![(-1, 0), (1, 0), (0, 21600), (-1, 0)],
            ..PictureLayout::default()
        },
        PictureLayout {
            wrap: WrapMode::TopBottom,
            align_x: Some(AnchorAlign::Center),
            align_y: Some(AnchorAlign::Start),
            layout_in_cell: false,
            ..PictureLayout::default()
        },
        PictureLayout {
            wrap: WrapMode::Behind,
            ..PictureLayout::default()
        },
        PictureLayout {
            wrap: WrapMode::InFront,
            align_x: Some(AnchorAlign::End),
            align_y: Some(AnchorAlign::Center),
            ..PictureLayout::default()
        },
        PictureLayout {
            wrap: WrapMode::Through,
            ..PictureLayout::default()
        },
    ];
    for class in [Strict, Transitional] {
        let (package, doc) = Package::create(FileFormat::Docx(class))?;
        let base = doc.snapshot()?;
        let zero = picture(GIF, 0, Crop::default())?;
        let offset = picture(GIF, -900, Crop::default())?;
        let edited = doc.edit(base.version(), |tx| {
            for properties in &layouts {
                let id = tx.insert(if properties.wrap == WrapMode::Tight {
                    offset.clone()
                } else {
                    zero.clone()
                })?;
                tx.set_picture_layout(id, properties.clone())?;
            }
            Ok(())
        })?;
        let (saved, reopened) = Package::open(&package.encode(&edited)?)?;
        let round_trip = reopened.snapshot()?;
        assert_objects(edited.model(), round_trip.model())?;
        assert_eq!(round_trip.model().diagnostics().count(), 0);
        for (n, expected) in layouts.iter().enumerate() {
            let index = base.model().order().len() + n;
            assert_eq!(at(round_trip.model(), index)?, expected);
            assert_eq!(image(round_trip.model(), index)?.data.bytes(), GIF);
        }
        let xml = body(&saved)?;
        for tag in [
            r#"<wp:inline distT="7" distR="8" distB="9" distL="10">"#,
            r#"<wp:positionH relativeFrom="character"><wp:align>left</wp:align>"#,
            r#"<wp:positionV relativeFrom="line"><wp:align>bottom</wp:align>"#,
            r#"<wp:positionH relativeFrom="column"><wp:posOffset>-900</wp:posOffset>"#,
            r#"<wp:positionV relativeFrom="paragraph"><wp:posOffset>200</wp:posOffset>"#,
            r#"<wp:positionV relativeFrom="margin"><wp:align>outside</wp:align>"#,
            r#"<wp:wrapSquare wrapText="left"/>"#,
            r#"<wp:wrapTight wrapText="right">"#,
            r#"<wp:wrapThrough wrapText="largest">"#,
            "<wp:wrapTopAndBottom/>",
            r#"<wp:wrapPolygon edited="0"><wp:start x="0" y="0"/>"#,
            r#"<wp:lineTo x="8000" y="15000"/>"#,
        ] {
            assert!(xml.contains(tag), "{tag}");
        }
        assert_eq!(xml.matches("<wp:wrapNone/>").count(), 2);
        assert_eq!(xml.matches(r#"behindDoc="1""#).count(), 1);
    }
    Ok(())
}

#[test]
fn convert_an_attached_inline_picture_without_replacing_the_shared_graphic_or_adjacent_text()
-> Result<()> {
    for class in [Strict, Transitional] {
        let first = frame(class, 4)
            .replace("<wp:inline ", r#"<wp:inline x:mark="5" "#)
            .replace("wp:", "d:")
            .replace(
                "<w:drawing>",
                &format!(r#"<w:drawing xmlns:d="{}">"#, class.word_drawing()),
            );
        let last = anchor(class, 5, 50, SQUARE);
        let parts = fixture(
            class,
            &format!(
                "<w:p><w:r><w:t>1</w:t>{first}<w:t>2</w:t></w:r></w:p><w:p><w:r>{last}</w:r></w:p>"
            ),
        )?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[1];
        let layout = PictureLayout {
            wrap: WrapMode::Tight,
            side: WrapSide::Largest,
            horizontal: HorizontalOrigin::Character,
            vertical: VerticalOrigin::Paragraph,
            contour: PATH.to_vec(),
            distances: [88, 0, 55, 77],
            ..PictureLayout::default()
        };
        let changed = doc.edit(start.version(), |tx| {
            tx.set_picture_layout(id, layout.clone())
        })?;
        let (saved, reopened) = Package::open(&package.encode(&changed)?)?;
        let check = reopened.snapshot()?;
        assert_objects(start.model(), check.model())?;
        assert_eq!(at(check.model(), 1)?, &layout);
        let xml = body(&saved)?;
        assert!(xml.contains(&last));
        assert!(xml.contains(r#"<d:anchor "#) && xml.contains(r#"x:mark="5""#));
        assert!(xml.contains(r#"relativeHeight="49""#));
        assert!(xml.contains(r#"x:attr="U""#) && xml.contains(r#"x:k="1""#));
        assert_eq!(saved.part(RELS)?, parts.bytes(RELS)?);
        assert_eq!(saved.part(SOURCE)?, GIF);

        let id = check.model().order()[1];
        let inline = PictureLayout {
            distances: [1, 0, 4, 5],
            ..PictureLayout::default()
        };
        let changed = reopened.edit(check.version(), |tx| {
            tx.set_picture_layout(id, inline.clone())
        })?;
        let (saved, again) = Package::open(&saved.encode(&changed)?)?;
        let check = again.snapshot()?;
        assert_objects(start.model(), check.model())?;
        assert_eq!(at(check.model(), 1)?, &inline);
        let xml = body(&saved)?;
        assert!(xml.contains(&last));
        assert!(xml.contains("<d:inline ") && xml.contains(r#"x:mark="5""#));
        assert_eq!(xml.matches("relativeHeight=").count(), 1);
        assert!(!xml.contains("wrapPolygon"));
        assert_eq!(saved.part(RELS)?, parts.bytes(RELS)?);
        let undo = doc.undo(doc.snapshot()?.version())?;
        let (restored, _) = Package::open(&package.encode(&undo)?)?;
        assert_eq!(restored.part(MAIN)?, parts.bytes(MAIN)?);
    }
    Ok(())
}

#[test]
fn wrapped_distance_precedence_survives_changes_to_origins_contours_and_sides() -> Result<()> {
    for class in [Strict, Transitional] {
        let source = anchor(class, 3, 20, SQUARE);
        let parts = fixture(class, &format!("<w:p><w:r>{source}</w:r></w:p>"))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let mut object = base.model().object(id)?.clone();
        let Object::Drawing(drawing) = &mut object else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!((drawing.left_emu, drawing.top_emu), (-712, 0));
        drawing.left_emu = 0;
        assert_eq!(
            at(base.model(), 0)?,
            &PictureLayout {
                wrap: WrapMode::Square,
                side: WrapSide::Right,
                horizontal: HorizontalOrigin::Column,
                vertical: VerticalOrigin::Paragraph,
                align_y: Some(AnchorAlign::End),
                distances: [34, 35, 12, 13],
                allow_overlap: false,
                ..PictureLayout::default()
            }
        );
        let through = PictureLayout {
            wrap: WrapMode::Through,
            side: WrapSide::Both,
            horizontal: HorizontalOrigin::Margin,
            vertical: VerticalOrigin::Line,
            align_x: Some(AnchorAlign::Inside),
            distances: [34, 44, 12, 66],
            contour: PATH.to_vec(),
            layout_in_cell: false,
            ..PictureLayout::default()
        };
        let changed = doc.edit(base.version(), |tx| {
            tx.replace(id, object)?;
            tx.set_picture_layout(id, through.clone())
        })?;
        let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
        let current = reopened.snapshot()?;
        assert_objects(changed.model(), current.model())?;
        assert_eq!(at(current.model(), 0)?, &through);
        let xml = body(&copy)?;
        assert!(xml.contains(r#"<wp:positionH relativeFrom="margin"><wp:align>inside</wp:align>"#));
        assert!(
            xml.contains(r#"<wp:positionV relativeFrom="line"><wp:posOffset>0</wp:posOffset>"#)
        );
        assert!(xml.contains(r#"x:a="7""#) && xml.contains(r#"x:q="4""#));
        assert!(xml.contains(r#"relativeHeight="20""#));
        let tree = xml::parse(xml)?;
        let wp = class.word_drawing();
        let anchor = tree
            .descendants()
            .find(|n| n.has_tag_name((wp, "anchor")))
            .unwrap();
        let wrap = child(anchor, wp, "wrapThrough")?;
        assert_eq!(anchor.attribute("distT"), Some("34"));
        assert_eq!(anchor.attribute("distR"), Some("11"));
        assert_eq!(wrap.attribute("distT"), None);
        assert_eq!(wrap.attribute("distR"), Some("44"));
        assert_eq!(wrap.attribute("wrapText"), Some("bothSides"));

        let id = current.model().order()[0];
        let mut tight = through;
        tight.wrap = WrapMode::Tight;
        tight.side = WrapSide::Left;
        tight.contour[2] = (7000, 12000);
        tight.contour.push((0, 0));
        let changed = reopened.edit(current.version(), |tx| {
            tx.set_picture_layout(id, tight.clone())
        })?;
        let (copy, reopened) = Package::open(&copy.encode(&changed)?)?;
        let current = reopened.snapshot()?;
        assert_eq!(at(current.model(), 0)?, &tight);
        let xml = body(&copy)?;
        assert!(xml.contains(r#"<wp:lineTo x="7000" y="12000"/>"#));
        assert!(xml.contains(r#"<wp:lineTo x="0" y="0"/></wp:wrapPolygon>"#));

        let id = current.model().order()[0];
        let top = PictureLayout {
            wrap: WrapMode::TopBottom,
            side: WrapSide::Both,
            contour: Vec::new(),
            ..tight
        };
        let changed = reopened.edit(current.version(), |tx| {
            tx.set_picture_layout(id, top.clone())
        })?;
        let (copy, reopened) = Package::open(&copy.encode(&changed)?)?;
        assert_eq!(at(reopened.snapshot()?.model(), 0)?, &top);
        let xml = body(&copy)?;
        assert!(xml.contains(r#"x:q="4""#) && xml.contains("<wp:wrapTopAndBottom"));
        assert!(!xml.contains("wrapPolygon") && !xml.contains("wrapText="));
        assert_eq!(copy.part(SOURCE)?, GIF);
        assert_eq!(copy.part(RELS)?, parts.bytes(RELS)?);
    }
    Ok(())
}

/// Word puts every picture with tight wrapping behind the text.
#[test]
fn a_picture_behind_the_text_can_still_be_wrapped() -> Result<()> {
    for class in [Strict, Transitional] {
        let wrap = r#"<wp:wrapTight wrapText="bothSides"><wp:wrapPolygon edited="0"><wp:start x="0" y="0"/><wp:lineTo x="0" y="21465"/><wp:lineTo x="21668" y="21465"/><wp:lineTo x="21668" y="0"/><wp:lineTo x="0" y="0"/></wp:wrapPolygon></wp:wrapTight>"#;
        let picture = anchor(class, 1, 10, wrap).replace(r#"behindDoc="0""#, r#"behindDoc="1""#);
        let parts = fixture(class, &format!("<w:p><w:r>{picture}</w:r></w:p>"))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let layout = at(base.model(), 0)?.clone();
        assert!(layout.behind && layout.is_behind());
        assert_eq!(layout.wrap, WrapMode::Tight);
        for (wrap, behind) in [(WrapMode::Square, "1"), (WrapMode::InFront, "0")] {
            let id = base.model().order()[0];
            let next = PictureLayout {
                wrap,
                contour: Vec::new(),
                ..layout.clone()
            };
            let changed = doc.edit(doc.snapshot()?.version(), |tx| {
                tx.set_picture_layout(id, next.clone())
            })?;
            let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
            assert!(body(&copy)?.contains(&format!(r#"behindDoc="{behind}""#)));
            assert_eq!(at(reopened.snapshot()?.model(), 0)?.wrap, wrap);
        }
    }
    Ok(())
}

#[test]
fn copies_get_a_free_layer_on_their_side_of_the_text_and_preserve_other_z_values() -> Result<()> {
    for class in [Strict, Transitional] {
        let first = anchor(class, 1, 10, "<wp:wrapNone/>");
        let second =
            anchor(class, 2, 1, "<wp:wrapNone/>").replace(r#"behindDoc="0""#, r#"behindDoc="1""#);
        let last = anchor(class, 3, 30, "<wp:wrapNone/>");
        let parts = fixture(
            class,
            &format!(
                "<w:p><w:r>{first}</w:r></w:p><w:p><w:r>{second}</w:r></w:p><w:p><w:r>{last}</w:r></w:p>"
            ),
        )?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let changed = doc.edit(base.version(), |tx| {
            let copy = tx.duplicate(id)?;
            tx.move_to(copy, 1)
        })?;
        let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
        let current = reopened.snapshot()?;
        assert_objects(changed.model(), current.model())?;
        assert_eq!(at(current.model(), 1)?, at(base.model(), 0)?);
        assert_eq!(at(current.model(), 2)?.wrap, WrapMode::Behind);
        let xml = body(&copy)?;
        assert!(xml.contains(&first) && xml.contains(&second) && xml.contains(&last));
        let tree = xml::parse(xml)?;
        let levels: Vec<_> = tree
            .descendants()
            .filter_map(|n| n.attribute("relativeHeight"))
            .collect();
        assert_eq!(levels, ["10", "29", "1", "30"]);
        assert_eq!(copy.part(RELS)?, parts.bytes(RELS)?);
        assert_eq!(copy.part(SOURCE)?, GIF);
    }
    Ok(())
}

#[test]
fn simple_page_coordinates_are_exclusive_and_wide_offsets_require_a_page_origin() -> Result<()> {
    for class in [Strict, Transitional] {
        let source = anchor(class, 1, 13, "<wp:wrapNone/>")
            .replace(r#"simplePos="false""#, r#"simplePos="true""#)
            .replace(
                r#"<wp:simplePos x="0" y="0"/>"#,
                r#"<wp:simplePos x="-1.25in" y="1cm"/>"#,
            );
        let parts = fixture(class, &format!("<w:p><w:r>{source}</w:r></w:p>"))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let mut object = base.model().object(id)?.clone();
        let Object::Drawing(d) = &mut object else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!((d.left_emu, d.top_emu), (-1_143_000, 360_000));
        assert_eq!(at(base.model(), 0)?.horizontal, HorizontalOrigin::Page);
        assert_eq!(at(base.model(), 0)?.vertical, VerticalOrigin::Page);
        assert_eq!(at(base.model(), 0)?.align_y, None);
        d.left_emu = 2_147_483_648;
        let changed = doc.edit(base.version(), |tx| tx.replace(id, object))?;
        let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
        assert_objects(changed.model(), reopened.snapshot()?.model())?;
        assert!(body(&copy)?.contains(r#"<wp:simplePos x="2147483648" y="1cm"/>"#));
        let col = PictureLayout {
            wrap: WrapMode::InFront,
            horizontal: HorizontalOrigin::Column,
            ..PictureLayout::default()
        };
        let invalid = doc.edit(changed.version(), |tx| tx.set_picture_layout(id, col))?;
        assert_eq!(package.encode(&invalid), Err(Error::Unrepresentable));
        assert_eq!(package.part(MAIN)?, parts.bytes(MAIN)?);
    }
    Ok(())
}

#[test]
fn locked_position_and_unknown_metadata_refuse_destructive_changes() -> Result<()> {
    for class in [Strict, Transitional] {
        let source = anchor(class, 1, 7, "<wp:wrapNone/>")
            .replace(r#"locked="0""#, r#"locked="true""#)
            .replace("<wp:posOffset>", r#"<wp:posOffset x:attr="U">"#);
        let parts = fixture(class, &format!("<w:p><w:r>{source}</w:r></w:p>"))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let mut object = base.model().object(id)?.clone();
        let Object::Drawing(d) = &mut object else {
            return Err(Error::InvalidPackage);
        };
        d.left_emu = 0;
        let locked = doc.edit(base.version(), |tx| tx.replace(id, object))?;
        assert_eq!(package.encode(&locked), Err(Error::Unrepresentable));
        let properties = PictureLayout {
            wrap: WrapMode::Behind,
            align_x: Some(AnchorAlign::Center),
            ..PictureLayout::default()
        };
        let unlocked = doc.edit(locked.version(), |tx| {
            tx.set_picture_layout(id, properties.clone())
        })?;
        let (copy, reopened) = Package::open(&package.encode(&unlocked)?)?;
        assert_eq!(at(reopened.snapshot()?.model(), 0)?, &properties);
        assert!(body(&copy)?.contains(r#"<wp:align x:attr="U">center</wp:align>"#));
        assert!(body(&copy)?.contains(r#"relativeHeight="7""#));
        let inline = doc.edit(unlocked.version(), |tx| {
            tx.set_picture_layout(id, PictureLayout::default())
        })?;
        assert_eq!(package.encode(&inline), Err(Error::Unrepresentable));
        assert_eq!(package.part(MAIN)?, parts.bytes(MAIN)?);
    }
    Ok(())
}

#[test]
fn unresolved_origins_ambiguous_offsets_and_invalid_contours_stay_with_the_original_paragraph()
-> Result<()> {
    for class in [Strict, Transitional] {
        let base = anchor(class, 1, 1, SQUARE);
        let malformed = [
            base.replace(r#"relativeFrom="column""#, r#"relativeFrom="leftMargin""#),
            base.replace(r#"locked="0""#, r#"locked="2""#),
            base.replace("</wp:positionH>", "<wp:align>left</wp:align></wp:positionH>"),
            base.replace(">-712<", ">2147483648<"),
            base.replace("distT=\"34\"", "distT=\"-1\""),
            base.replace(SQUARE, &format!("{SQUARE}<wp:wrapNone/>")),
            base.replace(SQUARE, r#"<wp:wrapThrough wrapText="bothSides"/>"#),
            base.replace(SQUARE, r#"<wp:wrapTight wrapText="left"><wp:wrapPolygon><wp:start x="0" y="0"/><wp:lineTo x="1" y="2"/><wp:lineTo x="2" y="4"/></wp:wrapPolygon></wp:wrapTight>"#),
        ];
        for drawing in malformed {
            let parts = fixture(class, &format!("<w:p><w:r>{drawing}</w:r></w:p><w:p/>"))?;
            let (package, doc) = Package::open(&parts.encode()?)?;
            let start = doc.snapshot()?;
            let ids = start.model().order();
            assert_eq!(ids.len(), 2);
            assert_eq!(start.model().capability(ids[0])?, Capability::Preserve);
            assert_eq!(start.model().picture_layout(ids[0])?, None);
            let edit = doc.edit(start.version(), |tx| {
                tx.replace(ids[1], Object::Paragraph("7".into()))
            })?;
            let (saved, _) = Package::open(&package.encode(&edit)?)?;
            assert!(body(&saved)?.contains(&drawing));
            assert_eq!(saved.part(SOURCE)?, GIF);
        }
    }
    Ok(())
}

#[test]
fn contour_limit_cannot_silently_convert_large_paths_to_opaque_objects() -> Result<()> {
    let wp = Strict.word_drawing();
    let points = r#"<wp:lineTo x="1" y="0"/>"#.repeat(65_534);
    for (extra, oversized) in [("", false), (r#"<wp:lineTo x="0" y="0"/>"#, true)] {
        let xml = format!(
            r#"<wp:anchor xmlns:wp="{wp}" relativeHeight="10" behindDoc="false" layoutInCell="1" allowOverlap="1" locked="0">
            <wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="page"><wp:posOffset>0</wp:posOffset></wp:positionH>
            <wp:positionV relativeFrom="page"><wp:posOffset>0</wp:posOffset></wp:positionV>
            <wp:wrapTight wrapText="left"><wp:wrapPolygon><wp:start x="0" y="0"/>{points}<wp:lineTo x="0" y="1"/>{extra}</wp:wrapPolygon></wp:wrapTight>
        </wp:anchor>"#
        );
        let tree = xml::parse(&xml)?;
        let result = placement::read(tree.root_element(), wp);
        if oversized {
            assert_eq!(result, Err(Error::Limit));
        } else {
            assert_eq!(result?.0.contour.len(), 65_536);
        }
    }
    Ok(())
}

#[test]
fn expanding_an_empty_wrap_keeps_its_literal_prefix_even_if_the_default_namespace_matches()
-> Result<()> {
    for class in [Strict, Transitional] {
        let wp = class.word_drawing();
        let wrap = format!(r#"<d:wrapSquare xmlns="{wp}" xmlns:d="{wp}" wrapText="left"/>"#);
        let source = anchor(class, 1, 12, &wrap);
        let parts = fixture(class, &format!("<w:p><w:r>{source}</w:r></w:p>"))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let mut next = at(start.model(), 0)?.clone();
        next.wrap = WrapMode::Through;
        next.contour = PATH.to_vec();
        let edited = doc.edit(start.version(), |tx| {
            tx.set_picture_layout(id, next.clone())
        })?;
        let (saved, opened) = Package::open(&package.encode(&edited)?)?;
        let xml = body(&saved)?;
        assert!(
            xml.contains("<d:wrapThrough ") && xml.contains("</d:wrapPolygon></d:wrapThrough>")
        );
        assert_eq!(at(opened.snapshot()?.model(), 0)?, &next);
        assert_eq!(saved.part(SOURCE)?, GIF);
    }
    Ok(())
}
