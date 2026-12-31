//! Loop bodies shared by the vector modules. Each module supplies the register operations.

macro_rules! byte_kernels {
    ($feature:tt) => {
        #[target_feature(enable = $feature)]
        pub(in crate::simd) fn xml_run(bytes: &[u8]) -> usize {
            let (blocks, tail) = bytes.as_chunks::<WIDTH>();
            for (index, block) in blocks.iter().enumerate() {
                let v = load(block);
                let angle = eq(or(v, splat(2)), splat(b'>'));
                let quote = eq(or(v, splat(4)), splat(b'&'));
                let other = join(eq(v, splat(b'\'')), eq(v, splat(0xef)));
                let at = first(join(join(angle, quote), join(other, below(v, b' '))));
                if at < WIDTH {
                    return index * WIDTH + at;
                }
            }
            bytes.len() - tail.len() + portable::xml_run(tail)
        }

        #[target_feature(enable = $feature)]
        pub(in crate::simd) fn find_any(bytes: &[u8], needles: &[u8; 5]) -> usize {
            let [a, b, c, d, e] = needles.map(|n| splat(n));
            let (blocks, tail) = bytes.as_chunks::<WIDTH>();
            for (index, block) in blocks.iter().enumerate() {
                let v = load(block);
                let pair = join(eq(v, a), eq(v, b));
                let at = first(join(join(pair, eq(v, c)), join(eq(v, d), eq(v, e))));
                if at < WIDTH {
                    return index * WIDTH + at;
                }
            }
            bytes.len() - tail.len() + portable::find_any(tail, needles)
        }

        #[target_feature(enable = $feature)]
        pub(in crate::simd) fn intersect(dst: &mut [u64], src: &[u64]) {
            let (to, to_tail) = dst.as_chunks_mut::<{ WIDTH / 8 }>();
            let (from, from_tail) = src.as_chunks::<{ WIDTH / 8 }>();
            for (d, s) in to.iter_mut().zip(from) {
                store_words(d, and(load_words(d), load_words(s)));
            }
            portable::intersect(to_tail, from_tail);
        }

        #[target_feature(enable = $feature)]
        pub(in crate::simd) fn count(words: &[u64]) -> u64 {
            let (blocks, tail) = words.as_chunks::<{ WIDTH / 8 }>();
            let total: u64 = blocks.iter().map(|b| ones(load_words(b))).sum();
            total + portable::count(tail)
        }

        #[inline]
        #[target_feature(enable = $feature)]
        fn divide(value: Halves) -> Halves {
            let biased = add16(value, splat16(128));
            shift8(add16(biased, shift8(biased)))
        }

        #[target_feature(enable = $feature)]
        pub(in crate::simd) fn blend(dst: &mut [u8], src: &[u8]) {
            let full = splat16(255);
            let (to, to_tail) = dst.as_chunks_mut::<WIDTH>();
            let (from, from_tail) = src.as_chunks::<WIDTH>();
            for (d, s) in to.iter_mut().zip(from) {
                let ink = load(s);
                let (s0, s1) = widen(ink);
                let (d0, d1) = widen(load(d));
                let low = divide(mul16(d0, sub16(full, alphas(s0))));
                let high = divide(mul16(d1, sub16(full, alphas(s1))));
                store(d, saturating_add(ink, narrow(low, high)));
            }
            portable::blend(to_tail, from_tail);
        }

        #[target_feature(enable = $feature)]
        pub(in crate::simd) fn cover(dst: &mut [u8], src: &[u8]) {
            let full = splat16(255);
            let opaque = splat32(0xff00_0000);
            let (to, to_tail) = dst.as_chunks_mut::<WIDTH>();
            let (from, from_tail) = src.as_chunks::<WIDTH>();
            for (d, s) in to.iter_mut().zip(from) {
                let ink = load(s);
                let (a0, a1) = widen(ink);
                let (a0, a1) = (alphas(a0), alphas(a1));
                let (s0, s1) = widen(or(ink, opaque));
                let (d0, d1) = widen(load(d));
                let low = add16(mul16(s0, a0), mul16(d0, sub16(full, a0)));
                let high = add16(mul16(s1, a1), mul16(d1, sub16(full, a1)));
                store(d, narrow(divide(low), divide(high)));
            }
            portable::cover(to_tail, from_tail);
        }

        #[target_feature(enable = $feature)]
        pub(in crate::simd) fn premultiply(rgba: &mut [u8]) {
            let (keep, _) = widen(splat32(0xff00_0000));
            let (blocks, tail) = rgba.as_chunks_mut::<WIDTH>();
            for block in blocks {
                let (low, high) = widen(load(block));
                let low = divide(mul16(low, or16(alphas(low), keep)));
                let high = divide(mul16(high, or16(alphas(high), keep)));
                store(block, narrow(low, high));
            }
            portable::premultiply(tail);
        }

        /// Quotients below 256 differ from an integer by at least 1/255, far above f32 rounding.
        #[target_feature(enable = $feature)]
        pub(in crate::simd) fn straighten(rgba: &mut [u8]) {
            let full = splat_single(255.0);
            let alpha_bits = splat32(0xff00_0000);
            let (blocks, tail) = rgba.as_chunks_mut::<WIDTH>();
            for block in blocks {
                let v = load(block);
                let alpha = max_single(channel::<24>(v), splat_single(1.0));
                let half = channel::<25>(v);
                let scale = |c| {
                    min_single(
                        div_single(add_single(mul_single(c, full), half), alpha),
                        full,
                    )
                };
                let red = place::<0>(scale(channel::<0>(v)));
                let green = place::<8>(scale(channel::<8>(v)));
                let blue = place::<16>(scale(channel::<16>(v)));
                let out = or(or(red, green), or(blue, and(v, alpha_bits)));
                store(block, keep_clear(v, out));
            }
            portable::straighten(tail);
        }

        #[target_feature(enable = $feature)]
        pub(in crate::simd) fn swap_red_blue(pixels: &mut [u8]) {
            let (blocks, tail) = pixels.as_chunks_mut::<WIDTH>();
            for block in blocks {
                let v = load(block);
                let green_alpha = and(v, splat32(0xff00_ff00));
                let red_blue = and(v, splat32(0x00ff_00ff));
                store(block, or(green_alpha, swap16(red_blue)));
            }
            portable::swap_red_blue(tail);
        }
    };
}

/// Lookup validation by Keiser and Lemire, "Validating UTF-8 In Less Than One Instruction Per Byte".
macro_rules! utf8_kernel {
    ($feature:tt) => {
        #[inline]
        #[target_feature(enable = $feature)]
        fn malformed(v: Bytes, prior: Bytes) -> bool {
            let one = previous1(v, prior);
            let classes = and(
                and(
                    lookup(&utf8::LEAD_HIGH, high_nibbles(one)),
                    lookup(&utf8::LEAD_LOW, and(one, splat(15))),
                ),
                lookup(&utf8::NEXT_HIGH, high_nibbles(v)),
            );
            let third = saturating_sub(previous2(v, prior), splat(0xe0 - 0x80));
            let fourth = saturating_sub(previous3(v, prior), splat(0xf0 - 0x80));
            let expected = and(or(third, fourth), splat(0x80));
            !is_zero(xor(classes, expected))
        }

        #[target_feature(enable = $feature)]
        pub(in crate::simd) fn utf8(bytes: &[u8]) -> Result<(), InvalidUtf8> {
            let blocks = bytes.as_chunks::<WIDTH>().0;
            let mut prior = splat(0);
            let mut plain = true;
            for (index, block) in blocks.iter().enumerate() {
                let v = load(block);
                let ascii = is_ascii(v);
                if !(ascii && plain) && malformed(v, prior) {
                    return portable::utf8_from(bytes, index * WIDTH);
                }
                plain = ascii;
                prior = v;
            }
            portable::utf8_from(bytes, blocks.len() * WIDTH)
        }
    };
}

macro_rules! number_kernels {
    ($feature:tt) => {
        #[target_feature(enable = $feature)]
        pub(in crate::simd) fn compare(values: &[f64], band: Band, out: &mut Masks<'_>) {
            let target = splat_double(band.target);
            let (low, high) = (splat_double(band.low), splat_double(band.high));
            let (blocks, tail) = values.as_chunks::<64>();
            for (index, block) in blocks.iter().enumerate() {
                let (mut less, mut equal, mut near) = (0, 0, 0);
                for (i, part) in block.as_chunks::<LANES>().0.iter().enumerate() {
                    let v = load_doubles(part);
                    less |= less_than(v, target) << (i * LANES);
                    equal |= equals(v, target) << (i * LANES);
                    near |= within(v, low, high) << (i * LANES);
                }
                out.less[index] = less;
                out.equal[index] = equal;
                out.near[index] = near & !equal;
            }
            portable::compare_from(tail, band, out, blocks.len());
        }

        #[target_feature(enable = $feature)]
        pub(in crate::simd) fn exact_sum(values: &[f64], start: f64) -> Option<f64> {
            let round = splat_double(6_755_399_441_055_744.0);
            let zero = splat_double(0.0);
            let (mut sums, mut peak, mut loss) = ([zero; 4], zero, zero);
            let (blocks, tail) = values.as_chunks::<{ 4 * LANES }>();
            for block in blocks {
                for (sum, part) in sums.iter_mut().zip(block.as_chunks::<LANES>().0) {
                    let v = load_doubles(part);
                    let rest = sub_doubles(v, sub_doubles(add_doubles(v, round), round));
                    *sum = add_doubles(*sum, v);
                    peak = max_doubles(peak, abs_doubles(v));
                    loss = max_doubles(loss, abs_doubles(rest));
                }
            }
            let [a, b, c, d] = sums;
            let sum = doubles(add_doubles(add_doubles(a, b), add_doubles(c, d)));
            let within = doubles(peak).iter().all(|&n| n <= EXACT_LIMIT)
                && doubles(loss).iter().all(|&n| n == 0.0);
            portable::finish_sum(sum.iter().sum(), within, tail, start)
        }

        #[target_feature(enable = $feature)]
        pub(in crate::simd) fn extremes(values: &[f64]) -> Option<(f64, f64)> {
            let start = splat_double(*values.first()?);
            let zero = splat_double(0.0);
            let (mut low, mut high, mut probe) = ([start; 2], [start; 2], [zero; 2]);
            let (blocks, tail) = values.as_chunks::<{ 2 * LANES }>();
            for block in blocks {
                for (i, part) in block.as_chunks::<LANES>().0.iter().enumerate() {
                    let v = load_doubles(part);
                    low[i] = min_doubles(low[i], v);
                    high[i] = max_doubles(high[i], v);
                    probe[i] = add_doubles(probe[i], sub_doubles(v, v));
                }
            }
            portable::finish_extremes(
                &doubles(min_doubles(low[0], low[1])),
                &doubles(max_doubles(high[0], high[1])),
                &doubles(add_doubles(probe[0], probe[1])),
                tail,
            )
        }
    };
}

pub(super) use {byte_kernels, number_kernels, utf8_kernel};
