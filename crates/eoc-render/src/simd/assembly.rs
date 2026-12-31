//! Hand-written delimiter scan for CSV import. Never selected by default.
use std::arch::asm;

use super::portable;

/// Reads whole 32-byte blocks. Integer instructions only, so MXCSR stays untouched.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
pub(super) fn find_any(bytes: &[u8], needles: &[u8; 5]) -> usize {
    use std::arch::x86_64::_mm256_set1_epi8;

    let end = bytes.len() & !31;
    if end == 0 {
        return portable::find_any(bytes, needles);
    }
    let [a, b, c, d, e] = needles.map(|n| _mm256_set1_epi8(n as i8));
    let mut at = 0usize;
    let mask: u32;
    // SAFETY: 0 < end <= len and both are multiples of 32, so each load of 32 bytes at `at` < `end`
    // stays inside `bytes`. Loads are unaligned, nothing is written, and all registers are declared.
    unsafe {
        asm!(
            "2:",
            "vmovdqu {v}, ymmword ptr [{base} + {at}]",
            "vpcmpeqb {m}, {v}, {a}",
            "vpcmpeqb {t}, {v}, {b}",
            "vpcmpeqb {u}, {v}, {c}",
            "vpor {m}, {m}, {t}",
            "vpcmpeqb {t}, {v}, {d}",
            "vpcmpeqb {v}, {v}, {e}",
            "vpor {u}, {u}, {t}",
            "vpor {m}, {m}, {v}",
            "vpor {m}, {m}, {u}",
            "vpmovmskb {mask:e}, {m}",
            "test {mask:e}, {mask:e}",
            "jnz 3f",
            "add {at}, 32",
            "cmp {at}, {end}",
            "jb 2b",
            "3:",
            base = in(reg) bytes.as_ptr(),
            end = in(reg) end,
            at = inout(reg) at,
            mask = out(reg) mask,
            a = in(ymm_reg) a,
            b = in(ymm_reg) b,
            c = in(ymm_reg) c,
            d = in(ymm_reg) d,
            e = in(ymm_reg) e,
            v = out(ymm_reg) _,
            m = out(ymm_reg) _,
            t = out(ymm_reg) _,
            u = out(ymm_reg) _,
            options(pure, readonly, nostack),
        );
    }
    if mask != 0 {
        at + mask.trailing_zeros() as usize
    } else {
        end + portable::find_any(&bytes[end..], needles)
    }
}

/// Reads whole 16-byte blocks. Integer instructions only, so FPCR and FPSR stay untouched.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
pub(super) fn find_any(bytes: &[u8], needles: &[u8; 5]) -> usize {
    use std::arch::aarch64::vdupq_n_u8;

    let end = bytes.len() & !15;
    if end == 0 {
        return portable::find_any(bytes, needles);
    }
    let [a, b, c, d, e] = needles.map(|n| vdupq_n_u8(n));
    let mut at = 0usize;
    let mask: u64;
    // SAFETY: 0 < end <= len and both are multiples of 16, so each load of 16 bytes at `at` < `end`
    // stays inside `bytes`. Loads are unaligned, nothing is written, and all registers are declared.
    unsafe {
        asm!(
            "2:",
            "ldr {v:q}, [{base}, {at}]",
            "cmeq {m:v}.16b, {v:v}.16b, {a:v}.16b",
            "cmeq {t:v}.16b, {v:v}.16b, {b:v}.16b",
            "cmeq {u:v}.16b, {v:v}.16b, {c:v}.16b",
            "orr {m:v}.16b, {m:v}.16b, {t:v}.16b",
            "cmeq {t:v}.16b, {v:v}.16b, {d:v}.16b",
            "cmeq {v:v}.16b, {v:v}.16b, {e:v}.16b",
            "orr {u:v}.16b, {u:v}.16b, {t:v}.16b",
            "orr {m:v}.16b, {m:v}.16b, {v:v}.16b",
            "orr {m:v}.16b, {m:v}.16b, {u:v}.16b",
            "shrn {m:v}.8b, {m:v}.8h, #4",
            "fmov {mask}, {m:d}",
            "cbnz {mask}, 3f",
            "add {at}, {at}, #16",
            "cmp {at}, {end}",
            "b.lo 2b",
            "3:",
            base = in(reg) bytes.as_ptr(),
            end = in(reg) end,
            at = inout(reg) at,
            mask = out(reg) mask,
            a = in(vreg) a,
            b = in(vreg) b,
            c = in(vreg) c,
            d = in(vreg) d,
            e = in(vreg) e,
            v = out(vreg) _,
            m = out(vreg) _,
            t = out(vreg) _,
            u = out(vreg) _,
            options(pure, readonly, nostack),
        );
    }
    if mask != 0 {
        at + mask.trailing_zeros() as usize / 4
    } else {
        end + portable::find_any(&bytes[end..], needles)
    }
}
