use thiserror::Error;

/// Failures surfaced by the input, routing, reducer, or scheduler layers.
#[derive(Debug, Error, Clone)]
pub enum EngineError {
    #[error("input line {line}: {message}")]
    Input { line: u64, message: String },

    #[error("io ({context}): {message}")]
    Io { context: String, message: String },

    #[error("route error: {message}")]
    Route { message: String },

    #[error("reducer shard {shard}: {message}")]
    Reducer { shard: usize, message: String },

    #[error("internal error: {message}")]
    Internal { message: String },
}

impl EngineError {
    pub fn io(context: impl Into<String>, error: std::io::Error) -> Self {
        Self::Io {
            context: context.into(),
            message: error.to_string(),
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::Internal {
            message: message.into(),
        }
    }
}
