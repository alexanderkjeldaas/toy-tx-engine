use super::*;
use proptest::prelude::*;
use std::collections::BTreeMap;

fn positive(units: u64) -> PositiveAmount4 {
    PositiveAmount4::new(Amount4::try_from(units).expect("units fit in Amount4"))
        .expect("generated amounts are positive")
}

fn deposit(client: u16, tx: u32, units: u64) -> Transaction {
    Transaction {
        client: ClientId(client),
        tx: TxId(tx),
        operation: Operation::Deposit(positive(units)),
    }
}

fn withdrawal(client: u16, tx: u32, units: u64) -> Transaction {
    Transaction {
        client: ClientId(client),
        tx: TxId(tx),
        operation: Operation::Withdrawal(positive(units)),
    }
}

fn dispute(client: u16, tx: u32) -> Transaction {
    Transaction {
        client: ClientId(client),
        tx: TxId(tx),
        operation: Operation::Dispute,
    }
}

fn resolve(client: u16, tx: u32) -> Transaction {
    Transaction {
        client: ClientId(client),
        tx: TxId(tx),
        operation: Operation::Resolve,
    }
}

fn chargeback(client: u16, tx: u32) -> Transaction {
    Transaction {
        client: ClientId(client),
        tx: TxId(tx),
        operation: Operation::Chargeback,
    }
}

/// Independent deposit lifecycle used by the reference ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RefState {
    Deposited,
    Disputed,
    Resolved,
    ChargedBack,
}

type AccountView = (u16, u64, u64, bool);
type DepositView = BTreeMap<(u16, u32), (u64, RefState)>;

/// Deposit record in the independent integer-amount reference ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RefDeposit {
    amount: i128,
    state: RefState,
}

/// Balance-only account state used by the reference ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct RefAccount {
    available: i128,
    held: i128,
    locked: bool,
}

/// Independent ledger used as the property oracle. It deliberately uses
/// integer ten-thousandths and a different data layout from `AccountReducer`.
#[derive(Default)]
struct RefLedger {
    accounts: BTreeMap<u16, RefAccount>,
    deposits: BTreeMap<(u16, u32), RefDeposit>,
}

impl RefLedger {
    fn apply(&mut self, transaction: &Transaction) -> Result<(), ()> {
        let client = transaction.client.0;
        let tx = transaction.tx.0;
        let amount = match transaction.operation {
            Operation::Deposit(amount) | Operation::Withdrawal(amount) => {
                i128::from(u64::from(amount.get()))
            }
            _ => 0,
        };

        match transaction.operation {
            Operation::Deposit(_) => {
                if self.deposits.contains_key(&(client, tx)) {
                    return Err(());
                }
                if self
                    .accounts
                    .get(&client)
                    .is_some_and(|account| account.locked)
                {
                    return Err(());
                }

                self.accounts.entry(client).or_default().available += amount;
                self.deposits.insert(
                    (client, tx),
                    RefDeposit {
                        amount,
                        state: RefState::Deposited,
                    },
                );
            }

            Operation::Withdrawal(_) => {
                let account = self.accounts.get_mut(&client).ok_or(())?;
                if account.locked || account.available < amount {
                    return Err(());
                }
                account.available -= amount;
            }

            Operation::Dispute => {
                let record = *self.deposits.get(&(client, tx)).ok_or(())?;
                if record.state != RefState::Deposited {
                    return Err(());
                }

                let account = self.accounts.get_mut(&client).ok_or(())?;
                if account.locked || account.available < record.amount {
                    return Err(());
                }

                account.available -= record.amount;
                account.held += record.amount;
                self.deposits
                    .get_mut(&(client, tx))
                    .expect("record exists")
                    .state = RefState::Disputed;
            }

            Operation::Resolve => {
                let record = *self.deposits.get(&(client, tx)).ok_or(())?;
                if record.state != RefState::Disputed {
                    return Err(());
                }

                let account = self.accounts.get_mut(&client).ok_or(())?;
                if account.held < record.amount {
                    return Err(());
                }

                account.held -= record.amount;
                account.available += record.amount;
                self.deposits
                    .get_mut(&(client, tx))
                    .expect("record exists")
                    .state = RefState::Resolved;
            }

            Operation::Chargeback => {
                let record = *self.deposits.get(&(client, tx)).ok_or(())?;
                if record.state != RefState::Disputed {
                    return Err(());
                }

                let account = self.accounts.get_mut(&client).ok_or(())?;
                if account.held < record.amount {
                    return Err(());
                }

                account.held -= record.amount;
                account.locked = true;
                self.deposits
                    .get_mut(&(client, tx))
                    .expect("record exists")
                    .state = RefState::ChargedBack;
            }
        }

        Ok(())
    }

    fn accounts_view(&self) -> Vec<AccountView> {
        let mut accounts: Vec<_> = self
            .accounts
            .iter()
            .map(|(client, account)| {
                (
                    *client,
                    account.available as u64,
                    account.held as u64,
                    account.locked,
                )
            })
            .collect();
        accounts.sort_by_key(|(client, ..)| *client);
        accounts
    }

    fn deposits_view(&self) -> DepositView {
        self.deposits
            .iter()
            .map(|((client, tx), record)| ((*client, *tx), (record.amount as u64, record.state)))
            .collect()
    }
}

fn actual_accounts(reducer: &AccountReducer) -> Vec<AccountView> {
    let mut accounts: Vec<_> = reducer
        .accounts
        .iter()
        .map(|(client, account)| {
            (
                client.0,
                u64::from(account.available),
                u64::from(account.held),
                account.locked,
            )
        })
        .collect();
    accounts.sort_by_key(|(client, ..)| *client);
    accounts
}

fn actual_deposits(reducer: &AccountReducer) -> DepositView {
    reducer
        .deposits
        .iter()
        .map(|((client, tx), record)| {
            let state = match record.state {
                DepositState::Deposited => RefState::Deposited,
                DepositState::Disputed => RefState::Disputed,
                DepositState::Resolved => RefState::Resolved,
                DepositState::ChargedBack => RefState::ChargedBack,
            };
            ((client.0, tx.0), (u64::from(record.amount.get()), state))
        })
        .collect()
}

fn assert_invariants(reducer: &AccountReducer) {
    for (client, account) in &reducer.accounts {
        let held: u64 = reducer
            .deposits
            .iter()
            .filter(|((deposit_client, _), record)| {
                deposit_client == client && record.state == DepositState::Disputed
            })
            .map(|(_, record)| u64::from(record.amount.get()))
            .sum();

        assert_eq!(u64::from(account.held), held);
        let total = account.total().expect("total does not overflow");
        assert_eq!(
            u64::from(total),
            u64::from(account.available) + u64::from(account.held)
        );
    }
}

/// Desired final deposit lifecycle for target-directed trace generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetState {
    Deposited,
    Disputed,
    Resolved,
    ChargedBack,
}

impl From<TargetState> for RefState {
    fn from(state: TargetState) -> Self {
        match state {
            TargetState::Deposited => Self::Deposited,
            TargetState::Disputed => Self::Disputed,
            TargetState::Resolved => Self::Resolved,
            TargetState::ChargedBack => Self::ChargedBack,
        }
    }
}

/// Deposit entry in a generated target account description.
#[derive(Clone, Debug)]
struct TargetDeposit {
    tx: u32,
    units: u64,
    state: TargetState,
}

/// Desired final state from which a valid transaction trace is constructed.
#[derive(Clone, Debug)]
struct TargetAccount {
    deposits: Vec<TargetDeposit>,
    withdrawal: u64,
}

fn target_state() -> impl Strategy<Value = TargetState> {
    prop_oneof![
        Just(TargetState::Deposited),
        Just(TargetState::Disputed),
        Just(TargetState::Resolved),
        Just(TargetState::ChargedBack),
    ]
}

fn target_account() -> impl Strategy<Value = TargetAccount> {
    prop::collection::vec((1u64..=10_000u64, target_state()), 1..=6)
        .prop_flat_map(|deposits| {
            let max_withdrawal = deposits
                .iter()
                .filter(|(_, state)| {
                    matches!(*state, TargetState::Deposited | TargetState::Resolved)
                })
                .map(|(units, _)| *units)
                .sum::<u64>();
            (0u64..=max_withdrawal, Just(deposits))
        })
        .prop_map(|(withdrawal, deposits)| TargetAccount {
            deposits: deposits
                .into_iter()
                .enumerate()
                .map(|(index, (units, state))| TargetDeposit {
                    tx: index as u32 + 1,
                    units,
                    state,
                })
                .collect(),
            withdrawal,
        })
}

fn target_transactions(target: &TargetAccount) -> Vec<Transaction> {
    let mut transactions = Vec::new();

    for target_deposit in &target.deposits {
        transactions.push(deposit(0, target_deposit.tx, target_deposit.units));
    }

    for target_deposit in &target.deposits {
        if target_deposit.state != TargetState::Deposited {
            transactions.push(dispute(0, target_deposit.tx));
        }
    }

    for target_deposit in &target.deposits {
        if target_deposit.state == TargetState::Resolved {
            transactions.push(resolve(0, target_deposit.tx));
        }
    }

    if target.withdrawal > 0 {
        transactions.push(withdrawal(0, 10_000, target.withdrawal));
    }

    for target_deposit in &target.deposits {
        if target_deposit.state == TargetState::ChargedBack {
            transactions.push(chargeback(0, target_deposit.tx));
        }
    }

    transactions
}

fn expected_target(target: &TargetAccount) -> (AccountView, DepositView) {
    let total: u64 = target.deposits.iter().map(|deposit| deposit.units).sum();
    let held: u64 = target
        .deposits
        .iter()
        .filter(|deposit| deposit.state == TargetState::Disputed)
        .map(|deposit| deposit.units)
        .sum();
    let charged_back: u64 = target
        .deposits
        .iter()
        .filter(|deposit| deposit.state == TargetState::ChargedBack)
        .map(|deposit| deposit.units)
        .sum();
    let available = total
        .checked_sub(target.withdrawal)
        .and_then(|value| value.checked_sub(held))
        .and_then(|value| value.checked_sub(charged_back))
        .expect("target withdrawal is constrained");
    let locked = target
        .deposits
        .iter()
        .any(|deposit| deposit.state == TargetState::ChargedBack);

    let deposits = target
        .deposits
        .iter()
        .map(|deposit| {
            (
                (0, deposit.tx),
                (deposit.units, RefState::from(deposit.state)),
            )
        })
        .collect();

    ((0, available, held, locked), deposits)
}

fn raw_transaction() -> impl Strategy<Value = Transaction> {
    (0u16..4, 1u32..=12, 0u8..5, 1u64..=1_000).prop_map(|(client, tx, kind, units)| {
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

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn constructed_transitions_reach_target(target in target_account()) {
        let transactions = target_transactions(&target);
        let mut reducer = AccountReducer::default();

        for (index, transaction) in transactions.iter().enumerate() {
            prop_assert!(
                reducer.apply_transaction(*transaction).is_ok(),
                "operation {index} failed: {transaction:?}"
            );
        }

        let (expected_account, expected_deposits) = expected_target(&target);
        prop_assert_eq!(actual_accounts(&reducer), vec![expected_account]);
        prop_assert_eq!(actual_deposits(&reducer), expected_deposits);
        assert_invariants(&reducer);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn arbitrary_traces_match_reference(
        transactions in prop::collection::vec(raw_transaction(), 0..=40)
    ) {
        let mut reference = RefLedger::default();
        let mut reducer = AccountReducer::default();

        for (index, transaction) in transactions.iter().enumerate() {
            let expected = reference.apply(transaction);
            let actual = reducer.apply_transaction(*transaction);

            prop_assert_eq!(
                actual.is_ok(),
                expected.is_ok(),
                "step {} differed for {:?}: actual={:?}",
                index,
                transaction,
                actual
            );
            prop_assert_eq!(
                actual_accounts(&reducer),
                reference.accounts_view(),
                "accounts after step {}",
                index
            );
            prop_assert_eq!(
                actual_deposits(&reducer),
                reference.deposits_view(),
                "deposits after step {}",
                index
            );
            assert_invariants(&reducer);
        }
    }
}
