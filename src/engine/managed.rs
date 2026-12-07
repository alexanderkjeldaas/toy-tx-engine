//! Async protocol adapter for one reducer shard.
//!
//! ```text
//! ... Scheduler ...                       ... Router ...
//!        │ control                              │ data
//!        ▼                                      ▼
//! ┌────────────────── ManagedReducer ───────────────────┐
//! │ active:  item ──► inner.apply                        │
//! │ frozen:  item ──► spill log ──► disk                 │
//! │ freeze:  inner.snapshot ──► disk                     │
//! │ thaw:    disk ──► restore ──► replay spill log       │
//! │ usage:   watch::Usage ──► ...                        │
//! └───────────────────────────┬──────────────────────────┘
//!                             ▼
//!                     AccountReducer
//!                     or child MapReduce
//! ```
//!
//! This is the only engine component that knows about channels, snapshots,
//! spill files, and freeze/thaw commands. The inner `Reducer` remains a pure
//! synchronous state machine.

use super::error::EngineError;
use super::log::{load_snapshot, save_snapshot, LogReader, LogWriter};
use super::protocol::{Control, SchedulerEvent};
use super::reducer::Reducer;
use super::resource::{Resources, ShardId, Usage};
use std::path::PathBuf;
use tokio::sync::{mpsc, watch};

/// Whether a managed reducer is applying items or spilling them while frozen.
enum Mode<I> {
    Active,
    Frozen {
        snapshot_usage: Resources,
        spilled_cost: Resources,
        spill: LogWriter<I>,
    },
}

/// Static per-shard configuration for a managed reducer task.
pub(crate) struct ManagedReducerConfig {
    pub shard: ShardId,
    pub work_dir: PathBuf,
}

/// The async protocol adapter around a business reducer.
///
/// This is the component that consumes data and control channels, reports
/// resource usage, snapshots state, and spills to disk while frozen.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_managed_reducer<R>(
    mut inner: R,
    config: ManagedReducerConfig,
    mut data_rx: mpsc::Receiver<R::Item>,
    mut control_rx: mpsc::Receiver<Control>,
    usage_tx: watch::Sender<Usage>,
    events_tx: mpsc::UnboundedSender<SchedulerEvent>,
    output_tx: mpsc::UnboundedSender<R::Output>,
    error_tx: mpsc::UnboundedSender<EngineError>,
) -> Result<(), EngineError>
where
    R: Reducer + Default,
{
    let shard = config.shard;
    let history_path = config.work_dir.join("history.log");
    let snapshot_path = config.work_dir.join("snapshot.bin");
    let spill_path = config.work_dir.join("spill.log");

    let mut history = LogWriter::<R::Item>::create(&history_path).await?;
    let mut mode = Mode::Active;
    let mut sealed = false;
    // Business errors are buffered until this reducer is a leaf that actually
    // finishes. If it is promoted, the child map-reduce replays the history
    // and reports the errors exactly once.
    let mut business_errors: Vec<EngineError> = Vec::new();

    loop {
        tokio::select! {
            biased;

            command = control_rx.recv() => {
                match command {
                    Some(Control::Freeze { ack }) => {
                        if matches!(&mode, Mode::Active) {
                            history.flush().await?;

                            let snapshot = inner.snapshot();
                            save_snapshot(&snapshot_path, &snapshot).await?;

                            let snapshot_usage = inner.used();
                            let spill = LogWriter::<R::Item>::create(&spill_path).await?;
                            mode = Mode::Frozen {
                                snapshot_usage,
                                spilled_cost: Resources::ZERO,
                                spill,
                            };

                            publish_usage(shard, &inner, &mode, &usage_tx, &events_tx);
                            let _ = events_tx.send(SchedulerEvent::Frozen {
                                shard,
                                wanted: snapshot_usage,
                            });
                        }
                        let _ = ack.send(());
                    }

                    Some(Control::Thaw { ack }) => {
                        let previous = std::mem::replace(&mut mode, Mode::Active);
                        if let Mode::Frozen { mut spill, .. } = previous {
                            spill.flush().await?;
                            drop(spill);

                            let snapshot = load_snapshot(&snapshot_path).await?;
                            inner = R::restore(snapshot);

                            let mut reader = LogReader::<R::Item>::open(&spill_path).await?;
                            while let Some(item) = reader.next().await? {
                                apply_item(&mut inner, item, shard, &mut business_errors);
                            }

                            publish_usage(shard, &inner, &mode, &usage_tx, &events_tx);
                            let _ = events_tx.send(SchedulerEvent::Thawed {
                                shard,
                                used: inner.used(),
                            });
                        }
                        let _ = ack.send(());

                        if sealed {
                            flush_errors(&mut business_errors, &error_tx);
                            let reducer = std::mem::take(&mut inner);
                            finish_and_emit(reducer, &output_tx);
                            let _ = events_tx.send(SchedulerEvent::Finished { shard });
                            break;
                        }
                    }

                    Some(Control::Shutdown { ack }) => {
                        let _ = history.flush().await;
                        let _ = ack.send(());
                        break;
                    }

                    None => break,
                }
            }

            item = data_rx.recv(), if !sealed => {
                match item {
                    Some(item) => {
                        history.append(&item).await?;

                        match &mut mode {
                            Mode::Active => {
                                apply_item(&mut inner, item, shard, &mut business_errors);
                            }
                            Mode::Frozen { spilled_cost, spill, .. } => {
                                let cost = inner.cost_hint(&item);
                                spill.append(&item).await?;
                                *spilled_cost = spilled_cost.saturating_add(cost);
                            }
                        }

                        publish_usage(shard, &inner, &mode, &usage_tx, &events_tx);
                        // Give the scheduler a chance to observe pressure
                        // before this reducer consumes another item.
                        tokio::task::yield_now().await;
                    }

                    None => {
                        history.flush().await?;
                        sealed = true;

                        match &mode {
                            Mode::Active => {
                                flush_errors(&mut business_errors, &error_tx);
                                let reducer = std::mem::take(&mut inner);
                                finish_and_emit(reducer, &output_tx);
                                let _ = events_tx.send(SchedulerEvent::Finished { shard });
                                break;
                            }
                            Mode::Frozen { snapshot_usage, spilled_cost, .. } => {
                                let wanted = snapshot_usage.saturating_add(*spilled_cost);
                                let _ = events_tx.send(SchedulerEvent::Sealed { shard, wanted });
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

fn publish_usage<R: Reducer>(
    shard: ShardId,
    inner: &R,
    mode: &Mode<R::Item>,
    usage_tx: &watch::Sender<Usage>,
    events_tx: &mpsc::UnboundedSender<SchedulerEvent>,
) {
    let usage = match mode {
        Mode::Active => Usage {
            used: inner.used(),
            wanted: None,
        },
        Mode::Frozen {
            snapshot_usage,
            spilled_cost,
            ..
        } => Usage {
            used: Resources::ZERO,
            wanted: Some(snapshot_usage.saturating_add(*spilled_cost)),
        },
    };

    let _ = usage_tx.send(usage);
    let _ = events_tx.send(SchedulerEvent::UsageChanged(shard));
}

fn apply_item<R: Reducer>(
    inner: &mut R,
    item: R::Item,
    shard: ShardId,
    business_errors: &mut Vec<EngineError>,
) {
    if let Err(error) = inner.apply(item) {
        business_errors.push(EngineError::Reducer {
            shard: shard.0,
            message: error.to_string(),
        });
    }
}

fn flush_errors(
    business_errors: &mut Vec<EngineError>,
    error_tx: &mpsc::UnboundedSender<EngineError>,
) {
    for error in business_errors.drain(..) {
        let _ = error_tx.send(error);
    }
}

fn finish_and_emit<R: Reducer>(inner: R, output_tx: &mpsc::UnboundedSender<R::Output>) {
    for output in inner.finish() {
        let _ = output_tx.send(output);
    }
}
