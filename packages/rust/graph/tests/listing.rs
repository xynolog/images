//! A listing of resources, by itself: what it keeps, the one order it
//! answers in, and its pages. Protocol's graph store table states listings
//! read through a store, and xynolog-graph-drivers' `tests/store_cases`
//! holds every store to it. The table states no resource without an
//! archived flag or a date, none created at what is no time, and no moment
//! written at another offset than UTC's: those are held here alone.

use serde_json::{Value, json};
use xynolog::read_as;
use xynolog::types::ResourceDescriptor;
use xynolog_graph::listing::query_resources;
use xynolog_graph::store::{GraphError, ResourceQuery};

/// A resource as the Weaver gives one to the graph, with `fields` in place
/// of its own.
fn resource(id: &str, fields: Value) -> ResourceDescriptor {
    let mut stated = json!({
        "@context": "https://schema.org/",
        "@id": id,
        "name": "A resource",
        "entityTypes": ["Person"],
        "representations": [{"mediaType": "text/plain", "checksum": "sha256:c", "rel": "original"}],
        "archived": false,
        "dateCreated": "2020-03-04T05:06:07.000Z",
        "wasAttributedTo": {"@type": "Person", "@id": "did:web:example.org:users:ada"},
    });
    let (Value::Object(stated_fields), Value::Object(given)) = (&mut stated, fields) else {
        panic!("a resource and its fields are objects");
    };
    stated_fields.extend(given);
    read_as(stated).expect("a resource the protocol states")
}

/// Stored at `location`.
fn at(location: &str) -> Value {
    json!([{"mediaType": "text/plain", "checksum": "sha256:c", "rel": "original", "storageUri": location}])
}

fn query() -> ResourceQuery {
    ResourceQuery {
        entity_types: Vec::new(),
        search: None,
        archived: None,
        offset: 0,
        limit: 20,
    }
}

fn searching(search: &str) -> ResourceQuery {
    ResourceQuery {
        search: Some(search.into()),
        ..query()
    }
}

/// The names of what a listing answers, in its order.
fn names(resources: &[ResourceDescriptor], query: &ResourceQuery) -> Vec<String> {
    query_resources(resources.to_vec(), query)
        .expect("the resources are listed")
        .resources
        .into_iter()
        .map(|listed| listed.name)
        .collect()
}

fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names
}

#[test]
fn a_listing_filters_by_entity_type_search_and_archived_and_totals_every_match() {
    let resources = [
        resource(
            "a",
            json!({"name": "Alpha report", "entityTypes": ["Person"]}),
        ),
        resource(
            "b",
            json!({"name": "Beta report", "entityTypes": ["Place"], "archived": true}),
        ),
        resource(
            "c",
            json!({"name": "Gamma notes", "entityTypes": ["Place", "Event"]}),
        ),
    ];
    let of_types = |types: &[&str]| ResourceQuery {
        entity_types: types.iter().map(|named| (*named).to_owned()).collect(),
        ..query()
    };
    assert_eq!(
        sorted(names(&resources, &of_types(&["Place"]))),
        ["Beta report", "Gamma notes"]
    );
    assert_eq!(
        sorted(names(&resources, &of_types(&["Event", "Person"]))),
        ["Alpha report", "Gamma notes"]
    );
    assert_eq!(
        sorted(names(&resources, &searching("REPORT"))),
        ["Alpha report", "Beta report"]
    );
    let archived = |archived| ResourceQuery {
        archived: Some(archived),
        ..query()
    };
    assert_eq!(names(&resources, &archived(true)), ["Beta report"]);
    assert_eq!(
        sorted(names(&resources, &archived(false))),
        ["Alpha report", "Gamma notes"]
    );
    let every_filter = ResourceQuery {
        entity_types: vec!["Place".into()],
        archived: Some(true),
        ..searching("report")
    };
    assert_eq!(names(&resources, &every_filter), ["Beta report"]);
    assert!(names(&resources, &searching("nothing has this")).is_empty());

    let page = query_resources(
        resources.to_vec(),
        &ResourceQuery {
            limit: 1,
            ..searching("report")
        },
    )
    .expect("listed");
    assert_eq!((page.resources.len(), page.total), (1, 2));
    let beyond = query_resources(
        resources.to_vec(),
        &ResourceQuery {
            offset: 10,
            ..query()
        },
    )
    .expect("listed");
    assert_eq!((beyond.resources.len(), beyond.total), (0, 3));
}

#[test]
fn a_resource_that_states_no_archived_flag_is_not_archived() {
    let mut unflagged = resource("a", json!({"name": "Unflagged"}));
    unflagged.archived = None;
    let not_archived = ResourceQuery {
        archived: Some(false),
        ..query()
    };
    assert_eq!(names(&[unflagged], &not_archived), ["Unflagged"]);
}

#[test]
fn a_listing_is_newest_first_and_by_id_where_two_were_created_at_one_moment() {
    let resources = [
        resource(
            "order-old",
            json!({"name": "Oldest", "dateCreated": "2020-01-01T00:00:00.000Z"}),
        ),
        resource(
            "order-new",
            json!({"name": "Newest", "dateCreated": "2026-01-01T00:00:00.000Z"}),
        ),
        // The same moment as the newest, written at another offset.
        resource(
            "order-also-new",
            json!({"name": "Also newest", "dateCreated": "2026-01-01T01:00:00.000+01:00"}),
        ),
        resource(
            "order-mid",
            json!({"name": "Middle", "dateCreated": "2023-01-01T00:00:00.000Z"}),
        ),
    ];
    assert_eq!(
        names(&resources, &query()),
        ["Also newest", "Newest", "Middle", "Oldest"]
    );

    // Given out of the order of their ids: the order they were given in must not show.
    let tied: Vec<ResourceDescriptor> = ["tie-c", "tie-a", "tie-d", "tie-b"]
        .into_iter()
        .map(|id| {
            resource(
                id,
                json!({"name": format!("Tied {id}"), "dateCreated": "2019-01-01T00:00:00.000Z"}),
            )
        })
        .collect();
    let page = |offset| ResourceQuery {
        limit: 2,
        offset,
        ..searching("Tied")
    };
    let ids: Vec<String> = [page(0), page(2)]
        .iter()
        .flat_map(|paged| {
            query_resources(tied.clone(), paged)
                .expect("listed")
                .resources
        })
        .map(|listed| listed.id.as_str().to_owned())
        .collect();
    assert_eq!(ids, ["tie-a", "tie-b", "tie-c", "tie-d"]);
}

#[test]
fn a_resource_with_no_date_is_listed_after_every_dated_one() {
    let mut undated = resource("undated", json!({"name": "Undated"}));
    undated.date_created = None;
    let resources = [
        undated,
        resource(
            "ancient",
            json!({"name": "Ancient", "dateCreated": "0001-01-01T00:00:00.000Z"}),
        ),
    ];
    assert_eq!(names(&resources, &query()), ["Ancient", "Undated"]);
}

#[test]
fn a_resource_created_at_what_is_no_time_is_refused_and_not_placed() {
    let resources = vec![resource(
        "garbled",
        json!({"name": "Garbled", "dateCreated": "last Tuesday"}),
    )];
    match query_resources(resources, &query()) {
        Err(GraphError::Undated {
            resource_id,
            created,
        }) => assert_eq!(
            (resource_id.as_str(), created.as_str()),
            ("garbled", "last Tuesday")
        ),
        other => panic!("a resource created at no time is listed: {other:?}"),
    }
}

#[test]
fn a_search_ranks_a_name_that_is_it_then_begins_with_it_then_has_it_then_the_rest() {
    // The dates run against the order expected, so only the ranking can give it.
    let resources = [
        resource(
            "notes",
            json!({"name": "Notes about Marathon", "dateCreated": "2026-04-01T00:00:00.000Z"}),
        ),
        resource(
            "victory",
            json!({
                "name": "Greek victory",
                "dateCreated": "2026-03-01T00:00:00.000Z",
                "representations": at("file://places/Marathon.md"),
            }),
        ),
        resource(
            "marathon",
            json!({"name": "Marathon", "dateCreated": "2020-01-01T00:00:00.000Z"}),
        ),
        resource(
            "chronicle",
            json!({"name": "Marathon Chronicle", "dateCreated": "2021-01-01T00:00:00.000Z"}),
        ),
        resource(
            "annals",
            json!({"name": "Marathon Annals", "dateCreated": "2022-01-01T00:00:00.000Z"}),
        ),
    ];
    assert_eq!(
        names(&resources, &searching("Marathon")),
        [
            "Marathon",
            // Within a rank, newest first.
            "Marathon Annals",
            "Marathon Chronicle",
            "Notes about Marathon",
            "Greek victory",
        ]
    );
}

#[test]
fn a_search_needs_every_word_in_any_order_from_the_name_the_location_or_an_entity_type() {
    let resources = [
        resource(
            "victory",
            json!({
                "name": "Greek victory",
                "representations": at("file://authors/Aeschylus/places/Marathon.md"),
            }),
        ),
        // One word and not the other: every word is needed.
        resource(
            "alone",
            json!({
                "name": "Aeschylus alone",
                "representations": at("file://authors/Aeschylus/index.md"),
            }),
        ),
        resource(
            "battle",
            json!({"name": "Battle of Marathon", "dateCreated": "2021-01-01T00:00:00.000Z"}),
        ),
        resource(
            "herodotus",
            json!({"name": "Herodotus", "entityTypes": ["Historian"]}),
        ),
    ];
    assert_eq!(
        names(&resources, &searching("Aeschylus Marathon")),
        ["Greek victory"]
    );
    assert_eq!(
        names(&resources, &searching("marathon battle")),
        ["Battle of Marathon"]
    );
    assert_eq!(names(&resources, &searching("historian")), ["Herodotus"]);
    // A search of only white space is no search: a bare match on a space would keep every name that has one.
    let blank = query_resources(resources.to_vec(), &searching("   ")).expect("listed");
    assert_eq!(blank.total, 4);
}
