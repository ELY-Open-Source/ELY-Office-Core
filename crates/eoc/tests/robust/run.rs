use std::cell::RefCell;
use std::io::Write;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};

use super::entries::{Cover, ENTRIES};
use super::mutate;
use super::rng::{Rng, digest, mix};
use super::targets::{TARGETS, Target, Verdict};

#[derive(Clone)]
pub struct Case {
    pub bytes: Vec<u8>,
    // A valid case must be accepted, saved, edited and converted without an error.
    pub valid: bool,
    pub expect: Vec<String>,
    pub sealed: bool,
    pub embedded: usize,
}

impl Case {
    pub fn valid(bytes: Vec<u8>, expect: Vec<String>) -> Self {
        Self {
            bytes,
            valid: true,
            expect,
            sealed: false,
            embedded: 0,
        }
    }

    pub fn uncertain(mut self) -> Self {
        self.valid = false;
        self.expect.clear();
        self
    }
}

// A defect that is reported but not fixed. Its file must keep failing in the same way.
pub struct Known {
    pub targets: &'static [&'static str],
    pub failure: &'static str,
    pub file: (&'static str, &'static str),
    // The failure is a debug assertion, so a release build accepts the file.
    pub debug_only: bool,
}

pub const KNOWN: &[Known] = &[
    // A block-wise XLSX read leaves a pivot table unresolved when its source sheet came earlier.
    Known {
        targets: &["xlsx", "xltx", "xlsm"],
        failure: "read differs: \"PivotTable {",
        file: ("xlsx", "seed-analysis.xlsx"),
        debug_only: false,
    },
    // For the same reason that read does not notice damage in the pivot table.
    Known {
        targets: &["xlsx", "xltx", "xlsm"],
        failure: "block-wise read accepts what the whole read rejects: InvalidXml",
        file: ("xlsx", "known-repeated-row-items.xlsx"),
        debug_only: false,
    },
    // The whole read keeps a second sheet of the same name as read-only. A block-wise read stops.
    Known {
        targets: &["ods", "ots", "xlsx", "xltx", "xlsm"],
        failure: "rejects what the whole read accepts: Model(NameConflict)",
        file: ("ots", "known-duplicate-names.ots"),
        debug_only: false,
    },
    // rustybuzz 0.20.1 subtracts coverage bounds that a damaged font stores in reverse.
    Known {
        targets: &["font"],
        failure: "rustybuzz-0.20.1/src/hb/set_digest.rs: attempt to subtract with overflow",
        file: ("font", "known-coverage-order.ttf"),
        debug_only: true,
    },
    // tiny-skia 0.12.0 asserts the order of path edges, which coordinates near the i32 limit break.
    Known {
        targets: &["image-svg"],
        failure: "tiny-skia-0.12.0/src/scan/path.rs: assertion failed: edges[curr_idx].last_y",
        file: ("image-svg", "known-huge-radius.svg"),
        debug_only: true,
    },
];

pub fn known(target: &Target, failure: &str) -> bool {
    KNOWN
        .iter()
        .any(|item| item.targets.contains(&target.name) && failure.contains(item.failure))
}

fn folder(target: &Target) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/robust/corpus")
        .join(target.name)
}

fn files(target: &Target) -> Vec<(String, Vec<u8>)> {
    let folder = folder(target);
    if !folder.exists() {
        return Vec::new();
    }
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            (name, std::fs::read(entry.path()).unwrap())
        })
        .collect();
    files.sort();
    files
}

// Changing this value or the generators changes what a seed means, so every report records it.
pub fn version() -> u64 {
    let mut all = Vec::new();
    for target in TARGETS {
        for (name, bytes) in files(target) {
            all.extend(name.into_bytes());
            all.extend(digest(&bytes).to_le_bytes());
        }
    }
    for source in [
        include_str!("legacy.rs"),
        include_str!("images.rs"),
        include_str!("mutate.rs"),
        include_str!("odf.rs"),
        include_str!("ooxml.rs"),
        include_str!("rng.rs"),
        include_str!("shows.rs"),
        include_str!("snippets.rs"),
        include_str!("streams.rs"),
    ] {
        all.extend(digest(source.replace('\r', "").as_bytes()).to_le_bytes());
    }
    digest(&all)
}

pub fn case(target: &Target, seed: u64) -> Case {
    let mut rng = Rng::new(mix(seed, target.name));
    let mut case = (target.generate)(&mut rng);
    if rng.one_in(4) {
        return case;
    }
    let mut seeds = files(target);
    seeds.retain(|(name, _)| name.starts_with("seed-"));
    if !seeds.is_empty() && rng.one_in(2) {
        case.bytes = seeds.swap_remove(rng.below(seeds.len())).1;
    }
    for _ in 0..1 + rng.below(4) {
        mutate::step(&mut rng, &mut case.bytes);
    }
    case.uncertain()
}

thread_local! {
    static PLACE: RefCell<String> = const { RefCell::new(String::new()) };
}

// The source file of a panic, from the crate folder on, tells a dependency from this workspace.
fn note_place(panic: &std::panic::PanicHookInfo<'_>) {
    let file = panic.location().unwrap().file().replace('\\', "/");
    let start = file.find("/registry/src/").map_or(0, |at| {
        let index = at + "/registry/src/".len();
        index + file[index..].find('/').unwrap() + 1
    });
    PLACE.set(file[start..].to_owned());
}

pub fn attempt(target: &Target, case: &Case) -> Verdict {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let report = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic| {
            note_place(panic);
            report(panic);
        }));
    });
    catch_unwind(AssertUnwindSafe(|| (target.check)(case))).unwrap_or_else(|panic| {
        let text = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("panic");
        Err(format!("FAILED {}: {text}", PLACE.take()))
    })
}

// An input of unknown origin. Only the generator knows whether the target needs a password.
pub fn blank(target: &Target) -> Case {
    (target.generate)(&mut Rng::new(0)).uncertain()
}

pub fn corpus(target: &Target) -> Vec<String> {
    let blank = blank(target);
    files(target)
        .into_iter()
        .filter_map(|(name, bytes)| {
            let mut case = blank.clone();
            case.bytes = bytes;
            let listed = KNOWN.iter().any(|item| {
                item.file == (target.name, &name) && (cfg!(debug_assertions) || !item.debug_only)
            });
            let failure = attempt(target, &case).err();
            if failure
                .as_ref()
                .is_some_and(|failure| known(target, failure))
            {
                return None;
            }
            if listed {
                return Some(format!("{name} no longer fails, so remove it from KNOWN"));
            }
            let failure = failure?;
            let seed = name.starts_with("seed-");
            (seed || failure.starts_with("FAILED"))
                .then(|| format!("{} corpus file {name}: {failure}", target.name))
        })
        .collect()
}

#[derive(Default)]
pub struct Report {
    pub executed: u64,
    pub accepted: u64,
    pub known: u64,
    pub verdicts: String,
    pub slowest: (Duration, u64),
    pub failures: Vec<String>,
}

fn record(target: &Target, seed: u64, report: &mut Report) {
    let start = Instant::now();
    let case = case(target, seed);
    let verdict = attempt(target, &case);
    report.slowest = report.slowest.max((start.elapsed(), seed));
    report.executed += 1;
    report.accepted += u64::from(verdict.is_ok());
    let shown = match &verdict {
        Ok(digest) => format!("{digest:016x}"),
        Err(failure) if known(target, failure) => "known".to_owned(),
        Err(failure) => failure.lines().next().unwrap().to_owned(),
    };
    report.verdicts.push_str(&format!("{seed}\t{shown}\n"));
    if shown == "known" {
        report.known += 1;
        return;
    }
    if let Err(failure) = verdict
        && failure.starts_with("FAILED")
    {
        report
            .failures
            .push(format!("{} seed {seed}: {failure}", target.name));
    }
}

pub fn seeds(target: &Target, range: Range<u64>) -> Report {
    let mut report = Report::default();
    for seed in range {
        record(target, seed, &mut report);
    }
    report
}

pub fn inventory() -> String {
    let mut out = format!("corpus\t{:016x}\n", version());
    for item in KNOWN {
        let targets = item.targets.join(",");
        out.push_str(&format!("known failure\t{targets}\t{}\n", item.failure));
    }
    for (entry, cover) in ENTRIES {
        out.push_str(&match cover {
            Cover::Targets(names) => format!("covered\t{entry}\t{}\n", names.join(",")),
            Cover::Suite(file) => format!("covered\t{entry}\t{file}\n"),
            Cover::Exempt(reason) => format!("not covered\t{entry}\t{reason}\n"),
        });
    }
    out
}

fn setting(name: &str) -> Option<String> {
    std::env::var(format!("EOC_ROBUST_{name}")).ok()
}

fn number(name: &str) -> Option<u64> {
    setting(name).map(|value| {
        value
            .parse()
            .unwrap_or_else(|_| panic!("{name} is {value:?}"))
    })
}

// Runs a fixed number of seeds per target, or whole rounds of seeds until the time is used up.
pub fn long() {
    let first = number("SEED").expect("EOC_ROBUST_SEED");
    let count = number("CASES");
    let seconds = number("SECONDS");
    assert!(count.is_some() != seconds.is_some(), "set CASES or SECONDS");
    let output = PathBuf::from(setting("OUTPUT").expect("EOC_ROBUST_OUTPUT"));
    let chosen: Vec<&Target> = TARGETS
        .iter()
        .filter(|target| setting("TARGET").is_none_or(|name| name == target.name))
        .collect();
    assert!(!chosen.is_empty(), "no such target");
    let share = seconds.map(|total| {
        Duration::from_secs(total) * number("JOBS").unwrap_or(1) as u32 / chosen.len() as u32
    });
    let queue = Mutex::new(chosen.into_iter());
    let lines = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..number("JOBS").unwrap_or(1) {
            scope.spawn(|| {
                loop {
                    let Some(target) = queue.lock().unwrap().next() else {
                        return;
                    };
                    let line = search(target, first, count, share, &output);
                    lines.lock().unwrap().push(line);
                }
            });
        }
    });
    let mut lines = lines.into_inner().unwrap();
    lines.sort();
    let mut report = std::fs::File::create(output.join("report.tsv")).unwrap();
    report.write_all(inventory().as_bytes()).unwrap();
    writeln!(
        report,
        "target\tfirst seed\texecuted\taccepted\tslowest ms\tslowest seed\tknown\tfailures"
    )
    .unwrap();
    for (line, _) in &lines {
        writeln!(report, "{line}").unwrap();
    }
    let failures: Vec<_> = lines
        .into_iter()
        .flat_map(|(_, failures)| failures)
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// Writes starting inputs for libFuzzer, one folder per target.
pub fn emit() {
    let output = PathBuf::from(setting("OUTPUT").expect("EOC_ROBUST_OUTPUT"));
    let count = number("CASES").expect("EOC_ROBUST_CASES");
    for target in TARGETS {
        let folder = output.join(target.name);
        std::fs::create_dir_all(&folder).unwrap();
        for (name, bytes) in files(target) {
            std::fs::write(folder.join(name), bytes).unwrap();
        }
        for seed in 0..count {
            std::fs::write(folder.join(seed.to_string()), case(target, seed).bytes).unwrap();
        }
    }
}

// Runs one saved input, such as a libFuzzer artifact.
pub fn replay() {
    let name = setting("TARGET").expect("EOC_ROBUST_TARGET");
    let input = setting("INPUT").expect("EOC_ROBUST_INPUT");
    let target = TARGETS
        .iter()
        .find(|target| target.name == name)
        .expect("no such target");
    let case = Case {
        bytes: std::fs::read(input).unwrap(),
        ..blank(target)
    };
    let verdict = attempt(target, &case);
    println!("{verdict:?}");
    assert!(!matches!(verdict, Err(failure) if failure.starts_with("FAILED")));
}

fn search(
    target: &Target,
    first: u64,
    count: Option<u64>,
    share: Option<Duration>,
    output: &Path,
) -> (String, Vec<String>) {
    let start = Instant::now();
    let mut report = Report::default();
    let mut seed = first;
    let running = |kind: &str| output.join(format!("{}.running{kind}", target.name));
    while count.map_or_else(
        || start.elapsed() < share.unwrap(),
        |count| seed - first < count,
    ) {
        // An abort cannot be caught, so the seed and its input are on disk before it runs.
        let bytes = case(target, seed).bytes;
        std::fs::write(running(".seed"), seed.to_string()).unwrap();
        std::fs::write(running(".input"), &bytes).unwrap();
        let known = report.failures.len();
        record(target, seed, &mut report);
        if report.failures.len() > known {
            let name = format!("{}-{seed}.input", target.name);
            std::fs::write(output.join(name), bytes).unwrap();
        }
        seed += 1;
    }
    std::fs::remove_file(running(".seed")).unwrap();
    std::fs::remove_file(running(".input")).unwrap();
    std::fs::write(
        output.join(format!("{}.verdicts", target.name)),
        &report.verdicts,
    )
    .unwrap();
    let line = format!(
        "{}\t{first}\t{}\t{}\t{}\t{}\t{}\t{}",
        target.name,
        report.executed,
        report.accepted,
        report.slowest.0.as_millis(),
        report.slowest.1,
        report.known,
        report.failures.len()
    );
    (line, report.failures)
}
