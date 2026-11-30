use std::io;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum BuildError {
    #[error("idl: {0}")]
    Idl(#[from] ito_idl::IdlError),
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("OUT_DIR is not set; call this from a build script")]
    OutDir,
    #[error("invalid Rust crate path `{0}`")]
    CratePath(String),
    #[error("codegen: {0}")]
    Codegen(String),
}
