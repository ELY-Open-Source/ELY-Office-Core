//! Scalar and vector kernels behind one safe dispatch table. Every path returns bit-identical results.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
mod assembly;
#[cfg(target_arch = "x86_64")]
mod avx2;
#[cfg(target_arch = "x86_64")]
mod avx512;
#[cfg(target_arch = "aarch64")]
mod neon;
mod portable;
mod shared;
#[cfg(target_arch = "x86_64")]
mod sse2;
#[cfg(test)]
mod tests;
mod utf8;

// Miri runs neither the detection nor most of these instructions, so it gets the portable path.
#[cfg(all(target_arch = "x86_64", not(miri)))]
macro_rules! x86 {
    ($feature:tt) => {
        std::arch::is_x86_feature_detected!($feature)
    };
}
#[cfg(any(miri, not(target_arch = "x86_64")))]
macro_rules! x86 {
    ($feature:tt) => {
        false
    };
}
#[cfg(all(target_arch = "aarch64", not(miri)))]
macro_rules! arm {
    ($feature:tt) => {
        std::arch::is_aarch64_feature_detected!($feature)
    };
}
#[cfg(any(miri, not(target_arch = "aarch64")))]
macro_rules! arm {
    ($feature:tt) => {
        false
    };
}

const EXACT_BLOCK: usize = 4096;
/// 2^40. A full block and its start value stay below 2^53, so no lane or merge can round.
const EXACT_LIMIT: f64 = 1_099_511_627_776.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Backend {
    Portable,
    Sse2,
    Avx2,
    Avx512,
    Neon,
    /// Assembly where it exists, otherwise the automatic path. Only `force` or `with` select it.
    Assembly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Operator {
    XmlRun,
    FindAny,
    Utf8,
    Compare,
    Bits,
    ExactSum,
    Extremes,
    Blend,
    Cover,
    Premultiply,
    Straighten,
    SwapRedBlue,
}

/// The CPU or operating system does not provide `feature`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnsupportedBackend {
    pub backend: Backend,
    pub feature: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidUtf8 {
    pub valid_up_to: usize,
    /// None means the input ends inside a character.
    pub error_len: Option<usize>,
}

/// Values in `low..=high` other than `target` need the caller's own comparison rule.
#[derive(Clone, Copy, Debug)]
pub struct Band {
    pub target: f64,
    pub low: f64,
    pub high: f64,
}

/// One bit per value, lowest bit first. Unused high bits are zero.
#[derive(Debug)]
pub struct Masks<'a> {
    pub less: &'a mut [u64],
    pub equal: &'a mut [u64],
    pub near: &'a mut [u64],
}

impl Backend {
    pub const ALL: [Self; 6] = [
        Self::Portable,
        Self::Sse2,
        Self::Avx2,
        Self::Avx512,
        Self::Neon,
        Self::Assembly,
    ];

    /// The standard library probes both CPU features and the register state the system saves.
    pub fn check(self) -> Result<(), UnsupportedBackend> {
        let absent = |feature, found: bool| (!found).then_some(feature);
        let missing = match self {
            Self::Portable => None,
            Self::Sse2 => absent("sse2", x86!("sse2")),
            Self::Avx2 => absent("avx2", x86!("avx2")),
            Self::Avx512 => {
                absent("avx512f", x86!("avx512f")).or_else(|| absent("avx512bw", x86!("avx512bw")))
            }
            Self::Neon => absent("neon", arm!("neon")),
            Self::Assembly if cfg!(target_arch = "aarch64") => absent("neon", arm!("neon")),
            Self::Assembly => absent("avx2", x86!("avx2")),
        };
        match missing {
            Some(feature) => Err(UnsupportedBackend {
                backend: self,
                feature,
            }),
            None => Ok(()),
        }
    }
}

impl Operator {
    pub const ALL: [Self; 12] = [
        Self::XmlRun,
        Self::FindAny,
        Self::Utf8,
        Self::Compare,
        Self::Bits,
        Self::ExactSum,
        Self::Extremes,
        Self::Blend,
        Self::Cover,
        Self::Premultiply,
        Self::Straighten,
        Self::SwapRedBlue,
    ];
}

/// The verified path of each operator. A value exists only for instructions this CPU can run.
#[derive(Clone, Copy, Debug)]
pub struct Kernels {
    paths: [Backend; Operator::ALL.len()],
}

const AUTOMATIC: u8 = u8::MAX;
static FORCED: AtomicU8 = AtomicU8::new(AUTOMATIC);

macro_rules! route {
    ($self:ident.$operator:ident, $name:ident($($arg:expr),*)) => {
        match $self.path(Operator::$operator) {
            Backend::Portable => portable::$name($($arg),*),
            // SAFETY: only `Kernels::with` and `detect` build paths, after `Backend::check` succeeded.
            #[cfg(target_arch = "x86_64")]
            Backend::Sse2 => unsafe { sse2::$name($($arg),*) },
            // SAFETY: as above, AVX2 was detected.
            #[cfg(target_arch = "x86_64")]
            Backend::Avx2 => unsafe { avx2::$name($($arg),*) },
            // SAFETY: as above, AVX-512 F and BW were detected.
            #[cfg(target_arch = "x86_64")]
            Backend::Avx512 => unsafe { avx512::$name($($arg),*) },
            // SAFETY: as above, NEON was detected.
            #[cfg(target_arch = "aarch64")]
            Backend::Neon => unsafe { neon::$name($($arg),*) },
            _ => unreachable!(),
        }
    };
}

impl Kernels {
    /// Uses `backend` for every operator. SSE2 has no byte lookup, so UTF-8 stays portable there.
    pub fn with(backend: Backend) -> Result<Self, UnsupportedBackend> {
        backend.check()?;
        if backend == Backend::Assembly {
            let mut kernels = Self::detect();
            kernels.paths[Operator::FindAny as usize] = backend;
            return Ok(kernels);
        }
        let mut paths = [backend; Operator::ALL.len()];
        if backend == Backend::Sse2 {
            paths[Operator::Utf8 as usize] = Backend::Portable;
        }
        Ok(Self { paths })
    }

    /// AVX-512 sped up single operators but no whole task over AVX2, so only `with` and `force` select it.
    fn detect() -> Self {
        let mut kernels = [Backend::Avx2, Backend::Neon, Backend::Sse2]
            .into_iter()
            .find_map(|backend| Self::with(backend).ok())
            .unwrap_or(Self {
                paths: [Backend::Portable; Operator::ALL.len()],
            });
        // Counting bits with SSE2 is not faster than the integer loop.
        if kernels.path(Operator::Bits) == Backend::Sse2 {
            kernels.paths[Operator::Bits as usize] = Backend::Portable;
        }
        kernels
    }

    /// The forced selection, or the one detected once for this process.
    pub fn active() -> Self {
        static DETECTED: OnceLock<Kernels> = OnceLock::new();
        static TABLES: OnceLock<[Option<Kernels>; Backend::ALL.len()]> = OnceLock::new();
        let forced = FORCED.load(Ordering::Relaxed);
        if forced != AUTOMATIC {
            let tables = TABLES.get_or_init(|| Backend::ALL.map(|b| Self::with(b).ok()));
            if let Some(kernels) = tables[usize::from(forced)] {
                return kernels;
            }
        }
        *DETECTED.get_or_init(Self::detect)
    }

    /// Process-wide switch for tests and measurements. None restores automatic selection.
    pub fn force(backend: Option<Backend>) -> Result<(), UnsupportedBackend> {
        if let Some(backend) = backend {
            backend.check()?;
        }
        FORCED.store(backend.map_or(AUTOMATIC, |b| b as u8), Ordering::Relaxed);
        Ok(())
    }

    pub fn path(&self, operator: Operator) -> Backend {
        self.paths[operator as usize]
    }

    /// Length of the leading text that XML escaping copies unchanged. May stop early at U+F000 and above.
    pub fn xml_run(&self, text: &str) -> usize {
        route!(self.XmlRun, xml_run(text.as_bytes()))
    }

    /// Offset of the first byte equal to any needle, or the input length.
    pub fn find_any(&self, bytes: &[u8], needles: &[u8; 5]) -> usize {
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        if self.path(Operator::FindAny) == Backend::Assembly {
            // SAFETY: AVX2 or NEON was detected before this path was stored.
            return unsafe { assembly::find_any(bytes, needles) };
        }
        route!(self.FindAny, find_any(bytes, needles))
    }

    pub fn utf8<'a>(&self, bytes: &'a [u8]) -> Result<&'a str, InvalidUtf8> {
        match self.path(Operator::Utf8) {
            // SAFETY: AVX2 was detected before this path was stored.
            #[cfg(target_arch = "x86_64")]
            Backend::Avx2 => unsafe { avx2::utf8(bytes) },
            // SAFETY: AVX-512 F and BW were detected before this path was stored.
            #[cfg(target_arch = "x86_64")]
            Backend::Avx512 => unsafe { avx512::utf8(bytes) },
            // SAFETY: NEON was detected before this path was stored.
            #[cfg(target_arch = "aarch64")]
            Backend::Neon => unsafe { neon::utf8(bytes) },
            _ => portable::utf8(bytes),
        }?;
        // SAFETY: the kernel accepted every byte, and the tests compare it with std on each error class.
        Ok(unsafe { std::str::from_utf8_unchecked(bytes) })
    }

    /// Panics unless each mask has exactly one word per 64 values.
    pub fn compare(&self, values: &[f64], band: Band, mut out: Masks<'_>) {
        let words = values.len().div_ceil(64);
        assert!([&out.less, &out.equal, &out.near].map(|m| m.len()) == [words; 3]);
        route!(self.Compare, compare(values, band, &mut out));
    }

    pub fn intersect(&self, dst: &mut [u64], src: &[u64]) {
        assert_eq!(dst.len(), src.len());
        route!(self.Bits, intersect(dst, src));
    }

    pub fn count(&self, words: &[u64]) -> u64 {
        route!(self.Bits, count(words))
    }

    /// Adds integers whose sum in any order is exact. None asks the caller to add in source order.
    pub fn exact_sum(&self, values: &[f64], start: f64) -> Option<f64> {
        values.chunks(EXACT_BLOCK).try_fold(start, |total, block| {
            route!(self.ExactSum, exact_sum(block, total))
        })
    }

    /// Smallest and largest value with zeros made positive. None for empty or non-finite input.
    pub fn extremes(&self, values: &[f64]) -> Option<(f64, f64)> {
        route!(self.Extremes, extremes(values))
    }

    /// Premultiplied RGBA8 over premultiplied RGBA8, saturating. Panics on different or partial rows.
    pub fn blend(&self, dst: &mut [u8], src: &[u8]) {
        check_rows(dst, src.len());
        route!(self.Blend, blend(dst, src));
    }

    /// Straight RGBA8 over premultiplied RGBA8. Panics on different or partial rows.
    pub fn cover(&self, dst: &mut [u8], src: &[u8]) {
        check_rows(dst, src.len());
        route!(self.Cover, cover(dst, src));
    }

    pub fn premultiply(&self, rgba: &mut [u8]) {
        check_rows(rgba, rgba.len());
        route!(self.Premultiply, premultiply(rgba));
    }

    /// Undoes premultiplication. Fully transparent pixels stay unchanged.
    pub fn straighten(&self, rgba: &mut [u8]) {
        check_rows(rgba, rgba.len());
        route!(self.Straighten, straighten(rgba));
    }

    /// Converts BGRA8 to RGBA8 and back.
    pub fn swap_red_blue(&self, pixels: &mut [u8]) {
        check_rows(pixels, pixels.len());
        route!(self.SwapRedBlue, swap_red_blue(pixels));
    }
}

/// Value of 1 to 16 ASCII digits. Vector code is slower at these lengths.
pub fn digits(bytes: &[u8]) -> Option<u64> {
    (1..=16)
        .contains(&bytes.len())
        .then(|| portable::digits(bytes))?
}

/// Appends the values whose bit is set, in order. Panics on a mask of another length.
pub fn select(values: &[f64], mask: &[u64], out: &mut Vec<f64>) {
    assert_eq!(mask.len(), values.len().div_ceil(64));
    portable::select(values, mask, out);
}

fn check_rows(dst: &[u8], source_len: usize) {
    assert!(dst.len().is_multiple_of(4) && source_len == dst.len());
}
