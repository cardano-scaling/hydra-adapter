use std::fmt;

/// Query and submission preflight failures. Upstream bodies and URLs are hidden.
#[derive(Debug)]
pub enum QueryError {
    Configuration(String),
    InvalidQuery(String),
    InvalidTransaction(String),
    HeadNotOpen(String),
    Timeout,
    Unavailable,
    UpstreamStatus(u16),
    SnapshotUnavailable,
    InvalidResponse(String),
    UnsupportedState(String),
    ResponseTooLarge,
    HeadMismatch {
        expected: String,
        actual: Option<String>,
    },
}

impl QueryError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Configuration(_) => "invalid_configuration",
            Self::InvalidQuery(_) => "invalid_query",
            Self::InvalidTransaction(_) => "invalid_transaction",
            Self::HeadNotOpen(_) => "head_not_open",
            Self::Timeout => "upstream_timeout",
            Self::Unavailable => "upstream_unavailable",
            Self::UpstreamStatus(_) => "upstream_error",
            Self::SnapshotUnavailable => "snapshot_unavailable",
            Self::InvalidResponse(_) => "invalid_upstream_response",
            Self::UnsupportedState(_) => "unsupported_head_state",
            Self::ResponseTooLarge => "upstream_response_too_large",
            Self::HeadMismatch { .. } => "head_mismatch",
        }
    }
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(s) | Self::InvalidQuery(s) | Self::InvalidTransaction(s) => {
                f.write_str(s)
            }
            Self::HeadNotOpen(_) => f.write_str("the intended Head is not open"),
            Self::Timeout => f.write_str("Hydra request timed out"),
            Self::Unavailable => f.write_str("Hydra is unavailable"),
            Self::UpstreamStatus(status) => write!(f, "Hydra returned HTTP {status}"),
            Self::SnapshotUnavailable => f.write_str("Hydra has no snapshot available"),
            Self::InvalidResponse(_) => f.write_str("Hydra returned an invalid response"),
            Self::UnsupportedState(_) => f.write_str("Hydra returned an unsupported Head state"),
            Self::ResponseTooLarge => {
                f.write_str("Hydra response exceeds the configured byte limit")
            }
            Self::HeadMismatch { .. } => {
                f.write_str("Hydra Head does not match the expected Head ID")
            }
        }
    }
}
impl std::error::Error for QueryError {}
