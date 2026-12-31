use std::arch::aarch64::*;

use super::shared::{byte_kernels, number_kernels, utf8_kernel};
use super::{Band, EXACT_LIMIT, InvalidUtf8, Masks, portable, utf8};

const WIDTH: usize = 16;
const LANES: usize = 2;
type Bytes = uint8x16_t;
type Halves = uint16x8_t;

byte_kernels!("neon");
utf8_kernel!("neon");
number_kernels!("neon");

#[inline]
#[target_feature(enable = "neon")]
fn load(block: &[u8; WIDTH]) -> Bytes {
    // SAFETY: the array reference covers all 16 bytes and the load needs only byte alignment.
    unsafe { vld1q_u8(block.as_ptr()) }
}

#[inline]
#[target_feature(enable = "neon")]
fn store(block: &mut [u8; WIDTH], v: Bytes) {
    // SAFETY: the exclusive array reference covers all 16 bytes and needs only byte alignment.
    unsafe { vst1q_u8(block.as_mut_ptr(), v) }
}

#[inline]
#[target_feature(enable = "neon")]
fn load_words(block: &[u64; 2]) -> Bytes {
    // SAFETY: the array reference covers and aligns both words.
    vreinterpretq_u8_u64(unsafe { vld1q_u64(block.as_ptr()) })
}

#[inline]
#[target_feature(enable = "neon")]
fn store_words(block: &mut [u64; 2], v: Bytes) {
    // SAFETY: the exclusive array reference covers and aligns both words.
    unsafe { vst1q_u64(block.as_mut_ptr(), vreinterpretq_u64_u8(v)) }
}

#[inline]
#[target_feature(enable = "neon")]
fn load_doubles(block: &[f64; LANES]) -> float64x2_t {
    // SAFETY: the array reference covers and aligns both lanes.
    unsafe { vld1q_f64(block.as_ptr()) }
}

#[inline]
#[target_feature(enable = "neon")]
fn doubles(v: float64x2_t) -> [f64; LANES] {
    [vgetq_lane_f64::<0>(v), vgetq_lane_f64::<1>(v)]
}

#[inline]
#[target_feature(enable = "neon")]
fn lookup(table: &[u8; 16], index: Bytes) -> Bytes {
    vqtbl1q_u8(load(table), index)
}

#[inline]
#[target_feature(enable = "neon")]
fn splat(byte: u8) -> Bytes {
    vdupq_n_u8(byte)
}

#[inline]
#[target_feature(enable = "neon")]
fn splat16(value: u16) -> Halves {
    vdupq_n_u16(value)
}

#[inline]
#[target_feature(enable = "neon")]
fn splat32(value: u32) -> Bytes {
    vreinterpretq_u8_u32(vdupq_n_u32(value))
}

#[inline]
#[target_feature(enable = "neon")]
fn or(a: Bytes, b: Bytes) -> Bytes {
    vorrq_u8(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn and(a: Bytes, b: Bytes) -> Bytes {
    vandq_u8(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn xor(a: Bytes, b: Bytes) -> Bytes {
    veorq_u8(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn eq(a: Bytes, b: Bytes) -> Bytes {
    vceqq_u8(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn join(a: Bytes, b: Bytes) -> Bytes {
    vorrq_u8(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn below(v: Bytes, limit: u8) -> Bytes {
    vcltq_u8(v, splat(limit))
}

#[inline]
#[target_feature(enable = "neon")]
fn first(mask: Bytes) -> usize {
    let nibbles = vshrn_n_u16::<4>(vreinterpretq_u16_u8(mask));
    vget_lane_u64::<0>(vreinterpret_u64_u8(nibbles)).trailing_zeros() as usize / 4
}

#[inline]
#[target_feature(enable = "neon")]
fn is_zero(v: Bytes) -> bool {
    vmaxvq_u8(v) == 0
}

#[inline]
#[target_feature(enable = "neon")]
fn is_ascii(v: Bytes) -> bool {
    vmaxvq_u8(v) < 0x80
}

#[inline]
#[target_feature(enable = "neon")]
fn high_nibbles(v: Bytes) -> Bytes {
    vshrq_n_u8::<4>(v)
}

#[inline]
#[target_feature(enable = "neon")]
fn previous1(v: Bytes, prior: Bytes) -> Bytes {
    vextq_u8::<15>(prior, v)
}

#[inline]
#[target_feature(enable = "neon")]
fn previous2(v: Bytes, prior: Bytes) -> Bytes {
    vextq_u8::<14>(prior, v)
}

#[inline]
#[target_feature(enable = "neon")]
fn previous3(v: Bytes, prior: Bytes) -> Bytes {
    vextq_u8::<13>(prior, v)
}

#[inline]
#[target_feature(enable = "neon")]
fn ones(v: Bytes) -> u64 {
    u64::from(vaddlvq_u8(vcntq_u8(v)))
}

#[inline]
#[target_feature(enable = "neon")]
fn saturating_add(a: Bytes, b: Bytes) -> Bytes {
    vqaddq_u8(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn saturating_sub(a: Bytes, b: Bytes) -> Bytes {
    vqsubq_u8(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn widen(v: Bytes) -> (Halves, Halves) {
    (vmovl_u8(vget_low_u8(v)), vmovl_high_u8(v))
}

#[inline]
#[target_feature(enable = "neon")]
fn narrow(low: Halves, high: Halves) -> Bytes {
    vqmovn_high_u16(vqmovn_u16(low), high)
}

#[inline]
#[target_feature(enable = "neon")]
fn alphas(v: Halves) -> Halves {
    let odd = vtrn2q_u16(v, v);
    vreinterpretq_u16_u32(vtrn2q_u32(
        vreinterpretq_u32_u16(odd),
        vreinterpretq_u32_u16(odd),
    ))
}

#[inline]
#[target_feature(enable = "neon")]
fn or16(a: Halves, b: Halves) -> Halves {
    vorrq_u16(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn add16(a: Halves, b: Halves) -> Halves {
    vaddq_u16(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn sub16(a: Halves, b: Halves) -> Halves {
    vsubq_u16(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn mul16(a: Halves, b: Halves) -> Halves {
    vmulq_u16(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn shift8(v: Halves) -> Halves {
    vshrq_n_u16::<8>(v)
}

#[inline]
#[target_feature(enable = "neon")]
fn swap16(v: Bytes) -> Bytes {
    vreinterpretq_u8_u16(vrev32q_u16(vreinterpretq_u16_u8(v)))
}

#[inline]
#[target_feature(enable = "neon")]
fn channel<const SHIFT: i32>(v: Bytes) -> float32x4_t {
    let moved = vshlq_u32(vreinterpretq_u32_u8(v), vdupq_n_s32(-SHIFT));
    vcvtq_f32_u32(vandq_u32(moved, vdupq_n_u32(255)))
}

#[inline]
#[target_feature(enable = "neon")]
fn place<const SHIFT: i32>(v: float32x4_t) -> Bytes {
    vreinterpretq_u8_u32(vshlq_n_u32::<SHIFT>(vcvtq_u32_f32(v)))
}

#[inline]
#[target_feature(enable = "neon")]
fn keep_clear(v: Bytes, other: Bytes) -> Bytes {
    let visible = vtstq_u32(vreinterpretq_u32_u8(v), vdupq_n_u32(0xff00_0000));
    vbslq_u8(vreinterpretq_u8_u32(visible), other, v)
}

#[inline]
#[target_feature(enable = "neon")]
fn splat_single(value: f32) -> float32x4_t {
    vdupq_n_f32(value)
}

#[inline]
#[target_feature(enable = "neon")]
fn add_single(a: float32x4_t, b: float32x4_t) -> float32x4_t {
    vaddq_f32(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn mul_single(a: float32x4_t, b: float32x4_t) -> float32x4_t {
    vmulq_f32(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn div_single(a: float32x4_t, b: float32x4_t) -> float32x4_t {
    vdivq_f32(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn min_single(a: float32x4_t, b: float32x4_t) -> float32x4_t {
    vminq_f32(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn max_single(a: float32x4_t, b: float32x4_t) -> float32x4_t {
    vmaxq_f32(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn splat_double(value: f64) -> float64x2_t {
    vdupq_n_f64(value)
}

#[inline]
#[target_feature(enable = "neon")]
fn add_doubles(a: float64x2_t, b: float64x2_t) -> float64x2_t {
    vaddq_f64(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn sub_doubles(a: float64x2_t, b: float64x2_t) -> float64x2_t {
    vsubq_f64(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn min_doubles(a: float64x2_t, b: float64x2_t) -> float64x2_t {
    vminq_f64(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn max_doubles(a: float64x2_t, b: float64x2_t) -> float64x2_t {
    vmaxq_f64(a, b)
}

#[inline]
#[target_feature(enable = "neon")]
fn abs_doubles(v: float64x2_t) -> float64x2_t {
    vabsq_f64(v)
}

#[inline]
#[target_feature(enable = "neon")]
fn lanes(mask: uint64x2_t) -> u64 {
    vgetq_lane_u64::<0>(mask) & 1 | vgetq_lane_u64::<1>(mask) & 2
}

#[inline]
#[target_feature(enable = "neon")]
fn less_than(a: float64x2_t, b: float64x2_t) -> u64 {
    lanes(vcltq_f64(a, b))
}

#[inline]
#[target_feature(enable = "neon")]
fn equals(a: float64x2_t, b: float64x2_t) -> u64 {
    lanes(vceqq_f64(a, b))
}

#[inline]
#[target_feature(enable = "neon")]
fn within(v: float64x2_t, low: float64x2_t, high: float64x2_t) -> u64 {
    lanes(vandq_u64(vcgeq_f64(v, low), vcleq_f64(v, high)))
}
