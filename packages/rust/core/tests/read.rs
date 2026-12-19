//! A document read as every SDK holds a value it reads, and refused for its
//! first fault in the words every SDK says of one, as the Smelter reads its
//! `SmelterConfig`: a document with kinds of a member told apart by a tag.

use serde_json::{Map, Value, json};
use std::path::PathBuf;
use xynolog::service_texts::{
    service_environment_boot_refusals_refusals_invalid,
    service_environment_boot_refusals_refusals_not_json,
    service_environment_boot_refusals_refusals_unreadable,
};
use xynolog::types::{EmbeddingConfig, Fault, FrameRefusalReason, SmelterConfig, VectorsConfig};
use xynolog_core::config::{self, ConfigError, Document};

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
        "xynolog-core-read-{}-{name}.json",
        std::process::id()
    ));
    std::fs::write(&path, text).expect("the document is written");
    path
}

fn read(name: &str, document: &Value) -> (PathBuf, Result<SmelterConfig, ConfigError>) {
    let path = written(name, &document.to_string());
    let read = config::read::<SmelterConfig>(&path, &DOCUMENT);
    (path, read)
}

/// `document` is refused for its first fault, `reason` at `member`, and
/// nothing else is said.
fn refused_for(name: &str, document: &Value, member: &str, reason: FrameRefusalReason) {
    let (path, read) = read(name, document);
    let Err(ConfigError::Invalid(said)) = read else {
        panic!("{name} is refused as not the schema's: {read:?}");
    };
    let fault = Fault {
        member: member.to_owned(),
        reason,
    };
    assert_eq!(
        said,
        service_environment_boot_refusals_refusals_invalid(
            &path.display().to_string(),
            "smelter",
            "SmelterConfig",
            &fault.to_string(),
        ),
        "{name}"
    );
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
        "xynolog-core-read-{}-nowhere.json",
        std::process::id()
    ));
    let refused = config::read::<SmelterConfig>(&missing, &DOCUMENT).expect_err("refused");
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
    let refused = config::read::<SmelterConfig>(&path, &DOCUMENT).expect_err("refused");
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
    // The first fault every SDK finds: the members the schema requires, in the order it states them, come first.
    refused_for(
        "first-fault",
        &Value::Object(faulty),
        "pdfsAtOnce",
        FrameRefusalReason::Lacks,
    );
}

#[test]
fn nothing_the_document_leaves_out_is_supplied_and_each_is_refused_by_the_way_to_it() {
    let left_out = [
        (without("kb"), "kb"),
        (with("kb", json!({"name": "example-kb"})), "kb.domain"),
        (without("gatewayUrl"), "gatewayUrl"),
        (with("identity", json!({})), "identity.issuer"),
        (without("archivist"), "archivist"),
        (with("vectors", lacking(qdrant(), "host")), "vectors.host"),
        (with("vectors", lacking(qdrant(), "port")), "vectors.port"),
        (
            with("vectors", lacking(qdrant(), "tokenEnv")),
            "vectors.tokenEnv",
        ),
        (
            with("embedding", lacking(ollama(), "model")),
            "embedding.model",
        ),
        (
            with("embedding", lacking(ollama(), "baseUrl")),
            "embedding.baseUrl",
        ),
        (
            with("chunking", json!({"chunkSize": 512})),
            "chunking.overlap",
        ),
        (without("chunking"), "chunking"),
        (without("cursorsPath"), "cursorsPath"),
        (without("vectors"), "vectors"),
    ];
    for (document, missing) in left_out {
        refused_for(
            &format!("without-{missing}"),
            &document,
            missing,
            FrameRefusalReason::Lacks,
        );
    }
}

#[test]
fn a_member_that_is_not_what_the_schema_states_is_refused_by_the_way_to_it_and_not_what_it_holds() {
    let keyed = json!({"type": "voyage", "model": "voyage-3", "endpoint": "http://127.0.0.1:1/v1/embeddings", "apiKeyEnv": "VOYAGE_API_KEY", "apiKey": "hunter2"});
    let malformed = [
        (with("port", json!("hunter2")), "port"),
        (with("logLevel", json!("hunter2")), "logLevel"),
        (with("archivist", json!("hunter2")), "archivist"),
        (with("extra", json!("hunter2")), "extra"),
        // A key written beside the name of its variable: a member the schema does not declare.
        (with("embedding", keyed), "embedding.apiKey"),
        // The document as a whole has no way to it.
        (json!(["hunter2"]), ""),
    ];
    for (document, member) in malformed {
        refused_for(
            &format!("malformed-{member}"),
            &document,
            member,
            FrameRefusalReason::Malformed,
        );
    }
}

#[test]
fn an_embedding_provider_or_an_index_of_no_stated_kind_is_refused_without_saying_what_was_written()
{
    refused_for(
        "untold",
        &with("embedding", lacking(ollama(), "type")),
        "embedding.type",
        FrameRefusalReason::Lacks,
    );
    // No kind's tag is the one it states, so it is read as the first kind, which has members it lacks.
    for (part, lacked) in [
        ("embedding", "embedding.model"),
        ("vectors", "vectors.host"),
    ] {
        refused_for(
            &format!("unknown-{part}"),
            &with(part, json!({"type": "hunter2"})),
            lacked,
            FrameRefusalReason::Lacks,
        );
    }
}
