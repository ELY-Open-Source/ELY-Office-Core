use super::*;
use eoc_model::{Countdown, Scoreboard, SlideSettings, TimerEnding, TimerSound, TimerSpot};

const MAIN: &str = "entry/body.xml";
const MAIN_RELS: &str = "entry/_rels/body.xml.rels";
const CONTENT_TYPES: &str = "[Content_Types].xml";
const IDS: [&str; 3] = [
    r#"<sldId id="292" k:id="view"/>"#,
    r#"<sldId id="843" k:id="aux"/>"#,
    r#"<sldId id="307" k:id="end"/>"#,
];
const AUX_TYPE: &str = r#"<m:Override PartName="/view/a.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>"#;
const LEGACY: &[u8] = br#"ElyShow
{"version":1,"slides":[
    {"slide":2,"score":{"name":"3","sheet":"Sheet3","path":"../3.xlsx"}},
    {"slide":0,"timer":{"id":77,"seconds":45,"spot":"top"}},
    {"slide":1,"score":{"name":"2","sheet":"Sheet2"}}
]}"#;

fn relationships(class: Conformance) -> &'static str {
    match class {
        Strict => "http://purl.oclc.org/ooxml/officeDocument/relationships",
        Transitional => "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
    }
}

fn aux_link(class: Conformance) -> String {
    let rel = relationships(class);
    format!(r#"<k:Relationship Id="aux" Type="{rel}/slide" Target="../view/a.xml"/>"#)
}

fn deck(class: Conformance) -> Result<Vec<u8>> {
    let base = openxml(
        Show,
        class,
        "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml",
    )?;
    let rel = relationships(class);
    let main = part(&base, MAIN)?.replace(IDS[0], &IDS.concat());
    let main_rels = part(&base, MAIN_RELS)?.replace(
        "</k:Relationships>",
        &format!(
            r#"{}<k:Relationship Id="end" Type="{rel}/slide" Target="../view/z.xml"/></k:Relationships>"#,
            aux_link(class)
        ),
    );
    let types = part(&base, CONTENT_TYPES)?.replace(
        "</m:Types>",
        &format!(
            r#"{AUX_TYPE}
<m:Override PartName="/view/z.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>
<m:Override PartName="/view/n.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml"/>
<m:Override PartName="/view/clip.mp4" ContentType="video/mp4"/>
<m:Override PartName="/view/poster.svg" ContentType="image/svg+xml"/></m:Types>"#
        ),
    );
    let source = part(&base, "view/p.xml")?;
    let page = source
        .replace("<sld ", &format!(r#"<sld xmlns:k="{rel}" "#))
        .replace(
            "<nvPr/></nvSpPr>",
            r#"<nvPr><g:videoFile k:link="vid"/></nvPr></nvSpPr>"#,
        )
        .replace(
            "</spPr>",
            r#"<g:blipFill><g:blip k:embed="cover"/><g:stretch><g:fillRect/></g:stretch></g:blipFill></spPr>"#,
        );
    let hidden = page.replace("<sld ", r#"<sld show="0" "#).replace(
        "<g:r>",
        r#"<g:r><g:rPr><g:hlinkClick k:id="jump" action="ppaction://hlinksldjump"/></g:rPr>"#,
    );
    let notes = source
        .replace("<sld ", "<notes ")
        .replace("</sld>", "</notes>")
        .replace(
            "<nvPr/></nvSpPr>",
            r#"<nvPr><ph type="body" idx="1"/></nvPr></nvSpPr>"#,
        )
        .replace(ORIGINAL, "7");
    for marker in [
        r#"show="0""#,
        r#"k:link="vid""#,
        r#"k:embed="cover""#,
        r#"k:id="jump""#,
    ] {
        assert!(hidden.contains(marker), "{marker}");
    }
    assert!(notes.contains(r#"<ph type="body" idx="1"/>"#));
    let shared = [
        ("base", "slideLayout", "l.xml"),
        ("cover", "image", "poster.svg"),
        ("vid", "video", "clip.mp4"),
    ];
    let common_rels = links(rel, &shared);
    let mut from_hidden = shared.to_vec();
    from_hidden.extend([
        ("jump", "slide", "./z.xml"),
        ("notes", "notesSlide", "n.xml"),
    ]);
    let input = with_parts(
        &base,
        &[
            (MAIN, main.as_bytes()),
            (MAIN_RELS, main_rels.as_bytes()),
            (CONTENT_TYPES, types.as_bytes()),
            ("view/p.xml", hidden.as_bytes()),
            ("view/a.xml", page.replace(ORIGINAL, "2").as_bytes()),
            ("view/z.xml", page.replace(ORIGINAL, REVISED).as_bytes()),
            ("view/n.xml", notes.as_bytes()),
            ("view/_rels/p.xml.rels", links(rel, &from_hidden).as_bytes()),
            ("view/_rels/a.xml.rels", common_rels.as_bytes()),
            ("view/_rels/z.xml.rels", common_rels.as_bytes()),
            (
                "view/_rels/n.xml.rels",
                links(rel, &[("s", "slide", "p.xml")]).as_bytes(),
            ),
            ("view/clip.mp4", CLIP),
            ("view/poster.svg", POSTER.as_bytes()),
        ],
    )?;
    let mut zip = ZipWriter::new_append(Cursor::new(input))?;
    zip.set_raw_comment(LEGACY.into())?;
    Ok(zip.finish()?.into_inner())
}

fn pages(snapshot: &Snapshot, order: &[usize]) -> Result<()> {
    let model = snapshot.model();
    assert_eq!(model.slides().len(), order.len());
    assert_eq!(model.order().len(), order.len());
    assert!(
        model
            .diagnostics()
            .all(|d| d.kind != eoc_model::DiagnosticKind::BrokenLink)
    );
    for (index, &source) in order.iter().enumerate() {
        let slide = model.slides()[index];
        let id = model.order()[index];
        assert_eq!(model.slide_of(id)?, Some(slide));
        let Object::Drawing(drawing) = model.object(id)? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(
            drawing.shape,
            Shape::TextBox([ORIGINAL, "2", REVISED][source].into())
        );
        let settings = match source {
            0 => SlideSettings {
                timer: Some(Countdown {
                    id: 77,
                    seconds: 45,
                    spot: TimerSpot::Top,
                    at: None,
                    ahead: false,
                    ending: TimerEnding::None,
                    sound: TimerSound::None,
                }),
                score: None,
            },
            1 | 2 => SlideSettings {
                timer: None,
                score: Some(Scoreboard {
                    path: (source == 2).then(|| "../3.xlsx".into()),
                    name: (source + 1).to_string(),
                    sheet: format!("Sheet{}", source + 1),
                }),
            },
            _ => unreachable!(),
        };
        assert_eq!(model.slide_settings(slide)?, &settings);
    }
    Ok(())
}

fn tail(order: &[usize]) -> Vec<u8> {
    if order == [0, 1, 2] {
        return LEGACY.to_vec();
    }
    let values = [
        (
            "null",
            r#"{"ahead":false,"at":null,"ending":"none","id":77,"seconds":45,"sound":"none","spot":"top"}"#,
        ),
        (r#"{"name":"2","path":null,"sheet":"Sheet2"}"#, "null"),
        (
            r#"{"name":"3","path":"../3.xlsx","sheet":"Sheet3"}"#,
            "null",
        ),
    ];
    let records = order
        .iter()
        .enumerate()
        .map(|(index, &source)| {
            let (score, timer) = values[source];
            format!(r#"{{"score":{score},"slide":{index},"timer":{timer}}}"#)
        })
        .collect::<Vec<_>>();
    format!(
        "ElyShow\n{{\"slides\":[{}],\"version\":1}}",
        records.join(",")
    )
    .into_bytes()
}

fn check_archive(input: &[u8], saved: &[u8], class: Conformance, order: &[usize]) -> Result<()> {
    let mut original = ZipArchive::new(Cursor::new(input))?;
    let mut output = ZipArchive::new(Cursor::new(saved))?;
    assert_eq!(output.comment(), tail(order));
    let deleted = !order.contains(&1);
    assert_eq!(output.len(), original.len() - if deleted { 2 } else { 0 });
    let ids = order.iter().map(|&i| IDS[i]).collect::<String>();
    for index in 0..original.len() {
        let mut file = original.by_index(index)?;
        let name = file.name()?.into_owned();
        if deleted && matches!(name.as_str(), "view/a.xml" | "view/_rels/a.xml.rels") {
            continue;
        }
        let mut expected = Vec::new();
        file.read_to_end(&mut expected)?;
        let change = match name.as_str() {
            MAIN => Some((IDS.concat(), ids.as_str())),
            MAIN_RELS if deleted => Some((aux_link(class), "")),
            CONTENT_TYPES if deleted => Some((AUX_TYPE.into(), "")),
            _ => None,
        };
        if let Some((from, to)) = change {
            let xml = std::str::from_utf8(&expected).map_err(|_| Error::InvalidXml)?;
            assert_eq!(xml.matches(&from).count(), 1);
            expected = xml.replace(&from, to).into_bytes();
        }
        let mut actual = Vec::new();
        output.by_name(&name)?.read_to_end(&mut actual)?;
        assert!(actual == expected, "{class:?} {order:?} {name}");
    }
    let (package, reopened) = Package::open(saved)?;
    assert_eq!(package.input(), Input::Document(Pptx(class)));
    package.check_show_comment()?;
    assert_eq!(package.part("view/clip.mp4")?, CLIP);
    assert_eq!(package.part("view/poster.svg")?, POSTER.as_bytes());
    pages(&reopened.snapshot()?, order)
}

#[test]
fn hidden_slide_keeps_its_notes_jump_shared_media_and_legacy_settings() -> Result<()> {
    for class in [Strict, Transitional] {
        let input = deck(class)?;
        with_file(&input, |file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            session.check_show_comment(id)?;
            let doc = session.document(id)?;
            let initial = doc.snapshot()?;
            let &[hidden, aux, target] = initial.model().slides() else {
                return Err(Error::InvalidSlideIndex);
            };
            let check = |snapshot: &Snapshot, order: &[usize]| -> Result<()> {
                pages(snapshot, order)?;
                for (index, &source) in order.iter().enumerate() {
                    assert_eq!(
                        snapshot.model().slides()[index],
                        initial.model().slides()[source]
                    );
                    assert_eq!(
                        snapshot.model().order()[index],
                        initial.model().order()[source]
                    );
                }
                let saved = session.encode(snapshot, SaveTarget::Original)?;
                check_archive(&input, &saved, class, order)
            };
            check(&initial, &[0, 1, 2])?;
            let moved = doc.edit(initial.version(), |tx| tx.move_slide(hidden, 2))?;
            check(&moved, &[1, 2, 0])?;
            let removed = doc.edit(moved.version(), |tx| tx.remove_slide(aux))?;
            assert_eq!(
                removed.model().slide_settings(aux),
                Err(ModelError::MissingSlide(aux))
            );
            check(&removed, &[2, 0])?;
            let restored = doc.undo(removed.version())?;
            assert_eq!(restored.content_id(), moved.content_id());
            check(&restored, &[1, 2, 0])?;

            let rejected = doc.edit(restored.version(), |tx| tx.remove_slide(target))?;
            for destination in [SaveTarget::Original, SaveTarget::NewFile] {
                assert_eq!(
                    session.encode(&rejected, destination),
                    Err(Error::Unrepresentable)
                );
            }
            assert_eq!(doc.snapshot()?.version(), rejected.version());
            assert_eq!(doc.saved_revision()?, initial.version().revision);
            assert!(doc.is_modified()?);
            session.check_source(id, file)?;
            check(&restored, &[1, 2, 0])?;
            let recovered = doc.undo(rejected.version())?;
            assert_eq!(recovered.content_id(), moved.content_id());
            check(&recovered, &[1, 2, 0])?;
            let original = doc.undo(recovered.version())?;
            assert_eq!(original.content_id(), initial.content_id());
            assert!(!doc.is_modified()?);
            check(&original, &[0, 1, 2])
        })?;
    }
    Ok(())
}
