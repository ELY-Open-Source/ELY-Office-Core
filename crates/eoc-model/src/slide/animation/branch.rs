use super::{AnimationStart, SlideAnimation};

/// Whether an input can start an interactive sequence again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationRestart {
    Always,
    /// Not while any of its effects still runs or waits.
    WhenNotActive,
    /// Not until the page is entered again.
    Never,
}

/// What a further input does while a step of an interactive sequence still runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationNext {
    /// Moves the step to its end and starts the next one, if any.
    Seek,
    /// Starts the next step, if any, and lets the running one play on.
    Keep,
    /// Nothing. The next step can start once the running one has ended.
    Ignore,
}

/// How an effect that starts on an object or a bookmark belongs to its interactive sequence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnimationBranch {
    /// Restarts when not active. Only a click moves a running step to its end.
    #[default]
    Standard,
    Custom {
        restart: AnimationRestart,
        next: AnimationNext,
    },
    /// A later step of the interactive sequence before it, which has the same start.
    Continued,
}

impl AnimationStart {
    fn standard(&self) -> (AnimationRestart, AnimationNext) {
        (AnimationRestart::WhenNotActive, self.usual_next())
    }

    /// What applies where a format, such as ODF, does not state it.
    pub fn usual_next(&self) -> AnimationNext {
        match self {
            Self::Bookmark { .. } => AnimationNext::Ignore,
            _ => AnimationNext::Seek,
        }
    }

    pub fn branch(&self, restart: AnimationRestart, next: AnimationNext) -> AnimationBranch {
        if self.standard() == (restart, next) {
            AnimationBranch::Standard
        } else {
            AnimationBranch::Custom { restart, next }
        }
    }
}

impl SlideAnimation {
    /// The rules of the interactive sequence that this effect opens.
    pub fn branch_rules(&self) -> (AnimationRestart, AnimationNext) {
        match self.branch {
            AnimationBranch::Custom { restart, next } => (restart, next),
            AnimationBranch::Standard | AnimationBranch::Continued => self.start.standard(),
        }
    }
}

/// Gives each rule one form. A step whose sequence is gone opens its own.
pub(super) fn settle(items: &mut [SlideAnimation]) {
    let mut open: Option<AnimationStart> = None;
    for item in items.iter_mut().filter(|item| !item.start.main()) {
        item.branch = match item.branch {
            AnimationBranch::Custom { restart, next } => item.start.branch(restart, next),
            AnimationBranch::Continued if open.as_ref() != Some(&item.start) => {
                AnimationBranch::Standard
            }
            branch => branch,
        };
        open = Some(item.start.clone());
    }
}
