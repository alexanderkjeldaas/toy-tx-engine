use std::fs::File;
use std::io::{Cursor, Read};
use std::path::PathBuf;
use tx_engine::accounts::AccountReducer;
use tx_engine::domain::{Account, Transaction};
use tx_engine::engine::{run_map_reduce, BitWindowRouter, LargestFirstTakeAll, Resources};
use tx_engine::mapper;

#[tokio::main]
async fn main() {
    match run().await {
        Ok(has_errors) => {
            if has_errors {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("fatal: {error}");
            std::process::exit(1);
        }
    }
}

async fn run() -> Result<bool, Box<dyn std::error::Error>> {
    let args = parse_args()?;

    let reader: Box<dyn Read + Send> = match args.input {
        Some(path) => Box::new(
            File::open(&path)
                .map_err(|error| format!("cannot open {}: {error}", path.display()))?,
        ),
        None => {
            let mut buffer = Vec::new();
            std::io::stdin().read_to_end(&mut buffer)?;
            Box::new(Cursor::new(buffer))
        }
    };

    let (input_tx, input_rx) = tokio::sync::mpsc::channel(256);
    let (output_tx, mut output_rx) = tokio::sync::mpsc::unbounded_channel::<Account>();
    let (error_tx, mut error_rx) = tokio::sync::mpsc::unbounded_channel();

    let mapper_errors = error_tx.clone();
    let mapper_task =
        tokio::task::spawn_blocking(move || mapper::run(reader, input_tx, mapper_errors));

    let router = BitWindowRouter::new(vec![12, 4])?;
    let engine_result =
        run_map_reduce::<Transaction, AccountReducer, BitWindowRouter, LargestFirstTakeAll>(
            router,
            LargestFirstTakeAll,
            Resources(args.budget),
            input_rx,
            output_tx,
            error_tx.clone(),
        )
        .await;

    mapper_task
        .await
        .map_err(|error| format!("mapper task panicked: {error}"))?;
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

    if let Err(error) = engine_result {
        for error in &errors {
            eprintln!("{error}");
        }
        return Err(Box::new(error));
    }

    write_accounts(&accounts)?;

    for error in &errors {
        eprintln!("{error}");
    }
    if !errors.is_empty() {
        eprintln!("{} error(s)", errors.len());
    }

    Ok(!errors.is_empty())
}

fn write_accounts(accounts: &[Account]) -> Result<(), Box<dyn std::error::Error>> {
    let stdout = std::io::stdout();
    let mut writer = csv::Writer::from_writer(stdout.lock());

    writer.write_record(["client", "available", "held", "total", "locked"])?;

    for account in accounts {
        let total = account
            .total()
            .ok_or_else(|| format!("total overflow for client {}", account.client))?;

        writer.write_record([
            account.client.0.to_string(),
            account.available.format_output(),
            account.held.format_output(),
            total.format_output(),
            account.locked.to_string(),
        ])?;
    }

    writer.flush()?;
    Ok(())
}

/// Parsed command-line options.
struct Args {
    input: Option<PathBuf>,
    budget: u64,
}

fn parse_args() -> Result<Args, String> {
    let mut input = None;
    let mut budget = 10_000u64;
    let mut args = std::env::args().skip(1);

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--budget" => {
                let value = args.next().ok_or("--budget requires a value")?;
                budget = value
                    .parse()
                    .map_err(|_| format!("invalid budget: {value}"))?;
            }
            "--help" | "-h" => {
                println!(
                    "usage: tx-engine [--budget N] [input.csv]\n\
                     \n\
                     If input.csv is omitted, CSV is read from stdin.\n\
                     N is the total reducer resource budget; 0 forces aggressive freezing."
                );
                std::process::exit(0);
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option: {other}"));
            }
            other => {
                if input.is_some() {
                    return Err("only one input file may be provided".to_owned());
                }
                input = Some(PathBuf::from(other));
            }
        }
    }

    Ok(Args { input, budget })
}
