use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::media::{Failure, LocalMedia, Player};
use eoc_model::{
    DiagnosticKind, Impact, Location, MediaKind, MediaSource, ModelError, ObjectId, SlideId,
    Snapshot, TransitionEffect, Version,
};

mod area;
mod visibility;
pub use visibility::{
    Boundary, Cause, Extent, Finding, HiddenText, Reference, ReferenceCheck, ReferenceRange,
    VisibilityError, inspect_visibility,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    MissingFont,
    MissingGlyph,
    MissingMedia,
    ExternalReference,
    InvalidAction,
    Unplayable(Failure),
    UncheckedMedia,
    UnsupportedObject,
    UnknownLayout,
    UnresolvedDependency,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    version: Version,
    slide: SlideId,
    location: Location,
    kind: Kind,
    effect: Option<Arc<str>>,
}

impl Issue {
    pub fn version(&self) -> Version {
        self.version
    }
    pub fn slide(&self) -> SlideId {
        self.slide
    }
    pub fn location(&self) -> &Location {
        &self.location
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    /// The preset the file states for an animation effect that cannot be played as authored.
    pub fn effect(&self) -> Option<&str> {
        self.effect.as_deref()
    }
}

#[derive(Clone, Debug)]
pub struct MediaCheck {
    version: Version,
    object: ObjectId,
    result: Result<(), Failure>,
}

impl MediaCheck {
    /// The decoder receives authorized bytes and returns the measured duration in milliseconds.
    pub fn probe(
        snapshot: &Snapshot,
        object: ObjectId,
        local: Result<Option<&LocalMedia>, Failure>,
        decoder: impl FnOnce(MediaKind, &[u8]) -> Result<u64, Failure>,
    ) -> Result<Self, ModelError> {
        let model = snapshot.model();
        let slide = model.slide_of(object)?.ok_or(ModelError::InvalidLocation)?;
        let media = model.slide_media(object)?.ok_or(ModelError::InvalidMedia)?;
        let result = match media.source {
            MediaSource::Missing(_) => Err(Failure::Missing),
            MediaSource::Online(_) => Err(Failure::Online),
            MediaSource::Embedded { .. } => Ok(None),
            _ => local,
        }
        .and_then(|grant| {
            Player::open_checked(snapshot, slide, object, grant, decoder)
                .map(drop)
                .map_err(|e| e.reason)
        });
        Ok(Self {
            version: snapshot.version(),
            object,
            result,
        })
    }
}

pub fn inspect(
    snapshot: &Snapshot,
    fonts: &BTreeMap<String, BTreeSet<char>>,
    checks: &[MediaCheck],
) -> Result<Vec<Issue>, ModelError> {
    let model = snapshot.model();
    if model.slides().is_empty() {
        return Err(ModelError::InvalidLocation);
    }
    let version = snapshot.version();
    let mut probes = BTreeMap::new();
    for check in checks {
        if check.version != version || probes.insert(check.object, check.result).is_some() {
            return Err(ModelError::InvalidMedia);
        }
    }
    let mut by_page = BTreeMap::<SlideId, Vec<Issue>>::new();
    let mut record = |slide, location, kind, effect| {
        by_page.entry(slide).or_default().push(Issue {
            version,
            slide,
            location,
            kind,
            effect,
        });
    };
    for issue in snapshot.diagnostics(fonts)? {
        let object = issue.location.object();
        let kind = match issue.kind {
            DiagnosticKind::MissingFont => Kind::MissingFont,
            DiagnosticKind::MissingGlyph => Kind::MissingGlyph,
            DiagnosticKind::ExternalReference => Kind::ExternalReference,
            DiagnosticKind::BrokenLink => match &issue.location {
                Location::Object(_) => Kind::MissingMedia,
                // A part that the file lacks is named by its relationship. Only pages are checked here.
                Location::Source { part, .. } if part.ends_with(".rels") => {
                    if issue.source_slide.is_none() {
                        continue;
                    }
                    Kind::MissingMedia
                }
                _ => Kind::InvalidAction,
            },
            DiagnosticKind::InvalidAction => Kind::InvalidAction,
            DiagnosticKind::UnsupportedObject if issue.impact == Impact::LayoutMayDiffer => {
                Kind::UnknownLayout
            }
            DiagnosticKind::UnsupportedObject => Kind::UnsupportedObject,
            DiagnosticKind::UnknownLayoutOption => Kind::UnknownLayout,
            DiagnosticKind::UnresolvedDependency => Kind::UnresolvedDependency,
            DiagnosticKind::Loading => {
                return Err(ModelError::Restricted {
                    object,
                    level: issue.level,
                    reason: issue.kind,
                });
            }
            DiagnosticKind::ProtectedStructure
            | DiagnosticKind::ProtectedRegion
            | DiagnosticKind::SignedDocument
            | DiagnosticKind::MacroEnabled
            | DiagnosticKind::ReadOnlyDocument => continue,
        };
        if let Some(page) = object
            .map(|id| model.slide_of(id))
            .transpose()?
            .flatten()
            .or(issue.source_slide)
        {
            model.slide_settings(page)?;
            record(page, issue.location, kind, issue.effect);
        } else if object.is_none() {
            for &page in model.slides() {
                record(page, issue.location.clone(), kind, issue.effect.clone());
            }
        }
    }
    for &slide in model.slides() {
        if model.slide_transition(slide)?.effect == TransitionEffect::Unknown {
            record(slide, Location::Document, Kind::UnsupportedObject, None);
        }
        if model
            .slide_settings(slide)?
            .score
            .as_ref()
            .is_some_and(|score| score.path.is_some())
        {
            record(slide, Location::Document, Kind::ExternalReference, None);
        }
    }
    for &id in model.order() {
        let Some(media) = model.slide_media(id)? else {
            continue;
        };
        let slide = model.slide_of(id)?.ok_or(ModelError::InvalidLocation)?;
        if matches!(
            media.source,
            MediaSource::Relative(_) | MediaSource::Absolute(_) | MediaSource::Online(_)
        ) {
            record(slide, Location::Object(id), Kind::ExternalReference, None);
        }
        let kind = match (&media.source, probes.get(&id)) {
            (MediaSource::Missing(_), _) | (_, Some(Err(Failure::Missing))) => Kind::MissingMedia,
            (MediaSource::Online(_), _) => Kind::Unplayable(Failure::Online),
            (_, Some(Err(reason))) => Kind::Unplayable(*reason),
            (_, Some(Ok(()))) => continue,
            (_, None) => Kind::UncheckedMedia,
        };
        record(slide, Location::Object(id), kind, None);
    }
    let issues = model
        .slides()
        .iter()
        .filter_map(|id| by_page.remove(id))
        .flatten()
        .collect::<Vec<_>>();
    eprintln!(
        "stage=show_preflight revision={} slides={} checked_media={} issues={}",
        version.revision,
        model.slides().len(),
        checks.len(),
        issues.len()
    );
    Ok(issues)
}
