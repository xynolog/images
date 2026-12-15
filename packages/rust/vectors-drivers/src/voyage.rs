//! The embedding provider Voyage, asked over its HTTP API: one call, of the
//! model, the texts and what they are for, with the key as a bearer token.

use std::collections::BTreeMap;
use std::sync::Arc;

use reqwest::Client;
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde_json::{Value, json};
use xynolog_vectors::embedding::{EmbeddingError, EmbeddingProvider, ProviderError, TextKind};

use crate::requests::{Asking, Post, answered, client};

/// The embedding model `model`, asked of Voyage with `api_key`. `endpoint`
/// is the whole address of Voyage's embeddings call.
pub struct VoyageEmbeddingProvider {
    asking: Arc<Asking<Voyage>>,
}

impl VoyageEmbeddingProvider {
    pub fn new(model: &str, endpoint: &str, api_key: &str) -> Result<Self, EmbeddingError> {
        let mut bearer =
            HeaderValue::from_str(&format!("Bearer {api_key}")).map_err(|refused| {
                EmbeddingError::Setup(format!("no request can carry the API key: {refused}"))
            })?;
        bearer.set_sensitive(true);
        let voyage = Voyage {
            client: client(HeaderMap::from_iter([(AUTHORIZATION, bearer)]))?,
            endpoint: endpoint.to_owned(),
            model: model.to_owned(),
        };
        Ok(VoyageEmbeddingProvider {
            asking: Asking::new(voyage),
        })
    }
}

impl EmbeddingProvider for VoyageEmbeddingProvider {
    async fn embed_query(&self, text: &str) -> Result<Vec<f64>, EmbeddingError> {
        self.asking.embed_query(text).await
    }

    async fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, EmbeddingError> {
        self.asking.embed(texts, TextKind::Document).await
    }

    async fn dimensions(&self) -> Result<usize, EmbeddingError> {
        self.asking.dimensions().await
    }
}

struct Voyage {
    client: Client,
    endpoint: String,
    model: String,
}

impl Post for Voyage {
    fn provider(&self) -> &'static str {
        "voyage"
    }

    fn model(&self) -> &str {
        &self.model
    }

    async fn post(&self, texts: &[String], kind: TextKind) -> Result<Vec<Vec<f64>>, ProviderError> {
        let body = json!({"model": self.model, "input": texts, "input_type": kind.as_str()});
        let request = self.client.post(&self.endpoint).json(&body);
        answered(self, request, |answer| vectors(answer, texts.len())).await
    }
}

/// The vectors an answer holds: one for each of `texts` texts, in the order
/// of the texts and not of the answer's items. Says what is wrong with an
/// answer that does not hold them.
fn vectors(answer: &[u8], texts: usize) -> Result<Vec<Vec<f64>>, String> {
    let unread = || {
        "the answer is not an object whose `data` is a list of items, each an `index` and an `embedding`"
            .to_owned()
    };
    let answer: Value = serde_json::from_slice(answer).map_err(|_| unread())?;
    let items = answer
        .as_object()
        .and_then(|answer| answer.get("data"))
        .and_then(Value::as_array)
        .ok_or_else(unread)?;
    let mut placed = BTreeMap::new();
    for item in items {
        let item = item.as_object().ok_or_else(unread)?;
        let index = item
            .get("index")
            .and_then(Value::as_i64)
            .ok_or_else(unread)?;
        let embedding: Vec<f64> = item
            .get("embedding")
            .and_then(|embedding| serde_json::from_value(embedding.clone()).ok())
            .ok_or_else(unread)?;
        placed.insert(index, embedding);
    }
    let one_for_each = placed.keys().copied().eq((0..texts).map(|at| at as i64));
    if items.len() != texts || !one_for_each {
        return Err(format!(
            "the answer's {} items are not one for each of the {texts} texts sent",
            items.len()
        ));
    }
    if placed.values().any(Vec::is_empty) {
        return Err("the answer holds a vector of no numbers".to_owned());
    }
    Ok(placed.into_values().collect())
}
