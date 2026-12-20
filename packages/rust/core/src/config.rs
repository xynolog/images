//! A service's configuration document: one JSON file, a schema in the spec,
//! read once at boot and held to that schema, as every SDK holds a value it
//! reads (`xynolog::read_as`), before anything in it is used. Nothing in it is
//! resolved or defaulted here; a document that is not its schema's stops the
//! service before it serves, refused for its first fault in the words every
//! SDK says of one: the way to the member, and never a value written there. A
//! secret is never a value in it: a field names the environment variable that
//! holds one.

use serde::de::DeserializeOwned;
use std::fmt;
use std::path::{Path, PathBuf};
use xynolog::service_texts::{
    service_environment_boot_refusals_refusals_invalid,
    service_environment_boot_refusals_refusals_no_service_account,
    service_environment_boot_refusals_refusals_not_json,
    service_environment_boot_refusals_refusals_unnamed,
    service_environment_boot_refusals_refusals_unreadable,
    service_environment_boot_refusals_refusals_unset,
};
use xynolog::types::Fault;
use xynolog::{Held, read_as};

/// Which service reads a document, and the schema it answers to: what a
/// refusal names.
pub struct Document {
    pub service: &'static str,
    pub schema: &'static str,
}

/// Why a service would not start on its document.
#[derive(Debug)]
pub enum ConfigError {
    /// No document was named.
    Unnamed(String),
    /// The file could not be read.
    Unreadable(String),
    /// The file is not JSON.
    NotJson(String),
    /// The document is not its schema's.
    Invalid(String),
    /// A variable the document names is not set.
    Unset(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Unnamed(message)
            | ConfigError::Unreadable(message)
            | ConfigError::NotJson(message)
            | ConfigError::Invalid(message)
            | ConfigError::Unset(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ConfigError {}

/// The path the service's `--config` flag names, as `--config <path>` or
/// `--config=<path>`, among the arguments after the command. There is no
/// default: a path the service guessed would hide the drift between where a
/// deployment put the document and where the service looks.
pub fn path_from_args(
    args: impl IntoIterator<Item = String>,
    document: &Document,
) -> Result<PathBuf, ConfigError> {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if let Some(path) = arg.strip_prefix("--config=") {
            if !path.is_empty() {
                return Ok(PathBuf::from(path));
            }
        } else if arg == "--config"
            && let Some(path) = args
                .next()
                .filter(|p| !p.is_empty() && !p.starts_with("--"))
        {
            return Ok(PathBuf::from(path));
        }
    }
    Err(ConfigError::Unnamed(
        service_environment_boot_refusals_refusals_unnamed(document.service),
    ))
}

/// The document at `path`: read, and held to its type's shape before it is
/// believed. It is refused for the first fault it has.
pub fn read<T: Held + DeserializeOwned>(
    path: &Path,
    document: &Document,
) -> Result<T, ConfigError> {
    let where_ = path.display().to_string();
    let text = std::fs::read_to_string(path).map_err(|e| {
        ConfigError::Unreadable(service_environment_boot_refusals_refusals_unreadable(
            document.service,
            &where_,
            &e.to_string(),
            document.schema,
        ))
    })?;
    let value = serde_json::from_str(&text).map_err(|e| {
        ConfigError::NotJson(service_environment_boot_refusals_refusals_not_json(
            &where_,
            &e.to_string(),
        ))
    })?;
    read_as(value).map_err(|fault| invalid(path, document, &fault))
}

/// A document refused for `fault`, which its service finds where its schema
/// cannot state the rule.
pub fn refused(path: &Path, document: &Document, fault: &Fault) -> ConfigError {
    invalid(path, document, &fault.to_string())
}

/// A document refused for a fault, as it is said.
fn invalid(path: &Path, document: &Document, fault: &str) -> ConfigError {
    ConfigError::Invalid(service_environment_boot_refusals_refusals_invalid(
        &path.display().to_string(),
        document.service,
        document.schema,
        fault,
    ))
}

/// The value of the environment variable a document field names; absence refuses.
pub fn from_environment(field: &str, name: &str) -> Result<String, ConfigError> {
    match std::env::var(name) {
        Ok(value) if !value.is_empty() => Ok(value),
        _ => Err(ConfigError::Unset(
            service_environment_boot_refusals_refusals_unset(field, name),
        )),
    }
}

/// The service's own account at the issuer, `XYNOLOG_OIDC_CLIENT_ID` and
/// `XYNOLOG_OIDC_CLIENT_SECRET`: the credential it signs in with, whose token
/// is its bearer at the gateway. Both are required; the refusal names each
/// one missing, and never a value.
pub fn service_account(document: &Document) -> Result<(String, String), ConfigError> {
    let id = std::env::var("XYNOLOG_OIDC_CLIENT_ID")
        .ok()
        .filter(|v| !v.is_empty());
    let secret = std::env::var("XYNOLOG_OIDC_CLIENT_SECRET")
        .ok()
        .filter(|v| !v.is_empty());
    if let (Some(id), Some(secret)) = (&id, &secret) {
        return Ok((id.clone(), secret.clone()));
    }
    let missing: Vec<&str> = [
        ("XYNOLOG_OIDC_CLIENT_ID", id.is_none()),
        ("XYNOLOG_OIDC_CLIENT_SECRET", secret.is_none()),
    ]
    .into_iter()
    .filter_map(|(name, absent)| absent.then_some(name))
    .collect();
    Err(ConfigError::Unset(
        service_environment_boot_refusals_refusals_no_service_account(
            &missing.join(" and "),
            document.service,
        ),
    ))
}
