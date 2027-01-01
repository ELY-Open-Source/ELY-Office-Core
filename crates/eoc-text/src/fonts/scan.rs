use std::collections::BTreeSet;
use std::convert::Infallible;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use eoc_model::parallel;
use eoc_model::tasks::{self, SpreadError};

use super::{Discovery, Fonts, LayoutError, Parsed};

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

fn font_file(path: &Path) -> bool {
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

    pub fn discover_system(&mut self) -> Discovery {
        self.scan(system_dirs(), true)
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

#[cfg(windows)]
fn system_dirs() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(dir) = std::env::var_os("SystemRoot") {
        paths.push(PathBuf::from(dir).join("Fonts"))
    }
    for name in ["LOCALAPPDATA", "APPDATA"] {
        if let Some(dir) = std::env::var_os(name) {
            paths.push(PathBuf::from(dir).join(r"Microsoft\Windows\Fonts"))
        }
    }
    paths
}

#[cfg(target_os = "macos")]
fn system_dirs() -> Vec<PathBuf> {
    let mut paths = vec![
        PathBuf::from("/Library/Fonts"),
        PathBuf::from("/System/Library/Fonts"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        paths.push(PathBuf::from(home).join("Library/Fonts"))
    }
    paths
}

#[cfg(not(any(windows, target_os = "macos")))]
fn system_dirs() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(value) = std::env::var_os("XDG_DATA_DIRS").filter(|s| !s.is_empty()) {
        paths.extend(
            std::env::split_paths(&value)
                .filter(|p| p.is_absolute())
                .map(|p| p.join("fonts")),
        );
    } else {
        paths.extend([
            PathBuf::from("/usr/local/share/fonts"),
            PathBuf::from("/usr/share/fonts"),
        ]);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(path) = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        paths.push(path.join("fonts"));
    } else if let Some(home) = &home {
        paths.push(home.join(".local/share/fonts"));
    }
    if let Some(home) = home {
        paths.push(home.join(".fonts"))
    }
    paths
}
