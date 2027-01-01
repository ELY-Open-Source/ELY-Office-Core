use std::io::{Cursor, Read, Write};
use std::num::NonZeroU32;
use std::sync::Arc;

use eoc::model::{
    AnimationEffect, BoxDesign, BoxFit, BoxOverflow, BoxWriting, DocumentId, Drawing, DrawingStyle,
    Fill, Model, ModelError, ObjectId, Shape, SlideAnimation, SlideId, SlideOverflowTarget::Object,
    SlideSize, Snapshot, Transaction,
};
use eoc::render::{EMU_PER_LOGICAL_PX, layout_slide_text, picture_data};
use eoc::show::preflight::{
    Boundary, Cause, Extent, Finding, Reference, ReferenceCheck, ReferenceRange, VisibilityError,
    inspect_visibility,
};
use eoc::text::Fonts;
use eoc::{
    Conformance::{Strict, Transitional},
    EditTarget,
    FileFormat::{self, Odp, Pptx},
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    SaveTarget, Session,
};
use zip::{ZipArchive, write::SimpleFileOptions};

const PX: u64 = EMU_PER_LOGICAL_PX as u64;
const FORMATS: [FileFormat; 6] = [
    Pptx(Strict),
    Pptx(Transitional),
    Odp(V1_2),
    Odp(V1_3),
    Odp(V1_4),
    Odp(V1_4Extended),
];
const LINES: &str = "AAA\nBBB\nCCC\nDDD";
const GIF: &[u8] =
    b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(Arc::from(
            include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        ))
        .unwrap();
    fonts
}

fn at(x: i64, y: i64, width: u64, height: u64, shape: Shape) -> Drawing {
    Drawing {
        left_emu: x * PX as i64,
        top_emu: y * PX as i64,
        width_emu: width * PX,
        height_emu: height * PX,
        shape,
    }
}

fn label(x: i64, y: i64, width: u64, height: u64, text: &str) -> Drawing {
    at(x, y, width, height, Shape::TextBox(text.into()))
}

/// The boxes here are sized for text without insets, which a PPTX file otherwise supplies.
fn design(change: impl FnOnce(&mut BoxDesign)) -> BoxDesign {
    let mut design = BoxDesign::default();
    design.properties.margins = [Some(0); 4];
    design.properties.fit = Some(BoxFit::None);
    design.properties.paragraph.format.font_size_hundredths_pt = NonZeroU32::new(1200);
    change(&mut design);
    design
}

fn solid(alpha: u8) -> DrawingStyle {
    DrawingStyle {
        fill: Some(Fill::Solid([10, 20, 30, alpha])),
        ..DrawingStyle::default()
    }
}

/// Author a deck, write it and return the reopened input.
fn reopen<'a>(
    session: &mut Session<'a>,
    format: FileFormat,
    edit: impl FnOnce(&mut Transaction<'_>, SlideId) -> Result<(), ModelError>,
) -> (DocumentId, Snapshot, Vec<u8>) {
    let id = session.create(format).unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let page = start.model().slides()[0];
    let edited = doc
        .edit(start.version(), |tx| {
            tx.set_slide_size(SlideSize {
                width_emu: 960 * PX,
                height_emu: 540 * PX,
            })?;
            edit(tx, page)
        })
        .unwrap();
    let bytes = session.encode(&edited, SaveTarget::NewFile).unwrap();
    session.close(id).unwrap();
    let id = session.open_bytes(&bytes).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    (id, snapshot, bytes)
}

fn texts(model: &Model) -> Vec<ObjectId> {
    let page = model.slides()[0];
    let layers = model.slide_layers(page).unwrap();
    layers
        .into_iter()
        .map(|l| l.id)
        .filter(|&id| EditTarget::Object(id).text(model).is_ok())
        .collect()
}

fn hidden(findings: &[Finding], id: ObjectId, cause: &Cause) -> Vec<(String, Option<Extent>)> {
    findings
        .iter()
        .filter(|f| f.target == Object(id) && f.cause == *cause)
        .filter_map(|f| {
            let text = f.text.as_ref()?;
            Some((format!("{:?}", text.bytes), f.hidden))
        })
        .collect()
}

fn cut(boundary: Boundary, reference: Reference) -> Cause {
    Cause::EngineTruncation {
        boundary,
        reference,
    }
}

fn whole(ranges: &[&str]) -> Vec<(String, Option<Extent>)> {
    ranges
        .iter()
        .map(|r| (r.to_string(), Some(Extent::Whole)))
        .collect()
}

/// The height that ends exactly at a line edge, so later lines are entirely outside.
fn line_height(model: &Model, id: ObjectId, fonts: &mut Fonts) -> u64 {
    layout_slide_text(fonts, &model.effective_box(id).unwrap())
        .unwrap()
        .lines[0]
        .height
}

fn two_lines(text: &str, design: BoxDesign) -> Drawing {
    let mut model = Model::default();
    let page = model.begin_slide().unwrap();
    let id = model
        .insert_on_slide(page, label(0, 0, 200, 500, text))
        .unwrap();
    model.set_box_design(id, design).unwrap();
    let mut drawing = label(20, 20, 200, 1, text);
    // ODF lengths keep a hundredth of a millimetre or better, far below one twip.
    drawing.height_emu = 2 * line_height(&model, id, &mut fonts());
    drawing
}

#[test]
fn source_clip_reference_overflow_and_engine_truncation_are_separate_records() {
    for format in FORMATS {
        let mut session = Session::default();
        let (document, snapshot, bytes) = reopen(&mut session, format, |tx, page| {
            let clipped = design(|d| {
                d.properties.vertical_overflow = Some(BoxOverflow::Clip);
                d.properties.clip_horizontal = Some(true);
            });
            for design in [clipped, design(|_| {}), design(|_| {}), design(|_| {})] {
                let id = tx.insert_on_slide(page, two_lines(LINES, design.clone()))?;
                tx.set_box_design(id, design)?;
            }
            Ok(())
        });
        let model = snapshot.model();
        let slide = model.slides()[0];
        let [clip, open, shown, lost] = texts(model).try_into().unwrap();
        let record = |id, overflow: &[(std::ops::Range<usize>, Option<Extent>)]| {
            let ranges = overflow
                .iter()
                .cloned()
                .map(|(bytes, hidden)| ReferenceRange { bytes, hidden })
                .collect();
            ReferenceCheck::new(&snapshot, slide, Object(id), "Reference 1.0", ranges).unwrap()
        };
        let evidence = [
            record(shown, &[(8..11, None)]),
            record(lost, &[(8..15, Some(Extent::Whole))]),
        ];
        let findings = inspect_visibility(&snapshot, &mut fonts(), &evidence).unwrap();
        assert!(
            findings
                .iter()
                .all(|f| f.version == snapshot.version() && f.slide == slide)
        );
        let reference = Cause::ReferenceOverflow {
            application: "Reference 1.0".into(),
        };
        let engine = |reference| cut(Boundary::Box, reference);
        assert_eq!(
            hidden(&findings, clip, &Cause::SourceClip),
            whole(&["8..15"]),
            "{format:?}"
        );
        assert_eq!(
            hidden(&findings, open, &engine(Reference::Unknown)),
            whole(&["8..15"])
        );
        assert_eq!(
            hidden(&findings, shown, &reference),
            [("8..11".to_owned(), None)]
        );
        assert_eq!(
            hidden(&findings, shown, &engine(Reference::Overflows)),
            whole(&["8..11"])
        );
        assert_eq!(
            hidden(&findings, shown, &engine(Reference::Fits)),
            whole(&["12..15"])
        );
        assert_eq!(hidden(&findings, lost, &reference), whole(&["8..15"]));
        let count = |id| findings.iter().filter(|f| f.target == Object(id)).count();
        // Text hidden by the source or by the reference application is not blamed on EOC.
        assert_eq!([clip, open, shown, lost].map(count), [1, 1, 3, 1]);

        let doc = session.document(document).unwrap();
        assert_eq!(doc.snapshot().unwrap().version(), snapshot.version());
        for id in [clip, open, shown, lost] {
            assert_eq!(EditTarget::Object(id).text(model).unwrap(), LINES);
            assert_eq!(model.effective_box(id).unwrap().fit, BoxFit::None);
        }
        assert_eq!(
            session.encode(&snapshot, SaveTarget::NewFile).unwrap(),
            bytes
        );
    }
}

#[test]
fn grouped_rotated_vertical_and_multi_column_text_is_located_by_source_range() {
    for format in FORMATS {
        let mut session = Session::default();
        let (_, snapshot, _) = reopen(&mut session, format, |tx, page| {
            let add = |tx: &mut Transaction<'_>, drawing, design| {
                let id = tx.insert_on_slide(page, drawing)?;
                tx.set_box_design(id, design)?;
                Ok::<_, ModelError>(id)
            };
            let columns = design(|d| {
                d.properties.columns = Some(2);
                d.properties.column_gap = Some(10 * PX);
            });
            let mut drawing = two_lines(LINES, design(|_| {}));
            drawing.height_emu /= 2;
            add(tx, drawing, columns)?;
            let vertical = design(|d| d.properties.writing = Some(BoxWriting::Vertical));
            let mut drawing = two_lines(LINES, design(|_| {}));
            std::mem::swap(&mut drawing.width_emu, &mut drawing.height_emu);
            drawing.left_emu = 300 * PX as i64;
            add(tx, drawing, vertical)?;
            let mut drawing = two_lines(LINES, design(|_| {}));
            drawing.left_emu = 400 * PX as i64;
            drawing.top_emu = 200 * PX as i64;
            let turned = add(tx, drawing, design(|_| {}))?;
            tx.set_drawing_style(
                turned,
                DrawingStyle {
                    angle: 90 * 60_000,
                    ..DrawingStyle::default()
                },
            )?;
            let inner = add(tx, two_lines(LINES, design(|_| {})), design(|_| {}))?;
            let other = tx.insert_on_slide(page, at(20, 120, 100, 20, Shape::Rectangle))?;
            let members = tx.model().select_objects(page, &[inner, other])?;
            let group = tx.group_objects(&members)?;
            tx.set_drawing_style(
                group,
                DrawingStyle {
                    angle: 180 * 60_000,
                    ..DrawingStyle::default()
                },
            )?;
            Ok(())
        });
        let model = snapshot.model();
        let [columns, vertical, turned, grouped] = texts(model).try_into().unwrap();
        assert!(model.slide_geometry(grouped).unwrap().corners_emu[0][0] > 200. * PX as f64);
        let findings = inspect_visibility(&snapshot, &mut fonts(), &[]).unwrap();
        let unknown = cut(Boundary::Box, Reference::Unknown);
        for id in [columns, vertical, turned, grouped] {
            assert_eq!(
                hidden(&findings, id, &unknown),
                whole(&["8..15"]),
                "{format:?} {id:?}"
            );
        }
        assert_eq!(findings.len(), 4, "{findings:#?}");
    }
}

#[test]
fn a_group_smaller_than_its_member_is_named_as_the_boundary() {
    let mut session = Session::default();
    let (_, snapshot, _) = reopen(&mut session, Pptx(Strict), |tx, page| {
        let left = tx.insert_on_slide(page, label(100, 100, 200, 40, "AAAAAAAAAAAA"))?;
        tx.set_box_design(left, design(|_| {}))?;
        let right = tx.insert_on_slide(page, at(100, 200, 200, 40, Shape::Rectangle))?;
        let members = tx.model().select_objects(page, &[left, right])?;
        let group = tx.group_objects(&members)?;
        let mut settings = tx.model().slide_object_settings(group)?.clone();
        let mut space = settings.child_space.unwrap();
        space.left_emu += 50 * PX as i64;
        settings.child_space = Some(space);
        tx.set_slide_object_settings(group, settings)
    });
    let model = snapshot.model();
    let [id] = texts(model).try_into().unwrap();
    let layers = model.slide_layers(model.slides()[0]).unwrap();
    let group = layers.iter().find(|l| l.id == id).unwrap().parent.unwrap();
    let findings = inspect_visibility(&snapshot, &mut fonts(), &[]).unwrap();
    let cause = cut(Boundary::Group(group), Reference::Unknown);
    let ranges = hidden(&findings, id, &cause);
    assert!(ranges[0].0.starts_with("0..") && ranges[0].1 == Some(Extent::Whole));
    assert!(ranges.iter().all(|r| !r.0.ends_with("..12")), "{ranges:?}");
}

#[test]
fn off_slide_and_covered_content_is_reported_and_animation_starts_are_kept() {
    for format in FORMATS {
        let mut session = Session::default();
        let (document, snapshot, bytes) = reopen(&mut session, format, |tx, page| {
            let add = |tx: &mut Transaction<'_>, drawing| {
                let id = tx.insert_on_slide(page, drawing)?;
                tx.set_box_design(id, design(|_| {}))?;
                Ok::<_, ModelError>(id)
            };
            let entering = add(tx, label(-300, 20, 200, 40, "ENTER"))?;
            add(tx, label(900, 20, 200, 40, "AAAAAAAAAAAA"))?;
            add(tx, label(20, 200, 200, 40, "UNDER"))?;
            add(tx, label(20, 300, 200, 40, "GLASS"))?;
            add(tx, label(20, 400, 200, 40, "PHOTO"))?;
            for (y, alpha) in [(190, 255), (290, 200)] {
                let id = tx.insert_on_slide(page, at(10, y, 300, 60, Shape::Rectangle))?;
                tx.set_drawing_style(id, solid(alpha))?;
            }
            let picture = eoc::model::Picture {
                data: picture_data(GIF.into()).unwrap(),
                crop: Default::default(),
                alt_text: String::new(),
            };
            tx.insert_on_slide(page, at(10, 390, 300, 60, Shape::Picture(picture)))?;
            tx.set_slide_animations(
                page,
                vec![SlideAnimation::new(entering, AnimationEffect::FlyIn)],
            )
        });
        let model = snapshot.model();
        let slide = model.slides()[0];
        let layers = model.slide_layers(slide).unwrap();
        let ids = layers.iter().map(|l| l.id).collect::<Vec<_>>();
        let findings = inspect_visibility(&snapshot, &mut fonts(), &[]).unwrap();
        let object = |id| {
            findings
                .iter()
                .filter(|f| f.target == Object(id) && f.text.is_none())
                .map(|f| (f.hidden.unwrap(), f.cause.clone()))
                .collect::<Vec<_>>()
        };
        let outside = |animated| Cause::OutsideSlide { animated };
        let under = |by| Cause::Covered {
            by,
            animated: false,
        };
        assert_eq!(object(ids[0]), [(Extent::Whole, outside(true))]);
        assert_eq!(hidden(&findings, ids[0], &outside(true)), whole(&["0..5"]));
        assert_eq!(object(ids[1]), [(Extent::Partial, outside(false))]);
        let ranges = hidden(&findings, ids[1], &outside(false));
        assert!(
            ranges
                .last()
                .is_some_and(|r| r.0.ends_with("..12") && r.1 == Some(Extent::Whole)),
            "{ranges:?}"
        );
        assert_eq!(object(ids[2]), [(Extent::Whole, under(ids[5]))]);
        assert_eq!(hidden(&findings, ids[2], &under(ids[5])), whole(&["0..5"]));
        assert!(object(ids[3]).is_empty());
        assert_eq!(hidden(&findings, ids[4], &under(ids[7])), whole(&["0..5"]));
        let doc = session.document(document).unwrap();
        let after = doc.snapshot().unwrap();
        assert_eq!(after.version(), snapshot.version());
        assert_eq!(after.model().slide_animations(slide).unwrap().len(), 1);
        assert!(
            after
                .model()
                .slide_geometry(ids[0])
                .unwrap()
                .bounds
                .left_emu
                < 0
        );
        assert_eq!(session.encode(&after, SaveTarget::NewFile).unwrap(), bytes);
    }
}

#[test]
fn ellipses_cover_only_what_lies_inside_the_curve() {
    let mut session = Session::default();
    let (_, snapshot, _) = reopen(&mut session, Pptx(Transitional), |tx, page| {
        for (x, y) in [(150, 140), (100, 100)] {
            let id = tx.insert_on_slide(page, label(x, y, 40, 20, "A"))?;
            tx.set_box_design(id, design(|_| {}))?;
        }
        let id = tx.insert_on_slide(page, at(98, 98, 160, 100, Shape::Ellipse))?;
        tx.set_drawing_style(id, solid(255))
    });
    let findings = inspect_visibility(&snapshot, &mut fonts(), &[]).unwrap();
    let [inside, corner] = texts(snapshot.model()).try_into().unwrap();
    assert!(findings.iter().any(|f| f.target == Object(inside)));
    assert!(findings.iter().all(|f| f.target != Object(corner)));
}

fn rewrite(bytes: Vec<u8>, change: impl Fn(&str, String) -> String) -> Vec<u8> {
    let mut input = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..input.len() {
        let mut file = input.by_index(i).unwrap();
        let path = file.name().unwrap().into_owned();
        if !path.ends_with(".xml") {
            out.raw_copy_file(file).unwrap();
            continue;
        }
        let mut xml = String::new();
        file.read_to_string(&mut xml).unwrap();
        out.start_file(&path, SimpleFileOptions::default()).unwrap();
        out.write_all(change(&path, xml).as_bytes()).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn inspect_file(bytes: &[u8]) -> (Snapshot, Vec<Finding>, Vec<u8>) {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    let findings = inspect_visibility(&snapshot, &mut fonts(), &[]).unwrap();
    let saved = session.encode(&snapshot, SaveTarget::NewFile).unwrap();
    (snapshot, findings, saved)
}

fn authored(format: FileFormat) -> Vec<u8> {
    let mut session = Session::default();
    reopen(&mut session, format, |tx, page| {
        let id = tx.insert_on_slide(page, two_lines(LINES, design(|_| {})))?;
        tx.set_box_design(id, design(|_| {}))
    })
    .2
}

#[test]
fn clip_attributes_written_by_other_applications_apply_to_their_own_axis() {
    for class in [Strict, Transitional] {
        for (attributes, vertical) in [
            (r#"vertOverflow="clip" horzOverflow="overflow""#, true),
            (r#"vertOverflow="ellipsis""#, true),
            (r#"vertOverflow="overflow" horzOverflow="clip""#, false),
        ] {
            let bytes = rewrite(authored(Pptx(class)), |path, xml| {
                if path.starts_with("ppt/slides/") {
                    assert_eq!(xml.matches("<a:bodyPr").count(), 1);
                    xml.replace("<a:bodyPr", &format!("<a:bodyPr {attributes}"))
                } else {
                    xml
                }
            });
            let (snapshot, findings, saved) = inspect_file(&bytes);
            let id = texts(snapshot.model())[0];
            let cause = if vertical {
                Cause::SourceClip
            } else {
                cut(Boundary::Box, Reference::Unknown)
            };
            assert_eq!(hidden(&findings, id, &cause), whole(&["8..15"]));
            assert_eq!(findings.len(), 1);
            assert_eq!(saved, bytes);
        }
    }
}

#[test]
fn an_odf_frame_style_can_declare_the_clip() {
    for version in [V1_2, V1_3, V1_4, V1_4Extended] {
        let bytes = rewrite(authored(Odp(version)), |path, xml| {
            if path != "content.xml" {
                return xml;
            }
            assert_eq!(xml.matches("draw:auto-grow-height=").count(), 1);
            xml.replace(
                "draw:auto-grow-height=",
                r#"style:overflow-behavior="clip" draw:auto-grow-height="#,
            )
        });
        let (snapshot, findings, saved) = inspect_file(&bytes);
        let id = texts(snapshot.model())[0];
        assert_eq!(hidden(&findings, id, &Cause::SourceClip), whole(&["8..15"]));
        assert_eq!(findings.len(), 1);
        assert_eq!(saved, bytes);
    }
}

#[test]
fn clip_settings_survive_conversion_or_are_refused() {
    let source = |vertical, horizontal| {
        let mut session = Session::default();
        reopen(&mut session, Pptx(Transitional), |tx, page| {
            let id = tx.insert_on_slide(page, two_lines(LINES, design(|_| {})))?;
            tx.set_box_design(
                id,
                design(|d| {
                    d.properties.vertical_overflow = vertical;
                    d.properties.clip_horizontal = horizontal;
                }),
            )
        })
        .2
    };
    for (vertical, horizontal, kept) in [
        (Some(BoxOverflow::Clip), Some(true), true),
        (Some(BoxOverflow::Visible), Some(false), true),
        (Some(BoxOverflow::Clip), None, false),
        (Some(BoxOverflow::Ellipsis), None, false),
    ] {
        let bytes = source(vertical, horizontal);
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let before = session.document(id).unwrap().snapshot().unwrap();
        let first = texts(before.model())[0];
        let stored = &before
            .model()
            .box_design(first)
            .unwrap()
            .unwrap()
            .properties;
        assert_eq!(
            (stored.vertical_overflow, stored.clip_horizontal),
            (vertical, horizontal)
        );
        let plan = session.plan_slide_range(
            &before,
            before.model().slides(),
            Odp(V1_4),
            Default::default(),
        );
        let converted = plan.and_then(|plan| plan.encode());
        assert_eq!(converted.is_ok(), kept, "{vertical:?} {horizontal:?}");
        let Ok(converted) = converted else { continue };
        let (after, findings, _) = inspect_file(&converted);
        let id = texts(after.model())[0];
        let clipped = vertical == Some(BoxOverflow::Clip);
        assert_eq!(
            after.model().effective_box(id).unwrap().clip_horizontal,
            clipped
        );
        assert_eq!(
            hidden(&findings, id, &Cause::SourceClip).is_empty(),
            !clipped
        );
    }
}

#[test]
fn stale_foreign_or_malformed_evidence_and_missing_fonts_are_errors() {
    let mut session = Session::default();
    let (document, snapshot, _) = reopen(&mut session, Pptx(Strict), |tx, page| {
        let id = tx.insert_on_slide(page, label(20, 20, 200, 40, "AÉA"))?;
        tx.set_box_design(id, design(|_| {}))?;
        tx.insert_on_slide(page, at(300, 20, 20, 20, Shape::Rectangle))?;
        tx.insert_slide(1).map(drop)
    });
    let model = snapshot.model();
    let [slide, other] = *model.slides() else {
        panic!()
    };
    let id = texts(model)[0];
    let shape = model.order().iter().copied().find(|&o| o != id).unwrap();
    let invalid = Err(ModelError::InvalidLocation);
    let new = |slide, id, name: &str, ranges: &[std::ops::Range<usize>]| {
        let ranges = ranges
            .iter()
            .cloned()
            .map(|bytes| ReferenceRange {
                bytes,
                hidden: None,
            })
            .collect();
        ReferenceCheck::new(&snapshot, slide, Object(id), name, ranges)
    };
    assert_eq!(new(slide, shape, "R", &[]), invalid);
    assert_eq!(new(other, id, "R", &[]), invalid);
    assert_eq!(new(slide, id, " ", &[]), invalid);
    for range in [0..2, 1..1, 0..9] {
        let ranges = std::slice::from_ref(&range);
        assert_eq!(new(slide, id, "R", ranges), invalid);
    }
    assert_eq!(new(slide, id, "R", &[3..4, 0..1]), invalid);
    let check = new(slide, id, "R", &[]).unwrap();
    let mut fonts = fonts();
    let twice = [check.clone(), check.clone()];
    let error = Err(VisibilityError::Model(ModelError::InvalidLocation));
    assert_eq!(inspect_visibility(&snapshot, &mut fonts, &twice), error);
    let doc = session.document(document).unwrap();
    let edited = doc
        .edit(snapshot.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0..1, "B")])
        })
        .unwrap();
    assert_eq!(
        inspect_visibility(&edited, &mut fonts, std::slice::from_ref(&check)),
        error
    );
    assert!(inspect_visibility(&snapshot, &mut fonts, &[check]).is_ok());
    assert!(matches!(
        inspect_visibility(&snapshot, &mut Fonts::default(), &[]),
        Err(VisibilityError::Text { slide: s, target, .. }) if s == slide && target == Object(id)
    ));
}

#[test]
fn a_clip_inherited_from_odf_defaults_applies_and_cannot_be_silently_overridden() {
    let bytes = rewrite(authored(Odp(V1_4)), |path, xml| {
        if path != "styles.xml" {
            return xml;
        }
        assert_eq!(xml.matches("<office:automatic-styles>").count(), 1);
        assert!(!xml.contains("<office:styles"));
        xml.replace(
            "<office:automatic-styles>",
            r#"<office:styles><style:default-style style:family="graphic"><style:graphic-properties style:overflow-behavior="clip"/></style:default-style></office:styles><office:automatic-styles>"#,
        )
    });
    let (snapshot, findings, _) = inspect_file(&bytes);
    let id = texts(snapshot.model())[0];
    assert_eq!(hidden(&findings, id, &Cause::SourceClip), whole(&["8..15"]));

    let mut session = Session::default();
    let document = session.open_bytes(&bytes).unwrap();
    let doc = session.document(document).unwrap();
    let start = doc.snapshot().unwrap();
    let id = texts(start.model())[0];
    let edited = doc
        .edit(start.version(), |tx| {
            let mut local = tx.model().box_design(id)?.unwrap().clone();
            local.properties.vertical_overflow = Some(BoxOverflow::Visible);
            local.properties.clip_horizontal = Some(false);
            tx.set_box_design(id, local)
        })
        .unwrap();
    assert!(session.encode(&edited, SaveTarget::NewFile).is_err());
    assert_eq!(session.encode(&start, SaveTarget::NewFile).unwrap(), bytes);
}

#[test]
fn a_box_grown_to_fit_is_checked_where_it_is_painted() {
    for (angle, flip_x) in [(0, false), (90, false), (35, false), (35, true)] {
        let find = |fit, height| {
            let mut session = Session::default();
            let (_, snapshot, _) = reopen(&mut session, Pptx(Strict), |tx, page| {
                let mut drawing = label(700, 440, 200, 1, LINES);
                drawing.height_emu = height;
                let id = tx.insert_on_slide(page, drawing)?;
                tx.set_box_design(id, design(|d| d.properties.fit = Some(fit)))?;
                tx.set_drawing_style(
                    id,
                    DrawingStyle {
                        angle: angle * 60_000,
                        flip_x,
                        ..solid(255)
                    },
                )
            });
            let id = texts(snapshot.model())[0];
            let content = snapshot.model().effective_box(id).unwrap();
            let layout = layout_slide_text(&mut fonts(), &content).unwrap();
            let findings = inspect_visibility(&snapshot, &mut fonts(), &[]).unwrap();
            let findings = findings
                .into_iter()
                .map(|f| (f.text, f.hidden, f.cause))
                .collect::<Vec<_>>();
            (layout.height, findings)
        };
        let (height, grown) = find(BoxFit::ResizeShape, 20 * PX);
        let (same, fixed) = find(BoxFit::None, height);
        assert!(height > 60 * PX && same == height);
        assert_eq!(grown, fixed, "{angle} {flip_x}");
    }
}

#[test]
fn inherited_fields_are_located_by_kind_and_accept_evidence() {
    use eoc::model::{Document, Placeholder, PlaceholderKind, SlideDesign, SlideRect};
    let mut model = Model::default();
    let page = model.begin_slide().unwrap();
    model
        .set_slide_size(SlideSize {
            width_emu: 960 * PX,
            height_emu: 540 * PX,
        })
        .unwrap();
    let mut deck = SlideDesign::default();
    let key = Placeholder {
        kind: PlaceholderKind::SlideNumber,
        index: None,
    };
    let frame = SlideRect {
        left_emu: 20 * PX as i64,
        top_emu: 535 * PX as i64,
        width_emu: 100 * PX,
        height_emu: 40 * PX,
    };
    deck.defaults.placeholder_frames.insert(key, frame);
    model.set_slide_design(deck).unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let target = eoc::model::SlideOverflowTarget::Field(key.kind);
    let range = ReferenceRange {
        bytes: 0..1,
        hidden: None,
    };
    let check = ReferenceCheck::new(&snapshot, page, target, "R", vec![range]).unwrap();
    let findings = inspect_visibility(&snapshot, &mut fonts(), &[check]).unwrap();
    assert!(findings.iter().all(|f| f.target == target));
    let causes = findings
        .iter()
        .map(|f| (f.text.is_some(), f.hidden.is_some(), f.cause.clone()))
        .collect::<Vec<_>>();
    let outside = Cause::OutsideSlide { animated: false };
    let recorded = Cause::ReferenceOverflow {
        application: "R".into(),
    };
    assert_eq!(
        causes,
        [
            (true, false, recorded),
            (false, true, outside.clone()),
            (true, true, outside)
        ]
    );
}

#[test]
fn a_picture_that_cannot_be_decoded_is_reported_instead_of_assumed_transparent() {
    use eoc::model::{Document, Picture, PictureData};
    let mut model = Model::default();
    let page = model.begin_slide().unwrap();
    model
        .set_slide_size(SlideSize {
            width_emu: 960 * PX,
            height_emu: 540 * PX,
        })
        .unwrap();
    model
        .insert_on_slide(page, label(20, 20, 200, 40, "A"))
        .unwrap();
    let data = PictureData::new(Arc::from(&GIF[..20]), 1, 1).unwrap();
    let picture = Picture {
        data,
        crop: Default::default(),
        alt_text: String::new(),
    };
    let id = model
        .insert_on_slide(page, at(10, 10, 300, 60, Shape::Picture(picture)))
        .unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let findings = inspect_visibility(&snapshot, &mut fonts(), &[]).unwrap();
    assert_eq!(findings.len(), 1, "{findings:#?}");
    assert_eq!(findings[0].target, Object(id));
    assert_eq!((&findings[0].text, findings[0].hidden), (&None, None));
    assert!(matches!(findings[0].cause, Cause::UnreadableCover { .. }));
}
