use std::io::Cursor;
use std::time::Duration;
use tokio::sync::mpsc;
use tx_engine::accounts::AccountReducer;
use tx_engine::domain::{Account, ClientId, Operation, PositiveAmount4, Transaction, TxId};
use tx_engine::engine::{
    run_map_reduce, BitWindowRouter, EngineError, LargestFirstTakeAll, Reducer, Resources,
    RunReport,
};
use tx_engine::mapper;

async fn run_csv(
    csv: &str,
    budget: u64,
    windows: Vec<u8>,
) -> (Vec<Account>, Vec<EngineError>, RunReport) {
    let (input_tx, input_rx) = mpsc::channel(64);
    let (output_tx, mut output_rx) = mpsc::unbounded_channel();
    let (error_tx, mut error_rx) = mpsc::unbounded_channel();

    let mapper_errors = error_tx.clone();
    let input = csv.to_owned();
    let mapper_task = tokio::task::spawn_blocking(move || {
        mapper::run(Cursor::new(input), input_tx, mapper_errors)
    });

    let router = BitWindowRouter::new(windows).unwrap();
    let report =
        run_map_reduce::<Transaction, AccountReducer, BitWindowRouter, LargestFirstTakeAll>(
            router,
            LargestFirstTakeAll,
            Resources(budget),
            input_rx,
            output_tx,
            error_tx.clone(),
        )
        .await
        .unwrap();

    mapper_task.await.unwrap();
    drop(error_tx);

    let mut accounts = Vec::new();
    while let Ok(account) = output_rx.try_recv() {
        accounts.push(account);
    }
    accounts.sort_by_key(|account| account.client.0);

    let mut errors = Vec::new();
    while let Ok(error) = error_rx.try_recv() {
        errors.push(error);
    }

    (accounts, errors, report)
}

async fn run_delayed(
    transactions: Vec<Transaction>,
    budget: u64,
    windows: Vec<u8>,
) -> (Vec<Account>, Vec<EngineError>, RunReport) {
    let (input_tx, input_rx) = mpsc::channel(8);
    let (output_tx, mut output_rx) = mpsc::unbounded_channel();
    let (error_tx, mut error_rx) = mpsc::unbounded_channel();

    let producer = tokio::spawn(async move {
        for transaction in transactions {
            if input_tx.send(transaction).await.is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });

    let router = BitWindowRouter::new(windows).unwrap();
    let report =
        run_map_reduce::<Transaction, AccountReducer, BitWindowRouter, LargestFirstTakeAll>(
            router,
            LargestFirstTakeAll,
            Resources(budget),
            input_rx,
            output_tx,
            error_tx.clone(),
        )
        .await
        .unwrap();

    producer.await.unwrap();
    drop(error_tx);

    let mut accounts = Vec::new();
    while let Ok(account) = output_rx.try_recv() {
        accounts.push(account);
    }
    accounts.sort_by_key(|account| account.client.0);

    let mut errors = Vec::new();
    while let Ok(error) = error_rx.try_recv() {
        errors.push(error);
    }

    (accounts, errors, report)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deposit_dispute_resolve_round_trip() {
    let csv = "\
deposit,1,1,100.00
dispute,1,1
resolve,1,1
";
    let (accounts, errors, _) = run_csv(csv, 100, vec![2, 2]).await;
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].available.to_string(), "100.0000");
    assert_eq!(accounts[0].held.to_string(), "0.0000");
    assert!(!accounts[0].locked);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chargeback_freezes_account_and_later_operations_error() {
    let csv = "\
deposit,1,1,100.00
dispute,1,1
chargeback,1,1
deposit,1,2,1.00
withdrawal,1,3,0.50
";
    let (accounts, errors, _) = run_csv(csv, 100, vec![2, 2]).await;
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].available.to_string(), "0.0000");
    assert_eq!(accounts[0].held.to_string(), "0.0000");
    assert!(accounts[0].locked);
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors
        .iter()
        .all(|error| error.to_string().contains("frozen")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_client_is_reported_as_unknown_deposit_or_wrong_client() {
    let csv = "\
deposit,1,1,10.00
dispute,2,1
";
    let (accounts, errors, _) = run_csv(csv, 100, vec![2, 2]).await;
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].client.0, 1);
    assert_eq!(accounts[0].available.to_string(), "10.0000");
    assert_eq!(errors.len(), 1);
    assert!(errors[0]
        .to_string()
        .contains("unknown deposit or wrong client"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tiny_budget_freezes_spills_and_promotes() {
    let mut csv = String::new();
    for tx in 1..=50 {
        csv.push_str(&format!("deposit,0,{tx},1.00\n"));
    }

    let (accounts, errors, report) = run_csv(&csv, 0, vec![2, 2]).await;
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].available.to_string(), "50.0000");
    assert_eq!(accounts[0].held.to_string(), "0.0000");
    assert!(report.freezes > 0, "report: {report:?}");
    assert!(report.promotions > 0, "report: {report:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn duplicate_tx_ids_are_checked_per_client_not_per_shard() {
    let one = PositiveAmount4::parse("1.00").unwrap();
    let two = PositiveAmount4::parse("2.00").unwrap();
    let transactions = vec![
        Transaction {
            client: ClientId(0),
            tx: TxId(1),
            operation: Operation::Deposit(one),
        },
        Transaction {
            client: ClientId(4096),
            tx: TxId(1),
            operation: Operation::Deposit(two),
        },
    ];

    let (high_accounts, high_errors, _) = run_delayed(transactions.clone(), 100, vec![12, 4]).await;
    let (low_accounts, low_errors, low_report) = run_delayed(transactions, 0, vec![12, 4]).await;

    assert_eq!(high_accounts, low_accounts);
    assert_eq!(high_accounts.len(), 2);
    assert!(high_errors.is_empty(), "{high_errors:?}");
    assert!(low_errors.is_empty(), "{low_errors:?}");
    assert!(low_report.promotions > 0, "report: {low_report:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn duplicate_tx_id_for_same_client_is_reported_with_any_budget() {
    let one = PositiveAmount4::parse("1.00").unwrap();
    let two = PositiveAmount4::parse("2.00").unwrap();
    let transactions = vec![
        Transaction {
            client: ClientId(0),
            tx: TxId(1),
            operation: Operation::Deposit(one),
        },
        Transaction {
            client: ClientId(0),
            tx: TxId(1),
            operation: Operation::Deposit(two),
        },
    ];

    let (high_accounts, high_errors, _) = run_delayed(transactions.clone(), 100, vec![12, 4]).await;
    let (low_accounts, low_errors, low_report) = run_delayed(transactions, 0, vec![12, 4]).await;

    assert_eq!(high_accounts, low_accounts);
    assert_eq!(high_accounts.len(), 1);
    assert_eq!(high_accounts[0].available.to_string(), "1.0000");
    assert_eq!(high_errors.len(), 1, "{high_errors:?}");
    assert_eq!(low_errors.len(), 1, "{low_errors:?}");
    assert!(high_errors[0].to_string().contains("duplicate"));
    assert!(low_errors[0].to_string().contains("duplicate"));
    assert!(low_report.promotions > 0, "report: {low_report:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oversized_amount_is_a_row_error_not_a_panic() {
    let csv = "deposit,1,1,100000000000000000\n";
    let (accounts, errors, _) = run_csv(csv, 100, vec![2, 2]).await;

    assert!(accounts.is_empty());
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].to_string().contains("too large"), "{errors:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spaced_csv_and_single_decimal_amounts_parse() {
    let csv = "\
type, client, tx, amount
deposit, 1, 1, 1.0
deposit, 2, 2, 2.0
deposit, 1, 3, 2.0
withdrawal, 1, 4, 1.5
withdrawal, 2, 5, 3.0 
";
    let (accounts, errors, _) = run_csv(csv, 100, vec![2, 2]).await;

    assert_eq!(accounts.len(), 2);
    assert_eq!(accounts[0].client.0, 1);
    assert_eq!(accounts[0].available.to_string(), "1.5000");
    assert_eq!(accounts[0].held.to_string(), "0.0000");
    assert_eq!(accounts[1].client.0, 2);
    assert_eq!(accounts[1].available.to_string(), "2.0000");
    assert_eq!(accounts[1].held.to_string(), "0.0000");
    assert_eq!(errors.len(), 1, "{errors:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mapper_errors_do_not_stop_valid_rows() {
    let csv = "\
deposit,1,1,10.00
deposit,1,2,-1.00
withdrawal,1,3,20.00
deposit,1,4,1.00
";
    let (accounts, errors, _) = run_csv(csv, 100, vec![2, 2]).await;
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].available.to_string(), "11.0000");
    assert_eq!(errors.len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn frozen_duplicate_error_is_reported_once_after_promotion() {
    let csv = "\
deposit,0,1,1.00
deposit,0,1,1.00
deposit,0,3,1.00
";
    let (accounts, errors, report) = run_csv(csv, 0, vec![2, 2]).await;
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].available.to_string(), "2.0000");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].to_string().contains("duplicate"));
    assert!(report.promotions > 0, "report: {report:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sharded_result_matches_reference_with_tiny_budget() {
    let mut seed = 0x1234_5678_9abc_def0u64;
    let mut next = || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        seed
    };

    let mut transactions = Vec::new();
    let mut csv = String::new();
    let mut deposit_txs = Vec::new();

    for index in 0..300u32 {
        let client = (next() % 16) as u16;
        let choice = next() % 10;
        let tx = TxId(index + 1);

        let transaction = match choice {
            0..=4 => {
                let amount = PositiveAmount4::parse(&format!("{}.00", 1 + next() % 10)).unwrap();
                deposit_txs.push(tx);
                csv.push_str(&format!("deposit,{client},{},{}\n", tx.0, amount));
                Transaction {
                    client: ClientId(client),
                    tx,
                    operation: Operation::Deposit(amount),
                }
            }
            5..=6 => {
                let amount = PositiveAmount4::parse(&format!("{}.00", 1 + next() % 10)).unwrap();
                csv.push_str(&format!("withdrawal,{client},{},{}\n", tx.0, amount));
                Transaction {
                    client: ClientId(client),
                    tx,
                    operation: Operation::Withdrawal(amount),
                }
            }
            _ => {
                let target = if deposit_txs.is_empty() {
                    TxId(999_999)
                } else {
                    deposit_txs[(next() as usize) % deposit_txs.len()]
                };
                let operation = match choice {
                    7 => Operation::Dispute,
                    8 => Operation::Resolve,
                    _ => Operation::Chargeback,
                };
                csv.push_str(&format!("{},{client},{}\n", operation.name(), target.0));
                Transaction {
                    client: ClientId(client),
                    tx: target,
                    operation,
                }
            }
        };

        transactions.push(transaction);
    }

    let mut reference = AccountReducer::default();
    let mut reference_errors = 0usize;
    for transaction in &transactions {
        if reference.apply_transaction(*transaction).is_err() {
            reference_errors += 1;
        }
    }
    let mut expected_accounts = reference.finish();
    expected_accounts.sort_by_key(|account| account.client.0);

    let (accounts, errors, report) = run_csv(&csv, 0, vec![2, 2]).await;
    assert_eq!(accounts, expected_accounts);
    assert_eq!(errors.len(), reference_errors, "{errors:?}");
    assert!(report.freezes > 0, "report: {report:?}");
    assert!(report.promotions > 0, "report: {report:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn frozen_reducer_can_thaw_and_replay_spill() {
    let one = PositiveAmount4::parse("1.00").unwrap();
    let deposit = |client: u16, tx: u32| Transaction {
        client: ClientId(client),
        tx: TxId(tx),
        operation: Operation::Deposit(one),
    };

    let transactions = vec![
        deposit(0, 1),
        deposit(0, 2),
        deposit(1, 3),
        deposit(2, 4),
        deposit(0, 5),
    ];

    let (accounts, errors, report) = run_delayed(transactions, 3, vec![2, 2]).await;
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(accounts.len(), 3);
    let client_0 = accounts
        .iter()
        .find(|account| account.client.0 == 0)
        .unwrap();
    assert_eq!(client_0.available.to_string(), "3.0000");
    assert!(report.freezes > 0, "report: {report:?}");
    assert!(report.thaws > 0, "report: {report:?}");
    assert_eq!(report.promotions, 0, "report: {report:?}");
}
