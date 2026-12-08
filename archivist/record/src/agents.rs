//! Who is behind a recorded resource or annotation: a DID as an agent, and
//! the attribution of something asked for by one and sent by another.

use crate::Object;
use xynolog::identity::{Kind, kind_of};
use xynolog::types::{Agent, AgentPerson, AgentPersonType, AgentSoftware, AgentSoftwareType};

/// Whether `value` reads as a URI: a scheme, a colon, and something after it.
fn uri_shaped(value: &str) -> bool {
    let Some((scheme, rest)) = value.split_once(':') else {
        return false;
    };
    let mut letters = scheme.chars();
    letters.next().is_some_and(|c| c.is_ascii_alphabetic())
        && letters.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        && rest.chars().next().is_some_and(|c| !c.is_whitespace())
}

/// The agent a DID names: its kind by `kind_of` (held to
/// protocol/specs/src/principals/kind-cases.json), and the DID itself when it is a URI.
/// Nothing else is read from a DID: a person's name is filled in when a record
/// is read, and what an agent calls itself, and what it runs, are its own to
/// say.
pub fn did_to_agent(did: &str) -> Agent {
    let id = uri_shaped(did).then(|| did.to_owned());
    match kind_of(did) {
        Kind::Software => Agent::AgentSoftware(AgentSoftware {
            r#type: AgentSoftwareType::Software,
            id,
            name: None,
            provider: None,
            model: None,
            parameters: None,
            rest: Object::new(),
        }),
        Kind::Person => Agent::AgentPerson(AgentPerson {
            r#type: AgentPersonType::Person,
            id,
            name: None,
            nickname: None,
            email: None,
            email_sha1: None,
            homepage: None,
            rest: Object::new(),
        }),
    }
}

/// The DID `agent` is identified by, if it names one.
fn id_of(agent: &Agent) -> Option<&str> {
    match agent {
        Agent::AgentPerson(person) => person.id.as_deref(),
        Agent::AgentOrganization(organization) => organization.id.as_deref(),
        Agent::AgentSoftware(software) => software.id.as_deref(),
    }
}

/// Why a supplied generator is not attributed.
#[derive(Debug)]
pub enum Unattributable {
    /// The executor is not software.
    NotSoftware,
    /// The generator is not the executor: its `@id`.
    NotTheExecutor { generator: String },
}

/// Who a recorded thing is attributed to.
pub struct Attribution {
    pub creator: Agent,
    pub generator: Option<Agent>,
    pub was_attributed_to: Vec<Agent>,
}

/// The attribution of something `requester` asked for and `executor` sent.
/// A supplied generator says more about the executor, and must be it.
pub fn attribution(
    requester: &str,
    executor: &str,
    supplied: Option<&Agent>,
) -> Result<Attribution, Unattributable> {
    let creator = did_to_agent(requester);
    let executing = did_to_agent(executor);
    let is_software = matches!(executing, Agent::AgentSoftware(_));
    let generator = match supplied {
        Some(_) if !is_software => return Err(Unattributable::NotSoftware),
        Some(generator) if id_of(generator) != id_of(&executing) => {
            return Err(Unattributable::NotTheExecutor {
                generator: id_of(generator).unwrap_or("undefined").to_owned(),
            });
        }
        Some(generator) => Some(generator.clone()),
        None if is_software => Some(executing.clone()),
        None => None,
    };
    let executor_agent = generator.clone().unwrap_or(executing);
    let was_attributed_to = if id_of(&creator) == id_of(&executor_agent) {
        vec![executor_agent]
    } else {
        vec![creator.clone(), executor_agent]
    };
    Ok(Attribution {
        creator,
        generator,
        was_attributed_to,
    })
}

#[cfg(test)]
mod tests {
    use super::did_to_agent;
    use serde_json::{Value, json};

    /// A DID says who someone is and nothing else: no name, provider or model
    /// is read from it.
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
        for sender in ["alice", ""] {
            assert_eq!(
                serde_json::to_value(did_to_agent(sender)).expect("an agent serializes"),
                json!({ "@type": "Person" }),
                "a sender that is no URI, or none, has no @id and no name: {sender:?}"
            );
        }
    }

    /// The record reads a DID's kind as protocol/specs/src/principals/kind-cases.json
    /// states it.
    #[test]
    fn kind_cases() {
        let table: Value = serde_json::from_str(include_str!(
            "../../../protocol/specs/src/principals/kind-cases.json"
        ))
        .expect("principals/kind-cases.json is JSON");
        let cases = table["cases"]
            .as_array()
            .expect("principals/kind-cases.json has cases");
        assert!(!cases.is_empty(), "principals/kind-cases.json has no case");
        for case in cases {
            let (did, why) = (
                case["did"].as_str().expect("a case has a did"),
                case["why"].as_str().expect("a case says why"),
            );
            let want = match case["kind"].as_str() {
                Some("person") => "Person",
                Some("software") => "Software",
                other => panic!("{why}: a case names no kind the rule has: {other:?}"),
            };
            let agent = serde_json::to_value(did_to_agent(did)).expect("an agent serializes");
            assert_eq!(agent["@type"], want, "{why}");
        }
    }
}
