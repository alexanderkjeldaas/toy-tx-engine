use super::resource::{Resources, ShardId};
use tokio::sync::oneshot;

/// Commands sent by the scheduler to one managed reducer.
pub enum Control {
    Freeze { ack: oneshot::Sender<()> },
    Thaw { ack: oneshot::Sender<()> },
    Shutdown { ack: oneshot::Sender<()> },
}

/// Lifecycle and resource notifications sent from reducers to the scheduler.
#[derive(Debug)]
pub enum SchedulerEvent {
    UsageChanged(ShardId),
    Frozen { shard: ShardId, wanted: Resources },
    Sealed { shard: ShardId, wanted: Resources },
    Thawed { shard: ShardId, used: Resources },
    Finished { shard: ShardId },
    Failed { shard: ShardId, message: String },
    RouterDone,
    Fatal(String),
}
