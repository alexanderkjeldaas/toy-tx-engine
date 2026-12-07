use super::*;
use proptest::prelude::*;

/// Minimal shard-key wrapper used by the router properties.
struct Key(u16);

impl ShardKey for Key {
    fn shard_key(&self) -> u64 {
        u64::from(self.0)
    }
}

fn windows_strategy() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(1u8..=4, 1..=5).prop_filter("fits in a u16 client id", |windows| {
        windows.iter().map(|width| u32::from(*width)).sum::<u32>() <= 16
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn every_client_reconstructs_from_its_leaf_path(
        windows in windows_strategy(),
        client in 0u16..=u16::MAX,
    ) {
        let mut router = BitWindowRouter::new(windows.clone()).unwrap();
        let mut path = Vec::new();

        loop {
            let shard = router.route(&Key(client)).unwrap();
            path.push(shard);
            match Router::<Key>::child(&router, shard) {
                Some(child) => router = child,
                None => break,
            }
        }

        prop_assert_eq!(path.len(), windows.len());

        let total_bits: u32 = windows.iter().map(|width| u32::from(*width)).sum();
        let covered_mask = if total_bits == 0 {
            0
        } else {
            (1u64 << total_bits) - 1
        };

        let mut reconstructed = 0u64;
        let mut offset = 0u32;
        for (shard, width) in path.iter().zip(windows.iter()) {
            reconstructed |= (shard.0 as u64) << offset;
            offset += u32::from(*width);
        }
        prop_assert_eq!(reconstructed, u64::from(client) & covered_mask);
    }

    #[test]
    fn child_rejects_clients_from_another_root_shard(
        windows in windows_strategy(),
        left in 0u16..=u16::MAX,
        right in 0u16..=u16::MAX,
    ) {
        prop_assume!(windows.len() >= 2);
        let root = BitWindowRouter::new(windows).unwrap();
        let left_shard = root.route(&Key(left)).unwrap();
        let right_shard = root.route(&Key(right)).unwrap();
        prop_assume!(left_shard != right_shard);

        let child = Router::<Key>::child(&root, left_shard).unwrap();
        prop_assert!(child.route(&Key(right)).is_err());
    }

    #[test]
    fn invalid_window_configurations_are_rejected(
        windows in prop::collection::vec(any::<u8>(), 0..=8)
    ) {
        let total: u32 = windows.iter().map(|width| u32::from(*width)).sum();
        let too_wide = windows
            .iter()
            .any(|width| u32::from(*width) >= usize::BITS);
        let expected_ok = !windows.is_empty() && total <= 64 && !too_wide;

        prop_assert_eq!(BitWindowRouter::new(windows).is_ok(), expected_ok);
    }
}
