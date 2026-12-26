//! The lines the Librarian logs that a reader of its output relies on,
//! against the rows of Protocol's `specs/src/librarian/messages.json`.
//!
//! What each row is said of is met by a test of the module it arises in.
//! Each of those is run again here, alone (`xynolog_logging::testing`), and
//! the lines it logs in a row's words are those of the rows named for it,
//! and no others. The table's other rows, the refusals to start, are the
//! binary's to say.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};
use xynolog::errors::{TransportError, TransportErrorCode};
use xynolog::protocol_data::librarian_messages;
use xynolog::timing::INFERENCE_SCHEMA_TIMEOUT;
use xynolog_inference::error::StructuredReadError;
use xynolog_logging::testing::{line_of, logged_by};

use crate::librarian::REFUSED;
use crate::table::protocol;

/// A line: the row that states it, the facts its fields are filled from, and
/// the facts it carries beside them.
type Said = (&'static str, &'static [(&'static str, &'static str)], Value);

/// The lines of each test, by its name.
fn said_by_each() -> Vec<(&'static str, Vec<Said>)> {
    let away = StructuredReadError::new("the provider is away", "unknown").to_string();
    let late = format!(
        "its provider did not say within {} ms",
        INFERENCE_SCHEMA_TIMEOUT.as_millis()
    );
    vec![
        (
            "schemas::one_whose_provider_fails_to_say_is_started_on_and_it_is_said",
            vec![(
                "schema-unanswered",
                &[("actor", "gatherer"), ("model", "g")],
                json!({"error": away}),
            )],
        ),
        (
            "schemas::both_are_asked_at_once_and_waited_for_no_longer_than_the_bound",
            vec![
                (
                    "schema-unanswered",
                    &[("actor", "matcher"), ("model", "m")],
                    json!({"error": late}),
                ),
                (
                    "schema-unanswered",
                    &[("actor", "gatherer"), ("model", "g")],
                    json!({"error": late}),
                ),
            ],
        ),
        (
            "librarian::a_request_that_is_not_its_channels_is_failed_where_it_states_what_its_failure_names",
            vec![
                (
                    "request-malformed",
                    &[
                        ("channel", "gather:requested"),
                        ("fault", "it has no `payload.resourceId`"),
                    ],
                    json!({}),
                ),
                (
                    "request-malformed",
                    &[
                        ("channel", "gather:requested"),
                        ("fault", "it has no `payload.annotationId`"),
                    ],
                    json!({}),
                ),
                (
                    "request-malformed",
                    &[
                        ("channel", "match:resources-requested"),
                        ("fault", "it has no `payload.search`"),
                    ],
                    json!({}),
                ),
                (
                    "request-malformed",
                    &[
                        ("channel", "match:search-requested"),
                        ("fault", "it has no `payload.resourceId`"),
                    ],
                    json!({}),
                ),
                (
                    "request-malformed",
                    &[
                        ("channel", "gather:summary-requested"),
                        ("fault", "it has no `payload.annotationId`"),
                    ],
                    json!({}),
                ),
            ],
        ),
        (
            "librarian::a_signal_that_is_not_its_channels_is_passed_by_and_the_next_is_noted",
            vec![
                (
                    "signal-malformed",
                    &[
                        ("channel", "weave:applied"),
                        ("fault", "it has no `payload.sequenceNumber`"),
                    ],
                    json!({}),
                ),
                (
                    "signal-malformed",
                    &[
                        ("channel", "smelt:settled"),
                        ("fault", "its `payload.outcome` is malformed"),
                    ],
                    json!({}),
                ),
            ],
        ),
        (
            "grace::a_record_that_cannot_be_read_is_a_resource_that_is_not_read",
            vec![
                (
                    "view-unread",
                    &[("resourceId", "res-rock")],
                    json!({"error": "the Archivist did not answer"}),
                );
                2
            ],
        ),
        (
            "naming::profiles_that_cannot_be_read_leave_the_reply_as_it_was_and_are_logged",
            vec![(
                "profiles-unread",
                &[],
                json!({"error": "the Archivist did not answer"}),
            )],
        ),
        (
            "naming::a_principal_with_no_profile_is_named_by_no_one_and_nothing_is_logged",
            Vec::new(),
        ),
        (
            "reference_search::a_neighbour_and_a_hit_the_graph_does_not_hold_are_described_from_their_views",
            vec![
                ("neighbours-from-views", &[("count", "1")], json!({})),
                ("vector-hits-from-views", &[("count", "1")], json!({})),
            ],
        ),
        (
            "text_search::a_search_by_meaning_keeps_what_scores_the_floor_and_reads_it_from_its_view",
            vec![
                (
                    "text-scores",
                    &[
                        ("chunkHits", "3"),
                        ("resources", "2"),
                        ("aboveFloor", "1"),
                        ("belowFloor", "1"),
                    ],
                    json!({"topScore": 0.75, "bottomScore": 0.25, "floor": 0.5}),
                ),
                ("text-hits-from-views", &[("count", "1")], json!({})),
                (
                    "text-scores",
                    &[
                        ("chunkHits", "0"),
                        ("resources", "0"),
                        ("aboveFloor", "0"),
                        ("belowFloor", "0"),
                    ],
                    json!({"topScore": null, "bottomScore": null, "floor": 0.5}),
                ),
            ],
        ),
        (
            "text_search::an_index_that_fails_is_a_search_by_meaning_that_found_nothing",
            vec![(
                "text-unanswered-by-meaning",
                &[],
                json!({"reason": "the index did not answer"}),
            )],
        ),
        (
            "text_search::a_resource_whose_text_cannot_be_read_has_no_preview_and_the_others_have_theirs",
            vec![(
                "preview-unread",
                &[("resourceId", "res-lost")],
                json!({"error": "the bytes could not be read"}),
            )],
        ),
        (
            "reference_search::an_embedding_that_fails_has_answered_no_hits_and_the_other_sources_are_read",
            vec![(
                "search-without-vectors",
                &[],
                json!({"error": "the provider did not answer"}),
            )],
        ),
        (
            "reference_search::an_index_that_fails_has_answered_no_hits_and_the_other_sources_are_read",
            vec![(
                "search-without-vectors",
                &[],
                json!({"error": "the index did not answer"}),
            )],
        ),
        (
            "reference_search::the_scores_are_asked_for_as_elements_and_a_reply_that_is_no_array_leaves_them_as_they_were",
            vec![(
                "search-without-scores",
                &[],
                json!({"error": StructuredReadError::new("no array", "end_turn").to_string()}),
            )],
        ),
        (
            "librarian::an_answer_that_cannot_be_sent_is_said_on_the_failure_channel_and_the_next_is_handled",
            vec![unsent("reply-unsent")],
        ),
        (
            "librarian::a_failure_that_cannot_be_sent_is_not_answered_again_and_the_next_is_handled",
            vec![unsent("reply-unsent")],
        ),
        (
            "librarian::neither_an_answer_nor_the_failure_that_says_so_can_be_sent",
            vec![unsent("reply-unsent"), unsent("failure-unsent")],
        ),
        (
            "knowledge_graph_cases::a_graph_that_stays_behind_is_waited_for_875_milliseconds_and_is_not_said_to_be_missing",
            vec![(
                "graph-behind",
                &[("resourceId", "res-main"), ("lastSequence", "3")],
                json!({}),
            )],
        ),
        (
            "resource_gather::an_index_that_does_not_settle_within_the_bound_is_counted_and_the_gather_is_answered",
            vec![("index-unsettled", &[("resourceId", "res-quay")], json!({}))],
        ),
        (
            "referenced_by::the_graph_is_asked_for_the_motivation_the_request_names_and_for_every_one_where_it_names_none",
            vec![sought("all"), sought("linking")],
        ),
        (
            "referenced_by::a_resource_the_graph_does_not_hold_or_fails_to_read_is_named_by_its_view",
            vec![sought("all"), from_view(), sought("all"), from_view()],
        ),
        (
            "referenced_by::a_resource_nobody_holds_or_whose_name_is_empty_is_left_unnamed_and_is_still_an_entry",
            vec![sought("all"), undescribed()],
        ),
        (
            "referenced_by::a_view_that_cannot_be_read_leaves_its_resource_unnamed_and_the_request_is_answered",
            vec![
                sought("all"),
                (
                    "view-unread",
                    &[("resourceId", "res-hawk")],
                    json!({"error": "the Archivist did not answer"}),
                ),
                undescribed(),
            ],
        ),
        (
            "referenced_by::titles_that_cannot_be_read_are_left_out_of_each_entry_and_the_request_is_answered",
            vec![
                sought("all"),
                (
                    "conversations-untitled",
                    &[("resourceId", "res-cited")],
                    json!({"error": "the Archivist did not answer"}),
                ),
            ],
        ),
    ]
}

/// What is said of the first request of its test, which the gateway refuses
/// to carry an answer to.
fn unsent(row: &'static str) -> Said {
    let refused = TransportError::without_response(REFUSED, TransportErrorCode::Error);
    (
        row,
        &[("channel", "gather:requested")],
        json!({"correlationId": "c-1", "error": refused.to_string()}),
    )
}

fn sought(motivation: &'static str) -> Said {
    let facts: &[(&str, &str)] = match motivation {
        "all" => &[("resourceId", "res-cited"), ("motivation", "all")],
        "linking" => &[("resourceId", "res-cited"), ("motivation", "linking")],
        other => panic!("no test asks for {other}"),
    };
    ("citations-sought", facts, json!({}))
}

fn from_view() -> Said {
    ("citing-from-view", &[("resourceId", "res-hawk")], json!({}))
}

fn undescribed() -> Said {
    (
        "citing-undescribed",
        &[("resourceId", "res-hawk")],
        json!({}),
    )
}

#[test]
fn each_line_the_table_states_is_written_where_its_row_says() {
    let rows = librarian_messages(&protocol())
        .expect("the Librarian's messages are read as their type")
        .logged;
    let stated: BTreeSet<&str> = rows.iter().map(|row| row.message.as_str()).collect();
    let mut said = BTreeSet::new();
    for (test, lines) in said_by_each() {
        let mut to_write: Vec<Map<String, Value>> = lines
            .into_iter()
            .map(|(name, facts, carried)| {
                let row = rows
                    .iter()
                    .find(|row| row.name == name)
                    .unwrap_or_else(|| panic!("the table has no {name} row"));
                said.insert(name);
                let Value::Object(carried) = carried else {
                    panic!("what a line carries is an object")
                };
                line_of(row, facts, carried)
            })
            .collect();
        // What else a Librarian logs is in words of its own, which no row states.
        let mut written = logged_by(test);
        written.retain(|line| {
            let message = line["message"].as_str().expect("a line has a message");
            stated.contains(message)
        });
        // Requests are handled beside one another, so no order of their lines is held.
        for lines in [&mut to_write, &mut written] {
            lines.sort_by_key(|line| Value::Object(line.clone()).to_string());
        }
        assert_eq!(written, to_write, "{test}");
    }

    // A row the table gains fails here until a Librarian is seen to write it.
    let every: BTreeSet<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(said, every);
}
