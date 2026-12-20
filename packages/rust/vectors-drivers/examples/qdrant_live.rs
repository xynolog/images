//! The Qdrant store and the Qdrant reader, held against a real Qdrant: the
//! store to the contract every store is, and both to what only a Qdrant
//! shows.
//!
//! `make test-qdrant-live` (scripts/test-qdrant-live.sh) runs it against a
//! Qdrant of the run's own, and CI's `qdrant-live` job runs that target. The
//! Qdrant is the image the launcher runs, run as the launcher runs one: with
//! an API key and its JWT access control on (`QDRANT__SERVICE__API_KEY`,
//! `QDRANT__SERVICE__JWT_RBAC=true`). The example takes the Qdrant's host
//! and HTTP port as arguments and the API key it was run with on standard
//! input:
//!
//! ```text
//! printf '%s\n' "$key" | cargo run --example qdrant_live -- 127.0.0.1 6333
//! ```
//!
//! Every collection of the Qdrant is deleted before each check: point it at
//! no Qdrant that holds anything to keep.
//!
//! What is held: every history of Protocol's `vectors/store-cases.json` and
//! the stored parts of `vectors/payload-cases.json`, through the contract
//! `tests/memory.rs` runs too; then, read back by requests of this file's
//! own and never through the store, that each point the payload table
//! states is kept under its `qdrantId` with exactly its `payload`, that the
//! collections and their indexes are as that table's `collections` states,
//! that an index made anew is as wide as the provider's vectors are then
//! and states its stamp where another store reads it, that two knowledge
//! bases on one Qdrant each keep to their own collections, that a listing
//! reads every page of a scroll, that a reader holding the Librarian's own
//! token answers what the store that wrote the index answers, makes nothing
//! in a Qdrant that holds nothing, and is refused another knowledge base's
//! index, and that the tokens
//! `vectors/token-cases.json` states are what the Qdrant allows: the
//! Smelter's makes and writes, the Librarian's reads its own collections and
//! nothing more, and one another key signed is refused.

#[cfg(feature = "qdrant")]
#[path = "../tests/store_contract/mod.rs"]
mod store_contract;

#[cfg(feature = "qdrant")]
mod live {
    use std::collections::{BTreeMap, BTreeSet};
    use std::io::BufRead;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use futures::future::BoxFuture;
    use jsonwebtoken::{Algorithm, EncodingKey, Header};
    use reqwest::Method;
    use serde_json::{Value, json};
    use xynolog::protocol_data::{
        VectorsPayloadCasesCasesItem as PayloadCase, vectors_payload_cases, vectors_token_cases,
    };
    use xynolog::types::{AnnotationId, KbDid, Motivation, ResourceId};
    use xynolog_vectors::store::{
        AnnotationPayload, Declined, Dimensions, EmbeddingChunk, SearchOptions, StoreError,
        VectorReader, VectorStore,
    };
    use xynolog_vectors_drivers::qdrant::{
        CollectionNames, QdrantVectorReader, QdrantVectorStore, collection_names,
    };

    use super::store_contract;

    fn protocol() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
    }

    /// The Qdrant, as this file asks it.
    struct Live {
        host: String,
        port: u16,
        key: String,
        http: reqwest::Client,
        made: AtomicUsize,
    }

    /// How wide the provider's vectors are: what this answers now.
    fn answering(width: Arc<AtomicUsize>) -> Dimensions {
        Arc::new(move || {
            let width = width.load(Ordering::SeqCst);
            Box::pin(async move { Ok(width) })
        })
    }

    fn fixed(width: usize) -> Dimensions {
        answering(Arc::new(AtomicUsize::new(width)))
    }

    impl Live {
        /// A request of this file's own, presenting `token` where there is
        /// one: the status and the text of the answer, which is no JSON
        /// where Qdrant refuses a token.
        async fn ask(
            &self,
            method: Method,
            path: &str,
            token: Option<&str>,
            body: Option<Value>,
        ) -> (u16, String) {
            let mut request = self
                .http
                .request(method, format!("http://{}:{}{path}", self.host, self.port));
            if let Some(token) = token {
                request = request.header("api-key", token);
            }
            if let Some(body) = body {
                request = request.json(&body);
            }
            let response = request.send().await.expect("the Qdrant is reached");
            let status = response.status().as_u16();
            (status, response.text().await.expect("the Qdrant answers"))
        }

        /// What Qdrant answered a request asked with the key, out of its envelope.
        async fn result(&self, method: Method, path: &str, body: Option<Value>) -> Value {
            let (status, answered) = self.ask(method, path, Some(&self.key), body).await;
            assert!((200..300).contains(&status), "{path}: {status} {answered}");
            let answered: Value = serde_json::from_str(&answered).expect("Qdrant answers JSON");
            answered["result"].clone()
        }

        /// Delete every collection of the Qdrant.
        async fn wipe(&self) {
            let listed = self.result(Method::GET, "/collections", None).await;
            for collection in listed["collections"]
                .as_array()
                .expect("a list of collections")
            {
                let name = collection["name"].as_str().expect("a collection's name");
                self.result(Method::DELETE, &format!("/collections/{name}"), None)
                    .await;
            }
        }

        /// A token of these claims, as the launcher mints each service's: signed by HS256 with the key.
        fn mint(&self, claims: &Value, key: &str) -> String {
            let signed = EncodingKey::from_secret(key.as_bytes()).expect("a key to sign with");
            jsonwebtoken::encode(&Header::new(Algorithm::HS256), claims, &signed).expect("a token")
        }

        /// The Smelter's token, of the claims the token table states for it.
        fn smelter(&self) -> String {
            let table =
                vectors_token_cases(&protocol()).expect("the token table reads as its type");
            let claims = serde_json::to_value(&table.cases[0].claims.smelter).expect("claims");
            self.mint(&claims, &self.key)
        }

        /// The token table's first two knowledge bases: the one `smelter`'s
        /// and `librarian`'s tokens are of, and another.
        fn stated(&self) -> (KbDid, KbDid) {
            let table =
                vectors_token_cases(&protocol()).expect("the token table reads as its type");
            let kb = |at: usize| KbDid::new(&table.cases[at].kb).expect("a DID");
            (kb(0), kb(1))
        }

        /// The Librarian's token, of the claims the token table states for it.
        fn librarian(&self) -> String {
            let table =
                vectors_token_cases(&protocol()).expect("the token table reads as its type");
            let claims = serde_json::to_value(&table.cases[0].claims.librarian).expect("claims");
            self.mint(&claims, &self.key)
        }

        async fn reader(&self, kb: &KbDid) -> Result<QdrantVectorReader, StoreError> {
            QdrantVectorReader::connect(&self.host, self.port, kb, &self.librarian()).await
        }

        /// A knowledge base no other store of this run is of.
        fn fresh(&self) -> KbDid {
            let made = self.made.fetch_add(1, Ordering::SeqCst);
            KbDid::new(format!("did:web:example.org:live-{made}")).expect("a DID")
        }

        async fn store(&self, kb: &KbDid, dimensions: Dimensions) -> QdrantVectorStore {
            QdrantVectorStore::connect(&self.host, self.port, kb, &self.smelter(), dimensions)
                .await
                .expect("the Qdrant takes the Smelter's token")
        }

        /// What a collection is, as Qdrant answers it.
        async fn described(&self, name: &str) -> Value {
            self.result(Method::GET, &format!("/collections/{name}"), None)
                .await
        }
    }

    fn in_order(names: &CollectionNames) -> [(&'static str, &str); 3] {
        [
            ("resources", names.resources.as_str()),
            ("annotations", names.annotations.as_str()),
            ("declined", names.declined.as_str()),
        ]
    }

    async fn every_history_of_both_tables(live: Arc<Live>) {
        store_contract::hold_every_case(|width| {
            let live = Arc::clone(&live);
            async move {
                let kb = live.fresh();
                live.store(&kb, fixed(width)).await
            }
        })
        .await;
    }

    async fn each_point_is_kept_under_its_id_with_exactly_its_payload(live: Arc<Live>) {
        let table =
            vectors_payload_cases(&protocol()).expect("the payload table reads as its type");
        for case in table.cases {
            let kb = live.fresh();
            let names = collection_names(&kb);
            let (collection, stated, why) = match case {
                PayloadCase::ResourceStored(case) => {
                    let given = case.resource_stored;
                    let store = live
                        .store(&kb, fixed(given.chunks[0].embedding.len()))
                        .await;
                    let chunks: Vec<EmbeddingChunk> = given
                        .chunks
                        .iter()
                        .map(|chunk| EmbeddingChunk {
                            chunk_index: u32::try_from(chunk.index).expect("an index"),
                            text: chunk.text.clone(),
                            embedding: chunk.embedding.clone(),
                        })
                        .collect();
                    let resource = ResourceId::new(&given.resource_id).expect("an id");
                    let machine_read = given.machine_read == Some(true);
                    store
                        .upsert_resource_vectors(
                            &resource,
                            &chunks,
                            &given.content_checksum,
                            &given.media_type,
                            &given.entity_types,
                            machine_read,
                        )
                        .await
                        .expect("written");
                    let stated: BTreeMap<String, Value> = given
                        .points
                        .iter()
                        .map(|point| {
                            (
                                point.qdrant_id.clone(),
                                serde_json::to_value(&point.payload).expect("JSON"),
                            )
                        })
                        .collect();
                    (names.resources, stated, case.why)
                }
                PayloadCase::AnnotationStored(case) => {
                    let given = case.annotation_stored;
                    let store = live.store(&kb, fixed(given.embedding.len())).await;
                    let motivation: Motivation =
                        serde_json::from_value(json!(given.motivation.as_str()))
                            .expect("a motivation");
                    let annotated = AnnotationPayload {
                        annotation_id: AnnotationId::new(&given.annotation_id).expect("an id"),
                        resource_id: ResourceId::new(&given.resource_id).expect("an id"),
                        motivation,
                        entity_types: given.entity_types.clone(),
                        exact_text: given.text.clone(),
                        machine_read: given.machine_read == Some(true),
                    };
                    store
                        .upsert_annotation_vector(&given.embedding, &annotated)
                        .await
                        .expect("written");
                    let payload = serde_json::to_value(&given.point.payload).expect("JSON");
                    (
                        names.annotations,
                        BTreeMap::from([(given.point.qdrant_id, payload)]),
                        case.why,
                    )
                }
                PayloadCase::DeclineStored(case) => {
                    let given = case.decline_stored;
                    let store = live.store(&kb, fixed(2)).await;
                    let declined = Declined {
                        content_checksum: given.content_checksum.clone(),
                        media_type: given.media_type.clone(),
                        reason: given.reason.clone(),
                    };
                    let resource = ResourceId::new(&given.resource_id).expect("an id");
                    store
                        .decline_resource(&resource, &declined)
                        .await
                        .expect("written");
                    let payload = serde_json::to_value(&given.point.payload).expect("JSON");
                    (
                        names.declined,
                        BTreeMap::from([(given.point.qdrant_id, payload)]),
                        case.why,
                    )
                }
                PayloadCase::StampRead(_)
                | PayloadCase::AnnotationStampRead(_)
                | PayloadCase::ResultRead(_)
                | PayloadCase::CollectionsNamed(_) => continue,
            };
            let ids: Vec<&String> = stated.keys().collect();
            let asked = json!({"ids": ids, "with_payload": true, "with_vector": false});
            let kept = live
                .result(
                    Method::POST,
                    &format!("/collections/{collection}/points"),
                    Some(asked),
                )
                .await;
            let kept: BTreeMap<String, Value> = kept
                .as_array()
                .expect("a list of points")
                .iter()
                .map(|point| {
                    (
                        point["id"].as_str().expect("an id").to_owned(),
                        point["payload"].clone(),
                    )
                })
                .collect();
            assert_eq!(kept, stated, "{why}");
        }
    }

    async fn the_collections_are_as_the_table_states_and_as_wide_as_the_provider_says(
        live: Arc<Live>,
    ) {
        let table =
            vectors_payload_cases(&protocol()).expect("the payload table reads as its type");
        let stated = serde_json::to_value(&table.collections).expect("JSON");
        let kb = live.fresh();
        live.store(&kb, fixed(3)).await;
        for (word, name) in in_order(&collection_names(&kb)) {
            let kind = &stated[word];
            let described = live.described(name).await;
            let vectors = &described["config"]["params"]["vectors"];
            let size = kind.get("size").cloned().unwrap_or(json!(3));
            assert_eq!(
                (&vectors["size"], &vectors["distance"]),
                (&size, &kind["distance"]),
                "{word}"
            );
            let indexed: BTreeMap<String, Value> = described["payload_schema"]
                .as_object()
                .expect("the indexes of its payload")
                .iter()
                .map(|(member, schema)| (member.clone(), schema["data_type"].clone()))
                .collect();
            let indexes: BTreeMap<String, Value> = kind["indexes"]
                .as_object()
                .expect("a kind states its indexes")
                .clone()
                .into_iter()
                .collect();
            assert_eq!(indexed, indexes, "{word}");
        }
    }

    async fn connecting_to_collections_that_are_there_asks_nobody_how_wide_a_vector_is(
        live: Arc<Live>,
    ) {
        let kb = live.fresh();
        live.store(&kb, fixed(3)).await;
        let never_asked: Dimensions =
            Arc::new(|| Box::pin(async { panic!("the collections are there") }));
        live.store(&kb, never_asked).await;
    }

    async fn an_index_made_anew_is_as_wide_as_the_providers_vectors_are_then_and_states_its_stamp(
        live: Arc<Live>,
    ) {
        let kb = live.fresh();
        let width = Arc::new(AtomicUsize::new(2));
        let store = live.store(&kb, answering(Arc::clone(&width))).await;
        width.store(3, Ordering::SeqCst);
        let stamp: BTreeMap<String, Value> =
            BTreeMap::from([("model".to_owned(), json!("a-model"))]);
        store.make_anew(&stamp).await.expect("made anew");
        let names = collection_names(&kb);
        for name in [&names.resources, &names.annotations] {
            let described = live.described(name).await;
            assert_eq!(
                described["config"]["params"]["vectors"]["size"],
                json!(3),
                "{name}"
            );
        }
        // Another store of the knowledge base reads the stamp it was given.
        let another = live.store(&kb, fixed(3)).await;
        assert_eq!(another.index_stamp().await.expect("read"), Some(stamp));
        // Where the two collections that are searched state different stamps, the index states none.
        live.result(
            Method::DELETE,
            &format!("/collections/{}", names.annotations),
            None,
        )
        .await;
        let made = json!({"vectors": {"size": 3, "distance": "Cosine"}, "metadata": {"stamp": {"model": "another-model"}}});
        live.result(
            Method::PUT,
            &format!("/collections/{}", names.annotations),
            Some(made),
        )
        .await;
        assert_eq!(another.index_stamp().await.expect("read"), None);
    }

    async fn the_stores_of_two_knowledge_bases_on_one_qdrant_each_keep_to_their_own_collections(
        live: Arc<Live>,
    ) {
        let (one, other) = (live.fresh(), live.fresh());
        let (written, untouched) = (
            live.store(&one, fixed(2)).await,
            live.store(&other, fixed(2)).await,
        );
        let chunk = EmbeddingChunk {
            chunk_index: 0,
            text: "a passage".into(),
            embedding: vec![1.0, 0.0],
        };
        let resource = ResourceId::new("res-1").expect("an id");
        written
            .upsert_resource_vectors(&resource, &[chunk], "checksum", "text/plain", &[], false)
            .await
            .expect("written");
        assert_eq!(written.count().await.expect("counted"), 1);
        assert_eq!(untouched.count().await.expect("counted"), 0);
        assert!(
            untouched
                .list_resource_stamps()
                .await
                .expect("listed")
                .is_empty()
        );
    }

    async fn a_listing_reads_every_page_of_a_scroll(live: Arc<Live>) {
        // One more annotation than a page of payloads holds.
        let kb = live.fresh();
        let store = live.store(&kb, fixed(2)).await;
        let resource = ResourceId::new("res-1").expect("an id");
        for at in 0..1001 {
            let annotated = AnnotationPayload {
                annotation_id: AnnotationId::new(format!("ann-{at}")).expect("an id"),
                resource_id: resource.clone(),
                motivation: Motivation::Highlighting,
                entity_types: Vec::new(),
                exact_text: "some words".into(),
                machine_read: false,
            };
            store
                .upsert_annotation_vector(&[1.0, 0.0], &annotated)
                .await
                .expect("written");
        }
        assert_eq!(
            store.list_annotation_stamps().await.expect("listed").len(),
            1001
        );
    }

    fn nearest(limit: usize) -> SearchOptions {
        SearchOptions {
            limit,
            score_threshold: None,
            filter: None,
        }
    }

    async fn a_reader_holding_the_librarians_token_answers_what_the_store_that_wrote_the_index_does(
        live: Arc<Live>,
    ) {
        let (own, _) = live.stated();
        let store = live.store(&own, fixed(2)).await;
        let resource = |id: &str| ResourceId::new(id).expect("an id");
        // Two chunks of the resource most like the first: a search by resource answers it once.
        for (id, embeddings) in [
            ("res-1", vec![[1.0, 0.0]]),
            ("res-2", vec![[0.9, 0.1], [0.8, 0.2]]),
            ("res-3", vec![[0.0, 1.0]]),
        ] {
            let chunks: Vec<EmbeddingChunk> = embeddings
                .iter()
                .zip(0..)
                .map(|(embedding, chunk_index)| EmbeddingChunk {
                    chunk_index,
                    text: format!("passage {chunk_index} of {id}"),
                    embedding: embedding.to_vec(),
                })
                .collect();
            store
                .upsert_resource_vectors(
                    &resource(id),
                    &chunks,
                    "checksum",
                    "text/plain",
                    &["Person".to_owned()],
                    false,
                )
                .await
                .expect("written");
        }
        let annotated = AnnotationPayload {
            annotation_id: AnnotationId::new("ann-1").expect("an id"),
            resource_id: resource("res-1"),
            motivation: Motivation::Highlighting,
            entity_types: Vec::new(),
            exact_text: "some words".into(),
            machine_read: false,
        };
        store
            .upsert_annotation_vector(&[1.0, 0.0], &annotated)
            .await
            .expect("written");
        let skipped = resource("res-skipped");
        let declined = Declined {
            content_checksum: "checksum".into(),
            media_type: "text/plain".into(),
            reason: "empty".into(),
        };
        store
            .decline_resource(&skipped, &declined)
            .await
            .expect("written");

        let reader = live
            .reader(&own)
            .await
            .expect("the Qdrant takes the Librarian's token");
        let (at, ten) = ([1.0, 0.0], nearest(10));
        let found = reader.search_resources(&at, &ten).await.expect("searched");
        assert_eq!(found.len(), 4);
        assert_eq!(
            found,
            store.search_resources(&at, &ten).await.expect("searched")
        );
        let found = reader
            .search_annotations(&at, &ten)
            .await
            .expect("searched");
        assert_eq!(found.len(), 1);
        assert_eq!(
            found,
            store.search_annotations(&at, &ten).await.expect("searched")
        );
        let first = resource("res-1");
        let alike = reader
            .search_by_resource(&first, &ten)
            .await
            .expect("searched");
        let ids: Vec<&str> = alike
            .iter()
            .map(|result| result.resource_id.as_str())
            .collect();
        assert_eq!(ids, ["res-2", "res-3"]);
        assert_eq!(
            alike,
            store
                .search_by_resource(&first, &ten)
                .await
                .expect("searched")
        );
        let stamp = reader.get_resource_stamp(&first).await.expect("read");
        assert!(stamp.is_some());
        assert_eq!(stamp, store.get_resource_stamp(&first).await.expect("read"));
        assert_eq!(
            reader.get_declined(&skipped).await.expect("read"),
            Some(declined)
        );
        assert_eq!(reader.get_declined(&first).await.expect("read"), None);
    }

    async fn a_reader_makes_nothing_in_a_qdrant_that_holds_nothing(live: Arc<Live>) {
        let (own, _) = live.stated();
        let reader = live
            .reader(&own)
            .await
            .expect("the Qdrant takes the Librarian's token");
        let searched = reader.search_resources(&[1.0, 0.0], &nearest(1)).await;
        assert!(
            matches!(searched, Err(StoreError::CollectionAbsent(_))),
            "{searched:?}"
        );
        let listed = live.result(Method::GET, "/collections", None).await;
        assert_eq!(listed["collections"], json!([]));
    }

    async fn a_reader_holding_the_librarians_token_is_refused_another_knowledge_bases_index(
        live: Arc<Live>,
    ) {
        let (_, another) = live.stated();
        live.store(&another, fixed(2)).await;
        // Connecting asks only which collections the token may read. Every read is refused.
        let reader = live
            .reader(&another)
            .await
            .expect("the Qdrant takes the Librarian's token");
        let one = nearest(1);
        let resource = ResourceId::new("res-1").expect("an id");
        for (read, refused) in [
            (
                "search_resources",
                reader.search_resources(&[1.0, 0.0], &one).await.err(),
            ),
            (
                "search_annotations",
                reader.search_annotations(&[1.0, 0.0], &one).await.err(),
            ),
            (
                "search_by_resource",
                reader.search_by_resource(&resource, &one).await.err(),
            ),
            (
                "get_resource_stamp",
                reader.get_resource_stamp(&resource).await.err(),
            ),
            ("get_declined", reader.get_declined(&resource).await.err()),
        ] {
            let Some(StoreError::Answered(said)) = refused else {
                panic!("{read} of another knowledge base's index: {refused:?}");
            };
            assert!(said.starts_with("Qdrant answered 403 "), "{read}: {said}");
        }
    }

    async fn the_tokens_the_table_states_are_what_the_qdrant_allows(live: Arc<Live>) {
        let table = vectors_token_cases(&protocol()).expect("the token table reads as its type");
        let own = &table.cases[0];
        let (own_kb, another_kb) = live.stated();
        live.store(&own_kb, fixed(2)).await;
        live.store(&another_kb, fixed(2)).await;
        let librarian = live.librarian();
        // The Librarian's reads its own collections, and nobody else's.
        for (word, name) in in_order(&collection_names(&own_kb)) {
            let path = format!("/collections/{name}/points/count");
            let (status, answered) = live
                .ask(
                    Method::POST,
                    &path,
                    Some(&librarian),
                    Some(json!({"exact": true})),
                )
                .await;
            assert_eq!(status, 200, "{word}: {answered}");
        }
        for (word, name) in in_order(&collection_names(&another_kb)) {
            let path = format!("/collections/{name}/points/count");
            let (status, answered) = live
                .ask(
                    Method::POST,
                    &path,
                    Some(&librarian),
                    Some(json!({"exact": true})),
                )
                .await;
            assert_eq!(status, 403, "{word}: {answered}");
        }
        // It is refused every write, and a store that presents it cannot connect.
        let names = collection_names(&own_kb);
        let point = json!({"points": [{"id": 1, "vector": [1.0, 0.0], "payload": {}}]});
        let path = format!("/collections/{}/points?wait=true", names.resources);
        let (status, answered) = live
            .ask(Method::PUT, &path, Some(&librarian), Some(point))
            .await;
        assert_eq!(status, 403, "{answered}");
        let reading =
            QdrantVectorStore::connect(&live.host, live.port, &own_kb, &librarian, fixed(2)).await;
        assert!(
            matches!(reading, Err(StoreError::Answered(_))),
            "{:?}",
            reading.err()
        );
        // A request with no token is refused, and so is a token another key signed.
        let (status, _) = live.ask(Method::GET, "/collections", None, None).await;
        assert_eq!(status, 401);
        let smelter = serde_json::to_value(&own.claims.smelter).expect("claims");
        let forged = live.mint(&smelter, "another-key");
        let refused =
            QdrantVectorStore::connect(&live.host, live.port, &own_kb, &forged, fixed(2)).await;
        assert!(
            matches!(refused, Err(StoreError::Answered(_))),
            "{:?}",
            refused.err()
        );
        let claims = serde_json::to_value(&own.claims.librarian).expect("claims");
        let forged = live.mint(&claims, "another-key");
        let refused = QdrantVectorReader::connect(&live.host, live.port, &own_kb, &forged).await;
        assert!(
            matches!(refused, Err(StoreError::Answered(_))),
            "{:?}",
            refused.err()
        );
        // Whether it is ready is answered with no token.
        let (status, _) = live.ask(Method::GET, "/readyz", None, None).await;
        assert_eq!(status, 200);
    }

    type Check = fn(Arc<Live>) -> BoxFuture<'static, ()>;

    pub(super) async fn run() -> bool {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        let [host, port] = arguments.as_slice() else {
            eprintln!(
                "usage: qdrant_live <host> <port>, with the Qdrant's API key on standard input"
            );
            return false;
        };
        let mut key = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut key)
            .expect("the API key on standard input");
        let live = Arc::new(Live {
            host: host.clone(),
            port: port.parse().expect("a port"),
            key: key.trim().to_owned(),
            http: reqwest::Client::builder()
                .no_proxy()
                .build()
                .expect("a client"),
            made: AtomicUsize::new(0),
        });
        let checks: [(&str, Check); 11] = [
            ("every history of both tables", |live| {
                Box::pin(every_history_of_both_tables(live))
            }),
            (
                "each point is kept under its id with exactly its payload",
                |live| {
                    Box::pin(each_point_is_kept_under_its_id_with_exactly_its_payload(
                        live,
                    ))
                },
            ),
            (
                "the collections are as the table states and as wide as the provider says",
                |live| {
                    Box::pin(
                        the_collections_are_as_the_table_states_and_as_wide_as_the_provider_says(
                            live,
                        ),
                    )
                },
            ),
            (
                "connecting to collections that are there asks nobody how wide a vector is",
                |live| {
                    Box::pin(
                        connecting_to_collections_that_are_there_asks_nobody_how_wide_a_vector_is(
                            live,
                        ),
                    )
                },
            ),
            (
                "an index made anew is as wide as the provider's vectors are then, and states its stamp",
                |live| {
                    Box::pin(an_index_made_anew_is_as_wide_as_the_providers_vectors_are_then_and_states_its_stamp(live))
                },
            ),
            (
                "the stores of two knowledge bases each keep to their own collections",
                |live| {
                    Box::pin(the_stores_of_two_knowledge_bases_on_one_qdrant_each_keep_to_their_own_collections(live))
                },
            ),
            ("a listing reads every page of a scroll", |live| {
                Box::pin(a_listing_reads_every_page_of_a_scroll(live))
            }),
            (
                "a reader holding the Librarian's token answers what the store that wrote the index does",
                |live| {
                    Box::pin(a_reader_holding_the_librarians_token_answers_what_the_store_that_wrote_the_index_does(live))
                },
            ),
            (
                "a reader makes nothing in a Qdrant that holds nothing",
                |live| Box::pin(a_reader_makes_nothing_in_a_qdrant_that_holds_nothing(live)),
            ),
            (
                "a reader holding the Librarian's token is refused another knowledge base's index",
                |live| {
                    Box::pin(a_reader_holding_the_librarians_token_is_refused_another_knowledge_bases_index(live))
                },
            ),
            (
                "the tokens the table states are what the Qdrant allows",
                |live| Box::pin(the_tokens_the_table_states_are_what_the_qdrant_allows(live)),
            ),
        ];
        let mut failed = BTreeSet::new();
        for (name, check) in checks {
            live.wipe().await;
            // Each in a task of its own, so that one that fails is reported and the others still run.
            match tokio::spawn(check(Arc::clone(&live))).await {
                Ok(()) => println!("ok      {name}"),
                Err(_) => {
                    println!("FAILED  {name}");
                    failed.insert(name);
                }
            }
        }
        live.wipe().await;
        failed.is_empty()
    }
}

#[cfg(feature = "qdrant")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    if live::run().await {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

#[cfg(not(feature = "qdrant"))]
fn main() -> std::process::ExitCode {
    eprintln!("the live leg asks a Qdrant: build it with the `qdrant` feature");
    std::process::ExitCode::FAILURE
}
