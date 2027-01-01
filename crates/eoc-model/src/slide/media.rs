//! Media remains attached to the same drawing when its poster or playback changes.
use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use super::SlideId;
use crate::{
    Drawing, EditTarget, Model, ModelError, Object, ObjectId, Shape, Transaction,
    comments::valid_text,
};

mod link;
mod sound;
pub use link::MovedMedia;
pub use sound::TransitionSound;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaKind {
    Audio,
    Video,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaStart {
    Automatic,
    InSequence,
    OnClick,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaTrack {
    Slide,
    Narration,
    /// Two or more slides, including the one where playback starts.
    Across(u32),
}

/// A link records an address only. File access is separately authorized by the host.
#[derive(Clone, Eq, PartialEq)]
pub enum MediaSource {
    Embedded { mime: String, bytes: Arc<[u8]> },
    Part { mime: String, name: String },
    Relative(String),
    Absolute(String),
    Online(String),
    Missing(String),
}

impl fmt::Debug for MediaSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Embedded { bytes, .. } => f
                .debug_struct("Embedded")
                .field("size", &bytes.len())
                .finish_non_exhaustive(),
            Self::Part { .. } => f.write_str("Part"),
            Self::Relative(_) => f.write_str("Relative"),
            Self::Absolute(_) => f.write_str("Absolute"),
            Self::Online(_) => f.write_str("Online"),
            Self::Missing(_) => f.write_str("Missing"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Address {
    Absolute,
    Relative,
    Online,
}

fn address(link: &str) -> Result<Address, ModelError> {
    if !valid_text(link) || link.chars().any(char::is_control) || link.trim_start() != link {
        return Err(ModelError::InvalidMedia);
    }
    let bytes = link.as_bytes();
    if matches!(bytes, [b'/' | b'\\', b'/' | b'\\', ..]) {
        return Ok(Address::Online);
    }
    if link.starts_with('/')
        || matches!(bytes, [drive,b':',b'/'|b'\\',..] if drive.is_ascii_alphabetic())
    {
        return Ok(Address::Absolute);
    }
    if let Some((scheme, tail)) = link.split_once(':')
        && !scheme.contains(['/', '\\'])
    {
        if scheme.eq_ignore_ascii_case("file") {
            let rest = tail.strip_prefix("///").or_else(|| tail.strip_prefix('/'));
            if rest.is_some_and(|path| !path.starts_with(['/', '\\'])) {
                return Ok(Address::Absolute);
            }
        }
        return Ok(Address::Online);
    }
    Ok(Address::Relative)
}

impl MediaSource {
    /// Preserves the address as given without resolving it against a process directory.
    pub fn from_link(link: String) -> Result<Self, ModelError> {
        Ok(match address(&link)? {
            Address::Absolute => Self::Absolute(link),
            Address::Relative => Self::Relative(link),
            Address::Online => Self::Online(link),
        })
    }

    /// For inserting a local link explicitly supplied by the caller after user consent.
    pub fn local(link: String) -> Result<Self, ModelError> {
        let source = Self::from_link(link)?;
        source.editable()?;
        Ok(source)
    }

    fn editable(&self) -> Result<(), ModelError> {
        if matches!(self, Self::Missing(_) | Self::Online(_) | Self::Part { .. }) {
            Err(ModelError::ReadOnly)
        } else {
            Ok(())
        }
    }

    fn validate(&self, kind: MediaKind) -> Result<(), ModelError> {
        let ok = match self {
            Self::Embedded { mime, .. } | Self::Part { mime, .. } => {
                let present = match self {
                    Self::Embedded { bytes, .. } => !bytes.is_empty(),
                    Self::Part { name, .. } => {
                        valid_text(name)
                            && !name.contains(['\\', '\0'])
                            && name.split('/').all(|s| !matches!(s, "" | "." | ".."))
                    }
                    _ => unreachable!(),
                };
                present
                    && mime.split_once('/').is_some_and(|(major, minor)| {
                        !minor.is_empty()
                            && minor
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
                            && (major.eq_ignore_ascii_case(match kind {
                                MediaKind::Audio => "audio",
                                MediaKind::Video => "video",
                            }) || mime.eq_ignore_ascii_case("application/octet-stream"))
                    })
            }
            Self::Absolute(path) => address(path)? == Address::Absolute,
            Self::Relative(path) => address(path)? == Address::Relative,
            Self::Online(path) => address(path)? == Address::Online,
            Self::Missing(key) => valid_text(key),
        };
        ok.then_some(()).ok_or(ModelError::InvalidMedia)
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct MediaCaption {
    pub language: String,
    pub webvtt: Arc<[u8]>,
}

impl fmt::Debug for MediaCaption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaCaption")
            .field("size", &self.webvtt.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MediaBookmark {
    pub name: String,
    pub position_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SlideMedia {
    pub kind: MediaKind,
    pub source: MediaSource,
    pub start: MediaStart,
    pub track: MediaTrack,
    pub duration_ms: Option<u64>,
    pub trim_start_ms: u64,
    /// An absolute end position in the original timeline.
    pub trim_end_ms: Option<u64>,
    /// An amount removed from the end, as stored by PowerPoint.
    pub trim_tail_ms: u64,
    pub fade_in_ms: u64,
    pub fade_out_ms: u64,
    pub loop_playback: bool,
    pub rewind: bool,
    pub hide_when_idle: bool,
    pub full_screen: bool,
    /// Thousandths of a percent, from 0 to 100000.
    pub volume: u32,
    pub mute: bool,
    pub poster_ms: Option<u64>,
    pub captions: Vec<MediaCaption>,
    pub selected_caption: Option<usize>,
    pub bookmarks: Vec<MediaBookmark>,
}

impl SlideMedia {
    pub fn new(kind: MediaKind, source: MediaSource) -> Self {
        Self {
            kind,
            source,
            start: MediaStart::OnClick,
            track: MediaTrack::Slide,
            duration_ms: None,
            trim_start_ms: 0,
            trim_end_ms: None,
            trim_tail_ms: 0,
            fade_in_ms: 0,
            fade_out_ms: 0,
            loop_playback: false,
            rewind: false,
            hide_when_idle: false,
            full_screen: false,
            volume: 100_000,
            mute: false,
            poster_ms: None,
            captions: Vec::new(),
            selected_caption: None,
            bookmarks: Vec::new(),
        }
    }

    /// Resolves a native tail offset using the actual duration, before applying fades.
    pub fn clip_end(&self, duration_ms: u64) -> Result<u64, ModelError> {
        let end = match self.trim_end_ms {
            Some(at) if at <= duration_ms && self.trim_tail_ms == 0 => at,
            Some(_) => return Err(ModelError::InvalidMedia),
            None => duration_ms
                .checked_sub(self.trim_tail_ms)
                .ok_or(ModelError::InvalidMedia)?,
        };
        let length = end
            .checked_sub(self.trim_start_ms)
            .ok_or(ModelError::InvalidMedia)?;
        let fades = self
            .fade_in_ms
            .checked_add(self.fade_out_ms)
            .ok_or(ModelError::InvalidMedia)?;
        if length == 0 || fades > length {
            return Err(ModelError::InvalidMedia);
        }
        Ok(end)
    }

    pub fn validate(&self) -> Result<(), ModelError> {
        self.source.validate(self.kind)?;
        if self.volume > 100_000
            || self
                .selected_caption
                .is_some_and(|n| n >= self.captions.len())
            || matches!(self.track, MediaTrack::Across(0 | 1))
            || (self.kind == MediaKind::Video && self.track != MediaTrack::Slide)
            || (self.kind == MediaKind::Audio && self.full_screen)
            || self
                .duration_ms
                .is_some_and(|duration| self.poster_ms.is_some_and(|at| at > duration))
        {
            return Err(ModelError::InvalidMedia);
        }
        self.clip_end(self.duration_ms.unwrap_or(u64::MAX))?;
        let mut names = BTreeSet::new();
        for mark in &self.bookmarks {
            if !valid_text(&mark.name)
                || !names.insert(mark.name.as_str())
                || self.duration_ms.is_some_and(|d| mark.position_ms > d)
            {
                return Err(ModelError::InvalidMedia);
            }
        }
        for caption in &self.captions {
            if (!caption.language.is_empty() && !valid_text(&caption.language))
                || caption.webvtt.is_empty()
            {
                return Err(ModelError::InvalidMedia);
            }
        }
        Ok(())
    }
}

fn drawing_valid(drawing: &Drawing) -> bool {
    matches!(drawing.shape, Shape::Picture(_) | Shape::Rectangle)
}

impl Model {
    pub fn slide_media(&self, id: ObjectId) -> Result<Option<&SlideMedia>, ModelError> {
        Ok(self.entry(id)?.slide_media.as_deref())
    }

    pub fn insert_slide_media(
        &mut self,
        slide: SlideId,
        drawing: Drawing,
        media: SlideMedia,
    ) -> Result<ObjectId, ModelError> {
        self.slide_settings(slide)?;
        self.check_document_input()?;
        if !drawing_valid(&drawing) || drawing.width_emu == 0 || drawing.height_emu == 0 {
            return Err(ModelError::InvalidMedia);
        }
        media.validate()?;
        media.source.editable()?;
        let id = self.insert_on_slide(slide, drawing)?;
        self.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .slide_media = Some(Arc::new(media));
        self.place_media_call(id)?;
        Ok(id)
    }

    /// Records a package address without granting access to any resource.
    pub fn record_slide_media(
        &mut self,
        id: ObjectId,
        media: SlideMedia,
    ) -> Result<(), ModelError> {
        if self.slide_media(id)?.is_some()
            || self.slide_of(id)?.is_none()
            || !matches!(self.object(id)?,Object::Drawing(d) if drawing_valid(d))
        {
            return Err(ModelError::InvalidMedia);
        }
        media.validate()?;
        self.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .slide_media = Some(Arc::new(media));
        self.place_media_call(id)
    }

    pub fn set_slide_media(
        &mut self,
        id: ObjectId,
        media: Option<SlideMedia>,
    ) -> Result<(), ModelError> {
        if self.slide_of(id)?.is_none()
            || !matches!(self.object(id)?,Object::Drawing(d) if drawing_valid(d))
        {
            return Err(ModelError::InvalidMedia);
        }
        let old = self.slide_media(id)?;
        if old == media.as_ref() {
            return Ok(());
        }
        if let Some(media) = &media {
            media.validate()?;
            if !matches!(media.source, MediaSource::Part { .. })
                || old.is_none_or(|m| m.source != media.source)
            {
                media.source.editable()?;
            }
        }
        self.check_edit_target(EditTarget::Object(id))?;
        let slide = self.slide_of(id)?.ok_or(ModelError::InvalidMedia)?;
        if media.is_none() {
            self.drop_media_calls(slide, id)?;
        }
        let old = std::mem::replace(
            &mut self
                .objects
                .get_mut(&id)
                .ok_or(ModelError::MissingObject(id))?
                .slide_media,
            media.map(Arc::new),
        );
        if let Some(old) = old {
            self.resize_media_calls(id, &old)?;
        }
        self.place_media_call(id)
    }
}

impl Transaction<'_> {
    pub fn insert_slide_media(
        &mut self,
        slide: SlideId,
        drawing: Drawing,
        media: SlideMedia,
    ) -> Result<ObjectId, ModelError> {
        self.0.insert_slide_media(slide, drawing, media)
    }

    pub fn set_slide_media(
        &mut self,
        id: ObjectId,
        media: Option<SlideMedia>,
    ) -> Result<(), ModelError> {
        self.0.set_slide_media(id, media)
    }
}
