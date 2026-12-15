//! The mock: a provider that asks nobody, and answers a vector worked out
//! from the text. No table states it.

use futures::FutureExt;
use xynolog_vectors::embedding::EmbeddingProvider;
use xynolog_vectors_drivers::mock::{MockEmbeddingProvider, deterministic_vector};

fn length(vector: &[f64]) -> f64 {
    vector
        .iter()
        .map(|number| number * number)
        .sum::<f64>()
        .sqrt()
}

fn close(one: f64, other: f64) -> bool {
    (one - other).abs() < 1e-12
}

fn texts(of: &[&str]) -> Vec<String> {
    of.iter().map(|text| (*text).to_owned()).collect()
}

#[tokio::test]
async fn a_vector_is_as_wide_as_the_mock_was_told_and_of_length_one() {
    let provider = MockEmbeddingProvider::new(8);
    let vector = provider.embed_query("hello world").await.expect("answered");
    assert_eq!(vector.len(), 8);
    assert!(close(length(&vector), 1.0), "{vector:?}");
    assert_eq!(provider.dimensions().await, Ok(8));
}

#[tokio::test]
async fn the_same_text_is_given_the_same_vector_and_another_text_another() {
    let provider = MockEmbeddingProvider::new(8);
    let hello = provider.embed_query("hello").await.expect("answered");
    assert_eq!(provider.embed_query("hello").await, Ok(hello.clone()));
    assert_ne!(provider.embed_query("world").await, Ok(hello));
}

#[tokio::test]
async fn it_answers_the_vector_deterministic_vector_states_singly_and_in_a_batch() {
    // A test states the vector it expects without asking the provider it is testing.
    let provider = MockEmbeddingProvider::new(8);
    assert_eq!(
        provider.embed_query("hello").await,
        Ok(deterministic_vector("hello", 8))
    );
    let stated: Vec<Vec<f64>> = ["a", "b", "c"]
        .iter()
        .map(|text| deterministic_vector(text, 8))
        .collect();
    assert_eq!(
        provider.embed_documents(&texts(&["a", "b", "c"])).await,
        Ok(stated)
    );
    assert_eq!(provider.embed_documents(&[]).await, Ok(Vec::new()));
}

#[tokio::test]
async fn a_text_is_given_the_same_vector_as_a_query_and_as_a_document() {
    let provider = MockEmbeddingProvider::new(8);
    let query = provider.embed_query("hello").await.expect("answered");
    assert_eq!(
        provider.embed_documents(&texts(&["hello"])).await,
        Ok(vec![query])
    );
}

#[test]
fn a_text_is_read_by_its_code_points() {
    // Two code points. UTF-16 has two units for the first of them, and the second number is worked out from "a" all the same.
    let raw = [
        f64::from(0x1F600_u32).sin() * 0.5,
        (f64::from(u32::from('a')) + 0.1).sin() * 0.5,
    ];
    let norm = raw[0].hypot(raw[1]);
    let vector = deterministic_vector("\u{1F600}a", 2);
    assert!(
        close(vector[0], raw[0] / norm) && close(vector[1], raw[1] / norm),
        "{vector:?}"
    );
}

#[test]
fn no_more_of_a_text_is_read_than_as_many_code_points_as_the_vector_is_wide() {
    assert_eq!(
        deterministic_vector("hello world", 5),
        deterministic_vector("hello there", 5)
    );
    assert_ne!(
        deterministic_vector("hello world", 8),
        deterministic_vector("hello there", 8)
    );
    // A text shorter than the vector is wide is read again from its first code point.
    assert_eq!(
        deterministic_vector("ab", 4),
        deterministic_vector("abab", 4)
    );
}

#[test]
fn an_empty_text_is_given_the_vector_of_a_text_whose_code_points_are_0() {
    assert_eq!(deterministic_vector("", 3), deterministic_vector("\0", 3));
    assert!(close(length(&deterministic_vector("", 3)), 1.0));
    // At one dimension its one number is 0. Nothing of length one can be made of that, and it is answered as it is.
    assert_eq!(deterministic_vector("", 1), [0.0]);
}

#[tokio::test]
async fn a_call_gives_the_runtime_a_turn_so_that_a_caller_dropped_is_dropped_inside_it() {
    // A real provider waits on a request. A mock that never waited could not be dropped where a real one can.
    let provider = MockEmbeddingProvider::new(8);
    assert!(provider.embed_query("hello").now_or_never().is_none());
    let both = texts(&["hello", "world"]);
    assert!(provider.embed_documents(&both).now_or_never().is_none());
}
