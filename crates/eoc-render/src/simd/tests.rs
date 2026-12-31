use super::*;

mod guard;
mod reference;
#[cfg(any(all(target_arch = "x86_64", windows), target_arch = "aarch64"))]
mod registers;

use guard::Guarded;

const LENGTHS: [usize; 24] = [
    0, 1, 2, 3, 7, 8, 9, 15, 16, 17, 31, 32, 33, 48, 63, 64, 65, 95, 127, 128, 129, 191, 257, 1027,
];

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| (self.next() >> 24) as u8).collect()
    }
}

fn paths() -> Vec<(Backend, Kernels)> {
    let found: Vec<_> = Backend::ALL
        .into_iter()
        .filter_map(|b| Some((b, Kernels::with(b).ok()?)))
        .collect();
    eprintln!(
        "stage=simd_paths {:?}",
        found.iter().map(|p| p.0).collect::<Vec<_>>()
    );
    found
}

/// Runs at both page edges and at every alignment inside a wider buffer.
fn placed<T: guard::Plain + Default>(input: &[T], mut check: impl FnMut(&mut [T])) {
    let mut memory = Guarded::<T>::new();
    check(memory.tail(input));
    check(memory.head(input));
    let mut wide = vec![T::default(); input.len() + 9];
    for shift in 1..9 {
        let slice = &mut wide[shift..shift + input.len()];
        slice.copy_from_slice(input);
        check(slice);
    }
}

fn masks(kernels: &Kernels, values: &[f64], band: Band) -> [Vec<u64>; 3] {
    let words = values.len().div_ceil(64);
    let [mut less, mut equal, mut near] = [(); 3].map(|()| vec![u64::MAX; words]);
    let out = Masks {
        less: &mut less,
        equal: &mut equal,
        near: &mut near,
    };
    kernels.compare(values, band, out);
    [less, equal, near]
}

const BAND: Band = Band {
    target: 10.0,
    low: 9.5,
    high: 10.5,
};

#[test]
fn reference_matches_written_expectations() {
    assert_eq!(reference::xml_run("price & tax"), 6);
    assert_eq!(reference::xml_run("\u{4ef7}\u{683c}\u{ff0c}"), 6);
    assert_eq!(reference::find_any(b"ab;c,d", b",;\r\n\0"), 2);
    assert_eq!(
        reference::digits(b"0000123456789012"),
        Some(123_456_789_012)
    );
    assert_eq!(reference::digits(b"12a"), None);
    assert_eq!(
        reference::utf8(b"ok\xe4\xbb"),
        Err(InvalidUtf8 {
            valid_up_to: 2,
            error_len: None
        })
    );
    assert_eq!(
        reference::utf8(b"ok\xed\xa0\x80"),
        Err(InvalidUtf8 {
            valid_up_to: 2,
            error_len: Some(1)
        })
    );
    assert_eq!(
        reference::compare(&[9.0, 10.0, 10.25, 11.0], BAND),
        [vec![0b0001], vec![0b0010], vec![0b0100]]
    );
    assert_eq!(reference::select(&[1.0, 2.0, 3.0], &[0b101]), [1.0, 3.0]);
    assert_eq!(reference::count(&[0b1011, 1 << 63]), 4);
    assert_eq!(
        reference::sum(&[4e9, 4e9, 1.0], 0.0),
        (8_000_000_001.0, 0.0)
    );
    assert_eq!(reference::extremes(&[3.0, -0.0, 7.5]), Some((0.0, 7.5)));
    let mut pixel = [100, 200, 0, 255];
    reference::blend(&mut pixel, &[64, 0, 128, 128]);
    assert_eq!(pixel, [114, 100, 128, 255]);
    let mut pixel = [128, 64, 1, 128];
    reference::cover(&mut pixel, &[0, 255, 0, 128]);
    assert_eq!(pixel, [64, 160, 0, 192]);
    let mut pixel = [255, 127, 1, 128];
    reference::premultiply(&mut pixel);
    assert_eq!(pixel, [128, 64, 1, 128]);
    reference::straighten(&mut pixel);
    assert_eq!(pixel, [255, 128, 2, 128]);
    reference::swap_red_blue(&mut pixel);
    assert_eq!(pixel, [2, 128, 255, 128]);
}

#[test]
fn byte_scans_find_the_same_position_on_every_path() {
    let needles = b",\"\r\n\0";
    for (backend, kernels) in paths() {
        for len in LENGTHS {
            let plain = vec![b'x'; len];
            let mut stops: Vec<usize> = (0..len.min(70)).collect();
            stops.extend(len.checked_sub(1));
            for stop in stops.into_iter().map(Some).chain([None]) {
                for &mark in b",\"\n\0&<>'\x1f\x7f" {
                    let mut input = plain.clone();
                    if let Some(at) = stop {
                        input[at] = mark;
                    }
                    let mut memory = Guarded::new();
                    let input = memory.tail(&input);
                    let text = std::str::from_utf8(input).unwrap();
                    assert_eq!(
                        kernels.find_any(input, needles),
                        reference::find_any(input, needles),
                        "{backend:?} {len} {stop:?}"
                    );
                    assert_eq!(
                        kernels.xml_run(text),
                        reference::xml_run(text),
                        "{backend:?} {len} {stop:?} {mark}"
                    );
                }
            }
            placed(&plain, |input| {
                assert_eq!(kernels.find_any(input, needles), len);
                assert_eq!(kernels.xml_run(std::str::from_utf8(input).unwrap()), len);
            });
        }
        for byte in 0..=255 {
            let mut input = [b'x'; 80];
            input[37] = byte;
            assert_eq!(
                kernels.find_any(&input, needles),
                reference::find_any(&input, needles)
            );
        }
        for c in (0..0x11_0000).step_by(7).filter_map(char::from_u32) {
            let text = format!("{}{c}{}", "x".repeat(14), "y".repeat(60));
            assert_eq!(kernels.xml_run(&text), reference::xml_run(&text), "{c:?}");
        }
    }
}

#[test]
fn utf8_reports_one_error_position_for_whole_and_split_input() {
    const EDGES: [u8; 24] = [
        0x00, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xc1, 0xc2, 0xdf, 0xe0, 0xe1, 0xec,
        0xed, 0xee, 0xef, 0xf0, 0xf1, 0xf3, 0xf4, 0xf5, 0xff,
    ];
    let found = paths();
    let check = |input: &[u8]| {
        let expected = reference::utf8(input);
        let std = std::str::from_utf8(input).map_err(|e| InvalidUtf8 {
            valid_up_to: e.valid_up_to(),
            error_len: e.error_len(),
        });
        assert_eq!(std.map(|_| ()), expected);
        for (backend, kernels) in &found {
            let result = kernels.utf8(input);
            assert_eq!(result.map(|_| ()), expected, "{backend:?} {input:x?}");
            if let Ok(text) = result {
                assert_eq!(text.as_ptr(), input.as_ptr());
                assert_eq!(text.len(), input.len());
            }
        }
    };
    for index in 0..EDGES.len().pow(4) {
        let mut input = [b'a'; 72];
        let at = [13, 29, 61, 62, 63][index % 5];
        let mut rest = index;
        for slot in &mut input[at..at + 4] {
            *slot = EDGES[rest % EDGES.len()];
            rest /= EDGES.len();
        }
        check(&input);
    }
    let text = "a\u{e9}\u{4ef7}\u{1f600}".repeat(40);
    for len in 0..text.len().min(300) {
        placed(&text.as_bytes()[..len], |input| check(input));
    }
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for _ in 0..4000 {
        let mut input = text.as_bytes().to_vec();
        for _ in 0..random.next() % 3 {
            let at = random.next() as usize % input.len();
            input[at] = random.next() as u8;
        }
        check(&input);
        for (backend, kernels) in &found {
            let cut = random.next() as usize % input.len();
            let (consumed, broken) = match kernels.utf8(&input[..cut]) {
                Ok(_) => (cut, false),
                Err(e) => (e.valid_up_to, e.error_len.is_some()),
            };
            let split = if broken {
                Err(consumed)
            } else {
                kernels
                    .utf8(&input[consumed..])
                    .map(|_| ())
                    .map_err(|e| consumed + e.valid_up_to)
            };
            let whole = reference::utf8(&input).map_err(|e| e.valid_up_to);
            assert_eq!(split, whole, "{backend:?} {cut}");
        }
    }
}

#[test]
fn digit_runs_keep_value_and_refuse_every_other_byte() {
    assert_eq!(digits(b""), None);
    assert_eq!(digits(b"12345678901234567"), None);
    assert_eq!(digits(b"9999999999999999"), Some(9_999_999_999_999_999));
    let mut random = Random(7);
    for len in 1..=16 {
        for _ in 0..50 {
            let run: Vec<u8> = random.bytes(len).iter().map(|b| b'0' + b % 10).collect();
            placed(&run, |input| {
                assert_eq!(digits(input), reference::digits(input));
            });
        }
        for at in 0..len {
            for byte in 0..=255 {
                let mut run = vec![b'7'; len];
                run[at] = byte;
                assert_eq!(digits(&run), reference::digits(&run), "{run:?}");
            }
        }
    }
}

#[test]
fn numeric_filters_agree_bit_for_bit() {
    let mut random = Random(11);
    let special = [
        10.0,
        10.0f64.next_up(),
        10.0f64.next_down(),
        9.5,
        10.5,
        0.0,
        -0.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::MIN_POSITIVE / 2.0,
    ];
    for (backend, kernels) in paths() {
        for len in LENGTHS {
            let values: Vec<f64> = (0..len)
                .map(|_| match random.next() % 3 {
                    0 => special[random.next() as usize % special.len()],
                    _ => (random.next() % 200) as f64 / 10.0,
                })
                .collect();
            placed(&values, |input| {
                let found = masks(&kernels, input, BAND);
                assert_eq!(found, reference::compare(input, BAND), "{backend:?} {len}");
                for mask in found {
                    let mut out = vec![-1.0];
                    select(input, &mask, &mut out);
                    let bits = |v: &[f64]| v.iter().map(|n| n.to_bits()).collect::<Vec<_>>();
                    assert_eq!(out[0], -1.0);
                    assert_eq!(bits(&out[1..]), bits(&reference::select(input, &mask)));
                }
            });
            let words: Vec<u64> = (0..len).map(|_| random.next()).collect();
            let other: Vec<u64> = (0..len).map(|_| random.next()).collect();
            placed(&words, |input| {
                assert_eq!(kernels.count(input), reference::count(input));
                kernels.intersect(input, &other);
                for ((found, a), b) in input.iter().zip(&words).zip(&other) {
                    assert_eq!(*found, a & b);
                }
            });
        }
        let dense: Vec<f64> = (0..130).map(f64::from).collect();
        for mask in [[0; 3], [u64::MAX, u64::MAX, 3], [1 << 63, 1, 2]] {
            let mut out = Vec::new();
            select(&dense, &mask, &mut out);
            assert_eq!(out, reference::select(&dense, &mask));
        }
    }
}

#[test]
fn exact_sums_exceed_32_bits_and_refuse_anything_that_could_round() {
    let mut random = Random(13);
    let limit = EXACT_LIMIT;
    for (backend, kernels) in paths() {
        for len in LENGTHS.into_iter().chain([4095, 4096, 4097, 9000]) {
            let values: Vec<f64> = (0..len)
                .map(|_| (random.next() % (1 << 41)) as f64 - limit)
                .collect();
            let start = (random.next() % 1000) as f64 - 500.0;
            placed(&values[..len.min(2000)], |input| {
                let (total, residual) = reference::sum(input, start);
                let found = kernels.exact_sum(input, start).unwrap();
                assert_eq!(found.to_bits(), total.to_bits(), "{backend:?} {len}");
                assert_eq!(residual, 0.0);
            });
            let total = kernels.exact_sum(&values, start);
            assert_eq!(total, Some(reference::sum(&values, start).0));
        }
        let peak = vec![limit; 4096];
        assert_eq!(kernels.exact_sum(&peak, 0.0), Some(4096.0 * limit));
        assert_eq!(
            kernels.exact_sum(&[-0.0; 40], 0.0).map(f64::to_bits),
            Some(0)
        );
        for len in [1, 5, 33, 70, 200] {
            for at in [0, len / 2, len - 1] {
                for bad in [
                    0.1,
                    -2.5,
                    limit + 1.0,
                    -limit - 1.0,
                    1e300,
                    f64::MIN_POSITIVE,
                    f64::NAN,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                ] {
                    let mut values = vec![3.0; len];
                    values[at] = bad;
                    let found = kernels.exact_sum(&values, 0.0);
                    assert_eq!(found, None, "{backend:?} {len} {at} {bad}");
                }
            }
        }
        for start in [0.5, 1e18, f64::NAN, f64::INFINITY] {
            assert_eq!(kernels.exact_sum(&[1.0; 40], start), None);
        }
    }
}

#[test]
fn extremes_ignore_lane_order_and_refuse_non_finite_values() {
    let mut random = Random(17);
    for (backend, kernels) in paths() {
        for len in LENGTHS {
            let values: Vec<f64> = (0..len)
                .map(|_| f64::from(random.next() as i32) / 8.0)
                .collect();
            placed(&values, |input| {
                assert_eq!(
                    kernels.extremes(input),
                    reference::extremes(input),
                    "{backend:?}"
                );
            });
            let zeros: Vec<f64> = (0..len)
                .map(|i| if i % 2 == 0 { -0.0 } else { 0.0 })
                .collect();
            let bits = |r: Option<(f64, f64)>| r.map(|(a, b)| (a.to_bits(), b.to_bits()));
            assert_eq!(
                bits(kernels.extremes(&zeros)),
                bits(reference::extremes(&zeros))
            );
            for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                for at in 0..len.min(40) {
                    let mut values = values.clone();
                    values[at] = bad;
                    assert_eq!(kernels.extremes(&values), None, "{backend:?} {len} {at}");
                }
            }
        }
    }
}

type InPlace = (fn(&Kernels, &mut [u8]), fn(&mut [u8]));
type Layered = (fn(&Kernels, &mut [u8], &[u8]), fn(&mut [u8], &[u8]));

#[test]
fn pixels_match_for_every_channel_and_alpha() {
    let in_place: [InPlace; 3] = [
        (Kernels::premultiply, reference::premultiply),
        (Kernels::straighten, reference::straighten),
        (Kernels::swap_red_blue, reference::swap_red_blue),
    ];
    let layered: [Layered; 2] = [
        (Kernels::blend, reference::blend),
        (Kernels::cover, reference::cover),
    ];
    let every: Vec<u8> = (0..=0xffffu32)
        .flat_map(|n| [n as u8, !n as u8, (n as u8).rotate_left(3), (n >> 8) as u8])
        .collect();
    let mut random = Random(19);
    let noise = random.bytes(every.len());
    for (backend, kernels) in paths() {
        for (run, expected) in in_place {
            let (mut found, mut plain) = (every.clone(), every.clone());
            run(&kernels, &mut found);
            expected(&mut plain);
            assert!(found == plain, "{backend:?}");
            for len in LENGTHS {
                placed(&noise[..len * 4], |input| {
                    let mut plain = input.to_vec();
                    run(&kernels, input);
                    expected(&mut plain);
                    assert_eq!(input, plain, "{backend:?} {len}");
                });
            }
        }
        for (run, expected) in layered {
            for (back, front) in [(&every, &noise), (&noise, &every)] {
                let (mut found, mut plain) = (back.clone(), back.clone());
                run(&kernels, &mut found, front);
                expected(&mut plain, front);
                assert!(found == plain, "{backend:?}");
            }
            for len in LENGTHS {
                let mut memory = Guarded::new();
                let front = memory.tail(&every[1024..1024 + len * 4]);
                placed(&noise[..len * 4], |input| {
                    let mut plain = input.to_vec();
                    run(&kernels, input, front);
                    expected(&mut plain, front);
                    assert_eq!(input, plain, "{backend:?} {len}");
                });
            }
        }
    }
}

#[test]
fn mismatched_buffers_are_refused_before_any_write() {
    let refused = |run: fn(&Kernels, &mut [u8])| {
        for (_, kernels) in paths() {
            let result = std::panic::catch_unwind(|| {
                let mut dst = [9; 70];
                run(&kernels, &mut dst);
            });
            assert!(result.is_err());
        }
    };
    refused(|k, dst| k.premultiply(dst));
    refused(|k, dst| k.blend(&mut dst[..64], &[0; 60]));
    refused(|k, dst| k.cover(&mut dst[..64], &[]));
    refused(|_, _| select(&[1.0; 65], &[1], &mut Vec::new()));
    refused(|k, _| k.intersect(&mut [1, 2], &[1]));
}

#[test]
fn threads_and_forced_paths_give_one_result() {
    let values: Vec<f64> = (0..20_000).map(|n| f64::from(n % 977) * 4e6).collect();
    let expected = reference::sum(&values, 0.0).0;
    for backend in Backend::ALL {
        match (Kernels::with(backend), Kernels::force(Some(backend))) {
            (Ok(kernels), Ok(())) => {
                assert_eq!(kernels.path(Operator::FindAny), backend);
                assert_eq!(Kernels::active().path(Operator::FindAny), backend);
                std::thread::scope(|scope| {
                    for _ in 0..4 {
                        scope.spawn(|| {
                            let found = Kernels::active().exact_sum(&values, 0.0);
                            assert_eq!(found, Some(expected));
                        });
                    }
                });
            }
            (Err(a), Err(b)) => {
                assert_eq!(a, b);
                assert_eq!(a.backend, backend);
            }
            other => panic!("{other:?}"),
        }
    }
    Kernels::force(None).unwrap();
    for operator in Operator::ALL {
        let path = Kernels::active().path(operator);
        assert!(path.check().is_ok() && !matches!(path, Backend::Avx512 | Backend::Assembly));
    }
}
