//! How the principals a reply mentions are named, as
//! protocol/specs/src/principals/naming-cases.json states it. No stored thing carries
//! a principal's name: a person and an agent are each identified by a DID,
//! and what each last said it is called is its profile.

use serde_json::Value;
use xynolog_archivist_record::Object;

/// The types a principal states of itself: a person, or an agent, which the
/// record's W3C vocabulary calls software.
const PRINCIPALS: [&str; 2] = ["Person", "Software"];

/// Give every principal in `value`, wherever it is, the name `profiles`
/// states for its `@id`, in place of any name it carried. A principal with no
/// profile, and every object of another type, is left as it is.
pub(crate) fn name(value: &mut Value, profiles: &Object) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| name(item, profiles)),
        Value::Object(object) => {
            let principal = object
                .get("@type")
                .and_then(Value::as_str)
                .is_some_and(|kind| PRINCIPALS.contains(&kind));
            if principal
                && let Some(called) = object
                    .get("@id")
                    .and_then(Value::as_str)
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
    use super::name;
    use std::path::Path;
    use xynolog::protocol_data::principals_naming_cases;
    use xynolog_archivist_record::Object;

    /// A reply is named as protocol/specs/src/principals/naming-cases.json states it.
    #[test]
    fn naming_cases() {
        let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../protocol");
        let table = principals_naming_cases(&protocol)
            .expect("principals/naming-cases.json is read as its type");
        assert!(
            !table.cases.is_empty(),
            "principals/naming-cases.json has no case"
        );
        for case in table.cases {
            let profiles: Object = case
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
}
