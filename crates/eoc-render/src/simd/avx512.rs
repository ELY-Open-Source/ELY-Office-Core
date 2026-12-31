//! Byte and pixel kernels need AVX-512 F and BW. Number kernels need only F.
use std::arch::x86_64::*;

use super::shared::{byte_kernels, number_kernels, utf8_kernel};
use super::{Band, EXACT_LIMIT, InvalidUtf8, Masks, portable, utf8};

const WIDTH: usize = 64;
const LANES: usize = 8;
type Bytes = __m512i;
type Halves = __m512i;

byte_kernels!("avx512f,avx512bw");
utf8_kernel!("avx512f,avx512bw");
number_kernels!("avx512f");

#[inline]
#[target_feature(enable = "avx512f")]
fn load(block: &[u8; WIDTH]) -> Bytes {
    // SAFETY: the array reference covers all 64 bytes and the load has no alignment requirement.
    unsafe { _mm512_loadu_si512(block.as_ptr().cast()) }
}

#[inline]
#[target_feature(enable = "avx512f")]
fn store(block: &mut [u8; WIDTH], v: Bytes) {
    // SAFETY: the exclusive array reference covers all 64 bytes, unaligned stores are allowed.
    unsafe { _mm512_storeu_si512(block.as_mut_ptr().cast(), v) }
}

#[inline]
#[target_feature(enable = "avx512f")]
fn load_words(block: &[u64; 8]) -> Bytes {
    // SAFETY: the array reference covers all 64 bytes and the load has no alignment requirement.
    unsafe { _mm512_loadu_si512(block.as_ptr().cast()) }
}

#[inline]
#[target_feature(enable = "avx512f")]
fn store_words(block: &mut [u64; 8], v: Bytes) {
    // SAFETY: the exclusive array reference covers all 64 bytes, unaligned stores are allowed.
    unsafe { _mm512_storeu_si512(block.as_mut_ptr().cast(), v) }
}

#[inline]
#[target_feature(enable = "avx512f")]
fn load_doubles(block: &[f64; LANES]) -> __m512d {
    // SAFETY: the array reference covers all eight lanes and the load has no alignment requirement.
    unsafe { _mm512_loadu_pd(block.as_ptr()) }
}

#[inline]
#[target_feature(enable = "avx512f")]
fn doubles(v: __m512d) -> [f64; LANES] {
    let mut out = [0.0; LANES];
    // SAFETY: the array has room for all eight lanes and the store has no alignment requirement.
    unsafe { _mm512_storeu_pd(out.as_mut_ptr(), v) };
    out
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn lookup(table: &[u8; 16], index: Bytes) -> Bytes {
    // SAFETY: the array reference covers all 16 bytes and the load has no alignment requirement.
    let row = unsafe { _mm_loadu_si128(table.as_ptr().cast()) };
    _mm512_shuffle_epi8(_mm512_broadcast_i32x4(row), index)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn splat(byte: u8) -> Bytes {
    _mm512_set1_epi8(byte as i8)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn splat16(value: u16) -> Halves {
    _mm512_set1_epi16(value as i16)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn splat32(value: u32) -> Bytes {
    _mm512_set1_epi32(value as i32)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn or(a: Bytes, b: Bytes) -> Bytes {
    _mm512_or_si512(a, b)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn and(a: Bytes, b: Bytes) -> Bytes {
    _mm512_and_si512(a, b)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn xor(a: Bytes, b: Bytes) -> Bytes {
    _mm512_xor_si512(a, b)
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn eq(a: Bytes, b: Bytes) -> __mmask64 {
    _mm512_cmpeq_epi8_mask(a, b)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn join(a: __mmask64, b: __mmask64) -> __mmask64 {
    a | b
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn below(v: Bytes, limit: u8) -> __mmask64 {
    _mm512_cmplt_epu8_mask(v, splat(limit))
}

#[inline]
#[target_feature(enable = "avx512f")]
fn first(mask: __mmask64) -> usize {
    mask.trailing_zeros() as usize
}

#[inline]
#[target_feature(enable = "avx512f")]
fn is_zero(v: Bytes) -> bool {
    _mm512_test_epi32_mask(v, v) == 0
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn is_ascii(v: Bytes) -> bool {
    _mm512_movepi8_mask(v) == 0
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn high_nibbles(v: Bytes) -> Bytes {
    and(_mm512_srli_epi16::<4>(v), splat(15))
}

#[inline]
#[target_feature(enable = "avx512f")]
fn carried(v: Bytes, prior: Bytes) -> Bytes {
    let order = _mm512_setr_epi64(6, 7, 8, 9, 10, 11, 12, 13);
    _mm512_permutex2var_epi64(prior, order, v)
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn previous1(v: Bytes, prior: Bytes) -> Bytes {
    _mm512_alignr_epi8::<15>(v, carried(v, prior))
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn previous2(v: Bytes, prior: Bytes) -> Bytes {
    _mm512_alignr_epi8::<14>(v, carried(v, prior))
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn previous3(v: Bytes, prior: Bytes) -> Bytes {
    _mm512_alignr_epi8::<13>(v, carried(v, prior))
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn ones(v: Bytes) -> u64 {
    const BITS: [u8; 16] = [0, 1, 1, 2, 1, 2, 2, 3, 1, 2, 2, 3, 2, 3, 3, 4];
    let low = lookup(&BITS, and(v, splat(15)));
    let counts = _mm512_add_epi8(low, lookup(&BITS, high_nibbles(v)));
    _mm512_reduce_add_epi64(_mm512_sad_epu8(counts, _mm512_setzero_si512())) as u64
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn saturating_add(a: Bytes, b: Bytes) -> Bytes {
    _mm512_adds_epu8(a, b)
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn saturating_sub(a: Bytes, b: Bytes) -> Bytes {
    _mm512_subs_epu8(a, b)
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn widen(v: Bytes) -> (Halves, Halves) {
    let zero = _mm512_setzero_si512();
    (_mm512_unpacklo_epi8(v, zero), _mm512_unpackhi_epi8(v, zero))
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn narrow(low: Halves, high: Halves) -> Bytes {
    _mm512_packus_epi16(low, high)
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn alphas(v: Halves) -> Halves {
    _mm512_shufflehi_epi16::<0xff>(_mm512_shufflelo_epi16::<0xff>(v))
}

#[inline]
#[target_feature(enable = "avx512f")]
fn or16(a: Halves, b: Halves) -> Halves {
    _mm512_or_si512(a, b)
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn add16(a: Halves, b: Halves) -> Halves {
    _mm512_add_epi16(a, b)
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn sub16(a: Halves, b: Halves) -> Halves {
    _mm512_sub_epi16(a, b)
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn mul16(a: Halves, b: Halves) -> Halves {
    _mm512_mullo_epi16(a, b)
}

#[inline]
#[target_feature(enable = "avx512f,avx512bw")]
fn shift8(v: Halves) -> Halves {
    _mm512_srli_epi16::<8>(v)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn swap16(v: Bytes) -> Bytes {
    _mm512_rol_epi32::<16>(v)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn channel<const SHIFT: u32>(v: Bytes) -> __m512 {
    _mm512_cvtepi32_ps(and(_mm512_srli_epi32::<SHIFT>(v), splat32(255)))
}

#[inline]
#[target_feature(enable = "avx512f")]
fn place<const SHIFT: u32>(v: __m512) -> Bytes {
    _mm512_slli_epi32::<SHIFT>(_mm512_cvttps_epi32(v))
}

#[inline]
#[target_feature(enable = "avx512f")]
fn keep_clear(v: Bytes, other: Bytes) -> Bytes {
    let visible = _mm512_test_epi32_mask(v, splat32(0xff00_0000));
    _mm512_mask_blend_epi32(visible, v, other)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn splat_single(value: f32) -> __m512 {
    _mm512_set1_ps(value)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn add_single(a: __m512, b: __m512) -> __m512 {
    _mm512_add_ps(a, b)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn mul_single(a: __m512, b: __m512) -> __m512 {
    _mm512_mul_ps(a, b)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn div_single(a: __m512, b: __m512) -> __m512 {
    _mm512_div_ps(a, b)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn min_single(a: __m512, b: __m512) -> __m512 {
    _mm512_min_ps(a, b)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn max_single(a: __m512, b: __m512) -> __m512 {
    _mm512_max_ps(a, b)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn splat_double(value: f64) -> __m512d {
    _mm512_set1_pd(value)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn add_doubles(a: __m512d, b: __m512d) -> __m512d {
    _mm512_add_pd(a, b)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn sub_doubles(a: __m512d, b: __m512d) -> __m512d {
    _mm512_sub_pd(a, b)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn min_doubles(a: __m512d, b: __m512d) -> __m512d {
    _mm512_min_pd(a, b)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn max_doubles(a: __m512d, b: __m512d) -> __m512d {
    _mm512_max_pd(a, b)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn abs_doubles(v: __m512d) -> __m512d {
    _mm512_abs_pd(v)
}

#[inline]
#[target_feature(enable = "avx512f")]
fn less_than(a: __m512d, b: __m512d) -> u64 {
    u64::from(_mm512_cmp_pd_mask::<_CMP_LT_OQ>(a, b))
}

#[inline]
#[target_feature(enable = "avx512f")]
fn equals(a: __m512d, b: __m512d) -> u64 {
    u64::from(_mm512_cmp_pd_mask::<_CMP_EQ_OQ>(a, b))
}

#[inline]
#[target_feature(enable = "avx512f")]
fn within(v: __m512d, low: __m512d, high: __m512d) -> u64 {
    let above = _mm512_cmp_pd_mask::<_CMP_GE_OQ>(v, low);
    u64::from(_mm512_mask_cmp_pd_mask::<_CMP_LE_OQ>(above, v, high))
}
