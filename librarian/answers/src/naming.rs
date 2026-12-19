//! Naming the principals a search's reply mentions
//! (protocol/contract/LIBRARIAN.md § Names), over one read of their
//! profiles. What a name is put on, and in place of what, is
//! `xynolog_core::naming`'s to say: here it is found out whose profiles to
//! ask for.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use xynolog::types::UserId;
use xynolog_core::naming;

use crate::reads::Profiles;

/// The types of a principal, which `xynolog_core::naming` keeps to itself.
/// One that is missing here is never asked after, and so goes unnamed where
/// Protocol's naming table names it: `tests/answers/naming.rs` runs its cases.
const PRINCIPALS: [&str; 2] = ["Person", "Software"];

/// Add to `found` the DID of each principal in `value`, once, in the order
/// they first appear. An `@id` that is no DID has no profile.
fn find_principals(value: &Value, found: &mut Vec<UserId>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| find_principals(item, found)),
        Value::Object(object) => {
            let text = |member: &str| object.get(member).and_then(Value::as_str);
            if text("@type").is_some_and(|kind| PRINCIPALS.contains(&kind))
                && let Some(Ok(did)) = text("@id").map(UserId::new)
                && !found.contains(&did)
            {
                found.push(did);
            }
            object
                .values()
                .for_each(|inner| find_principals(inner, found));
        }
        _ => {}
    }
}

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
    let mut principals = Vec::new();
    find_principals(&said, &mut principals);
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
