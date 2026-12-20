//! A reference search, held to Protocol's
//! `specs/src/librarian/score-cases.json`: the candidates, their scores and
//! their reasons, and what each source was asked.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use serde_json::{Value, json};
use xynolog::protocol_data::{
    LibrarianScoreCasesByIdValue as ByIdValue, LibrarianScoreCasesByName as ByName,
    LibrarianScoreCasesCasesItem as Case, LibrarianScoreCasesGraph as StatedGraph,
    LibrarianScoreCasesModel as StatedModel, LibrarianScoreCasesVectors as StatedVectors,
    LibrarianScoreCasesViewsValue as ViewsValue, librarian_score_cases,
};
use xynolog::types::{MatchSearchRequest, MatchSearchResult, ResourceDescriptor, ResourceId};
use xynolog_graph::store::{ResourceListing, ResourceQuery};
use xynolog_librarian_answers::reads::SearchSource;
use xynolog_librarian_answers::reference_search::{Unmatched, search};
use xynolog_librarian_answers::searching::Sources;
use xynolog_vectors::store::{SearchFilter, SearchOptions};

use crate::doubles::{
    ById, Counted, Embedding, Graph, HeldProfiles, HeldRecord, Index, IndexFailure, Model, hit, id,
};
use crate::table::{Verdicts, differs, holds, protocol, read, wire};

/// The resources a case describes, by id.
struct Resources<'a>(BTreeMap<&'a str, &'a Value>);

impl<'a> Resources<'a> {
    fn of(stated: &'a [Value]) -> Resources<'a> {
        let by_id = |resource: &'a Value| {
            let id = resource["@id"].as_str().expect("a resource has an id");
            (id, resource)
        };
        Resources(stated.iter().map(by_id).collect())
    }

    fn described(&self, resource: &str) -> ResourceDescriptor {
        read(self.0[resource])
    }

    fn listing(&self, ids: &[String]) -> ResourceListing {
        ResourceListing {
            resources: ids.iter().map(|id| self.described(id)).collect(),
            total: ids.len(),
        }
    }
}

/// The sources of a case: each answers what the case states.
struct World {
    graph: Graph,
    record: HeldRecord,
    index: Index,
    embedding: Embedding,
    model: Model,
    degraded: Counted<SearchSource>,
}

impl World {
    fn of(
        resources: &Resources<'_>,
        graph: &StatedGraph,
        views: Option<&BTreeMap<String, ViewsValue>>,
        vectors: Option<&StatedVectors>,
        model: Option<&StatedModel>,
    ) -> World {
        let by_id = graph.by_id.iter().flatten().map(|(resource, answer)| {
            let answer = match answer {
                ByIdValue::Held => ById::Holds(Box::new(resources.described(resource))),
                ByIdValue::Absent => ById::HoldsNone,
                ByIdValue::Fails => ById::Fails,
            };
            (id(resource), answer)
        });
        let held = views
            .into_iter()
            .flatten()
            .filter(|(_, view)| matches!(view, ViewsValue::Held))
            .map(|(resource, _)| (resources.described(resource), 1));
        World {
            graph: Graph {
                by_name: graph.by_name.as_ref().map(|listing| match listing {
                    ByName::Array(ids) => Ok(resources.listing(ids)),
                    ByName::Object(failed) => Err(failed.fails.clone()),
                }),
                by_entity_type: graph
                    .by_entity_type
                    .as_ref()
                    .map(|ids| Ok(resources.listing(ids))),
                by_id: by_id.collect(),
                ..Graph::default()
            },
            record: HeldRecord::of(held),
            index: Index {
                answer: vectors.map(|stated| match stated {
                    StatedVectors::Hits(stated) => Ok(stated
                        .hits
                        .iter()
                        .map(|stated| hit(&stated.resource_id, stated.score, ""))
                        .collect()),
                    StatedVectors::Fails(_) => Err(IndexFailure::Unreached),
                }),
                ..Index::default()
            },
            embedding: Embedding::of(Some(vec![1.0, 0.0])),
            model: Model::of(match model {
                Some(StatedModel::Answers(stated)) => {
                    Some(stated.answers.iter().map(wire).collect())
                }
                Some(StatedModel::Fails(_)) | None => None,
            }),
            degraded: Counted::default(),
        }
    }

    async fn searched(&self, request: &Value, now: &str) -> Result<MatchSearchResult, Unmatched> {
        let request: MatchSearchRequest = read(request);
        let now: Timestamp = now.parse().expect("a case's `now` is a moment");
        search(
            &request,
            &Sources {
                graph: &self.graph,
                record: &self.record,
                vectors: &self.index,
                embedding: &self.embedding,
                profiles: &HeldProfiles::default(),
                degraded: &self.degraded,
            },
            &self.model,
            now,
        )
        .await
    }
}

/// The ids of the candidates a score prompt lists, in the order it numbers
/// them.
fn shown_in(prompt: &str) -> Vec<String> {
    prompt
        .lines()
        .filter_map(|line| {
            let (number, _) = line.split_once(". \"")?;
            number.parse::<usize>().ok()?;
            let (_, after) = line.rsplit_once("\" (id: ")?;
            let (id, _) = after.split_once(", types: ")?;
            Some(id.to_owned())
        })
        .collect()
}

fn each_once(asked: Vec<ResourceId>) -> BTreeSet<ResourceId> {
    asked.into_iter().collect()
}

fn named<T>(stated: Option<&BTreeMap<String, T>>) -> BTreeSet<ResourceId> {
    stated
        .into_iter()
        .flat_map(BTreeMap::keys)
        .map(|resource| id(resource))
        .collect()
}

#[tokio::test]
async fn a_reference_search_answers_the_candidates_the_table_states_and_asks_each_source_what_it_states()
 {
    let table = librarian_score_cases(&protocol()).expect("the table is read as its type");
    let mut whys = Vec::new();
    let mut verdicts = Verdicts::default();
    for case in &table.cases {
        let mut wrong = Vec::new();
        let why = match case {
            Case::Results(case) => {
                let resources = Resources::of(&case.resources);
                let world = World::of(
                    &resources,
                    &case.graph,
                    case.views.as_ref(),
                    case.vectors.as_ref(),
                    case.model.as_ref(),
                );
                match world.searched(&case.request, &case.now).await {
                    Ok(reply) => {
                        let candidates: Vec<Value> = case
                            .results
                            .iter()
                            .map(|result| {
                                let mut candidate = resources.0[result.id.as_str()].clone();
                                candidate["score"] = wire(result)["score"].clone();
                                candidate["matchReason"] = json!(result.match_reason);
                                candidate
                            })
                            .collect();
                        // Read and written again as the SDK does, so that a number is in the one form it writes.
                        let stated: MatchSearchResult = read(&json!({
                            "referenceId": case.request["referenceId"],
                            "response": candidates,
                        }));
                        differs(&mut wrong, "reply", &wire(&reply), &wire(&stated));
                    }
                    Err(failed) => wrong.push(format!("failed: {failed}")),
                }

                let request: MatchSearchRequest = read(&case.request);
                let listing = |entity_types: Vec<String>, search: Option<String>, limit: usize| {
                    ResourceQuery {
                        entity_types,
                        search,
                        archived: None,
                        offset: 0,
                        limit,
                    }
                };
                let mut listings = vec![listing(Vec::new(), Some(case.term.clone()), 20)];
                if case.graph.by_entity_type.is_some() {
                    let types = request.context.metadata.entity_types.clone();
                    listings.push(listing(types.unwrap_or_default(), None, 50));
                }
                differs(
                    &mut wrong,
                    "the graph's listings",
                    &world.graph.listed.all(),
                    &listings,
                );
                differs(
                    &mut wrong,
                    "read of the graph",
                    &each_once(world.graph.read.all()),
                    &named(case.graph.by_id.as_ref()),
                );
                differs(
                    &mut wrong,
                    "read of the record",
                    &each_once(world.record.asked.all()),
                    &named(case.views.as_ref()),
                );
                let mut without = Vec::new();
                if matches!(case.vectors, Some(StatedVectors::Fails(_))) {
                    without.push(SearchSource::Vectors);
                }
                if matches!(case.model, Some(StatedModel::Fails(_))) {
                    without.push(SearchSource::Scores);
                }
                differs(
                    &mut wrong,
                    "counted as gone without",
                    &world.degraded.all(),
                    &without,
                );
                let mut embedded = Vec::new();
                let mut searched = Vec::new();
                if case.vectors.is_some() {
                    embedded.push(case.term.clone());
                    let options = SearchOptions {
                        limit: 40,
                        score_threshold: Some(0.4),
                        filter: Some(SearchFilter {
                            exclude_resource_id: Some(request.resource_id.clone()),
                            ..SearchFilter::default()
                        }),
                    };
                    searched.push((vec![1.0, 0.0], options));
                }
                differs(
                    &mut wrong,
                    "the embedding",
                    &world.embedding.asked.all(),
                    &embedded,
                );
                differs(&mut wrong, "the index", &world.index.asked.all(), &searched);
                let shown: Vec<Vec<String>> = world
                    .model
                    .asked
                    .all()
                    .iter()
                    .map(|call| shown_in(&call.prompt))
                    .collect();
                let stated = case.model.iter().map(|model| match model {
                    StatedModel::Answers(stated) => stated.shown.clone(),
                    StatedModel::Fails(stated) => stated.shown.clone(),
                });
                differs(&mut wrong, "shown to the model", &shown, &stated.collect());
                &case.why
            }
            Case::Failed(case) => {
                let resources = Resources::of(&case.resources);
                let world = World::of(&resources, &case.graph, None, case.vectors.as_ref(), None);
                match world.searched(&case.request, &case.now).await {
                    Ok(reply) => wrong.push(format!("answered {reply:?}")),
                    Err(failed) => {
                        differs(&mut wrong, "failed", &failed.to_string(), &case.failed);
                    }
                }
                // A source the case does not state is not asked.
                if case.graph.by_name.is_none() && !world.graph.listed.all().is_empty() {
                    wrong.push("the graph was asked".to_owned());
                }
                if case.vectors.is_none() && !world.embedding.asked.all().is_empty() {
                    wrong.push("the embedding was asked".to_owned());
                }
                if !world.model.asked.all().is_empty() {
                    wrong.push("the model was asked".to_owned());
                }
                &case.why
            }
        };
        whys.push(why.as_str());
        verdicts.note(why, wrong);
    }
    holds(41, &whys);
    verdicts.given();
}
