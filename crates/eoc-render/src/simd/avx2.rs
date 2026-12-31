use std::arch::x86_64::*;

use super::shared::{byte_kernels, number_kernels, utf8_kernel};
use super::{Band, EXACT_LIMIT, InvalidUtf8, Masks, portable, utf8};

const WIDTH: usize = 32;
const LANES: usize = 4;
type Bytes = __m256i;
type Halves = __m256i;

byte_kernels!("avx2");
utf8_kernel!("avx2");
number_kernels!("avx2");

#[inline]
#[target_feature(enable = "avx2")]
fn load(block: &[u8; WIDTH]) -> Bytes {
    // SAFETY: the array reference covers all 32 bytes and the load has no alignment requirement.
    unsafe { _mm256_loadu_si256(block.as_ptr().cast()) }
}

#[inline]
#[target_feature(enable = "avx2")]
fn store(block: &mut [u8; WIDTH], v: Bytes) {
    // SAFETY: the exclusive array reference covers all 32 bytes, unaligned stores are allowed.
    unsafe { _mm256_storeu_si256(block.as_mut_ptr().cast(), v) }
}

#[inline]
#[target_feature(enable = "avx2")]
fn load_words(block: &[u64; 4]) -> Bytes {
    // SAFETY: the array reference covers all 32 bytes and the load has no alignment requirement.
    unsafe { _mm256_loadu_si256(block.as_ptr().cast()) }
}

#[inline]
#[target_feature(enable = "avx2")]
fn store_words(block: &mut [u64; 4], v: Bytes) {
    // SAFETY: the exclusive array reference covers all 32 bytes, unaligned stores are allowed.
    unsafe { _mm256_storeu_si256(block.as_mut_ptr().cast(), v) }
}

#[inline]
#[target_feature(enable = "avx2")]
fn load_doubles(block: &[f64; LANES]) -> __m256d {
    // SAFETY: the array reference covers all four lanes and the load has no alignment requirement.
    unsafe { _mm256_loadu_pd(block.as_ptr()) }
}

#[inline]
#[target_feature(enable = "avx2")]
fn doubles(v: __m256d) -> [f64; LANES] {
    let mut out = [0.0; LANES];
    // SAFETY: the array has room for all four lanes and the store has no alignment requirement.
    unsafe { _mm256_storeu_pd(out.as_mut_ptr(), v) };
    out
}

#[inline]
#[target_feature(enable = "avx2")]
fn lookup(table: &[u8; 16], index: Bytes) -> Bytes {
    // SAFETY: the array reference covers all 16 bytes and the load has no alignment requirement.
    let row = unsafe { _mm_loadu_si128(table.as_ptr().cast()) };
    _mm256_shuffle_epi8(_mm256_broadcastsi128_si256(row), index)
}

#[inline]
#[target_feature(enable = "avx2")]
fn splat(byte: u8) -> Bytes {
    _mm256_set1_epi8(byte as i8)
}

#[inline]
#[target_feature(enable = "avx2")]
fn splat16(value: u16) -> Halves {
    _mm256_set1_epi16(value as i16)
}

#[inline]
#[target_feature(enable = "avx2")]
fn splat32(value: u32) -> Bytes {
    _mm256_set1_epi32(value as i32)
}

#[inline]
#[target_feature(enable = "avx2")]
fn or(a: Bytes, b: Bytes) -> Bytes {
    _mm256_or_si256(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn and(a: Bytes, b: Bytes) -> Bytes {
    _mm256_and_si256(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn xor(a: Bytes, b: Bytes) -> Bytes {
    _mm256_xor_si256(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn eq(a: Bytes, b: Bytes) -> Bytes {
    _mm256_cmpeq_epi8(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn join(a: Bytes, b: Bytes) -> Bytes {
    _mm256_or_si256(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn below(v: Bytes, limit: u8) -> Bytes {
    _mm256_cmpeq_epi8(_mm256_min_epu8(v, splat(limit - 1)), v)
}

#[inline]
#[target_feature(enable = "avx2")]
fn first(mask: Bytes) -> usize {
    (u64::from(_mm256_movemask_epi8(mask) as u32) | 1 << WIDTH).trailing_zeros() as usize
}

#[inline]
#[target_feature(enable = "avx2")]
fn is_zero(v: Bytes) -> bool {
    _mm256_testz_si256(v, v) == 1
}

#[inline]
#[target_feature(enable = "avx2")]
fn is_ascii(v: Bytes) -> bool {
    _mm256_movemask_epi8(v) == 0
}

#[inline]
#[target_feature(enable = "avx2")]
fn high_nibbles(v: Bytes) -> Bytes {
    and(_mm256_srli_epi16::<4>(v), splat(15))
}

#[inline]
#[target_feature(enable = "avx2")]
fn previous1(v: Bytes, prior: Bytes) -> Bytes {
    _mm256_alignr_epi8::<15>(v, _mm256_permute2x128_si256::<0x21>(prior, v))
}

#[inline]
#[target_feature(enable = "avx2")]
fn previous2(v: Bytes, prior: Bytes) -> Bytes {
    _mm256_alignr_epi8::<14>(v, _mm256_permute2x128_si256::<0x21>(prior, v))
}

#[inline]
#[target_feature(enable = "avx2")]
fn previous3(v: Bytes, prior: Bytes) -> Bytes {
    _mm256_alignr_epi8::<13>(v, _mm256_permute2x128_si256::<0x21>(prior, v))
}

#[inline]
#[target_feature(enable = "avx2")]
fn ones(v: Bytes) -> u64 {
    const BITS: [u8; 16] = [0, 1, 1, 2, 1, 2, 2, 3, 1, 2, 2, 3, 2, 3, 3, 4];
    let low = lookup(&BITS, and(v, splat(15)));
    let counts = _mm256_add_epi8(low, lookup(&BITS, high_nibbles(v)));
    let sums = _mm256_sad_epu8(counts, _mm256_setzero_si256());
    let halves = _mm_add_epi64(
        _mm256_castsi256_si128(sums),
        _mm256_extracti128_si256::<1>(sums),
    );
    (_mm_cvtsi128_si64(halves) + _mm_extract_epi64::<1>(halves)) as u64
}

#[inline]
#[target_feature(enable = "avx2")]
fn saturating_add(a: Bytes, b: Bytes) -> Bytes {
    _mm256_adds_epu8(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn saturating_sub(a: Bytes, b: Bytes) -> Bytes {
    _mm256_subs_epu8(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn widen(v: Bytes) -> (Halves, Halves) {
    let zero = _mm256_setzero_si256();
    (_mm256_unpacklo_epi8(v, zero), _mm256_unpackhi_epi8(v, zero))
}

#[inline]
#[target_feature(enable = "avx2")]
fn narrow(low: Halves, high: Halves) -> Bytes {
    _mm256_packus_epi16(low, high)
}

#[inline]
#[target_feature(enable = "avx2")]
fn alphas(v: Halves) -> Halves {
    _mm256_shufflehi_epi16::<0xff>(_mm256_shufflelo_epi16::<0xff>(v))
}

#[inline]
#[target_feature(enable = "avx2")]
fn or16(a: Halves, b: Halves) -> Halves {
    _mm256_or_si256(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn add16(a: Halves, b: Halves) -> Halves {
    _mm256_add_epi16(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn sub16(a: Halves, b: Halves) -> Halves {
    _mm256_sub_epi16(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn mul16(a: Halves, b: Halves) -> Halves {
    _mm256_mullo_epi16(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn shift8(v: Halves) -> Halves {
    _mm256_srli_epi16::<8>(v)
}

#[inline]
#[target_feature(enable = "avx2")]
fn swap16(v: Bytes) -> Bytes {
    _mm256_or_si256(_mm256_slli_epi32::<16>(v), _mm256_srli_epi32::<16>(v))
}

#[inline]
#[target_feature(enable = "avx2")]
fn channel<const SHIFT: i32>(v: Bytes) -> __m256 {
    _mm256_cvtepi32_ps(and(_mm256_srli_epi32::<SHIFT>(v), splat32(255)))
}

#[inline]
#[target_feature(enable = "avx2")]
fn place<const SHIFT: i32>(v: __m256) -> Bytes {
    _mm256_slli_epi32::<SHIFT>(_mm256_cvttps_epi32(v))
}

#[inline]
#[target_feature(enable = "avx2")]
fn keep_clear(v: Bytes, other: Bytes) -> Bytes {
    let clear = _mm256_cmpeq_epi32(_mm256_srli_epi32::<24>(v), _mm256_setzero_si256());
    _mm256_blendv_epi8(other, v, clear)
}

#[inline]
#[target_feature(enable = "avx2")]
fn splat_single(value: f32) -> __m256 {
    _mm256_set1_ps(value)
}

#[inline]
#[target_feature(enable = "avx2")]
fn add_single(a: __m256, b: __m256) -> __m256 {
    _mm256_add_ps(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn mul_single(a: __m256, b: __m256) -> __m256 {
    _mm256_mul_ps(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn div_single(a: __m256, b: __m256) -> __m256 {
    _mm256_div_ps(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn min_single(a: __m256, b: __m256) -> __m256 {
    _mm256_min_ps(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn max_single(a: __m256, b: __m256) -> __m256 {
    _mm256_max_ps(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn splat_double(value: f64) -> __m256d {
    _mm256_set1_pd(value)
}

#[inline]
#[target_feature(enable = "avx2")]
fn add_doubles(a: __m256d, b: __m256d) -> __m256d {
    _mm256_add_pd(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn sub_doubles(a: __m256d, b: __m256d) -> __m256d {
    _mm256_sub_pd(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn min_doubles(a: __m256d, b: __m256d) -> __m256d {
    _mm256_min_pd(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn max_doubles(a: __m256d, b: __m256d) -> __m256d {
    _mm256_max_pd(a, b)
}

#[inline]
#[target_feature(enable = "avx2")]
fn abs_doubles(v: __m256d) -> __m256d {
    _mm256_andnot_pd(_mm256_set1_pd(-0.0), v)
}

#[inline]
#[target_feature(enable = "avx2")]
fn less_than(a: __m256d, b: __m256d) -> u64 {
    _mm256_movemask_pd(_mm256_cmp_pd::<_CMP_LT_OQ>(a, b)) as u64
}

#[inline]
#[target_feature(enable = "avx2")]
fn equals(a: __m256d, b: __m256d) -> u64 {
    _mm256_movemask_pd(_mm256_cmp_pd::<_CMP_EQ_OQ>(a, b)) as u64
}

#[inline]
#[target_feature(enable = "avx2")]
fn within(v: __m256d, low: __m256d, high: __m256d) -> u64 {
    let above = _mm256_cmp_pd::<_CMP_GE_OQ>(v, low);
    _mm256_movemask_pd(_mm256_and_pd(above, _mm256_cmp_pd::<_CMP_LE_OQ>(v, high))) as u64
}
