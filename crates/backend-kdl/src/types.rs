use std::path::PathBuf;

use miette::{Diagnostic, NamedSource, SourceSpan};
use thiserror::Error;

pub const COLOUR_KEY_MAX_MAPS: usize = 32;

#[derive(Debug, Error, Diagnostic)]
pub enum ConfigError {
    #[error("failed to read config file `{}`: {source}", path.display())]
    #[diagnostic()]
    IoError {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("could not get HOME")]
    #[diagnostic()]
    HomeError,

    #[error("error parsing `{path}`")]
    #[diagnostic()]
    KdlSyntax {
        path: String,
        #[diagnostic_source]
        source: kdl::KdlError,
    },

    #[error(transparent)]
    #[diagnostic(transparent)]
    LocError(#[from] LocatedError),
}

#[derive(Error, Diagnostic, Debug, Clone)]
#[error("{message}")]
pub struct LocatedError {
    pub message: String,

    #[source_code]
    pub src: Option<NamedSource<String>>,

    #[label("here")]
    pub span: SourceSpan,
}

impl LocatedError {
    #[must_use]
    pub fn new(message: impl Into<String>, span: SourceSpan) -> Self {
        Self {
            message: message.into(),
            src: None,
            span,
        }
    }

    #[must_use]
    pub fn with_source(mut self, name: impl AsRef<str>, src: impl Into<String>) -> Self {
        self.src = Some(NamedSource::new(name, src.into()));
        self
    }
}
