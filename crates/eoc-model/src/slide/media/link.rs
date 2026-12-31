use super::{MediaSource, address};
use crate::{Model, ModelError, ObjectId, SlideId};

/// A relative media link that names a different file once the document has moved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovedMedia {
    pub slide: SlideId,
    pub object: ObjectId,
    pub before: String,
    pub after: String,
}

#[derive(PartialEq, Eq)]
struct Place<'a> {
    root: String,
    names: Vec<&'a str>,
}

fn place(path: &str) -> Result<Place<'_>, ModelError> {
    let slash = |c: char| c == '/' || c == '\\';
    let mut names = path.split(slash);
    let root = if path.starts_with(['/', '\\']) {
        names.next();
        if path[1..].starts_with(['/', '\\']) {
            names.next();
            let host = names.next().filter(|s| !s.is_empty());
            let share = names.next().filter(|s| !s.is_empty());
            let (Some(host), Some(share)) = (host, share) else {
                return Err(ModelError::InvalidMedia);
            };
            format!("//{host}/{share}/")
        } else {
            "/".into()
        }
    } else {
        let drive = names.next().ok_or(ModelError::InvalidMedia)?;
        if !matches!(drive.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic()) {
            return Err(ModelError::InvalidMedia);
        }
        format!("{}/", drive.to_ascii_uppercase())
    };
    let mut place = Place {
        root,
        names: Vec::new(),
    };
    place.extend(names);
    Ok(place)
}

impl<'a> Place<'a> {
    /// Steps above the root are dropped, as in RFC 3986 §5.2.4.
    fn extend(&mut self, names: impl Iterator<Item = &'a str>) {
        for name in names {
            match name {
                "" | "." => {}
                ".." => {
                    self.names.pop();
                }
                name => self.names.push(name),
            }
        }
    }

    fn folder(path: &'a str) -> Result<Self, ModelError> {
        let mut place = place(path)?;
        place.names.pop().ok_or(ModelError::InvalidMedia)?;
        Ok(place)
    }

    fn text(&self) -> String {
        self.root.clone() + &self.names.join("/")
    }
}

impl MediaSource {
    /// Joins a relative link to the folder of an absolute document path without reading either.
    pub fn resolved(&self, document: &str) -> Result<Option<String>, ModelError> {
        let Self::Relative(link) = self else {
            return Ok(None);
        };
        address(link)?;
        let mut target = Place::folder(document)?;
        target.extend(link.split(['/', '\\']));
        Ok(Some(target.text()))
    }

    /// Rewrites a relative link so that it still names the same file from another document path.
    pub fn rebased(&self, from: &str, to: &str) -> Result<Self, ModelError> {
        let Some(path) = self.resolved(from)? else {
            return Ok(self.clone());
        };
        let target = place(&path)?;
        let folder = Place::folder(to)?;
        if target.root != folder.root {
            return Self::local(path);
        }
        let shared = target
            .names
            .iter()
            .zip(&folder.names)
            .take_while(|(a, b)| a == b)
            .count();
        let mut link = "../".repeat(folder.names.len() - shared);
        link.push_str(&target.names[shared..].join("/"));
        Self::local(link)
    }
}

impl Model {
    /// Lists every relative link whose target changes when the document moves between two paths.
    pub fn moved_slide_media(&self, from: &str, to: &str) -> Result<Vec<MovedMedia>, ModelError> {
        let mut moved = Vec::new();
        for &object in self.order() {
            let Some(media) = self.slide_media(object)? else {
                continue;
            };
            let (Some(before), Some(after)) =
                (media.source.resolved(from)?, media.source.resolved(to)?)
            else {
                continue;
            };
            if before != after {
                moved.push(MovedMedia {
                    slide: self.slide_of(object)?.ok_or(ModelError::InvalidLocation)?,
                    object,
                    before,
                    after,
                });
            }
        }
        Ok(moved)
    }
}
