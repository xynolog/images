//! A document read as every SDK holds a value it reads, and refused for its
//! first fault, as the Smelter reads its `SmelterConfig`: the document of the
//! services whose refusals `read_held` words, with kinds of a member told
//! apart by a tag.

use serde_json::{Map, Value, json};
use std::path::PathBuf;
use xynolog::service_texts::{
    service_environment_boot_refusals_refusals_invalid,
    service_environment_boot_refusals_refusals_not_json,
    service_environment_boot_refusals_refusals_unreadable, worker_messages_reasons_missing,
};
use xynolog::types::{EmbeddingConfig, SmelterConfig, VectorsConfig};
use xynolog_core::config::{ConfigError, Document, read_held};

const DOCUMENT: Document = Document {
    service: "smelter",
    schema: "SmelterConfig",
};

fn ollama() -> Value {
    json!({"type": "ollama", "model": "nomic-embed-text", "baseUrl": "http://127.0.0.1:1"})
}

fn qdrant() -> Value {
    json!({"type": "qdrant", "host": "127.0.0.1", "port": 1, "tokenEnv": "QDRANT_TOKEN"})
}

fn document() -> Value {
    json!({
        "kb": {"name": "example-kb", "domain": "example.github.io:example-kb"},
        "gatewayUrl": "http://127.0.0.1:1",
        "identity": {"issuer": "http://127.0.0.1:1/realms/xynolog"},
        "archivist": {"host": "127.0.0.1", "port": 1},
        "embedding": ollama(),
        "vectors": qdrant(),
        "chunking": {"chunkSize": 512, "overlap": 64},
        "pdfsAtOnce": 1,
        "cursorsPath": "/tmp/xynolog/smelter-cursors.json",
        "port": 24101,
        "logLevel": "warn",
        "logFormat": "simple",
    })
}

fn members(of: Value) -> Map<String, Value> {
    match of {
        Value::Object(members) => members,
        other => panic!("an object, and not {other}"),
    }
}

fn without(member: &str) -> Value {
    let mut document = members(document());
    document.remove(member).expect("a member of the document");
    Value::Object(document)
}

fn with(member: &str, value: Value) -> Value {
    let mut document = members(document());
    document.insert(member.to_owned(), value);
    Value::Object(document)
}

fn lacking(part: Value, member: &str) -> Value {
    let mut part = members(part);
    part.remove(member).expect("a member of the part");
    Value::Object(part)
}

/// A file of its own for each document a test writes, named for the test.
fn written(name: &str, text: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "xynolog-core-read-held-{}-{name}.json",
        std::process::id()
    ));
    std::fs::write(&path, text).expect("the document is written");
    path
}

fn read(name: &str, document: &Value) -> (PathBuf, Result<SmelterConfig, ConfigError>) {
    let path = written(name, &document.to_string());
    let read = read_held::<SmelterConfig>(&path, &DOCUMENT);
    (path, read)
}

/// What a document is refused with: the refusal, and each line of it after
/// its first.
fn refusal(name: &str, document: &Value) -> (String, Vec<String>) {
    let (path, read) = read(name, document);
    let Err(ConfigError::Invalid(said)) = read else {
        panic!("{name} is refused as not the schema's: {read:?}");
    };
    let invalid = service_environment_boot_refusals_refusals_invalid(
        &path.display().to_string(),
        "smelter",
        "SmelterConfig",
        "",
    );
    assert!(said.starts_with(&invalid), "{said}");
    let lines = said.lines().skip(1).map(str::to_owned).collect();
    (said, lines)
}

#[test]
fn a_document_that_is_the_schemas_is_read_as_its_type() {
    let (_, read) = read("whole", &document());
    let read = read.expect("read");
    assert_eq!(read.gateway_url, "http://127.0.0.1:1");
    assert_eq!(read.pdfs_at_once, 1);
    assert!(matches!(
        read.embedding,
        EmbeddingConfig::OllamaEmbeddingConfig(_)
    ));
    assert!(matches!(
        read.vectors,
        VectorsConfig::QdrantVectorsConfig(_)
    ));
}

#[test]
fn a_document_that_cannot_be_read_or_is_no_json_is_refused_by_its_path() {
    let missing = std::env::temp_dir().join(format!(
        "xynolog-core-read-held-{}-nowhere.json",
        std::process::id()
    ));
    let refused = read_held::<SmelterConfig>(&missing, &DOCUMENT).expect_err("refused");
    let unread = std::fs::read_to_string(&missing).expect_err("no file is there");
    assert!(matches!(&refused, ConfigError::Unreadable(_)));
    assert_eq!(
        refused.to_string(),
        service_environment_boot_refusals_refusals_unreadable(
            "smelter",
            &missing.display().to_string(),
            &unread.to_string(),
            "SmelterConfig"
        )
    );

    let path = written("not-json", "{ not json");
    let refused = read_held::<SmelterConfig>(&path, &DOCUMENT).expect_err("refused");
    assert!(matches!(&refused, ConfigError::NotJson(_)));
    let not_json =
        service_environment_boot_refusals_refusals_not_json(&path.display().to_string(), "");
    assert!(refused.to_string().starts_with(&not_json), "{refused}");
}

#[test]
fn a_document_that_is_not_the_schemas_is_refused_naming_its_first_fault_and_no_value() {
    let mut faulty = members(without("pdfsAtOnce"));
    faulty.insert("port".to_owned(), json!("24101"));
    faulty.insert(
        "embedding".to_owned(),
        json!({"type": "voyage", "model": "voyage-3", "endpoint": "http://127.0.0.1:1/v1/embeddings", "apiKey": "hunter2"}),
    );
    faulty.insert("extra".to_owned(), json!(1));
    let (said, lines) = refusal("first-fault", &Value::Object(faulty));
    // The first fault every SDK finds: the members the schema requires, in the order it states them, come first.
    assert_eq!(lines, [worker_messages_reasons_missing("pdfsAtOnce")]);
    // A key written where its variable's name belongs is never said back.
    assert!(!said.contains("hunter2"), "{said}");
}

#[test]
fn nothing_the_document_leaves_out_is_supplied_and_each_is_refused_by_name() {
    let left_out = [
        (without("kb"), "kb"),
        (with("kb", json!({"name": "example-kb"})), "domain"),
        (without("gatewayUrl"), "gatewayUrl"),
        (with("identity", json!({})), "issuer"),
        (without("archivist"), "archivist"),
        (with("vectors", lacking(qdrant(), "host")), "host"),
        (with("vectors", lacking(qdrant(), "port")), "port"),
        (with("vectors", lacking(qdrant(), "tokenEnv")), "tokenEnv"),
        (with("embedding", lacking(ollama(), "model")), "model"),
        (with("embedding", lacking(ollama(), "baseUrl")), "baseUrl"),
        (with("chunking", json!({"chunkSize": 512})), "overlap"),
        (without("chunking"), "chunking"),
        (without("cursorsPath"), "cursorsPath"),
        (without("vectors"), "vectors"),
    ];
    for (document, missing) in left_out {
        let (_, lines) = refusal(&format!("without-{missing}"), &document);
        assert_eq!(
            lines,
            [worker_messages_reasons_missing(missing)],
            "{missing}"
        );
    }
}

#[test]
fn an_embedding_provider_or_an_index_of_no_stated_kind_is_refused_without_saying_what_was_written()
{
    let (_, lines) = refusal("untold", &with("embedding", lacking(ollama(), "type")));
    assert_eq!(lines, [worker_messages_reasons_missing("type")]);
    // No kind's tag is the one it states, so it is read as the first kind, which has members it lacks.
    for (part, lacked) in [("embedding", "model"), ("vectors", "host")] {
        let (said, lines) = refusal(
            &format!("unknown-{part}"),
            &with(part, json!({"type": "hunter2"})),
        );
        assert_eq!(lines, [worker_messages_reasons_missing(lacked)], "{part}");
        assert!(!said.contains("hunter2"), "{said}");
    }
}
