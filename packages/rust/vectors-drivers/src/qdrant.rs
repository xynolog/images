//! One knowledge base's index in a Qdrant: the store the service that writes
//! the index is handed, and the reader a service that only searches it is
//! handed. Both ask over Qdrant's HTTP API, by requests this module makes
//! itself, and both ask the same reads.
//!
//! The index is three collections, each named by the SHA-256 of the
//! knowledge base's DID and its word: the resources' chunks, the
//! annotations, and what is remembered of each declined resource. Protocol's
//! `specs/src/vectors/payload-cases.json` states each kind under
//! `collections`: what its vectors are compared by, the payload members
//! Qdrant indexes, and the size of the one collection whose width is fixed.
//! `tests/qdrant.rs` holds the collections connecting makes to it.
//!
//! A point of the declined has a vector of one 0, which says nothing:
//! Qdrant keeps a point by a vector, and nothing searches these. It is kept
//! under its resource's id, so a decline put again replaces the one before.
//!
//! Every request presents the token it was made with in the `api-key`
//! header, and every write is applied before Qdrant answers it. A store's
//! token is one of global manage: the store makes and deletes collections. A
//! reader's need only read the knowledge base's three collections.
//!
//! A store is connected by being made: `connect` makes each collection that
//! is not there, and asks for each index of a payload member. Dropping the
//! store lets the Qdrant go. Only when a collection of the provider's
//! vectors is made is anybody asked how wide a vector is: at connecting,
//! where there is none, and whenever the index is made anew.
//!
//! A reader is connected by being made too, and makes nothing: connecting it
//! asks the Qdrant which collections it has, which changes nothing there.

use std::collections::BTreeMap;
use std::time::Duration;

use futures::{StreamExt, TryStreamExt, stream};
use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::{Client, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use xynolog::types::{AnnotationId, KbDid, ResourceId};
use xynolog_vectors::embedding::resolve_dimensions;
use xynolog_vectors::merge::merge_by_resource;
use xynolog_vectors::payload::{
    ANNOTATION_STAMP_MEMBERS, STAMP_MEMBERS, annotation_key, annotation_of, annotation_payload,
    annotation_stamp_of, chunk_key, chunk_payload, lower_hex, qdrant_id, resource_of, result_of,
    stamp_of,
};
use xynolog_vectors::store::{
    AnnotationPayload, AnnotationStamp, Declined, Dimensions, EmbeddingChunk, ResourceStamp,
    SearchFilter, SearchOptions, StoreError, VectorReader, VectorSearchResult, VectorStore,
};

/// A kind of collection, as Qdrant is asked to make it.
#[derive(Debug)]
struct Kind {
    word: &'static str,
    /// What its vectors are compared by, in Qdrant's word for it.
    distance: &'static str,
    /// The payload members Qdrant indexes, and as what, so that a filter on
    /// one does not read every point.
    indexes: &'static [(&'static str, &'static str)],
    /// How wide its vectors are, where that is fixed. `None` for a
    /// collection as wide as the embedding provider's vectors.
    size: Option<usize>,
}

const RESOURCES: Kind = Kind {
    word: "resources",
    distance: "Cosine",
    indexes: &[("entityTypes", "keyword"), ("resourceId", "keyword")],
    size: None,
};

const ANNOTATIONS: Kind = Kind {
    word: "annotations",
    distance: "Cosine",
    indexes: &[("resourceId", "keyword")],
    size: None,
};

const DECLINED: Kind = Kind {
    word: "declined",
    distance: "Dot",
    indexes: &[],
    size: Some(1),
};

/// How long a request may take. A write is answered only once Qdrant has
/// applied it, and the longest of them, indexing a payload member of a
/// collection that already holds points, reads every one of them first.
pub(crate) const ANSWER_WITHIN: Duration = Duration::from_secs(300);
pub(crate) const REACH_WITHIN: Duration = Duration::from_secs(10);

/// The vector of every point of the declined. It says nothing: Qdrant keeps
/// a point by a vector, and nothing searches these.
const NOTHING: [f64; 1] = [0.0];

/// Said with every write: Qdrant answers once the change is made, and not before.
const WAIT: &str = "wait=true";

/// The status Qdrant answers when asked what a collection is that it does
/// not have, or asked to read one.
pub(crate) const NOT_THERE: StatusCode = StatusCode::NOT_FOUND;

/// How many chunks of a resource ask at once for the resources nearest
/// them: each is a request of its own.
pub(crate) const ALIKE_AT_ONCE: usize = 8;

/// How many points one page of a scroll asks for: of payloads, and of
/// vectors, which are the larger.
const PAYLOAD_PAGE: usize = 1000;
pub(crate) const VECTOR_PAGE: usize = 256;

/// The names of one knowledge base's three collections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionNames {
    pub resources: String,
    pub annotations: String,
    pub declined: String,
}

/// The collections of the knowledge base whose DID is `kb`: each named by
/// the SHA-256 of the DID's UTF-8 bytes, in lower-case hex, a hyphen and
/// its word.
pub fn collection_names(kb: &KbDid) -> CollectionNames {
    let hashed =
        lower_hex(ring::digest::digest(&ring::digest::SHA256, kb.as_str().as_bytes()).as_ref());
    let named = |kind: &Kind| format!("{hashed}-{}", kind.word);
    CollectionNames {
        resources: named(&RESOURCES),
        annotations: named(&ANNOTATIONS),
        declined: named(&DECLINED),
    }
}

/// One knowledge base's collection of a kind, under the name Qdrant keeps
/// it by.
#[derive(Debug)]
struct Collection {
    kind: &'static Kind,
    name: String,
}

impl Collection {
    /// The path of the collection, or of one of its calls.
    fn at(&self, call: &str) -> String {
        format!("/collections/{}{call}", self.name)
    }
}

/// A point as a scroll answers one: its payload and its vector, each where
/// it was asked for.
#[derive(Debug, serde::Deserialize)]
struct Point {
    payload: Option<Map<String, Value>>,
    vector: Option<Vec<f64>>,
}

impl Point {
    /// What a point says of itself. A point answered with no payload says nothing.
    fn said(self) -> Map<String, Value> {
        self.payload.unwrap_or_default()
    }
}

/// One page of a scroll, and the id the next page begins at, which is
/// absent on the last.
#[derive(Debug, serde::Deserialize)]
struct Page {
    points: Vec<Point>,
    next_page_offset: Option<Value>,
}

/// A point as a query answers one that was asked for its payload.
#[derive(Debug, serde::Deserialize)]
struct Scored {
    score: f64,
    payload: Map<String, Value>,
}

#[derive(Debug, serde::Deserialize)]
struct Found {
    points: Vec<Scored>,
}

#[derive(Debug, serde::Deserialize)]
struct Counted {
    count: u64,
}

/// A collection's configuration, read for its metadata alone, which is
/// absent or null where the collection was given none.
#[derive(Debug, serde::Deserialize)]
struct Config {
    metadata: Option<Map<String, Value>>,
}

#[derive(Debug, serde::Deserialize)]
struct Described {
    config: Config,
}

/// One group of a grouped query: the points of one resource that it
/// answers, the best first.
#[derive(Debug, serde::Deserialize)]
struct Group {
    hits: Vec<Scored>,
}

#[derive(Debug, serde::Deserialize)]
struct Grouped {
    groups: Vec<Group>,
}

/// What Qdrant answered, read as what it answers to that request.
fn read_as<T: DeserializeOwned>(answered: Value, asked: &str) -> Result<T, StoreError> {
    serde_json::from_value(answered.clone()).map_err(|failed| {
        StoreError::Answered(format!(
            "Qdrant answered {asked} with what it does not answer ({failed}): {answered}"
        ))
    })
}

fn unread(invalid: xynolog::types::InvalidIdentifier) -> StoreError {
    StoreError::Payload(invalid.to_string())
}

/// The condition that a payload's member is `value`, or is a list with `value` in it.
fn equal(member: &str, value: &str) -> Value {
    json!({"key": member, "match": {"value": value}})
}

/// The condition that a payload's member, or an item of the list it is, is one of `values`.
fn any_of(member: &str, values: &[String]) -> Value {
    json!({"key": member, "match": {"any": values}})
}

/// The filter that holds of the points that name a resource, and of no others.
fn points_of(resource_id: &ResourceId) -> Value {
    json!({"must": [equal("resourceId", resource_id.as_str())]})
}

/// The filter that holds of an annotation's one point, by the id it is
/// kept under, and of no other.
fn point_of(annotation_id: &AnnotationId) -> Value {
    json!({"must": [{"has_id": [qdrant_id(&annotation_key(annotation_id))]}]})
}

/// A search's filter, as Qdrant takes one. `None` where it filters nothing.
fn conditions(stated: Option<&SearchFilter>) -> Option<Value> {
    let stated = stated?;
    let mut must = Vec::new();
    if !stated.entity_types.is_empty() {
        must.push(any_of("entityTypes", &stated.entity_types));
    }
    if let Some(resource_id) = &stated.resource_id {
        must.push(equal("resourceId", resource_id.as_str()));
    }
    if let Some(motivation) = stated.motivation {
        must.push(equal("motivation", motivation.as_str()));
    }
    let mut must_not = Vec::new();
    if let Some(resource_id) = &stated.exclude_resource_id {
        must_not.push(equal("resourceId", resource_id.as_str()));
    }
    if !stated.exclude_entity_types.is_empty() {
        must_not.push(any_of("entityTypes", &stated.exclude_entity_types));
    }
    let mut conditions = Map::new();
    if !must.is_empty() {
        conditions.insert("must".into(), Value::Array(must));
    }
    if !must_not.is_empty() {
        conditions.insert("must_not".into(), Value::Array(must_not));
    }
    (!conditions.is_empty()).then_some(Value::Object(conditions))
}

/// One query's body: the points nearest `embedding`, at most the limit of
/// them, each with its payload.
fn query(
    embedding: &[f64],
    options: &SearchOptions,
    conditions: Option<&Value>,
) -> Map<String, Value> {
    let mut body = Map::new();
    body.insert("query".into(), json!(embedding));
    body.insert("limit".into(), json!(options.limit));
    body.insert("with_payload".into(), json!(true));
    if let Some(threshold) = options.score_threshold {
        body.insert("score_threshold".into(), json!(threshold));
    }
    if let Some(conditions) = conditions {
        body.insert("filter".into(), conditions.clone());
    }
    body
}

/// A scroll's body that asks for these members of each point's payload and
/// no others, and for no vector.
fn asking_for(members: &[&str], limit: usize) -> Value {
    json!({"limit": limit, "with_payload": members, "with_vector": false})
}

/// A point as Qdrant is given one: the id its key is kept under, its vector
/// and its payload.
fn point(key: &str, embedding: &[f64], payload: Map<String, Value>) -> Value {
    json!({"id": qdrant_id(key), "vector": embedding, "payload": payload})
}

/// The point that remembers a decline: kept under its resource's id, with
/// the vector that says nothing.
fn remembered(resource_id: &ResourceId, declined: &Declined) -> Value {
    let mut payload = Map::new();
    payload.insert("resourceId".into(), json!(resource_id.as_str()));
    payload.insert("contentChecksum".into(), json!(declined.content_checksum));
    payload.insert("mediaType".into(), json!(declined.media_type));
    payload.insert("reason".into(), json!(declined.reason));
    point(resource_id.as_str(), &NOTHING, payload)
}

/// The resource a point of the declined is of, and what it remembers of
/// it. A payload that does not state all four members is no decline, and
/// nothing is made up for what it leaves out.
fn declined_of(payload: &Map<String, Value>) -> Result<(ResourceId, Declined), StoreError> {
    let text = |member: &str| {
        payload
            .get(member)
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let stated = (
        resource_of(payload).map_err(unread)?,
        text("contentChecksum"),
        text("mediaType"),
        text("reason"),
    );
    let (Some(resource_id), Some(content_checksum), Some(media_type), Some(reason)) = stated else {
        let whole = Value::Object(payload.clone());
        return Err(StoreError::Payload(format!(
            "a point of the declined does not state all that a decline is: {whole}"
        )));
    };
    let declined = Declined {
        content_checksum,
        media_type,
        reason,
    };
    Ok((resource_id, declined))
}

/// What the reader and the store share: the way to the Qdrant, the
/// collections of one knowledge base's index, and the reads asked of them.
struct Reads {
    client: Client,
    origin: String,
    resources: Collection,
    annotations: Collection,
    declined: Collection,
}

impl Reads {
    /// The way to the Qdrant at `host` and `port`, presenting `token`.
    /// Nothing is asked of it.
    fn new(host: &str, port: u16, kb: &KbDid, token: &str) -> Result<Reads, StoreError> {
        let mut presented = HeaderValue::from_str(token).map_err(|refused| {
            StoreError::Setup(format!("no request can present the token: {refused}"))
        })?;
        presented.set_sensitive(true);
        let headers = HeaderMap::from_iter([(
            reqwest::header::HeaderName::from_static("api-key"),
            presented,
        )]);
        // The address a caller names is the address asked: no proxy of the environment stands between, and no
        // redirect leads elsewhere.
        let client = Client::builder()
            .default_headers(headers)
            .timeout(ANSWER_WITHIN)
            .connect_timeout(REACH_WITHIN)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|failed| {
                StoreError::Setup(format!("no client to ask Qdrant with: {failed}"))
            })?;
        let names = collection_names(kb);
        Ok(Reads {
            client,
            origin: format!("http://{host}:{port}"),
            resources: Collection {
                kind: &RESOURCES,
                name: names.resources,
            },
            annotations: Collection {
                kind: &ANNOTATIONS,
                name: names.annotations,
            },
            declined: Collection {
                kind: &DECLINED,
                name: names.declined,
            },
        })
    }

    /// Ask one request, and read the status and the text it is answered.
    async fn ask(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        wait: bool,
    ) -> Result<(StatusCode, String), StoreError> {
        let applied = if wait {
            format!("?{WAIT}")
        } else {
            String::new()
        };
        let mut request = self
            .client
            .request(method.clone(), format!("{}{path}{applied}", self.origin));
        if let Some(body) = body {
            request = request.json(body);
        }
        let unreached = |failed: reqwest::Error| {
            StoreError::Unreached(format!(
                "Qdrant at {} was not reached for {method} {path}: {failed}",
                self.origin
            ))
        };
        let response = request.send().await.map_err(unreached)?;
        let status = response.status();
        let text = response.text().await.map_err(unreached)?;
        Ok((status, text))
    }

    /// What Qdrant answered, out of the envelope every answer comes in.
    /// Fails for an answer that is no success, with its status and its body.
    fn result(
        method: &Method,
        path: &str,
        status: StatusCode,
        text: &str,
    ) -> Result<Value, StoreError> {
        let asked = format!("{method} {path}");
        if !status.is_success() {
            return Err(StoreError::Answered(format!(
                "Qdrant answered {} to {asked}: {text}",
                status.as_u16()
            )));
        }
        let answered: Map<String, Value> = serde_json::from_str(text).map_err(|failed| {
            StoreError::Answered(format!(
                "Qdrant's answer to {asked} is no JSON object ({failed}): {text}"
            ))
        })?;
        answered.get("result").cloned().ok_or_else(|| {
            StoreError::Answered(format!("Qdrant's answer to {asked} has no result: {text}"))
        })
    }

    /// What Qdrant answers a request that changes nothing: a count, a
    /// scroll, a query. Where it answers that the collection is not there,
    /// the failure says so: no store has made it yet.
    async fn read(&self, path: &str, body: &Value) -> Result<Value, StoreError> {
        let (status, text) = self.ask(Method::POST, path, Some(body), false).await?;
        if status == NOT_THERE {
            return Err(StoreError::CollectionAbsent(format!(
                "Qdrant has no such collection (it answered {} to POST {path}): no store has made it yet",
                status.as_u16()
            )));
        }
        Self::result(&Method::POST, path, status, &text)
    }

    /// An answer of the Qdrant to which collections it has, which changes
    /// nothing there. A token that reads only some is answered those.
    async fn reached(&self) -> Result<(), StoreError> {
        let path = "/collections";
        let (status, text) = self.ask(Method::GET, path, None, false).await?;
        Self::result(&Method::GET, path, status, &text).map(drop)
    }

    /// Every point of a scroll, page by page, each page asked for once the
    /// one before it has been read.
    async fn scroll(
        &self,
        collection: &Collection,
        mut asked: Value,
        mut each: impl FnMut(Point) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let path = collection.at("/points/scroll");
        loop {
            let answered = self.read(&path, &asked).await?;
            let page: Page = read_as(answered, &format!("POST {path}"))?;
            for point in page.points {
                each(point)?;
            }
            match page.next_page_offset {
                None | Some(Value::Null) => return Ok(()),
                Some(offset) => asked["offset"] = offset,
            }
        }
    }

    /// The points of one collection nearest `embedding`, best first.
    async fn search(
        &self,
        collection: &Collection,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        let conditions = conditions(options.filter.as_ref());
        let body = Value::Object(query(embedding, options, conditions.as_ref()));
        let path = collection.at("/points/query");
        let found: Found = read_as(self.read(&path, &body).await?, &format!("POST {path}"))?;
        found
            .points
            .into_iter()
            .map(|point| result_of(&point.payload, point.score))
            .collect()
    }

    /// The best point of each of the resources nearest one chunk, as many
    /// resources as the caller's limit.
    async fn nearest(
        &self,
        vector: &[f64],
        options: &SearchOptions,
        conditions: Option<&Value>,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        // Grouped by resource, one point to a group: the limit counts resources, as the caller's does.
        let mut body = query(vector, options, conditions);
        body.insert("group_by".into(), json!("resourceId"));
        body.insert("group_size".into(), json!(1));
        let path = self.resources.at("/points/query/groups");
        let answered = self.read(&path, &Value::Object(body)).await?;
        let grouped: Grouped = read_as(answered, &format!("POST {path}"))?;
        grouped
            .groups
            .into_iter()
            .flat_map(|group| group.hits)
            .map(|hit| result_of(&hit.payload, hit.score))
            .collect()
    }

    async fn search_resources(
        &self,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        self.search(&self.resources, embedding, options).await
    }

    async fn search_annotations(
        &self,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        self.search(&self.annotations, embedding, options).await
    }

    async fn search_by_resource(
        &self,
        resource_id: &ResourceId,
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        let own = json!({
            "limit": VECTOR_PAGE,
            "filter": points_of(resource_id),
            "with_payload": false,
            "with_vector": true,
        });
        let mut vectors = Vec::new();
        self.scroll(&self.resources, own, |point| {
            let vector = point.vector.ok_or_else(|| {
                StoreError::Answered(format!(
                    "Qdrant answered a point of {resource_id} without the vector it was asked for"
                ))
            })?;
            vectors.push(vector);
            Ok(())
        })
        .await?;
        if vectors.is_empty() {
            return Ok(Vec::new());
        }
        // The resource itself is never answered, whatever the caller's filter says of it.
        let others = SearchFilter {
            exclude_resource_id: Some(resource_id.clone()),
            ..options.filter.clone().unwrap_or_default()
        };
        let conditions = conditions(Some(&others));
        // In the order of the resource's chunks, whichever is answered first: which of two equal hits is kept depends on it.
        let found: Vec<Vec<VectorSearchResult>> = stream::iter(vectors)
            .map(|vector| {
                let conditions = conditions.as_ref();
                async move { self.nearest(&vector, options, conditions).await }
            })
            .buffered(ALIKE_AT_ONCE)
            .try_collect()
            .await?;
        let mut merged = merge_by_resource(found.into_iter().flatten().collect());
        merged.truncate(options.limit);
        Ok(merged)
    }

    async fn get_resource_stamp(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Option<ResourceStamp>, StoreError> {
        let mut asked = asking_for(&STAMP_MEMBERS, 1);
        asked["filter"] = points_of(resource_id);
        let path = self.resources.at("/points/scroll");
        let answered = self.read(&path, &asked).await?;
        let page: Page = read_as(answered, &format!("POST {path}"))?;
        Ok(page
            .points
            .into_iter()
            .next()
            .map(|point| stamp_of(&point.said())))
    }

    async fn get_declined(&self, resource_id: &ResourceId) -> Result<Option<Declined>, StoreError> {
        let path = self.declined.at("/points/scroll");
        let asked = json!({
            "limit": 1,
            "filter": {"must": [{"has_id": [qdrant_id(resource_id.as_str())]}]},
            "with_payload": true,
            "with_vector": false,
        });
        let answered = self.read(&path, &asked).await?;
        let page: Page = read_as(answered, &format!("POST {path}"))?;
        page.points
            .into_iter()
            .next()
            .map(|point| declined_of(&point.said()).map(|(_, remembered)| remembered))
            .transpose()
    }
}

/// The index of the knowledge base whose DID it was made for, in a Qdrant,
/// as a service that only searches it asks it: made of what the store is
/// made of, and asking the store's own reads. It makes nothing in the
/// Qdrant and is told no width, and its token need only read the knowledge
/// base's collections. A read of a collection that is not there is
/// `StoreError::CollectionAbsent`: no store has made it yet.
pub struct QdrantVectorReader {
    reads: Reads,
}

impl QdrantVectorReader {
    /// Reach the Qdrant at `host` and `port`, presenting `token`. Fails
    /// where it is not reached, or refuses the token.
    pub async fn connect(
        host: &str,
        port: u16,
        kb: &KbDid,
        token: &str,
    ) -> Result<Self, StoreError> {
        let reads = Reads::new(host, port, kb, token)?;
        reads.reached().await?;
        Ok(QdrantVectorReader { reads })
    }
}

/// The index of the knowledge base whose DID it was made for, in a Qdrant,
/// as the service that writes it asks it. See the module's documentation.
pub struct QdrantVectorStore {
    reads: Reads,
    dimensions: Dimensions,
}

/// The reads, as the reader's and the store's own.
macro_rules! reads {
    ($index:ty) => {
        impl VectorReader for $index {
            async fn search_resources(
                &self,
                embedding: &[f64],
                options: &SearchOptions,
            ) -> Result<Vec<VectorSearchResult>, StoreError> {
                self.reads.search_resources(embedding, options).await
            }

            async fn search_annotations(
                &self,
                embedding: &[f64],
                options: &SearchOptions,
            ) -> Result<Vec<VectorSearchResult>, StoreError> {
                self.reads.search_annotations(embedding, options).await
            }

            async fn search_by_resource(
                &self,
                resource_id: &ResourceId,
                options: &SearchOptions,
            ) -> Result<Vec<VectorSearchResult>, StoreError> {
                self.reads.search_by_resource(resource_id, options).await
            }

            async fn get_resource_stamp(
                &self,
                resource_id: &ResourceId,
            ) -> Result<Option<ResourceStamp>, StoreError> {
                self.reads.get_resource_stamp(resource_id).await
            }

            async fn get_declined(
                &self,
                resource_id: &ResourceId,
            ) -> Result<Option<Declined>, StoreError> {
                self.reads.get_declined(resource_id).await
            }
        }
    };
}

reads!(QdrantVectorReader);
reads!(QdrantVectorStore);

impl QdrantVectorStore {
    /// Reach the Qdrant at `host` and `port`, presenting `token`, and make
    /// what the index of `kb` is that is not there. `dimensions` answers how
    /// wide the embedding provider's vectors are.
    pub async fn connect(
        host: &str,
        port: u16,
        kb: &KbDid,
        token: &str,
        dimensions: Dimensions,
    ) -> Result<Self, StoreError> {
        let store = QdrantVectorStore {
            reads: Reads::new(host, port, kb, token)?,
            dimensions,
        };
        for collection in store.collections() {
            store.made(collection).await?;
        }
        // Asked for at every connection: a collection made before one of these members was indexed gets its index here.
        store.indexed().await?;
        Ok(store)
    }

    fn collections(&self) -> [&Collection; 3] {
        [
            &self.reads.resources,
            &self.reads.annotations,
            &self.reads.declined,
        ]
    }

    /// The collections of the embedding provider's vectors: those whose
    /// points are counted, and that state the index's stamp.
    fn embedded(&self) -> [&Collection; 2] {
        [&self.reads.resources, &self.reads.annotations]
    }

    /// A write, which Qdrant is told to apply before it answers. Fails
    /// where it answers with the change not made.
    async fn write(&self, method: Method, path: &str, body: &Value) -> Result<(), StoreError> {
        let (status, text) = self
            .reads
            .ask(method.clone(), path, Some(body), true)
            .await?;
        let result = Reads::result(&method, path, status, &text)?;
        if result.get("status") != Some(&json!("completed")) {
            return Err(StoreError::Answered(format!(
                "Qdrant answered {method} {path} before it had made the change: {result}"
            )));
        }
        Ok(())
    }

    /// Whether Qdrant has a collection. Fails for an answer that says
    /// neither that it has it nor that it has none.
    async fn there(&self, collection: &Collection) -> Result<bool, StoreError> {
        let path = collection.at("");
        let (status, text) = self.reads.ask(Method::GET, &path, None, false).await?;
        if status == NOT_THERE {
            return Ok(false);
        }
        Reads::result(&Method::GET, &path, status, &text)?;
        Ok(true)
    }

    /// Make a collection that is not there, `size` numbers wide. Its
    /// metadata states `stamp`, where it is given one.
    async fn make(
        &self,
        collection: &Collection,
        size: usize,
        stamp: Option<&BTreeMap<String, Value>>,
    ) -> Result<(), StoreError> {
        let mut body = json!({"vectors": {"size": size, "distance": collection.kind.distance}});
        if let Some(stamp) = stamp {
            body["metadata"] = json!({"stamp": stamp});
        }
        let path = collection.at("");
        let (status, text) = self
            .reads
            .ask(Method::PUT, &path, Some(&body), false)
            .await?;
        let made = Reads::result(&Method::PUT, &path, status, &text)?;
        if made != Value::Bool(true) {
            return Err(StoreError::Answered(format!(
                "Qdrant did not make the collection {}: it answered {made}",
                collection.name
            )));
        }
        Ok(())
    }

    /// Make a collection where there is none. It states no stamp. Only then
    /// is anybody asked how wide a vector is, and only for a collection as
    /// wide as the provider's vectors.
    async fn made(&self, collection: &Collection) -> Result<(), StoreError> {
        if self.there(collection).await? {
            return Ok(());
        }
        let size = match collection.kind.size {
            Some(size) => size,
            None => resolve_dimensions(&self.dimensions)
                .await
                .map_err(StoreError::Width)?,
        };
        self.make(collection, size, None).await
    }

    /// Delete a collection that is there, and every point of it. One that
    /// is not there is left so.
    async fn dropped(&self, collection: &Collection) -> Result<(), StoreError> {
        if !self.there(collection).await? {
            return Ok(());
        }
        let path = collection.at("");
        let (status, text) = self.reads.ask(Method::DELETE, &path, None, false).await?;
        let dropped = Reads::result(&Method::DELETE, &path, status, &text)?;
        if dropped != Value::Bool(true) {
            return Err(StoreError::Answered(format!(
                "Qdrant did not delete the collection {}: it answered {dropped}",
                collection.name
            )));
        }
        Ok(())
    }

    /// Ask for each index of a payload member, of every collection. Qdrant
    /// takes an index it has already as no failure.
    async fn indexed(&self) -> Result<(), StoreError> {
        for collection in self.collections() {
            for (member, kind) in collection.kind.indexes {
                let body = json!({"field_name": member, "field_schema": kind});
                self.write(Method::PUT, &collection.at("/index"), &body)
                    .await?;
            }
        }
        Ok(())
    }

    /// The stamp a collection states in its metadata. `None` for one that
    /// states none, or states one that is no object.
    async fn stamp(
        &self,
        collection: &Collection,
    ) -> Result<Option<BTreeMap<String, Value>>, StoreError> {
        let path = collection.at("");
        let (status, text) = self.reads.ask(Method::GET, &path, None, false).await?;
        if status == NOT_THERE {
            return Err(StoreError::CollectionAbsent(format!(
                "Qdrant has no such collection (it answered {} to GET {path}): no store has made it yet",
                status.as_u16()
            )));
        }
        let answered = Reads::result(&Method::GET, &path, status, &text)?;
        let described: Described = read_as(answered, &format!("GET {path}"))?;
        let stated = described
            .config
            .metadata
            .and_then(|mut metadata| metadata.remove("stamp"));
        Ok(match stated {
            Some(Value::Object(stamp)) => Some(stamp.into_iter().collect()),
            _ => None,
        })
    }
}

impl VectorStore for QdrantVectorStore {
    async fn upsert_resource_vectors(
        &self,
        resource_id: &ResourceId,
        chunks: &[EmbeddingChunk],
        content_checksum: &str,
        media_type: &str,
        entity_types: &[String],
        machine_read: bool,
    ) -> Result<(), StoreError> {
        // Every point the resource had goes first: a resource with fewer chunks than before would keep the rest.
        // What was remembered of a decline of it goes with them.
        self.delete_resource_vectors(resource_id).await?;
        if chunks.is_empty() {
            return Ok(());
        }
        let points: Vec<Value> = chunks
            .iter()
            .map(|chunk| {
                let payload = chunk_payload(
                    resource_id,
                    chunk,
                    content_checksum,
                    media_type,
                    entity_types,
                    machine_read,
                );
                point(
                    &chunk_key(resource_id, chunk.chunk_index),
                    &chunk.embedding,
                    payload,
                )
            })
            .collect();
        let path = self.reads.resources.at("/points");
        self.write(Method::PUT, &path, &json!({"points": points}))
            .await
    }

    async fn update_resource_entity_types(
        &self,
        resource_id: &ResourceId,
        entity_types: &[String],
    ) -> Result<(), StoreError> {
        // Where the filter holds of no point, nothing is set and nothing is made.
        let body =
            json!({"payload": {"entityTypes": entity_types}, "filter": points_of(resource_id)});
        let path = self.reads.resources.at("/points/payload");
        self.write(Method::POST, &path, &body).await
    }

    async fn upsert_annotation_vector(
        &self,
        embedding: &[f64],
        payload: &AnnotationPayload,
    ) -> Result<(), StoreError> {
        let annotated = point(
            &annotation_key(&payload.annotation_id),
            embedding,
            annotation_payload(payload),
        );
        let path = self.reads.annotations.at("/points");
        self.write(Method::PUT, &path, &json!({"points": [annotated]}))
            .await
    }

    async fn update_annotation_entity_types(
        &self,
        annotation_id: &AnnotationId,
        entity_types: &[String],
    ) -> Result<(), StoreError> {
        // By a filter and not by naming the point's id: a filter that holds of no point sets nothing, and that is no
        // failure.
        let body =
            json!({"payload": {"entityTypes": entity_types}, "filter": point_of(annotation_id)});
        let path = self.reads.annotations.at("/points/payload");
        self.write(Method::POST, &path, &body).await
    }

    async fn delete_resource_vectors(&self, resource_id: &ResourceId) -> Result<(), StoreError> {
        let path = self.reads.resources.at("/points/delete");
        self.write(
            Method::POST,
            &path,
            &json!({"filter": points_of(resource_id)}),
        )
        .await?;
        // By its id: a point that is not there is taken as no failure.
        let path = self.reads.declined.at("/points/delete");
        let remembered = json!({"points": [qdrant_id(resource_id.as_str())]});
        self.write(Method::POST, &path, &remembered).await
    }

    async fn delete_annotation_vector(
        &self,
        annotation_id: &AnnotationId,
    ) -> Result<(), StoreError> {
        let path = self.reads.annotations.at("/points/delete");
        let body = json!({"points": [qdrant_id(&annotation_key(annotation_id))]});
        self.write(Method::POST, &path, &body).await
    }

    async fn delete_annotation_vectors_for_resource(
        &self,
        resource_id: &ResourceId,
    ) -> Result<(), StoreError> {
        let path = self.reads.annotations.at("/points/delete");
        self.write(
            Method::POST,
            &path,
            &json!({"filter": points_of(resource_id)}),
        )
        .await
    }

    async fn decline_resource(
        &self,
        resource_id: &ResourceId,
        declined: &Declined,
    ) -> Result<(), StoreError> {
        // The points go first: a store stopped between the two leaves a resource with neither, and never with both.
        let path = self.reads.resources.at("/points/delete");
        self.write(
            Method::POST,
            &path,
            &json!({"filter": points_of(resource_id)}),
        )
        .await?;
        // One point for each resource, under its id: a decline put again replaces the one before.
        let path = self.reads.declined.at("/points");
        let body = json!({"points": [remembered(resource_id, declined)]});
        self.write(Method::PUT, &path, &body).await
    }

    async fn make_anew(&self, stamp: &BTreeMap<String, Value>) -> Result<(), StoreError> {
        // Asked before anything is taken: a provider that does not answer leaves the index as it was.
        let width = resolve_dimensions(&self.dimensions)
            .await
            .map_err(StoreError::Width)?;
        for collection in self.collections() {
            self.dropped(collection).await?;
        }
        for collection in self.collections() {
            match collection.kind.size {
                None => self.make(collection, width, Some(stamp)).await?,
                Some(size) => self.make(collection, size, None).await?,
            }
        }
        self.indexed().await
    }

    async fn count(&self) -> Result<u64, StoreError> {
        let mut total = 0;
        for collection in self.embedded() {
            let path = collection.at("/points/count");
            let answered = self.reads.read(&path, &json!({"exact": true})).await?;
            let counted: Counted = read_as(answered, &format!("POST {path}"))?;
            total += counted.count;
        }
        Ok(total)
    }

    async fn list_resource_stamps(
        &self,
    ) -> Result<BTreeMap<ResourceId, ResourceStamp>, StoreError> {
        let mut stamps = BTreeMap::new();
        let asked = asking_for(&STAMP_MEMBERS, PAYLOAD_PAGE);
        self.reads
            .scroll(&self.reads.resources, asked, |point| {
                let payload = point.said();
                // Every point of a resource says the same of it: the first one read is its stamp.
                if let Some(resource_id) = resource_of(&payload).map_err(unread)? {
                    stamps
                        .entry(resource_id)
                        .or_insert_with(|| stamp_of(&payload));
                }
                Ok(())
            })
            .await?;
        Ok(stamps)
    }

    async fn list_annotation_stamps(
        &self,
    ) -> Result<BTreeMap<AnnotationId, AnnotationStamp>, StoreError> {
        let mut stamps = BTreeMap::new();
        let asked = asking_for(&ANNOTATION_STAMP_MEMBERS, PAYLOAD_PAGE);
        self.reads
            .scroll(&self.reads.annotations, asked, |point| {
                let payload = point.said();
                if let Some(annotation_id) = annotation_of(&payload).map_err(unread)? {
                    let stamp = annotation_stamp_of(&payload).map_err(unread)?;
                    stamps.insert(annotation_id, stamp);
                }
                Ok(())
            })
            .await?;
        Ok(stamps)
    }

    async fn list_declined(&self) -> Result<BTreeMap<ResourceId, Declined>, StoreError> {
        let mut declined = BTreeMap::new();
        let whole = json!({"limit": PAYLOAD_PAGE, "with_payload": true, "with_vector": false});
        self.reads
            .scroll(&self.reads.declined, whole, |point| {
                let (resource_id, remembered) = declined_of(&point.said())?;
                declined.insert(resource_id, remembered);
                Ok(())
            })
            .await?;
        Ok(declined)
    }

    async fn index_stamp(&self) -> Result<Option<BTreeMap<String, Value>>, StoreError> {
        let [resources, annotations] = self.embedded();
        let one = self.stamp(resources).await?;
        let other = self.stamp(annotations).await?;
        // Each was given the stamp when it was made anew. Where one states another, or none, the index says nothing.
        Ok(if one == other { one } else { None })
    }
}
