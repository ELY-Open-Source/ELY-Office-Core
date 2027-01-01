#![allow(unexpected_cfgs)]
#![cfg_attr(fuzzing, no_main, allow(dead_code, unused_imports))]

#[path = "robust/clips.rs"]
mod clips;
#[path = "robust/container.rs"]
mod container;
#[path = "robust/entries.rs"]
mod entries;
#[cfg(fuzzing)]
#[path = "robust/fuzz.rs"]
mod fuzz;
#[path = "robust/guard.rs"]
mod guard;
#[path = "robust/images.rs"]
mod images;
#[path = "robust/legacy.rs"]
mod legacy;
#[path = "robust/mutate.rs"]
mod mutate;
#[path = "robust/observe.rs"]
mod observe;
#[path = "robust/odf.rs"]
mod odf;
#[path = "robust/ooxml.rs"]
mod ooxml;
#[path = "robust/packages.rs"]
mod packages;
#[path = "robust/ranges.rs"]
mod ranges;
#[path = "robust/rng.rs"]
mod rng;
#[path = "robust/run.rs"]
mod run;
#[path = "robust/shows.rs"]
mod shows;
#[path = "robust/snippets.rs"]
mod snippets;
#[path = "robust/streams.rs"]
mod streams;
#[path = "robust/support.rs"]
mod support;
#[path = "robust/targets.rs"]
mod targets;

use entries::ENTRIES;
use targets::TARGETS;

fn check(part: usize) {
    let failures: Vec<_> = TARGETS
        .iter()
        .skip(part)
        .step_by(PARTS)
        .flat_map(|target| {
            let mut failures = run::corpus(target);
            failures.extend(run::seeds(target, 0..PER_COMMIT).failures);
            failures
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const PARTS: usize = 4;
const PER_COMMIT: u64 = 12;

#[test]
fn corpus_and_fixed_seeds_hold_1() {
    check(0);
}

#[test]
fn corpus_and_fixed_seeds_hold_2() {
    check(1);
}

#[test]
fn corpus_and_fixed_seeds_hold_3() {
    check(2);
}

#[test]
fn corpus_and_fixed_seeds_hold_4() {
    check(3);
}

#[test]
fn blocks_and_the_whole_read_agree_on_repeated_names_and_late_damage() {
    use eoc::FileError;
    use eoc::model::Document;
    use eoc_io::Package;

    let names = |document: &Document| {
        let snapshot = document.snapshot().unwrap();
        let model = snapshot.model();
        let names = model
            .order()
            .iter()
            .map(|&id| Some(model.sheet(id)?.name.clone()));
        names.collect::<Vec<_>>()
    };
    let in_blocks = |bytes: &[u8], units| -> Result<_, FileError> {
        let (mut package, document) = Package::open_first_bytes(bytes, units)?;
        while let Some(batch) = package.prepare_load(units)? {
            package.publish_load(&document, batch)?;
        }
        Ok(names(&document))
    };
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/robust/corpus");
    for (name, unnamed) in [
        ("ots/found-duplicate-names.ots", Ok(1)),
        ("xltx/found-duplicate-names.xltx", Ok(1)),
        ("xlsx/seed-analysis.xlsx", Ok(0)),
        (
            "xlsx/found-repeated-row-items.xlsx",
            Err(FileError::InvalidXml),
        ),
    ] {
        let bytes = std::fs::read(folder.join(name)).unwrap();
        let whole = Package::open(&bytes).map(|(_, document)| names(&document));
        let count = whole.as_ref().map_err(|error| *error);
        let count = count.map(|names| names.iter().filter(|name| name.is_none()).count());
        assert_eq!(count, unnamed, "{name}");
        for units in [1, 2, 3, usize::MAX] {
            assert_eq!(in_blocks(&bytes, units), whole, "{name} {units}");
        }
    }
}

#[test]
fn a_seed_replays_the_same_bytes_and_the_same_result() {
    for target in TARGETS {
        for seed in 0..3 {
            let (first, second) = (run::case(target, seed), run::case(target, seed));
            assert!(first.bytes == second.bytes, "{} {seed}", target.name);
            assert_eq!(run::attempt(target, &first), run::attempt(target, &second));
        }
    }
}

// These decoders read the caller's slice in place, some through processor-specific code.
fn borrowed(bytes: &[u8]) -> String {
    use eoc::delimited::Dialect;
    let mut out = format!(
        "{:?} {:?} {:?} {:?}",
        eoc::render::decode_image(bytes, 0),
        eoc::probe(bytes, None),
        Dialect::detect(bytes, eoc::ImportFormat::Csv),
        eoc::MergeData::csv(bytes).map(|data| data.headers().to_vec()),
    );
    if let Ok(text) = std::str::from_utf8(bytes) {
        out.push_str(&format!(
            "{:?} {:?} {:?} {:?} {:?} {:?}",
            eoc::math::read_omml(text),
            eoc::math::read_mathml(text),
            eoc::table::formula::parse(text),
            eoc::table::formula::from_open_formula(text),
            eoc::chart::read_ooxml(text, &[]).is_ok(),
            eoc::text::boundaries(text).last(),
        ));
    }
    out
}

#[test]
fn decoders_read_nothing_outside_the_input_at_any_length_or_alignment() {
    for target in TARGETS {
        for seed in 0..3 {
            let bytes = run::case(target, seed).bytes;
            if bytes.len() > 1 << 14 {
                continue;
            }
            for cut in (0..bytes.len().min(17)).chain([bytes.len() / 2]) {
                for part in [&bytes[..bytes.len() - cut], &bytes[cut..]] {
                    let expected = borrowed(part);
                    for at_end in [false, true] {
                        let guarded = guard::Guarded::new(part, at_end);
                        assert!(
                            borrowed(guarded.bytes()) == expected,
                            "{} {seed} {cut}",
                            target.name
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn every_entry_and_every_input_format_has_a_target() {
    let names: Vec<_> = TARGETS.iter().map(|target| target.name).collect();
    let found = entries::scan();
    let problems = entries::problems(&found, ENTRIES, &names);
    assert!(problems.is_empty(), "{}", problems.join("\n"));

    let mut extra = found.clone();
    extra.push("eoc-io/src/new.rs::read_new".into());
    assert_eq!(entries::problems(&extra, ENTRIES, &names).len(), 1);
    assert_eq!(entries::problems(&found[1..], ENTRIES, &names).len(), 1);
    assert!(!entries::problems(&found, ENTRIES, &names[1..]).is_empty());

    let matrix = std::fs::read_to_string(entries::root().join("specs/coverage.toml")).unwrap();
    let formats: Vec<_> = matrix
        .lines()
        .filter_map(|line| line.strip_prefix("[input.")?.strip_suffix(']'))
        .collect();
    assert_eq!(formats.len(), 23);
    for format in formats {
        assert!(names.contains(&format.to_lowercase().as_str()), "{format}");
    }
    let image = entries::root().join("crates/eoc-render/src/image.rs");
    let image = std::fs::read_to_string(image).unwrap();
    let kinds = image.split("pub enum ImageFormat {").nth(1).unwrap();
    for kind in kinds.split('}').next().unwrap().split(',').map(str::trim) {
        let name = format!("image-{}", kind.to_lowercase());
        assert!(kind.is_empty() || names.contains(&name.as_str()), "{name}");
    }
}

#[test]
#[ignore = "long run, configured by EOC_ROBUST_* and started by scripts/robust.py"]
fn generate() {
    run::long();
}

#[test]
#[ignore = "writes starting inputs for libFuzzer, started by scripts/robust.py"]
fn emit() {
    run::emit();
}

#[test]
#[ignore = "runs the file EOC_ROBUST_INPUT through EOC_ROBUST_TARGET"]
fn replay() {
    run::replay();
}

#[test]
#[ignore = "prints one line per target and entry for the coverage record"]
fn inventory() {
    print!("{}", run::inventory());
}
