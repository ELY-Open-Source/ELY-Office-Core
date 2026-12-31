//! Interleaved operator timings. Run on an idle release build with `--ignored --nocapture`.
use std::hint::black_box;
use std::time::Instant;

use eoc_render::simd::{Backend, Band, Kernels, Masks, digits, select};

const ROUNDS: usize = 301;

type InPlace = fn(&Kernels, &mut [u8]);

struct Case<'a> {
    name: &'a str,
    size: usize,
    run: &'a mut dyn FnMut(Option<&Kernels>),
}

/// None selects the standard library or the loop the kernel replaced.
fn measure(case: Case<'_>) {
    let found: Vec<_> = Backend::ALL
        .into_iter()
        .filter_map(|backend| Some((backend, Kernels::with(backend).ok()?)))
        .collect();
    let repeat = (100_000 / case.size.max(16)).max(1);
    let mut times = vec![Vec::with_capacity(ROUNDS); found.len() + 1];
    for round in 0..ROUNDS {
        for step in 0..times.len() {
            let slot = (round + step) % times.len();
            let kernels = slot.checked_sub(1).map(|at| &found[at].1);
            let start = Instant::now();
            for _ in 0..repeat {
                (case.run)(kernels);
            }
            times[slot].push(start.elapsed().as_nanos() as f64 / repeat as f64);
        }
    }
    let names = std::iter::once("Before".to_owned())
        .chain(found.iter().map(|(backend, _)| format!("{backend:?}")));
    print!("{:<12} {:>8}", case.name, case.size);
    for (name, mut times) in names.zip(times) {
        times.sort_by(f64::total_cmp);
        print!("  {name}={:.1}ns", times[ROUNDS / 2]);
    }
    println!();
}

#[test]
#[ignore = "timing on an idle release build"]
fn measure_operators() {
    for size in [8usize, 32, 100, 1000, 64 * 1024] {
        let plain = "abcd efg".repeat(size / 8 + 1)[..size].to_owned();
        let mixed = "ab\u{4ef7}\u{683c}cd\u{e9} ".repeat(size / 12 + 1);
        let mixed = &mixed[..mixed.floor_char_boundary(size)];
        measure(Case {
            name: "xml_run",
            size,
            run: &mut |kernels| {
                let text = black_box(plain.as_str());
                black_box(match kernels {
                    Some(k) => k.xml_run(text),
                    None => text
                        .bytes()
                        .position(|b| b < b' ' || matches!(b, b'&' | b'<' | b'>' | b'"' | b'\''))
                        .unwrap_or(text.len()),
                });
            },
        });
        measure(Case {
            name: "find_any",
            size,
            run: &mut |kernels| {
                let bytes = black_box(plain.as_bytes());
                black_box(match kernels {
                    Some(k) => k.find_any(bytes, b",\"\r\n\0"),
                    None => bytes
                        .iter()
                        .position(|b| matches!(b, b',' | b'"' | b'\r' | b'\n' | 0))
                        .unwrap_or(bytes.len()),
                });
            },
        });
        for (name, text) in [("utf8_ascii", plain.as_str()), ("utf8_mixed", mixed)] {
            measure(Case {
                name,
                size,
                run: &mut |kernels| {
                    let bytes = black_box(text.as_bytes());
                    black_box(match kernels {
                        Some(k) => k.utf8(bytes).is_ok(),
                        None => std::str::from_utf8(bytes).is_ok(),
                    });
                },
            });
        }
    }
    for size in [1usize, 4, 8, 12, 16] {
        let number = &"9071234567890123"[..size];
        measure(Case {
            name: "digits",
            size,
            run: &mut |kernels| {
                let text = black_box(number);
                black_box(match kernels {
                    Some(_) => digits(text.as_bytes()).map(|n| n as f64),
                    None => text.parse::<f64>().ok(),
                });
            },
        });
    }
    for size in [4usize, 32, 256, 4096] {
        let values: Vec<f64> = (0..size).map(|n| (n * 7919 % 1000) as f64).collect();
        let band = Band {
            target: 500.0,
            low: 499.999,
            high: 500.001,
        };
        let words = size.div_ceil(64);
        let [mut less, mut equal, mut near] = [(); 3].map(|()| vec![0u64; words]);
        measure(Case {
            name: "compare",
            size,
            run: &mut |kernels| {
                let values = black_box(values.as_slice());
                if let Some(k) = kernels {
                    let out = Masks {
                        less: &mut less,
                        equal: &mut equal,
                        near: &mut near,
                    };
                    k.compare(values, band, out);
                } else {
                    for (word, block) in less.iter_mut().zip(values.chunks(64)) {
                        *word = block
                            .iter()
                            .enumerate()
                            .fold(0, |w, (i, &n)| w | u64::from(n < band.target) << i);
                    }
                }
                black_box(&less);
            },
        });
        let mask: Vec<u64> = (0..words as u64)
            .map(|n| (n + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15))
            .map(|n| if size < 64 { n & ((1 << size) - 1) } else { n })
            .collect();
        let mut out = Vec::with_capacity(size);
        measure(Case {
            name: "select",
            size,
            run: &mut |kernels| {
                out.clear();
                let values = black_box(values.as_slice());
                match kernels {
                    Some(_) => select(values, &mask, &mut out),
                    None => out.extend(
                        (0..size)
                            .filter(|i| mask[i / 64] >> (i % 64) & 1 == 1)
                            .map(|i| values[i]),
                    ),
                }
                black_box(&out);
            },
        });
        measure(Case {
            name: "count",
            size,
            run: &mut |kernels| {
                let words = black_box(mask.as_slice());
                black_box(match kernels {
                    Some(k) => k.count(words),
                    None => words.iter().map(|w| u64::from(w.count_ones())).sum(),
                });
            },
        });
        measure(Case {
            name: "exact_sum",
            size,
            run: &mut |kernels| {
                let values = black_box(values.as_slice());
                black_box(match kernels {
                    Some(k) => k.exact_sum(values, 0.0),
                    None => {
                        let (mut total, mut residual) = (0.0f64, 0.0);
                        for &n in values {
                            let next = total + n;
                            residual += if total.abs() >= n.abs() {
                                (total - next) + n
                            } else {
                                (n - next) + total
                            };
                            total = next;
                        }
                        Some(total + residual)
                    }
                });
            },
        });
        measure(Case {
            name: "extremes",
            size,
            run: &mut |kernels| {
                let values = black_box(values.as_slice());
                black_box(match kernels {
                    Some(k) => k.extremes(values),
                    None => values.iter().fold(None, |range, &n| {
                        let (low, high) = range.unwrap_or((n, n));
                        Some((f64::min(low, n), f64::max(high, n)))
                    }),
                });
            },
        });
    }
    for pixels in [1usize, 4, 16, 100, 1920, 100_000] {
        let front: Vec<u8> = (0..pixels * 4).map(|n| (n * 31 % 251) as u8).collect();
        let mut back = vec![200u8; pixels * 4];
        measure(Case {
            name: "blend",
            size: pixels,
            run: &mut |kernels| {
                let front = black_box(front.as_slice());
                if let Some(k) = kernels {
                    k.blend(&mut back, front);
                } else {
                    for (d, s) in back
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(front.as_chunks::<4>().0)
                    {
                        let rest = 255 - u16::from(s[3]);
                        for (d, s) in d.iter_mut().zip(s) {
                            *d = s.saturating_add(((u16::from(*d) * rest + 127) / 255) as u8);
                        }
                    }
                }
                black_box(&back);
            },
        });
        let in_place: [(&str, InPlace); 3] = [
            ("premultiply", Kernels::premultiply),
            ("straighten", Kernels::straighten),
            ("swap", Kernels::swap_red_blue),
        ];
        measure(Case {
            name: "cover",
            size: pixels,
            run: &mut |kernels| {
                let portable = Kernels::with(Backend::Portable).unwrap();
                kernels
                    .unwrap_or(&portable)
                    .cover(&mut back, black_box(&front));
                black_box(&back);
            },
        });
        for (name, run) in in_place {
            measure(Case {
                name,
                size: pixels,
                run: &mut |kernels| {
                    let portable = Kernels::with(Backend::Portable).unwrap();
                    run(kernels.unwrap_or(&portable), black_box(&mut back));
                },
            });
        }
    }
}
