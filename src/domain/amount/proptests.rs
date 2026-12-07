use super::*;
use proptest::prelude::*;

fn text_for_units(units: u128) -> String {
    format!("{}.{:04}", units / 10_000, units % 10_000)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn u64_ten_thousandths_round_trip(units in 0u64..=u64::MAX) {
        let amount = Amount4::try_from(units).expect("all u64 units are representable");
        prop_assert_eq!(u64::from(amount), units);

        let rendered = amount.format4();
        let fractional = rendered
            .split_once('.')
            .map(|(_, fractional)| fractional.len())
            .unwrap_or(0);
        prop_assert_eq!(fractional, 4);
        prop_assert_eq!(Amount4::parse(&rendered).unwrap(), amount);
    }

    #[test]
    fn checked_arithmetic_matches_integer_oracle(a in 0u64..=u64::MAX, b in 0u64..=u64::MAX) {
        let left = Amount4::try_from(a).unwrap();
        let right = Amount4::try_from(b).unwrap();

        let expected_add = a
            .checked_add(b)
            .map(|sum| Amount4::try_from(sum).unwrap());
        prop_assert_eq!(left.checked_add(right), expected_add);

        let expected_sub = (a >= b).then(|| Amount4::try_from(a - b).unwrap());
        prop_assert_eq!(left.checked_sub(right), expected_sub);
    }

    #[test]
    fn positive_amounts_require_nonzero(value in 0u64..=u64::MAX) {
        let amount = Amount4::try_from(value).unwrap();
        prop_assert_eq!(
            PositiveAmount4::new(amount).is_ok(),
            value > 0
        );
    }

    #[test]
    fn oversized_values_are_rejected(extra in 1u64..=1_000_000) {
        let units = u128::from(u64::MAX) + u128::from(extra);
        prop_assert_eq!(
            Amount4::parse(&text_for_units(units)),
            Err(AmountError::TooLarge)
        );
    }

    #[test]
    fn arbitrary_text_does_not_panic(
        chars in prop::collection::vec(any::<char>(), 0..=32)
    ) {
        let text: String = chars.into_iter().collect();
        let _ = Amount4::parse(&text);
    }
}
