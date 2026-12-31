use std::collections::HashMap;

use crate::model::{ChangeKind, DocumentId, ModelError, Snapshot, Version};
use crate::{LoadProgress, Session};

#[derive(Clone)]
pub enum EventKind {
    Attached,
    /// One committed step. `snapshot.changes()` lists the affected objects.
    Committed(ChangeKind),
    /// Steps were missed. Replace all derived state with `snapshot`.
    Resynchronize,
    Loaded(LoadProgress),
    Saved {
        revision: u64,
    },
    Closed,
}

#[derive(Clone)]
pub struct Event {
    /// Increases by one within a feed.
    pub sequence: u64,
    pub document: DocumentId,
    /// The last known version for a closed document.
    pub version: Version,
    pub kind: EventKind,
    pub snapshot: Option<Snapshot>,
}

struct Seen {
    version: Version,
    saved: u64,
    loading: Option<LoadProgress>,
}

/// One consumer's position. The session never calls back into the host.
#[derive(Default)]
pub struct EventFeed {
    sequence: u64,
    seen: HashMap<DocumentId, Seen>,
}

impl EventFeed {
    pub fn new() -> Self {
        Self::default()
    }

    /// Collect everything that changed since the previous call.
    pub fn poll(&mut self, session: &Session<'_>) -> Result<Vec<Event>, ModelError> {
        let mut found = Vec::new();
        for (&document, opened) in &session.documents {
            let snapshot = opened.document.snapshot()?;
            let version = snapshot.version();
            let now = Seen {
                version,
                saved: opened.document.saved_revision()?,
                loading: opened.package.as_deref().map(|p| p.load_progress()),
            };
            let mut push = |kind, snapshot: Option<&Snapshot>| {
                found.push((document, version, kind, snapshot.cloned()));
            };
            match self.seen.get(&document) {
                None => push(EventKind::Attached, Some(&snapshot)),
                Some(old) => {
                    if old.version != version {
                        let kind = if snapshot.previous_version() == old.version {
                            EventKind::Committed(snapshot.kind())
                        } else {
                            EventKind::Resynchronize
                        };
                        push(kind, Some(&snapshot));
                    }
                    if let Some(progress) = now.loading
                        && old.loading != now.loading
                    {
                        push(EventKind::Loaded(progress), None);
                    }
                    if old.saved != now.saved {
                        push(
                            EventKind::Saved {
                                revision: now.saved,
                            },
                            None,
                        );
                    }
                }
            }
            self.seen.insert(document, now);
        }
        self.seen.retain(|&document, seen| {
            let open = session.documents.contains_key(&document);
            if !open {
                found.push((document, seen.version, EventKind::Closed, None));
            }
            open
        });
        let mut events = Vec::with_capacity(found.len());
        for (document, version, kind, snapshot) in found {
            self.sequence = self
                .sequence
                .checked_add(1)
                .ok_or(ModelError::VersionExhausted)?;
            events.push(Event {
                sequence: self.sequence,
                document,
                version,
                kind,
                snapshot,
            });
        }
        Ok(events)
    }
}
