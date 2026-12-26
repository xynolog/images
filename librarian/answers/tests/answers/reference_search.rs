//! What no case of the score table states.

use std::collections::BTreeMap;

use jiff::Timestamp;
use serde_json::{Value, json};
use xynolog::types::{MatchSearchRequest, MatchSearchResult};
use xynolog_graph::store::{ResourceListing, ResourceQuery};
use xynolog_librarian_answers::reads::SearchSource;
use xynolog_librarian_answers::reference_search::{Unmatched, search};
use xynolog_librarian_answers::replies::SCORE_ELEMENT;
use xynolog_librarian_answers::score::{Score, Sought, rounded};
use xynolog_librarian_answers::searching::Sources;
use xynolog_logging::testing::logging;

use crate::doubles::{
    ADA, ById, Counted, Embedding, Graph, HeldProfiles, HeldRecord, Index, IndexFailure, Model,
    described, hit, id,
};
use crate::table::{read, wire};

const ROCK: &str = "res-rock";
const FORT: &str = "res-fort";
const HARBOR: &str = "res-harbor";

fn now() -> Timestamp {
    "2026-03-31T00:00:00Z".parse().expect("it is a moment")
}

/// A request whose graph connects its resource to the rock and the fort.
/// `focus` is added to the focus, and `more` to the request.
fn request(focus: Value, more: Value) -> MatchSearchRequest {
    let mut stated = json!({
        "resourceId": "res-main",
        "referenceId": "ann-ref",
        "useSemanticScoring": false,
        "context": {
            "focus": {
                "kind": "annotation",
                "annotation": {
                    "@context": "http://www.w3.org/ns/anno.jsonld",
                    "type": "Annotation",
                    "id": "ann-ref",
                    "motivation": "linking",
                    "target": {"source": "res-main"},
                    "created": "2026-03-30T12:00:00.000Z",
                },
                "sourceResource": described("res-main", json!({})),
                "selected": {"text": "Black Hawk"},
            },
            "graph": {
                "nodes": [],
                "edges": [
                    {"source": "res-main", "target": ROCK, "type": "link"},
                    {"source": "res-main", "target": FORT, "type": "link"},
                ],
            },
            "metadata": {},
        },
    });
    let add = |to: &mut Value, members: Value| {
        let (Value::Object(to), Value::Object(members)) = (to, members) else {
            panic!("members are an object's");
        };
        to.extend(members);
    };
    add(&mut stated["context"]["focus"], focus);
    add(&mut stated, more);
    read(&stated)
}

struct World {
    graph: Graph,
    record: HeldRecord,
    index: Index,
    embedding: Embedding,
    profiles: HeldProfiles,
    model: Model,
    degraded: Counted<SearchSource>,
}

/// Sources in which the graph holds the rock and the fort, and nothing
/// matches the term.
fn world() -> World {
    let nothing = ResourceListing {
        resources: Vec::new(),
        total: 0,
    };
    let holds = |resource: &str| {
        let resource = described(resource, json!({}));
        (resource.id.clone(), ById::Holds(Box::new(resource)))
    };
    World {
        graph: Graph {
            by_name: Some(Ok(nothing)),
            by_id: BTreeMap::from([holds(ROCK), holds(FORT)]),
            ..Graph::default()
        },
        record: HeldRecord::default(),
        index: Index {
            answer: Some(Ok(Vec::new())),
            ..Index::default()
        },
        embedding: Embedding::of(Some(vec![1.0])),
        profiles: HeldProfiles::default(),
        model: Model::of(Some(Vec::new())),
        degraded: Counted::default(),
    }
}

impl World {
    async fn replied(&self, request: &MatchSearchRequest) -> Result<MatchSearchResult, Unmatched> {
        let sources = Sources {
            graph: &self.graph,
            record: &self.record,
            vectors: &self.index,
            embedding: &self.embedding,
            profiles: &self.profiles,
            degraded: &self.degraded,
        };
        search(request, &sources, &self.model, now()).await
    }

    async fn searched(
        &self,
        request: &MatchSearchRequest,
    ) -> Result<Vec<(String, f64, String)>, Unmatched> {
        let reply = self.replied(request).await?;
        let answered = reply.response.into_iter().map(|candidate| {
            (
                candidate.id.to_string(),
                candidate.score.expect("a candidate has a score"),
                candidate.match_reason.expect("a candidate has a reason"),
            )
        });
        Ok(answered.collect())
    }
}

fn connected(resource: &str) -> (String, f64, String) {
    (resource.to_owned(), 10.0, "connected".to_owned())
}

#[test]
fn a_score_is_rounded_to_two_decimals_and_a_half_goes_up() {
    for (score, to_two_decimals) in [
        (0.125, 0.13),
        (0.375, 0.38),
        (2.5, 2.5),
        (31.249, 31.25),
        (31.244, 31.24),
        (0.0, 0.0),
    ] {
        assert_eq!(rounded(score), to_two_decimals, "{score}");
    }
}

#[test]
fn recency_is_counted_from_a_date_with_an_offset_or_none_and_is_nothing_for_what_is_no_date() {
    let points = |date: &str| {
        let candidate = described(ROCK, json!({ "dateCreated": date }));
        let sought = Sought {
            term: "Black Hawk",
            entity_types: &[],
            entity_type_frequencies: &BTreeMap::new(),
            connections: &[],
            now: now(),
        };
        Score::of(&candidate, &sought, 1, None).points
    };
    // Fifteen days before the search, as each form of a date says it.
    assert_eq!(points("2026-03-16T00:00:00.000Z"), 2.5);
    assert_eq!(points("2026-03-16T02:00:00+02:00"), 2.5);
    assert_eq!(points("2026-03-16T00:00:00"), 2.5);
    assert_eq!(points("2026-03-16"), 2.5);
    assert_eq!(points("last spring"), 0.0);
}

#[test]
fn an_entity_type_whose_stated_frequency_is_nothing_counts_as_seen_once() {
    let person = ["Person".to_owned()];
    let sought = Sought {
        term: "Black Hawk",
        entity_types: &person,
        entity_type_frequencies: &BTreeMap::from([("Person".to_owned(), 0)]),
        connections: &[],
        now: now(),
    };
    let candidate = described(ROCK, json!({ "entityTypes": person }));
    assert_eq!(Score::of(&candidate, &sought, 1, None).points, 35.0);
}

#[tokio::test]
async fn a_candidate_carries_every_member_of_its_description_and_says_nothing_its_description_did_not()
 {
    // A description may have members the protocol does not name. Each is answered as it was read.
    let rock = described(
        ROCK,
        json!({"madeAs": "message", "ex:surveyed": {"by": "Lee", "year": 1837}}),
    );
    let mut world = world();
    world.graph.by_name = Some(Ok(ResourceListing {
        resources: vec![rock.clone()],
        total: 1,
    }));
    let mut asked = request(json!({}), json!({}));
    asked.context.graph.edges.clear();

    let reply = world.replied(&asked).await.expect("the search answers");

    let mut stated = wire(&rock);
    stated["score"] = json!(0);
    stated["matchReason"] = json!("candidate");
    assert_eq!(
        wire(&reply),
        json!({"referenceId": "ann-ref", "response": [stated]})
    );
}

#[tokio::test]
async fn a_limit_below_1_is_refused_and_no_source_is_asked() {
    let world = world();
    let asked = MatchSearchRequest {
        limit: Some(0),
        ..request(json!({}), json!({}))
    };

    let refused = world
        .searched(&asked)
        .await
        .expect_err("the limit is too low");

    assert_eq!(refused.to_string(), "limit must be at least 1");
    assert_eq!(world.graph.listed.all(), []);
    assert_eq!(world.embedding.asked.all(), Vec::<String>::new());
}

#[tokio::test]
async fn a_candidate_whose_view_cannot_be_read_is_left_out_and_the_others_are_answered() {
    let mut world = world();
    world.graph.by_id.insert(id(ROCK), ById::HoldsNone);
    world.record.unread.push(id(ROCK));

    let answered = world.searched(&request(json!({}), json!({}))).await;

    assert_eq!(answered.expect("the search answers"), [connected(FORT)]);
}

#[tokio::test]
async fn a_neighbour_and_a_hit_the_graph_does_not_hold_are_described_from_their_views() {
    logging();
    let mut world = world();
    for resource in [ROCK, HARBOR] {
        world.graph.by_id.insert(id(resource), ById::HoldsNone);
    }
    let views = [ROCK, HARBOR].map(|resource| (described(resource, json!({})), 1));
    world.record = HeldRecord::of(views);
    world.index.answer = Some(Ok(vec![hit(FORT, 0.8, ""), hit(HARBOR, 0.4, "")]));

    let answered = world.searched(&request(json!({}), json!({}))).await;

    let found = answered.expect("the search answers");
    let mut ids: Vec<&str> = found.iter().map(|(id, _, _)| id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, [FORT, HARBOR, ROCK]);
}

#[tokio::test]
async fn a_candidate_described_from_its_view_says_who_made_it_and_what_it_was_made_with() {
    logging();
    let generator = json!({"@type": "Software", "@id": "did:web:kb.example:agents:worker"});
    let instrument =
        json!([{"name": "gemma3:27b", "provider": "ollama", "settings": {"temperature": 0.2}}]);
    let made = json!({"generator": generator, "instrument": instrument});
    let mut world = world();
    world.graph.by_id.insert(id(ROCK), ById::HoldsNone);
    world.record = HeldRecord::of([(described(ROCK, made), 1)]);

    let reply = world
        .replied(&request(json!({}), json!({})))
        .await
        .expect("the search answers");

    let reply = wire(&reply);
    let candidates = reply["response"].as_array().expect("they are a list");
    let rock = candidates
        .iter()
        .find(|candidate| candidate["@id"] == ROCK)
        .expect("the rock is a candidate");
    assert_eq!(rock["generator"], generator);
    assert_eq!(rock["instrument"], instrument);
}

#[tokio::test]
async fn an_index_with_no_such_collection_fails_the_search() {
    let mut world = world();
    world.index.answer = Some(Err(IndexFailure::CollectionAbsent));

    let failed = world.searched(&request(json!({}), json!({}))).await;

    assert!(matches!(failed, Err(Unmatched::Index(_))), "{failed:?}");
}

#[tokio::test]
async fn an_embedding_that_fails_has_answered_no_hits_and_the_other_sources_are_read() {
    logging();
    let mut world = world();
    world.embedding = Embedding::of(None);
    world.index.answer = Some(Ok(vec![hit(ROCK, 0.9, "")]));

    let answered = world.searched(&request(json!({}), json!({}))).await;

    assert_eq!(
        answered.expect("the search answers"),
        [connected(ROCK), connected(FORT)]
    );
    assert_eq!(world.index.asked.all(), []);
    assert_eq!(world.degraded.all(), [SearchSource::Vectors]);
}

#[tokio::test]
async fn an_index_that_fails_has_answered_no_hits_and_the_other_sources_are_read() {
    logging();
    let mut world = world();
    world.index.answer = Some(Err(IndexFailure::Unreached));

    let answered = world.searched(&request(json!({}), json!({}))).await;

    assert_eq!(
        answered.expect("the search answers"),
        [connected(ROCK), connected(FORT)]
    );
    assert_eq!(world.degraded.all(), [SearchSource::Vectors]);
}

#[tokio::test]
async fn a_listing_by_entity_type_that_fails_fails_the_search_with_the_failure_s_words() {
    let mut world = world();
    world.graph.by_entity_type = Some(Err("the graph is not reachable".to_owned()));
    let mut asked = request(json!({}), json!({}));
    asked.context.metadata.entity_types = Some(vec!["Person".to_owned()]);

    let failed = world.searched(&asked).await.expect_err("a listing failed");

    assert_eq!(failed.to_string(), "the graph is not reachable");
}

#[tokio::test]
async fn a_term_is_blank_when_it_is_unicode_s_white_space_alone_and_the_index_is_asked_of_any_other()
 {
    for (selected, is_blank) in [
        ("\u{85}", true),
        ("\u{3000}\t\u{85}", true),
        ("\u{feff}", false),
        ("\u{1f}", false),
    ] {
        let world = world();
        let focus = json!({"selected": {"text": selected}});

        world
            .searched(&request(focus, json!({})))
            .await
            .expect("the search answers");

        let by_name = ResourceQuery {
            entity_types: Vec::new(),
            search: Some(selected.to_owned()),
            archived: None,
            offset: 0,
            limit: 20,
        };
        assert_eq!(world.graph.listed.all(), [by_name]);
        let asked = world.embedding.asked.all();
        assert_eq!(asked.is_empty(), is_blank, "{selected:?}");
    }
}

#[tokio::test]
async fn the_scores_are_asked_for_as_elements_and_a_reply_that_is_no_array_leaves_them_as_they_were()
 {
    logging();
    let mut world = world();
    world.model = Model::of(None);

    let answered = world
        .searched(&request(json!({}), json!({"useSemanticScoring": true})))
        .await;

    assert_eq!(
        answered.expect("the search answers"),
        [connected(ROCK), connected(FORT)]
    );
    let asked = world.model.asked.all();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].element, Some(SCORE_ELEMENT.clone()));
    assert_eq!(world.degraded.all(), [SearchSource::Scores]);
}

#[tokio::test]
async fn the_model_is_shown_the_first_item_of_a_body_whose_purpose_is_commenting_or_assessing() {
    let tag = json!({"type": "TextualBody", "value": "Person", "purpose": "tagging"});
    let says = |value: &str, purpose: &str| json!({"type": "TextualBody", "value": value, "purpose": purpose});
    let led = says("He led the band.", "commenting");
    for (motivation, body, line) in [
        (
            "commenting",
            json!([tag, led]),
            Some("Comment: He led the band."),
        ),
        (
            "assessing",
            json!([tag, says("The date is wrong.", "assessing")]),
            Some("Assessment: The date is wrong."),
        ),
        ("commenting", led.clone(), Some("Comment: He led the band.")),
        ("commenting", json!([tag]), None),
        (
            "commenting",
            json!({"type": "TextualBody", "value": "He led the band."}),
            None,
        ),
    ] {
        let world = world();
        let focus = json!({"annotation": {
            "@context": "http://www.w3.org/ns/anno.jsonld",
            "type": "Annotation",
            "id": "ann-ref",
            "motivation": motivation,
            "target": {"source": "res-main"},
            "body": body,
            "created": "2026-03-30T12:00:00.000Z",
        }});

        world
            .searched(&request(focus, json!({"useSemanticScoring": true})))
            .await
            .expect("the search answers");

        let prompt = &world.model.asked.all()[0].prompt;
        let said = prompt
            .lines()
            .find(|line| line.starts_with("Comment: ") || line.starts_with("Assessment: "));
        assert_eq!(said, line, "{motivation}: {body}");
    }
}

#[tokio::test]
async fn the_principals_of_the_reply_are_named_and_asked_after_once_and_no_others_are() {
    let grace = json!({"@type": "Person", "@id": "did:web:kb.example:users:grace"});
    let mut world = world();
    world.profiles = HeldProfiles::of_ada();
    world.graph.by_id.insert(
        id(FORT),
        ById::Holds(Box::new(described(FORT, json!({"wasAttributedTo": grace})))),
    );
    let first = request(json!({}), json!({"limit": 1}));

    let reply = world.replied(&first).await.expect("the search answers");

    let candidates = wire(&reply)["response"].take();
    assert_eq!(
        candidates[0]["wasAttributedTo"],
        json!({"@type": "Person", "@id": ADA, "name": "Ada Lovelace"})
    );
    assert_eq!(candidates.as_array().map(Vec::len), Some(1));
    let asked: Vec<String> = world
        .profiles
        .asked
        .all()
        .concat()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        asked,
        [ADA],
        "the fort, whose person is Grace, is past the limit"
    );
}
