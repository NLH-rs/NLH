//! Errors from loading and validating the configuration.

use std::{fmt, path::PathBuf};

/// One validation problem, naming the offending key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    /// Dotted key path such as `assets[1].unit`.
    pub key: String,
    /// Human readable problem description.
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.key, self.message)
    }
}

/// All problems found by [`Config::validate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigErrors(pub Vec<ConfigError>);

impl fmt::Display for ConfigErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, e) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str("; ")?;
            }
            write!(f, "{e}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ConfigErrors {}

/// Failure while loading configuration or secrets.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// The file could not be read.
    #[error("cannot read config {path}: {source}")]
    Read {
        /// File path.
        path: PathBuf,
        /// Underlying error.
        source: std::io::Error,
    },
    /// TOML syntax or schema error (unknown key, wrong type, ...).
    #[error("invalid config: {0}")]
    Parse(String),
    /// Semantic validation failed.
    #[error("invalid config: {0}")]
    Invalid(#[from] ConfigErrors),
    /// A secret is missing, ambiguous or malformed.
    #[error("secret {name}: {message}")]
    Secret {
        /// Environment variable name.
        name: &'static str,
        /// Problem description (never contains the secret).
        message: String,
    },
}
