use super::RenderBackend;
use crate::render::simd::{Backend, Kernels, Operator};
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
    /// The set that the kernels select at run time for pixels, text and numbers.
    /// Single operators can stay on scalar code where that is faster.
    pub active: InstructionSet,
    /// The sets that this processor and system can run, including those that no kernel selects.
    pub available: Vec<InstructionSet>,
}

impl Instructions {
    pub(super) fn detect() -> Self {
        let sets = [
            (Backend::Portable, InstructionSet::Scalar),
            (Backend::Sse2, InstructionSet::Sse2),
            (Backend::Avx2, InstructionSet::Avx2),
            (Backend::Avx512, InstructionSet::Avx512),
            (Backend::Neon, InstructionSet::Neon),
        ];
        // Every selection covers this operator, and assembly never replaces it.
        let path = Kernels::active().path(Operator::Blend);
        Self {
            active: sets
                .iter()
                .find(|(backend, _)| *backend == path)
                .map_or(InstructionSet::Scalar, |(_, set)| *set),
            available: sets
                .iter()
                .filter(|(backend, _)| backend.check().is_ok())
                .map(|(_, set)| *set)
                .collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    CpuTiles,
    GpuTiles,
    /// A D3D11 host still verifies its own device with `render::gpu::D3d11Link`.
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
    /// The host has not named a working device with `Engine::use_gpu`.
    #[cfg(feature = "gpu")]
    NoDevice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    Available,
    Unavailable(SupportReason),
}

impl Feature {
    pub(super) fn support(self, backend: RenderBackend) -> Support {
        match self {
            Self::CpuTiles | Self::Pdf(_) => Support::Available,
            Self::MediaDecoding | Self::PrinterAccess => {
                Support::Unavailable(SupportReason::HostProvides)
            }
            Self::GpuTiles | Self::SharedSurface if backend != RenderBackend::Cpu => {
                Support::Available
            }
            #[cfg(feature = "gpu")]
            Self::GpuTiles | Self::SharedSurface => Support::Unavailable(SupportReason::NoDevice),
            #[cfg(not(feature = "gpu"))]
            Self::GpuTiles | Self::SharedSurface => {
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
