//! Glow, soft edge, inner shadow and reflection, ECMA-376 Part 1 §20.1.8. The rules are measured
//! in PowerPoint 16.0.20625.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    /// The edge fades over this distance. Zero leaves it sharp.
    pub soft_edge_emu: u64,
    pub glow: Option<Glow>,
    pub inner_shadow: Option<InnerShadow>,
    pub reflection: Option<Reflection>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Glow {
    pub radius_emu: u64,
    pub rgba: [u8; 4],
}

/// Turns and mirrors with its object and lies on the side opposite to the offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InnerShadow {
    pub offset_emu: [i64; 2],
    pub blur_emu: u64,
    pub rgba: [u8; 4],
}

/// The mirror picture below an object. Its parts are in thousandths of a percent of the height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reflection {
    pub distance_emu: u64,
    pub blur_emu: u64,
    /// Where the fading starts and ends.
    pub places: [u32; 2],
    /// The strength before the start and after the end.
    pub strengths: [u32; 2],
}
