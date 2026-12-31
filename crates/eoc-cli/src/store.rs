use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::cancel::Cancel;
use crate::error::{Code, Failure, Result};

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub struct Output {
    pub path: PathBuf,
    pub bytes: Vec<u8>,
}

/// Removes its file unless the caller has published it.
struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(&self.0) {
            eprintln!("stage=output_cleanup code={:?}", error.kind());
        }
    }
}

fn name(path: &Path) -> Result<String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| Failure::argument("InvalidOutputName"))
}

fn blocked(path: &Path, error: std::io::Error) -> Failure {
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    if error.kind() == std::io::ErrorKind::AlreadyExists {
        return Failure::new(Code::Conflict, "OutputExists").with("file", file);
    }
    Failure::from(error).with("file", file)
}

fn stage(output: &Output, index: usize) -> Result<Temporary> {
    let directory = match output.path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let mark = format!(".eoc-{}-{index}.tmp", std::process::id());
    let path = directory.join(name(&output.path)? + &mark);
    let mut file = File::create_new(&path).map_err(|error| blocked(&output.path, error))?;
    let temporary = Temporary(path);
    file.write_all(&output.bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| blocked(&output.path, error))?;
    drop(file);
    let stored = fs::read(&temporary.0).map_err(|error| blocked(&output.path, error))?;
    if stored != output.bytes {
        return Err(Failure::new(Code::IoError, "WriteMismatch"));
    }
    Ok(temporary)
}

/// Publish every file under a new name, or none of them. Existing files are never replaced.
///
/// Cancellation is honoured until the first name is taken, and the result is final from there.
pub fn publish(outputs: &[Output], cancel: &Cancel) -> Result<()> {
    for (index, output) in outputs.iter().enumerate() {
        name(&output.path)?;
        if outputs[..index].iter().any(|o| o.path == output.path) {
            return Err(Failure::argument("DuplicateOutput").with("file", name(&output.path)?));
        }
        match fs::symlink_metadata(&output.path) {
            Ok(_) => {
                return Err(blocked(
                    &output.path,
                    std::io::ErrorKind::AlreadyExists.into(),
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(blocked(&output.path, error)),
        }
    }
    let mut staged = Vec::new();
    for (index, output) in outputs.iter().enumerate() {
        cancel.check()?;
        staged.push(stage(output, index)?);
    }
    cancel.check()?;
    for (index, (output, temporary)) in outputs.iter().zip(&staged).enumerate() {
        // A hard link takes the name only if it is still free, with the content already complete.
        if let Err(error) = fs::hard_link(&temporary.0, &output.path) {
            let failure = blocked(&output.path, error);
            let mut left = Vec::new();
            for published in &outputs[..index] {
                if fs::remove_file(&published.path).is_err() {
                    left.push(name(&published.path)?);
                }
            }
            if left.is_empty() {
                return Err(failure);
            }
            return Err(Failure::new(Code::CommitUnknown, failure.reason).with("files", left));
        }
    }
    Ok(())
}

pub fn describe(output: &Output) -> Value {
    json!({
        "file": output.path.file_name().unwrap_or_default().to_string_lossy(),
        "size": output.bytes.len(),
        "sha256": sha256(&output.bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    fn directory(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("eoc-store-{}-{name}", std::process::id()));
        fs::create_dir(&path).unwrap();
        path
    }

    fn files(path: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn output(directory: &Path, name: &str) -> Output {
        Output {
            path: directory.join(name),
            bytes: name.as_bytes().to_vec(),
        }
    }

    #[test]
    fn all_files_appear_together_and_existing_ones_are_kept() {
        let path = directory("all");
        let first = [output(&path, "a"), output(&path, "形式")];
        publish(&first, &Cancel::default()).unwrap();
        assert_eq!(files(&path), ["a", "形式"]);
        let second = [output(&path, "b"), output(&path, "a")];
        let error = publish(&second, &Cancel::default()).unwrap_err();
        assert_eq!(
            (error.code, error.reason.as_str()),
            (Code::Conflict, "OutputExists")
        );
        assert_eq!(files(&path), ["a", "形式"]);
        assert_eq!(fs::read(path.join("a")).unwrap(), b"a");
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn a_failure_while_staging_removes_the_earlier_files() {
        let path = directory("stage");
        let outputs = [output(&path, "a"), output(&path.join("missing"), "b")];
        let error = publish(&outputs, &Cancel::default()).unwrap_err();
        assert_eq!(
            (error.code, error.reason.as_str()),
            (Code::IoError, "NotFound")
        );
        assert!(files(&path).is_empty());
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn cancelling_before_publication_leaves_nothing() {
        let path = directory("cancel");
        let cancel = Cancel::default();
        cancel.flag().store(true, Ordering::Release);
        let error = publish(&[output(&path, "a")], &cancel).unwrap_err();
        assert_eq!(error.code, Code::Cancelled);
        assert!(files(&path).is_empty());
        fs::remove_dir_all(path).unwrap();
    }
}
