//! How the principals a reply mentions are named, as
//! protocol/specs/src/principals/naming-cases.json states it. No stored thing carries
//! a principal's name: a person and an agent are each identified by a DID,
//! and the name its issuer last gave each is its profile.

use serde_json::{Map, Value};
use xynolog::types::UserId;

/// The types a principal states of itself: a person, or an agent, which the
/// record's W3C vocabulary calls software.
const PRINCIPALS: [&str; 2] = ["Person", "Software"];

/// The DID of each principal in `value`, wherever it is: once, in the order
/// they first appear. A principal whose `@id` is no DID has no profile, and
/// is not among them.
pub fn principals(value: &Value) -> Vec<UserId> {
    let mut listed = Vec::new();
    list(value, &mut listed);
    listed
}

fn list(value: &Value, listed: &mut Vec<UserId>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| list(item, listed)),
        Value::Object(object) => {
            if let Some(Ok(did)) = principal(object).map(UserId::new)
                && !listed.contains(&did)
            {
                listed.push(did);
            }
            object.values().for_each(|inner| list(inner, listed));
        }
        _ => {}
    }
}

/// The `@id` of an object, where the object is a principal and states one.
fn principal(object: &Map<String, Value>) -> Option<&str> {
    let stated = |member: &str| object.get(member).and_then(Value::as_str);
    stated("@type").filter(|kind| PRINCIPALS.contains(kind))?;
    stated("@id")
}

/// Give every principal in `value`, wherever it is, the name `profiles`
/// states for its `@id`, in place of any name it carried. A principal with no
/// profile, and every object of another type, is left as it is.
pub fn name(value: &mut Value, profiles: &Map<String, Value>) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| name(item, profiles)),
        Value::Object(object) => {
            if let Some(called) = principal(object)
                .and_then(|did| profiles.get(did))
                .and_then(|profile| profile.get("name"))
                .cloned()
            {
                object.insert("name".into(), called);
            }
            object.values_mut().for_each(|inner| name(inner, profiles));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{name, principals};
    use serde_json::{Map, Value, json};
    use std::path::Path;
    use xynolog::protocol_data::principals_naming_cases;

    /// A reply is named as protocol/specs/src/principals/naming-cases.json states it.
    #[test]
    fn naming_cases() {
        let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
        let table = principals_naming_cases(&protocol)
            .expect("principals/naming-cases.json is read as its type");
        assert!(
            !table.cases.is_empty(),
            "principals/naming-cases.json has no case"
        );
        for case in table.cases {
            let profiles: Map<String, Value> = case
                .profiles
                .iter()
                .map(|(did, profile)| {
                    let profile = serde_json::to_value(profile).expect("a profile serializes");
                    (did.clone(), profile)
                })
                .collect();
            let mut reply = case.reply;
            name(&mut reply, &profiles);
            assert_eq!(reply, case.named, "{}", case.why);
        }
    }
    /// Each principal is listed once, where it first appears, one before
    /// those it holds; and nothing else is.
    #[test]
    fn the_principals_of_a_reply_are_listed_once_in_the_order_they_first_appear() {
        const ADA: &str = "did:web:kb.example:users:ada";
        const GRACE: &str = "did:web:kb.example:users:grace";
        const WORKER: &str = "did:web:kb.example:agents:worker";
        let person = |did: &str| json!({"@type": "Person", "@id": did});
        let reply = json!([
            {"@type": "Person", "@id": GRACE, "about": {"knows": person(ADA)}},
            {"@type": "Software", "@id": WORKER},
            person(GRACE),
            {"@type": "Organization", "@id": "did:web:kb.example:users:org", "member": person(ADA)},
            {"@type": ["Person"], "@id": "did:web:kb.example:users:typed-twice"},
            {"@type": "Person", "@id": 7},
            {"@type": "Person"},
            person("no-did"),
        ]);
        let listed = principals(&reply);
        let listed: Vec<&str> = listed.iter().map(|did| did.as_str()).collect();
        assert_eq!(listed, [GRACE, ADA, WORKER]);
    }
}
