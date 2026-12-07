use super::*;
use proptest::prelude::*;

fn active_strategy() -> impl Strategy<Value = Vec<(ShardId, Resources)>> {
    prop::collection::vec(0u64..=1_000, 0..=20).prop_map(|resources| {
        resources
            .into_iter()
            .enumerate()
            .map(|(index, resources)| (ShardId(index), Resources(resources)))
            .collect()
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn eviction_selects_a_maximally_used_reducer(
        active in active_strategy()
    ) {
        let mut policy = LargestFirstTakeAll;
        let selected = policy.choose_eviction(&active);
        let maximum = active.iter().map(|(_, resources)| *resources).max();

        match (selected, maximum) {
            (None, None) => {}
            (Some(shard), Some(maximum)) => {
                let resources = active
                    .iter()
                    .find(|(candidate, _)| *candidate == shard)
                    .map(|(_, resources)| *resources)
                    .expect("selected shard is active");
                prop_assert_eq!(resources, maximum);
            }
            _ => prop_assert!(false, "selection and maximum disagree"),
        }
    }

    #[test]
    fn admission_thaws_the_smallest_fitting_reducer_or_promotes(
        frozen in active_strategy(),
        free in 0u64..=1_000,
    ) {
        let mut policy = LargestFirstTakeAll;
        let selected = policy.choose_admission(&frozen, Resources(free));

        let smallest = frozen
            .iter()
            .min_by_key(|(_, resources)| *resources)
            .copied();

        match (selected, smallest) {
            (None, None) => {}
            (Some(Admission::Thaw(shard)), Some((expected, resources))) => {
                prop_assert_eq!(shard, expected);
                prop_assert!(resources <= Resources(free));
            }
            (Some(Admission::Promote(shard)), Some((expected, resources))) => {
                prop_assert_eq!(shard, expected);
                prop_assert!(resources > Resources(free));
            }
            _ => prop_assert!(false, "admission and smallest frozen reducer disagree"),
        }
    }
}
