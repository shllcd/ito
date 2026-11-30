use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IdlError {
    #[error("line {line}:{column}: {message}")]
    Syntax { line: usize, column: usize, message: String },
    #[error("validation: {0}")]
    Validation(String),
    #[error("schema: {0}")]
    Schema(#[from] tyx::ir::Error),
}

impl IdlError {
    #[must_use]
    pub fn syntax(line: usize, column: usize, message: impl Into<String>) -> Self {
        Self::Syntax { line, column, message: message.into() }
    }
}
