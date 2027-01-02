use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eoc_model::parallel;
use eoc_model::tasks::{self, SpreadError};

use super::{Discovery, Fonts, LayoutError, Parsed, UnlistedFonts, system};

/// Why no file of a scan was read.
fn refused(error: SpreadError<Infallible>) -> LayoutError {
    LayoutError::Io(match error {
        SpreadError::Step(never) => match never {},
        SpreadError::Task(tasks::Error::Cancelled) => ErrorKind::Interrupted,
        SpreadError::Task(tasks::Error::Thread(kind)) => kind,
        SpreadError::Task(_) => ErrorKind::WouldBlock,
        SpreadError::Panicked => panic!("reading a font file panicked"),
    })
}

pub(super) fn font_file(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            ["ttf", "otf", "ttc", "otc"]
                .iter()
                .any(|x| ext.eq_ignore_ascii_case(x))
        })
}

/// Font files below the roots in the order of the walk, with the path each was found under.
#[derive(Default)]
struct Walk {
    visited: BTreeSet<PathBuf>,
    files: Vec<(PathBuf, PathBuf)>,
    failures: Vec<(PathBuf, LayoutError)>,
}

impl Walk {
    fn visit(&mut self, path: &Path, queue: &mut Vec<(PathBuf, bool)>) -> Result<(), LayoutError> {
        let target = path.canonicalize()?;
        if !self.visited.insert(target.clone()) {
            return Ok(());
        }
        let meta = target.metadata()?;
        if meta.is_dir() {
            for entry in fs::read_dir(target)? {
                match entry {
                    Ok(found) => {
                        // A plain file in a canonical folder needs no further lookups.
                        let plain = found.file_type().is_ok_and(|kind| kind.is_file());
                        queue.push((found.path(), plain));
                    }
                    Err(e) => self.failures.push((path.to_owned(), e.into())),
                }
            }
        } else if meta.is_file() && font_file(&target) {
            self.files.push((path.to_owned(), target));
        }
        Ok(())
    }

    fn run(&mut self, roots: Vec<PathBuf>, optional: bool) {
        let mut queue: Vec<_> = roots.iter().map(|root| (root.clone(), false)).collect();
        while let Some((path, plain)) = queue.pop() {
            if plain {
                if font_file(&path) && self.visited.insert(path.clone()) {
                    self.files.push((path.clone(), path));
                }
                continue;
            }
            if let Err(error) = self.visit(&path, &mut queue) {
                if optional
                    && error == LayoutError::Io(ErrorKind::NotFound)
                    && roots.contains(&path)
                {
                    continue;
                }
                self.failures.push((path, error));
            }
        }
    }
}

impl Fonts {
    pub fn discover(&mut self, dir: &Path) -> Discovery {
        self.scan(vec![dir.to_owned()], false)
    }

    /// Loads the fonts that the system offers to its programs.
    pub fn discover_system(&mut self) -> Discovery {
        let installed = system::installed();
        self.set_substitutes(installed.substitutes);
        self.note_unlisted(&installed.unlisted);
        let mut found = self.scan(installed.roots, installed.optional);
        found.failures.extend(installed.failures);
        found.failures.sort_by(|a, b| a.0.cmp(&b.0));
        found
    }

    /// Remembers the names in files that are no system fonts, so that a report can name them.
    fn note_unlisted(&mut self, files: &[PathBuf]) {
        let mut names = BTreeMap::new();
        for file in files {
            // A file that cannot be read has no name that a document could ask for.
            if let Ok(parsed) = Parsed::load(file.clone(), self.scope(), &mut Vec::new()) {
                for (_, record) in &parsed.records {
                    for name in record.names.iter() {
                        names.entry(name.clone()).or_insert_with(|| file.clone());
                    }
                }
            }
        }
        self.unlisted = UnlistedFonts(Arc::new(names));
    }

    fn scan(&mut self, roots: Vec<PathBuf>, optional: bool) -> Discovery {
        if tasks::require_background().is_err() {
            let blocked = |root| (root, LayoutError::Io(ErrorKind::WouldBlock));
            return Discovery {
                faces: Vec::new(),
                failures: roots.into_iter().map(blocked).collect(),
            };
        }
        let mut walk = Walk::default();
        walk.run(roots, optional);
        let home = self.scope().cloned();
        let parsed = parallel::map(&walk.files, |buffer: &mut Vec<u8>, (_, target)| {
            Ok(Parsed::load(target.clone(), home.as_ref(), buffer))
        });
        // A stopped scan reports every file, so none is missing without a reason.
        let parsed = parsed.unwrap_or_else(|error| {
            let reason = refused(error);
            walk.files.iter().map(|_| Err(reason)).collect()
        });
        let mut faces = BTreeSet::new();
        let mut failures = walk.failures;
        for ((path, target), parsed) in walk.files.into_iter().zip(parsed) {
            let ids = match parsed {
                // Several files in memory at once can meet a limit that one file does not.
                Err(LayoutError::Memory(_)) => self.load_file(&target),
                parsed => parsed.and_then(|parsed| self.publish(parsed, None)),
            };
            match ids {
                Ok(ids) => faces.extend(ids),
                Err(error) => failures.push((path, error)),
            }
        }
        failures.sort_by(|a, b| a.0.cmp(&b.0));
        Discovery {
            faces: faces.into_iter().collect(),
            failures,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LATIN: &[u8] = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
    const HEBREW: &[u8] = include_bytes!("../../../../tests/fixtures/fonts/Hebr/font.ttf");

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Windows keeps files in its folder that it no longer lists, such as older versions.
    #[test]
    fn a_file_that_the_system_does_not_list_is_no_system_font() {
        let root = std::env::current_exe().unwrap();
        let folder = Folder(root.with_extension(format!("{}.listed", std::process::id())));
        fs::create_dir_all(&folder.0).unwrap();
        fs::write(folder.0.join("used.ttf"), LATIN).unwrap();
        fs::write(folder.0.join("left.ttf"), HEBREW).unwrap();
        let listed = ["used.ttf", "gone.ttf", "old.fon"].map(|name| folder.0.join(name));
        let mut fonts = Fonts::default();
        let found = fonts.scan(listed.to_vec(), false);
        assert_eq!(found.faces.len(), 1);
        assert_eq!(fonts.info(found.faces[0]).unwrap().names[0], "EOC-Latn");
        let missing = |name| (folder.0.join(name), LayoutError::Io(ErrorKind::NotFound));
        assert_eq!(found.failures, [missing("gone.ttf"), missing("old.fon")]);
        // A report can still say where the font is that a document asks for.
        let left = folder.0.join("left.ttf");
        fonts.note_unlisted(&[left.clone(), folder.0.join("gone.ttf")]);
        let unlisted = fonts.fork().unlisted().clone();
        assert_eq!(unlisted.file("eoc-hebr"), Some(&*left));
        assert_eq!(unlisted.file("EOC-Latn"), None);
    }
}
