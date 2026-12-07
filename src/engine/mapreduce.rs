//! Map-reduce scheduler and recursive promotion.
//!
//! ```text
//! ... ManagedReducers ...                 ... Router ...
//!         │ watch::Usage
//!         ▼
//! ┌──────────────── Scheduler ─────────────────┐
//! │ active usage / budget / freeze-in-flight   │
//! │ ResourcePolicy::choose_eviction            │
//! │ ResourcePolicy::choose_admission           │
//! └───────┬────────────────────────┬───────────┘
//!         │ Freeze / Thaw          │ Promote
//!         ▼                        ▼
//!   ... ManagedReducer ...    child MapReduce
//! ```
//!
//! The scheduler is part of the map-reduce component, not the managed
//! reducer. It observes usage reports and sends control commands; managed
//! reducers own the mechanics of snapshot and spill.

use super::error::EngineError;
use super::log::replay_log;
use super::managed::{run_managed_reducer, ManagedReducerConfig};
use super::protocol::{Control, SchedulerEvent};
use super::reducer::Reducer;
use super::resource::{Admission, ResourcePolicy, Resources, ShardId, Usage};
use super::router::Router;
use serde::{de::DeserializeOwned, Serialize};
use std::path::PathBuf;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

/// Summary of scheduling activity for one map-reduce run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunReport {
    pub reducers: usize,
    pub freezes: usize,
    pub thaws: usize,
    pub promotions: usize,
}

impl RunReport {
    fn merge(&mut self, other: RunReport) {
        self.freezes += other.freezes;
        self.thaws += other.thaws;
        self.promotions += other.promotions;
    }
}

/// Lifecycle state of one reducer in the scheduler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Active,
    Freezing,
    Frozen,
    Sealed,
    Finished,
    Promoted,
}

/// Scheduler-owned bookkeeping and channels for one shard.
struct ShardState {
    status: Status,
    used: Resources,
    wanted: Resources,
    control: mpsc::Sender<Control>,
    usage: watch::Receiver<Usage>,
    history_path: PathBuf,
    join: Option<JoinHandle<()>>,
}

/// Run one map-reduce level.
///
/// `router.fanout()` determines the number of reducers at this level. A child
/// map-reduce is started with `router.child(shard)` and the same scheduler
/// logic, just with a smaller fanout and its own budget.
pub async fn run_map_reduce<I, R, RT, P>(
    router: RT,
    mut policy: P,
    budget: Resources,
    input: mpsc::Receiver<I>,
    output: mpsc::UnboundedSender<R::Output>,
    errors: mpsc::UnboundedSender<EngineError>,
) -> Result<RunReport, EngineError>
where
    I: Serialize + DeserializeOwned + Send + Sync + 'static,
    R: Reducer<Item = I> + Default + Send + 'static,
    RT: Router<I>,
    P: ResourcePolicy + Clone,
{
    let shard_count = router.fanout();
    if shard_count == 0 {
        return Err(EngineError::internal("router fanout must be at least one"));
    }

    let work_dir = tempfile::tempdir()
        .map_err(|error| EngineError::io("create map-reduce work directory", error))?;

    let (events_tx, mut events_rx) = mpsc::unbounded_channel();
    let mut states = Vec::with_capacity(shard_count);
    let mut data_senders = Vec::with_capacity(shard_count);

    for shard_index in 0..shard_count {
        let shard = ShardId(shard_index);
        let shard_dir = work_dir.path().join(format!("shard-{shard_index}"));
        tokio::fs::create_dir_all(&shard_dir)
            .await
            .map_err(|error| EngineError::io("create shard directory", error))?;

        let (data_tx, data_rx) = mpsc::channel(64);
        let (control_tx, control_rx) = mpsc::channel(8);
        let (usage_tx, usage_rx) = watch::channel(Usage::default());

        let config = ManagedReducerConfig {
            shard,
            work_dir: shard_dir.clone(),
        };

        let reducer_events = events_tx.clone();
        let failure_events = events_tx.clone();
        let reducer_output = output.clone();
        let reducer_errors = errors.clone();
        let inner = R::default();

        let join = tokio::spawn(async move {
            if let Err(error) = run_managed_reducer(
                inner,
                config,
                data_rx,
                control_rx,
                usage_tx,
                reducer_events,
                reducer_output,
                reducer_errors,
            )
            .await
            {
                let _ = failure_events.send(SchedulerEvent::Failed {
                    shard,
                    message: error.to_string(),
                });
            }
        });

        states.push(ShardState {
            status: Status::Active,
            used: Resources::ZERO,
            wanted: Resources::ZERO,
            control: control_tx,
            usage: usage_rx,
            history_path: shard_dir.join("history.log"),
            join: Some(join),
        });
        data_senders.push(data_tx);
    }

    let router_events = events_tx.clone();
    let router_for_task = router.clone();
    let router_join = tokio::spawn(async move {
        match route_loop(input, router_for_task, data_senders).await {
            Ok(()) => {
                let _ = router_events.send(SchedulerEvent::RouterDone);
            }
            Err(error) => {
                let _ = router_events.send(SchedulerEvent::Fatal(error.to_string()));
            }
        }
    });

    drop(events_tx);

    let mut report = RunReport {
        reducers: shard_count,
        ..RunReport::default()
    };
    let mut active_used = Resources::ZERO;
    let mut freeze_in_flight = false;
    let mut router_done = false;
    let mut fatal: Option<EngineError> = None;

    loop {
        if router_done
            && states
                .iter()
                .all(|state| matches!(state.status, Status::Finished | Status::Sealed))
        {
            match admit_all::<R, RT, P>(
                &router,
                &mut policy,
                budget,
                &mut states,
                &mut events_rx,
                &mut active_used,
                &mut freeze_in_flight,
                &mut router_done,
                &output,
                &errors,
                &mut report,
            )
            .await
            {
                Ok(()) => break,
                Err(error) => {
                    fatal = Some(error);
                    break;
                }
            }
        }

        let event = match events_rx.recv().await {
            Some(event) => event,
            None => {
                fatal = Some(EngineError::internal(
                    "scheduler event channel closed before all reducers finished",
                ));
                break;
            }
        };

        if let Err(error) = apply_event(
            event,
            &mut states,
            &mut active_used,
            &mut freeze_in_flight,
            &mut router_done,
        ) {
            fatal = Some(error);
            break;
        }

        match maybe_evict(
            &mut states,
            &mut policy,
            active_used,
            &mut freeze_in_flight,
            budget,
        )
        .await
        {
            Ok(true) => report.freezes += 1,
            Ok(false) => {}
            Err(error) => {
                fatal = Some(error);
                break;
            }
        }
    }

    if let Some(error) = fatal {
        shutdown_all(&mut states).await;
        let _ = router_join.await;
        return Err(error);
    }

    drain_joins(&mut states).await?;
    router_join
        .await
        .map_err(|error| EngineError::internal(format!("router task panicked: {error}")))?;

    Ok(report)
}

async fn route_loop<I, RT>(
    mut input: mpsc::Receiver<I>,
    router: RT,
    shards: Vec<mpsc::Sender<I>>,
) -> Result<(), EngineError>
where
    I: Send + 'static,
    RT: Router<I>,
{
    while let Some(item) = input.recv().await {
        let shard = router.route(&item).map_err(|error| EngineError::Route {
            message: error.to_string(),
        })?;

        let sender = shards.get(shard.0).ok_or_else(|| {
            EngineError::internal(format!("router returned invalid shard {}", shard.0))
        })?;

        sender
            .send(item)
            .await
            .map_err(|_| EngineError::internal(format!("shard {} data channel closed", shard.0)))?;
    }

    Ok(())
}

fn apply_event(
    event: SchedulerEvent,
    states: &mut [ShardState],
    active_used: &mut Resources,
    freeze_in_flight: &mut bool,
    router_done: &mut bool,
) -> Result<(), EngineError> {
    match event {
        SchedulerEvent::UsageChanged(shard) => {
            let state = states.get_mut(shard.0).ok_or_else(|| {
                EngineError::internal(format!("usage event for unknown shard {}", shard.0))
            })?;
            let usage = *state.usage.borrow();

            match state.status {
                Status::Active | Status::Freezing => {
                    let old = state.used;
                    let new = usage.used;
                    if new >= old {
                        *active_used = active_used.saturating_add(new.saturating_sub(old));
                    } else {
                        *active_used = active_used.saturating_sub(old.saturating_sub(new));
                    }
                    state.used = new;
                }
                Status::Frozen | Status::Sealed => {
                    if let Some(wanted) = usage.wanted {
                        state.wanted = wanted;
                    }
                }
                Status::Finished | Status::Promoted => {}
            }
        }

        SchedulerEvent::Frozen { shard, wanted } => {
            let state = states.get_mut(shard.0).ok_or_else(|| {
                EngineError::internal(format!("freeze event for unknown shard {}", shard.0))
            })?;

            if matches!(state.status, Status::Active | Status::Freezing) {
                let was_freezing = state.status == Status::Freezing;
                *active_used = active_used.saturating_sub(state.used);
                state.used = Resources::ZERO;
                state.status = Status::Frozen;
                state.wanted = wanted;
                if was_freezing {
                    *freeze_in_flight = false;
                }
            }
        }

        SchedulerEvent::Sealed { shard, wanted } => {
            let state = states.get_mut(shard.0).ok_or_else(|| {
                EngineError::internal(format!("sealed event for unknown shard {}", shard.0))
            })?;

            if matches!(state.status, Status::Active | Status::Freezing) {
                let was_freezing = state.status == Status::Freezing;
                *active_used = active_used.saturating_sub(state.used);
                state.used = Resources::ZERO;
                state.wanted = wanted;
                state.status = Status::Sealed;
                if was_freezing {
                    *freeze_in_flight = false;
                }
            } else if state.status == Status::Frozen {
                state.wanted = wanted;
                state.status = Status::Sealed;
            }
        }

        SchedulerEvent::Thawed { shard, used } => {
            let state = states.get_mut(shard.0).ok_or_else(|| {
                EngineError::internal(format!("thaw event for unknown shard {}", shard.0))
            })?;

            if matches!(state.status, Status::Frozen | Status::Sealed) {
                state.status = Status::Active;
                state.used = used;
                *active_used = active_used.saturating_add(used);
            }
        }

        SchedulerEvent::Finished { shard } => {
            let state = states.get_mut(shard.0).ok_or_else(|| {
                EngineError::internal(format!("finish event for unknown shard {}", shard.0))
            })?;

            if matches!(state.status, Status::Active | Status::Freezing) {
                let was_freezing = state.status == Status::Freezing;
                *active_used = active_used.saturating_sub(state.used);
                if was_freezing {
                    *freeze_in_flight = false;
                }
            }
            state.used = Resources::ZERO;
            state.status = Status::Finished;
        }

        SchedulerEvent::Failed { shard, message } => {
            return Err(EngineError::Reducer {
                shard: shard.0,
                message,
            });
        }

        SchedulerEvent::RouterDone => {
            *router_done = true;
        }

        SchedulerEvent::Fatal(message) => {
            return Err(EngineError::Internal { message });
        }
    }

    Ok(())
}

async fn maybe_evict<P: ResourcePolicy>(
    states: &mut [ShardState],
    policy: &mut P,
    active_used: Resources,
    freeze_in_flight: &mut bool,
    budget: Resources,
) -> Result<bool, EngineError> {
    if *freeze_in_flight || active_used <= budget {
        return Ok(false);
    }

    let active: Vec<(ShardId, Resources)> = states
        .iter()
        .enumerate()
        .filter(|(_, state)| state.status == Status::Active)
        .map(|(index, state)| (ShardId(index), state.used))
        .collect();

    let Some(victim) = policy.choose_eviction(&active) else {
        return Ok(false);
    };

    let state = states.get_mut(victim.0).ok_or_else(|| {
        EngineError::internal(format!("policy selected invalid shard {}", victim.0))
    })?;

    let (ack_tx, _ack_rx) = oneshot::channel();
    if state
        .control
        .send(Control::Freeze { ack: ack_tx })
        .await
        .is_err()
    {
        // The reducer already exited; its terminal event is on the way.
        return Ok(false);
    }

    state.status = Status::Freezing;
    *freeze_in_flight = true;
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
async fn admit_all<R, RT, P>(
    router: &RT,
    policy: &mut P,
    budget: Resources,
    states: &mut [ShardState],
    events_rx: &mut mpsc::UnboundedReceiver<SchedulerEvent>,
    active_used: &mut Resources,
    freeze_in_flight: &mut bool,
    router_done: &mut bool,
    output: &mpsc::UnboundedSender<R::Output>,
    errors: &mpsc::UnboundedSender<EngineError>,
    report: &mut RunReport,
) -> Result<(), EngineError>
where
    R: Reducer + Default,
    RT: Router<R::Item>,
    P: ResourcePolicy + Clone,
{
    loop {
        let frozen: Vec<(ShardId, Resources)> = states
            .iter()
            .enumerate()
            .filter(|(_, state)| state.status == Status::Sealed)
            .map(|(index, state)| (ShardId(index), state.wanted))
            .collect();

        if frozen.is_empty() {
            break;
        }

        let free = budget.saturating_sub(*active_used);
        let admission = policy.choose_admission(&frozen, free).ok_or_else(|| {
            EngineError::internal("resource policy returned no admission decision")
        })?;

        match admission {
            Admission::Thaw(shard) => {
                send_thaw(states, shard).await?;
                report.thaws += 1;
                wait_for_finished(
                    shard,
                    events_rx,
                    states,
                    active_used,
                    freeze_in_flight,
                    router_done,
                )
                .await?;
            }

            Admission::Promote(shard) => {
                if let Some(child_router) = router.child(shard) {
                    let child_report = promote::<R::Item, R, RT, P>(
                        shard,
                        child_router,
                        states,
                        budget,
                        policy,
                        output,
                        errors,
                    )
                    .await?;
                    report.promotions += 1;
                    report.merge(child_report);
                } else {
                    // No client bits remain: this is the single-hot-client
                    // fallback. Process it even though it exceeds the budget.
                    send_thaw(states, shard).await?;
                    report.thaws += 1;
                    wait_for_finished(
                        shard,
                        events_rx,
                        states,
                        active_used,
                        freeze_in_flight,
                        router_done,
                    )
                    .await?;
                }
            }
        }
    }

    Ok(())
}

async fn send_thaw(states: &mut [ShardState], shard: ShardId) -> Result<(), EngineError> {
    let state = states
        .get_mut(shard.0)
        .ok_or_else(|| EngineError::internal(format!("cannot thaw unknown shard {}", shard.0)))?;
    let (ack_tx, _ack_rx) = oneshot::channel();
    state
        .control
        .send(Control::Thaw { ack: ack_tx })
        .await
        .map_err(|_| EngineError::internal(format!("shard {} control channel closed", shard.0)))
}

async fn wait_for_finished(
    shard: ShardId,
    events_rx: &mut mpsc::UnboundedReceiver<SchedulerEvent>,
    states: &mut [ShardState],
    active_used: &mut Resources,
    freeze_in_flight: &mut bool,
    router_done: &mut bool,
) -> Result<(), EngineError> {
    loop {
        match states
            .get(shard.0)
            .map(|state| state.status)
            .ok_or_else(|| EngineError::internal(format!("unknown shard {}", shard.0)))?
        {
            Status::Finished | Status::Promoted => return Ok(()),
            _ => {}
        }

        let event = events_rx.recv().await.ok_or_else(|| {
            EngineError::internal("scheduler event channel closed while waiting for thaw")
        })?;

        apply_event(event, states, active_used, freeze_in_flight, router_done)?;
    }
}

async fn promote<I, R, RT, P>(
    shard: ShardId,
    child_router: RT,
    states: &mut [ShardState],
    budget: Resources,
    policy: &P,
    output: &mpsc::UnboundedSender<R::Output>,
    errors: &mpsc::UnboundedSender<EngineError>,
) -> Result<RunReport, EngineError>
where
    I: Serialize + DeserializeOwned + Send + Sync + 'static,
    R: Reducer<Item = I> + Default + Send + 'static,
    RT: Router<I>,
    P: ResourcePolicy + Clone,
{
    {
        let state = states.get_mut(shard.0).ok_or_else(|| {
            EngineError::internal(format!("cannot promote unknown shard {}", shard.0))
        })?;

        let (ack_tx, ack_rx) = oneshot::channel();
        let _ = state.control.send(Control::Shutdown { ack: ack_tx }).await;
        let _ = ack_rx.await;

        if let Some(join) = state.join.take() {
            let _ = join.await;
        }
    }

    let history_path = states[shard.0].history_path.clone();
    let (child_tx, child_rx) = mpsc::channel(128);
    let replay_join = tokio::spawn(async move { replay_log(&history_path, child_tx).await });

    let child_result = Box::pin(run_map_reduce::<I, R, RT, P>(
        child_router,
        policy.clone(),
        budget,
        child_rx,
        output.clone(),
        errors.clone(),
    ))
    .await;

    let replay_result = replay_join
        .await
        .map_err(|error| EngineError::internal(format!("history replay task panicked: {error}")))?;

    let child_report = child_result?;
    replay_result?;

    states[shard.0].status = Status::Promoted;
    Ok(child_report)
}

async fn shutdown_all(states: &mut [ShardState]) {
    for state in states.iter_mut() {
        if !matches!(state.status, Status::Finished | Status::Promoted) {
            let (ack_tx, ack_rx) = oneshot::channel();
            let _ = state.control.send(Control::Shutdown { ack: ack_tx }).await;
            let _ = ack_rx.await;
        }
    }

    for state in states.iter_mut() {
        if let Some(join) = state.join.take() {
            let _ = join.await;
        }
    }
}

async fn drain_joins(states: &mut [ShardState]) -> Result<(), EngineError> {
    for state in states.iter_mut() {
        if let Some(join) = state.join.take() {
            join.await.map_err(|error| {
                EngineError::internal(format!("reducer task panicked: {error}"))
            })?;
        }
    }
    Ok(())
}
