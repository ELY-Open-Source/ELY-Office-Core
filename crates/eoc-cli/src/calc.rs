use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use eoc::model::{CellAddress, DateSystem, Snapshot};
use eoc::table::calculation::{Calculator, Command, Failure as Cause, Report};
use eoc::table::eval::{BookFile, Context};
use eoc::{SavePlan, SaveTarget};
use serde_json::{Value, json};

use crate::args::Args;
use crate::cancel::Cancel;
use crate::convert::destination;
use crate::error::{Code, Failure, Result, Site, variant};
use crate::input::{Opened, Source, credential};
use crate::places::Places;
use crate::store::{Output, describe, publish};

const CELL_LIMIT: usize = 16 * 1024 * 1024;
const DAY: u64 = 86_400;

/// A civil time without a zone. Without `--now` it is the current UTC time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clock {
    date: (i32, u8, u8),
    seconds: u32,
}

impl Clock {
    fn parse(text: &str) -> Option<Self> {
        let (date, time) = text.split_once('T')?;
        let numbers = |text: &str, separator: char| {
            let parts: Option<Vec<u32>> = text.split(separator).map(|v| v.parse().ok()).collect();
            parts.and_then(|v| <[u32; 3]>::try_from(v).ok())
        };
        let [year, month, day] = numbers(date, '-')?;
        let [hour, minute, second] = numbers(time, ':')?;
        let date = (
            year.try_into().ok()?,
            month.try_into().ok()?,
            day.try_into().ok()?,
        );
        DateSystem::Excel1900.serial(date.0, date.1, date.2).ok()?;
        (hour < 24 && minute < 60 && second < 60).then_some(Self {
            date,
            seconds: hour * 3600 + minute * 60 + second,
        })
    }

    fn system() -> Result<Self> {
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Failure::new(Code::InternalError, "InvalidClock"))?
            .as_secs();
        let system = DateSystem::Excel1900;
        let date = system
            .serial(1970, 1, 1)
            .and_then(|epoch| system.date(epoch + (elapsed / DAY) as i64))
            .map_err(|_| Failure::new(Code::InternalError, "InvalidClock"))?;
        Ok(Self {
            date,
            seconds: (elapsed % DAY) as u32,
        })
    }

    pub fn read(args: &Args) -> Result<Self> {
        match args.read("--now", Self::parse)? {
            Some(clock) => Ok(clock),
            None => Self::system(),
        }
    }

    pub fn date(self) -> String {
        let (year, month, day) = self.date;
        format!("{year:04}-{month:02}-{day:02}")
    }

    fn serial(self, system: DateSystem) -> Result<f64> {
        let (year, month, day) = self.date;
        let whole = system
            .serial(year, month, day)
            .map_err(|_| Failure::argument("InvalidDate"))?;
        Ok(whole as f64 + f64::from(self.seconds) / DAY as f64)
    }
}

/// Inputs that make a calculation repeatable. They are part of every result that used them.
#[derive(Clone, Copy)]
pub struct Settings {
    clock: Clock,
    seed: u64,
    threads: Option<std::num::NonZeroUsize>,
}

impl Settings {
    pub fn read(args: &Args) -> Result<Self> {
        let clock = Clock::read(args)?;
        Ok(Self {
            clock,
            seed: args
                .read("--seed", |v| v.parse().ok())?
                .unwrap_or(u64::from(clock.seconds)),
            threads: args.read("--threads", |v| v.parse().ok())?,
        })
    }

    pub fn calculator(&self, opened: &Opened) -> Calculator {
        let mut calculator = Calculator::default();
        calculator.parallelism = self.threads;
        let names = opened.names();
        calculator.file = names.file.map(|name| {
            let folder = names.folder;
            Arc::new(BookFile { name, folder })
        });
        calculator
    }

    pub fn context(&self, snapshot: &Snapshot) -> Result<Context> {
        let system = snapshot.model().calculation_settings().date_system;
        Ok(Context {
            now: self.clock.serial(system)?,
            seed: self.seed,
            cell_limit: CELL_LIMIT,
        })
    }

    pub fn date(&self) -> String {
        self.clock.date()
    }

    pub fn describe(&self) -> Value {
        let clock = self.clock;
        let (minutes, second) = (clock.seconds / 60, clock.seconds % 60);
        json!({
            "now": format!("{}T{:02}:{:02}:{second:02}", clock.date(), minutes / 60, minutes % 60),
            "seed": self.seed,
        })
    }
}

fn failed(report: &Report) -> Result<()> {
    let Some((&at, cause)) = report.failures.first_key_value() else {
        return Ok(());
    };
    let places = Places::new(&report.snapshot);
    let cells: Vec<_> = report
        .failures
        .iter()
        .map(|(&at, why)| json!({ "at": places.cell(at), "cause": variant(why) }))
        .collect();
    Err(Failure::new(Code::CalculationFailed, variant(cause))
        .with("failures", cells)
        .at(Site::Cell(at)))
}

/// Calculate every formula and return the published snapshot, or the cells that failed.
pub fn calculate(
    opened: &Opened,
    calculator: &mut Calculator,
    command: Command,
    settings: &Settings,
    cancel: &Cancel,
) -> Result<Report> {
    let snapshot = opened.snapshot()?;
    let report = calculator.calculate_until(
        opened.session.document(opened.id)?,
        snapshot.version(),
        command,
        settings.context(&snapshot)?,
        &cancel.flag(),
    )?;
    failed(&report)?;
    Ok(report)
}

/// Output needs confirmed results. The caller decides whether a formula that failed matters to it.
pub fn evaluate(
    opened: &Opened,
    settings: &Settings,
    cancel: &Cancel,
) -> Result<BTreeMap<CellAddress, Cause>> {
    let snapshot = opened.snapshot()?;
    let report = settings.calculator(opened).calculate_until(
        opened.session.document(opened.id)?,
        snapshot.version(),
        Command::Full,
        settings.context(&snapshot)?,
        &cancel.flag(),
    )?;
    Ok(report.failures)
}

/// Encode a workbook with the results its own calculation mode requires.
pub fn encode(
    opened: &Opened,
    calculator: &mut Calculator,
    settings: &Settings,
    cancel: &Cancel,
) -> Result<Vec<u8>> {
    let snapshot = opened.snapshot()?;
    let (_, plan) = opened.session.prepare_workbook_save(
        snapshot.version(),
        SaveTarget::NewFile,
        calculator,
        settings.context(&snapshot)?,
        cancel.flag(),
    )?;
    match plan {
        SavePlan::Write(bytes) => Ok(bytes),
        SavePlan::Unchanged => Err(Failure::new(Code::InternalError, "NothingEncoded")),
    }
}

pub fn describe_report(report: &Report) -> Value {
    json!({
        "round": report.snapshot.version().calculation,
        "evaluated": report.evaluated.len(),
        "changed": report.snapshot.calculated_cells().count(),
        "cycles": report.cycles.len(),
        "rebuilt": report.rebuilt,
        "blocks": format!("{:?}", report.blocks),
        "scans": format!("{:?}", report.scans),
    })
}

pub fn run(args: &Args, cancel: &Cancel) -> Result<Value> {
    let settings = Settings::read(args)?;
    let command = args
        .read("--mode", |mode| match mode {
            "recalculate" => Some(Command::Recalculate),
            "full" => Some(Command::Full),
            "rebuild" => Some(Command::Rebuild),
            _ => None,
        })?
        .unwrap_or(Command::Full);
    let key = credential(args, cancel)?;
    let source = Source::read(&args.inputs[0], args, cancel)?;
    let opened = Opened::new(&source, key.as_ref().map(|k| k.as_slice()))?;
    let input = opened.session.input(opened.id)?;
    if input.app() != eoc::DocumentApp::Table {
        return Err(Failure::new(Code::Unsupported, "NotAWorkbook"));
    }
    let extension = opened.save_format()?.1;
    let path = destination(args, &source.stem, extension)?;
    let mut calculator = settings.calculator(&opened);
    let report = calculate(&opened, &mut calculator, command, &settings, cancel)
        .map_err(|f| opened.locate(f))?;
    let bytes =
        encode(&opened, &mut calculator, &settings, cancel).map_err(|f| opened.locate(f))?;
    let output = Output { path, bytes };
    publish(std::slice::from_ref(&output), cancel)?;
    Ok(json!({
        "source": { "sha256": source.sha256, "size": source.bytes.len() },
        "settings": settings.describe(),
        "calculation": describe_report(&report),
        "outputs": [describe(&output)],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_become_serials_in_both_date_systems() {
        let clock = Clock::parse("2026-01-02T12:00:00").unwrap();
        assert_eq!(clock.serial(DateSystem::Excel1900).unwrap(), 46_024.5);
        assert_eq!(clock.serial(DateSystem::Excel1904).unwrap(), 44_562.5);
        assert_eq!(clock.date(), "2026-01-02");
        for bad in [
            "2026-01-02",
            "2026-02-30T00:00:00",
            "2026-01-02T24:00:00",
            "a-b-cT0:0:0",
        ] {
            assert_eq!(Clock::parse(bad), None, "{bad}");
        }
    }
}
