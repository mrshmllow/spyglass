use miette::Diagnostic;
use thiserror::Error;

#[derive(Error, Diagnostic, Debug)]
pub enum HermesError {
    #[error("IO Erorr Reading Hermes State")]
    #[diagnostic()]
    IoError(#[from] std::io::Error),

    #[error("Could not locate the PID instance directory.")]
    #[diagnostic()]
    NoInstanceDirError,

    #[error("Failed to parse JSON")]
    #[diagnostic()]
    SerdeJsonError(#[from] serde_json::Error),

    #[error("state.json file did not exist!")]
    #[diagnostic()]
    NoStateJsonError,

    #[error("could not find XDG_RUNTIME_DIR or equivalent?")]
    #[diagnostic()]
    NoRuntimeDirError,
}
