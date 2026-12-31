use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use crate::text::{Discovery, FontId, Fonts, LayoutError};
use crate::{TaskContext, TaskError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FontSource {
    File(PathBuf),
    Directory(PathBuf),
    System,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontSourceReport {
    pub source: FontSource,
    pub faces: Vec<FontId>,
    pub failures: Vec<(PathBuf, LayoutError)>,
}

#[derive(Default)]
struct FontSet {
    fonts: Fonts,
    sources: Vec<FontSourceReport>,
}

#[derive(Default)]
pub(super) struct FontStore {
    current: Mutex<Arc<FontSet>>,
}

impl FontStore {
    fn current(&self) -> Arc<FontSet> {
        Arc::clone(&self.current.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn fork(&self) -> Fonts {
        self.current().fonts.fork()
    }

    pub fn sources(&self) -> Vec<FontSourceReport> {
        self.current().sources.clone()
    }

    // Files are read against a copy. A concurrent source load makes this one start again.
    pub fn load(
        &self,
        source: FontSource,
        context: &TaskContext,
    ) -> Result<FontSourceReport, TaskError<LayoutError>> {
        loop {
            context.check()?;
            let base = self.current();
            let mut fonts = base.fonts.fork();
            let Discovery { faces, failures } = match &source {
                FontSource::File(path) => Discovery {
                    faces: fonts.load_file(path).map_err(TaskError::Failed)?,
                    failures: Vec::new(),
                },
                FontSource::Directory(path) => fonts.discover(path),
                FontSource::System => fonts.discover_system(),
            };
            let report = FontSourceReport {
                source: source.clone(),
                faces,
                failures,
            };
            let mut sources = base.sources.clone();
            sources.retain(|known| known.source != source);
            sources.push(report.clone());
            context.check()?;
            let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
            if Arc::ptr_eq(&current, &base) {
                *current = Arc::new(FontSet { fonts, sources });
                return Ok(report);
            }
        }
    }
}
