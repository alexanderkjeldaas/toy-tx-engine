use super::*;
use crate::domain::Amount4;
use proptest::prelude::*;

fn valid_row() -> impl Strategy<Value = (csv::StringRecord, Transaction)> {
    (any::<u16>(), any::<u32>(), 0u8..5, 1u64..=u64::MAX).prop_map(|(client, tx, kind, units)| {
        let amount =
            PositiveAmount4::new(Amount4::try_from(units).expect("generated units fit in Amount4"))
                .expect("generated units are positive");

        let (operation, amount_text) = match kind {
            0 => (Operation::Deposit(amount), Some(amount.to_string())),
            1 => (Operation::Withdrawal(amount), Some(amount.to_string())),
            2 => (Operation::Dispute, None),
            3 => (Operation::Resolve, None),
            _ => (Operation::Chargeback, None),
        };

        let mut fields = vec![
            operation.name().to_owned(),
            client.to_string(),
            tx.to_string(),
        ];
        if let Some(amount_text) = amount_text {
            fields.push(amount_text);
        }

        let mut record = csv::StringRecord::new();
        for field in fields {
            record.push_field(&field);
        }

        (
            record,
            Transaction {
                client: ClientId(client),
                tx: TxId(tx),
                operation,
            },
        )
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn valid_rows_round_trip_through_the_mapper((record, expected) in valid_row()) {
        prop_assert_eq!(parse_record(&record).unwrap(), expected);
    }
}
