use std::time::Duration;

use eoc::model::memory::{Category, Limits, Stage};

use crate::abi::*;
use crate::engine::Engine;
use crate::failure::{Failure, guard};
use crate::raw::{Output, Place, input};
use crate::registry;

/// 0 stands for no limit in the interface.
fn limit(bytes: u64) -> u64 {
    if bytes == 0 { u64::MAX } else { bytes }
}

fn shown(bytes: u64) -> u64 {
    if bytes == u64::MAX { 0 } else { bytes }
}

fn category(value: u32) -> Option<Category> {
    Category::ALL.get((value as usize).checked_sub(1)?).copied()
}

fn stage(stage: Option<Stage>) -> u32 {
    match stage {
        None => EOC_PRESSURE_NONE,
        Some(Stage::StopPrefetch) => EOC_PRESSURE_STOP_PREFETCH,
        Some(Stage::IdleProcesses) => EOC_PRESSURE_IDLE_PROCESSES,
        Some(Stage::OffscreenTextures) => EOC_PRESSURE_OFFSCREEN_TEXTURES,
        Some(Stage::RebuildableCaches) => EOC_PRESSURE_REBUILDABLE_CACHES,
        Some(Stage::SmallerBatches) => EOC_PRESSURE_SMALLER_BATCHES,
        Some(Stage::TemporaryStorage) => EOC_PRESSURE_TEMPORARY_STORAGE,
    }
}

fn milliseconds(duration: Duration) -> u32 {
    u32::try_from(duration.as_millis()).unwrap_or(u32::MAX)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_engine_quotas_get(
    engine: eoc_engine,
    quotas: *mut eoc_quotas,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(quotas)? };
        let limits = registry::get::<Engine>(engine)?.scheduler.ledger().limits();
        output.write(eoc_quotas {
            size: 0,
            version: 0,
            memory: shown(limits.process),
            document_memory: shown(limits.document),
            task_memory: shown(limits.task),
            temporary_disk: shown(limits.temporary_disk),
            high: shown(limits.high),
            low: shown(limits.low),
            reserved_memory: limits.reserved,
            retained_scratch: limits.retained_scratch,
            reclaim_ms: milliseconds(limits.reclaim_timeout),
            recovery_ms: milliseconds(limits.recovery_interval),
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_engine_quotas_set(
    engine: eoc_engine,
    quotas: *const eoc_quotas,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable sized struct.
        let quotas = unsafe { input(quotas)? };
        let memory = limit(quotas.memory);
        let ordinary = memory.saturating_sub(quotas.reserved_memory);
        let high = limit(quotas.high).min(ordinary);
        registry::get::<Engine>(engine)?
            .scheduler
            .ledger()
            .set_limits(Limits {
                process: memory,
                document: limit(quotas.document_memory),
                task: limit(quotas.task_memory),
                temporary_disk: limit(quotas.temporary_disk),
                high,
                low: limit(quotas.low).min(high),
                reserved: quotas.reserved_memory,
                retained_scratch: quotas.retained_scratch,
                reclaim_timeout: Duration::from_millis(quotas.reclaim_ms.into()),
                recovery_interval: Duration::from_millis(quotas.recovery_ms.into()),
            })?;
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_engine_usage_get(
    engine: eoc_engine,
    usage: *mut eoc_engine_usage,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(usage)? };
        let engine = registry::get::<Engine>(engine)?;
        let (load, memory) = (engine.scheduler.stats(), engine.scheduler.ledger().usage());
        output.write(eoc_engine_usage {
            size: 0,
            version: 0,
            memory: memory.bytes,
            peak_memory: memory.peak,
            temporary_disk: memory.temporary_disk,
            running_tasks: load.started_tasks as u32,
            queued_tasks: load.waiting_tasks as u32,
            pressure: stage(memory.pressure),
            reserved: 0,
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_engine_category_usage(
    engine: eoc_engine,
    category: u32,
    bytes: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable number.
        let output = unsafe { Place::new(bytes)? };
        let category =
            self::category(category).ok_or_else(|| Failure::argument("engine.category"))?;
        let usage = registry::get::<Engine>(engine)?.scheduler.ledger().usage();
        output.write(usage.category(category));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_engine_memory_pressure(engine: eoc_engine, active: u32) -> eoc_status {
    guard(|| {
        if active > 1 {
            return Err(Failure::argument("engine.pressure"));
        }
        registry::get::<Engine>(engine)?
            .scheduler
            .ledger()
            .set_system_pressure(active == 1);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_and_stages_keep_their_numbers() {
        let named = [
            (EOC_MEMORY_PACKAGE, Category::Package),
            (EOC_MEMORY_MODEL, Category::Model),
            (EOC_MEMORY_INDEX, Category::Index),
            (EOC_MEMORY_UNDO, Category::Undo),
            (EOC_MEMORY_SNAPSHOT, Category::Snapshot),
            (EOC_MEMORY_SCRATCH, Category::Scratch),
            (EOC_MEMORY_FONTS, Category::Fonts),
            (EOC_MEMORY_TILES, Category::Tiles),
            (EOC_MEMORY_SHARED, Category::SharedMemory),
            (EOC_MEMORY_QUEUE, Category::Queue),
            (EOC_MEMORY_DECODE, Category::Decode),
            (EOC_MEMORY_UPLOAD, Category::Upload),
            (EOC_MEMORY_GPU, Category::Gpu),
            (EOC_MEMORY_TEMPORARY_DISK, Category::TemporaryDisk),
        ];
        assert_eq!(named.len(), Category::ALL.len());
        for (value, expected) in named {
            assert_eq!(category(value), Some(expected));
        }
        assert_eq!((category(0), category(15)), (None, None));
        for (index, found) in Stage::ALL.into_iter().enumerate() {
            assert_eq!(stage(Some(found)), index as u32 + 1);
        }
    }
}
