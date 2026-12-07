use super::{Amount4, ClientId, PositiveAmount4};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Current balances and frozen state for one client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub client: ClientId,
    pub available: Amount4,
    pub held: Amount4,
    /// Once true (chargeback), the account is immutable and all later
    /// transactions are rejected.
    pub locked: bool,
}

impl Account {
    pub fn new(client: ClientId) -> Self {
        Self {
            client,
            available: Amount4::ZERO,
            held: Amount4::ZERO,
            locked: false,
        }
    }

    pub fn total(&self) -> Option<Amount4> {
        self.available.checked_add(self.held)
    }
}

/// Lifecycle of a deposit that may be disputed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DepositState {
    Deposited,
    Disputed,
    Resolved,
    ChargedBack,
}

impl fmt::Display for DepositState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Deposited => "deposited",
            Self::Disputed => "disputed",
            Self::Resolved => "resolved",
            Self::ChargedBack => "charged_back",
        };
        f.write_str(name)
    }
}

/// Deposit amount, owner, and current dispute state retained for lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DepositRecord {
    pub client: ClientId,
    pub amount: PositiveAmount4,
    pub state: DepositState,
}
