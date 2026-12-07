use super::error::EngineError;
use serde::{de::DeserializeOwned, Serialize};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

const MAX_RECORD_BYTES: u64 = 64 * 1024 * 1024;

/// A length-prefixed record log.
///
/// Writes open the file, append one record, and close it again. That keeps the
/// number of open file descriptors independent of the number of reducers,
/// which matters when the map-reduce has thousands of shards.
pub struct LogWriter<T> {
    path: PathBuf,
    _marker: PhantomData<T>,
}

impl<T: Serialize> LogWriter<T> {
    pub async fn create(path: &Path) -> Result<Self, EngineError> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|error| EngineError::io("create log directory", error))?;
        }

        File::create(path)
            .await
            .map_err(|error| EngineError::io("create log", error))?;

        Ok(Self {
            path: path.to_owned(),
            _marker: PhantomData,
        })
    }

    pub async fn append(&mut self, item: &T) -> Result<(), EngineError> {
        let bytes = bincode::serialize(item)
            .map_err(|error| EngineError::internal(format!("serialize log record: {error}")))?;

        let mut record = Vec::with_capacity(8 + bytes.len());
        record.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        record.extend_from_slice(&bytes);

        let mut file = OpenOptions::new()
            .append(true)
            .open(&self.path)
            .await
            .map_err(|error| EngineError::io("open log for append", error))?;
        file.write_all(&record)
            .await
            .map_err(|error| EngineError::io("write log record", error))?;
        Ok(())
    }

    pub async fn flush(&mut self) -> Result<(), EngineError> {
        // Every append is a complete write against a freshly opened file.
        Ok(())
    }
}

/// Sequential reader for a length-prefixed record log.
pub struct LogReader<T> {
    reader: BufReader<File>,
    _marker: PhantomData<T>,
}

impl<T: DeserializeOwned> LogReader<T> {
    pub async fn open(path: &Path) -> Result<Self, EngineError> {
        let file = File::open(path)
            .await
            .map_err(|error| EngineError::io("open log", error))?;
        Ok(Self {
            reader: BufReader::new(file),
            _marker: PhantomData,
        })
    }

    pub async fn next(&mut self) -> Result<Option<T>, EngineError> {
        let mut len_bytes = [0u8; 8];
        match self.reader.read_exact(&mut len_bytes).await {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(error) => return Err(EngineError::io("read log length", error)),
        }

        let len = u64::from_le_bytes(len_bytes);
        if len > MAX_RECORD_BYTES {
            return Err(EngineError::internal(format!(
                "log record is too large: {len} bytes"
            )));
        }

        let mut bytes = vec![0u8; len as usize];
        self.reader
            .read_exact(&mut bytes)
            .await
            .map_err(|error| EngineError::io("read log record", error))?;

        let item = bincode::deserialize(&bytes)
            .map_err(|error| EngineError::internal(format!("deserialize log record: {error}")))?;
        Ok(Some(item))
    }
}

pub async fn save_snapshot<T: Serialize>(path: &Path, value: &T) -> Result<(), EngineError> {
    let bytes = bincode::serialize(value)
        .map_err(|error| EngineError::internal(format!("serialize snapshot: {error}")))?;
    tokio::fs::write(path, bytes)
        .await
        .map_err(|error| EngineError::io("write snapshot", error))
}

pub async fn load_snapshot<T: DeserializeOwned>(path: &Path) -> Result<T, EngineError> {
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|error| EngineError::io("read snapshot", error))?;
    bincode::deserialize(&bytes)
        .map_err(|error| EngineError::internal(format!("deserialize snapshot: {error}")))
}

/// Replay every item from a log into a channel.
///
/// If the consumer goes away early, replay stops quietly; the consumer's own
/// result is the authority on whether the run succeeded.
pub async fn replay_log<T: DeserializeOwned>(
    path: &Path,
    sender: mpsc::Sender<T>,
) -> Result<(), EngineError> {
    let mut reader = LogReader::<T>::open(path).await?;
    while let Some(item) = reader.next().await? {
        if sender.send(item).await.is_err() {
            break;
        }
    }
    Ok(())
}
