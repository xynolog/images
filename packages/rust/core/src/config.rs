//! A service's configuration document: one JSON file, a schema in the spec,
//! read once at boot and validated against that schema before anything in it
//! is used. Nothing in it is resolved or defaulted here; a document that does
//! not validate stops the service before it serves, naming each failing field
//! by its JSON pointer. A secret is never a value in it: a field names the
//! environment variable that holds one.

use crate::spec::spec;
use jsonschema::error::ValidationErrorKind;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::fmt;
use std::path::{Path, PathBuf};
use xynolog::Held;
use xynolog::service_texts::{
    service_environment_boot_refusals_members_missing,
    service_environment_boot_refusals_members_other,
    service_environment_boot_refusals_members_undeclared,
    service_environment_boot_refusals_refusals_invalid,
    service_environment_boot_refusals_refusals_no_service_account,
    service_environment_boot_refusals_refusals_not_json,
    service_environment_boot_refusals_refusals_unnamed,
    service_environment_boot_refusals_refusals_unreadable,
    service_environment_boot_refusals_refusals_unset, worker_messages_reasons_missing,
    worker_messages_reasons_other,
};
use xynolog::types::{Fault, FrameRefusalReason};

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
    /// The document does not validate against its schema.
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

/// The JSON at `path`, refused where the file cannot be read or is not JSON.
fn json_at(path: &Path, document: &Document) -> Result<Value, ConfigError> {
    let Document { service, schema } = document;
    let where_ = path.display().to_string();
    let text = std::fs::read_to_string(path).map_err(|e| {
        ConfigError::Unreadable(service_environment_boot_refusals_refusals_unreadable(
            service,
            &where_,
            &e.to_string(),
            schema,
        ))
    })?;
    serde_json::from_str(&text).map_err(|e| {
        ConfigError::NotJson(service_environment_boot_refusals_refusals_not_json(
            &where_,
            &e.to_string(),
        ))
    })
}

/// The document at `path`: read, validated against its schema, and only then
/// deserialized into its generated type.
pub fn read<T: DeserializeOwned>(path: &Path, document: &Document) -> Result<T, ConfigError> {
    let Document { schema, .. } = document;
    let value = json_at(path, document)?;
    let members: Vec<String> = spec()
        .validator(schema)
        .iter_errors(&value)
        .map(|e| describe(&e))
        .collect();
    if !members.is_empty() {
        return Err(refused(path, document, &members));
    }
    serde_json::from_value(value).map_err(|e| {
        refused(
            path,
            document,
            &[service_environment_boot_refusals_members_other(
                "/",
                &e.to_string(),
            )],
        )
    })
}

/// The document at `path`: read, and held to its type's shape as every SDK
/// holds a value it reads (`xynolog::Held`), before it is believed. It is
/// refused for the first fault it has, in the words of the Worker's table's
/// `reasons`, as the Worker, the Weaver and the Smelter refuse their
/// documents: a member the document lacks by its own name, and any other
/// fault by the way to its member. Neither names a value written there, so a
/// secret written where its variable's name belongs is never said back.
pub fn read_held<T: Held + DeserializeOwned>(
    path: &Path,
    document: &Document,
) -> Result<T, ConfigError> {
    let mut value = json_at(path, document)?;
    let fault = match T::fault_in(&mut value) {
        Some(fault) => fault,
        None => match serde_json::from_value(value) {
            Ok(read) => return Ok(read),
            // What the table holds and serde will not decode: at fault as a whole.
            Err(_) => Fault {
                member: String::new(),
                reason: FrameRefusalReason::Malformed,
            },
        },
    };
    let reason = match fault.reason {
        FrameRefusalReason::Lacks => {
            let lacked = fault.member.rsplit('.').next().unwrap_or(&fault.member);
            worker_messages_reasons_missing(lacked)
        }
        FrameRefusalReason::Malformed if fault.member.is_empty() => {
            worker_messages_reasons_other("root")
        }
        FrameRefusalReason::Malformed => worker_messages_reasons_other(&fault.member),
    };
    Err(refused(path, document, &[reason]))
}

/// A document the service will not start on, each of `members` (a line of
/// the boot-refusal table's `members`, or of the Worker's table's `reasons`)
/// on a line of its own.
pub fn refused(path: &Path, document: &Document, members: &[String]) -> ConfigError {
    ConfigError::Invalid(service_environment_boot_refusals_refusals_invalid(
        &path.display().to_string(),
        document.service,
        document.schema,
        &members.join("\n"),
    ))
}

fn describe(error: &jsonschema::ValidationError<'_>) -> String {
    let path = error.instance_path().to_string();
    let where_ = if path.is_empty() {
        "/".to_owned()
    } else {
        path
    };
    match error.kind() {
        ValidationErrorKind::Required { property } => {
            service_environment_boot_refusals_members_missing(
                &where_,
                &property
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| property.to_string()),
            )
        }
        ValidationErrorKind::AdditionalProperties { unexpected } => {
            service_environment_boot_refusals_members_undeclared(&where_, &unexpected.join(", "))
        }
        _ => service_environment_boot_refusals_members_other(&where_, &error.masked().to_string()),
    }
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
