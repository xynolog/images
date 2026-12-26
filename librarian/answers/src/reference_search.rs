//! A reference search: what a reference could refer to, as scored
//! candidates (Protocol's `specs/src/librarian/score-cases.json`).
//!
//! Four sources are read for candidates: the graph's listing by name, its
//! listing by entity type, the resources the context's graph connects the
//! reference's resource to, and the vector index. A resource is one
//! candidate however many of them found it, and the reference's own resource
//! is none. Each candidate is scored, a model is asked to score those of the
//! highest scores, and the answer is the candidates by score, the highest
//! first.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

use futures::future::join_all;
use futures::try_join;
use jiff::Timestamp;
use serde_json::json;
use xynolog::knowledge_graph_views::derive_views;
use xynolog::resources::resource_entity_types;
use xynolog::types::{
    Annotation, AnnotationBodies, AnnotationBody, BodyPurpose, GatheredContext,
    GatheredContextFocus, GatheredContextFocusAnnotation, GatheredContextFocusResourceKind,
    GraphConnection, InvalidIdentifier, MatchSearchRequest, MatchSearchResult, ResourceDescriptor,
    ResourceId, ScoredResource,
};
use xynolog_graph::store::{GraphError, GraphReader, ResourceQuery};
use xynolog_inference::client::InferenceClient;
use xynolog_logging::Line;
use xynolog_vectors::embedding::EmbeddingProvider;
use xynolog_vectors::store::{
    SearchFilter, SearchOptions, StoreError, VectorReader, VectorSearchResult,
};

use crate::grace::{Graced, resource_with_view_grace};
use crate::limit::{LimitRefused, refuse_limit_below_least};
use crate::naming::named;
use crate::prompts::{self, CANDIDATES, passage};
use crate::reads::{Profiles, Record, SearchSource, SearchesDegraded};
use crate::replies::{SCORE_ELEMENT, Unanswered, ask_for_elements, read_scores};
use crate::said;
use crate::score::{Score, Sought};
use crate::searching::Sources;

/// The most resources the graph's listing by name is asked for.
pub(crate) const MOST_BY_NAME: usize = 20;

/// The most resources the graph's listing by entity type is asked for.
pub(crate) const MOST_BY_ENTITY_TYPE: usize = 50;

/// The most hits the vector index is asked for.
pub(crate) const MOST_HITS: usize = 40;

/// A hit of the vector index scores this or more against the term's vector.
pub(crate) const WEAKEST_HIT: f64 = 0.4;

/// Why a reference search has no answer. Its words are the message of
/// `match:search-failed`.
#[derive(Debug)]
pub enum Unmatched {
    /// The context is gathered around a resource, and not an annotation.
    FocusNotAnAnnotation(GatheredContextFocusResourceKind),
    Limit(LimitRefused),
    /// The context's graph connects the request's resource to what has no
    /// resource's id.
    Context(InvalidIdentifier),
    /// The graph could not be listed.
    Graph(GraphError),
    /// The vector index has no such collection, which no store has made yet.
    /// Any other failure of the index is a search without it.
    Index(StoreError),
    /// The reply, its principals named, is no longer a reply.
    Reply(serde_json::Error),
}

impl fmt::Display for Unmatched {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unmatched::FocusNotAnAnnotation(kind) => write!(
                f,
                "Matcher expected annotation focus, received '{}'",
                kind.as_str()
            ),
            Unmatched::Limit(refused) => refused.fmt(f),
            Unmatched::Context(invalid) => invalid.fmt(f),
            Unmatched::Graph(failed) => failed.fmt(f),
            Unmatched::Index(absent) => absent.fmt(f),
            Unmatched::Reply(unread) => unread.fmt(f),
        }
    }
}

impl std::error::Error for Unmatched {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Unmatched::FocusNotAnAnnotation(_) | Unmatched::Limit(_) | Unmatched::Context(_) => {
                None
            }
            Unmatched::Graph(failed) => failed.source(),
            Unmatched::Index(absent) => absent.source(),
            Unmatched::Reply(unread) => unread.source(),
        }
    }
}

/// What found a candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    Name,
    EntityType,
    Neighborhood,
    Semantic,
}

/// A resource that was found, as the first source to find it described it.
struct Candidate {
    resource: ResourceDescriptor,
    sources: BTreeSet<Source>,
}

/// The candidates, in the order they were found.
struct Found<'a> {
    /// The request's own resource, which is no candidate.
    own: &'a ResourceId,
    candidates: Vec<Candidate>,
    places: HashMap<ResourceId, usize>,
}

impl Found<'_> {
    fn by(&mut self, source: Source, resource: ResourceDescriptor) {
        if resource.id == *self.own {
            return;
        }
        if let Some(place) = self.places.get(&resource.id) {
            self.candidates[*place].sources.insert(source);
            return;
        }
        self.places
            .insert(resource.id.clone(), self.candidates.len());
        self.candidates.push(Candidate {
            resource,
            sources: BTreeSet::from([source]),
        });
    }
}

/// What the graph's listing by entity type answers. It is not asked where
/// the context has no entity type.
async fn by_entity_type(
    graph: &impl GraphReader,
    entity_types: &[String],
) -> Result<Vec<ResourceDescriptor>, Unmatched> {
    if entity_types.is_empty() {
        return Ok(Vec::new());
    }
    listed(graph, entity_types.to_vec(), None, MOST_BY_ENTITY_TYPE).await
}

/// The first page of a listing of the graph, of `limit` at most.
async fn listed(
    graph: &impl GraphReader,
    entity_types: Vec<String>,
    search: Option<String>,
    limit: usize,
) -> Result<Vec<ResourceDescriptor>, Unmatched> {
    let query = ResourceQuery {
        entity_types,
        search,
        archived: None,
        offset: 0,
        limit,
    };
    match graph.list_resources(&query).await {
        Ok(listing) => Ok(listing.resources),
        Err(failed) => Err(Unmatched::Graph(failed)),
    }
}

/// The vector index's hits for the term, of chunks of any resource but
/// `own`. None for a blank term, which is not asked of it, and none where
/// the provider or the index fails, which is counted and logged.
async fn hits_for(
    term: &str,
    own: &ResourceId,
    vectors: &impl VectorReader,
    embedding: &impl EmbeddingProvider,
    degraded: &impl SearchesDegraded,
) -> Result<Vec<VectorSearchResult>, Unmatched> {
    if term.trim().is_empty() {
        return Ok(Vec::new());
    }
    let failure = match embedding.embed_query(term).await {
        Ok(vector) => {
            let options = SearchOptions {
                limit: MOST_HITS,
                score_threshold: Some(WEAKEST_HIT),
                filter: Some(SearchFilter {
                    exclude_resource_id: Some(own.clone()),
                    ..SearchFilter::default()
                }),
            };
            match vectors.search_resources(&vector, &options).await {
                Ok(hits) => return Ok(hits),
                Err(absent @ StoreError::CollectionAbsent(_)) => {
                    return Err(Unmatched::Index(absent));
                }
                Err(failed) => failed.to_string(),
            }
        }
        Err(failed) => failed.to_string(),
    };
    degraded.note(SearchSource::Vectors);
    said::search_without_vectors(&failure).write();
    Ok(Vec::new())
}

/// Each resource that has a hit, in the order they were first answered, with
/// the best of its scores.
fn best_scores(hits: &[VectorSearchResult]) -> Vec<(&ResourceId, f64)> {
    let mut best: Vec<(&ResourceId, f64)> = Vec::new();
    for hit in hits {
        match best
            .iter_mut()
            .find(|(resource, _)| *resource == &hit.resource_id)
        {
            Some((_, score)) => *score = score.max(hit.score),
            None => best.push((&hit.resource_id, hit.score)),
        }
    }
    best
}

/// Count each resource that was read back as found by `source`, and log how
/// many the record described in the graph's place.
fn hydrated(
    found: &mut Found<'_>,
    source: Source,
    read: Vec<Graced>,
    from_views: fn(usize) -> Line,
) {
    let mut lagged = 0;
    for graced in read {
        match graced {
            Graced::Graph(resource) => found.by(source, resource),
            Graced::Record(resource) => {
                lagged += 1;
                found.by(source, resource);
            }
            Graced::Neither => {}
        }
    }
    if lagged > 0 {
        from_views(lagged).write();
    }
}

/// What an annotation says of its passage: the text of the first item of its
/// body that comments or assesses. An item that tags it, or is there for any
/// other purpose, is not what it says.
fn body_text(annotation: &Annotation) -> Option<&str> {
    let items = match annotation.body.as_ref()? {
        AnnotationBodies::AnnotationBody(one) => std::slice::from_ref(one),
        AnnotationBodies::List(several) => several,
    };
    items.iter().find_map(|item| match item {
        AnnotationBody::TextualBody(text) => matches!(
            text.purpose,
            Some(BodyPurpose::Commenting | BodyPurpose::Assessing)
        )
        .then_some(text.value.as_str())
        .filter(|value| !value.is_empty()),
        AnnotationBody::SpecificResource(_) => None,
    })
}

/// What a model scores each of the candidates it is shown, by the
/// candidate's number in the prompt, from 1.
async fn model_scores(
    shown: &[(ResourceDescriptor, Score)],
    context: &GatheredContext,
    focus: &GatheredContextFocusAnnotation,
    connections: &[GraphConnection],
    inference: &impl InferenceClient,
) -> Result<BTreeMap<usize, f64>, Unanswered> {
    let connected: Vec<&str> = connections
        .iter()
        .map(|connection| connection.resource_name.as_str())
        .collect();
    let candidates: Vec<prompts::Candidate<'_>> = shown
        .iter()
        .map(|(resource, _)| prompts::Candidate {
            id: resource.id.as_str(),
            name: &resource.name,
            entity_types: resource_entity_types(resource),
        })
        .collect();
    let prompt = prompts::Score {
        selected: focus
            .selected
            .as_ref()
            .map(|selected| selected.text.as_str()),
        hint: focus.user_hint.as_deref(),
        motivation: focus.annotation.motivation,
        source: &focus.source_resource.name,
        body: body_text(&focus.annotation),
        entity_types: context.metadata.entity_types.as_deref().unwrap_or_default(),
        connected: &connected,
        relationship: context.inferred_relationship_summary.as_deref(),
        candidates: &candidates,
    }
    .prompt();
    let elements = ask_for_elements(inference, &prompt, &SCORE_ELEMENT).await?;
    let scores = read_scores(&elements, shown.len());
    xynolog_logging::debug(
        "Inference semantic scores",
        json!({"candidateCount": shown.len(), "scoredCount": scores.len()}),
    );
    Ok(scores)
}

/// The highest score first. The sorts it is given to are stable, so
/// candidates of one score stay as they were.
fn highest_first(
    one: &(ResourceDescriptor, Score),
    other: &(ResourceDescriptor, Score),
) -> Ordering {
    other.1.points.total_cmp(&one.1.points)
}

/// A candidate as the reply carries it: its resource's description, as it
/// was read, with its score and its reason.
fn scored(resource: ResourceDescriptor, score: &Score) -> ScoredResource {
    let ResourceDescriptor {
        context,
        id,
        r#type,
        name,
        description,
        identifier,
        about,
        same_as,
        is_part_of,
        has_part,
        license,
        version,
        date_created,
        date_modified,
        was_derived_from,
        was_attributed_to,
        generator,
        instrument,
        conforms_to,
        available_formats,
        representations,
        archived,
        entity_types,
        is_draft,
        made_as,
        source_annotation_id,
        source_resource_id,
        originated_from,
        rest,
    } = resource;
    ScoredResource {
        context,
        id,
        r#type,
        name,
        description,
        identifier,
        about,
        same_as,
        is_part_of,
        has_part,
        license,
        version,
        date_created,
        date_modified,
        was_derived_from,
        was_attributed_to,
        generator,
        instrument,
        conforms_to,
        available_formats,
        representations,
        archived,
        entity_types,
        is_draft,
        made_as,
        source_annotation_id,
        source_resource_id,
        originated_from,
        score: Some(score.points),
        match_reason: Some(score.reason()),
        rest,
    }
}

/// The reply to a reference search: its candidates by score, the highest
/// first, and no more of them than the request's limit, with its principals
/// named.
///
/// A listing of the graph that fails fails the search. A vector index or a
/// model that fails does not: it is counted and logged, and the search is
/// answered without it. `now` is the moment the search is made.
pub async fn search(
    request: &MatchSearchRequest,
    sources: &Sources<
        '_,
        impl GraphReader,
        impl Record,
        impl VectorReader,
        impl EmbeddingProvider,
        impl Profiles,
        impl SearchesDegraded,
    >,
    inference: &impl InferenceClient,
    now: Timestamp,
) -> Result<MatchSearchResult, Unmatched> {
    let Sources {
        graph,
        record,
        vectors,
        embedding,
        profiles,
        degraded,
    } = *sources;
    let context = &request.context;
    let focus = match &context.focus {
        GatheredContextFocus::Annotation(focus) => focus,
        GatheredContextFocus::Resource(focus) => {
            return Err(Unmatched::FocusNotAnAnnotation(focus.kind));
        }
    };
    refuse_limit_below_least(request.limit).map_err(Unmatched::Limit)?;

    let selected = focus
        .selected
        .as_ref()
        .map(|selected| selected.text.as_str());
    let term = passage(selected, focus.user_hint.as_deref(), " ");
    let entity_types = context.metadata.entity_types.as_deref().unwrap_or_default();
    xynolog_logging::debug(
        "Searching for binding candidates",
        json!({
            "referenceId": request.reference_id,
            "searchTerm": term,
            "limit": request.limit,
            "useSemanticScoring": request.use_semantic_scoring,
        }),
    );
    let own = &request.resource_id;
    let connections = derive_views(&context.graph, own, None)
        .map_err(Unmatched::Context)?
        .connections;

    let (by_name, typed, hits) = try_join!(
        listed(graph, Vec::new(), Some(term.clone()), MOST_BY_NAME),
        by_entity_type(graph, entity_types),
        hits_for(&term, own, vectors, embedding, degraded),
    )?;
    let vector_scores = best_scores(&hits);

    // A neighbour and a hit are read back from the graph, and from the record where the graph has none yet: a resource
    // just made is not to be dropped while the graph is behind.
    let neighbours = join_all(
        connections
            .iter()
            .map(|connection| resource_with_view_grace(graph, record, &connection.resource_id)),
    )
    .await;
    let mut alike = Vec::new();
    for (resource_id, _) in &vector_scores {
        alike.push(resource_with_view_grace(graph, record, resource_id).await);
    }

    let mut found = Found {
        own,
        candidates: Vec::new(),
        places: HashMap::new(),
    };
    for resource in by_name {
        found.by(Source::Name, resource);
    }
    for resource in typed {
        found.by(Source::EntityType, resource);
    }
    hydrated(
        &mut found,
        Source::Neighborhood,
        neighbours,
        said::neighbours_from_views,
    );
    hydrated(
        &mut found,
        Source::Semantic,
        alike,
        said::vector_hits_from_views,
    );

    let unstated = BTreeMap::new();
    let sought = Sought {
        term: &term,
        entity_types,
        entity_type_frequencies: context
            .metadata
            .entity_type_frequencies
            .as_ref()
            .unwrap_or(&unstated),
        connections: &connections,
        now,
    };
    let mut candidates: Vec<(ResourceDescriptor, Score)> = found
        .candidates
        .into_iter()
        .map(|Candidate { resource, sources }| {
            let vector_score = vector_scores
                .iter()
                .find(|(resource_id, _)| **resource_id == resource.id)
                .map(|(_, score)| *score);
            let score = Score::of(&resource, &sought, sources.len(), vector_score);
            (resource, score)
        })
        .collect();
    candidates.sort_by(highest_first);

    if !candidates.is_empty() && request.use_semantic_scoring != Some(false) {
        let shown = &candidates[..candidates.len().min(CANDIDATES)];
        match model_scores(shown, context, focus, &connections, inference).await {
            Ok(scores) => {
                for (number, model_score) in scores {
                    let (_, score) = &mut candidates[number - 1];
                    score.add_model_score(model_score);
                }
                candidates.sort_by(highest_first);
            }
            Err(failure) => {
                degraded.note(SearchSource::Scores);
                said::search_without_scores(&failure.to_string()).write();
            }
        }
    }
    xynolog_logging::debug(
        "Search results scored",
        json!({
            "total": candidates.len(),
            "topScore": candidates.first().map(|(_, score)| score.points),
            "topReason": candidates.first().map(|(_, score)| score.reason()),
        }),
    );

    let most = request.limit.map_or(candidates.len(), usize::from);
    let reply = MatchSearchResult {
        reference_id: request.reference_id.clone(),
        response: candidates
            .into_iter()
            .take(most)
            .map(|(resource, score)| scored(resource, &score))
            .collect(),
    };
    named(reply, profiles).await.map_err(Unmatched::Reply)
}
