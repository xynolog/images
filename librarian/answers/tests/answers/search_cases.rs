//! A search of resources by text, and the previews, held to Protocol's
//! `specs/src/librarian/search-cases.json`.

use std::collections::BTreeMap;

use serde_json::Value;
use xynolog::protocol_data::{
    LibrarianSearchCasesAsked as Asked, LibrarianSearchCasesCasesItem as Case,
    LibrarianSearchCasesEmbedding as StatedEmbedding, LibrarianSearchCasesGraph as StatedGraph,
    LibrarianSearchCasesHydratedItem as Hydrated, LibrarianSearchCasesIndex as StatedIndex,
    LibrarianSearchCasesItemGraph as ItemGraph, LibrarianSearchCasesPagePage as StatedPage,
    LibrarianSearchCasesPreviewPreview as Previewed, LibrarianSearchCasesSearchSearch as Search,
    LibrarianSearchCasesServedValue as ServedValue, LibrarianSearchCasesView as StatedView,
    librarian_search_cases,
};
use xynolog::types::{MatchResourcesRequest, ResourceId};
use xynolog_graph::store::{ResourceListing, ResourceQuery};
use xynolog_librarian_answers::reads::SearchSource;
use xynolog_librarian_answers::text_search::{search_resources, with_previews};
use xynolog_service::content::Content;
use xynolog_vectors::store::{SearchFilter, SearchOptions};

use crate::doubles::{
    ById, Counted, Embedding, Graph, HeldRecord, Index, IndexFailure, Served, hit, id,
};
use crate::table::{Verdicts, count, differs, holds, protocol, read, wire};

/// What a search case states, whichever way it ends. `None` for the page is
/// a search that fails.
struct Stated<'a> {
    filters: &'a Value,
    semantic_floor: f64,
    graph: Option<&'a StatedGraph>,
    embedding: Option<&'a StatedEmbedding>,
    index: Option<&'a StatedIndex>,
    hydrated: &'a [Hydrated],
    page: Option<&'a StatedPage>,
}

fn stated(search: &Search) -> Stated<'_> {
    match search {
        Search::Page(case) => Stated {
            filters: &case.filters,
            semantic_floor: case.semantic_floor,
            graph: case.graph.as_ref(),
            embedding: case.embedding.as_ref(),
            index: case.index.as_ref(),
            hydrated: case.hydrated.as_deref().unwrap_or_default(),
            page: Some(&case.page),
        },
        Search::Fails(case) => Stated {
            filters: &case.filters,
            semantic_floor: case.semantic_floor,
            graph: case.graph.as_ref(),
            embedding: case.embedding.as_ref(),
            index: case.index.as_ref(),
            hydrated: case.hydrated.as_deref().unwrap_or_default(),
            page: None,
        },
    }
}

fn query(asked: &Asked) -> ResourceQuery {
    ResourceQuery {
        entity_types: asked.entity_types.clone().unwrap_or_default(),
        search: Some(asked.search.clone()),
        archived: asked.archived,
        offset: count(asked.offset),
        limit: count(asked.limit),
    }
}

/// The graph of a case: what it answers a listing, and each resource read
/// back.
fn graph_of(case: &Stated<'_>) -> Graph {
    Graph {
        by_name: case.graph.map(|stated| match stated {
            StatedGraph::Answers(stated) => Ok(ResourceListing {
                resources: stated.answers.resources.iter().map(read).collect(),
                total: count(stated.answers.total),
            }),
            StatedGraph::Fails(_) => Err("the graph did not answer".to_owned()),
        }),
        by_id: case
            .hydrated
            .iter()
            .map(|entry| {
                let answer = match &entry.graph {
                    ItemGraph::Answers(stated) => match &stated.answers {
                        Some(resource) => ById::Holds(Box::new(read(resource))),
                        None => ById::HoldsNone,
                    },
                    ItemGraph::Fails(_) => ById::Fails,
                };
                (id(&entry.resource), answer)
            })
            .collect(),
        ..Graph::default()
    }
}

fn record_of(case: &Stated<'_>) -> HeldRecord {
    let mut unread = Vec::new();
    let mut held = Vec::new();
    for entry in case.hydrated {
        match &entry.view {
            Some(StatedView::Answers(stated)) => {
                held.extend(stated.answers.as_ref().map(|view| {
                    let sequence = u64::try_from(view.last_sequence).expect("it counts from 0");
                    (read(&view.resource), sequence)
                }));
            }
            Some(StatedView::Fails(_)) => unread.push(id(&entry.resource)),
            None => {}
        }
    }
    HeldRecord {
        unread,
        ..HeldRecord::of(held)
    }
}

async fn searched(case: &Stated<'_>) -> Vec<String> {
    let filters: MatchResourcesRequest = read(case.filters);
    let graph = graph_of(case);
    let record = record_of(case);
    let (asked_text, vector) = match case.embedding {
        Some(StatedEmbedding::Answers(stated)) => {
            (vec![stated.asked.clone()], Some(stated.answers.clone()))
        }
        Some(StatedEmbedding::Fails(stated)) => (vec![stated.asked.clone()], None),
        None => (Vec::new(), None),
    };
    let embedding = Embedding::of(vector);
    let (asked_index, answer) = match case.index {
        Some(StatedIndex::Answers(stated)) => {
            let hits = stated
                .answers
                .iter()
                .map(|chunk| hit(&chunk.resource_id, chunk.score, &chunk.text))
                .collect();
            (Some(&stated.asked), Some(Ok(hits)))
        }
        Some(StatedIndex::Fails(stated)) => {
            (Some(&stated.asked), Some(Err(IndexFailure::Unreached)))
        }
        None => (None, None),
    };
    let index = Index {
        answer,
        ..Index::default()
    };

    let degraded = Counted::default();

    let page = search_resources(
        &filters,
        &graph,
        &record,
        &index,
        &embedding,
        &degraded,
        case.semantic_floor,
    )
    .await;

    let mut wrong = Vec::new();
    match (&page, case.page) {
        (Ok(page), Some(stated)) => {
            differs(
                &mut wrong,
                "resources",
                &wire(&page.resources),
                &wire(&stated.resources),
            );
            differs(&mut wrong, "total", &page.total, &count(stated.total));
            differs(
                &mut wrong,
                "matchKind",
                &wire(&page.match_kind),
                &wire(&stated.match_kind),
            );
        }
        (Err(_), None) => {}
        (page, stated) => wrong.push(format!("{page:?}, where the case states {stated:?}")),
    }

    let unanswered = matches!(case.embedding, Some(StatedEmbedding::Fails(_)))
        || matches!(case.index, Some(StatedIndex::Fails(_)));
    differs(
        &mut wrong,
        "counted as gone without",
        &degraded.all(),
        &Vec::from_iter(unanswered.then_some(SearchSource::Vectors)),
    );

    // What each store was asked: a store the case does not state was asked nothing.
    let listing = case.graph.map(|stated| match stated {
        StatedGraph::Answers(stated) => query(&stated.asked),
        StatedGraph::Fails(stated) => query(&stated.asked),
    });
    differs(
        &mut wrong,
        "the graph's listing",
        &graph.listed.all(),
        &Vec::from_iter(listing),
    );
    differs(
        &mut wrong,
        "the embedding",
        &embedding.asked.all(),
        &asked_text,
    );
    let searches = asked_index.map(|asked| {
        let options = SearchOptions {
            limit: count(asked.limit),
            score_threshold: None,
            filter: asked.entity_types.clone().map(|entity_types| SearchFilter {
                entity_types,
                ..SearchFilter::default()
            }),
        };
        (asked.embedding.clone(), options)
    });
    differs(
        &mut wrong,
        "the index",
        &index.asked.all(),
        &Vec::from_iter(searches),
    );
    let read_back: Vec<ResourceId> = case
        .hydrated
        .iter()
        .map(|entry| id(&entry.resource))
        .collect();
    differs(
        &mut wrong,
        "read back of the graph",
        &graph.read.all(),
        &read_back,
    );
    let of_record: Vec<ResourceId> = case
        .hydrated
        .iter()
        .filter(|entry| entry.view.is_some())
        .map(|entry| id(&entry.resource))
        .collect();
    differs(
        &mut wrong,
        "read back of the record",
        &record.asked.all(),
        &of_record,
    );
    wrong
}

async fn previewed(case: &Previewed) -> Vec<String> {
    let held: BTreeMap<ResourceId, Content> = case
        .served
        .iter()
        .filter_map(|(resource, served)| match served {
            ServedValue::Answers(served) => Some((
                id(resource),
                Content {
                    data: served.text.clone().into_bytes(),
                    content_type: served.content_type.clone(),
                },
            )),
            ServedValue::Fails(_) => None,
        })
        .collect();
    let content = Served {
        held,
        ..Served::default()
    };

    let given = with_previews(case.resources.iter().map(read).collect(), &content).await;

    let stated: Vec<Value> = case
        .resources
        .iter()
        .zip(&case.previews)
        .map(|(resource, preview)| {
            let mut resource = resource.clone();
            // A preview that is null is a resource with no `content` at all.
            if let Some(preview) = preview {
                resource["content"] = Value::String(preview.clone());
            }
            resource
        })
        .collect();
    let mut wrong = Vec::new();
    differs(
        &mut wrong,
        "previews",
        &case.previews.len(),
        &case.resources.len(),
    );
    differs(
        &mut wrong,
        "resources",
        &wire(&given),
        &Value::Array(stated),
    );
    let asked: Vec<String> = content
        .asked
        .all()
        .iter()
        .map(ToString::to_string)
        .collect();
    let named: Vec<String> = case
        .resources
        .iter()
        .filter_map(|resource| resource["@id"].as_str())
        .filter(|resource| case.served.contains_key(*resource))
        .map(str::to_owned)
        .collect();
    differs(&mut wrong, "read of the Archivist", &asked, &named);
    wrong
}

#[tokio::test]
async fn a_text_search_and_the_previews_are_the_table_s_and_each_store_is_asked_what_it_states() {
    let table = librarian_search_cases(&protocol()).expect("the table is read as its type");
    let mut whys = Vec::new();
    let mut verdicts = Verdicts::default();
    for case in &table.cases {
        let (why, wrong) = match case {
            Case::Search(case) => (&case.why, searched(&stated(&case.search)).await),
            Case::Preview(case) => (&case.why, previewed(&case.preview).await),
        };
        whys.push(why.as_str());
        verdicts.note(why, wrong);
    }
    holds(38, &whys);
    verdicts.given();
}
