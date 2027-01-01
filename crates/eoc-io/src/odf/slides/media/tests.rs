use super::*;
use crate::slides::media::tests::{
    CAPTION, VIDEO_BYTES, batch, check_pair, edit_pair, fixture, video,
};
use crate::{FileFormat, OdfVersion, Package};
use eoc_model::MediaStart;

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

#[test]
fn both_media_tracks_and_the_poster_survive_edits_in_all_profiles() -> Result<()> {
    for version in VERSIONS {
        let bytes = fixture(FileFormat::Odp(version))?;
        let parts = Parts::read(&bytes)?;
        let doc = parse(parts.text(CONTENT)?)?;
        let mut plugins = doc
            .descendants()
            .filter(|n| n.has_tag_name((DRAW, "plugin")));
        let first = plugins.next().ok_or(Error::InvalidXml)?;
        let second = plugins.next().ok_or(Error::InvalidXml)?;
        assert!(plugins.next().is_none());
        assert!(poster(first.parent_element().ok_or(Error::InvalidXml)?));
        assert!(placeholder(
            second.parent_element().ok_or(Error::InvalidXml)?
        ));
        assert_eq!(second.attribute((XLINK, "href")), Some("../../ABC.mp3"));
        let path = first.attribute((XLINK, "href")).ok_or(Error::InvalidXml)?;
        let captions = params::collect(first)?;
        let track = captions["EOC.Caption.0"];
        assert_eq!(parts.bytes(path)?, VIDEO_BYTES);
        assert_eq!(parts.bytes(track)?, CAPTION);
        let manifest = parse(parts.text(INDEX)?)?;
        let types = entries(manifest.root_element());
        assert_eq!(types[path], Some("video/mp4"));
        assert_eq!(types[track], Some("text/vtt"));
        let saved = edit_pair(&bytes)?;
        let out = Parts::read(&saved)?;
        assert_eq!(out.bytes(path)?, VIDEO_BYTES);
        assert_eq!(out.bytes(track)?, CAPTION);
        batch(FileFormat::Odp(version))?;
    }
    Ok(())
}

#[test]
fn unknown_parameters_and_foreign_plugins_do_not_become_editable_media() -> Result<()> {
    let mut parts = Parts::read(&fixture(FileFormat::Odp(OdfVersion::V1_4))?)?;
    let unknown = format!(r#"<draw:param xmlns:draw="{DRAW}" draw:name="ABC" draw:value="0007"/>"#);
    let input =
        parts
            .text(CONTENT)?
            .replacen("</draw:plugin>", &format!("{unknown}</draw:plugin>"), 1);
    parts.set(CONTENT, input)?;
    let saved = edit_pair(&parts.encode()?)?;
    assert!(Parts::read(&saved)?.text(CONTENT)?.contains(&unknown));
    let doc = parse(parts.text(CONTENT)?)?;
    let second = doc
        .descendants()
        .filter(|n| n.has_tag_name((DRAW, "plugin")))
        .nth(1)
        .ok_or(Error::InvalidPackage)?;
    let mut changes = Edits::default();
    attribute(
        second,
        DRAW,
        "mime-type",
        "application/octet-stream",
        &mut changes,
    )?;
    parts.set(CONTENT, changes.apply(doc.input_text())?)?;
    let (_, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    assert_eq!(state.model().order().len(), 1);
    assert_eq!(
        state.model().slide_media(state.model().order()[0])?,
        Some(&video())
    );
    assert!(
        state
            .model()
            .diagnostics()
            .any(|d| d.kind == DiagnosticKind::UnsupportedObject)
    );
    Ok(())
}

#[test]
fn missing_media_keeps_the_poster_and_can_be_relocated_without_opening_any_address() -> Result<()> {
    let mut parts = Parts::read(&fixture(FileFormat::Odp(OdfVersion::V1_4))?)?;
    let path = parts
        .names()
        .find(|s| s.ends_with(".mp4"))
        .ok_or(Error::InvalidPackage)?
        .to_string();
    parts.remove(&path)?;
    let (pkg, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    let id = state.model().order()[0];
    assert!(
        matches!(&state.model().slide_media(id)?.ok_or(Error::InvalidPackage)?.source,MediaSource::Missing(s) if s==&path)
    );
    let fixed = doc.edit(state.version(), |tx| tx.set_slide_media(id, Some(video())))?;
    let saved = pkg.encode(&fixed)?;
    check_pair(Package::open(&saved)?.1.snapshot()?.model())?;
    assert!(!Parts::read(&saved)?.contains(&path));
    Ok(())
}

#[test]
fn copied_plugin_relinks_without_replacing_the_shared_movie_or_caption() -> Result<()> {
    for version in VERSIONS {
        crate::slides::media::tests::copy_and_relink(FileFormat::Odp(version))?;
    }
    Ok(())
}

#[test]
fn remote_parameters_are_preserved_without_dereferencing_the_plugin() -> Result<()> {
    for version in VERSIONS {
        crate::slides::media::tests::linked_media(FileFormat::Odp(version))?;
    }
    Ok(())
}

#[test]
fn detaching_plugins_preserves_the_image_and_unpictured_rectangle() -> Result<()> {
    for version in VERSIONS {
        crate::slides::media::tests::detach_and_undo(FileFormat::Odp(version))?;
    }
    Ok(())
}

#[test]
fn native_plugin_without_private_fields_uses_its_package_type_and_decibel_level() -> Result<()> {
    use crate::odf::SVG;
    const NAME: &str = "Media/ABC.mp4";
    for version in VERSIONS {
        let mut parts = odf::blank(DocumentApp::Show, version)?;
        let source = parse(parts.text(CONTENT)?)?;
        let first = source
            .descendants()
            .find(|n| n.has_tag_name((DRAW, "page")))
            .ok_or(Error::InvalidXml)?;
        let extra = r#"<draw:param draw:name="ABC" draw:value="0007"/>"#;
        let frame = format!(
            r#"<draw:frame xmlns:draw="{DRAW}" xmlns:svg="{SVG}" xmlns:xlink="{XLINK}" svg:width="4cm" svg:height="3cm" svg:x="0cm" svg:y="1cm">
<draw:plugin draw:mime-type="{GENERIC}" xlink:href="./{NAME}" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad">
<draw:param draw:name="Loop" draw:value="true"/><draw:param draw:name="VolumeDB" draw:value="-20"/>{extra}
</draw:plugin></draw:frame>"#
        );
        let mut edits = Edits::default();
        edits.append(first, frame)?;
        parts.set(CONTENT, edits.apply(source.input_text())?)?;
        let index = parse(parts.text(INDEX)?)?;
        let mut edits = Edits::default();
        edits.append(index.root_element(),format!(r#"<manifest:file-entry manifest:full-path="{NAME}" manifest:media-type="video/mp4"/>"#))?;
        parts.set(INDEX, edits.apply(index.input_text())?)?;
        parts.add_bytes(NAME, VIDEO_BYTES.to_vec())?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let &[id] = state.model().order() else {
            return Err(Error::InvalidPackage);
        };
        let mut media = state
            .model()
            .slide_media(id)?
            .ok_or(Error::InvalidPackage)?
            .clone();
        assert_eq!(media.kind, MediaKind::Video);
        assert_eq!(media.source, video().source);
        assert_eq!(media.volume, 10_000);
        assert!(media.loop_playback);
        media.start = MediaStart::InSequence;
        media.loop_playback = false;
        media.volume = 56789;
        let next = doc.edit(state.version(), |tx| {
            tx.set_slide_media(id, Some(media.clone()))
        })?;
        let saved = pkg.encode(&next)?;
        let out = Parts::read(&saved)?;
        assert_eq!(out.bytes(NAME)?, VIDEO_BYTES);
        assert_eq!(out.bytes(INDEX)?, parts.bytes(INDEX)?);
        assert!(out.text(CONTENT)?.contains(extra));
        let reloaded = Package::open(&saved)?.1.snapshot()?;
        assert_eq!(
            reloaded.model().slide_media(reloaded.model().order()[0])?,
            Some(&media)
        );
    }
    Ok(())
}
