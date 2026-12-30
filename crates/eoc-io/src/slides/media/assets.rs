use std::collections::BTreeMap;
use std::sync::Arc;

use eoc_model::{MediaKind, MediaSource, Model, ObjectId, SlideMedia};

use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

/// Repeated references in a batch share the exact original file, including undecodable data.
pub(crate) struct Resources<'a> {
    pub parts: &'a Parts,
    loaded: BTreeMap<String, Arc<[u8]>>,
    pub defer: bool,
    remaining: usize,
}

impl<'a> Resources<'a> {
    pub fn new(parts: &'a Parts) -> Self {
        Self {
            parts,
            loaded: BTreeMap::new(),
            defer: false,
            remaining: MAX_EXPANDED_BYTES,
        }
    }

    pub fn embedded(&mut self, name: String, mime: String) -> Result<MediaSource> {
        if self.defer {
            Ok(MediaSource::Part { mime, name })
        } else {
            Ok(MediaSource::Embedded {
                mime,
                bytes: self.load(&name)?,
            })
        }
    }

    pub fn resolve<'m>(
        &mut self,
        media: Option<&'m SlideMedia>,
    ) -> Result<Option<std::borrow::Cow<'m, SlideMedia>>> {
        let Some(media) = media else { return Ok(None) };
        let MediaSource::Part { name, mime } = &media.source else {
            return Ok(Some(std::borrow::Cow::Borrowed(media)));
        };
        let mut value = media.clone();
        value.source = MediaSource::Embedded {
            mime: mime.clone(),
            bytes: self.load(name)?,
        };
        value.validate()?;
        Ok(Some(std::borrow::Cow::Owned(value)))
    }

    pub fn load(&mut self, path: &str) -> Result<Arc<[u8]>> {
        if let Some(bytes) = self.loaded.get(path) {
            return Ok(Arc::clone(bytes));
        }
        let source = self.parts.bytes(path)?;
        self.remaining = self
            .remaining
            .checked_sub(source.len())
            .ok_or(Error::Limit)?;
        let data: Arc<[u8]> = source.into();
        self.loaded.insert(path.to_owned(), Arc::clone(&data));
        Ok(data)
    }
}

pub(crate) fn original<'a>(
    before: &'a Model,
    after: &Model,
    id: ObjectId,
) -> Result<Option<&'a SlideMedia>> {
    if before.object(id).is_ok() {
        Ok(before.slide_media(id)?)
    } else if let Some(old) = after
        .copy_source(id)
        .filter(|&source| before.object(source).is_ok())
    {
        Ok(before.slide_media(old)?)
    } else {
        Ok(None)
    }
}

pub(crate) fn suffix(mime: &str) -> &'static str {
    match mime.to_ascii_lowercase().as_str() {
        "video/mp4" => "mp4",
        "audio/mp4" | "audio/x-m4a" | "audio/m4a" => "m4a",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/wav" | "audio/x-wav" | "audio/vnd.wave" | "audio/wave" => "wav",
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        "audio/ogg" => "ogg",
        "video/ogg" => "ogv",
        "video/x-msvideo" => "avi",
        "video/x-ms-wmv" => "wmv",
        "audio/x-ms-wma" => "wma",
        "text/vtt" => "vtt",
        _ => "bin",
    }
}

pub(crate) fn kind(mime: &str) -> Option<MediaKind> {
    match mime.split_once('/')?.0.to_ascii_lowercase().as_str() {
        "audio" => Some(MediaKind::Audio),
        "video" => Some(MediaKind::Video),
        _ => None,
    }
}

pub(crate) fn link(source: &MediaSource) -> Result<&str> {
    match source {
        MediaSource::Relative(path) | MediaSource::Absolute(path) => Ok(path),
        _ => Err(Error::Unrepresentable),
    }
}

pub(crate) fn escape(value: &str) -> Result<String> {
    Ok(crate::xml::escape(value)?
        .replace('\t', "&#9;")
        .replace('\n', "&#10;")
        .replace('\r', "&#13;"))
}
