use super::resource::Resources;
use serde::{de::DeserializeOwned, Serialize};
use std::fmt::Display;

/// The business state machine. It is channel-agnostic and synchronous.
pub trait Reducer: Send + 'static {
    type Item: Serialize + DeserializeOwned + Send + Sync + 'static;
    type Output: Send + 'static;
    type Error: Display + Send + 'static;
    type Snapshot: Serialize + DeserializeOwned + Send + Sync + 'static;

    fn apply(&mut self, item: Self::Item) -> Result<(), Self::Error>;

    /// Current resource usage of the in-memory state.
    fn used(&self) -> Resources;

    /// Estimated resources this item will add if it is later replayed.
    fn cost_hint(&self, item: &Self::Item) -> Resources;

    fn snapshot(&self) -> Self::Snapshot;

    fn restore(snapshot: Self::Snapshot) -> Self;

    fn finish(self) -> Vec<Self::Output>;
}
