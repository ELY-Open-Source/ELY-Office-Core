//! Where the fonts of the system are.
use std::path::PathBuf;

use super::LayoutError;

/// Files or folders of the system's fonts.
pub(super) struct Installed {
    pub roots: Vec<PathBuf>,
    /// Whether a root may be missing without a report.
    pub optional: bool,
    pub failures: Vec<(PathBuf, LayoutError)>,
    /// Font files beside the listed ones, which the system offers to no program.
    pub unlisted: Vec<PathBuf>,
    /// Names that the system replaces, each with the name it takes instead.
    pub substitutes: Vec<(String, String)>,
}

/// Windows offers the files that its registry lists, for everybody and for the user alone.
/// Other files in the fonts folder are leftovers, which Office does not use either.
#[cfg(windows)]
pub(super) fn installed() -> Installed {
    use super::scan::font_file;
    use std::collections::BTreeSet;
    use std::io::{Error, ErrorKind};
    use windows_registry::{CURRENT_USER, LOCAL_MACHINE};

    const LIST: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts";
    const SUBSTITUTES: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\FontSubstitutes";
    let mut result = Installed {
        roots: Vec::new(),
        optional: false,
        failures: Vec::new(),
        unlisted: Vec::new(),
        substitutes: Vec::new(),
    };
    let Some(windows) = std::env::var_os("SystemRoot") else {
        let missing = LayoutError::Io(ErrorKind::NotFound);
        result.failures.push((PathBuf::from("Fonts"), missing));
        return result;
    };
    let folder = PathBuf::from(windows).join("Fonts");
    for (hive, own) in [(LOCAL_MACHINE, false), (CURRENT_USER, true)] {
        let listed = hive.open(LIST).and_then(|key| {
            let files = key.values()?;
            Ok(files
                .map(|(name, file)| (name, String::try_from(file)))
                .collect::<Vec<_>>())
        });
        match listed {
            Ok(listed) => {
                for (name, file) in listed {
                    match file {
                        // Bitmap fonts have no outlines. A full path replaces the folder.
                        Ok(file) if file.to_ascii_lowercase().ends_with(".fon") => {}
                        Ok(file) => result.roots.push(folder.join(file)),
                        Err(_) => result
                            .failures
                            .push((folder.join(name), LayoutError::InvalidFont)),
                    }
                }
            }
            Err(error) => {
                // The low half of the code is the system's own error number.
                let kind = Error::from_raw_os_error(error.code().0 & 0xffff).kind();
                // A user without fonts of their own may have no list.
                if !(own && kind == ErrorKind::NotFound) {
                    result
                        .failures
                        .push((folder.clone(), LayoutError::Io(kind)));
                }
            }
        }
    }
    let low = |path: &PathBuf| path.to_string_lossy().to_lowercase();
    let listed: BTreeSet<_> = result.roots.iter().map(low).collect();
    match std::fs::read_dir(&folder) {
        Ok(entries) => {
            for entry in entries {
                match entry {
                    Ok(entry) => result.unlisted.push(entry.path()),
                    Err(error) => result.failures.push((folder.clone(), error.into())),
                }
            }
        }
        Err(error) => result.failures.push((folder.clone(), error.into())),
    }
    result
        .unlisted
        .retain(|path| font_file(path) && !listed.contains(&low(path)));
    match LOCAL_MACHINE.open(SUBSTITUTES).and_then(|key| {
        let names = key.values()?;
        Ok(names.collect::<Vec<_>>())
    }) {
        // Names with a number hold for one character set only.
        Ok(names) => result.substitutes.extend(
            names
                .into_iter()
                .filter(|(name, _)| !name.contains(','))
                .filter_map(|(name, other)| Some((name, String::try_from(other).ok()?))),
        ),
        Err(error) => {
            let kind = Error::from_raw_os_error(error.code().0 & 0xffff).kind();
            result
                .failures
                .push((PathBuf::from("FontSubstitutes"), LayoutError::Io(kind)));
        }
    }
    result
}

#[cfg(not(windows))]
pub(super) fn installed() -> Installed {
    Installed {
        roots: folders(),
        optional: true,
        failures: Vec::new(),
        unlisted: Vec::new(),
        substitutes: Vec::new(),
    }
}

#[cfg(target_os = "macos")]
fn folders() -> Vec<PathBuf> {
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
fn folders() -> Vec<PathBuf> {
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
