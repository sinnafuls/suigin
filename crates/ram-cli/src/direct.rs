//! Commands run on the account file this process has open.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use ram_core::instance::ProcessKey;
use ram_core::{AccountId, Event, JoinTarget, LaunchStage, UserId};
use ram_engine::{Engine, EngineError};
use ram_server::LaunchSpec;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

use crate::{Exit, Failure, Launched, Launches, Output};

/// How long the engine gets to note a launch before the command ends.
const SAVE: Duration = Duration::from_secs(15);

type Interrupt = Pin<Box<dyn Future<Output = ()>>>;

pub(crate) async fn target(
    engine: &Arc<Engine>,
    spec: Option<&LaunchSpec>,
    follow: Option<&str>,
) -> Result<JoinTarget, Failure> {
    if let Some(name) = follow {
        let user = match name.parse() {
            Ok(id) => UserId(id),
            Err(_) => {
                let found = engine.api().find_user(name).await;
                found.map_err(EngineError::from)?.id
            }
        };
        return Ok(JoinTarget::FollowUser { user });
    }
    let spec = spec.cloned().unwrap_or_default();
    spec.target().map_err(|reason| {
        Failure::new(
            Exit::Usage,
            "invalid_target",
            reason,
            "Correct the command and run it again.",
        )
    })
}

pub(crate) async fn launch(
    engine: &Arc<Engine>,
    account: AccountId,
    target: JoinTarget,
    interrupt: &mut Interrupt,
    output: &mut Output<'_>,
) -> Result<(), Failure> {
    let mut events = engine.events();
    let before = last_used(engine)?;
    engine.launch(vec![(account, target)])?;
    let run = follow(engine, &mut events, &[account], interrupt, output).await;
    finish(engine, &mut events, &before, &run, None, output).await?;
    run.result()
}

pub(crate) async fn group(
    engine: &Arc<Engine>,
    name: &str,
    interrupt: &mut Interrupt,
    output: &mut Output<'_>,
) -> Result<(), Failure> {
    let mut events = engine.events();
    // Its own receiver: `finish` reads past events that the wait below needs.
    let mut exits = engine.events();
    let before = last_used(engine)?;
    if engine.launch_group(name)? == 0 {
        note_waiting(&mut events, output);
        return Err(Failure::nothing_to_start());
    }
    // The engine says how many it took. A stage is noted for each as it is
    // queued, and this engine has queued nothing else.
    let wanted: Vec<_> = engine.launch_stages()?.into_keys().collect();
    let run = follow(engine, &mut events, &wanted, interrupt, output).await;
    finish(engine, &mut events, &before, &run, Some(name), output).await?;
    // The lock that lets several clients run is ours, so it goes when we do.
    if wanted.len() > 1 && !run.interrupted && run.started().count() > 0 {
        keep_running(engine, &mut exits, &run, interrupt, output).await;
        engine.close().await?;
    }
    run.result()
}

/// The notices that arrived already, for a launch that is not waited for.
fn note_waiting(events: &mut Receiver<Event>, output: &mut Output<'_>) {
    loop {
        match events.try_recv() {
            Ok(Event::Notice {
                message, next_step, ..
            }) => output.note(&format!("{message} {}", next_step.unwrap_or_default())),
            Ok(_) | Err(TryRecvError::Lagged(_)) => {}
            Err(TryRecvError::Empty | TryRecvError::Closed) => return,
        }
    }
}

/// Only compared for equality, so the text of the time is enough.
type LastUsed = HashMap<AccountId, Option<String>>;

fn last_used(engine: &Engine) -> Result<LastUsed, EngineError> {
    let stamp = |a: ram_core::Account| (a.id, a.last_used.map(|at| at.to_string()));
    Ok(engine.accounts()?.into_iter().map(stamp).collect())
}

struct Run {
    launches: Vec<Launched>,
    processes: Vec<ProcessKey>,
    interrupted: bool,
}

impl Run {
    fn started(&self) -> impl Iterator<Item = AccountId> {
        let started = self.launches.iter().filter(|l| l.status == "started");
        started.map(|l| l.account)
    }

    fn result(&self) -> Result<(), Failure> {
        let Some(bad) = self.launches.iter().find(|l| l.status != "started") else {
            return Ok(());
        };
        let message = bad.message.clone();
        let next_step = bad.next_step.clone();
        Err(Failure::new(
            Exit::Failed,
            "launch_failed",
            message.unwrap_or_else(|| "The launch was cancelled.".to_owned()),
            next_step.unwrap_or_else(|| "Run the command again to retry.".to_owned()),
        ))
    }
}

/// Waits until every account has started, failed or been cancelled.
async fn follow(
    engine: &Engine,
    events: &mut Receiver<Event>,
    wanted: &[AccountId],
    interrupt: &mut Interrupt,
    output: &mut Output<'_>,
) -> Run {
    let mut run = Run {
        launches: Vec::new(),
        processes: Vec::new(),
        interrupted: false,
    };
    let mut waiting: HashSet<_> = wanted.iter().copied().collect();
    // Stages to look at before waiting for the next event.
    let mut missed = Vec::new();
    while !waiting.is_empty() {
        if let Some((account, stage)) = missed.pop() {
            settle(&mut run, &mut waiting, account, stage, output);
            continue;
        }
        let event = tokio::select! {
            () = interrupt.as_mut(), if !run.interrupted => {
                run.interrupted = true;
                let _ = engine.cancel_all_launches();
                continue;
            }
            event = events.recv() => event,
        };
        let (account, stage) = match event {
            Ok(Event::Launch { account, stage }) => (account, stage),
            Ok(Event::Notice {
                message, next_step, ..
            }) => {
                let next_step = next_step.unwrap_or_default();
                output.note(&format!("{message} {next_step}"));
                continue;
            }
            // Events were missed, and with them perhaps how some launches ended.
            Err(RecvError::Lagged(_)) => {
                let stages = engine.launch_stages().unwrap_or_default();
                missed = stages.into_iter().filter(|(_, s)| s.is_final()).collect();
                continue;
            }
            Ok(_) => continue,
            Err(RecvError::Closed) => break,
        };
        settle(&mut run, &mut waiting, account, stage, output);
    }
    run
}

/// Records how a waited-for account ended.
fn settle(
    run: &mut Run,
    waiting: &mut HashSet<AccountId>,
    account: AccountId,
    stage: LaunchStage,
    output: &mut Output<'_>,
) {
    if !waiting.contains(&account) {
        return;
    }
    let (status, message, next_step) = match stage {
        LaunchStage::Started { process } => {
            run.processes.extend(process);
            ("started", None, None)
        }
        LaunchStage::Failed { message, next_step } => ("failed", Some(message), Some(next_step)),
        LaunchStage::Cancelled => ("cancelled", None, None),
        LaunchStage::Waiting { rate_limited, .. } => {
            if rate_limited {
                output.note("Roblox asked us to slow down. Waiting...");
            }
            return;
        }
        _ => return,
    };
    waiting.remove(&account);
    run.launches.push(Launched {
        account,
        status,
        message,
        next_step,
    });
}

/// Waits for the engine to note what started, saves, and reports.
async fn finish(
    engine: &Engine,
    events: &mut Receiver<Event>,
    before: &LastUsed,
    run: &Run,
    group: Option<&str>,
    output: &mut Output<'_>,
) -> Result<(), Failure> {
    let noted = async {
        loop {
            let now = last_used(engine)?;
            if run.started().all(|id| now.get(&id) != before.get(&id)) {
                return Ok::<_, EngineError>(());
            }
            if matches!(events.recv().await, Err(RecvError::Closed)) {
                return Ok(());
            }
        }
    };
    if let Ok(result) = tokio::time::timeout(SAVE, noted).await {
        result?;
    }
    // Also keeps a cookie that Roblox replaced during the launch.
    engine.flush().await?;
    let names: HashMap<_, _> = engine
        .accounts()?
        .into_iter()
        .map(|a| (a.id, a.username))
        .collect();
    let report = Launches {
        group: group.map(str::to_owned),
        queued: None,
        launches: run.launches.clone(),
    };
    output.show(&report, || {
        let line = |l: &Launched| {
            let name = names.get(&l.account).map_or("?", String::as_str);
            format!("{name}: {}", l.status)
        };
        run.launches.iter().map(line).collect::<Vec<_>>().join("\n")
    });
    Ok(())
}

/// Returns when the clients of this group have closed, or on Ctrl+C.
async fn keep_running(
    engine: &Engine,
    events: &mut Receiver<Event>,
    run: &Run,
    interrupt: &mut Interrupt,
    output: &mut Output<'_>,
) {
    output.note(
        "Staying open so that these clients can run side by side. This ends when they are \
         closed. Ctrl+C ends it now and leaves them running.",
    );
    let accounts: HashSet<_> = run.started().collect();
    let mut open: HashSet<_> = run.processes.iter().copied().collect();
    loop {
        let event = tokio::select! {
            () = interrupt.as_mut() => return,
            event = events.recv() => event,
        };
        match event {
            Ok(Event::InstanceGone { process, .. }) => {
                open.remove(&process);
                // Roblox can hand a client over to another of its processes.
                let others = engine.instances().is_ok_and(|all| {
                    all.iter()
                        .any(|c| c.account.is_some_and(|a| accounts.contains(&a)))
                });
                if open.is_empty() && !others {
                    return;
                }
            }
            Err(RecvError::Closed) => return,
            // Events were missed, so ask which clients are still there.
            Err(RecvError::Lagged(_)) => {
                let Ok(all) = engine.instances() else {
                    continue;
                };
                open.retain(|p| all.iter().any(|c| c.process == *p));
                if open.is_empty() {
                    return;
                }
            }
            Ok(_) => {}
        }
    }
}
