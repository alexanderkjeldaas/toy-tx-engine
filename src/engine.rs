//! Generic map-reduce engine.
//!
//! The engine is independent of the account/transaction domain. It owns the
//! router, per-shard managed reducers, and the resource scheduler.
//!
//! ```text
//! ... Mapper ...
//!       │ items
//!       ▼
//! ┌────────────────────────── MapReduce ──────────────────────────┐
//! │ Router ──► shard channels ──► ManagedReducer[0..N]            │
//! │                                  │                            │
//! │                                  └──► inner Reducer / child   │
//! │                                       MapReduce               │
//! │ Scheduler ◄── Usage watch ───────┘                            │
//! │      └── Freeze / Thaw / Shutdown                             │
//! └──────────────────────────────┬────────────────────────────────┘
//!                                ▼
//!                       ... AccountCollector ...
//! ```
//!
//! Zoomed views live in `router`, `managed`, `mapreduce`, and `accounts`.

mod error;
mod log;
mod managed;
mod mapreduce;
mod protocol;
mod reducer;
mod resource;
mod router;

pub use error::EngineError;
pub use mapreduce::{run_map_reduce, RunReport};
pub use reducer::Reducer;
pub use resource::{Admission, LargestFirstTakeAll, ResourcePolicy, Resources, ShardId, Usage};
pub use router::{BitWindowRouter, RouteError, Router, RouterConfigError, ShardKey};
