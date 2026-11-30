mod error;
mod lexer;
mod parser;
mod schema;

pub use error::Error;
pub use parser::parse;
pub use schema::{Annotation, AnnotationArg, BreakingChange, Document, MethodDef, ServiceDef, compat};
pub use schema::{RenameAll, TypeDef};
pub use tyx::ir;
