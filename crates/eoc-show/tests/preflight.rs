use eoc_model::*;
use eoc_show::{
    media::{Failure, LocalMedia},
    preflight::{Kind, MediaCheck, inspect},
};
use std::collections::BTreeMap;

const MOVIE: &[u8] = include_bytes!("../../../tests/fixtures/sync.mp4");

fn drawing(shape: Shape) -> Drawing {
    Drawing {
        top_emu: 0,
        left_emu: 0,
        width_emu: 100_000,
        height_emu: 100_000,
        shape,
    }
}

fn add(model: &mut Model, slide: SlideId, source: MediaSource) -> Result<ObjectId, ModelError> {
    let id = model.insert_on_slide(slide, drawing(Shape::Rectangle))?;
    model.record_slide_media(id, SlideMedia::new(MediaKind::Video, source))?;
    Ok(id)
}

#[test]
fn probes_use_only_authorized_bytes_and_cannot_be_replayed_into_a_later_revision()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let local = add(&mut model, first, MediaSource::Relative("sync.mp4".into()))?;
    let online = add(
        &mut model,
        first,
        MediaSource::Online("https://example.invalid/sync.mp4".into()),
    )?;
    let absent = add(
        &mut model,
        first,
        MediaSource::Missing("media/sync.mp4".into()),
    )?;
    let second = model.begin_slide()?;
    let part = add(
        &mut model,
        second,
        MediaSource::Part {
            mime: "video/mp4".into(),
            name: "Media/2.mp4".into(),
        },
    )?;
    let embedded = add(
        &mut model,
        second,
        MediaSource::Embedded {
            mime: "video/mp4".into(),
            bytes: MOVIE.into(),
        },
    )?;
    let doc = Document::new(model)?;
    let snap = doc.snapshot()?;
    let fonts = Default::default();
    let unchecked = inspect(&snap, &fonts, &[])?;
    assert_eq!(
        unchecked
            .iter()
            .filter(|i| i.kind() == Kind::UncheckedMedia)
            .count(),
        3
    );
    let never = |_: MediaKind, _: &[u8]| -> Result<u64, Failure> { panic!() };
    let denied = MediaCheck::probe(&snap, local, Ok(None), never)?;
    let checks = [
        denied.clone(),
        MediaCheck::probe(&snap, online, Ok(None), never)?,
        MediaCheck::probe(&snap, absent, Ok(None), never)?,
        MediaCheck::probe(&snap, part, Err(Failure::Missing), never)?,
        MediaCheck::probe(&snap, embedded, Ok(None), |k, bytes| {
            assert_eq!(k, MediaKind::Video);
            assert_eq!(bytes, MOVIE);
            Err(Failure::DecoderUnavailable)
        })?,
    ];
    let issues = inspect(&snap, &fonts, &checks)?;
    assert_eq!(
        issues
            .iter()
            .map(|i| (i.slide(), i.location().object().unwrap(), i.kind()))
            .collect::<Vec<_>>(),
        vec![
            (first, local, Kind::ExternalReference),
            (first, local, Kind::Unplayable(Failure::Unauthorized)),
            (first, online, Kind::ExternalReference),
            (first, online, Kind::Unplayable(Failure::Online)),
            (first, absent, Kind::MissingMedia),
            (second, part, Kind::MissingMedia),
            (
                second,
                embedded,
                Kind::Unplayable(Failure::DecoderUnavailable)
            ),
        ]
    );
    let grant = LocalMedia::authorize(&snap, first, local, MOVIE.into()).unwrap();
    let valid = MediaCheck::probe(&snap, local, Ok(Some(&grant)), |_, b| {
        assert_eq!(b, MOVIE);
        Ok(2000)
    })?;
    assert_eq!(
        inspect(&snap, &fonts, std::slice::from_ref(&valid))?
            .iter()
            .filter(|i| i.location().object() == Some(local))
            .count(),
        1
    );
    assert_eq!(
        inspect(&snap, &fonts, &[valid, denied]),
        Err(ModelError::InvalidMedia)
    );
    let newer = doc.edit(snap.version(), |tx| {
        tx.set_slide_notes(first, "形势".into())
    })?;
    assert_eq!(
        inspect(&newer, &fonts, &checks),
        Err(ModelError::InvalidMedia)
    );
    let stale = MediaCheck::probe(&newer, local, Ok(Some(&grant)), never)?;
    assert!(
        inspect(&newer, &fonts, &[stale])?
            .iter()
            .any(|i| i.kind() == Kind::Unplayable(Failure::Unauthorized))
    );
    Ok(())
}

#[test]
fn inherited_and_direct_faces_use_box_byte_offsets_and_invalid_actions_keep_page_identity()
-> Result<(), ModelError> {
    let mut m = Model::default();
    let first = m.begin_slide()?;
    let a = m.insert_on_slide(first, drawing(Shape::TextBox("形式\n形势".into())))?;
    let mut design = BoxDesign::default();
    design.properties.paragraph.format.font_family = Some("A".to_owned());
    design.paragraphs.entry(1).or_default().format.font_family = Some("B".to_owned());
    m.set_box_design(a, design)?;
    let page = m.begin_slide()?;
    let b = m.insert_on_slide(page, drawing(Shape::Rectangle))?;
    m.report_slide(
        page,
        DiagnosticKind::InvalidAction,
        Location::Source {
            part: "content.xml".into(),
            bytes: 17..35,
            object: Some(b),
        },
    )?;
    m.report_slide(
        page,
        DiagnosticKind::UnsupportedObject,
        Location::Source {
            part: "content.xml".into(),
            bytes: 41..52,
            object: None,
        },
    )?;
    let snap = Document::new(m)?.snapshot()?;
    let issues = inspect(&snap, &BTreeMap::from([("A".into(), ['形'].into())]), &[])?;
    assert_eq!(issues.len(), 4);
    let has = |p, k, location| {
        issues.iter().any(|i| {
            i.version() == snap.version()
                && i.slide() == p
                && i.kind() == k
                && i.location() == &location
        })
    };
    assert!(has(
        first,
        Kind::MissingGlyph,
        Location::Text {
            object: a,
            bytes: 3..6,
            family: "A".into()
        }
    ));
    assert!(has(
        first,
        Kind::MissingFont,
        Location::Text {
            object: a,
            bytes: 7..13,
            family: "B".into()
        }
    ));
    assert!(has(
        page,
        Kind::InvalidAction,
        Location::Source {
            part: "content.xml".into(),
            bytes: 17..35,
            object: Some(b)
        }
    ));
    assert!(has(
        page,
        Kind::UnsupportedObject,
        Location::Source {
            part: "content.xml".into(),
            bytes: 41..52,
            object: None
        }
    ));
    assert_eq!(issues[0].slide(), first);
    assert_eq!(issues[3].slide(), page);
    Ok(())
}

#[test]
fn a_show_names_the_effect_that_it_cannot_play() -> Result<(), ModelError> {
    let mut model = Model::default();
    model.begin_slide()?;
    let page = model.begin_slide()?;
    let source = Location::Source {
        part: "ppt/slides/slide2.xml".into(),
        bytes: 3..9,
        object: None,
    };
    model.report_slide_effect(page, source, "emph 27")?;
    let snap = Document::new(model)?.snapshot()?;
    let issues = inspect(&snap, &BTreeMap::new(), &[])?;
    assert_eq!(issues.len(), 1);
    assert_eq!(
        (issues[0].slide(), issues[0].kind(), issues[0].effect()),
        (page, Kind::UnsupportedObject, Some("emph 27"))
    );
    Ok(())
}
