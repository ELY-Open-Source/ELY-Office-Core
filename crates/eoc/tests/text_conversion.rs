//! Conversions of text documents that Word wrote. Nothing refuses a whole file, and each loss is named.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use eoc::{ConversionSubject, FileFormat, OdfVersion, Session};

fn files(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, found);
        } else if path.extension().is_some_and(|end| end == "docx") {
            found.push(path);
        }
    }
}

fn name(subject: &ConversionSubject) -> String {
    match subject {
        ConversionSubject::Layout { setting, .. } => (*setting).to_owned(),
        ConversionSubject::TextProperty { property, .. } => format!("{property:?}"),
        other => {
            let text = format!("{other:?}");
            let end = text.find([' ', '(', '{']).unwrap_or(text.len());
            text[..end].to_owned()
        }
    }
}

/// Prints one line for each file and how many files each loss and each refusal concerns.
#[test]
#[ignore = "counts the files below EOC_CONVERT_FILES and writes them to EOC_CONVERT_OUTPUT"]
fn count_conversions_to_odt() {
    let root = PathBuf::from(std::env::var_os("EOC_CONVERT_FILES").unwrap());
    let output = std::env::var_os("EOC_CONVERT_OUTPUT").map(PathBuf::from);
    let mut found = Vec::new();
    files(&root, &mut found);
    found.sort();
    let mut results: BTreeMap<String, usize> = BTreeMap::new();
    let mut losses: BTreeMap<String, usize> = BTreeMap::new();
    for path in &found {
        let label = path.strip_prefix(&root).unwrap().display().to_string();
        let mut session = Session::default();
        let id = session.open_bytes(&std::fs::read(path).unwrap()).unwrap();
        let snapshot = session.document(id).unwrap().snapshot().unwrap();
        let plan = session.plan_conversion(&snapshot, FileFormat::Odt(OdfVersion::default()));
        let (result, mut names) = match plan {
            Err(error) => (format!("plan {error:?}"), Vec::new()),
            Ok(plan) => {
                let names = plan
                    .differences()
                    .iter()
                    .map(|d| name(&d.subject))
                    .collect();
                match plan.encode_confirmed() {
                    Err(error) => (format!("write {error:?}"), names),
                    Ok(bytes) => {
                        if let Some(folder) = &output {
                            let flat = label.replace(['/', '\\'], "-").replace(".docx", ".odt");
                            std::fs::create_dir_all(folder).unwrap();
                            std::fs::write(folder.join(flat), bytes).unwrap();
                        }
                        ("converted".into(), names)
                    }
                }
            }
        };
        names.sort();
        names.dedup();
        println!("FILE {label}: {result} [{}]", names.join(" "));
        *results.entry(result).or_default() += 1;
        for name in names {
            *losses.entry(name).or_default() += 1;
        }
    }
    println!("COUNT {} files {results:?}", found.len());
    let mut sorted: Vec<_> = losses.into_iter().collect();
    sorted.sort_by_key(|(name, count)| (std::cmp::Reverse(*count), name.clone()));
    for (name, count) in sorted {
        println!("LOSS {count} {name}");
    }
}
