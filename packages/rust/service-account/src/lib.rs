//! A service's own account at its knowledge base's issuer, for a service that
//! proves it with a secret. One that proves its accounts another way, as the
//! Worker does with a key, reads neither variable, and does not link this.

#![forbid(unsafe_code)]

use std::env;

use xynolog::service_texts::service_environment_boot_refusals_refusals_no_service_account;
use xynolog_core::config::{ConfigError, Document};

/// The credential the service signs in with, whose token is its bearer at the
/// gateway: the account's client id, and its secret. Both are required; the
/// refusal names each one missing, and never a value.
pub fn service_account(document: &Document) -> Result<(String, String), ConfigError> {
    let id = env::var(xynolog::service_environment::XYNOLOG_OIDC_CLIENT_ID);
    let secret = env::var(xynolog::service_environment::XYNOLOG_OIDC_CLIENT_SECRET);
    let [id, secret] = [id, secret].map(|read| read.ok().filter(|value| !value.is_empty()));
    let missing: Vec<&str> = [
        (xynolog::service_environment::XYNOLOG_OIDC_CLIENT_ID, &id),
        (
            xynolog::service_environment::XYNOLOG_OIDC_CLIENT_SECRET,
            &secret,
        ),
    ]
    .into_iter()
    .filter_map(|(name, value)| value.is_none().then_some(name))
    .collect();
    match (id, secret) {
        (Some(id), Some(secret)) => Ok((id, secret)),
        _ => Err(ConfigError::Unset(
            service_environment_boot_refusals_refusals_no_service_account(
                &missing.join(" and "),
                document.service,
            ),
        )),
    }
}
