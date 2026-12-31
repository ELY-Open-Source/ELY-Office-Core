use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

static NEXT_SHOW: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShowId(u64);

impl ShowId {
    pub(super) fn new() -> Result<Self> {
        NEXT_SHOW
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map(Self)
            .map_err(|_| Error::Limit)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClickGroup {
    pub started: usize,
    pub total: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimelineState {
    /// Time on this page after its entrance transition.
    pub position_ms: u64,
    /// `None` while a click is still awaited or an effect repeats without an end.
    pub main_end_ms: Option<u64>,
    pub clicks: ClickGroup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShowState {
    pub id: ShowId,
    pub version: Version,
    pub mode: Mode,
    pub status: Status,
    /// Changes on every page entry, so a page shown again counts as a new instance.
    pub visit: u64,
    pub current: Option<SlideId>,
    pub next: Option<SlideId>,
    pub timeline: Option<TimelineState>,
    pub elapsed_ms: u64,
    pub black: bool,
    pub targets: Option<Targets>,
}

impl Show {
    pub fn id(&self) -> ShowId {
        self.id
    }

    pub fn describe(&self) -> Result<ShowState> {
        let state = self.state()?;
        let timeline = match &state.timeline {
            None => None,
            Some(timeline) => {
                let (started, total) = timeline.click_groups()?;
                Some(TimelineState {
                    position_ms: state.page_time()?,
                    main_end_ms: timeline.main_end_ms()?,
                    clicks: ClickGroup { started, total },
                })
            }
        };
        Ok(ShowState {
            id: self.id,
            version: state.snapshot.version(),
            mode: state.mode,
            status: self.status(),
            visit: state.visit,
            current: state.page(),
            next: state.route.next(state.model())?.map(|p| p.slide),
            timeline,
            elapsed_ms: state.elapsed,
            black: state.black,
            targets: state.outputs,
        })
    }

    /// Sample the current page at a page time without moving the show.
    pub fn frame_at(&self, position_ms: u64) -> Result<Option<Frame>> {
        Ok(self
            .state()?
            .timeline
            .as_ref()
            .map(|timeline| timeline.sample(position_ms))
            .transpose()?)
    }
}
