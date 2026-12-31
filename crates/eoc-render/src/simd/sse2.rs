use std::arch::x86_64::*;

use super::shared::{byte_kernels, number_kernels};
use super::{Band, EXACT_LIMIT, Masks, portable};

const WIDTH: usize = 16;
const LANES: usize = 2;
type Bytes = __m128i;
type Halves = __m128i;

byte_kernels!("sse2");
number_kernels!("sse2");

#[inline]
#[target_feature(enable = "sse2")]
fn load(block: &[u8; WIDTH]) -> Bytes {
    // SAFETY: the array reference covers all 16 bytes and the load has no alignment requirement.
    unsafe { _mm_loadu_si128(block.as_ptr().cast()) }
}

#[inline]
#[target_feature(enable = "sse2")]
fn store(block: &mut [u8; WIDTH], v: Bytes) {
    // SAFETY: the exclusive array reference covers all 16 bytes, unaligned stores are allowed.
    unsafe { _mm_storeu_si128(block.as_mut_ptr().cast(), v) }
}

#[inline]
#[target_feature(enable = "sse2")]
fn load_words(block: &[u64; 2]) -> Bytes {
    // SAFETY: the array reference covers all 16 bytes and the load has no alignment requirement.
    unsafe { _mm_loadu_si128(block.as_ptr().cast()) }
}

#[inline]
#[target_feature(enable = "sse2")]
fn store_words(block: &mut [u64; 2], v: Bytes) {
    // SAFETY: the exclusive array reference covers all 16 bytes, unaligned stores are allowed.
    unsafe { _mm_storeu_si128(block.as_mut_ptr().cast(), v) }
}

#[inline]
#[target_feature(enable = "sse2")]
fn load_doubles(block: &[f64; LANES]) -> __m128d {
    // SAFETY: the array reference covers both lanes and the load has no alignment requirement.
    unsafe { _mm_loadu_pd(block.as_ptr()) }
}

#[inline]
#[target_feature(enable = "sse2")]
fn doubles(v: __m128d) -> [f64; LANES] {
    [_mm_cvtsd_f64(v), _mm_cvtsd_f64(_mm_unpackhi_pd(v, v))]
}

#[inline]
#[target_feature(enable = "sse2")]
fn splat(byte: u8) -> Bytes {
    _mm_set1_epi8(byte as i8)
}

#[inline]
#[target_feature(enable = "sse2")]
fn splat16(value: u16) -> Halves {
    _mm_set1_epi16(value as i16)
}

#[inline]
#[target_feature(enable = "sse2")]
fn splat32(value: u32) -> Bytes {
    _mm_set1_epi32(value as i32)
}

#[inline]
#[target_feature(enable = "sse2")]
fn or(a: Bytes, b: Bytes) -> Bytes {
    _mm_or_si128(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn and(a: Bytes, b: Bytes) -> Bytes {
    _mm_and_si128(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn eq(a: Bytes, b: Bytes) -> Bytes {
    _mm_cmpeq_epi8(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn join(a: Bytes, b: Bytes) -> Bytes {
    _mm_or_si128(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn below(v: Bytes, limit: u8) -> Bytes {
    _mm_cmpeq_epi8(_mm_min_epu8(v, splat(limit - 1)), v)
}

#[inline]
#[target_feature(enable = "sse2")]
fn first(mask: Bytes) -> usize {
    (_mm_movemask_epi8(mask) as u32 | 1 << WIDTH).trailing_zeros() as usize
}

#[inline]
#[target_feature(enable = "sse2")]
fn ones(v: Bytes) -> u64 {
    let pairs = _mm_sub_epi8(v, and(_mm_srli_epi16::<1>(v), splat(0x55)));
    let nibbles = _mm_add_epi8(
        and(pairs, splat(0x33)),
        and(_mm_srli_epi16::<2>(pairs), splat(0x33)),
    );
    let counts = and(
        _mm_add_epi8(nibbles, _mm_srli_epi16::<4>(nibbles)),
        splat(15),
    );
    let sums = _mm_sad_epu8(counts, _mm_setzero_si128());
    (_mm_cvtsi128_si64(sums) + _mm_cvtsi128_si64(_mm_unpackhi_epi64(sums, sums))) as u64
}

#[inline]
#[target_feature(enable = "sse2")]
fn saturating_add(a: Bytes, b: Bytes) -> Bytes {
    _mm_adds_epu8(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn widen(v: Bytes) -> (Halves, Halves) {
    let zero = _mm_setzero_si128();
    (_mm_unpacklo_epi8(v, zero), _mm_unpackhi_epi8(v, zero))
}

#[inline]
#[target_feature(enable = "sse2")]
fn narrow(low: Halves, high: Halves) -> Bytes {
    _mm_packus_epi16(low, high)
}

#[inline]
#[target_feature(enable = "sse2")]
fn alphas(v: Halves) -> Halves {
    _mm_shufflehi_epi16::<0xff>(_mm_shufflelo_epi16::<0xff>(v))
}

#[inline]
#[target_feature(enable = "sse2")]
fn or16(a: Halves, b: Halves) -> Halves {
    _mm_or_si128(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn add16(a: Halves, b: Halves) -> Halves {
    _mm_add_epi16(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn sub16(a: Halves, b: Halves) -> Halves {
    _mm_sub_epi16(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn mul16(a: Halves, b: Halves) -> Halves {
    _mm_mullo_epi16(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn shift8(v: Halves) -> Halves {
    _mm_srli_epi16::<8>(v)
}

#[inline]
#[target_feature(enable = "sse2")]
fn swap16(v: Bytes) -> Bytes {
    _mm_or_si128(_mm_slli_epi32::<16>(v), _mm_srli_epi32::<16>(v))
}

#[inline]
#[target_feature(enable = "sse2")]
fn channel<const SHIFT: i32>(v: Bytes) -> __m128 {
    _mm_cvtepi32_ps(and(_mm_srli_epi32::<SHIFT>(v), splat32(255)))
}

#[inline]
#[target_feature(enable = "sse2")]
fn place<const SHIFT: i32>(v: __m128) -> Bytes {
    _mm_slli_epi32::<SHIFT>(_mm_cvttps_epi32(v))
}

#[inline]
#[target_feature(enable = "sse2")]
fn keep_clear(v: Bytes, other: Bytes) -> Bytes {
    let clear = _mm_cmpeq_epi32(_mm_srli_epi32::<24>(v), _mm_setzero_si128());
    or(and(clear, v), _mm_andnot_si128(clear, other))
}

#[inline]
#[target_feature(enable = "sse2")]
fn splat_single(value: f32) -> __m128 {
    _mm_set1_ps(value)
}

#[inline]
#[target_feature(enable = "sse2")]
fn add_single(a: __m128, b: __m128) -> __m128 {
    _mm_add_ps(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn mul_single(a: __m128, b: __m128) -> __m128 {
    _mm_mul_ps(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn div_single(a: __m128, b: __m128) -> __m128 {
    _mm_div_ps(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn min_single(a: __m128, b: __m128) -> __m128 {
    _mm_min_ps(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn max_single(a: __m128, b: __m128) -> __m128 {
    _mm_max_ps(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn splat_double(value: f64) -> __m128d {
    _mm_set1_pd(value)
}

#[inline]
#[target_feature(enable = "sse2")]
fn add_doubles(a: __m128d, b: __m128d) -> __m128d {
    _mm_add_pd(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn sub_doubles(a: __m128d, b: __m128d) -> __m128d {
    _mm_sub_pd(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn min_doubles(a: __m128d, b: __m128d) -> __m128d {
    _mm_min_pd(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn max_doubles(a: __m128d, b: __m128d) -> __m128d {
    _mm_max_pd(a, b)
}

#[inline]
#[target_feature(enable = "sse2")]
fn abs_doubles(v: __m128d) -> __m128d {
    _mm_andnot_pd(_mm_set1_pd(-0.0), v)
}

#[inline]
#[target_feature(enable = "sse2")]
fn less_than(a: __m128d, b: __m128d) -> u64 {
    _mm_movemask_pd(_mm_cmplt_pd(a, b)) as u64
}

#[inline]
#[target_feature(enable = "sse2")]
fn equals(a: __m128d, b: __m128d) -> u64 {
    _mm_movemask_pd(_mm_cmpeq_pd(a, b)) as u64
}

#[inline]
#[target_feature(enable = "sse2")]
fn within(v: __m128d, low: __m128d, high: __m128d) -> u64 {
    _mm_movemask_pd(_mm_and_pd(_mm_cmpge_pd(v, low), _mm_cmple_pd(v, high))) as u64
}
