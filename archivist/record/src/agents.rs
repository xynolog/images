//! Who is behind a recorded resource or annotation: a DID as an agent, and
//! the attribution of something asked for by one and sent by another.

use xynolog::identity::{Kind, kind_of};
use xynolog::types::{Agent, AgentPerson, AgentSoftware};

/// The agent a DID names: its kind by `kind_of` (held to
/// protocol/specs/src/principals/kind-cases.json), and the DID itself.
/// Nothing else is read from a DID: an agent's name is filled in when a
/// record is read.
pub fn did_to_agent(did: &str) -> Agent {
    match kind_of(did) {
        Kind::Software => Agent::AgentSoftware(AgentSoftware::new(did)),
        Kind::Person => Agent::AgentPerson(AgentPerson::new(did)),
    }
}

/// Who a recorded thing is attributed to.
pub struct Attribution {
    pub creator: Agent,
    pub generator: Agent,
    pub was_attributed_to: Vec<Agent>,
}

/// The attribution of something `requester` asked for and `executor` sent,
/// each the DID the gateway verified: the one is its creator, and the other
/// made it.
pub fn attribution(requester: &str, executor: &str) -> Attribution {
    let creator = did_to_agent(requester);
    let generator = did_to_agent(executor);
    let was_attributed_to = if requester == executor {
        vec![generator.clone()]
    } else {
        vec![creator.clone(), generator.clone()]
    };
    Attribution {
        creator,
        generator,
        was_attributed_to,
    }
}

/// The payload of a `yield:created` of a small text called `name`, which the
/// person `did` made and asked for.
#[cfg(test)]
pub(crate) fn a_text_made_by(did: &str, name: &str) -> serde_json::Value {
    use xynolog::types::{ContentFormat, OneOrMoreAgents, ResourceCreatedPayload};
    let by = attribution(did, did);
    serde_json::json!(ResourceCreatedPayload::new(
        name,
        ContentFormat("text/plain".to_owned()),
        "ab12",
        by.generator,
        by.creator,
        OneOrMoreAgents::List(by.was_attributed_to),
    ))
}

#[cfg(test)]
mod tests {
    use super::{attribution, did_to_agent};
    use serde_json::json;
    use std::path::Path;
    use xynolog::protocol_data::{PrincipalsKindCasesKind, principals_kind_cases};
    use xynolog::types::{AgentPersonType, AgentSoftwareType};

    /// A DID says who someone is and nothing else: no name is read from it.
    #[test]
    fn a_did_names_who_and_nothing_else() {
        for (did, kind) in [
            ("did:web:kb.example:agents:xynolog-worker", "Software"),
            ("did:web:kb.example:users:alice%40kb.example", "Person"),
            ("did:web:kb.example:alice", "Person"),
        ] {
            assert_eq!(
                serde_json::to_value(did_to_agent(did)).expect("an agent serializes"),
                json!({ "@type": kind, "@id": did }),
                "{did}"
            );
        }
    }

    /// Whoever sent it made it, a person as software is, and the two are one
    /// agent when they asked for it themselves.
    #[test]
    fn what_one_asked_for_and_another_sent_is_attributed_to_both() {
        const ALICE: &str = "did:web:kb.example:users:alice%40kb.example";
        const WORKER: &str = "did:web:kb.example:agents:xynolog-worker";
        let alice = json!({ "@type": "Person", "@id": ALICE });
        let worker = json!({ "@type": "Software", "@id": WORKER });
        for (requester, executor, attributed) in [
            (ALICE, ALICE, json!([alice, alice, [alice]])),
            (WORKER, WORKER, json!([worker, worker, [worker]])),
            (ALICE, WORKER, json!([alice, worker, [alice, worker]])),
        ] {
            let made = attribution(requester, executor);
            assert_eq!(
                json!([made.creator, made.generator, made.was_attributed_to]),
                attributed,
                "asked for by {requester}, sent by {executor}"
            );
        }
    }

    /// The record reads a DID's kind as protocol/specs/src/principals/kind-cases.json
    /// states it.
    #[test]
    fn kind_cases() {
        let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
        let table = principals_kind_cases(&protocol)
            .expect("principals/kind-cases.json is read as its type");
        assert!(
            !table.cases.is_empty(),
            "principals/kind-cases.json has no case"
        );
        for case in table.cases {
            let want = match case.kind {
                PrincipalsKindCasesKind::Person => AgentPersonType::Person.as_str(),
                PrincipalsKindCasesKind::Software => AgentSoftwareType::Software.as_str(),
            };
            let agent = serde_json::to_value(did_to_agent(&case.did)).expect("an agent serializes");
            assert_eq!(agent["@type"], want, "{}", case.why);
        }
    }
}
