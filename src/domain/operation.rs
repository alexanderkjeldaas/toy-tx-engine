use super::{Amount4, ClientId, PositiveAmount4, TxId};
use serde::{Deserialize, Serialize};

/// The business action requested by one input row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operation {
    Deposit(PositiveAmount4),
    Withdrawal(PositiveAmount4),
    Dispute,
    Resolve,
    Chargeback,
}

impl Operation {
    pub fn name(self) -> &'static str {
        match self {
            Self::Deposit(_) => "deposit",
            Self::Withdrawal(_) => "withdrawal",
            Self::Dispute => "dispute",
            Self::Resolve => "resolve",
            Self::Chargeback => "chargeback",
        }
    }
}

/// A validated transaction associated with a client and lookup id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transaction {
    pub client: ClientId,
    pub tx: TxId,
    pub operation: Operation,
}

impl Transaction {
    pub fn deposit(client: ClientId, tx: TxId, amount: PositiveAmount4) -> Self {
        Self {
            client,
            tx,
            operation: Operation::Deposit(amount),
        }
    }

    pub fn amount(&self) -> Option<Amount4> {
        match self.operation {
            Operation::Deposit(amount) | Operation::Withdrawal(amount) => Some(amount.get()),
            _ => None,
        }
    }
}
