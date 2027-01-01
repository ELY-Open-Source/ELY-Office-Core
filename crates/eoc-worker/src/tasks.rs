use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};

use eoc::model::memory::{Category, Scope};
use eoc::model::quota::{self, Exceeded, Limits, Quota, Report, Usage};

use crate::Error;
use crate::block::Block;
use crate::codec::{Body, Fields};
use crate::process::Refusal;

pub(super) fn failed(stage: &'static str) -> impl Fn(io::Error) -> Error {
    move |error| {
        eprintln!(
            "stage={stage} kind={:?} os={:?}",
            error.kind(),
            error.raw_os_error()
        );
        Error::Io(error)
    }
}

/// Reads a lent file and leaves the position its host sees unchanged.
pub(super) fn read(mut file: &File, scope: &Scope) -> Result<Block, Refusal> {
    let broken = failed("source_read");
    let size = file.metadata().map_err(&broken)?.len();
    let limit = Quota::ExpandedBytes.platform_default();
    if size > limit {
        return Err(Exceeded {
            quota: Quota::ExpandedBytes,
            limit,
            requested: size,
        }
        .into());
    }
    let mut bytes = Block::with_capacity(Some(scope), Category::Decode, size as usize)?;
    bytes.zero(size as usize);
    let position = file.stream_position().map_err(&broken)?;
    file.rewind().map_err(&broken)?;
    let filled = file.read_exact(&mut bytes);
    file.seek(SeekFrom::Start(position)).map_err(&broken)?;
    match filled {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            return Err(Error::Conflict.into());
        }
        result => result.map_err(&broken)?,
    }
    if file.metadata().map_err(&broken)?.len() != size {
        return Err(Error::Conflict.into());
    }
    quota::poll()?;
    Ok(bytes)
}

/// New documents stop at the process limit, which leaves the reserve to edits and saves.
pub(super) fn check_process(memory: u64) -> Result<(), Exceeded> {
    let limit = Quota::MemoryBytes.platform_default();
    if memory > limit {
        eprintln!("stage=process_memory limit={limit} requested={memory}");
        return Err(Exceeded {
            quota: Quota::MemoryBytes,
            limit,
            requested: memory,
        });
    }
    Ok(())
}

fn store(mut file: &File, bytes: &[u8]) -> io::Result<()> {
    file.set_len(0)?;
    file.rewind()?;
    file.write_all(bytes)?;
    file.sync_all()?;
    if file.metadata()?.len() != bytes.len() as u64 {
        return Err(io::ErrorKind::WriteZero.into());
    }
    Ok(())
}

/// Checks the quotas once more. After that the whole package is written, whatever they say.
pub(super) fn save(file: &File, bytes: &[u8]) -> Result<(), Refusal> {
    quota::commit(|| store(file, bytes))?.map_err(failed("scratch_write"))?;
    Ok(())
}

pub(super) fn encode_limits(body: Body, limits: &Limits) -> Body {
    Quota::ALL
        .into_iter()
        .fold(body, |body, quota| body.u64(limits.get(quota)))
}

fn read_limits(fields: &mut Fields<'_>) -> Result<Limits, Error> {
    let mut limits = Limits::default();
    for quota in Quota::ALL {
        limits
            .set(quota, fields.u64()?)
            .map_err(|_| Error::ResourceLimit)?;
    }
    Ok(limits)
}

/// Refuses the whole set when one value lies above its ceiling.
pub(super) fn decode_limits(bytes: &[u8]) -> Result<Limits, Error> {
    let mut fields = Fields(bytes);
    let limits = read_limits(&mut fields)?;
    fields.end()?;
    Ok(limits)
}

pub(super) fn encode_report(limits: &Limits, report: &Report) -> Vec<u8> {
    let body = Quota::ALL
        .into_iter()
        .fold(encode_limits(Body::default(), limits), |body, quota| {
            body.u64(report.used.get(quota))
        });
    let (code, limit, requested) = report.exceeded.map_or((0, 0, 0), |error| {
        (error.quota as u64 + 1, error.limit, error.requested)
    });
    body.u64(code).u64(limit).u64(requested).finish()
}

pub(super) fn decode_report(bytes: &[u8]) -> Result<(Limits, Report), Error> {
    let mut fields = Fields(bytes);
    let limits = read_limits(&mut fields)?;
    let mut used = Usage::default();
    for quota in Quota::ALL {
        used.record(quota, fields.u64()?);
    }
    let code = fields.count(Quota::ALL.len())?;
    let (limit, requested) = (fields.u64()?, fields.u64()?);
    fields.end()?;
    let exceeded = code.checked_sub(1).map(|index| Exceeded {
        quota: Quota::ALL[index],
        limit,
        requested,
    });
    Ok((limits, Report { used, exceeded }))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use eoc::model::memory;

    use super::*;

    thread_local! {
        static OUTPUT: RefCell<Option<File>> = const { RefCell::new(None) };
    }

    /// Reports the bytes already written, so that writing itself exceeds the memory quota.
    fn written() -> u64 {
        OUTPUT.with_borrow(|file| file.as_ref().map_or(0, |f| f.metadata().unwrap().len()))
    }

    #[test]
    fn an_accepted_save_is_complete_when_a_quota_trips_during_the_write() {
        let path = std::env::temp_dir().join(format!("eoc-n26-save-{}", std::process::id()));
        let file = File::create(&path).unwrap();
        OUTPUT.set(Some(file.try_clone().unwrap()));
        let mut session = eoc::Session::default();
        let format = eoc::FileFormat::Docx(eoc::Conformance::Transitional);
        let id = session.create(format).unwrap();
        let snapshot = session.document(id).unwrap().snapshot().unwrap();
        let package = session.encode(&snapshot, eoc::SaveTarget::NewFile).unwrap();
        let mut limits = Limits::default();
        limits.set(Quota::MemoryBytes, 0).unwrap();
        let ((saved, after), report) =
            quota::measure(limits, written, || (save(&file, &package), quota::poll()));
        assert!(saved.is_ok());
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes, package);
        assert!(session.open_bytes(&bytes).is_ok());
        assert_eq!(after.unwrap_err().quota, Quota::MemoryBytes);
        assert_eq!(report.exceeded.unwrap().requested, bytes.len() as u64);
        OUTPUT.set(None);
        drop(file);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn quota_reports_round_trip_and_reject_damaged_bytes() {
        let mut limits = Limits::default();
        let mut report = Report::default();
        for (n, quota) in (1..).zip(Quota::ALL) {
            limits.set(quota, n).unwrap();
            report.used.record(quota, 100 + n);
            report.exceeded = Some(Exceeded {
                quota,
                limit: n,
                requested: 100 + n,
            });
            let bytes = encode_report(&limits, &report);
            assert_eq!(decode_report(&bytes).unwrap(), (limits, report));
            let short = &bytes[..bytes.len() - 1];
            assert!(matches!(decode_report(short), Err(Error::Corrupt)));
        }
        let mut bytes = encode_report(&limits, &report);
        bytes[16 * 8] = 9;
        assert!(matches!(decode_report(&bytes), Err(Error::Corrupt)));
        bytes[..8].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(matches!(
            decode_limits(&bytes[..64]),
            Err(Error::ResourceLimit)
        ));
        assert!(matches!(decode_limits(&bytes[8..64]), Err(Error::Corrupt)));
    }

    #[test]
    fn new_documents_stop_one_byte_above_the_process_limit() {
        let limit = Quota::MemoryBytes.platform_default();
        for (memory, accepted) in [(limit - 1, true), (limit, true), (limit + 1, false)] {
            assert_eq!(check_process(memory).is_ok(), accepted);
        }
    }

    #[test]
    fn a_refused_reservation_names_the_memory_quota_of_the_running_task() {
        let path = std::env::temp_dir().join(format!("eoc-n26-room-{}", std::process::id()));
        std::fs::write(&path, [7; 100]).unwrap();
        let file = File::open(&path).unwrap();
        for (limit, accepted) in [(101, true), (100, true), (99, false)] {
            let ledger = memory::Ledger::new(memory::Limits {
                process: limit,
                high: limit,
                low: limit,
                ..memory::Limits::default()
            })
            .unwrap();
            let scope = ledger.scope(memory::Priority::Ordinary);
            let limits = Limits::default();
            let (result, report) = quota::measure(limits, || 0, || read(&file, &scope));
            assert_eq!(result.is_ok(), accepted);
            if accepted {
                assert_eq!(result.unwrap()[..], [7; 100]);
                assert_eq!(report.exceeded, None);
            } else {
                let expected = Exceeded {
                    quota: Quota::MemoryBytes,
                    limit,
                    requested: 100,
                };
                assert_eq!(report.exceeded, Some(expected));
            }
        }
        drop(file);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_failed_output_write_is_reported_and_never_counted_as_saved() {
        let path = std::env::temp_dir().join(format!("eoc-n26-{}", std::process::id()));
        std::fs::write(&path, b"kept").unwrap();
        let source = File::open(&path).unwrap();
        assert!(store(&source, b"new").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"kept");
        std::fs::remove_file(path).unwrap();
    }
}
