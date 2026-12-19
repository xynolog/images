//! The store, the reader and the provider a configuration names: one case for each kind
//! of `VectorsConfig` and of `EmbeddingConfig`, and for each kind whose
//! feature this build was made without.
//!
//! Every configuration is read from JSON, as a service reads its document.

use serde_json::{Value, json};
use xynolog::types::{EmbeddingConfig, KbDid, ResourceId, VectorsConfig};
use xynolog_vectors::store::{
    Dimensions, EmbeddingChunk, SearchOptions, VectorReader, VectorStore,
};
use xynolog_vectors_drivers::factory::{
    FactoryError, VectorStoreDriver, create_embedding_provider, create_vector_reader,
    create_vector_store,
};

fn vectors(stated: Value) -> VectorsConfig {
    serde_json::from_value(stated).expect("a VectorsConfig")
}

fn embedding(stated: Value) -> EmbeddingConfig {
    serde_json::from_value(stated).expect("an EmbeddingConfig")
}

fn kb() -> KbDid {
    KbDid::new("did:web:example.org:test-kb").expect("a DID")
}

fn never_asked() -> Dimensions {
    std::sync::Arc::new(|| Box::pin(async { panic!("nothing here asks how wide a vector is") }))
}

#[cfg(any(feature = "qdrant", feature = "voyage"))]
fn refused<T>(made: Result<T, FactoryError>) -> String {
    match made {
        Ok(_) => panic!("a driver was made of what was to be refused"),
        Err(refused) => refused.to_string(),
    }
}

#[tokio::test]
async fn an_index_in_memory_is_made_for_the_kind_memory_and_takes_no_token() {
    let made = create_vector_store(
        &vectors(json!({"type": "memory"})),
        &kb(),
        None,
        never_asked(),
    )
    .await;
    let Ok(store @ VectorStoreDriver::Memory(_)) = made else {
        panic!("the kind memory made no store in memory");
    };
    assert_eq!(store.count().await.expect("counted"), 0);
}

#[tokio::test]
async fn the_kind_memory_makes_a_reader_of_an_index_of_its_own_that_nothing_writes_to() {
    let memory = vectors(json!({"type": "memory"}));
    let store = create_vector_store(&memory, &kb(), None, never_asked())
        .await
        .expect("a store in memory");
    let resource = ResourceId::new("res-1").expect("an id");
    let chunk = EmbeddingChunk {
        chunk_index: 0,
        text: "a passage".into(),
        embedding: vec![1.0, 0.0],
    };
    store
        .upsert_resource_vectors(&resource, &[chunk], "checksum", "text/plain", &[], false)
        .await
        .expect("written");
    let reader = create_vector_reader(&memory, &kb(), None)
        .await
        .expect("a reader in memory");
    let five = SearchOptions {
        limit: 5,
        score_threshold: None,
        filter: None,
    };
    let found = reader.search_resources(&[1.0, 0.0], &five).await;
    assert_eq!(found.expect("searched"), []);
    let stamp = reader.get_resource_stamp(&resource).await;
    assert_eq!(stamp.expect("read"), None);
}

#[cfg(feature = "qdrant")]
mod qdrant {
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::extract::State;
    use axum::http::{HeaderMap, Method, Uri};
    use serde_json::json;
    use xynolog::types::VectorsConfig;
    use xynolog_vectors_drivers::factory::{
        VectorStoreDriver, create_vector_reader, create_vector_store,
    };
    use xynolog_vectors_drivers::qdrant::collection_names;

    use super::{kb, never_asked, refused, vectors};

    type Asked = Arc<Mutex<Vec<(Method, String, Option<String>)>>>;

    /// A Qdrant that has every collection, and keeps the method, the path
    /// and the token of each request.
    async fn answer(
        State(asked): State<Asked>,
        method: Method,
        uri: Uri,
        headers: HeaderMap,
    ) -> axum::Json<serde_json::Value> {
        let token = headers
            .get("api-key")
            .and_then(|token| token.to_str().ok())
            .map(str::to_owned);
        let read = method == Method::GET;
        asked
            .lock()
            .expect("the requests")
            .push((method, uri.path().to_owned(), token));
        if read {
            axum::Json(json!({"result": {"config": {"metadata": null}}}))
        } else {
            axum::Json(json!({"result": {"status": "completed"}}))
        }
    }

    async fn listening() -> (Asked, u16) {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let asked = Asked::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let port = listener.local_addr().expect("its address").port();
        let app = Router::new()
            .fallback(answer)
            .with_state(Arc::clone(&asked));
        tokio::spawn(async move { axum::serve(listener, app).await });
        (asked, port)
    }

    fn qdrant(port: u16) -> VectorsConfig {
        vectors(
            json!({"type": "qdrant", "host": "127.0.0.1", "port": port, "tokenEnv": "QDRANT_TOKEN"}),
        )
    }

    #[tokio::test]
    async fn a_qdrant_store_asks_the_address_the_document_states_with_the_token_it_was_handed() {
        let (asked, port) = listening().await;
        let made = create_vector_store(&qdrant(port), &kb(), Some("a-token"), never_asked()).await;
        assert!(
            matches!(made, Ok(VectorStoreDriver::Qdrant(_))),
            "the kind qdrant made no Qdrant store"
        );
        let asked = asked.lock().expect("the requests").clone();
        let first = &asked[0];
        let resources = format!("/collections/{}", collection_names(&kb()).resources);
        assert_eq!(
            (&first.0, first.1.as_str()),
            (&Method::GET, resources.as_str())
        );
        assert!(
            asked
                .iter()
                .all(|(_, _, token)| token.as_deref() == Some("a-token")),
            "{asked:?}"
        );
    }

    #[tokio::test]
    async fn a_qdrant_reader_asks_the_address_the_document_states_with_the_token_it_was_handed() {
        let (asked, port) = listening().await;
        create_vector_reader(&qdrant(port), &kb(), Some("a-token"))
            .await
            .expect("a Qdrant reader");
        assert_eq!(
            *asked.lock().expect("the requests"),
            [(
                Method::GET,
                "/collections".to_owned(),
                Some("a-token".to_owned())
            )]
        );
    }

    #[tokio::test]
    async fn a_qdrant_reader_is_refused_without_a_token() {
        for token in [None, Some("")] {
            let made = create_vector_reader(&qdrant(1), &kb(), token).await;
            assert_eq!(
                refused(made),
                "a token is required for the qdrant reader",
                "{token:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_qdrant_store_is_refused_without_a_token() {
        for token in [None, Some("")] {
            let made = create_vector_store(&qdrant(1), &kb(), token, never_asked()).await;
            assert_eq!(
                refused(made),
                "a token is required for the qdrant store",
                "{token:?}"
            );
        }
    }
}

#[cfg(not(feature = "qdrant"))]
#[tokio::test]
async fn a_qdrant_named_in_a_build_without_the_qdrant_feature_is_refused_by_the_features_name() {
    let stated = vectors(
        json!({"type": "qdrant", "host": "127.0.0.1", "port": 1, "tokenEnv": "QDRANT_TOKEN"}),
    );
    let made = create_vector_store(&stated, &kb(), Some("a-token"), never_asked()).await;
    assert!(
        matches!(made, Err(FactoryError::FeatureOff("qdrant"))),
        "{:?}",
        made.err()
    );
    let made = create_vector_reader(&stated, &kb(), Some("a-token")).await;
    assert!(
        matches!(made, Err(FactoryError::FeatureOff("qdrant"))),
        "{:?}",
        made.err()
    );
}

#[cfg(any(feature = "ollama", feature = "voyage"))]
mod providers {
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::body::Bytes;
    use axum::extract::State;
    use axum::http::{HeaderMap, Uri};
    use serde_json::{Value, json};
    use xynolog_vectors::embedding::EmbeddingProvider;

    type Asked = Arc<Mutex<Vec<(String, HeaderMap, Value)>>>;

    /// A provider that answers every request with one vector, as either
    /// provider writes it, and keeps the path, the headers and the body of
    /// each request.
    async fn answer(
        State(asked): State<Asked>,
        uri: Uri,
        headers: HeaderMap,
        body: Bytes,
    ) -> axum::Json<Value> {
        let body: Value = serde_json::from_slice(&body).expect("JSON");
        asked
            .lock()
            .expect("the requests")
            .push((uri.path().to_owned(), headers, body));
        axum::Json(
            json!({"embeddings": [[1.0, 2.0]], "data": [{"index": 0, "embedding": [1.0, 2.0]}]}),
        )
    }

    async fn listening() -> (Asked, String) {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let asked = Asked::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let origin = format!("http://{}", listener.local_addr().expect("its address"));
        let app = Router::new()
            .fallback(answer)
            .with_state(Arc::clone(&asked));
        tokio::spawn(async move { axum::serve(listener, app).await });
        (asked, origin)
    }

    #[cfg(feature = "ollama")]
    #[tokio::test]
    async fn an_ollama_is_asked_for_the_model_at_the_address_the_document_states() {
        let (asked, origin) = listening().await;
        let stated =
            super::embedding(json!({"type": "ollama", "model": "a-model", "baseUrl": origin}));
        let provider = super::create_embedding_provider(&stated, None).expect("an Ollama");
        assert_eq!(provider.embed_query("a").await, Ok(vec![1.0, 2.0]));
        let asked = asked.lock().expect("the requests").clone();
        assert_eq!(asked.len(), 1);
        assert_eq!(
            (asked[0].0.as_str(), &asked[0].2["model"]),
            ("/api/embed", &json!("a-model"))
        );
    }

    #[cfg(feature = "voyage")]
    #[tokio::test]
    async fn voyage_is_asked_for_the_model_at_the_address_the_document_states_with_the_key_it_was_handed()
     {
        let (asked, origin) = listening().await;
        let stated = super::embedding(json!({
            "type": "voyage",
            "model": "a-model",
            "endpoint": format!("{origin}/v1/embeddings"),
            "apiKeyEnv": "VOYAGE_API_KEY",
        }));
        let provider = super::create_embedding_provider(&stated, Some("a-key")).expect("a Voyage");
        assert_eq!(provider.embed_query("a").await, Ok(vec![1.0, 2.0]));
        let asked = asked.lock().expect("the requests").clone();
        assert_eq!(asked.len(), 1);
        assert_eq!(
            (asked[0].0.as_str(), &asked[0].2["model"]),
            ("/v1/embeddings", &json!("a-model"))
        );
        let bearer = asked[0]
            .1
            .get("authorization")
            .and_then(|said| said.to_str().ok());
        assert_eq!(bearer, Some("Bearer a-key"));
    }

    #[cfg(feature = "voyage")]
    #[test]
    fn voyage_is_refused_without_a_key() {
        let stated = super::embedding(json!({
            "type": "voyage",
            "model": "a-model",
            "endpoint": "http://127.0.0.1:1",
            "apiKeyEnv": "VOYAGE_API_KEY",
        }));
        for key in [None, Some("")] {
            let made = super::create_embedding_provider(&stated, key);
            assert_eq!(
                super::refused(made),
                "an API key is required for the voyage provider",
                "{key:?}"
            );
        }
    }
}

#[cfg(not(feature = "ollama"))]
#[test]
fn an_ollama_named_in_a_build_without_the_ollama_feature_is_refused_by_the_features_name() {
    let stated =
        embedding(json!({"type": "ollama", "model": "a-model", "baseUrl": "http://127.0.0.1:1"}));
    let made = create_embedding_provider(&stated, None);
    assert!(
        matches!(made, Err(FactoryError::FeatureOff("ollama"))),
        "{:?}",
        made.err()
    );
}

#[cfg(not(feature = "voyage"))]
#[test]
fn a_voyage_named_in_a_build_without_the_voyage_feature_is_refused_by_the_features_name() {
    let stated = embedding(json!({
        "type": "voyage",
        "model": "a-model",
        "endpoint": "http://127.0.0.1:1",
        "apiKeyEnv": "VOYAGE_API_KEY",
    }));
    let made = create_embedding_provider(&stated, Some("a-key"));
    assert!(
        matches!(made, Err(FactoryError::FeatureOff("voyage"))),
        "{:?}",
        made.err()
    );
}
