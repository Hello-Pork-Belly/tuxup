use thiserror::Error;

#[derive(Debug, Error)]
pub enum CatalogError {
    #[error("failed to read catalog file `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse catalog TOML: {0}")]
    Parse(String),
    #[error("catalog validation failed: {}", .0.join("; "))]
    Validation(Vec<String>),
    #[error("unsupported catalog URL scheme `{0}` (expected http or https)")]
    UnsupportedScheme(String),
    #[error("invalid catalog URL `{0}`")]
    InvalidUrl(String),
    #[error("remote catalog fetch is not implemented for `{0}`; pass a local path instead")]
    RemoteFetchUnsupported(String),
    #[error("application `{0}` was not found in the catalog")]
    UnknownApp(String),
    #[error("application `{0}` declares no uninstall actions")]
    EmptyUninstallPlan(String),
}
