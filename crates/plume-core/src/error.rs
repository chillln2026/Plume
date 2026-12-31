use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlumeError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("Invalid coordinate: row={row}, col={col}")]
    InvalidCoord { row: u32, col: u32 },

    #[error("Formula error: {0}")]
    Formula(String),

    #[error("OOXML format error: {0}")]
    Ooxml(String),

    #[error("Document error: {0}")]
    Document(String),
}

pub type PlumeResult<T> = Result<T, PlumeError>;
