use thiserror::Error;

/// Errors surfaced by a [`crate::SystemExecutor`].
#[derive(Debug, Error)]
pub enum ExecutorError {
    #[error("command `{program}` exited with status {status}")]
    CommandFailed { program: String, status: i32 },
    #[error("failed to spawn command `{program}`: {source}")]
    Spawn {
        program: String,
        #[source]
        source: std::io::Error,
    },
    #[error("filesystem error at `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("simulated failure for step `{0}`")]
    Simulated(String),
}

/// Errors surfaced by the core crate.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("unsupported operating system: {0}")]
    UnsupportedOs(String),
    #[error(
        "application does not support host operating system `{host_os}` (supported: {})",
        app_supported_os.join(", ")
    )]
    UnsupportedAppOs {
        host_os: String,
        app_supported_os: Vec<String>,
    },
    #[error("could not read /etc/os-release: {0}")]
    OsReleaseRead(String),
    #[error("could not parse /etc/os-release: {0}")]
    OsReleaseParse(String),
    #[error("step `{step}` failed: {source}")]
    StepFailed {
        step: String,
        #[source]
        source: ExecutorError,
    },
    #[error("state error: {0}")]
    State(String),
    #[error(transparent)]
    Executor(#[from] ExecutorError),
}
