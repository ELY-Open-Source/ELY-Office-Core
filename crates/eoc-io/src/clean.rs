mod nested;
mod retained;
pub(crate) use retained::image_type;

use std::collections::BTreeMap;

use crate::{
    DocumentApp, Error, Input, MAX_EXPANDED_BYTES, Package, Parts, Result, odf, opc, probe,
};
use eoc_model::{ModelError, Snapshot};

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum CleanAction {
    Remove,
    Rewrite,
    Rename(String),
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct CleanChange {
    pub containers: Vec<String>,
    pub part: String,
    pub action: CleanAction,
}

pub struct MacroFreeCopy {
    target: Input,
    changes: Vec<CleanChange>,
    parts: Parts,
}

impl MacroFreeCopy {
    pub fn target(&self) -> Input {
        self.target
    }

    pub fn changes(&self) -> &[CleanChange] {
        &self.changes
    }

    pub fn encode(&self, confirmed: bool) -> Result<Vec<u8>> {
        if !confirmed {
            return Err(Error::ConfirmationRequired);
        }
        let bytes = self.parts.encode()?;
        let output = Parts::read(&bytes)?;
        let mut audit = Scan::new();
        audit.clean(&output)?;
        if !audit.changes.is_empty() {
            return Err(Error::Unrepresentable);
        }
        eprintln!(
            "stage=macro_free_copy changes={} size={}",
            self.changes.len(),
            bytes.len()
        );
        Ok(bytes)
    }
}

impl Package {
    pub fn plan_macro_free_copy(&self, snapshot: &Snapshot) -> Result<MacroFreeCopy> {
        if snapshot.version().document != self.base.version().document {
            return Err(ModelError::WrongDocument.into());
        }
        if self.loader.is_some() || snapshot.version().external < self.base.version().external {
            return Err(Error::Incomplete);
        }
        if self.input.app() == DocumentApp::Show {
            self.check_show_comment()?;
        }
        let source = if self.read_only {
            if snapshot.content_id() != self.base.content_id() {
                return Err(Error::ReadOnly);
            }
            self.parts.clone()
        } else {
            self.output(snapshot)?
        };
        let mut scan = Scan::new();
        let (target, parts) = scan.clean(&source).inspect_err(|code| {
            eprintln!("stage=macro_check depth={} code={code:?}", scan.path.len());
        })?;
        if scan.changes.is_empty() {
            return Err(Error::Unsupported);
        }
        Ok(MacroFreeCopy {
            target,
            changes: scan.changes,
            parts,
        })
    }
}

struct Scan {
    remaining: usize,
    entries: usize,
    path: Vec<String>,
    changes: Vec<CleanChange>,
}

impl Scan {
    fn new() -> Self {
        Self {
            remaining: MAX_EXPANDED_BYTES,
            entries: usize::from(u16::MAX),
            path: Vec::new(),
            changes: Vec::new(),
        }
    }

    fn clean(&mut self, source: &Parts) -> Result<(Input, Parts)> {
        if self.path.len() > 16 {
            return Err(Error::Limit);
        }
        self.entries = self
            .entries
            .checked_sub(source.entries().len())
            .ok_or(Error::Limit)?;
        for entry in source.entries() {
            self.remaining = self.remaining.checked_sub(entry.size).ok_or(Error::Limit)?;
        }
        let (info, book) = probe::inspect(source, None)?;
        let target = match info.input {
            Input::MacroEnabled(app) => Input::Document(app.default_format()),
            other => other,
        };
        if info.input.app() == DocumentApp::Show {
            source.check_show_comment()?;
        }
        let mut out = source.clone();
        let start = self.changes.len();
        let active = if book.is_some() {
            opc::clean::clean(&mut out)?
        } else {
            odf::clean::clean(&mut out)?;
            odf::has_macros(source)?
        };
        let sanitized = out.clone();
        let mut renames = BTreeMap::new();
        for (name, media) in retained::check(&mut out)? {
            let embedded = Parts::read(out.bytes(&name)?)?;
            let start = self.changes.len();
            self.path.push(name.clone());
            let (kind, changed) = self.clean(&embedded)?;
            self.path.pop();
            if self.changes.len() > start {
                out.set_bytes(&name, changed.encode()?)?;
            }
            let new = nested::retarget(&mut out, &name, &media, kind)?;
            if new != name {
                renames.insert(name, new);
            }
        }
        if book.is_some() {
            nested::remove_macro_defaults(&mut out)?;
        }
        let (package, document) = Package::decode(out.clone(), None)?;
        if package.input() != target || document.is_read_only() {
            return Err(Error::Unrepresentable);
        }
        if target.app() == DocumentApp::Show {
            package.check_show_comment()?;
        }
        if out.comment() != source.comment() {
            return Err(Error::Unrepresentable);
        }
        for name in source.names() {
            let action = if let Some(new) = renames.remove(name) {
                CleanAction::Rename(new)
            } else if !out.contains(name) {
                CleanAction::Remove
            } else if !out.unchanged(source, name) && source.bytes(name)? != out.bytes(name)? {
                CleanAction::Rewrite
            } else {
                continue;
            };
            self.changes.push(CleanChange {
                containers: self.path.clone(),
                part: name.to_owned(),
                action,
            });
        }
        if info.read_only
            && !active
            && self.changes[start..].iter().all(|change| {
                change.containers == self.path
                    && match book {
                        Some(_) => {
                            !out.contains(&change.part) || out.unchanged(&sanitized, &change.part)
                        }
                        None => {
                            change.part.ends_with(odf::INDEX)
                                || change
                                    .part
                                    .rsplit('/')
                                    .next()
                                    .is_some_and(|n| n.contains("signatures"))
                        }
                    }
            })
        {
            self.changes.truncate(start);
            return Ok((info.input, source.clone()));
        }
        Ok((target, out))
    }
}
