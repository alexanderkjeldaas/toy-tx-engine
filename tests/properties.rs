use proptest::prelude::*;
use tokio::sync::mpsc;
use tx_engine::accounts::AccountReducer;
use tx_engine::domain::{
    Account, Amount4, ClientId, Operation, PositiveAmount4, Transaction, TxId,
};
use tx_engine::engine::{run_map_reduce, BitWindowRouter, LargestFirstTakeAll, Resources};

fn positive(units: u64) -> PositiveAmount4 {
    PositiveAmount4::new(Amount4::try_from(units).expect("units fit in Amount4"))
        .expect("generated amounts are positive")
}

fn transaction_strategy() -> impl Strategy<Value = Transaction> {
    (0u16..16, 1u32..=10, 0u8..5, 1u64..=1_000).prop_map(|(client, tx, kind, units)| {
        let operation = match kind {
            0 => Operation::Deposit(positive(units)),
            1 => Operation::Withdrawal(positive(units)),
            2 => Operation::Dispute,
            3 => Operation::Resolve,
            _ => Operation::Chargeback,
        };
        Transaction {
            client: ClientId(client),
            tx: TxId(tx),
            operation,
        }
    })
}

fn run_engine(
    transactions: &[Transaction],
    budget: u64,
    windows: Vec<u8>,
) -> (Vec<Account>, usize) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build test runtime");

    runtime.block_on(async {
        let (input_tx, input_rx) = mpsc::channel(64);
        let (output_tx, mut output_rx) = mpsc::unbounded_channel();
        let (error_tx, mut error_rx) = mpsc::unbounded_channel();

        let input = transactions.to_vec();
        let producer = tokio::spawn(async move {
            for transaction in input {
                if input_tx.send(transaction).await.is_err() {
                    break;
                }
            }
        });

        let router = BitWindowRouter::new(windows).expect("valid test router");
        run_map_reduce::<Transaction, AccountReducer, BitWindowRouter, LargestFirstTakeAll>(
            router,
            LargestFirstTakeAll,
            Resources(budget),
            input_rx,
            output_tx,
            error_tx.clone(),
        )
        .await
        .expect("engine run succeeds");

        producer.await.expect("producer task succeeds");
        drop(error_tx);

        let mut accounts = Vec::new();
        while let Ok(account) = output_rx.try_recv() {
            accounts.push(account);
        }
        accounts.sort_by_key(|account| account.client.0);

        let mut error_count = 0;
        while error_rx.try_recv().is_ok() {
            error_count += 1;
        }

        (accounts, error_count)
    })
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 32,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn engine_results_are_budget_and_schedule_independent(
        transactions in prop::collection::vec(transaction_strategy(), 0..=30)
    ) {
        let high_budget = run_engine(&transactions, 10_000, vec![4]);
        let zero_budget = run_engine(&transactions, 0, vec![4]);
        let split_router = run_engine(&transactions, 0, vec![2, 2]);

        prop_assert_eq!(&high_budget.0, &zero_budget.0);
        prop_assert_eq!(high_budget.1, zero_budget.1);
        prop_assert_eq!(&high_budget.0, &split_router.0);
        prop_assert_eq!(high_budget.1, split_router.1);
    }
}
