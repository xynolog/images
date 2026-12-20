//! Naming the principals a search's reply mentions
//! (protocol/contract/LIBRARIAN.md § Names), over one read of their
//! profiles. Who is a principal, and what a name is put on, is
//! `xynolog_core::naming`'s to say.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use xynolog_core::naming;

use crate::reads::Profiles;

/// `reply` with its principals named. The profiles are asked for once, and
/// not at all for a reply that mentions no one. Where they cannot be read,
/// that is logged and the reply is as it was.
///
/// It fails where the named reply does not read back as a `T`.
pub async fn named<T: Serialize + DeserializeOwned>(
    reply: T,
    profiles: &impl Profiles,
) -> Result<T, serde_json::Error> {
    let mut said = serde_json::to_value(&reply)?;
    let principals = naming::principals(&said);
    if principals.is_empty() {
        return Ok(reply);
    }
    let held = match profiles.of(&principals).await {
        Ok(held) => held,
        Err(unread) => {
            xynolog_logging::warn(
                "Profiles projection unreadable: this reply names no one",
                json!({ "error": unread.to_string() }),
            );
            return Ok(reply);
        }
    };
    let held = held
        .into_iter()
        .map(|(did, profile)| Ok((did, serde_json::to_value(profile)?)))
        .collect::<Result<Map<String, Value>, serde_json::Error>>()?;
    naming::name(&mut said, &held);
    serde_json::from_value(said)
}
