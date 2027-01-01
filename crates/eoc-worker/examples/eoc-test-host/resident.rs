use std::path::Path;
use std::sync::Barrier;
use std::thread;

use eoc_worker::DocumentApp::{Doc, Show, Table};
use eoc_worker::{
    DocumentApp, Error, Handshake, IdlePool, IdleStart, Reclaim, Worker, local_handshake,
};
use serde_json::json;

use super::paper::create;
use super::{Case, Failure, Outcome, check, invalid};

const GIB: u64 = 1 << 30;
const HIGH: u64 = 8 * GIB + 1;

fn start(pool: &IdlePool, app: DocumentApp, task: IdleStart) -> Result<u32, Failure> {
    let pid = thread::Builder::new()
        .name("idle-start".into())
        .spawn(move || task.run())?
        .join()
        .map_err(|_| Failure::assertion("idle", "thread_panic"))??
        .ok_or_else(|| Failure::assertion("idle", "cancelled"))?;
    check(
        pid != 0 && pid != std::process::id() && pool.ready_pid(app)? == Some(pid),
        "idle",
        "ready_pid",
    )?;
    check(
        pool.login(app, local_handshake())?.is_none(),
        "idle",
        "duplicate",
    )?;
    Ok(pid)
}

fn login(pool: &IdlePool, app: DocumentApp) -> Result<u32, Failure> {
    let task = pool
        .login(app, local_handshake())?
        .ok_or_else(|| Failure::assertion("login", "not_scheduled"))?;
    start(pool, app, task)
}

fn absent(pool: &IdlePool, app: DocumentApp) -> Outcome {
    check(
        pool.ready_pid(app)?.is_none() && pool.login(app, local_handshake())?.is_none(),
        "idle",
        "unexpected_resident",
    )
}

fn invalid_handle<T>(result: Result<T, Error>, stage: &'static str) -> Outcome {
    match result {
        Err(Error::InvalidHandle) => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => Err(Failure::assertion(stage, "unexpected_success")),
    }
}

fn retired(pool: &IdlePool, app: DocumentApp) -> Outcome {
    invalid_handle(pool.open(app, local_handshake()), "retired")?;
    absent(pool, app)
}

fn on_demand(pool: &IdlePool, app: DocumentApp) -> Result<Worker, Failure> {
    let worker = pool.open(app, local_handshake())?;
    let costs = worker.timings();
    check(
        worker.handshake() == local_handshake()
            && !costs.launch.is_zero()
            && costs.takeover.is_none()
            && costs.replenishment.is_none(),
        "open",
        "on_demand",
    )?;
    Ok(worker)
}

pub fn policy(path: &Path, case: &Case) -> Outcome {
    let budgets = [4 * GIB - 1, 4 * GIB, 8 * GIB, HIGH];
    if case.before != json!({"installed":["doc","show"],"last_used":"show"})
        || case.input != json!({"memory_bytes":budgets,"open":"doc"})
        || case.observe
            != json!({"ready":[[],["show"],["show"],["doc","show"]],"recent":"doc","without_history":[]})
        || case.failure
            != json!({"input":{"uninstalled":"table"},"reject":"InvalidHandle","keep":"installed_workers"})
    {
        return Err(invalid());
    }
    for (index, memory) in budgets.into_iter().enumerate() {
        let pool = IdlePool::new(path, memory, &[Doc, Show], Some(Show))?;
        let mut ready = Vec::new();
        for (app, name, eligible) in [
            (Doc, "doc", memory > 8 * GIB),
            (Show, "show", memory >= 4 * GIB),
        ] {
            if eligible {
                login(&pool, app)?;
                ready.push(name);
            } else {
                absent(&pool, app)?;
            }
        }
        check(
            case.observe["ready"][index] == json!(ready),
            "policy",
            "memory_tier",
        )?;
        let doc = pool.ready_pid(Doc)?;
        let show = pool.ready_pid(Show)?;
        check(doc.is_none() || doc != show, "policy", "shared_pid")?;
        retired(&pool, Table)?;
        check(
            pool.ready_pid(Doc)? == doc && pool.ready_pid(Show)? == show,
            "policy",
            "uninstalled_peer",
        )?;
        if memory == 4 * GIB {
            let mut worker = on_demand(&pool, Doc)?;
            absent(&pool, Show)?;
            let refill = pool
                .first_screen(&mut worker)?
                .ok_or_else(|| Failure::assertion("recent", "missing_refill"))?;
            start(&pool, Doc, refill)?;
            absent(&pool, Show)?;
            worker.shutdown()?;
        }
        pool.reclaim(Reclaim::Logout)?;
    }
    let pool = IdlePool::new(path, 8 * GIB, &[Doc, Show], None)?;
    absent(&pool, Doc)?;
    absent(&pool, Show)
}

fn competing_opens(pool: &IdlePool) -> Result<[Worker; 2], Failure> {
    let barrier = Barrier::new(2);
    thread::scope(|scope| {
        let peer = thread::Builder::new().spawn_scoped(scope, || {
            barrier.wait();
            pool.open(Doc, local_handshake())
        })?;
        barrier.wait();
        let local = pool.open(Doc, local_handshake());
        let remote = peer
            .join()
            .map_err(|_| Failure::assertion("open", "thread_panic"))?;
        Ok([local?, remote?])
    })
}

fn version_conflict(path: &Path, offer: Handshake) -> Outcome {
    let pool = IdlePool::new(path, HIGH, &[Doc], None)?;
    let task = pool
        .login(Doc, offer)?
        .ok_or_else(|| Failure::assertion("version", "not_scheduled"))?;
    match task.run() {
        Err(Error::VersionMismatch { expected, actual }) => {
            check(
                expected == offer && actual == local_handshake(),
                "version",
                "mismatch_details",
            )?;
        }
        Err(error) => return Err(error.into()),
        Ok(_) => return Err(Failure::assertion("version", "unexpected_success")),
    }
    check(pool.ready_pid(Doc)?.is_none(), "version", "stale_ready")?;
    let mut worker = on_demand(&pool, Doc)?;
    let session = worker.open_session()?;
    worker.close_session(session)?;
    worker.shutdown()?;
    Ok(())
}

pub fn adoption(path: &Path, case: &Case) -> Outcome {
    if case.before != json!({"installed":["doc"],"memory_bytes":HIGH})
        || case.input != json!({"hold_login":true,"concurrent_opens":2,"first_screens":2})
        || case.observe
            != json!({"while_pending":"on_demand","adoptions":1,"replenishments":1,"costs":["launch","takeover","replenishment"]})
        || case.failure
            != json!({"input":{"mismatch":["protocol","build"]},"reject":"VersionMismatch","keep":"on_demand_available"})
    {
        return Err(invalid());
    }
    let local = local_handshake();
    let pending = IdlePool::new(path, HIGH, &[Doc], None)?;
    let held = pending
        .login(Doc, local)?
        .ok_or_else(|| Failure::assertion("login", "missing"))?;
    check(
        pending.ready_pid(Doc)?.is_none(),
        "login",
        "premature_ready",
    )?;
    let worker = on_demand(&pending, Doc)?;
    let direct = worker.timings().launch;
    worker.shutdown()?;
    pending.reclaim(Reclaim::Logout)?;
    check(held.run()?.is_none(), "login", "retired_start")?;

    let pool = IdlePool::new(path, HIGH, &[Doc], None)?;
    let pid = login(&pool, Doc)?;
    let mut workers = competing_opens(&pool)?;
    check(
        workers[0].pid() != workers[1].pid() && pool.ready_pid(Doc)?.is_none(),
        "open",
        "duplicate_pid",
    )?;
    let mut adopted = None;
    let mut refill = None;
    for worker in &mut workers {
        let costs = worker.timings();
        check(
            !costs.launch.is_zero() && costs.replenishment.is_none(),
            "open",
            "launch",
        )?;
        if worker.pid() == pid {
            let takeover = costs
                .takeover
                .filter(|t| !t.is_zero())
                .ok_or_else(|| Failure::assertion("open", "missing_takeover"))?;
            adopted = Some((costs.launch, takeover));
        } else {
            check(costs.takeover.is_none(), "open", "duplicate_takeover")?;
        }
        let session = worker.open_session()?;
        create(worker, session)?;
        if let Some(task) = pool.first_screen(worker)? {
            check(refill.is_none(), "first_screen", "duplicate_task")?;
            refill = Some(task);
        }
    }
    let (launch, takeover) =
        adopted.ok_or_else(|| Failure::assertion("open", "pid_not_adopted"))?;
    let task = refill.ok_or_else(|| Failure::assertion("first_screen", "missing_refill"))?;
    check(
        pool.ready_pid(Doc)?.is_none(),
        "first_screen",
        "premature_ready",
    )?;
    let next = start(&pool, Doc, task)?;
    check(
        workers.iter().all(|w| w.pid() != next),
        "refill",
        "active_pid",
    )?;
    let reloaded = pool.open(Doc, local)?;
    let costs = reloaded.timings();
    let replenishment = costs
        .replenishment
        .filter(|t| *t >= costs.launch && !t.is_zero())
        .ok_or_else(|| Failure::assertion("refill", "timing"))?;
    check(
        reloaded.pid() == next && costs.takeover.is_some() && pool.ready_pid(Doc)?.is_none(),
        "refill",
        "handoff",
    )?;
    for mut worker in workers {
        check(
            pool.first_screen(&mut worker)?.is_none(),
            "first_screen",
            "repeat",
        )?;
        worker.shutdown()?;
    }
    reloaded.shutdown()?;
    eprintln!(
        "case={} stage=adoption launch_ns={} takeover_ns={} replenishment_ns={} on_demand_ns={}",
        case.id,
        launch.as_nanos(),
        takeover.as_nanos(),
        replenishment.as_nanos(),
        direct.as_nanos()
    );
    version_conflict(
        path,
        Handshake {
            protocol: local.protocol ^ 1,
            ..local
        },
    )?;
    version_conflict(
        path,
        Handshake {
            build: local.build ^ 1,
            ..local
        },
    )
}

pub fn retirement(path: &Path, case: &Case) -> Outcome {
    if case.before != json!({"installed":["doc","table","show"],"memory_bytes":HIGH})
        || case.input
            != json!({"events":["memory_pressure","clear_pressure","app_exit","upgrade","uninstall","logout"]})
        || case.observe
            != json!({"cancelled_refill":true,"released_ready":true,"released_session":true,"ready_after_logout":[]})
        || case.failure
            != json!({"input":{"upgrade":"doc","uninstall":"table","logout":"show"},"reject":"InvalidHandle","keep":"unaffected_apps"})
    {
        return Err(invalid());
    }
    let pool = IdlePool::new(path, HIGH, &[Doc, Table, Show], None)?;
    let mut active = on_demand(&pool, Doc)?;
    let session = active.open_session()?;
    create(&mut active, session)?;
    let refill = pool
        .first_screen(&mut active)?
        .ok_or_else(|| Failure::assertion("pressure", "missing_refill"))?;
    login(&pool, Show)?;
    pool.reclaim(Reclaim::MemoryPressure)?;
    for app in [Doc, Table, Show] {
        absent(&pool, app)?;
    }
    create(&mut active, session)?;
    pool.clear_pressure()?;
    check(
        refill.run()?.is_none() && pool.ready_pid(Doc)?.is_none(),
        "pressure",
        "revived_refill",
    )?;
    active.shutdown()?;
    let mut replacement = on_demand(&pool, Doc)?;
    invalid_handle(create(&mut replacement, session), "app_exit")?;
    let fresh = replacement.open_session()?;
    create(&mut replacement, fresh)?;
    let new_task = pool
        .first_screen(&mut replacement)?
        .ok_or_else(|| Failure::assertion("pressure", "refill_after_clear"))?;
    start(&pool, Doc, new_task)?;
    replacement.shutdown()?;
    let sheet = login(&pool, Table)?;
    let slides = login(&pool, Show)?;
    pool.reclaim(Reclaim::Upgrade(Doc))?;
    retired(&pool, Doc)?;
    check(
        pool.ready_pid(Table)? == Some(sheet) && pool.ready_pid(Show)? == Some(slides),
        "upgrade",
        "peer_lost",
    )?;
    pool.reclaim(Reclaim::Uninstall(Table))?;
    retired(&pool, Table)?;
    check(
        pool.ready_pid(Show)? == Some(slides),
        "uninstall",
        "peer_lost",
    )?;
    pool.reclaim(Reclaim::Logout)?;
    for app in [Doc, Table, Show] {
        retired(&pool, app)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIVE, catalog};

    const IDS: [&str; 3] = [
        "process.resident_policy",
        "process.resident_adoption",
        "process.resident_retirement",
    ];

    fn sample(id: &str) -> Case<'static> {
        catalog(ACTIVE, &[])
            .unwrap()
            .into_iter()
            .find(|case| case.id == id)
            .unwrap()
    }

    fn missing_worker(case: &Case) -> Failure {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("Cargo.toml")
            .join("eoc-worker");
        (case.run.unwrap())(&path, case).unwrap_err()
    }

    #[test]
    fn all_four_sections_are_checked_before_opening_a_worker() {
        for id in IDS {
            for index in 0..4 {
                let mut case = sample(id);
                let section = match index {
                    0 => &mut case.before,
                    1 => &mut case.input,
                    2 => &mut case.observe,
                    _ => &mut case.failure,
                };
                section.as_object_mut().unwrap().clear();
                let error = missing_worker(&case);
                assert_eq!(error.stage, "manifest");
                assert_eq!(error.code, "invalid_field");
            }
        }
    }

    #[test]
    fn missing_program_cannot_satisfy_an_expected_refusal() {
        for id in IDS {
            let error = missing_worker(&sample(id));
            assert_eq!(error.stage, "worker");
            assert!(error.code.starts_with("Io("));
        }
    }
}
