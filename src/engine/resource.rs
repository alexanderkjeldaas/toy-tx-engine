use serde::{Deserialize, Serialize};
use std::ops::{Add, Sub};

/// Index of a reducer within one map-reduce level.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct ShardId(pub usize);

/// Abstract unit of reducer state, here one retained deposit record.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Resources(pub u64);

impl Resources {
    pub const ZERO: Self = Self(0);

    pub fn saturating_add(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }

    pub fn saturating_sub(self, other: Self) -> Self {
        Self(self.0.saturating_sub(other.0))
    }
}

impl Add for Resources {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self(self.0 + rhs.0)
    }
}

impl Sub for Resources {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self::Output {
        Self(self.0 - rhs.0)
    }
}

/// Resource report published by a reducer for scheduling decisions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// Resources currently held by an active reducer.
    pub used: Resources,
    /// Resources needed to thaw this reducer fully. `None` while active.
    pub wanted: Option<Resources>,
}

/// Scheduler decision for a sealed reducer at end of stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    Thaw(ShardId),
    Promote(ShardId),
}

/// Global policy for evicting and admitting reducers.
///
/// Reducers only report local facts. This policy is the only place that makes
/// global decisions about which reducer to freeze or thaw. The current
/// protocol takes all resources from the selected victim; partial shrinking
/// would be a new control operation.
pub trait ResourcePolicy: Send + 'static {
    fn choose_eviction(&mut self, active: &[(ShardId, Resources)]) -> Option<ShardId>;

    fn choose_admission(
        &mut self,
        frozen: &[(ShardId, Resources)],
        free: Resources,
    ) -> Option<Admission>;
}

/// Freeze the largest active reducer, taking all of its resources.
/// At admission time, thaw the smallest frozen reducer that fits.
#[derive(Clone, Copy, Debug, Default)]
pub struct LargestFirstTakeAll;

impl ResourcePolicy for LargestFirstTakeAll {
    fn choose_eviction(&mut self, active: &[(ShardId, Resources)]) -> Option<ShardId> {
        active
            .iter()
            .max_by_key(|(_, resources)| *resources)
            .map(|(shard, _)| *shard)
    }

    fn choose_admission(
        &mut self,
        frozen: &[(ShardId, Resources)],
        free: Resources,
    ) -> Option<Admission> {
        let (shard, wanted) = frozen.iter().min_by_key(|(_, wanted)| *wanted)?;
        if *wanted <= free {
            Some(Admission::Thaw(*shard))
        } else {
            Some(Admission::Promote(*shard))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn largest_first() {
        let mut policy = LargestFirstTakeAll;
        let active = [
            (ShardId(0), Resources(2)),
            (ShardId(1), Resources(9)),
            (ShardId(2), Resources(4)),
        ];
        assert_eq!(policy.choose_eviction(&active), Some(ShardId(1)));
    }

    #[test]
    fn smallest_fitting_is_admitted_first() {
        let mut policy = LargestFirstTakeAll;
        let frozen = [
            (ShardId(0), Resources(9)),
            (ShardId(1), Resources(3)),
            (ShardId(2), Resources(7)),
        ];
        assert_eq!(
            policy.choose_admission(&frozen, Resources(4)),
            Some(Admission::Thaw(ShardId(1)))
        );
        assert_eq!(
            policy.choose_admission(&frozen, Resources(2)),
            Some(Admission::Promote(ShardId(1)))
        );
    }
}

#[cfg(test)]
mod proptests;
