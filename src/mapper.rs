//! CSV input adapter.
//!
//! ```text
//! ... CSV bytes ...
//!        │
//!        ▼
//! ┌──────────┐   errors   ┌───────────┐
//! │  Mapper  ├───────────►│ ErrorSink │
//! └────┬─────┘            └───────────┘
//!      │ Transaction
//!      ▼
//! ... MapReduce ...
//! ```
//!
//! The mapper validates row shape, ids, operation names, and amounts. It does
//! not know about accounts or reducer state.

use crate::domain::{ClientId, Operation, PositiveAmount4, Transaction, TxId};
use crate::engine::EngineError;
use std::io::Read;
use tokio::sync::mpsc;

/// Parse CSV rows into validated transactions, sending each valid transaction
/// on `transactions` and each row-level failure on `errors`.
///
/// This function performs blocking I/O and uses `blocking_send`; call it from a
/// blocking thread such as `tokio::task::spawn_blocking`.
pub fn run<R: Read>(
    reader: R,
    transactions: mpsc::Sender<Transaction>,
    errors: mpsc::UnboundedSender<EngineError>,
) {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(reader);

    let mut first_record = true;

    for result in reader.records() {
        match result {
            Ok(record) => {
                let line = record
                    .position()
                    .map(|position| position.line())
                    .unwrap_or(0);

                if first_record {
                    first_record = false;
                    if record
                        .get(0)
                        .map(|field| field.eq_ignore_ascii_case("type"))
                        .unwrap_or(false)
                    {
                        continue;
                    }
                }

                match parse_record(&record) {
                    Ok(transaction) => {
                        if transactions.blocking_send(transaction).is_err() {
                            break;
                        }
                    }
                    Err(message) => {
                        let _ = errors.send(EngineError::Input { line, message });
                    }
                }
            }
            Err(error) => {
                let line = error
                    .position()
                    .map(|position| position.line())
                    .unwrap_or(0);
                let _ = errors.send(EngineError::Input {
                    line,
                    message: error.to_string(),
                });
            }
        }
    }
}

fn parse_record(record: &csv::StringRecord) -> Result<Transaction, String> {
    if record.len() > 4 {
        return Err(format!("expected at most 4 fields, found {}", record.len()));
    }

    let kind = record.get(0).unwrap_or("").trim();
    if kind.is_empty() {
        return Err("missing operation type".to_owned());
    }

    let client = record
        .get(1)
        .ok_or_else(|| "missing client".to_owned())?
        .parse::<u16>()
        .map_err(|error| format!("invalid client: {error}"))?;

    let tx = record
        .get(2)
        .ok_or_else(|| "missing tx id".to_owned())?
        .parse::<u32>()
        .map_err(|error| format!("invalid tx id: {error}"))?;

    let amount_text = record.get(3).unwrap_or("").trim();

    let operation = match kind.to_ascii_lowercase().as_str() {
        "deposit" => Operation::Deposit(parse_amount(amount_text, "deposit")?),
        "withdrawal" => Operation::Withdrawal(parse_amount(amount_text, "withdrawal")?),
        "dispute" => {
            ensure_no_amount(amount_text, "dispute")?;
            Operation::Dispute
        }
        "resolve" => {
            ensure_no_amount(amount_text, "resolve")?;
            Operation::Resolve
        }
        "chargeback" => {
            ensure_no_amount(amount_text, "chargeback")?;
            Operation::Chargeback
        }
        other => return Err(format!("unknown operation type: {other}")),
    };

    Ok(Transaction {
        client: ClientId(client),
        tx: TxId(tx),
        operation,
    })
}

fn parse_amount(value: &str, operation: &str) -> Result<PositiveAmount4, String> {
    if value.is_empty() {
        return Err(format!("{operation} requires an amount"));
    }
    PositiveAmount4::parse(value).map_err(|error| format!("invalid amount: {error}"))
}

fn ensure_no_amount(value: &str, operation: &str) -> Result<(), String> {
    if value.is_empty() {
        Ok(())
    } else {
        Err(format!("{operation} must not have an amount"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[tokio::test]
    async fn maps_rows_and_reports_errors() {
        let input = "type,client,tx,amount\n\
                     deposit,1,10,10.00\n\
                     withdrawal,1,11,3.00\n\
                     dispute,1,10\n\
                     resolve,1,10,\n\
                     chargeback,1,10,1.00\n\
                     deposit,not-a-client,12,1.00\n\
                     deposit,2,13,0\n";
        let (tx, mut rx) = mpsc::channel(16);
        let (error_tx, mut error_rx) = mpsc::unbounded_channel();
        tokio::task::spawn_blocking(move || run(Cursor::new(input), tx, error_tx))
            .await
            .unwrap();

        let mut transactions = Vec::new();
        while let Ok(transaction) = rx.try_recv() {
            transactions.push(transaction);
        }
        assert_eq!(transactions.len(), 4);
        assert!(matches!(transactions[0].operation, Operation::Deposit(_)));
        assert!(matches!(transactions[2].operation, Operation::Dispute));

        let mut errors = Vec::new();
        while let Ok(error) = error_rx.try_recv() {
            errors.push(error.to_string());
        }
        assert_eq!(errors.len(), 3);
    }
}

#[cfg(test)]
mod proptests;
