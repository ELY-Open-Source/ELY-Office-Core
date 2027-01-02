//! Looks for a key in the memory of this process. It knows only the inverted bytes, so that it does
//! not find itself.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::time::{Duration, Instant};

use eoc::Credential;
use eoc::desk::Operation;
use eoc::model::{CellRange, CellValue, ObjectId};

const STEP: usize = 1 << 20;

pub struct Trace(Vec<u8>);

/// A key that no other test has, and what finds it.
pub fn key(number: u8) -> (Credential, Trace) {
    let mut seed = u64::from(std::process::id()) << 8 | u64::from(number);
    let mut bytes = Vec::with_capacity(24);
    for _ in 0..24 {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        bytes.push(b'a' + (seed >> 40) as u8 % 26);
    }
    let trace = Trace(bytes.iter().map(|byte| !byte).collect());
    (Credential::new(bytes), trace)
}

/// A step that makes its request about this long.
pub fn padding(sheet: ObjectId, size: usize) -> Operation {
    Operation::SetRange {
        range: CellRange {
            table: sheet,
            first_row: 0,
            first_column: 0,
            row_count: 10,
            column_count: 1,
        },
        values: vec![CellValue::Text("x".repeat(size.div_ceil(10))); 10],
    }
}

impl Trace {
    fn inside(&self, data: &[u8]) -> bool {
        let same = |window: &[u8]| window.iter().zip(&self.0).all(|(a, b)| *a == !b);
        data.windows(self.0.len()).any(same)
    }

    pub fn found(&self) -> bool {
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        let mut memory = File::open("/proc/self/mem").unwrap();
        let mut data = vec![0; STEP + self.0.len()];
        let mut found = false;
        for line in maps.lines() {
            let (range, rest) = line.split_once(' ').unwrap();
            if !rest.starts_with("rw") {
                continue;
            }
            let (from, to) = range.split_once('-').unwrap();
            let [mut at, end] = [from, to].map(|text| u64::from_str_radix(text, 16).unwrap());
            while at < end {
                let size = data.len().min((end - at) as usize);
                // Memory that went away since the list was made cannot be read.
                let read = memory
                    .seek(SeekFrom::Start(at))
                    .and_then(|_| memory.read(&mut data[..size]));
                found |= read.is_ok_and(|read| self.inside(&data[..read]));
                data.fill(0);
                at += STEP as u64;
            }
        }
        std::hint::black_box(&data);
        found
    }

    /// Whether the last copy goes. Other threads may still be about to drop theirs.
    pub fn vanishes(&self) -> bool {
        let started = Instant::now();
        while self.found() {
            if started.elapsed() > Duration::from_secs(20) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }
}
