//! How the principals a reply mentions are named, over one read of their
//! profiles, held to Protocol's `specs/src/principals/naming-cases.json`.

use serde_json::{Value, json};
use xynolog::protocol_data::principals_naming_cases;
use xynolog_librarian_answers::naming::named;
use xynolog_logging::testing::{logged_by, logging};

use crate::doubles::{ADA, HeldProfiles, called};
use crate::table::{Verdicts, differs, holds, protocol};

const GRACE: &str = "did:web:kb.example:users:grace";
const AGENT: &str = "did:web:kb.example:agents:worker";

fn person(did: &str) -> Value {
    json!({"@type": "Person", "@id": did})
}

async fn answered(reply: &Value, profiles: &HeldProfiles) -> Value {
    named(reply.clone(), profiles)
        .await
        .expect("the named reply is read back")
}

/// The DIDs asked after, a list for each read.
fn asked(profiles: &HeldProfiles) -> Vec<Vec<String>> {
    let reads = profiles.asked.all();
    reads
        .iter()
        .map(|dids| dids.iter().map(ToString::to_string).collect())
        .collect()
}

/// `xynolog_core::naming` is given the profiles of the principals this crate
/// finds in a reply, and of no other: one it did not find goes unnamed here,
/// where the table names it.
#[tokio::test]
async fn a_reply_is_named_as_the_table_states_by_the_profiles_of_those_it_mentions() {
    let table = principals_naming_cases(&protocol()).expect("the table is read as its type");
    let whys: Vec<&str> = table.cases.iter().map(|case| case.why.as_str()).collect();
    holds(27, &whys);
    let mut verdicts = Verdicts::default();
    for case in &table.cases {
        let profiles = HeldProfiles {
            held: case
                .profiles
                .iter()
                .map(|(did, profile)| (did.clone(), called(&profile.name)))
                .collect(),
            ..HeldProfiles::default()
        };
        let mut wrong = Vec::new();
        let reply = answered(&case.reply, &profiles).await;
        differs(&mut wrong, "the reply", &reply, &case.named);
        verdicts.note(&case.why, wrong);
    }
    verdicts.given();
}

#[tokio::test]
async fn a_reply_asks_once_after_those_it_mentions_each_once_in_the_order_they_first_appear() {
    let profiles = HeldProfiles::of_ada();
    let agent = json!({"@type": "Software", "@id": AGENT});
    let organization = json!({"@type": "Organization", "@id": "did:web:kb.example:users:org"});
    let reply = json!({
        "creator": person(ADA),
        "wasAttributedTo": [person(GRACE), person(ADA)],
        "generator": agent,
        "agent": agent,
        "publisher": organization,
    });

    let said = answered(&reply, &profiles).await;

    let ada = json!({"@type": "Person", "@id": ADA, "name": "Ada Lovelace"});
    let mut expected = reply;
    expected["creator"] = ada.clone();
    expected["wasAttributedTo"][1] = ada;
    assert_eq!(said, expected);
    assert_eq!(asked(&profiles), [[ADA, GRACE, AGENT]]);
}

#[tokio::test]
async fn a_principal_is_asked_after_before_the_ones_it_holds() {
    let profiles = HeldProfiles::default();
    let mut holder = json!({"knows": person(ADA), "@type": "Person", "@id": GRACE});
    holder["also"] = person(AGENT);
    answered(&holder, &profiles).await;
    assert_eq!(asked(&profiles), [[GRACE, ADA, AGENT]]);
}

#[tokio::test]
async fn a_reply_that_mentions_no_one_asks_nothing() {
    let profiles = HeldProfiles::of_ada();
    for reply in [
        json!({"items": [{"@type": "Resource", "@id": "res-1"}], "total": 1}),
        json!({"@type": "Person", "name": "a person that states no id"}),
        json!({"@type": "Person", "@id": 7}),
        json!({"@type": ["Person"], "@id": ADA}),
        // An id that is no DID has no profile.
        person("constructor"),
        person("did:web:kb.example:users:ada lovelace"),
    ] {
        assert_eq!(answered(&reply, &profiles).await, reply);
    }
    assert_eq!(asked(&profiles), Vec::<Vec<String>>::new());
}

#[tokio::test]
async fn profiles_that_cannot_be_read_leave_the_reply_as_it_was_and_are_logged() {
    logging();
    let profiles = HeldProfiles {
        unread: Some("the Archivist did not answer"),
        ..HeldProfiles::of_ada()
    };
    let reply = json!({"creator": {"@type": "Person", "@id": ADA, "name": "a name it carried"}});
    assert_eq!(answered(&reply, &profiles).await, reply);
    assert_eq!(asked(&profiles), [[ADA]]);
}

#[test]
fn a_reply_that_names_no_one_for_want_of_the_profiles_is_one_warning() {
    let logged =
        logged_by("naming::profiles_that_cannot_be_read_leave_the_reply_as_it_was_and_are_logged");
    let warning = json!({
        "level": "warn",
        "message": "Profiles projection unreadable: this reply names no one",
        "error": "the Archivist did not answer",
    });
    assert_eq!(
        logged.into_iter().map(Value::Object).collect::<Vec<_>>(),
        [warning]
    );
}

#[tokio::test]
async fn a_principal_with_no_profile_is_named_by_no_one_and_nothing_is_logged() {
    logging();
    let reply = json!({"creator": person(ADA)});
    assert_eq!(answered(&reply, &HeldProfiles::default()).await, reply);
}

#[test]
fn a_principal_with_no_profile_is_no_warning() {
    let logged =
        logged_by("naming::a_principal_with_no_profile_is_named_by_no_one_and_nothing_is_logged");
    assert_eq!(logged, []);
}
