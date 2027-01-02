mod breaks;
mod cells;
mod decorations;
mod defaults;
mod flows;
mod fonts;
pub(crate) use cells::same_formula;
mod charts;
mod inspect;
mod looks;
mod marks;
mod pivots;
mod range;
pub use range::{
    DocumentContent, DocumentDependency, DocumentDependencyKind, DocumentOmission, DocumentPart,
    DocumentRange, DocumentRangeOptions, DocumentSelection, NotePages, SectionPages,
    SheetDependency, SheetDependencyKind, SheetOmission, SheetRange, SheetRangeOptions,
    SlideDependency, SlideDependencyKind, SlideOmission, SlideRange, SlideRangeOptions, SplitCell,
};
pub(crate) mod presentation;
mod references;
mod sections;
mod settings;
pub(crate) use settings::write_settings;
pub(crate) mod sheets;
mod show;
mod slides;
mod tables;
pub(crate) use show::expressible;
pub use show::{ShowConflict, ShowConflictKind};
mod text;
mod widths;

use std::collections::BTreeSet;
use std::ops::Range;

use eoc_model::{
    CellAddress, CommentTarget, DiagnosticKind, FormatProperty, Location, Model, ObjectId, Snapshot,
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
    /// What a protected worksheet allows besides typing.
    SheetPermissions(ObjectId),
    /// Of a table and its cells. The columns keep their present widths.
    PreferredWidths(ObjectId),
    PivotCache(eoc_model::CellAddress),
    /// The small chart in this cell. Its source cells are kept.
    Sparkline(eoc_model::CellAddress),
    /// Excel hides this note in a strict workbook until the pointer is over its cell.
    Note(eoc_model::CellAddress),
    /// Half of a character that takes two UTF-16 units, in the text or the result of this cell.
    HalfCharacter(eoc_model::CellAddress),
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
    /// A setting of a paragraph, list or section that the target format does not hold, in one
    /// paragraph or, without one, in styles.
    Layout {
        object: Option<ObjectId>,
        setting: &'static str,
    },
    /// A setting of the show, a transition, an animation, an action or a medium.
    Show(ShowConflict),
    CalculationSetting(&'static str),
    Recalculation,
    /// The title that an application gives a chart with several series.
    AutomaticTitle(ObjectId),
    /// A setting of a chart that the target format does not hold.
    ChartDetail {
        chart: ObjectId,
        detail: ChartDetail,
    },
    /// Series that a pie keeps without showing them.
    HiddenSeries(ObjectId),
    /// Names of series without a free cell in the table of the chart.
    SeriesNames(ObjectId),
    /// The turn and the frame of a group on a slide. Every member keeps its own place.
    GroupFrame(ObjectId),
    /// Formats and settings of the workbook behind a chart. Its values are kept.
    ChartWorkbook(ObjectId),
}

pub use eoc_model::ChartDetail;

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
    /// Fonts of a text document that differ between scripts.
    fonts: odf::DocumentFonts,
    /// Styles of the paragraphs in the notes of a text document.
    notes: Vec<odf::NoteStyles>,
    /// Columns of a text document that begin within a page.
    columns: Vec<odf::Columns>,
    /// Headers and footers of a text document with the styles of their paragraphs.
    running: Vec<crate::word::RunningText>,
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
        differences.extend(hidden_notes(model, target, |_| Ok(true))?);
        // No other format takes the key of a protection, and without it anybody could lift it.
        for &id in model.order() {
            if model.protection_key(Some(id)).is_some() {
                return Err(eoc_model::ModelError::Restricted {
                    object: Some(id),
                    level: eoc_model::Capability::ReadOnly,
                    reason: DiagnosticKind::ProtectedRegion,
                }
                .into());
            }
        }
        let mut lost = BTreeSet::new();
        for item in model.unread() {
            lost.insert((&*item.part, item.bytes.start, item.bytes.end));
            differences.push(ConversionDifference {
                subject: ConversionSubject::Diagnostic(item.location()),
                effect: ConversionEffect::Discard,
            });
        }
        // Every format of a workbook holds a protection without a secret, so its locks are no obstacle.
        for issue in model.reported() {
            if let Some(name) = issue.setting
                && let Location::Source { part, bytes, .. } = &issue.location
            {
                differences.push(ConversionDifference {
                    subject: ConversionSubject::Markup {
                        part: part.to_string(),
                        bytes: bytes.clone(),
                        name: name.to_owned(),
                    },
                    effect: ConversionEffect::Discard,
                });
                continue;
            }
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
                // The source states a detail of the look that the model does not hold. In a workbook it
                // can change what is printed, so its package is required.
                DiagnosticKind::UnknownLayoutOption
                    if issue.is_look() || target.app() != DocumentApp::Table =>
                {
                    ConversionEffect::Discard
                }
                DiagnosticKind::MissingGlyph | DiagnosticKind::MissingFont => continue,
                // What an author protects is not taken out by a conversion. The protected object says
                // more than the protection of the whole document, which is listed before it.
                DiagnosticKind::ProtectedRegion | DiagnosticKind::ProtectedStructure => {
                    let object = model.reported().find(|other| {
                        other.kind == DiagnosticKind::ProtectedRegion
                            && other.location.object().is_some()
                    });
                    return Err(object.unwrap_or(issue).error().into());
                }
                _ => return Err(Error::ReadOnly),
            };
            differences.push(ConversionDifference {
                subject: ConversionSubject::Diagnostic(issue.location.clone()),
                effect,
            });
        }
        // Another class of the same format takes the drawings along.
        let drawings = if matches!(target, FileFormat::Xlsx(_))
            && matches!(
                self.input,
                Input::Document(FileFormat::Xlsx(_)) | Input::Template(FileFormat::Xlsx(_))
            ) {
            let source = if snapshot.content_id() == self.base.content_id() {
                self.parts.clone()
            } else {
                self.output(snapshot)?
            };
            let carried = sheet::drawings::carried(&source)?;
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
                        return Err(eoc_model::ModelError::Restricted {
                            object: Some(id),
                            level: eoc_model::Capability::ReadOnly,
                            reason: DiagnosticKind::ProtectedRegion,
                        }
                        .into());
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
        let mut script_fonts = odf::DocumentFonts::default();
        let mut note_styles = Vec::new();
        let mut columns = Vec::new();
        let mut running = Vec::new();
        let materialized = if target.app() == DocumentApp::Show {
            let odp = matches!(target, FileFormat::Odp(_));
            // An import has listed its unknown effects above.
            let foreign = !matches!(self.input, Input::Import(_));
            let materialized = if odp {
                let base = materialized.as_ref().unwrap_or(snapshot);
                Some(base.for_new_file()?)
            } else {
                materialized
            };
            show::settle(snapshot, materialized, odp, foreign, &mut differences)?
        } else {
            materialized
        };
        let materialized = if matches!(target, FileFormat::Odp(_)) {
            show::chart_titles(model, &mut differences)?;
            show::chart_details(model, &mut differences)?;
            show::group_frames(model, &mut differences)?;
            let materialized =
                show::without_foreign_transitions(snapshot, materialized, &mut differences)?;
            charts::settle(snapshot, materialized, &mut differences)?
        } else if let FileFormat::Odt(version) = target {
            let copy = materialized.as_ref().unwrap_or(snapshot).for_new_file()?;
            let materialized = text::settle(snapshot, Some(copy), target)?;
            let materialized = widths::settle(snapshot, materialized, &mut differences)?;
            let materialized = tables::settle(snapshot, materialized, version, &mut differences)?;
            let (materialized, found) =
                sections::settle(snapshot, materialized, version, &mut differences)?;
            columns = found;
            if let Input::Document(FileFormat::Docx(_)) | Input::Template(FileFormat::Docx(_)) =
                self.input
            {
                let output = materialized.as_ref().unwrap_or(snapshot).model();
                running = sections::styles(&self.parts, output, version, &mut differences)?;
            }
            let (materialized, found) =
                references::settle(snapshot, materialized, version, &mut differences)?;
            note_styles = found;
            let materialized = decorations::settle(snapshot, materialized, &mut differences)?;
            let materialized = marks::settle(snapshot, materialized, &mut differences)?;
            let materialized = defaults::settle(snapshot, materialized)?;
            let materialized = flows::settle(snapshot, materialized, version, &mut differences)?;
            let (materialized, found) =
                fonts::settle(snapshot, materialized, target, &mut differences)?;
            script_fonts = found;
            // This changes the text, and the steps before it compare its places with the source.
            breaks::settle(snapshot, materialized, &mut differences)?
        } else if target.app() == DocumentApp::Doc {
            let open = matches!(
                self.input,
                Input::Document(FileFormat::Odt(_)) | Input::Template(FileFormat::Odt(_))
            );
            // What only the source protects may change in a new file.
            let materialized = if open {
                Some(materialized.as_ref().unwrap_or(snapshot).for_new_file()?)
            } else {
                materialized
            };
            let materialized = text::settle(snapshot, materialized, target)?;
            if open && matches!(target, FileFormat::Docx(_)) {
                let texts = odf::running_texts(&self.parts)?;
                let output = materialized.as_ref().unwrap_or(snapshot).model();
                running = sections::matched(texts, output, &mut differences)?;
            }
            let materialized = if open {
                let (found, known) = odf::read_document_fonts(&self.parts)?;
                script_fonts = found;
                script_fonts.format = model.default_format().clone();
                script_fonts.format.language = model.document_language().map(str::to_owned);
                if !known {
                    differences.push(ConversionDifference {
                        subject: ConversionSubject::Layout {
                            object: None,
                            setting: "default-paragraph",
                        },
                        effect: ConversionEffect::Discard,
                    });
                }
                let materialized = widths::prefer(snapshot, materialized, &mut differences)?;
                fonts::spread(snapshot, materialized, &script_fonts, &mut differences)?
            } else {
                materialized
            };
            // This changes the text, so it comes after the steps that count places in the source.
            breaks::into_text(snapshot, materialized)?
        } else {
            materialized
        };
        let materialized = if target.app() == DocumentApp::Table {
            looks::plan(snapshot, materialized, target, &mut differences)?
        } else {
            materialized
        };
        let materialized = formats(snapshot, materialized, target, &mut differences)?;
        let materialized = if matches!(target, FileFormat::Odp(_)) {
            slides::settle(snapshot, materialized, target, &mut differences)?
        } else {
            materialized
        };
        let mut sheets = Vec::new();
        if target.app() == DocumentApp::Table {
            let output = materialized.as_ref().unwrap_or(snapshot).model();
            settings::plan(output, target, &mut differences)?;
            cells::check_groups(output, matches!(target, FileFormat::Ods(_)))?;
            if let Some(saved) = &materialized {
                cells::verify_notes(model, saved.model(), false)?;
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
                    for ((row, column), cell) in table.cells() {
                        let at = eoc_model::CellAddress {
                            table: id,
                            row,
                            column,
                        };
                        let result = snapshot.result(at).or_else(|| model.formula_cache(at));
                        let text = match result {
                            Some(eoc_model::CalculatedValue::Text(text)) => text,
                            _ => &cell.text,
                        };
                        if eoc_model::halves::has_halves(text) {
                            differences.push(ConversionDifference {
                                subject: ConversionSubject::HalfCharacter(at),
                                effect: ConversionEffect::Discard,
                            });
                        }
                    }
                    for pivot in table.pivots().iter().filter(|p| p.cache.available()) {
                        differences.push(ConversionDifference {
                            subject: ConversionSubject::PivotCache(pivot.layout.anchor),
                            effect: ConversionEffect::Discard,
                        });
                    }
                    let options = eoc_model::SheetPermissions {
                        objects: false,
                        scenarios: false,
                        ..model.sheet_permissions(id)
                    };
                    let guarded = model
                        .sheet(id)
                        .is_some_and(|sheet| sheet.protection != eoc_model::SheetProtection::None);
                    if guarded && options != eoc_model::SheetPermissions::default() {
                        differences.push(ConversionDifference {
                            subject: ConversionSubject::SheetPermissions(id),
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
            fonts: script_fonts,
            notes: note_styles,
            columns,
            running,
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
            Docx(_) | Odt(_) => {
                let mut parts = text::build_from(
                    self.materialized.as_ref().unwrap_or(&self.snapshot),
                    self.target,
                    &self.fonts,
                    &self.notes,
                    &self.columns,
                    &self.running,
                )?;
                let open = matches!(
                    self.source.input,
                    Input::Document(Odt(_)) | Input::Template(Odt(_))
                );
                if open && matches!(self.target, Docx(_)) {
                    crate::word::write_defaults(&mut parts, &self.fonts)?;
                    crate::word::write_running_lines(&mut parts, &self.running)?;
                }
                parts
            }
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
            sheet::convert::add_notes(model, &mut out)?;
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

/// Notes that are always shown. Excel does not read this from a strict workbook, not even from its own.
fn hidden_notes(
    model: &Model,
    target: FileFormat,
    kept: impl Fn(CellAddress) -> Result<bool>,
) -> Result<Vec<ConversionDifference>> {
    let mut found = Vec::new();
    if target != FileFormat::Xlsx(Conformance::Strict) {
        return Ok(found);
    }
    for (id, note) in model.comments() {
        if let CommentTarget::Cell(cell) = note.target
            && model.cell_note_visible(id)? == Some(true)
            && kept(cell)?
        {
            found.push(ConversionDifference {
                subject: ConversionSubject::Note(cell),
                effect: ConversionEffect::Flatten,
            });
        }
    }
    Ok(found)
}

/// Text that the target holds. The differences name objects of the source.
/// Whether a step of a conversion may change this object. One that may not names what is lost.
fn unlocked(model: &Model, id: eoc_model::ObjectId) -> Result<bool> {
    match model.check_edit_target(eoc_model::EditTarget::Object(id)) {
        Ok(()) => Ok(true),
        Err(eoc_model::ModelError::Restricted { .. }) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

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
                    FormatProperty::Baseline
                    | FormatProperty::MixedFill
                    | FormatProperty::Outline => ConversionEffect::Flatten,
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
    let pairs = crate::blocks::pairs(None, before, after)?;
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
