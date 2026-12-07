use super::*;
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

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
#[derive(Clone, Default)]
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

        if self
            .accounts
            .get(&client)
            .is_some_and(|account| account.locked)
        {
            return Err(());
        }

        match transaction.operation {
            Operation::Deposit(_) => {
                if self.deposits.contains_key(&(client, tx)) {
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
                if account.available < amount {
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
                if account.available < record.amount {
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
        if account.locked {
            assert!(
                reducer
                    .deposits
                    .iter()
                    .any(|((deposit_client, _), record)| {
                        deposit_client == client && record.state == DepositState::ChargedBack
                    }),
                "a locked account must have a charged-back deposit"
            );
        }
    }
}

fn locked_clients(reducer: &AccountReducer) -> BTreeSet<u16> {
    reducer
        .accounts
        .iter()
        .filter(|(_, account)| account.locked)
        .map(|(client, _)| client.0)
        .collect()
}

fn assert_lock_monotonic(before: &BTreeSet<u16>, after: &BTreeSet<u16>) {
    assert!(
        before.is_subset(after),
        "locked clients were unlocked: before={before:?}, after={after:?}"
    );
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
        .prop_map(|(withdrawal, deposits)| {
            let mut saw_chargeback = false;
            TargetAccount {
                deposits: deposits
                    .into_iter()
                    .enumerate()
                    .map(|(index, (units, state))| {
                        let state = if state == TargetState::ChargedBack {
                            if saw_chargeback {
                                TargetState::Disputed
                            } else {
                                saw_chargeback = true;
                                TargetState::ChargedBack
                            }
                        } else {
                            state
                        };
                        TargetDeposit {
                            tx: index as u32 + 1,
                            units,
                            state,
                        }
                    })
                    .collect(),
                withdrawal,
            }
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

fn spurious_candidates(target: &TargetAccount) -> Vec<Transaction> {
    let mut candidates = Vec::new();

    if let Some(first) = target.deposits.first() {
        // Duplicate deposit key.
        candidates.push(deposit(0, first.tx, 1));
    }

    let (account, _) = expected_target(target);
    let available = account.1;
    // Withdrawal beyond the target's available balance.
    candidates.push(withdrawal(0, 50_000, available + 1));

    // Unknown transaction ids.
    candidates.push(dispute(0, 999_999));
    candidates.push(resolve(0, 999_999));
    candidates.push(chargeback(0, 999_999));

    // Wrong lifecycle state for an existing deposit.
    if let Some(deposit) = target.deposits.iter().find(|deposit| {
        matches!(
            deposit.state,
            TargetState::Resolved | TargetState::ChargedBack
        )
    }) {
        candidates.push(dispute(0, deposit.tx));
    }
    if let Some(deposit) = target
        .deposits
        .iter()
        .find(|deposit| deposit.state == TargetState::Deposited)
    {
        candidates.push(resolve(0, deposit.tx));
        candidates.push(chargeback(0, deposit.tx));
    }

    candidates
}

fn locked_target() -> impl Strategy<Value = TargetAccount> {
    target_account().prop_map(|mut target| {
        let mut saw_chargeback = false;
        for deposit in &mut target.deposits {
            if deposit.state == TargetState::ChargedBack {
                if saw_chargeback {
                    deposit.state = TargetState::Disputed;
                } else {
                    saw_chargeback = true;
                }
            }
        }
        if !saw_chargeback {
            if let Some(first) = target.deposits.first_mut() {
                first.state = TargetState::ChargedBack;
            }
        }
        let max_withdrawal = target
            .deposits
            .iter()
            .filter(|deposit| {
                matches!(
                    deposit.state,
                    TargetState::Deposited | TargetState::Resolved
                )
            })
            .map(|deposit| deposit.units)
            .sum::<u64>();
        target.withdrawal = target.withdrawal.min(max_withdrawal);
        target
    })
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
        let mut locked = locked_clients(&reducer);

        for (index, transaction) in transactions.iter().enumerate() {
            prop_assert!(
                reducer.apply_transaction(*transaction).is_ok(),
                "operation {index} failed: {transaction:?}"
            );
            let next_locked = locked_clients(&reducer);
            assert_lock_monotonic(&locked, &next_locked);
            locked = next_locked;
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
        let mut locked = locked_clients(&reducer);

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
            let next_locked = locked_clients(&reducer);
            assert_lock_monotonic(&locked, &next_locked);
            locked = next_locked;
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

    #[test]
    fn target_state_rejects_spurious_operations(
        target in target_account(),
        random_candidates in prop::collection::vec(raw_transaction(), 0..=8),
    ) {
        let transactions = target_transactions(&target);
        let mut reference = RefLedger::default();
        let mut reducer = AccountReducer::default();

        for transaction in &transactions {
            prop_assert!(reference.apply(transaction).is_ok());
            prop_assert!(reducer.apply_transaction(*transaction).is_ok());
        }

        let mut candidates = spurious_candidates(&target);
        candidates.extend(random_candidates);

        for (index, candidate) in candidates.iter().enumerate() {
            let mut probe = reference.clone();
            if probe.apply(candidate).is_err() {
                let before_accounts = actual_accounts(&reducer);
                let before_deposits = actual_deposits(&reducer);
                let result = reducer.apply_transaction(*candidate);
                prop_assert!(
                    result.is_err(),
                    "spurious candidate {index} was accepted: {:?}",
                    candidate
                );
                prop_assert_eq!(actual_accounts(&reducer), before_accounts);
                prop_assert_eq!(actual_deposits(&reducer), before_deposits);
            }
        }
    }

    #[test]
    fn frozen_account_rejects_all_later_operations(target in locked_target()) {
        let mut reference = RefLedger::default();
        let mut reducer = AccountReducer::default();
        let mut locked = locked_clients(&reducer);

        for transaction in &target_transactions(&target) {
            prop_assert!(reference.apply(transaction).is_ok());
            prop_assert!(reducer.apply_transaction(*transaction).is_ok());
            let next_locked = locked_clients(&reducer);
            assert_lock_monotonic(&locked, &next_locked);
            locked = next_locked;
        }

        prop_assert!(locked.contains(&0));
        prop_assert_eq!(actual_accounts(&reducer), reference.accounts_view());
        let before_accounts = actual_accounts(&reducer);
        let before_deposits = actual_deposits(&reducer);

        let existing_tx = target.deposits.first().map(|deposit| deposit.tx).unwrap_or(1);
        let tail = [
            deposit(0, 100_000, 5_000),
            withdrawal(0, 100_001, 1_000),
            dispute(0, existing_tx),
            resolve(0, existing_tx),
            chargeback(0, existing_tx),
            dispute(0, 100_002),
        ];

        for (index, transaction) in tail.iter().enumerate() {
            let expected = reference.apply(transaction);
            let actual = reducer.apply_transaction(*transaction);
            prop_assert!(
                actual.is_err() && expected.is_err(),
                "frozen operation {index} was accepted: {:?}",
                transaction
            );
            prop_assert_eq!(
                actual_accounts(&reducer),
                before_accounts.clone(),
                "frozen accounts changed after step {}",
                index
            );
            prop_assert_eq!(
                actual_deposits(&reducer),
                before_deposits.clone(),
                "frozen deposits changed after step {}",
                index
            );
            let next_locked = locked_clients(&reducer);
            assert_lock_monotonic(&locked, &next_locked);
            locked = next_locked;
        }

        prop_assert!(locked.contains(&0));
    }
}
