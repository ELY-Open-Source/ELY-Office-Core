mod cells;
pub(crate) use cells::same_formula;
mod inspect;
mod looks;
mod pivots;
mod range;
pub use range::{
    DocumentContent, DocumentDependency, DocumentDependencyKind, DocumentOmission, DocumentPart,
    DocumentRange, DocumentRangeOptions, DocumentSelection, NotePages, SectionPages,
    SheetDependency, SheetDependencyKind, SheetOmission, SheetRange, SheetRangeOptions,
    SlideDependency, SlideDependencyKind, SlideOmission, SlideRange, SlideRangeOptions, SplitCell,
};
pub(crate) mod presentation;
mod settings;
pub(crate) use settings::write_settings;
pub(crate) mod sheets;
mod show;
pub(crate) use show::expressible;
pub use show::{ShowConflict, ShowConflictKind};
mod text;
mod widths;

use std::collections::BTreeSet;
use std::ops::Range;

use eoc_model::{DiagnosticKind, FormatProperty, Location, Model, ObjectId, Snapshot};

use crate::{DocumentApp, Error, FileFormat, Input, Package, Parts, Result, held, odf, sheet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConversionEffect {
    Rewrite,
    Discard,
    Flatten,
    LoseEditability,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConversionSubject {
    Format,
    Part(String),
    Markup {
        part: String,
        bytes: Range<usize>,
        name: String,
    },
    Diagnostic(Location),
    Theme,
    ContentControl {
        object: ObjectId,
        bytes: Range<usize>,
    },
    ManualBreak {
        object: ObjectId,
        byte: usize,
    },
    SheetVisibility(ObjectId),
    /// Of a table and its cells. The columns keep their present widths.
    PreferredWidths(ObjectId),
    PivotCache(eoc_model::CellAddress),
    /// Fill, borders or alignment without an equal in the target format.
    CellLook(eoc_model::CellRange),
    /// A printed header or footer of this worksheet.
    SheetBanners(ObjectId),
    /// The effect into this slide. Its duration and advance rules are kept.
    Transition(eoc_model::SlideId),
    /// A text property that the target format does not hold, in one object or, without an object,
    /// in styles, masters, layouts and defaults.
    TextProperty {
        object: Option<ObjectId>,
        property: FormatProperty,
    },
    CalculationSetting(&'static str),
    Recalculation,
    /// The title that an application gives a chart with several series.
    AutomaticTitle(ObjectId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversionDifference {
    pub subject: ConversionSubject,
    pub effect: ConversionEffect,
}

pub(crate) use eoc_model::SheetVisibility as Visibility;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Sheet {
    pub name: String,
    pub visibility: Visibility,
}

pub struct Conversion<'a> {
    source: &'a Package,
    snapshot: Snapshot,
    materialized: Option<Snapshot>,
    target: FileFormat,
    sheets: Vec<Sheet>,
    differences: Vec<ConversionDifference>,
}

impl Package {
    pub fn plan_conversion(
        &self,
        snapshot: &Snapshot,
        target: FileFormat,
    ) -> Result<Conversion<'_>> {
        self.check_output(snapshot)?;
        if self.protection.as_ref().is_some_and(|p| !p.allows(target)) {
            return Err(Error::ProtectionRequired);
        }
        if target.app() != self.input.app()
            || matches!(self.input, Input::Document(source) | Input::Template(source) if source == target)
        {
            return Err(Error::Unsupported);
        }
        let model = snapshot.model();
        if target.app() == DocumentApp::Table {
            // An empty reply list does not turn a threaded comment into a note.
            for (id, _) in model.comments() {
                if model.cell_note_visible(id)?.is_none() {
                    return Err(Error::Unrepresentable);
                }
            }
        }
        let mut differences = vec![ConversionDifference {
            subject: ConversionSubject::Format,
            effect: ConversionEffect::Rewrite,
        }];
        let mut lost = BTreeSet::new();
        for item in model.unread() {
            lost.insert((&*item.part, item.bytes.start, item.bytes.end));
            differences.push(ConversionDifference {
                subject: ConversionSubject::Diagnostic(item.location()),
                effect: ConversionEffect::Discard,
            });
        }
        for issue in model.diagnostics() {
            let effect = match issue.kind {
                DiagnosticKind::UnsupportedObject
                    if matches!(&issue.location, Location::Source { part, bytes, .. }
                        if lost.contains(&(&**part, bytes.start, bytes.end))) =>
                {
                    continue;
                }
                DiagnosticKind::UnsupportedObject => ConversionEffect::LoseEditability,
                DiagnosticKind::BrokenLink
                | DiagnosticKind::ExternalReference
                | DiagnosticKind::InvalidAction => ConversionEffect::Discard,
                DiagnosticKind::MissingGlyph | DiagnosticKind::MissingFont => continue,
                _ => return Err(Error::ReadOnly),
            };
            differences.push(ConversionDifference {
                subject: ConversionSubject::Diagnostic(issue.location.clone()),
                effect,
            });
        }
        inspect::check(self, &mut differences, matches!(target, FileFormat::Ods(_)))?;
        for path in self.pasted_parts(model)? {
            differences.push(ConversionDifference {
                subject: ConversionSubject::Part(path),
                effect: ConversionEffect::Discard,
            });
        }
        if matches!(target, FileFormat::Odt(_)) {
            if model.theme().is_some() {
                differences.push(ConversionDifference {
                    subject: ConversionSubject::Theme,
                    effect: ConversionEffect::Flatten,
                });
            }
            for &id in model.order() {
                if !matches!(model.object(id)?, eoc_model::Object::Paragraph(_)) {
                    continue;
                }
                let props = model.paragraph_properties(id)?;
                for control in &props.controls {
                    if control.lock_content || control.lock_control {
                        return Err(Error::ReadOnly);
                    }
                    differences.push(ConversionDifference {
                        subject: ConversionSubject::ContentControl {
                            object: id,
                            bytes: control.bytes.clone(),
                        },
                        effect: ConversionEffect::LoseEditability,
                    });
                }
                for &(at, _) in &props.breaks {
                    differences.push(ConversionDifference {
                        subject: ConversionSubject::ManualBreak {
                            object: id,
                            byte: at,
                        },
                        effect: ConversionEffect::Flatten,
                    });
                }
            }
        }
        let mut stale = if target.app() == DocumentApp::Table
            && self.imported.is_none()
            && snapshot.content_id() != self.base.content_id()
        {
            eoc_table::calculation::stale_caches(self.base.model(), snapshot)?
        } else {
            Default::default()
        };
        if matches!(target, FileFormat::Ods(_)) {
            stale.extend(
                snapshot
                    .pending_formulas()
                    .chain(model.stale_formula_cells())
                    .filter(|at| snapshot.confirmed_result(*at).is_none())
                    .filter(|at| model.formula_cache(*at).is_some()),
            );
            stale.extend(snapshot.calculated_cells().filter_map(|(at, _)| {
                (snapshot.confirmed_result(at).is_none() && model.formula_cache(at).is_some())
                    .then_some(at)
            }));
            if snapshot.pending_formulas().next().is_some() {
                settings::stale_members(snapshot, &mut stale)?;
            }
        }
        let materialized = if self.input == Input::Import(crate::ImportFormat::Ppt) {
            presentation::imported(
                snapshot,
                matches!(target, FileFormat::Odp(_)),
                &mut differences,
            )?
        } else if self.has_external_updates(snapshot)?
            || snapshot.calculated_cells().next().is_some()
            || snapshot.recalculate_on_load().is_some()
            || snapshot.pending_formulas().next().is_some()
            || !stale.is_empty()
        {
            let mut parts = self.output_for(snapshot, Some(target))?;
            if matches!(target, FileFormat::Ods(_))
                && !stale.is_empty()
                && matches!(
                    self.input,
                    Input::Document(FileFormat::Xlsx(_)) | Input::Template(FileFormat::Xlsx(_))
                )
            {
                settings::clear_stale(model, &mut parts, std::mem::take(&mut stale))?;
            }
            let ods_to_xlsx = matches!(target, FileFormat::Xlsx(_))
                && matches!(
                    self.input,
                    Input::Document(FileFormat::Ods(_)) | Input::Template(FileFormat::Ods(_))
                );
            let mut defer = |model: &mut Model| settings::defer_xlsx(snapshot, &stale, model);
            let (_, document) =
                Package::decode_with(parts, None, None, ods_to_xlsx.then_some(&mut defer))?;
            if ods_to_xlsx {
                pivots::restore(model, &document)?;
            }
            Some(document.snapshot()?)
        } else if target.app() == DocumentApp::Show {
            self.materialize_media(snapshot)?
        } else {
            None
        };
        let materialized = if matches!(target, FileFormat::Odp(_)) {
            show::chart_titles(model, &mut differences)?;
            show::without_foreign_transitions(snapshot, materialized, &mut differences)?
        } else if matches!(target, FileFormat::Odt(_)) {
            widths::settle(snapshot, materialized, &mut differences)?
        } else {
            materialized
        };
        let materialized = if target.app() == DocumentApp::Table {
            looks::plan(snapshot, materialized, target, &mut differences)?
        } else {
            materialized
        };
        let materialized = formats(snapshot, materialized, target, &mut differences)?;
        let mut sheets = Vec::new();
        if target.app() == DocumentApp::Table {
            let output = materialized.as_ref().unwrap_or(snapshot).model();
            settings::plan(output, target, &mut differences)?;
            cells::check_groups(output, matches!(target, FileFormat::Ods(_)))?;
            if let Some(saved) = &materialized {
                cells::verify_notes(model, saved.model())?;
            }
            sheets = sheets::read(self, model)?;
            if sheets.len() != model.order().len() {
                return Err(Error::Unrepresentable);
            }
            if matches!(target, FileFormat::Ods(_)) {
                for (tab, &id) in sheets.iter_mut().zip(model.order()) {
                    let eoc_model::Object::Table(table) = model.object(id)? else {
                        return Err(Error::Unrepresentable);
                    };
                    if !table.structured_tables().is_empty()
                        || !table.annotations().sparklines.is_empty()
                        || table.filters().iter().any(|f| f.table_id.is_some())
                    {
                        return Err(Error::Unrepresentable);
                    }
                    for pivot in table.pivots().iter().filter(|p| p.cache.available()) {
                        differences.push(ConversionDifference {
                            subject: ConversionSubject::PivotCache(pivot.layout.anchor),
                            effect: ConversionEffect::Discard,
                        });
                    }
                    if tab.visibility == Visibility::VeryHidden {
                        differences.push(ConversionDifference {
                            subject: ConversionSubject::SheetVisibility(id),
                            effect: ConversionEffect::Flatten,
                        });
                        tab.visibility = Visibility::Hidden;
                    }
                }
            }
        }
        Ok(Conversion {
            source: self,
            snapshot: snapshot.clone(),
            materialized,
            target,
            sheets,
            differences,
        })
    }
}

impl Conversion<'_> {
    pub fn target(&self) -> FileFormat {
        self.target
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn differences(&self) -> &[ConversionDifference] {
        &self.differences
    }

    pub fn requires_confirmation(&self) -> bool {
        self.differences
            .iter()
            .any(|change| change.subject != ConversionSubject::Format)
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        if self.requires_confirmation() {
            eprintln!(
                "stage=conversion_denied revision={} target={:?} differences={} code=ConfirmationRequired",
                self.snapshot.version().revision,
                self.target,
                self.differences.len()
            );
            return Err(Error::ConfirmationRequired);
        }
        self.encode_confirmed()
    }

    pub fn encode_confirmed(&self) -> Result<Vec<u8>> {
        self.build()
            .and_then(|out| {
                let bytes = out.encode()?;
                self.verify(&bytes)?;
                crate::encryption::protect(self.source.protection.as_deref(), bytes)
            })
            .inspect_err(|code| {
                eprintln!(
                    "stage=convert revision={} target={:?} differences={} code={code:?}",
                    self.snapshot.version().revision,
                    self.target,
                    self.differences.len()
                )
            })
    }

    fn model(&self) -> &Model {
        self.materialized.as_ref().unwrap_or(&self.snapshot).model()
    }

    fn build(&self) -> Result<Parts> {
        use FileFormat::*;
        let model = self.model();
        let mut out = match self.target {
            Docx(_) | Odt(_) => text::build(model, self.target)?,
            Pptx(_) | Odp(_) => presentation::build(
                self.materialized.as_ref().unwrap_or(&self.snapshot),
                self.target,
            )?,
            Xlsx(class) => sheet::convert::build(model, class, &self.sheets)?,
            Ods(version) => odf::sheet::convert::build(model, version, &self.sheets)?,
        };
        out.set_comment(self.source.parts.comment().to_vec())?;
        if self.target.app() == DocumentApp::Show {
            self.source.write_show_comment(model, &mut out)?;
        }
        Ok(out)
    }

    fn verify(&self, bytes: &[u8]) -> Result<()> {
        let (package, document) = Package::open(bytes)?;
        if package.input() != Input::Document(self.target) || document.is_read_only() {
            return Err(Error::InvalidPackage);
        }
        let current = document.snapshot()?;
        let model = current.model();
        if self.target.app() == DocumentApp::Doc && !same_objects(self.model(), model)? {
            return Err(Error::Unrepresentable);
        }
        match self.target.app() {
            DocumentApp::Doc => crate::review::verify(self.model(), model),
            DocumentApp::Table => {
                settings::verify(self.model(), model, self.target)?;
                cells::verify(self.model(), model, &package)?;
                if sheets::read(&package, model)? != self.sheets {
                    return Err(Error::Unrepresentable);
                }
                Ok(())
            }
            DocumentApp::Show => {
                presentation::verify(
                    self.model(),
                    model,
                    matches!(self.target, FileFormat::Odp(_)),
                )?;
                package.check_show_comment()
            }
        }
    }
}

/// Text that the target holds. The differences name objects of the source.
fn formats(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    target: FileFormat,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    if held::missing(target).is_empty() {
        return Ok(materialized);
    }
    let base = materialized.as_ref().unwrap_or(source);
    let Some((output, losses)) = held::project(base, target)? else {
        return Ok(materialized);
    };
    let origins: std::collections::BTreeMap<_, _> = base
        .model()
        .order()
        .iter()
        .copied()
        .zip(source.model().order().iter().copied())
        .collect();
    differences.extend(
        losses
            .into_iter()
            .map(|(object, property)| ConversionDifference {
                subject: ConversionSubject::TextProperty {
                    object: object.map(|id| origins.get(&id).copied().unwrap_or(id)),
                    property,
                },
                effect: match property {
                    FormatProperty::Baseline => ConversionEffect::Flatten,
                    _ => ConversionEffect::Discard,
                },
            }),
    );
    Ok(Some(output))
}

fn same_objects(before: &Model, after: &Model) -> Result<bool> {
    if before.order().len() != after.order().len() || before.slides().len() != after.slides().len()
    {
        return Ok(false);
    }
    let mut pages = std::collections::BTreeMap::new();
    for (&left, &right) in before.slides().iter().zip(after.slides()) {
        if before.slide_settings(left)? != after.slide_settings(right)? {
            return Ok(false);
        }
        pages.insert(left, right);
    }
    for (&left, &right) in before.order().iter().zip(after.order()) {
        if before.object(left)? != after.object(right)?
            || (matches!(before.object(left)?, eoc_model::Object::Paragraph(_))
                && !crate::same_references(
                    &before.paragraph_properties(left)?.references,
                    &after.paragraph_properties(right)?.references,
                ))
            || (before.picture_layout(left)?.is_some()
                && before.picture_layout(left)? != after.picture_layout(right)?)
            || before
                .slide_of(left)?
                .and_then(|id| pages.get(&id).copied())
                != after.slide_of(right)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}
