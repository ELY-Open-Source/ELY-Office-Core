//! Live scores belong to a running session. They never enter its snapshot or its checkpoint.
use super::*;
use eoc_model::Scoreboard;

pub const MAX_SCORE_ROWS: usize = 20;
pub const MAX_SCORE_COLUMNS: usize = 8;
const MAX_TEXT: usize = 32_767;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScorePlace {
    #[default]
    Center,
    Corner,
    Full,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScoreState {
    /// Allowed, but nothing has been read yet.
    Waiting,
    Live,
    /// The source has moved on from the rows shown, or is still calculating them.
    Changed,
    Lost,
}

/// Displayed text only. The workbook and the reason for a failure stay with the presenter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scores {
    pub rows: Arc<[Vec<String>]>,
    pub state: ScoreState,
    pub place: ScorePlace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScoreSource<'a> {
    pub source: &'a Scoreboard,
    /// None until the host allows this page's source.
    pub state: Option<ScoreState>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScoreReport {
    Rows {
        rows: Vec<Vec<String>>,
        settled: bool,
    },
    Changed,
    Lost,
}

/// One read of an allowed source. Answers older than an accepted one are refused.
#[derive(Clone, Debug)]
pub struct ScoreRequest {
    grant: Arc<()>,
    serial: u64,
    slide: SlideId,
}

impl ScoreRequest {
    pub fn slide(&self) -> SlideId {
        self.slide
    }
}

pub(super) struct Feed {
    grant: Arc<()>,
    issued: u64,
    taken: u64,
    rows: Arc<[Vec<String>]>,
    state: ScoreState,
}

fn valid(rows: &[Vec<String>]) -> bool {
    let width = rows.first().map_or(0, Vec::len);
    rows.len() <= MAX_SCORE_ROWS
        && width <= MAX_SCORE_COLUMNS
        && rows.iter().all(|row| {
            !row.is_empty()
                && row.len() == width
                && row
                    .iter()
                    .all(|text| text.len() <= MAX_TEXT && !text.contains('\0'))
        })
}

impl Playback {
    pub(super) fn scores(&self, slide: SlideId) -> Option<Scores> {
        let feed = self.feeds.get(&slide)?;
        (self.place != ScorePlace::Off).then(|| Scores {
            rows: Arc::clone(&feed.rows),
            state: feed.state,
            place: self.place,
        })
    }

    pub(super) fn score_source(&self, slide: SlideId) -> Result<Option<ScoreSource<'_>>> {
        let source = self.model().slide_settings(slide)?.score.as_ref();
        Ok(source.map(|source| ScoreSource {
            source,
            state: self.feeds.get(&slide).map(|feed| feed.state),
        }))
    }
}

impl Show {
    /// The host calls this after the user has allowed this page to display its workbook.
    pub fn allow_scores(&mut self, slide: SlideId) -> Result<()> {
        let state = self.live.as_mut().ok_or(Error::Exited)?;
        if state.model().slide_settings(slide)?.score.is_none() {
            return Err(Error::NoScoreboard);
        }
        state.feeds.insert(
            slide,
            Feed {
                grant: Arc::new(()),
                issued: 0,
                taken: 0,
                rows: Arc::new([]),
                state: ScoreState::Waiting,
            },
        );
        state.renew()
    }

    /// Removes the rows at once and refuses every outstanding answer.
    pub fn forbid_scores(&mut self, slide: SlideId) -> Result<bool> {
        let state = self.live.as_mut().ok_or(Error::Exited)?;
        let known = state.feeds.remove(&slide).is_some();
        if known {
            state.renew()?;
            state.withdrawn = state.generation;
        }
        Ok(known)
    }

    pub fn request_scores(&mut self, slide: SlideId) -> Result<ScoreRequest> {
        let state = self.live.as_mut().ok_or(Error::Exited)?;
        let feed = state.feeds.get_mut(&slide).ok_or(Error::Unauthorized)?;
        feed.issued = feed.issued.checked_add(1).ok_or(Error::Limit)?;
        Ok(ScoreRequest {
            grant: Arc::clone(&feed.grant),
            serial: feed.issued,
            slide,
        })
    }

    /// Returns whether the audience data changed. A refused answer keeps the previous rows.
    pub fn report_scores(&mut self, request: &ScoreRequest, report: ScoreReport) -> Result<bool> {
        let state = self.live.as_mut().ok_or(Error::Exited)?;
        let feed = state
            .feeds
            .get_mut(&request.slide)
            .filter(|feed| Arc::ptr_eq(&feed.grant, &request.grant))
            .ok_or(Error::Unauthorized)?;
        if request.serial <= feed.taken {
            return Err(Error::StaleScores);
        }
        let (rows, next) = match report {
            ScoreReport::Rows { rows, settled } => {
                if !valid(&rows) {
                    return Err(Error::InvalidScores);
                }
                let next = if settled {
                    ScoreState::Live
                } else {
                    ScoreState::Changed
                };
                (Some(rows), next)
            }
            ScoreReport::Changed => (None, ScoreState::Changed),
            ScoreReport::Lost => (None, ScoreState::Lost),
        };
        feed.taken = request.serial;
        let mut changed = feed.state != next;
        feed.state = next;
        if let Some(rows) = rows
            && *feed.rows != *rows
        {
            feed.rows = rows.into();
            changed = true;
        }
        if changed {
            eprintln!("stage=show_scores slide={:?} state={next:?}", request.slide);
            if state.page() == Some(request.slide) {
                state.renew()?;
            }
        }
        Ok(changed)
    }
}
