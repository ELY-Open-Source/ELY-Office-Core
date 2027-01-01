mod cells;
mod decorations;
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

use eoc_model::{
    CommentTarget, DiagnosticKind, FormatProperty, Impact, Location, Model, ObjectId, Snapshot,
};

use crate::{
    Conformance, DocumentApp, Error, FileFormat, Input, Package, Parts, Result, held, odf, sheet,
};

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
    /// The small chart in this cell. Its source cells are kept.
    Sparkline(eoc_model::CellAddress),
    /// Excel does not show this note in a strict workbook. Its text stays in the file.
    Note(eoc_model::CellAddress),
    /// Fill, borders or alignment without an equal in the target format.
    CellLook(eoc_model::CellRange),
    /// A printed header or footer of this worksheet.
    SheetBanners(ObjectId),
    /// The effect into this slide. Its duration and advance rules are kept.
    Transition(eoc_model::SlideId),
    /// A text property or fill that the target format does not hold, in one object or, without one,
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
    /// The package whose drawings move to another class of the same format, and which of them can.
    drawings: Option<(Parts, sheet::drawings::Carried)>,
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
        if target == FileFormat::Xlsx(Conformance::Strict) {
            let cells = model.comments().filter_map(|(_, note)| match note.target {
                CommentTarget::Cell(cell) => Some(cell),
                _ => None,
            });
            differences.extend(cells.map(|cell| ConversionDifference {
                subject: ConversionSubject::Note(cell),
                effect: ConversionEffect::Discard,
            }));
        }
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
                // An import lists the same markup among its own losses.
                DiagnosticKind::UnknownLayoutOption
                    if target.app() == DocumentApp::Doc && self.imported.is_some() =>
                {
                    continue;
                }
                DiagnosticKind::UnknownLayoutOption if target.app() == DocumentApp::Doc => {
                    ConversionEffect::Discard
                }
                _ if issue.impact == Impact::PaintIncomplete => ConversionEffect::Discard,
                DiagnosticKind::MissingGlyph | DiagnosticKind::MissingFont => continue,
                _ => return Err(Error::ReadOnly),
            };
            differences.push(ConversionDifference {
                subject: ConversionSubject::Diagnostic(issue.location.clone()),
                effect,
            });
        }
        // Another class of the same format takes the drawings along.
        let drawings = if let FileFormat::Xlsx(class) = target
            && matches!(
                self.input,
                Input::Document(FileFormat::Xlsx(_)) | Input::Template(FileFormat::Xlsx(_))
            ) {
            let source = if snapshot.content_id() == self.base.content_id() {
                self.parts.clone()
            } else {
                self.output(snapshot)?
            };
            let carried = sheet::drawings::carried(&source, class)?;
            Some((source, carried))
        } else {
            None
        };
        let taken = drawings.as_ref().map(|(_, carried)| carried);
        inspect::check(
            self,
            &mut differences,
            matches!(target, FileFormat::Ods(_)),
            taken,
        )?;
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
            for id in model.walk() {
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
            let materialized = text::settle(snapshot, materialized, target)?;
            let materialized = widths::settle(snapshot, materialized, &mut differences)?;
            decorations::settle(snapshot, materialized, &mut differences)?
        } else if target.app() == DocumentApp::Doc {
            text::settle(snapshot, materialized, target)?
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
            drawings,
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
            Xlsx(class) => {
                sheet::convert::build(model, class, &self.sheets, self.drawings.is_some())?
            }
            Ods(version) => odf::sheet::convert::build(model, version, &self.sheets)?,
        };
        if let (Xlsx(class), Some((source, carried))) = (self.target, &self.drawings) {
            sheet::drawings::carry(source, carried, class, &mut out)?;
        }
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
        match self.target.app() {
            DocumentApp::Doc => verify_document(self.model(), model),
            DocumentApp::Table => {
                settings::verify(self.model(), model, self.target)?;
                cells::verify(self.model(), model, &package)?;
                if let Some((_, carried)) = &self.drawings {
                    sheet::drawings::verify(self.model(), model, carried)?;
                }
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
    // A block in a cell that the source does not know stands for the table around it.
    let origin = |mut id| {
        if source.model().object(id).is_ok() {
            return id;
        }
        while let Some(cell) = base.model().cell_of(id) {
            id = cell.table;
        }
        origins.get(&id).copied().unwrap_or(id)
    };
    differences.extend(
        losses
            .into_iter()
            .map(|(object, property)| ConversionDifference {
                subject: ConversionSubject::TextProperty {
                    object: object.map(origin),
                    property,
                },
                effect: match property {
                    FormatProperty::Baseline | FormatProperty::MixedFill => {
                        ConversionEffect::Flatten
                    }
                    _ => ConversionEffect::Discard,
                },
            }),
    );
    Ok(Some(output))
}

/// Whether a new text document holds the same blocks, comments and tracked changes.
fn verify_document(before: &Model, after: &Model) -> Result<()> {
    use eoc_model::Object;
    if !before.slides().is_empty() || !after.slides().is_empty() {
        return Err(Error::Unrepresentable);
    }
    let pairs = crate::blocks::pairs(before, after)?;
    for &(left, right) in &pairs {
        let same = match (before.object(left)?, after.object(right)?) {
            (Object::Table(_), Object::Table(_)) => true,
            (Object::Paragraph(old), Object::Paragraph(new)) => {
                old == new
                    && crate::same_references(
                        &before.paragraph_properties(left)?.references,
                        &after.paragraph_properties(right)?.references,
                    )
            }
            (old, new) => old == new,
        };
        let placed = before.picture_layout(left)?;
        if !same || placed.is_some() && placed != after.picture_layout(right)? {
            return Err(Error::Unrepresentable);
        }
    }
    crate::review::verify(before, after, &pairs)
}
