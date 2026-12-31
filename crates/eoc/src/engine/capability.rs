use crate::{Conformance, DocumentApp, ImportFormat, Input, OdfVersion};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum InstructionSet {
    Scalar,
    Sse2,
    Avx2,
    Avx512,
    Neon,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instructions {
    /// The set EOC's own code was compiled for. It has no runtime dispatch.
    pub active: InstructionSet,
    /// What this processor and system report, including sets EOC does not use.
    pub available: Vec<InstructionSet>,
}

impl Instructions {
    pub(super) fn detect() -> Self {
        let active = if cfg!(target_feature = "avx512f") {
            InstructionSet::Avx512
        } else if cfg!(target_feature = "avx2") {
            InstructionSet::Avx2
        } else if cfg!(target_feature = "sse2") {
            InstructionSet::Sse2
        } else if cfg!(target_feature = "neon") {
            InstructionSet::Neon
        } else {
            InstructionSet::Scalar
        };
        Self {
            active,
            available: detected(),
        }
    }
}

#[cfg(target_arch = "x86_64")]
fn detected() -> Vec<InstructionSet> {
    [
        (InstructionSet::Scalar, true),
        (InstructionSet::Sse2, is_x86_feature_detected!("sse2")),
        (InstructionSet::Avx2, is_x86_feature_detected!("avx2")),
        (InstructionSet::Avx512, is_x86_feature_detected!("avx512f")),
    ]
    .into_iter()
    .filter_map(|(set, found)| found.then_some(set))
    .collect()
}

#[cfg(target_arch = "aarch64")]
fn detected() -> Vec<InstructionSet> {
    let neon = std::arch::is_aarch64_feature_detected!("neon");
    std::iter::once(InstructionSet::Scalar)
        .chain(neon.then_some(InstructionSet::Neon))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    CpuTiles,
    GpuTiles,
    SharedSurface,
    MediaDecoding,
    PrinterAccess,
    Pdf(DocumentApp),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupportReason {
    /// The kernel leaves this to the host by design.
    HostProvides,
    NotImplemented,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    Available,
    Unavailable(SupportReason),
}

impl Feature {
    pub(super) fn support(self) -> Support {
        match self {
            Self::CpuTiles | Self::Pdf(DocumentApp::Doc | DocumentApp::Show) => Support::Available,
            Self::MediaDecoding | Self::PrinterAccess => {
                Support::Unavailable(SupportReason::HostProvides)
            }
            Self::GpuTiles | Self::SharedSurface | Self::Pdf(DocumentApp::Table) => {
                Support::Unavailable(SupportReason::NotImplemented)
            }
        }
    }
}

/// How one input format can be used. `Input::extension` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatSupport {
    pub input: Input,
    pub create: bool,
    pub edit: bool,
    /// The opened file itself can be written back.
    pub save: bool,
    /// Opens only through a confirmed `delimited::Preview`.
    pub needs_preview: bool,
}

pub(super) fn formats() -> impl ExactSizeIterator<Item = FormatSupport> {
    use DocumentApp::{Doc, Show, Table};
    let class = Conformance::Transitional;
    let version = OdfVersion::default();
    let mut inputs = Vec::with_capacity(23);
    for app in [Doc, Table, Show] {
        for format in [app.ooxml(class), app.odf(version)] {
            inputs.extend([Input::Document(format), Input::Template(format)]);
        }
        inputs.push(Input::MacroEnabled(app));
    }
    inputs.push(Input::Slideshow(class));
    inputs.extend(
        [
            ImportFormat::Doc,
            ImportFormat::Xls,
            ImportFormat::Ppt,
            ImportFormat::Rtf,
            ImportFormat::Txt,
            ImportFormat::Csv,
            ImportFormat::Tsv,
        ]
        .map(Input::Import),
    );
    inputs.into_iter().map(|input| FormatSupport {
        input,
        create: matches!(input, Input::Document(_)),
        edit: !matches!(input, Input::MacroEnabled(_) | Input::Slideshow(_)),
        save: matches!(input, Input::Document(_)),
        needs_preview: matches!(input, Input::Import(ImportFormat::Csv | ImportFormat::Tsv)),
    })
}
