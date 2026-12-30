use super::*;

type Fields<'a> = BTreeMap<&'a str, &'a str>;

fn indexed(name: &str) -> bool {
    let Some((prefix, index)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        prefix,
        "EOC.BookmarkName" | "EOC.BookmarkTime" | "EOC.Caption" | "EOC.Language"
    ) && index.parse::<usize>().is_ok_and(|i| i.to_string() == index)
}

pub(super) fn known(name: &str) -> bool {
    matches!(
        name,
        "Loop"
            | "Mute"
            | "VolumeDB"
            | "EOC.Volume"
            | "EOC.Kind"
            | "EOC.External"
            | "EOC.Start"
            | "EOC.Track"
            | "EOC.Hide"
            | "EOC.Rewind"
            | "EOC.FullScreen"
            | "EOC.Duration"
            | "EOC.Poster"
            | "EOC.TrimStart"
            | "EOC.TrimEnd"
            | "EOC.TrimTail"
            | "EOC.FadeIn"
            | "EOC.FadeOut"
            | "EOC.Selected"
    ) || indexed(name)
}

pub(super) fn collect<'a>(plugin: Node<'a, '_>) -> Result<Fields<'a>> {
    let mut values = Fields::new();
    for node in plugin
        .children()
        .filter(|n| n.has_tag_name((DRAW, "param")))
    {
        let name = node.attribute((DRAW, "name")).ok_or(Error::Unsupported)?;
        if known(name) {
            let value = node.attribute((DRAW, "value")).ok_or(Error::Unsupported)?;
            if values.insert(name, value).is_some() {
                return Err(Error::Unsupported);
            }
        }
    }
    Ok(values)
}

fn number<T: std::str::FromStr>(text: &str) -> Result<T> {
    text.parse().map_err(|_| Error::Unsupported)
}

fn flag(value: Option<&str>) -> Result<bool> {
    match value {
        Some("true" | "1") => Ok(true),
        Some("false" | "0") | None => Ok(false),
        _ => Err(Error::Unsupported),
    }
}

pub(super) fn read(
    media: &mut SlideMedia,
    mut fields: Fields<'_>,
    types: &Types<'_>,
    data: &mut Resources<'_>,
) -> Result<()> {
    media.start = match fields.get("EOC.Start").copied() {
        Some("auto") => MediaStart::Automatic,
        Some("sequence") => MediaStart::InSequence,
        Some("click") | None => MediaStart::OnClick,
        _ => return Err(Error::Unsupported),
    };
    media.track = match fields.get("EOC.Track").copied() {
        Some("narration") => MediaTrack::Narration,
        Some("slide") | None => MediaTrack::Slide,
        Some(n) => MediaTrack::Across(number(n)?),
    };
    for (key, field) in [
        ("Loop", &mut media.loop_playback),
        ("Mute", &mut media.mute),
        ("EOC.FullScreen", &mut media.full_screen),
        ("EOC.Rewind", &mut media.rewind),
        ("EOC.Hide", &mut media.hide_when_idle),
    ] {
        *field = flag(fields.get(key).copied())?;
    }
    for (key, field) in [
        ("EOC.Duration", &mut media.duration_ms),
        ("EOC.TrimEnd", &mut media.trim_end_ms),
        ("EOC.Poster", &mut media.poster_ms),
    ] {
        *field = fields.get(key).copied().map(number).transpose()?;
    }
    for (key, field) in [
        ("EOC.TrimStart", &mut media.trim_start_ms),
        ("EOC.TrimTail", &mut media.trim_tail_ms),
        ("EOC.FadeIn", &mut media.fade_in_ms),
        ("EOC.FadeOut", &mut media.fade_out_ms),
    ] {
        if let Some(n) = fields.get(key) {
            *field = number(n)?;
        }
    }
    if let Some(n) = fields.get("EOC.Volume") {
        media.volume = number(n)?;
    } else if let Some(db) = fields.get("VolumeDB") {
        let level = number::<i16>(db)?;
        if level > 0 {
            return Err(Error::Unsupported);
        }
        media.volume = (100_000.0 * 10f64.powf(f64::from(level) / 20.0)).round() as u32;
    }
    media.selected_caption = fields
        .get("EOC.Selected")
        .copied()
        .map(number)
        .transpose()?;
    while let Some(name) =
        fields.remove(format!("EOC.BookmarkName.{}", media.bookmarks.len()).as_str())
    {
        let position = fields
            .remove(format!("EOC.BookmarkTime.{}", media.bookmarks.len()).as_str())
            .ok_or(Error::Unsupported)?;
        media.bookmarks.push(MediaBookmark {
            name: name.into(),
            position_ms: number(position)?,
        });
    }
    while let Some(path) = fields.remove(format!("EOC.Caption.{}", media.captions.len()).as_str()) {
        let language = fields
            .remove(format!("EOC.Language.{}", media.captions.len()).as_str())
            .ok_or(Error::Unsupported)?;
        if types.get(path) != Some(&Some("text/vtt")) || !data.parts.contains(path) {
            return Err(Error::Unsupported);
        }
        media.captions.push(MediaCaption {
            language: language.into(),
            webvtt: data.load(path)?,
        });
    }
    if fields.keys().any(|name| indexed(name)) {
        return Err(Error::Unsupported);
    }
    Ok(())
}

pub(super) fn write(media: &SlideMedia, paths: &[String]) -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    let start = match media.start {
        MediaStart::Automatic => "auto",
        MediaStart::InSequence => "sequence",
        MediaStart::OnClick => "click",
    };
    let track = match media.track {
        MediaTrack::Slide => "slide".to_string(),
        MediaTrack::Narration => "narration".to_string(),
        MediaTrack::Across(n) => n.to_string(),
    };
    values.insert("EOC.Start".into(), start.into());
    values.insert("EOC.Track".into(), track);
    if !matches!(media.source, MediaSource::Embedded { .. }) {
        values.insert("EOC.External".into(), "true".into());
        values.insert(
            "EOC.Kind".into(),
            match media.kind {
                MediaKind::Video => "video",
                MediaKind::Audio => "audio",
            }
            .into(),
        );
    }
    for (name, value) in [
        ("Loop", media.loop_playback),
        ("Mute", media.mute),
        ("EOC.Rewind", media.rewind),
        ("EOC.FullScreen", media.full_screen),
        ("EOC.Hide", media.hide_when_idle),
    ] {
        values.insert(name.into(), value.to_string());
    }
    values.insert("EOC.Volume".into(), media.volume.to_string());
    let db = if media.volume == 0 {
        -100
    } else {
        (20.0 * (f64::from(media.volume) / 100_000.0).log10()).round() as i16
    };
    values.insert("VolumeDB".into(), db.to_string());
    for (key, value) in [
        ("EOC.Duration", media.duration_ms),
        ("EOC.TrimStart", Some(media.trim_start_ms)),
        ("EOC.TrimTail", Some(media.trim_tail_ms)),
        ("EOC.TrimEnd", media.trim_end_ms),
        ("EOC.Poster", media.poster_ms),
        ("EOC.FadeIn", Some(media.fade_in_ms)),
        ("EOC.FadeOut", Some(media.fade_out_ms)),
    ] {
        if let Some(n) = value {
            values.insert(key.into(), n.to_string());
        }
    }
    if let Some(index) = media.selected_caption {
        values.insert("EOC.Selected".into(), index.to_string());
    }
    for (n, b) in media.bookmarks.iter().enumerate() {
        values.insert(format!("EOC.BookmarkName.{n}"), b.name.clone());
        values.insert(format!("EOC.BookmarkTime.{n}"), b.position_ms.to_string());
    }
    for (n, (c, path)) in media.captions.iter().zip(paths).enumerate() {
        values.insert(format!("EOC.Language.{n}"), c.language.clone());
        values.insert(format!("EOC.Caption.{n}"), path.clone());
    }
    values
}
