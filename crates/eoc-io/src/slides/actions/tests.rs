use super::*;
use crate::{Conformance, DocumentApp, Input, Package, Parts, opc};
use eoc_model::{
    Capability,
    DiagnosticKind::{BrokenLink, ExternalReference, InvalidAction},
    Impact,
};

const SLIDE: &str = "ppt/slides/slide1.xml";
const MAIN: &str = "ppt/presentation.xml";
const RELS: &str = "ppt/slides/_rels/slide1.xml.rels";
const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];

fn shape(n: usize, link: &str, run: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{n}" name="{n}">{link}</p:cNvPr><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="1" y="1"/><a:ext cx="3000" cy="4000"/></a:xfrm></p:spPr><p:txBody><a:bodyPr/><a:p><a:r><a:rPr>{run}</a:rPr><a:t>{n}</a:t></a:r></a:p></p:txBody></p:sp>"#
    )
}

fn input(class: Conformance, shapes: &str, show: bool) -> Result<Parts> {
    let mut parts = opc::blank(DocumentApp::Show, class)?;
    let (a, r) = (class.drawing(), class.rel());
    let slide = parts
        .text(SLIDE)?
        .replace(
            "<p:sld ",
            &format!(
                r#"<p:sld xmlns:a="{a}" xmlns:r="{r}" xmlns:mc="{}" xmlns:u="urn:test" "#,
                super::super::MC
            ),
        )
        .replace("</p:spTree>", &format!("{shapes}</p:spTree>"));
    parts.set(SLIDE, slide)?;
    parts.set(RELS,parts.text(RELS)?.replace("</Relationships>",&format!(r#"<Relationship Id="web" Type="{r}/hyperlink" TargetMode="External" Target="https://example.invalid/1"/><Relationship Id="file" Type="{r}/hyperlink" TargetMode="External" Target="../1.pptx"/><Relationship Id="image" Type="{r}/image" TargetMode="External" Target="../1.png"/><Relationship Id="self" Type="{r}/slide" Target="slide1.xml"/><Relationship Id="other" Type="{r}/slide" Target="../slideLayouts/slideLayout1.xml"/><Relationship Id="missing" Type="{r}/slide" Target="slide2.xml"/></Relationships>"#)))?;
    let custom = r#"<p:custShowLst><p:custShow name="EOC" id="0"><p:sldLst><p:sld r:id="rId2"/></p:sldLst></p:custShow></p:custShowLst>"#;
    parts.set(
        MAIN,
        parts
            .text(MAIN)?
            .replace("</p:presentation>", &format!("{custom}</p:presentation>")),
    )?;
    if show {
        parts.set(
            opc::TYPES,
            parts.text(opc::TYPES)?.replace(
                ".presentationml.presentation.main+xml",
                ".presentationml.slideshow.main+xml",
            ),
        )?;
    }
    Ok(parts)
}

fn check(
    model: &Model,
    source: &str,
    fragment: &str,
    object: Option<ObjectId>,
    kind: DiagnosticKind,
) -> Result<()> {
    let start = source.find(fragment).ok_or(Error::InvalidXml)?;
    let location = Location::Source {
        part: SLIDE.into(),
        bytes: start..start + fragment.len(),
        object,
    };
    let mut entries = model
        .diagnostics()
        .filter(|d| d.kind == kind && d.location == location);
    let hit = entries.next().ok_or(Error::InvalidPackage)?;
    assert_eq!(hit.source_slide, Some(model.slides()[0]));
    assert_eq!(hit.level, Capability::Editable);
    assert!(!hit.blocks_save);
    assert_eq!(
        hit.impact,
        if kind == ExternalReference {
            Impact::RequiresApproval
        } else {
            Impact::TargetUnavailable
        }
    );
    assert!(entries.next().is_none());
    Ok(())
}

fn diagnostics(model: &Model) -> usize {
    model
        .diagnostics()
        .filter(|d| matches!(d.kind, BrokenLink | ExternalReference | InvalidAction))
        .count()
}

#[test]
fn click_hover_and_run_actions_belong_to_the_innermost_shape_on_either_input() -> Result<()> {
    let web = r#"<a:hlinkClick r:id="web"/>"#;
    let hover = r#"<a:hlinkHover r:id="file" action="ppaction://hlinkfile"/>"#;
    let missing = r#"<a:hlinkClick r:id="missing" action="ppaction://hlinksldjump"/>"#;
    let mouse = r#"<a:hlinkMouseOver action="ppaction://customshow?id=17"/>"#;
    let inside = shape(3, web, hover) + &shape(4, missing, "");
    let group = format!(
        r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="2" name="2">{mouse}</p:cNvPr><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="5000" cy="5000"/><a:chOff x="0" y="0"/><a:chExt cx="5000" cy="5000"/></a:xfrm></p:grpSpPr>{inside}</p:grpSp>"#
    );
    for class in CLASSES {
        for show in [false, true] {
            let parts = input(class, &group, show)?;
            let (pkg, doc) = Package::open(&parts.encode()?)?;
            assert_eq!(matches!(pkg.input(), Input::Slideshow(_)), show);
            let state = doc.snapshot()?;
            let model = state.model();
            let &[first, second, outer] = model.order() else {
                return Err(Error::InvalidPackage);
            };
            let source = parts.text(SLIDE)?;
            check(model, source, web, Some(first), ExternalReference)?;
            check(model, source, hover, Some(first), ExternalReference)?;
            check(model, source, missing, Some(second), BrokenLink)?;
            check(model, source, mouse, Some(outer), InvalidAction)?;
            assert_eq!(diagnostics(model), 4);
            assert!(pkg.external_links(&state)?.is_empty());
        }
    }
    Ok(())
}

#[test]
fn invalid_or_blocked_commands_are_distinct_from_damaged_relationships() -> Result<()> {
    let cases = [
        (
            r#"<a:hlinkClick action="ppaction://hlinkshowjump?jump=0"/>"#,
            InvalidAction,
        ),
        (
            r#"<a:hlinkClick action="ppaction://hlinkshowjump?jump=2"/>"#,
            InvalidAction,
        ),
        (
            r#"<a:hlinkClick action="ppaction://hlinkshowjump?jump=1&amp;jump=2"/>"#,
            InvalidAction,
        ),
        (
            r#"<a:hlinkClick action="ppaction://customshow?id=0&amp;return=2"/>"#,
            InvalidAction,
        ),
        (
            r#"<a:hlinkClick action="ppaction://customshow?id=1"/>"#,
            InvalidAction,
        ),
        (
            r#"<a:hlinkClick action="ppaction://hlinksldjump" r:id="other"/>"#,
            InvalidAction,
        ),
        (
            r#"<a:hlinkClick action="ppaction://media" r:id=""/>"#,
            InvalidAction,
        ),
        (
            r#"<a:hlinkClick action="ppaction://macro?name=EOC"/>"#,
            InvalidAction,
        ),
        (
            r#"<a:hlinkClick action="ppaction://ole?verb=1"/>"#,
            InvalidAction,
        ),
        (r#"<a:hlinkClick action="ppaction://EOC"/>"#, InvalidAction),
        (
            r#"<a:hlinkClick action="ppaction://hlinkfile"/>"#,
            BrokenLink,
        ),
        (r#"<a:hlinkClick invalidUrl="1"/>"#, BrokenLink),
        (r#"<a:hlinkClick r:id="absent"/>"#, BrokenLink),
        (
            r#"<a:hlinkClick action="ppaction://hlinksldjump" r:id="image"/>"#,
            BrokenLink,
        ),
        (
            r#"<a:hlinkClick action="ppaction://program" r:id="file"/>"#,
            InvalidAction,
        ),
        (
            r#"<a:hlinkClick action="ppaction://hlinkpres?slideindex=x" r:id="file"/>"#,
            InvalidAction,
        ),
    ];
    let shapes = cases
        .iter()
        .enumerate()
        .map(|(i, (cmd, _))| shape(i + 2, cmd, ""))
        .collect::<String>();
    for class in CLASSES {
        let parts = input(class, &shapes, false)?;
        let (_, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let model = state.model();
        let source = parts.text(SLIDE)?;
        let mut count = 0;
        for (&(fragment, kind), &object) in cases.iter().zip(model.order()) {
            check(model, source, fragment, Some(object), kind)?;
            count += 1;
            if fragment.contains(r#"r:id="image""#) || fragment.contains(r#"r:id="file""#) {
                check(model, source, fragment, Some(object), ExternalReference)?;
                count += 1;
            }
        }
        assert_eq!(model.order().len(), cases.len());
        assert_eq!(diagnostics(model), count);
    }
    Ok(())
}

#[test]
fn valid_destinations_and_inactive_markup_do_not_trigger_invalid_actions() -> Result<()> {
    let commands = [
        r#"<a:hlinkClick action="ppaction://hlinksldjump" r:id="self"/>"#,
        r#"<a:hlinkClick action="ppaction://customshow?id=0"/>"#,
        r#"<a:hlinkClick action="ppaction://customshow?id=0&amp;return=true"/>"#,
        r#"<a:hlinkClick action="ppaction://hlinkshowjump?jump=firstslide"/>"#,
        r#"<a:hlinkClick action="ppaction://hlinkshowjump?jump=lastslide"/>"#,
        r#"<a:hlinkClick action="ppaction://hlinkshowjump?jump=nextslide"/>"#,
        r#"<a:hlinkClick action="ppaction://hlinkshowjump?jump=previousslide"/>"#,
        r#"<a:hlinkClick action="ppaction://hlinkshowjump?jump=lastslideviewed"/>"#,
        r#"<a:hlinkClick action="ppaction://hlinkshowjump?jump=endshow"/>"#,
        r#"<a:hlinkClick action="ppaction://hlinkshowjump?jump=1"/>"#,
        r#"<mc:AlternateContent><mc:Choice Requires="u"><a:hlinkClick r:id="web"/></mc:Choice><mc:Fallback><a:hlinkClick action="ppaction://noaction"/></mc:Fallback></mc:AlternateContent>"#,
        r#"<a:hlinkClick action="ppaction://hlinkpres?slideindex=2" r:id="file"/>"#,
    ];
    let shapes = commands
        .iter()
        .enumerate()
        .map(|(i, cmd)| shape(i + 2, cmd, ""))
        .collect::<String>();
    for class in CLASSES {
        let parts = input(class, &shapes, false)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let model = state.model();
        assert_eq!(model.order().len(), commands.len());
        assert_eq!(model.slide_link(model.order()[0])?, Some(model.slides()[0]));
        let &last = model.order().last().ok_or(Error::InvalidPackage)?;
        check(
            model,
            parts.text(SLIDE)?,
            commands[commands.len() - 1],
            Some(last),
            ExternalReference,
        )?;
        assert_eq!(diagnostics(model), 1);
        let edited = doc.edit(state.version(), |tx| {
            tx.set_slide_notes(model.slides()[0], "EOC".into())
        })?;
        let saved = Parts::read(&pkg.encode(&edited)?)?;
        assert_eq!(parts.text(SLIDE)?, saved.text(SLIDE)?);
        let head = parts
            .text(RELS)?
            .strip_suffix("</Relationships>")
            .ok_or(Error::InvalidPackage)?;
        assert!(saved.text(RELS)?.starts_with(head));
        assert!(
            Opc::open(&saved)?
                .single_related(SLIDE, "notesSlide")?
                .is_some()
        );
    }
    Ok(())
}

#[test]
fn an_external_fill_maps_to_the_shape_and_external_page_background_to_the_page() -> Result<()> {
    let image = r#"<a:blip r:link="image"/>"#;
    let background = r#"<a:blip r:link="image" cstate="none"/>"#;
    let body = shape(2, "", "").replace(
        "</p:spPr>",
        &format!("<a:blipFill>{image}</a:blipFill></p:spPr>"),
    );
    for class in CLASSES {
        let mut parts = input(class, &body, false)?;
        let xml = parts.text(SLIDE)?.replace(
            "<p:spTree>",
            &format!(
                "<p:bg><p:bgPr><a:blipFill>{background}</a:blipFill></p:bgPr></p:bg><p:spTree>"
            ),
        );
        parts.set(SLIDE, xml)?;
        let (_, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let model = state.model();
        assert_eq!(diagnostics(model), 2);
        check(
            model,
            parts.text(SLIDE)?,
            image,
            Some(model.order()[0]),
            ExternalReference,
        )?;
        check(
            model,
            parts.text(SLIDE)?,
            background,
            None,
            ExternalReference,
        )?;
    }
    Ok(())
}

#[test]
fn shared_layers_report_only_inheriting_slides_and_keep_their_own_part_ranges() -> Result<()> {
    const LAYOUT: &str = "ppt/slideLayouts/slideLayout1.xml";
    const MASTER: &str = "ppt/slideMasters/slideMaster1.xml";
    let click = r#"<a:hlinkClick r:id="web"/>"#;
    let bogus = r#"<a:hlinkClick action="ppaction://customshow?id=18"/>"#;
    let background = r#"<a:blip r:link="image"/>"#;
    for class in CLASSES {
        let (pkg, doc) = Package::create(crate::FileFormat::Pptx(class))?;
        let next = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.insert_slide(1)?;
            tx.insert_slide(2)?;
            Ok(())
        })?;
        let mut parts = Parts::read(&pkg.encode(&next)?)?;
        let paths = crate::slides::paths(&Opc::open(&parts)?)?;
        let (r, a) = (class.rel(), class.drawing());
        let cover = format!(
            r#"<p:bg><p:bgPr xmlns:a="{a}"><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill></p:bgPr></p:bg>"#
        );
        let bg = format!(r#"<p:bg><p:bgPr><a:blipFill>{background}</a:blipFill></p:bgPr></p:bg>"#);
        for (index, path) in paths.iter().enumerate().skip(1) {
            let mut source = parts
                .text(path)?
                .replace("<p:spTree>", &format!("{cover}<p:spTree>"));
            if index == 1 {
                source = source.replace("<p:sld ", r#"<p:sld showMasterSp="0" "#);
            }
            parts.set(path, source)?;
        }
        let ph = shape(4, click, "").replace(
            "<p:nvPr/>",
            r#"<p:nvPr><p:ph type="body" idx="4"/></p:nvPr>"#,
        );
        let hidden =
            shape(5, click, "").replace(r#"id="5" name="5""#, r#"id="5" name="5" hidden="1""#);
        for (part, shape_xml, fill) in [
            (MASTER, shape(2, click, "") + &ph + &hidden, bg.as_str()),
            (LAYOUT, shape(3, bogus, ""), ""),
        ] {
            let source = parts
                .text(part)?
                .replace("<p:cSld>", &format!(r#"<p:cSld xmlns:a="{a}">{fill}"#))
                .replace("</p:spTree>", &format!("{shape_xml}</p:spTree>"));
            parts.set(part, source)?;
        }
        let links = opc::relationship::path(MASTER);
        let added = format!(
            r#"<Relationship Id="web" Type="{r}/hyperlink" TargetMode="External" Target="https://example.invalid/"/><Relationship Id="image" Type="{r}/image" Target="../1.png" TargetMode="External"/></Relationships>"#
        );
        parts.set(
            &links,
            parts.text(&links)?.replace("</Relationships>", &added),
        )?;
        let opening = Package::open(&parts.encode()?)?.1.snapshot()?;
        let m = opening.model();
        assert_eq!(diagnostics(m), 5);
        for (part, fragment, kind, affected) in [
            (MASTER, click, ExternalReference, vec![0, 2]),
            (LAYOUT, bogus, InvalidAction, vec![0, 2]),
            (MASTER, background, ExternalReference, vec![0]),
        ] {
            let source = parts.text(part)?;
            let begin = source.find(fragment).ok_or(Error::InvalidXml)?;
            let location = Location::Source {
                part: part.into(),
                bytes: begin..begin + fragment.len(),
                object: None,
            };
            let found = m
                .diagnostics()
                .filter(|d| d.location == location && d.kind == kind)
                .filter_map(|d| d.source_slide)
                .collect::<Vec<_>>();
            assert_eq!(
                found,
                affected.iter().map(|&i| m.slides()[i]).collect::<Vec<_>>()
            );
        }
        let hide = parts
            .text(LAYOUT)?
            .replace("<p:sldLayout ", r#"<p:sldLayout showMasterSp="false" "#)
            .replace("<p:spTree>", &format!("{cover}<p:spTree>"));
        parts.set(LAYOUT, hide)?;
        let second = Package::open(&parts.encode()?)?.1.snapshot()?;
        assert_eq!(diagnostics(second.model()), 2);
        assert!(
            second
                .model()
                .diagnostics()
                .all(|d| d.kind != ExternalReference)
        );
    }
    Ok(())
}
