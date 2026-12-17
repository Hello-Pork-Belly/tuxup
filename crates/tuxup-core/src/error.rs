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
    #[error("container `{container}` does not exist")]
    ContainerMissing { container: String },
    #[error(
        "container `{container}` is not managed by tuxup for `{expected_app}` (labels: `{labels}`)"
    )]
    ContainerNotManaged {
        container: String,
        expected_app: String,
        labels: String,
    },
    #[error("failed to inspect container `{container}`: {message}")]
    OwnershipCheckFailed { container: String, message: String },
    #[error(
        "container `{container}` identity drift: bound id `{expected_id}`, current id `{actual_id}`"
    )]
    ContainerIdDrift {
        container: String,
        expected_id: String,
        actual_id: String,
    },
    #[error(
        "container `{container}` started with unverified immutable id from `docker run -d` output `{output}`; manual recovery is required"
    )]
    UnverifiedContainerIdentity { container: String, output: String },
    #[error("step `{0}` is irreversible and cannot be rolled back")]
    IrreversibleStep(String),
}

impl ExecutorError {
    /// Whether the action may already have mutated the host and therefore
    /// requires an explicit unrecovered-mutation report rather than ordinary
    /// failure handling.
    pub fn requires_manual_recovery(&self) -> bool {
        matches!(self, Self::UnverifiedContainerIdentity { .. })
    }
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
