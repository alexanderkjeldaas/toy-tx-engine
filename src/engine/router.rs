//! Recursive shard router.
//!
//! ```text
//! ... MapReduce ...
//!       │ item
//!       ▼
//! ┌──────────────────┐
//! │ parent Router    │  route(key) = current bit window
//! └───┬────┬────┬────┘
//!     │    │    └──────────────► shard N ──► ...
//!     │    └───────────────────► ...
//!     ▼
//! ┌──────────────────────────────┐
//! │ child Router                 │
//! │ asserts ancestor bits        │
//! │ routes the next bit window   │
//! └──────────────┬───────────────┘
//!                ▼
//!              ... ManagedReducer ...
//! ```
//!
//! A child router is self-contained: it rejects items outside its ancestor
//! shard's domain instead of relying on the map-reduce engine to mask bits.

use super::resource::ShardId;
use std::sync::Arc;
use thiserror::Error;

/// Extracts the stable key used for shard routing.
pub trait ShardKey {
    fn shard_key(&self) -> u64;
}

/// Failure when an item does not belong to a child router's domain.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum RouteError {
    #[error(
        "item is outside this router's shard domain (expected low bits {expected:#x}, got {actual:#x})"
    )]
    OutOfDomain { expected: u64, actual: u64 },
}

/// Invalid bit-window schedule supplied to a router.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum RouterConfigError {
    #[error("router needs at least one bit window")]
    Empty,

    #[error("bit windows exceed a 64-bit key")]
    TotalWidthTooLarge,

    #[error("bit window width {width} does not fit in usize")]
    WindowTooWide { width: u8 },
}

/// A router maps an item to a child shard, and can refine itself into the
/// router for one of those shards.
///
/// The child router asserts the bits consumed by its ancestors, so a nested
/// map-reduce cannot accidentally receive an item from a sibling domain.
pub trait Router<I>: Clone + Send + Sync + 'static {
    fn fanout(&self) -> usize;

    fn route(&self, item: &I) -> Result<ShardId, RouteError>;

    /// `None` means this router cannot be refined further.
    fn child(&self, shard: ShardId) -> Option<Self>;
}

/// Routes on successive, contiguous bit windows of a 64-bit key.
///
/// With `[12, 4]`, the root looks at bits 0..12; its child looks at bits
/// 12..16 and asserts bits 0..12. A child cannot be created after the last
/// window.
#[derive(Clone, Debug)]
pub struct BitWindowRouter {
    windows: Arc<[u8]>,
    depth: usize,
    offset: u32,
    expected: u64,
}

impl BitWindowRouter {
    pub fn new(windows: Vec<u8>) -> Result<Self, RouterConfigError> {
        if windows.is_empty() {
            return Err(RouterConfigError::Empty);
        }

        let total: u32 = windows.iter().map(|width| *width as u32).sum();
        if total > 64 {
            return Err(RouterConfigError::TotalWidthTooLarge);
        }

        if let Some(width) = windows
            .iter()
            .copied()
            .find(|width| *width as u32 >= usize::BITS)
        {
            return Err(RouterConfigError::WindowTooWide { width });
        }

        Ok(Self {
            windows: windows.into(),
            depth: 0,
            offset: 0,
            expected: 0,
        })
    }

    pub fn depth(&self) -> usize {
        self.depth
    }

    fn width(&self) -> u32 {
        self.windows[self.depth] as u32
    }

    fn fanout_count(&self) -> usize {
        1usize
            .checked_shl(self.width())
            .expect("bit window does not fit in usize")
    }
}

impl<I: ShardKey> Router<I> for BitWindowRouter {
    fn fanout(&self) -> usize {
        self.fanout_count()
    }

    fn route(&self, item: &I) -> Result<ShardId, RouteError> {
        let key = item.shard_key();
        let lower_mask = low_mask(self.offset);
        if key & lower_mask != self.expected {
            return Err(RouteError::OutOfDomain {
                expected: self.expected,
                actual: key & lower_mask,
            });
        }

        let shard = (key >> self.offset) & low_mask(self.width());
        Ok(ShardId(shard as usize))
    }

    fn child(&self, shard: ShardId) -> Option<Self> {
        if shard.0 >= self.fanout_count() || self.depth + 1 >= self.windows.len() {
            return None;
        }

        let next_offset = self.offset + self.width();
        let expected = self.expected | ((shard.0 as u64) << self.offset);

        Some(Self {
            windows: Arc::clone(&self.windows),
            depth: self.depth + 1,
            offset: next_offset,
            expected,
        })
    }
}

fn low_mask(bits: u32) -> u64 {
    if bits == 0 {
        0
    } else if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal shard-key wrapper used by router tests.
    struct Key(u16);

    impl ShardKey for Key {
        fn shard_key(&self) -> u64 {
            self.0 as u64
        }
    }

    #[test]
    fn root_then_child_uses_next_window() {
        let root = BitWindowRouter::new(vec![12, 4]).unwrap();
        assert_eq!(Router::<Key>::fanout(&root), 4096);

        let item = Key(0xABCD);
        let outer = root.route(&item).unwrap();
        assert_eq!(outer, ShardId(0xBCD));

        let child = Router::<Key>::child(&root, outer).unwrap();
        assert_eq!(Router::<Key>::fanout(&child), 16);
        assert_eq!(child.route(&item).unwrap(), ShardId(0xA));
        assert!(Router::<Key>::child(&child, ShardId(0xA)).is_none());
    }

    #[test]
    fn child_rejects_siblings() {
        let root = BitWindowRouter::new(vec![12, 4]).unwrap();
        let outer = root.route(&Key(0xABCD)).unwrap();
        let child = Router::<Key>::child(&root, outer).unwrap();

        assert!(child.route(&Key(0xABCE)).is_err());
        assert!(child.route(&Key(0xBBCD)).is_ok());
    }

    #[test]
    fn all_clients_are_covered() {
        let root = BitWindowRouter::new(vec![8, 8]).unwrap();
        for client in 0u16..=u16::MAX {
            let item = Key(client);
            let outer = root.route(&item).unwrap();
            let child = Router::<Key>::child(&root, outer).unwrap();
            let inner = child.route(&item).unwrap();
            let reconstructed = ((inner.0 as u16) << 8) | outer.0 as u16;
            assert_eq!(reconstructed, client);
        }
    }

    #[test]
    fn invalid_window_configurations_are_rejected() {
        assert!(matches!(
            BitWindowRouter::new(vec![]),
            Err(RouterConfigError::Empty)
        ));
        assert!(matches!(
            BitWindowRouter::new(vec![32, 33]),
            Err(RouterConfigError::TotalWidthTooLarge)
        ));
        assert!(matches!(
            BitWindowRouter::new(vec![64]),
            Err(RouterConfigError::WindowTooWide { width: 64 })
        ));
    }
}

#[cfg(test)]
mod proptests;
