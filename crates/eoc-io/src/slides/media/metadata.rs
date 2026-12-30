use super::*;

/// MS-PPTX §2.3.4.6 uses a decimal time offset, in milliseconds when unqualified.
fn offset(value: &str) -> Result<u64> {
    let (raw, numerator, divisor) = [
        ("min", 60_000, 1),
        ("ms", 1, 1),
        ("µs", 1, 1000),
        ("ns", 1, 1_000_000),
        ("s", 1000, 1),
        ("h", 3_600_000, 1),
    ]
    .into_iter()
    .find_map(|(unit, m, d)| value.strip_suffix(unit).map(|n| (n, m, d)))
    .unwrap_or((value, 1, 1));
    let (whole, frac) = raw.split_once('.').unwrap_or((raw, ""));
    check(
        !whole.is_empty()
            && !raw.ends_with('.')
            && whole
                .bytes()
                .chain(frac.bytes())
                .all(|c| c.is_ascii_digit()),
    )?;
    let frac = frac.trim_end_matches('0');
    let digits = u32::try_from(frac.len()).map_err(|_| Error::Unsupported)?;
    let scale = 10u128.checked_pow(digits).ok_or(Error::Unsupported)?;
    let decimals = if frac.is_empty() {
        0
    } else {
        number::<u128>(frac)?
    };
    let divisor = scale.checked_mul(divisor).ok_or(Error::Unsupported)?;
    let rounded = number::<u128>(whole)?
        .checked_mul(scale)
        .and_then(|v| v.checked_add(decimals))
        .and_then(|v| v.checked_mul(numerator))
        .and_then(|v| v.checked_add(divisor / 2))
        .ok_or(Error::Unsupported)?
        / divisor;
    u64::try_from(rounded).map_err(|_| Error::Unsupported)
}

fn duration(node: Node<'_, '_>, key: &str) -> Result<u64> {
    attr(node, key)
        .map(offset)
        .transpose()
        .map(Option::unwrap_or_default)
}

fn track_list<'a, 'i>(ext: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    child(required(ext, P17, "tracksInfo")?, P17, "trackLst")
}

pub(super) fn read(
    reader: &mut Reader<'_, '_>,
    path: &str,
    node: Node<'_, '_>,
    media: &mut SlideMedia,
) -> Result<()> {
    if let Some(n) = child(node, P14, "trim")? {
        media.trim_start_ms = duration(n, "st")?;
        media.trim_tail_ms = duration(n, "end")?;
    }
    if let Some(n) = child(node, P14, "fade")? {
        media.fade_in_ms = duration(n, "in")?;
        media.fade_out_ms = duration(n, "out")?;
    }
    if let Some(list) = child(node, P14, "bmkLst")? {
        for n in xml::children(list).filter(|n| n.has_tag_name((P14, "bmk"))) {
            media.bookmarks.push(MediaBookmark {
                name: attr(n, "name").ok_or(Error::Unsupported)?.to_owned(),
                position_ms: offset(attr(n, "time").ok_or(Error::Unsupported)?)?,
            });
        }
    }
    let Some(extra) = child(node, P14, "extLst")? else {
        return Ok(());
    };
    let class = reader.book.class;
    if let Some(tracks) = ext(extra, class, TRACKS)?
        && let Some(list) = track_list(tracks)?
    {
        for track in xml::children(list).filter(|n| n.has_tag_name((P17, "track"))) {
            let r = class.rel();
            check(!track.has_attribute((r, "link")))?;
            let id = track.attribute((r, "embed")).ok_or(Error::Unsupported)?;
            let MediaSource::Embedded { mime, bytes } = reader.target(path, id, MS_TRACK)? else {
                return Err(Error::Unsupported);
            };
            check(mime.eq_ignore_ascii_case("text/vtt"))?;
            media.captions.push(MediaCaption {
                language: attr(track, "lang").unwrap_or_default().into(),
                webvtt: bytes,
            });
        }
    }
    if let Some(own) = ext(extra, class, EXT)? {
        let n = required(own, EXT, "playback")?;
        media.duration_ms = attr(n, "duration").map(number).transpose()?;
        media.poster_ms = attr(n, "poster").map(number).transpose()?;
        media.selected_caption = attr(n, "caption").map(number).transpose()?;
        if let Some(end) = attr(n, "end").map(number).transpose()? {
            if let Some(total) = media.duration_ms {
                check(total.checked_sub(end) == Some(media.trim_tail_ms))?;
            } else {
                check(media.trim_tail_ms == 0)?;
            }
            media.trim_tail_ms = 0;
            media.trim_end_ms = Some(end);
        }
    }
    Ok(())
}

fn trimmed(media: &SlideMedia) -> u64 {
    match (media.duration_ms, media.trim_end_ms) {
        (Some(total), Some(end)) => total - end,
        _ => media.trim_tail_ms,
    }
}

fn bookmarks(media: &SlideMedia) -> Result<String> {
    if media.bookmarks.is_empty() {
        return Ok(String::new());
    }
    let mut xml = format!(r#"<p14:bmkLst xmlns:p14="{P14}">"#);
    for b in &media.bookmarks {
        xml.push_str(&format!(
            r#"<p14:bmk name="{}" time="{}"/>"#,
            escape(&b.name)?,
            b.position_ms
        ));
    }
    xml.push_str("</p14:bmkLst>");
    Ok(xml)
}

fn own(media: &SlideMedia, p: &str) -> String {
    let mut attrs = String::new();
    for (key, n) in [
        ("duration", media.duration_ms),
        ("end", media.trim_end_ms),
        ("poster", media.poster_ms),
    ] {
        if let Some(v) = n {
            attrs.push_str(&format!(r#" {key}="{v}""#));
        }
    }
    if let Some(index) = media.selected_caption {
        attrs.push_str(&format!(r#" caption="{index}""#));
    }
    if attrs.is_empty() {
        String::new()
    } else {
        format!(
            r#"<p:ext xmlns:p="{p}" uri="{EXT}"><eoc:playback xmlns:eoc="{EXT}"{attrs}/></p:ext>"#
        )
    }
}

pub(super) struct Track {
    pub guid: String,
    pub rid: String,
}

fn track_xml(track: &Track, caption: &MediaCaption, class: Conformance) -> Result<String> {
    let r = class.rel();
    let label = escape(&caption.language)?;
    let lang = if label.is_empty() {
        String::new()
    } else {
        format!(r#" lang="{label}""#)
    };
    Ok(format!(
        r#"<p17:track xmlns:p17="{P17}" xmlns:r="{r}" id="{}" label="{label}"{lang} r:embed="{}"/>"#,
        track.guid, track.rid
    ))
}

fn captions(media: &SlideMedia, tracks: &[Track], class: Conformance) -> Result<String> {
    if media.captions.is_empty() {
        return Ok(String::new());
    }
    check(media.captions.len() == tracks.len())?;
    let p = class.presentation();
    let loc = if media.kind == MediaKind::Video {
        "media"
    } else {
        "slide"
    };
    let mut xml = format!(
        r#"<p:ext xmlns:p="{p}" uri="{TRACKS}"><p17:tracksInfo xmlns:p17="{P17}" displayLoc="{loc}"><p17:trackLst>"#
    );
    for (track, caption) in tracks.iter().zip(&media.captions) {
        xml.push_str(&track_xml(track, caption, class)?);
    }
    xml.push_str("</p17:trackLst></p17:tracksInfo></p:ext>");
    Ok(xml)
}

fn pair(tag: &str, keys: (&str, &str), values: (u64, u64)) -> String {
    if values == (0, 0) {
        return String::new();
    }
    format!(
        r#"<p14:{tag} xmlns:p14="{P14}" {}="{}" {}="{}"/>"#,
        keys.0, values.0, keys.1, values.1
    )
}

fn trim(m: &SlideMedia) -> (u64, u64) {
    (m.trim_start_ms, trimmed(m))
}
fn fade(m: &SlideMedia) -> (u64, u64) {
    (m.fade_in_ms, m.fade_out_ms)
}

pub(super) fn create(
    media: &SlideMedia,
    class: Conformance,
    rid: &str,
    tracks: &[Track],
) -> Result<String> {
    let p = class.presentation();
    let r = class.rel();
    let key = if matches!(media.source, MediaSource::Embedded { .. }) {
        "embed"
    } else {
        "link"
    };
    let start = pair("trim", ("st", "end"), trim(media));
    let fading = pair("fade", ("in", "out"), fade(media));
    let marks = bookmarks(media)?;
    let more = captions(media, tracks, class)? + &own(media, p);
    let tail = if more.is_empty() {
        String::new()
    } else {
        format!("<p14:extLst>{more}</p14:extLst>")
    };
    Ok(format!(
        r#"<p:ext xmlns:p="{p}" uri="{VIDEO}"><p14:media xmlns:p14="{P14}" xmlns:r="{r}" r:{key}="{rid}">{start}{fading}{marks}{tail}</p14:media></p:ext>"#
    ))
}

fn plain_marks(list: Node<'_, '_>) -> bool {
    list.attributes().len() == 0
        && list.children().all(|n| {
            n.is_text() && n.text().is_some_and(|s| s.trim().is_empty())
                || n.has_tag_name((P14, "bmk"))
                    && !n.has_children()
                    && n.attributes()
                        .all(|a| a.namespace().is_none() && matches!(a.name(), "name" | "time"))
        })
}

fn plain_tracks(node: Node<'_, '_>, class: Conformance) -> bool {
    node.descendants().filter(|&n| n != node).all(|n| {
        if n.is_text() {
            return n.text().is_some_and(|s| s.trim().is_empty());
        }
        if n.has_tag_name((P17, "trackLst")) {
            return n.attributes().len() == 0;
        }
        if n.has_tag_name((P17, "tracksInfo")) {
            return n
                .attributes()
                .all(|a| a.namespace().is_none() && a.name() == "displayLoc");
        }
        n.has_tag_name((P17, "track"))
            && n.attributes().all(|a| {
                (a.namespace().is_none() && matches!(a.name(), "id" | "label" | "lang"))
                    || (a.namespace() == Some(class.rel()) && a.name() == "embed")
            })
    })
}

/// Keep untouched GUIDs, labels, namespace bindings and part relationships around a local edit.
pub(super) fn edit_tracks(
    node: Node<'_, '_>,
    class: Conformance,
    old: &SlideMedia,
    new: &SlideMedia,
    edits: &mut Edits,
    mut create: impl FnMut(&MediaCaption) -> Result<Track>,
) -> Result<bool> {
    if old.kind != new.kind || old.captions.is_empty() || new.captions.is_empty() {
        return Ok(false);
    }
    let extra = required(node, P14, "extLst")?;
    let owner = ext(extra, class, TRACKS)?.ok_or(Error::Unrepresentable)?;
    let list = track_list(owner)?.ok_or(Error::Unrepresentable)?;
    let nodes: Vec<_> = xml::children(list)
        .filter(|n| n.has_tag_name((P17, "track")))
        .collect();
    let (was, now) = (&old.captions, &new.captions);
    check(nodes.len() == was.len())?;
    let start = was.iter().zip(now).take_while(|(a, b)| a == b).count();
    let unchanged = was[start..]
        .iter()
        .rev()
        .zip(now[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let old_end = was.len() - unchanged;
    let new_end = now.len() - unchanged;
    let shared = old_end.min(new_end);
    for ((&track, from), to) in nodes[start..shared]
        .iter()
        .zip(&was[start..shared])
        .zip(&now[start..shared])
    {
        if from.webvtt != to.webvtt {
            let key = track
                .attribute_node((class.rel(), "embed"))
                .ok_or(Error::Unrepresentable)?;
            edits.replace(key.range_value(), create(to)?.rid);
        }
        if from.language != to.language {
            if attr(track, "label") == Some(from.language.as_str()) {
                set_attribute(track, "label", &to.language, edits)?;
            }
            if to.language.is_empty() {
                let lang = xml::unqualified(track, "lang").ok_or(Error::Unrepresentable)?;
                edits.replace(lang.range(), String::new());
            } else {
                set_attribute(track, "lang", &to.language, edits)?;
            }
        }
    }
    if old_end > shared {
        check(plain_tracks(owner, class))?;
        for track in &nodes[shared..old_end] {
            edits.replace(track.range(), String::new());
        }
    } else if new_end > shared {
        let mut addition = String::new();
        for caption in &now[shared..new_end] {
            addition.push_str(&track_xml(&create(caption)?, caption, class)?);
        }
        if let Some(next) = nodes.get(shared) {
            edits.replace(next.range().start..next.range().start, addition);
        } else {
            edits.append(list, addition)?;
        }
    }
    Ok(true)
}

fn more(
    node: Node<'_, '_>,
    class: Conformance,
    old: &SlideMedia,
    new: &SlideMedia,
    tracks: Option<&[Track]>,
    edits: &mut Edits,
) -> Result<String> {
    let list = child(node, P14, "extLst")?;
    let p = class.presentation();
    let own_changed = own(old, p) != own(new, p);
    let mut additions = String::new();
    for key in [TRACKS, EXT] {
        let xml = if key == TRACKS {
            let Some(tracks) = tracks else { continue };
            captions(new, tracks, class)?
        } else if own_changed {
            own(new, p)
        } else {
            continue;
        };
        if let Some(container) = list
            && let Some(existing) = ext(container, class, key)?
        {
            check(
                existing
                    .attributes()
                    .all(|a| a.namespace().is_none() && a.name() == "uri"),
            )?;
            if key == TRACKS {
                check(plain_tracks(existing, class))?;
            } else {
                let playback = required(existing, EXT, "playback")?;
                check(
                    existing.children().all(|n| {
                        n == playback
                            || n.is_text() && n.text().is_some_and(|s| s.trim().is_empty())
                    }) && !playback.has_children()
                        && playback.attributes().all(|a| {
                            a.namespace().is_none()
                                && matches!(a.name(), "end" | "duration" | "poster" | "caption")
                        }),
                )?;
            }
            edits.replace(existing.range(), xml);
        } else {
            additions.push_str(&xml);
        }
    }
    if !additions.is_empty() {
        if let Some(list) = list {
            edits.append(list, additions)?;
        } else {
            return Ok(format!(
                r#"<p14:extLst xmlns:p14="{P14}">{additions}</p14:extLst>"#
            ));
        }
    }
    Ok(String::new())
}

pub(super) fn patch(
    node: Node<'_, '_>,
    class: Conformance,
    old: &SlideMedia,
    new: &SlideMedia,
    rid: Option<&str>,
    tracks: Option<&[Track]>,
    edits: &mut Edits,
) -> Result<()> {
    if let Some(rid) = rid {
        let r = class.rel();
        let key = if matches!(new.source, MediaSource::Embedded { .. }) {
            "embed"
        } else {
            "link"
        };
        let mut refs = node
            .attributes()
            .filter(|a| a.namespace() == Some(r) && matches!(a.name(), "embed" | "link"));
        let existing = refs.next().ok_or(Error::Unrepresentable)?;
        check(refs.next().is_none())?;
        let prefix = node.lookup_prefix(r).ok_or(Error::Unrepresentable)?;
        edits.replace(existing.range(), format!(r#"{prefix}:{key}="{rid}""#));
    }
    let mut pending = String::new();
    for (tag, keys, prev, next) in [
        ("trim", ("st", "end"), trim(old), trim(new)),
        ("fade", ("in", "out"), fade(old), fade(new)),
    ] {
        if let Some(n) = child(node, P14, tag)? {
            for (name, a, b) in [(keys.0, prev.0, next.0), (keys.1, prev.1, next.1)] {
                if a != b {
                    set_attribute(n, name, &b.to_string(), edits)?;
                }
            }
            if !pending.is_empty() {
                edits.replace(
                    n.range().start..n.range().start,
                    std::mem::take(&mut pending),
                );
            }
        } else if prev != next {
            pending.push_str(&pair(tag, keys, next));
        }
    }
    if let Some(list) = child(node, P14, "bmkLst")? {
        if !pending.is_empty() {
            edits.replace(
                list.range().start..list.range().start,
                std::mem::take(&mut pending),
            );
        }
        if old.bookmarks != new.bookmarks {
            check(plain_marks(list))?;
            edits.replace(list.range(), bookmarks(new)?);
        }
    } else if old.bookmarks != new.bookmarks {
        pending.push_str(&bookmarks(new)?);
    }
    pending.push_str(&more(node, class, old, new, tracks, edits)?);
    if !pending.is_empty() {
        if let Some(list) = child(node, P14, "extLst")? {
            edits.replace(list.range().start..list.range().start, pending);
        } else {
            edits.append(node, pending)?;
        }
    }
    Ok(())
}
