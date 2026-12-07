//! Account business reducer.
//!
//! ```text
//! ... ManagedReducer ...
//!           │ Transaction
//!           ▼
//! ┌──────────────── AccountReducer ─────────────────┐
//! │ accounts: client ──► Account                    │
//! │ deposits: (client, tx) ──► DepositRecord        │
//! │                                                  │
//! │ Deposit / Withdrawal / Dispute / Resolve /       │
//! │ Chargeback                                       │
//! └─────────────────────────┬────────────────────────┘
//!                           ▼
//!                   Accounts / errors
//!                           ...
//! ```
//!
//! `locked` means frozen: it becomes true on chargeback and never clears.
//! A frozen account is immutable; every later operation is rejected and the
//! reported balances remain unchanged.

use crate::domain::{
    Account, Amount4, ClientId, DepositRecord, DepositState, Operation, PositiveAmount4,
    Transaction, TxId,
};
use crate::engine::{Reducer, Resources, ShardKey};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use thiserror::Error;

impl ShardKey for Transaction {
    fn shard_key(&self) -> u64 {
        self.client.0 as u64
    }
}

impl ShardKey for Account {
    fn shard_key(&self) -> u64 {
        self.client.0 as u64
    }
}

/// Business-rule failures produced while reducing account transactions.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum BusinessError {
    #[error("account {client} does not exist")]
    UnknownAccount { client: ClientId },

    #[error("account {client} is frozen")]
    AccountFrozen { client: ClientId },

    #[error("duplicate transaction id {tx} for client {client}")]
    DuplicateTx { client: ClientId, tx: TxId },

    #[error("unknown deposit or wrong client for transaction {tx} (client {client})")]
    UnknownDepositOrWrongClient { tx: TxId, client: ClientId },

    #[error("transaction {tx} is {state}, expected {expected}")]
    WrongState {
        tx: TxId,
        state: DepositState,
        expected: &'static str,
    },

    #[error(
        "insufficient available funds for client {client}: available {available}, requested {requested}"
    )]
    InsufficientAvailable {
        client: ClientId,
        available: Amount4,
        requested: PositiveAmount4,
    },

    #[error("held balance invariant violated for transaction {tx}")]
    HeldInvariant { tx: TxId },

    #[error("amount overflow")]
    AmountOverflow,
}

/// Per-shard business reducer holding accounts and disputable deposits.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AccountReducer {
    accounts: HashMap<ClientId, Account>,
    // Keyed by both client and tx id so duplicate checks are per client, not
    // per reducer shard. Promotion changes shard boundaries; it must not change
    // validation or account output for the same input.
    deposits: HashMap<(ClientId, TxId), DepositRecord>,
}

impl AccountReducer {
    pub fn apply_transaction(&mut self, transaction: Transaction) -> Result<(), BusinessError> {
        let Transaction {
            client,
            tx,
            operation,
        } = transaction;

        match operation {
            Operation::Deposit(amount) => self.deposit(client, tx, amount),
            Operation::Withdrawal(amount) => self.withdraw(client, amount),
            Operation::Dispute => self.dispute(client, tx),
            Operation::Resolve => self.resolve(client, tx),
            Operation::Chargeback => self.chargeback(client, tx),
        }
    }

    fn deposit(
        &mut self,
        client: ClientId,
        tx: TxId,
        amount: PositiveAmount4,
    ) -> Result<(), BusinessError> {
        if self
            .accounts
            .get(&client)
            .is_some_and(|account| account.locked)
        {
            return Err(BusinessError::AccountFrozen { client });
        }
        if self.deposits.contains_key(&(client, tx)) {
            return Err(BusinessError::DuplicateTx { client, tx });
        }

        let current_available = self
            .accounts
            .get(&client)
            .map(|account| account.available)
            .unwrap_or(Amount4::ZERO);

        let new_available = current_available
            .checked_add(amount.get())
            .ok_or(BusinessError::AmountOverflow)?;

        let account = self
            .accounts
            .entry(client)
            .or_insert_with(|| Account::new(client));
        account.available = new_available;
        self.deposits.insert(
            (client, tx),
            DepositRecord {
                client,
                amount,
                state: DepositState::Deposited,
            },
        );
        Ok(())
    }

    fn withdraw(&mut self, client: ClientId, amount: PositiveAmount4) -> Result<(), BusinessError> {
        let account = self
            .accounts
            .get_mut(&client)
            .ok_or(BusinessError::UnknownAccount { client })?;

        if account.locked {
            return Err(BusinessError::AccountFrozen { client });
        }

        let available = account.available.checked_sub(amount.get()).ok_or(
            BusinessError::InsufficientAvailable {
                client,
                available: account.available,
                requested: amount,
            },
        )?;

        account.available = available;
        Ok(())
    }

    fn dispute(&mut self, client: ClientId, tx: TxId) -> Result<(), BusinessError> {
        if self
            .accounts
            .get(&client)
            .is_some_and(|account| account.locked)
        {
            return Err(BusinessError::AccountFrozen { client });
        }

        let record = match self.deposits.get(&(client, tx)) {
            Some(record) => *record,
            None => {
                return Err(BusinessError::UnknownDepositOrWrongClient { tx, client });
            }
        };

        if record.state != DepositState::Deposited {
            return Err(BusinessError::WrongState {
                tx,
                state: record.state,
                expected: "deposited",
            });
        }

        let account = self
            .accounts
            .get_mut(&client)
            .ok_or(BusinessError::UnknownAccount { client })?;

        let available = account.available.checked_sub(record.amount.get()).ok_or(
            BusinessError::InsufficientAvailable {
                client,
                available: account.available,
                requested: record.amount,
            },
        )?;
        let held = account
            .held
            .checked_add(record.amount.get())
            .ok_or(BusinessError::AmountOverflow)?;

        account.available = available;
        account.held = held;
        self.deposits
            .get_mut(&(client, tx))
            .expect("deposit record exists")
            .state = DepositState::Disputed;
        Ok(())
    }

    fn resolve(&mut self, client: ClientId, tx: TxId) -> Result<(), BusinessError> {
        if self
            .accounts
            .get(&client)
            .is_some_and(|account| account.locked)
        {
            return Err(BusinessError::AccountFrozen { client });
        }

        let record = match self.deposits.get(&(client, tx)) {
            Some(record) => *record,
            None => {
                return Err(BusinessError::UnknownDepositOrWrongClient { tx, client });
            }
        };

        if record.state != DepositState::Disputed {
            return Err(BusinessError::WrongState {
                tx,
                state: record.state,
                expected: "disputed",
            });
        }

        let account = self
            .accounts
            .get_mut(&client)
            .ok_or(BusinessError::UnknownAccount { client })?;

        let held = account
            .held
            .checked_sub(record.amount.get())
            .ok_or(BusinessError::HeldInvariant { tx })?;
        let available = account
            .available
            .checked_add(record.amount.get())
            .ok_or(BusinessError::AmountOverflow)?;

        account.held = held;
        account.available = available;
        self.deposits
            .get_mut(&(client, tx))
            .expect("deposit record exists")
            .state = DepositState::Resolved;
        Ok(())
    }

    fn chargeback(&mut self, client: ClientId, tx: TxId) -> Result<(), BusinessError> {
        if self
            .accounts
            .get(&client)
            .is_some_and(|account| account.locked)
        {
            return Err(BusinessError::AccountFrozen { client });
        }

        let record = match self.deposits.get(&(client, tx)) {
            Some(record) => *record,
            None => {
                return Err(BusinessError::UnknownDepositOrWrongClient { tx, client });
            }
        };

        if record.state != DepositState::Disputed {
            return Err(BusinessError::WrongState {
                tx,
                state: record.state,
                expected: "disputed",
            });
        }

        let account = self
            .accounts
            .get_mut(&client)
            .ok_or(BusinessError::UnknownAccount { client })?;

        let held = account
            .held
            .checked_sub(record.amount.get())
            .ok_or(BusinessError::HeldInvariant { tx })?;

        account.held = held;
        account.locked = true;
        self.deposits
            .get_mut(&(client, tx))
            .expect("deposit record exists")
            .state = DepositState::ChargedBack;
        Ok(())
    }
}

impl Reducer for AccountReducer {
    type Item = Transaction;
    type Output = Account;
    type Error = BusinessError;
    type Snapshot = Self;

    fn apply(&mut self, item: Self::Item) -> Result<(), Self::Error> {
        self.apply_transaction(item)
    }

    fn used(&self) -> Resources {
        Resources(self.deposits.len() as u64)
    }

    fn cost_hint(&self, item: &Self::Item) -> Resources {
        match item.operation {
            Operation::Deposit(_) => Resources(1),
            _ => Resources::ZERO,
        }
    }

    fn snapshot(&self) -> Self::Snapshot {
        self.clone()
    }

    fn restore(snapshot: Self::Snapshot) -> Self {
        snapshot
    }

    fn finish(self) -> Vec<Self::Output> {
        let mut accounts: Vec<_> = self.accounts.into_values().collect();
        accounts.sort_by_key(|account| account.client);
        accounts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Operation;

    fn client(id: u16) -> ClientId {
        ClientId(id)
    }

    fn tx(id: u32) -> TxId {
        TxId(id)
    }

    fn amount(value: &str) -> PositiveAmount4 {
        PositiveAmount4::parse(value).unwrap()
    }

    fn deposit(reducer: &mut AccountReducer, client: ClientId, tx_id: TxId, value: &str) {
        reducer
            .apply_transaction(Transaction {
                client,
                tx: tx_id,
                operation: Operation::Deposit(amount(value)),
            })
            .unwrap();
    }

    #[test]
    fn deposit_withdraw_and_dispute_resolve() {
        let mut reducer = AccountReducer::default();
        deposit(&mut reducer, client(1), tx(10), "100.00");
        reducer
            .apply_transaction(Transaction {
                client: client(1),
                tx: tx(11),
                operation: Operation::Withdrawal(amount("30.00")),
            })
            .unwrap();

        let account = reducer.accounts.get(&client(1)).unwrap();
        assert_eq!(account.available.to_string(), "70.0000");

        // The deposit is only 100, and available is 70, so this must fail.
        assert!(matches!(
            reducer.apply_transaction(Transaction {
                client: client(1),
                tx: tx(10),
                operation: Operation::Dispute,
            }),
            Err(BusinessError::InsufficientAvailable { .. })
        ));

        deposit(&mut reducer, client(1), tx(12), "50.00");
        reducer
            .apply_transaction(Transaction {
                client: client(1),
                tx: tx(12),
                operation: Operation::Dispute,
            })
            .unwrap();
        let account = reducer.accounts.get(&client(1)).unwrap();
        assert_eq!(account.available.to_string(), "70.0000");
        assert_eq!(account.held.to_string(), "50.0000");

        reducer
            .apply_transaction(Transaction {
                client: client(1),
                tx: tx(12),
                operation: Operation::Resolve,
            })
            .unwrap();
        let account = reducer.accounts.get(&client(1)).unwrap();
        assert_eq!(account.available.to_string(), "120.0000");
        assert_eq!(account.held.to_string(), "0.0000");
    }

    #[test]
    fn chargeback_locks_account() {
        let mut reducer = AccountReducer::default();
        deposit(&mut reducer, client(1), tx(10), "100.00");
        reducer
            .apply_transaction(Transaction {
                client: client(1),
                tx: tx(10),
                operation: Operation::Dispute,
            })
            .unwrap();
        reducer
            .apply_transaction(Transaction {
                client: client(1),
                tx: tx(10),
                operation: Operation::Chargeback,
            })
            .unwrap();

        let account = reducer.accounts.get(&client(1)).unwrap();
        assert_eq!(account.available.to_string(), "0.0000");
        assert_eq!(account.held.to_string(), "0.0000");
        assert!(account.locked);

        // A frozen account is immutable: every later operation is rejected.
        for operation in [
            Operation::Deposit(amount("2.00")),
            Operation::Withdrawal(amount("0.50")),
            Operation::Dispute,
            Operation::Resolve,
            Operation::Chargeback,
        ] {
            assert!(matches!(
                reducer.apply_transaction(Transaction {
                    client: client(1),
                    tx: tx(11),
                    operation,
                }),
                Err(BusinessError::AccountFrozen { .. })
            ));
        }

        let account = reducer.accounts.get(&client(1)).unwrap();
        assert_eq!(account.available.to_string(), "0.0000");
        assert_eq!(account.held.to_string(), "0.0000");
        assert!(account.locked);
    }

    #[test]
    fn unknown_or_wrong_client_is_reported() {
        let mut reducer = AccountReducer::default();
        deposit(&mut reducer, client(1), tx(10), "10.00");

        assert!(matches!(
            reducer.apply_transaction(Transaction {
                client: client(2),
                tx: tx(10),
                operation: Operation::Dispute,
            }),
            Err(BusinessError::UnknownDepositOrWrongClient { .. })
        ));

        assert!(matches!(
            reducer.apply_transaction(Transaction {
                client: client(2),
                tx: tx(99),
                operation: Operation::Resolve,
            }),
            Err(BusinessError::UnknownDepositOrWrongClient { .. })
        ));
    }

    #[test]
    fn wrong_state_and_duplicate_are_reported() {
        let mut reducer = AccountReducer::default();
        deposit(&mut reducer, client(1), tx(10), "10.00");
        assert!(matches!(
            reducer.apply_transaction(Transaction {
                client: client(1),
                tx: tx(10),
                operation: Operation::Deposit(amount("1.00")),
            }),
            Err(BusinessError::DuplicateTx { .. })
        ));
        assert!(matches!(
            reducer.apply_transaction(Transaction {
                client: client(1),
                tx: tx(10),
                operation: Operation::Resolve,
            }),
            Err(BusinessError::WrongState { .. })
        ));
    }
}

#[cfg(test)]
mod proptests;
