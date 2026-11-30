mod error;
mod rust;
mod ts;

use std::env;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

pub use error::BuildError;
use ito_idl::{BreakingChange, Document};

const DEFAULT_CRATE: &str = "::ito";
const DEFAULT_OUT_FILE: &str = "ito_gen.rs";

#[derive(Debug, Clone)]
pub struct Generator {
    schemas: Vec<PathBuf>,
    crate_path: String,
    out_file: String,
}

impl Generator {
    #[must_use]
    pub fn new(schema: impl Into<PathBuf>) -> Self {
        Self::empty().input(schema)
    }

    #[must_use]
    pub fn empty() -> Self {
        let crate_path = DEFAULT_CRATE.to_owned();
        let out_file = DEFAULT_OUT_FILE.to_owned();
        Self { schemas: Vec::new(), crate_path, out_file }
    }

    #[must_use]
    pub fn input(mut self, schema: impl Into<PathBuf>) -> Self {
        self.schemas.push(schema.into());
        self
    }

    #[must_use]
    pub fn crate_path(mut self, path: impl Into<String>) -> Self {
        self.crate_path = path.into();
        self
    }

    #[must_use]
    pub fn out_file(mut self, name: impl Into<String>) -> Self {
        self.out_file = name.into();
        self
    }

    pub fn generate(self) -> Result<PathBuf, BuildError> {
        if !is_valid_crate_path(&self.crate_path) {
            return Err(BuildError::CratePath(self.crate_path));
        }
        let docs = load_documents(&self.schemas)?;
        let code = rust::render_many(&docs, &self.crate_path)?;
        let out_dir = env::var_os("OUT_DIR").ok_or(BuildError::OutDir)?;
        let out = Path::new(&out_dir).join(&self.out_file);
        fs::write(&out, code)?;
        let mut stdout = io::stdout();
        for schema in &self.schemas {
            let _ = writeln!(stdout, "cargo:rerun-if-changed={}", schema.display());
        }
        stdout.flush()?;
        Ok(out)
    }
}

pub fn generate_rust(schema: impl AsRef<Path>) -> Result<PathBuf, BuildError> {
    Generator::new(schema.as_ref()).generate()
}

pub fn generate_rust_source(source: &str, krate: &str) -> Result<String, BuildError> {
    if !is_valid_crate_path(krate) {
        return Err(BuildError::CratePath(krate.to_owned()));
    }
    let doc = ito_idl::parse(source)?;
    rust::render(&doc, krate)
}

pub fn generate_ts(schema: impl AsRef<Path>) -> Result<String, BuildError> {
    let source = fs::read_to_string(schema.as_ref())?;
    generate_ts_source(&source)
}

pub fn generate_ts_many(schemas: &[impl AsRef<Path>]) -> Result<String, BuildError> {
    let paths: Vec<PathBuf> = schemas.iter().map(|path| path.as_ref().to_path_buf()).collect();
    let docs = load_documents(&paths)?;
    ts::render_many(&docs)
}

pub fn generate_ts_source(source: &str) -> Result<String, BuildError> {
    let doc = ito_idl::parse(source)?;
    ts::render(&doc)
}

pub fn check_compat(old: &Path, new: &Path) -> Result<Vec<BreakingChange>, BuildError> {
    let old_doc = ito_idl::parse(&fs::read_to_string(old)?)?;
    let new_doc = ito_idl::parse(&fs::read_to_string(new)?)?;
    Ok(ito_idl::compat(&old_doc, &new_doc))
}

fn load_documents(paths: &[PathBuf]) -> Result<Vec<Document>, BuildError> {
    let mut docs = Vec::with_capacity(paths.len());
    for path in paths {
        let source = fs::read_to_string(path)?;
        docs.push(ito_idl::parse(&source)?);
    }
    Ok(docs)
}

fn is_valid_crate_path(path: &str) -> bool {
    !path.is_empty() && path.chars().all(|ch| ch == ':' || ch == '_' || ch.is_alphanumeric())
}
